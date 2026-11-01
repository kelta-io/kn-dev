//! kn-identity's HTML pages (spec p1/09a → Sign-in form, Claim links, Security headers): the
//! seeded templates (Q10, `templates/`), rendered with autoescaping, and the headers every page
//! sends. Error pages show no request value (finding 19).

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use minijinja::{Environment, context};

use crate::util::sha256;

const STYLE: &str = include_str!("../templates/style.css");
const CLAIM_SCRIPT: &str = include_str!("../templates/claim.js");
const SIGNIN: &str = include_str!("../templates/signin.html");
const MESSAGE: &str = include_str!("../templates/message.html");
const CLAIM: &str = include_str!("../templates/claim.html");

/// The sign-in error page's title.
pub const SIGN_IN_ERROR: &str = "Sign-in error";
/// The 503 page's title.
pub const UNAVAILABLE: &str = "Sign-in is temporarily unavailable";
/// The claim page's refusal title.
pub const LINK_EXPIRED: &str = "Link expired";
/// The claim page's refusal text.
pub const LINK_EXPIRED_TEXT: &str = "This link is no longer valid. Ask your administrator for a new one.";
/// The claim page's success text.
pub const PASSWORD_SET: &str = "Your password is set. Sign in with it.";
/// The text of a mismatched confirmation.
pub const PASSWORDS_DIFFER: &str = "New passwords do not match.";

/// Which `form-action` a page sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormAction {
    /// No form: `'none'`.
    None,
    /// `'self'` only.
    SelfOnly,
    /// `'self'` and the pending request's redirect origin (the sign-in page).
    SelfAnd(String),
}

/// The templates, parsed once, and the CSP hashes of the inline style and script.
#[derive(Debug)]
pub struct Pages {
    env: Environment<'static>,
    style: &'static str,
    style_hash: String,
    script: &'static str,
    script_hash: String,
}

fn csp_hash(text: &str) -> String {
    format!("'sha256-{}'", STANDARD.encode(sha256(text.as_bytes())))
}

/// The sign-in form's values.
#[derive(Debug, Default)]
pub struct SignInForm<'a> {
    /// `<path of I>/login`.
    pub action: &'a str,
    /// The pending request id.
    pub auth_request: &'a str,
    /// The original `<path of I>/oauth2/authorize?…`.
    pub authorize_url: &'a str,
    /// `login_hint`, escaped into `#username`.
    pub login_hint: &'a str,
    /// Show the failure text.
    pub failed: bool,
    /// Show the expired text.
    pub expired: bool,
}

impl Default for Pages {
    fn default() -> Self {
        Self::new()
    }
}

impl Pages {
    /// Parses the seeded templates.
    pub fn new() -> Self {
        let mut env = Environment::new();
        for (name, source) in [
            ("signin.html", SIGNIN),
            ("message.html", MESSAGE),
            ("claim.html", CLAIM),
        ] {
            if let Err(e) = env.add_template(name, source) {
                // A broken seeded template is a build error; the tests render every one.
                tracing::error!(template = name, error = %e, "seeded template does not parse");
            }
        }
        let style = STYLE.trim();
        let script = CLAIM_SCRIPT.trim();
        Self {
            env,
            style,
            style_hash: csp_hash(style),
            script,
            script_hash: csp_hash(script),
        }
    }

    fn csp(&self, script: bool, action: &FormAction) -> String {
        let script = if script {
            format!("script-src {}", self.script_hash)
        } else {
            "script-src 'none'".to_owned()
        };
        let action = match action {
            FormAction::None => "'none'".to_owned(),
            FormAction::SelfOnly => "'self'".to_owned(),
            FormAction::SelfAnd(origin) => format!("'self' {origin}"),
        };
        format!(
            "default-src 'none'; style-src 'self' {}; {script}; base-uri 'none'; frame-ancestors 'none'; form-action {action}",
            self.style_hash
        )
    }

    fn render(&self, name: &str, ctx: minijinja::Value) -> String {
        match self.env.get_template(name).and_then(|t| t.render(ctx)) {
            Ok(html) => html,
            Err(e) => {
                tracing::error!(template = name, error = %e, "page did not render");
                "<!DOCTYPE html><title>Error</title>".to_owned()
            }
        }
    }

    fn page(&self, status: StatusCode, html: String, script: bool, action: &FormAction) -> Response {
        let mut response = (status, html).into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        if let Ok(csp) = HeaderValue::from_str(&self.csp(script, action)) {
            headers.insert(header::CONTENT_SECURITY_POLICY, csp);
        }
        security_headers(headers);
        response
    }

    /// The sign-in form (`200`).
    pub fn sign_in(&self, form: &SignInForm<'_>, redirect_origin: &str) -> Response {
        let html = self.render(
            "signin.html",
            context! {
                style => self.style,
                action => form.action,
                auth_request => form.auth_request,
                authorize_url => form.authorize_url,
                login_hint => form.login_hint,
                failed => form.failed,
                expired => form.expired,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(redirect_origin.to_owned()),
        )
    }

    fn message(&self, status: StatusCode, title: &str, message: &str, link: Option<(&str, &str)>) -> Response {
        let (link, link_text) = link.unwrap_or_default();
        let html = self.render(
            "message.html",
            context! { style => self.style, title, message, link, link_text },
        );
        self.page(status, html, false, &FormAction::None)
    }

    /// The "Sign-in error" page (`400`). `message` is fixed text, never a request value.
    pub fn sign_in_error(&self, message: &'static str) -> Response {
        self.message(StatusCode::BAD_REQUEST, SIGN_IN_ERROR, message, None)
    }

    /// The "temporarily unavailable" page (`503`, `Retry-After`).
    pub fn unavailable(&self) -> Response {
        let mut response = self.message(
            StatusCode::SERVICE_UNAVAILABLE,
            UNAVAILABLE,
            "Please try again in a moment.",
            None,
        );
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        response
    }

    /// The claim form, with `errors` and the token back in the hidden field after a refusal.
    pub fn claim(&self, status: StatusCode, action: &str, token: &str, errors: &[String]) -> Response {
        let html = self.render(
            "claim.html",
            context! { style => self.style, script => self.script, action, token, errors },
        );
        self.page(status, html, true, &FormAction::SelfOnly)
    }

    /// The "Link expired" page (`400`).
    pub fn link_expired(&self) -> Response {
        self.message(StatusCode::BAD_REQUEST, LINK_EXPIRED, LINK_EXPIRED_TEXT, None)
    }

    /// The claim success page (`200`), with a link to sign in when the UI base URL is set.
    pub fn password_set(&self, sign_in: Option<&str>) -> Response {
        self.message(
            StatusCode::OK,
            "Password set",
            PASSWORD_SET,
            sign_in.map(|url| (url, "Continue to sign in")),
        )
    }
}

/// `nosniff`, `no-referrer` and `no-store`: every page and every claim-link answer.
pub fn security_headers(headers: &mut HeaderMap) {
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

/// The restart guard (R9, finding 19): the raw `authorize_url` restarts only when it starts with
/// the literal `<path of I>/oauth2/authorize?` and its path holds no `%2F`, `%5C`, `%0D`, `%0A`,
/// CR, LF, backslash or dot segment. Answers the `Location` built from the issuer.
pub fn restart_location(issuer: &str, issuer_path: &str, raw: &str) -> Option<String> {
    let prefix = format!("{issuer_path}/oauth2/authorize?");
    let rest = raw.strip_prefix(&prefix)?;
    let path = &raw[..prefix.len() - 1];
    let lower = path.to_ascii_lowercase();
    if ["%2f", "%5c", "%0d", "%0a"].iter().any(|bad| lower.contains(bad))
        || path.contains('\\')
        || path.split('/').any(|s| s == "." || s == "..")
        || raw.chars().any(char::is_control)
        || rest.contains(['#', '\\'])
    {
        return None;
    }
    let origin_end = issuer.len() - issuer_path.len();
    Some(format!("{}{raw}", &issuer[..origin_end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// C26, R8: today's ids, names and texts.
    #[tokio::test]
    async fn seeded_template_renders_todays_markup() {
        let pages = Pages::new();
        let form = SignInForm {
            action: "/acme/login",
            auth_request: "req",
            authorize_url: "/acme/oauth2/authorize?x=1",
            failed: true,
            expired: true,
            ..SignInForm::default()
        };
        let response = pages.sign_in(&form, "https://app.test");
        let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap_or_default()
            .to_owned();
        assert!(csp.contains("form-action 'self' https://app.test"), "{csp}");
        assert!(csp.contains("base-uri 'none'") && csp.contains("frame-ancestors 'none'"));
        let html = body(response).await;
        for needle in [
            "<title>Sign In — Kelta Platform</title>",
            r#"<input id="username" name="username" type="text" autocomplete="username""#,
            r#"<input id="password" name="password" type="password" autocomplete="current-password""#,
            r#"<button id="submit" type="submit" class="btn-primary">Sign In</button>"#,
            r#"name="auth_request" value="req""#,
            r#"class="alert-error""#,
            "Invalid email or password. Please try again.",
            r#"class="alert-warning""#,
            "Your sign-in page expired. Please sign in again.",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        let claim = body(pages.claim(StatusCode::OK, "/acme/claim", "", &[])).await;
        for needle in [
            "<title>Set your password</title>",
            r#"name="newPassword""#,
            r#"name="confirmPassword""#,
            r#"name="token""#,
        ] {
            assert!(claim.contains(needle), "missing {needle}");
        }
    }

    /// R8, finding 19: `login_hint` reaches the page only escaped.
    #[tokio::test]
    async fn login_hint_is_escaped() {
        let pages = Pages::new();
        let form = SignInForm {
            login_hint: r#""><script>alert(1)</script>"#,
            ..SignInForm::default()
        };
        let html = body(pages.sign_in(&form, "https://app.test")).await;
        assert!(!html.contains("<script>alert(1)"));
        assert!(html.contains("&quot;&gt;&lt;script&gt;"));
    }

    #[tokio::test]
    async fn error_page_shows_no_request_value() {
        let pages = Pages::new();
        let response = pages.sign_in_error("The request is not valid.");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap_or_default()
            .to_owned();
        assert!(csp.contains("form-action 'none'"));
        let html = body(response).await;
        assert!(html.contains(r#"<p id="error">The request is not valid.</p>"#));
        assert!(html.contains("<title>Sign-in error</title>"));
    }

    /// Security headers (ASVS 5.0 V3.4.4, V3.4.5, V3.4.6, V14.3.2): every page sends `nosniff`,
    /// `no-referrer`, `no-store` and a CSP that frames nothing.
    #[test]
    fn every_page_sends_the_security_headers() {
        let pages = Pages::new();
        for (name, response) in [
            ("sign-in", pages.sign_in(&SignInForm::default(), "https://app.test")),
            ("sign-in error", pages.sign_in_error("The request is not valid.")),
            ("unavailable", pages.unavailable()),
            ("claim", pages.claim(StatusCode::OK, "/acme/claim", "", &[])),
            ("link expired", pages.link_expired()),
            ("password set", pages.password_set(None)),
        ] {
            let headers = response.headers();
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{name}");
            assert_eq!(headers[header::REFERRER_POLICY], "no-referrer", "{name}");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{name}");
            let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap_or_default();
            assert!(csp.starts_with("default-src 'none';"), "{name}: {csp}");
            assert!(
                csp.contains("frame-ancestors 'none'") && csp.contains("base-uri 'none'"),
                "{name}: {csp}"
            );
        }
    }

    #[test]
    fn style_and_script_hashes_match_the_inline_text() {
        let pages = Pages::new();
        let csp = pages.csp(true, &FormAction::SelfOnly);
        assert!(csp.contains(&csp_hash(STYLE.trim())));
        assert!(csp.contains(&csp_hash(CLAIM_SCRIPT.trim())));
    }

    /// R9: the Location is the issuer's origin plus the checked path and query.
    #[test]
    fn restart_location_is_built_from_the_issuer() {
        let issuer = "https://auth.test/base/acme";
        let path = "/base/acme";
        assert_eq!(
            restart_location(
                issuer,
                path,
                "/base/acme/oauth2/authorize?redirect_uri=https%3A%2F%2Fapp.test%2Fcb"
            )
            .as_deref(),
            Some("https://auth.test/base/acme/oauth2/authorize?redirect_uri=https%3A%2F%2Fapp.test%2Fcb"),
            "an encoded slash in the query is a normal redirect_uri"
        );
        assert_eq!(
            restart_location("https://auth.test/a%2Fb", "/a%2Fb", "/a%2Fb/oauth2/authorize?x=1"),
            None
        );
        assert_eq!(
            restart_location(issuer, path, "/base/acme/oauth2/authorize?client_id=a").as_deref(),
            Some("https://auth.test/base/acme/oauth2/authorize?client_id=a")
        );
        for bad in [
            "https://evil.test/base/acme/oauth2/authorize?a=1",
            "//evil.test/base/acme/oauth2/authorize?a=1",
            "/base/acme/oauth2/authorize",
            "/base/acme/../acme/oauth2/authorize?a=1",
            "/base/other/oauth2/authorize?a=1",
            "/base/acme/oauth2/authorize?a=1\r\nX: y",
            "/base/acme/oauth2/authorize?a=\\b",
        ] {
            assert_eq!(restart_location(issuer, path, bad), None, "{bad}");
        }
    }
}
