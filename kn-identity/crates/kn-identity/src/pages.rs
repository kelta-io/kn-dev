//! kn-identity's HTML pages (spec p1/09a → Sign-in form, Claim links, Security headers; spec
//! p1/09b → Forced change at sign-in, End-session, Sign-out confirmation): the seeded templates
//! (Q10, `templates/`), rendered with autoescaping, and the headers every page sends. Error
//! pages show no request value (finding 19).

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
const CHANGE_PASSWORD: &str = include_str!("../templates/change-password.html");
const SIGN_OUT: &str = include_str!("../templates/sign-out.html");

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
/// The text of a failed current-password check (spec p1/09b → Password change).
pub const CURRENT_PASSWORD_INCORRECT: &str = "Current password is incorrect.";
/// The text of a new password that equals the current one.
pub const PASSWORD_REUSED: &str = "Password was recently used";
/// The text of a rehash-guard miss (spec p1/09b finding 14).
pub const PASSWORD_CHANGED_MEANWHILE: &str = "Your password changed meanwhile. Try again.";
/// The end-session error page's title (spec p1/09b → End-session).
pub const SIGN_OUT_ERROR: &str = "Sign-out error";
/// The signed-out page's title.
pub const SIGNED_OUT: &str = "Signed out — Kelta Platform";
/// The signed-out page's text.
pub const SIGNED_OUT_TEXT: &str = "You are signed out.";
/// The text of a sign-out whose purge or commit failed (`503`, Q12).
pub const SIGN_OUT_UNFINISHED: &str = "Sign-out did not finish. Try again.";
/// The sign-out confirmation's title (spec p1/09b → Sign-out confirmation, C20).
pub const SIGN_OUT_CONFIRM: &str = "Sign out — Kelta Platform";
/// The sign-out confirmation's question.
pub const SIGN_OUT_QUESTION: &str = "Do you want to sign out?";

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
#[derive(Clone, Debug)]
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

/// The sign-out confirmation's values (spec p1/09b → Sign-out confirmation, C20).
#[derive(Debug, Default)]
pub struct SignOutForm<'a> {
    /// `<path of I>/connect/logout/confirm`.
    pub action: &'a str,
    /// The sign-out ticket (`logout_request`).
    pub logout_request: &'a str,
}

/// The forced change form's values (spec p1/09b → Forced change at sign-in).
#[derive(Debug, Default)]
pub struct ChangeForm<'a> {
    /// `<path of I>/change-password`.
    pub action: &'a str,
    /// The change ticket (`change_request`).
    pub change_request: &'a str,
    /// The original `<path of I>/oauth2/authorize?…` (09a's restart URL).
    pub authorize_url: &'a str,
    /// The failure text, if any: fixed texts and the rule messages, never a request value.
    pub error: Option<&'a str>,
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
            ("change-password.html", CHANGE_PASSWORD),
            ("sign-out.html", SIGN_OUT),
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

    /// A request-local template view of a known tenant's display name. The environment
    /// clones share parsed templates but globals stay local; HTML autoescaping remains on.
    pub fn for_tenant(&self, name: &str) -> Self {
        let mut pages = self.clone();
        pages.env.add_global("tenant_name", name.to_owned());
        pages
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

    /// The forced change form (`200`). Its `form-action` is the sign-in page's, `'self'` and the
    /// origin of the ticket's `redirect_uri`: a completed change redirects to the client, and
    /// Chromium applies `form-action` to every redirect of a form navigation (finding 15).
    pub fn change_password(&self, form: &ChangeForm<'_>, redirect_origin: &str) -> Response {
        let html = self.render(
            "change-password.html",
            context! {
                style => self.style,
                action => form.action,
                change_request => form.change_request,
                authorize_url => form.authorize_url,
                error => form.error,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(redirect_origin.to_owned()),
        )
    }

    /// The sign-out confirmation (`200`; spec p1/09b → Sign-out confirmation, C20): one form
    /// posting the ticket to `I/connect/logout/confirm`, framed by nobody (`frame-ancestors
    /// 'none'`). Its `form-action` is `'self'`, plus the origin of the checked post-logout URI
    /// when the confirmation redirects there: Chromium applies `form-action` to every redirect of
    /// a form navigation (finding 15, as the change form).
    pub fn sign_out_confirm(&self, form: &SignOutForm<'_>, redirect_origin: Option<&str>) -> Response {
        let html = self.render(
            "sign-out.html",
            context! {
                style => self.style,
                action => form.action,
                logout_request => form.logout_request,
            },
        );
        let action = match redirect_origin {
            Some(origin) => FormAction::SelfAnd(origin.to_owned()),
            None => FormAction::SelfOnly,
        };
        self.page(StatusCode::OK, html, false, &action)
    }

    fn message(&self, status: StatusCode, title: &str, message: &str, link: Option<(&str, &str)>) -> Response {
        self.message_page(status, title, message, link, false)
    }

    /// A page with no form: an error (`p#error`) or, with `info`, a notice (`p#message`).
    fn message_page(
        &self,
        status: StatusCode,
        title: &str,
        message: &str,
        link: Option<(&str, &str)>,
        info: bool,
    ) -> Response {
        let (link, link_text) = link.unwrap_or_default();
        let html = self.render(
            "message.html",
            context! { style => self.style, title, message, link, link_text, info },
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

    /// The "Signed out" page (`200`; spec p1/09b C7): no form, so `form-action 'none'`.
    pub fn signed_out(&self) -> Response {
        self.message_page(StatusCode::OK, SIGNED_OUT, SIGNED_OUT_TEXT, None, true)
    }

    /// The "Sign-out error" page (`400`, never a redirect; R10, R11). `message` is fixed text,
    /// never a request value.
    pub fn sign_out_error(&self, message: &'static str) -> Response {
        self.message(StatusCode::BAD_REQUEST, SIGN_OUT_ERROR, message, None)
    }

    /// The "Sign-out error" page of a sign-out that did not finish (`503`, `Retry-After`; Q12): a
    /// retry with the same hint finishes it.
    pub fn sign_out_unfinished(&self) -> Response {
        let mut response = self.message(
            StatusCode::SERVICE_UNAVAILABLE,
            SIGN_OUT_ERROR,
            SIGN_OUT_UNFINISHED,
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

    #[tokio::test]
    async fn tenant_titles_are_escaped_and_request_local() {
        let pages = Pages::new();
        let tenant = pages.for_tenant("Acme <script>& Co");
        for response in [
            tenant.sign_in(&SignInForm::default(), "https://app.test"),
            tenant.claim(StatusCode::OK, "/acme/claim", "", &[]),
            tenant.signed_out(),
            tenant.sign_out_confirm(&SignOutForm::default(), None),
        ] {
            let html = body(response).await;
            assert!(html.contains("<title>Acme &lt;script&gt;&amp; Co</title>"), "{html}");
            assert!(!html.contains("<title>Acme <script>"));
        }
        let generic = body(pages.sign_in(&SignInForm::default(), "https://app.test")).await;
        assert!(generic.contains("<title>Sign In — Kelta Platform</title>"));
        let other = body(pages.for_tenant("Other tenant").signed_out()).await;
        assert!(other.contains("<title>Other tenant</title>"));
        assert!(!other.contains("Acme"));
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
            (
                "sign-out confirmation",
                pages.sign_out_confirm(&SignOutForm::default(), None),
            ),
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

    /// Spec p1/09b C7 (findings 9 and 15): the sign-out pages send 09a's security headers, and
    /// with no form their `form-action` is `'none'`. The error page shows `p#error`; the
    /// signed-out page does not.
    #[tokio::test]
    async fn new_pages_send_the_security_headers() {
        let pages = Pages::new();
        for (response, status, title) in [
            (pages.signed_out(), StatusCode::OK, SIGNED_OUT),
            (
                pages.sign_out_error("The sign-out request is not valid."),
                StatusCode::BAD_REQUEST,
                SIGN_OUT_ERROR,
            ),
            (
                pages.sign_out_unfinished(),
                StatusCode::SERVICE_UNAVAILABLE,
                SIGN_OUT_ERROR,
            ),
        ] {
            assert_eq!(response.status(), status);
            let headers = response.headers().clone();
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
            let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap_or_default();
            assert!(csp.contains("form-action 'none'"), "{csp}");
            assert!(csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'none'"));
            let html = body(response).await;
            assert!(html.contains(&format!("<title>{title}</title>")), "{html}");
            assert!(!html.contains("<form"));
            assert_eq!(html.contains(r#"<p id="error">"#), status != StatusCode::OK, "{html}");
        }
        let unfinished = pages.sign_out_unfinished();
        assert_eq!(unfinished.headers()[header::RETRY_AFTER], "1");
        assert!(body(unfinished).await.contains(SIGN_OUT_UNFINISHED));
        assert!(
            body(pages.signed_out())
                .await
                .contains(&format!(r#"<p id="message">{SIGNED_OUT_TEXT}</p>"#))
        );
    }

    /// Spec p1/09b R14, C16 (finding 15): today's markup, and the CSP's `form-action` allows
    /// the client's origin, so the redirect after a completed change is not blocked.
    #[tokio::test]
    async fn change_form_allows_the_client_origin() {
        let pages = Pages::new();
        let form = ChangeForm {
            action: "/acme/change-password",
            change_request: "ticket",
            authorize_url: "/acme/oauth2/authorize?x=1",
            error: Some(CURRENT_PASSWORD_INCORRECT),
        };
        let response = pages.change_password(&form, "https://app.test");
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers().clone();
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap_or_default();
        assert!(csp.contains("form-action 'self' https://app.test"), "{csp}");
        assert!(csp.contains("script-src 'none'") && csp.contains("frame-ancestors 'none'"));
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        let html = body(response).await;
        for needle in [
            "<title>Change Password — Kelta Platform</title>",
            r#"<div class="alert-info" role="status">You must change your password before continuing.</div>"#,
            r#"<div class="alert-error" role="alert">Current password is incorrect.</div>"#,
            r#"<input id="currentPassword" name="currentPassword" type="password" autocomplete="current-password""#,
            r#"<input id="newPassword" name="newPassword" type="password" autocomplete="new-password""#,
            r#"<input id="confirmPassword" name="confirmPassword" type="password" autocomplete="new-password""#,
            r#"name="change_request" value="ticket""#,
            // Autoescaped: `/` is `&#x2f;`, which the browser decodes.
            r#"name="authorize_url" value="&#x2f;acme&#x2f;oauth2&#x2f;authorize?x=1""#,
            r#"<form method="post" action="&#x2f;acme&#x2f;change-password">"#,
            r#"class="btn-primary">Change Password</button>"#,
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        let clean = body(pages.change_password(&ChangeForm::default(), "https://app.test")).await;
        assert!(!clean.contains(r#"class="alert-error""#));
        let escaped = ChangeForm {
            error: Some(r#"<script>alert(1)</script>"#),
            ..ChangeForm::default()
        };
        let html = body(pages.change_password(&escaped, "https://app.test")).await;
        assert!(!html.contains("<script>alert(1)"));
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
