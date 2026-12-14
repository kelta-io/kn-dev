//! kn-identity's HTML pages (spec p1/09a → Sign-in form, Claim links, Security headers; spec
//! p1/09b → Forced change at sign-in, End-session, Sign-out confirmation; kn-dev spec p5/02 →
//! Tenant pages): the seeded templates (`templates/`), rendered with autoescaping, and the headers
//! every page sends. Every tenant page is drawn per request from the tenant's sign-in data
//! ([`read`]): its theme ([`theme`]) and its copy ([`copy`]), else the built-in look and the
//! packaged copy. The sign-in page lists the tenant's methods. Error pages show no request value
//! (finding 19).

pub mod branding;
pub mod copy;
pub mod read;
pub mod theme;

pub use branding::{Branding, branding_node, discovery_node};

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use minijinja::{Environment, Value, context};
use serde::Serialize;

use crate::core_client::sign_in::{SignInData, SignInMethod};
use crate::util::sha256;
use copy::{Key, Message, Texts};
use theme::Look;

const STYLE: &str = include_str!("../templates/style.css");
const CLAIM_SCRIPT: &str = include_str!("../templates/claim.js");
const SIGNIN: &str = include_str!("../templates/signin.html");
const MESSAGE: &str = include_str!("../templates/message.html");
const CLAIM: &str = include_str!("../templates/claim.html");
const CHANGE_PASSWORD: &str = include_str!("../templates/change-password.html");
const SIGN_OUT: &str = include_str!("../templates/sign-out.html");
const BRAND: &str = include_str!("../templates/brand.html");
const FEDERATION_CONFIRM: &str = include_str!("../templates/federation-confirm.html");
const FORGOT: &str = include_str!("../templates/forgot.html");
const VERIFY_EMAIL: &str = include_str!("../templates/verify-email.html");
const MAGIC_LINK: &str = include_str!("../templates/magic-link.html");
const MFA_CHALLENGE: &str = include_str!("../templates/mfa-challenge.html");
const MFA_ENROL: &str = include_str!("../templates/mfa-enrol.html");
const MFA_CODES: &str = include_str!("../templates/mfa-codes.html");
const CONSENT: &str = include_str!("../templates/consent.html");
const ASSIGNMENT_PICKER: &str = include_str!("../templates/assignment-picker.html");

/// The templates, by name.
const TEMPLATES: [(&str, &str); 15] = [
    ("forgot.html", FORGOT),
    ("verify-email.html", VERIFY_EMAIL),
    ("signin.html", SIGNIN),
    ("message.html", MESSAGE),
    ("claim.html", CLAIM),
    ("change-password.html", CHANGE_PASSWORD),
    ("sign-out.html", SIGN_OUT),
    ("brand.html", BRAND),
    ("federation-confirm.html", FEDERATION_CONFIRM),
    ("magic-link.html", MAGIC_LINK),
    ("mfa-challenge.html", MFA_CHALLENGE),
    ("mfa-enrol.html", MFA_ENROL),
    ("mfa-codes.html", MFA_CODES),
    ("consent.html", CONSENT),
    ("assignment-picker.html", ASSIGNMENT_PICKER),
];

/// The sign-in error page's title.
pub const SIGN_IN_ERROR: Key = Key("module.kn-identity.error.title");
/// The 503 page's title.
pub const UNAVAILABLE: Key = Key("module.kn-identity.unavailable.title");
/// The 503 page's text.
pub const UNAVAILABLE_TEXT: Key = Key("module.kn-identity.unavailable.text");
/// The claim page's refusal title.
pub const LINK_EXPIRED: Key = Key("module.kn-identity.claim.expired.title");
/// The claim page's refusal text.
pub const LINK_EXPIRED_TEXT: Key = Key("module.kn-identity.claim.expired.text");
/// The claim success page's title.
pub const PASSWORD_SET_TITLE: Key = Key("module.kn-identity.claim.done.title");
/// The claim page's success text.
pub const PASSWORD_SET: Key = Key("module.kn-identity.claim.done.text");
/// The claim success page's link.
pub const CONTINUE_TO_SIGN_IN: Key = Key("module.kn-identity.claim.done.link");
/// The reset success text (kn-dev spec p5/03 → The reset, step 6).
pub const RESET_DONE: Key = Key("module.kn-identity.reset.done");
/// The expired page's way to a new link (C8).
pub const RESET_AGAIN: Key = Key("module.kn-identity.reset.again");
/// The "Check your email" text: `{email}` and `{minutes}`.
pub const RESET_SENT: Key = Key("module.kn-identity.reset.sent.body");
/// The verification landing's title.
pub const VERIFY_HEADING: Key = Key("module.kn-identity.verify.heading");
/// The verification success text.
pub const VERIFY_DONE: Key = Key("module.kn-identity.verify.done");
/// The verification refusal text.
pub const VERIFY_EXPIRED: Key = Key("module.kn-identity.verify.expired");
/// The verification success link.
pub const VERIFY_CONTINUE: Key = Key("module.kn-identity.verify.continue");
/// The "Not found" page's title and text (a disabled forgot-password page).
pub const NOT_FOUND: Key = Key("module.kn-identity.error.not-found");
/// The text of a mismatched confirmation.
pub const PASSWORDS_DIFFER: Key = Key("module.kn-identity.change-password.passwords-differ");
/// The text of a failed current-password check (spec p1/09b → Password change).
pub const CURRENT_PASSWORD_INCORRECT: Key = Key("module.kn-identity.change-password.current-incorrect");
/// The text of a new password that equals the current one.
pub const PASSWORD_REUSED: Key = Key("module.kn-identity.change-password.reused");
/// The text of a set refused at `identity.password.history-refusal-limit` (kn-dev spec p5/04 C6).
pub const TOO_MANY_ATTEMPTS: Key = Key("module.kn-identity.change-password.too-many");
/// The change form's notice for an expired password (kn-dev spec p5/04 C8).
pub const PASSWORD_EXPIRED_NOTICE: Key = Key("module.kn-identity.change-password.expired");
/// The text of a rehash-guard miss (spec p1/09b finding 14).
pub const PASSWORD_CHANGED_MEANWHILE: Key = Key("module.kn-identity.change-password.changed-meanwhile");
/// The end-session error page's title (spec p1/09b → End-session).
pub const SIGN_OUT_ERROR: Key = Key("module.kn-identity.sign-out.error.title");
/// The signed-out page's title.
pub const SIGNED_OUT: Key = Key("module.kn-identity.sign-out.done.title");
/// The signed-out page's text.
pub const SIGNED_OUT_TEXT: Key = Key("module.kn-identity.sign-out.done.text");
/// The text of a sign-out whose purge or commit failed (`503`, Q12).
pub const SIGN_OUT_UNFINISHED: Key = Key("module.kn-identity.sign-out.error.unfinished");
/// The sign-out confirmation's title (spec p1/09b → Sign-out confirmation, C20).
pub const SIGN_OUT_CONFIRM: Key = Key("module.kn-identity.sign-out.title");
/// The sign-out confirmation's question.
pub const SIGN_OUT_QUESTION: Key = Key("module.kn-identity.sign-out.question");
/// A method's label when its row has none: `module.kn-identity.sign-in.method.<kind>`.
pub const METHOD_LABEL_PREFIX: &str = "module.kn-identity.sign-in.method.";
/// An `oidc` method's label when its row has none: "Continue with {provider}" (kn-dev spec p5/06).
pub const OIDC_LABEL: Key = Key("module.kn-identity.sign-in.method.oidc");
/// The notice after a failed federated sign-in (`#federation-failed`, R9): one text for every
/// reason.
pub const FEDERATION_FAILED: Key = Key("module.kn-identity.sign-in.federation-failed");
/// The confirmation page's text, `{email}` the user's masked email (C12).
pub const FEDERATION_CONFIRM_TEXT: Key = Key("module.kn-identity.federation.confirm.text");
/// The challenge's and the enrolment's wrong-code text (kn-dev spec p5/05 C7, C8).
pub const MFA_WRONG_CODE: Key = Key("module.kn-identity.mfa.wrong-code");
/// The challenge's lock text (C7).
pub const MFA_LOCKED: Key = Key("module.kn-identity.mfa.locked");
/// A wrong recovery code (C7).
pub const MFA_RECOVERY_WRONG: Key = Key("module.kn-identity.mfa.recovery-wrong");
/// No recovery code left (C7).
pub const MFA_RECOVERY_NONE: Key = Key("module.kn-identity.mfa.recovery-none");
/// The "Sign-in error" text after too many wrong enrolment codes (C8).
pub const MFA_ENROL_TOO_MANY: Key = Key("module.kn-identity.mfa.enrol-too-many");

/// "Check your email" (kn-dev spec p5/10 → The request, step 4).
pub const MAGIC_LINK_SENT_HEADING: Key = Key("module.kn-identity.magic-link.sent.heading");
/// The sent page's text: `{email}` as typed, `{minutes}` the link's TTL.
pub const MAGIC_LINK_SENT_BODY: Key = Key("module.kn-identity.magic-link.sent.body");
/// The landing's heading, "Sign in to {tenant}".
pub const MAGIC_LINK_CONTINUE_HEADING: Key = Key("module.kn-identity.magic-link.continue.heading");
/// The other-browser confirmation's heading, `{email}` masked (redeem step 4).
pub const MAGIC_LINK_CONFIRM_HEADING: Key = Key("module.kn-identity.magic-link.confirm.heading");
/// The other-browser confirmation's text.
pub const MAGIC_LINK_CONFIRM_BODY: Key = Key("module.kn-identity.magic-link.confirm.body");
/// The refused redeem's text (redeem step 2).
pub const MAGIC_LINK_EXPIRED: Key = Key("module.kn-identity.magic-link.expired");
/// "You are signed in" (redeem step 6, no shell base).
pub const MAGIC_LINK_SIGNED_IN: Key = Key("module.kn-identity.magic-link.signed-in");

/// A notice of the sign-in page's magic-link section (kn-dev spec p5/10 → The request).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MagicLinkNotice {
    /// None.
    #[default]
    None,
    /// `#magic-link-failed`: the method is not enabled (step 2).
    Failed,
    /// `#magic-link-invalid`: the address is malformed (step 3).
    Invalid,
}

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

/// The templates, parsed once, and the CSP hashes of the inline style and script; per request, the
/// tenant's copy and look ([`Pages::for_tenant`], [`Pages::for_data`]).
#[derive(Clone, Debug)]
pub struct Pages {
    env: Environment<'static>,
    style: &'static str,
    style_hash: String,
    script: &'static str,
    script_hash: String,
    texts: Texts,
    look: Look,
    theme_hash: Option<String>,
    /// The node the sign-in data was resolved at (kn-dev spec p9/08 R14), `None` for the root.
    node: Option<uuid::Uuid>,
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
    /// `<path of I>/federation/start`: an `oidc` section's form (kn-dev spec p5/06).
    pub start_action: &'a str,
    /// After a failed federated sign-in: the method's name, for `#federation-failed` (kn-dev
    /// spec p5/06).
    pub federation_failed: Option<&'a str>,
    /// After a federated sign-in that ended on a `PENDING_ACTIVATION` user: `#federation-pending`
    /// (kn-dev spec p5/07 C9).
    pub federation_pending: bool,
    /// `<path of I>/magic-link`: a `magic-link` section's form (kn-dev spec p5/10).
    pub magic_link_action: &'a str,
    /// A magic-link notice after a refused request (kn-dev spec p5/10).
    pub magic_link: MagicLinkNotice,
    /// `#forgot-password`'s `I/forgot-password?auth_request=<id>`, or `""` when
    /// `identity.password-reset.enabled` is false (kn-dev spec p5/03).
    pub forgot_url: &'a str,
    /// `#password-reset-notice`: this request resumes after a reset (kn-dev spec p5/03 C5).
    pub password_reset: bool,
    /// After an MFA step whose completion found the account changed (kn-dev spec p5/05 C6):
    /// "Your account changed meanwhile. Sign in again."
    pub changed: bool,
    /// (kn-dev spec p9/09 R21) `<path of I>/federation/discover`: `form#home-realm` is shown when
    /// it is not `""` (the tenant has a discoverable email domain).
    pub home_realm_action: &'a str,
    /// (R21) `#home-realm-none`: a discovery found no method.
    pub home_realm_none: bool,
}

/// The forgot-password page's values (kn-dev spec p5/03 → The request).
#[derive(Debug, Default)]
pub struct ForgotForm<'a> {
    /// `<path of I>/forgot-password`.
    pub action: &'a str,
    /// The pending request, kept in a hidden field.
    pub auth_request: Option<&'a str>,
    /// The typed address, echoed (autoescaped).
    pub email: &'a str,
    /// `#forgot-invalid`.
    pub invalid: bool,
    /// The back link: the sign-in page of the pending request, or the shell's sign-in.
    pub back: Option<&'a str>,
}

/// An MFA page's form values (kn-dev spec p5/05 C7, C8).
#[derive(Debug, Default)]
pub struct MfaForm<'a> {
    /// The form's own action: `I/mfa/challenge`, `I/mfa/enrol` or `I/mfa/continue`.
    pub action: &'a str,
    /// `I/mfa/recovery` (the challenge only).
    pub recovery_action: &'a str,
    /// `I/mfa/cancel`.
    pub cancel_action: &'a str,
    /// The ticket (`mfa_request`).
    pub mfa_request: &'a str,
    /// The failure text, if any.
    pub error: Option<Key>,
}

/// The link confirmation's values (kn-dev spec p5/06 C12).
#[derive(Debug, Default)]
pub struct ConfirmForm<'a> {
    /// `<path of I>/federation/confirm`.
    pub action: &'a str,
    /// The link request (`link_request`).
    pub link_request: &'a str,
    /// The user's email, masked.
    pub email: &'a str,
    /// Show the failure text.
    pub failed: bool,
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
    /// The failure texts, if any (joined by `; `): fixed texts and the rule messages, never a
    /// request value.
    pub error: &'a [Message],
    /// The password expired (kn-dev spec p5/04 C8): the notice says so instead of "You must
    /// change your password before continuing.".
    pub expired: bool,
}

/// The picker's values (kn-dev spec p9/02 R12).
#[derive(Debug)]
pub struct PickerForm<'a> {
    /// `<path of I>/assignment-picker`.
    pub action: &'a str,
    /// The picker request id (`assignment_request`).
    pub request: &'a str,
    /// The signed-in user's email.
    pub email: &'a str,
    /// One row per live assignment, in core's order.
    pub rows: &'a [PickerRow],
    /// The `form-action` source of the grant's redirect URI: the post's `303` may go there.
    pub redirect_target: &'a str,
}

/// One row of the picker: `<input type="radio" name="org_assignment" value="…">`.
#[derive(Clone, Debug, serde::Serialize)]
pub struct PickerRow {
    /// The assignment id.
    pub id: String,
    /// The node's name.
    pub node: String,
    /// The node type's `displayName`.
    pub node_type: String,
    /// The profile's name.
    pub profile: String,
    /// The sign-in method allows it (R33); else it is shown disabled.
    pub allowed: bool,
    /// (kn-dev spec p9/09 R28) A disabled row's "Sign in another way to use this" link:
    /// `I/assignment-picker/other?request=<id>&assignment=<id>`.
    pub other: String,
}

/// The consent page's values (kn-dev spec p5/09 C7).
#[derive(Debug)]
pub struct ConsentForm<'a> {
    /// `<path of I>/consent`.
    pub action: &'a str,
    /// The consent request id (`request`).
    pub request: &'a str,
    /// The app's `displayName`, else its `name`.
    pub app_name: &'a str,
    /// The app's `description`.
    pub description: Option<&'a str>,
    /// The signed-in user's email.
    pub email: &'a str,
    /// Where the browser goes back to.
    pub destination: crate::consent::Destination,
    /// The requested scopes, new ones first.
    pub scopes: &'a [ConsentScope],
    /// A URL client's publisher: the ASCII host of its `client_id` (kn-dev spec p8/07 C12).
    pub publisher: Option<&'a str>,
    /// The resource the request asks to act through (kn-dev spec p8/07 C12).
    pub resource: Option<ConsentResource>,
}

/// The resource line of the consent page (kn-dev spec p8/07 C12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentResource {
    /// The module's title.
    pub title: String,
    /// The tenant's slug (the copy fills `{tenant}` with the tenant's name).
    pub tenant: String,
}

/// One scope of the consent page: `<li data-scope="…" data-new="true|false">`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConsentScope {
    /// The scope.
    pub scope: String,
    /// Its copy key (`consent.scope.<scope>`, one of [`CONSENT_SCOPE_KEYS`]).
    pub key: String,
    /// Not approved before.
    pub new: bool,
}

/// The copy key of each scope the consent page lists (kn-dev spec p5/09 C7).
pub const CONSENT_SCOPE_KEYS: [&str; 4] = [
    "consent.scope.openid",
    "consent.scope.profile",
    "consent.scope.email",
    "consent.scope.api",
];

impl ConsentScope {
    /// The row of `scope`; `new` when the user never approved it.
    pub fn new(scope: &str, new: bool) -> Self {
        Self {
            scope: scope.to_owned(),
            key: format!("consent.scope.{scope}"),
            new,
        }
    }
}

/// The consent page's heading: "{app} wants to access your {tenant} account".
pub const CONSENT_HEADING: Key = Key("module.kn-identity.consent.heading");
/// "published by" beside a URL client's name (kn-dev spec p8/07 C12).
pub const CONSENT_PUBLISHER_BY: Key = Key("module.kn-identity.consent.publisher.by");
/// The notice that a URL client's name is its publisher's own claim, with `{host}`.
pub const CONSENT_PUBLISHER_NOTICE: Key = Key("module.kn-identity.consent.publisher.notice");
/// "Act as you through {title} in {tenant}: …" (kn-dev spec p8/07 C12).
pub const CONSENT_RESOURCE_ACT: Key = Key("module.kn-identity.consent.resource.act");

/// One section of the sign-in page.
#[derive(Debug, Serialize)]
struct Section {
    name: String,
    kind: String,
    label: String,
}

/// The origins the sign-in page's forms may navigate to (Chromium applies `form-action` to every
/// redirect of a form navigation, finding 15): the client's, and each shown `oidc` method's
/// authorization endpoint (the start answers `303` there).
fn form_origins(methods: &[SignInMethod], redirect_origin: &str) -> String {
    let mut origins = vec![redirect_origin.to_owned()];
    for m in methods.iter().filter(|m| m.is_served()) {
        if let Some(oidc) = &m.oidc {
            let origin = crate::oidc::signin::origin_of(&oidc.authorization_endpoint);
            if !origin.is_empty() && origin != "null" && !origins.contains(&origin) {
                origins.push(origin);
            }
        }
    }
    origins.join(" ")
}

impl Default for Pages {
    fn default() -> Self {
        Self::new()
    }
}

impl Pages {
    /// Parses the seeded templates: the built-in look and the packaged copy, no tenant.
    pub fn new() -> Self {
        let mut env = Environment::new();
        for (name, source) in TEMPLATES {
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
            texts: Texts::packaged(None),
            look: Look::built_in(),
            theme_hash: None,
            node: None,
        }
        .with(None, Texts::packaged(None), Look::built_in())
    }

    /// A known tenant's pages with the built-in look and the packaged copy: the fallback when its
    /// sign-in data cannot be read. The environment clones share parsed templates but globals
    /// stay local; HTML autoescaping remains on.
    pub fn for_tenant(&self, name: &str) -> Self {
        self.with(Some(name), Texts::packaged(Some(name)), Look::built_in())
    }

    /// A tenant's pages drawn from its sign-in data: its theme and its copy. The data's brand name
    /// (kn-dev spec p9/08 R16: `ui.brand.name` at the branding node) stands in for the tenant's
    /// `name` everywhere a page names it: the `<title>`, the logo's `alt`, the name shown without
    /// a logo and every `{tenant}` of the copy.
    pub fn for_data(&self, name: &str, data: &SignInData) -> Self {
        let name = data.brand_name().unwrap_or(name);
        let look = data.theme.as_ref().map(Look::of).unwrap_or_default();
        let texts = Texts::of(&data.locale, data.messages.clone(), Some(name));
        let mut pages = self.with(Some(name), texts, look);
        pages.node = data.org_node_id;
        pages
    }

    /// The node these pages are branded by, as core resolved it (`None`: the root): what a page
    /// outside an authorization carries on to its form's action (kn-dev spec p9/08 R15 (c)).
    pub fn node(&self) -> Option<uuid::Uuid> {
        self.node
    }

    fn with(&self, name: Option<&str>, texts: Texts, look: Look) -> Self {
        let mut pages = self.clone();
        pages.node = None;
        pages.env.add_global("lang", texts.lang().to_owned());
        pages.env.add_global("t", Value::from_serialize(texts.table()));
        pages.env.add_global("color_scheme", look.color_scheme);
        pages
            .env
            .add_global("theme_style", look.style.clone().map_or(Value::UNDEFINED, Value::from));
        match name {
            Some(name) => pages.env.add_global("tenant_name", name.to_owned()),
            None => pages.env.add_global("tenant_name", Value::UNDEFINED),
        }
        let logo = look.logo.as_ref().map(|logo| {
            context! { src => logo.src.clone(), dark_source => logo.dark_source.clone() }
        });
        let brand = pages.render("brand.html", context! { logo });
        pages.env.add_global("brand", Value::from_safe_string(brand));
        pages.theme_hash = look.style.as_deref().map(csp_hash);
        pages.texts = texts;
        pages.look = look;
        pages
    }

    /// `key`'s text in this page's copy.
    pub fn text(&self, key: Key) -> String {
        self.texts.text(key.0)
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
        let style = match &self.theme_hash {
            Some(theme) => format!("'self' {} {theme}", self.style_hash),
            None => format!("'self' {}", self.style_hash),
        };
        let img = match &self.look.logo {
            Some(logo) => logo.origins.join(" "),
            None => "'none'".to_owned(),
        };
        format!(
            "default-src 'none'; style-src {style}; img-src {img}; {script}; base-uri 'none'; frame-ancestors 'none'; form-action {action}"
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

    /// The sections of `methods` the sign-in page shows: every enabled method of a served kind,
    /// whatever its `userTypes` (kn-dev spec p5/10 D1: nobody is identified before sign-in, and
    /// each method checks the user it finds), by `position`, then `name`. A label row
    /// (`label.auth-methods.<name>.label`) translates the label; a row without one shows the
    /// kind's packaged copy.
    fn sections(&self, methods: &[SignInMethod]) -> Vec<Section> {
        let mut shown: Vec<&SignInMethod> = methods.iter().filter(|m| m.is_served()).collect();
        shown.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.name.cmp(&b.name)));
        shown
            .into_iter()
            .map(|m| Section {
                name: m.name.clone(),
                kind: m.kind.clone(),
                label: self.method_label(m),
            })
            .collect()
    }

    /// A method's label: its label row, else the row's label, else the kind's packaged copy (an
    /// `oidc` method's names its provider's `displayName`).
    pub fn method_label(&self, m: &SignInMethod) -> String {
        self.texts
            .data(&format!("label.auth-methods.{}.label", m.name))
            .map(str::to_owned)
            .or_else(|| m.label.clone())
            .unwrap_or_else(|| match &m.oidc {
                Some(oidc) => self.texts.message(&Message::with(
                    OIDC_LABEL,
                    vec![("provider", oidc.display_name.clone())],
                )),
                None => self.texts.text(&format!("{METHOD_LABEL_PREFIX}{}", m.kind)),
            })
    }

    /// The sign-in page (`200`): one section per offered method of `methods` (the sign-in data's),
    /// the password section holding 09a's form; `#no-method` when none is offered.
    pub fn sign_in(&self, methods: &[SignInMethod], form: &SignInForm<'_>, redirect_origin: &str) -> Response {
        self.sign_in_with(methods, &[], form, redirect_origin)
    }

    /// [`Self::sign_in`] of a tenant's sign-in data (kn-dev spec p9/09 R20, R21): the methods on
    /// the discovery path ([`crate::core_client::sign_in::SignInData::page_methods`]). With the
    /// discovery form, a post may redirect to any enabled `oidc` method's provider, so every
    /// one's origin joins `form-action`.
    pub fn sign_in_data(
        &self,
        data: &crate::core_client::sign_in::SignInData,
        form: &SignInForm<'_>,
        redirect_origin: &str,
    ) -> Response {
        let discoverable: &[SignInMethod] = if form.home_realm_action.is_empty() {
            &[]
        } else {
            &data.methods
        };
        self.sign_in_with(&data.page_methods(), discoverable, form, redirect_origin)
    }

    fn sign_in_with(
        &self,
        methods: &[SignInMethod],
        discoverable: &[SignInMethod],
        form: &SignInForm<'_>,
        redirect_origin: &str,
    ) -> Response {
        let federation_failed = form.federation_failed.map(|name| {
            let method = methods
                .iter()
                .find(|m| m.name == name)
                .map_or_else(|| name.to_owned(), |m| self.method_label(m));
            self.texts
                .message(&Message::with(FEDERATION_FAILED, vec![("method", method)]))
        });
        let html = self.render(
            "signin.html",
            context! {
                style => self.style,
                methods => self.sections(methods),
                action => form.action,
                start_action => form.start_action,
                auth_request => form.auth_request,
                authorize_url => form.authorize_url,
                login_hint => form.login_hint,
                failed => form.failed,
                expired => form.expired,
                federation_failed,
                federation_pending => form.federation_pending,
                forgot_url => (!form.forgot_url.is_empty()).then_some(form.forgot_url),
                password_reset => form.password_reset,
                magic_link_action => form.magic_link_action,
                magic_link_failed => form.magic_link == MagicLinkNotice::Failed,
                magic_link_invalid => form.magic_link == MagicLinkNotice::Invalid,
                changed => form.changed,
                home_realm_action => (!form.home_realm_action.is_empty()).then_some(form.home_realm_action),
                home_realm_none => form.home_realm_none,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(form_origins(&[methods, discoverable].concat(), redirect_origin)),
        )
    }

    /// The link confirmation (`200`; kn-dev spec p5/06 C12): one password field, the user's
    /// masked email. Its `form-action` is `'self'` and the client's origin: a confirmed link
    /// redirects to the client.
    pub fn federation_confirm(&self, form: &ConfirmForm<'_>, redirect_origin: &str) -> Response {
        let text = self.texts.message(&Message::with(
            FEDERATION_CONFIRM_TEXT,
            vec![("email", form.email.to_owned())],
        ));
        let html = self.render(
            "federation-confirm.html",
            context! {
                style => self.style,
                action => form.action,
                link_request => form.link_request,
                text,
                failed => form.failed,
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
        let error = (!form.error.is_empty()).then(|| {
            form.error
                .iter()
                .map(|m| self.texts.message(m))
                .collect::<Vec<_>>()
                .join("; ")
        });
        let html = self.render(
            "change-password.html",
            context! {
                style => self.style,
                action => form.action,
                change_request => form.change_request,
                authorize_url => form.authorize_url,
                error,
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

    /// The MFA challenge (`200`; kn-dev spec p5/05 C7): the TOTP form (unless the seed cannot be
    /// read, `totp: false`), the recovery form behind a `<details>` toggle, the Cancel form. Like
    /// the change form, its `form-action` is `'self'` and the client's origin.
    pub fn mfa_challenge(
        &self,
        form: &MfaForm<'_>,
        totp: bool,
        recovery_open: bool,
        redirect_origin: &str,
    ) -> Response {
        let html = self.render(
            "mfa-challenge.html",
            context! {
                style => self.style,
                action => form.action,
                recovery_action => form.recovery_action,
                cancel_action => form.cancel_action,
                mfa_request => form.mfa_request,
                error => form.error.map(|key| self.text(key)),
                totp,
                recovery_open,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(redirect_origin.to_owned()),
        )
    }

    /// The enrolment page (`200`; C8): the inline SVG QR code of `uri`, the seed's base32 text in
    /// `#mfa-secret`, the URI in `#mfa-uri`'s `href`, the code form and the Cancel form.
    pub fn mfa_enrol(&self, form: &MfaForm<'_>, secret: &str, uri: &str, redirect_origin: &str) -> Response {
        let qr = crate::mfa::qr::svg(uri).unwrap_or_default();
        let html = self.render(
            "mfa-enrol.html",
            context! {
                style => self.style,
                action => form.action,
                cancel_action => form.cancel_action,
                mfa_request => form.mfa_request,
                error => form.error.map(|key| self.text(key)),
                qr => Value::from_safe_string(qr),
                secret,
                uri,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(redirect_origin.to_owned()),
        )
    }

    /// The recovery codes page (`200`; C8): the codes in `<ol id="recovery-codes">`, a "Download
    /// codes" link whose `data:` URI the server builds (no script), the continue form and the
    /// Cancel form.
    pub fn mfa_codes(&self, form: &MfaForm<'_>, codes: &[String], redirect_origin: &str) -> Response {
        let text = codes.join("\n");
        let download = format!(
            "data:text/plain;charset=utf-8,{}",
            percent_encoding::utf8_percent_encode(&format!("{text}\n"), percent_encoding::NON_ALPHANUMERIC)
        );
        let html = self.render(
            "mfa-codes.html",
            context! {
                style => self.style,
                action => form.action,
                cancel_action => form.cancel_action,
                mfa_request => form.mfa_request,
                codes,
                download,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(redirect_origin.to_owned()),
        )
    }

    /// The consent page (`200`; kn-dev spec p5/09 C7): the app, the tenant, the signed-in user,
    /// the scopes (new first, marked) and where the browser goes back to, and one form with the
    /// `approve` and `deny` buttons. Its `form-action` is `'self'` and the redirect URI's origin
    /// (or private-use scheme): the decision's `303` goes there.
    pub fn consent(&self, form: &ConsentForm<'_>, redirect_target: &str) -> Response {
        let heading = self
            .texts
            .message(&Message::with(CONSENT_HEADING, vec![("app", form.app_name.to_owned())]));
        let (device, destination) = match &form.destination {
            crate::consent::Destination::Site(site) => (false, site.clone()),
            crate::consent::Destination::Device(what) => (true, what.clone()),
        };
        let publisher_notice = form.publisher.map(|host| {
            self.texts.message(&Message::with(
                CONSENT_PUBLISHER_NOTICE,
                vec![("host", host.to_owned())],
            ))
        });
        let resource_line = form.resource.as_ref().map(|r| {
            self.texts
                .message(&Message::with(CONSENT_RESOURCE_ACT, vec![("title", r.title.clone())]))
        });
        let html = self.render(
            "consent.html",
            context! {
                style => self.style,
                action => form.action,
                request => form.request,
                app_name => form.app_name,
                description => form.description,
                email => form.email,
                heading,
                scopes => form.scopes,
                device,
                destination,
                publisher => form.publisher,
                publisher_notice,
                resource_line,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(redirect_target.to_owned()),
        )
    }

    /// The picker (`200`; kn-dev spec p9/02 R12): one row per live assignment, the node, its
    /// type and the profile; a row the sign-in method does not allow is disabled. Its one form,
    /// `form#assignment-picker`, posts `org_assignment` and `assignment_request`; its
    /// `form-action` is `'self'` and the redirect URI's origin.
    pub fn assignment_picker(&self, form: &PickerForm<'_>) -> Response {
        let html = self.render(
            "assignment-picker.html",
            context! {
                style => self.style,
                action => form.action,
                request => form.request,
                email => form.email,
                rows => form.rows,
            },
        );
        self.page(
            StatusCode::OK,
            html,
            false,
            &FormAction::SelfAnd(form.redirect_target.to_owned()),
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

    fn message(&self, status: StatusCode, title: Key, message: Key, link: Option<(&str, Key)>) -> Response {
        self.message_page(status, title, message, link, false)
    }

    /// A page with no form: an error (`p#error`) or, with `info`, a notice (`p#message`).
    fn message_page(
        &self,
        status: StatusCode,
        title: Key,
        message: Key,
        link: Option<(&str, Key)>,
        info: bool,
    ) -> Response {
        let (link, link_text) = match link {
            Some((url, text)) => (Some(url), Some(self.text(text))),
            None => (None, None),
        };
        let html = self.render(
            "message.html",
            context! {
                style => self.style,
                title => self.text(title),
                message => self.text(message),
                link,
                link_text,
                info,
            },
        );
        self.page(status, html, false, &FormAction::None)
    }

    /// The "Sign-in error" page (`400`). `message` is fixed text, never a request value.
    pub fn sign_in_error(&self, message: Key) -> Response {
        self.message(StatusCode::BAD_REQUEST, SIGN_IN_ERROR, message, None)
    }

    /// The "temporarily unavailable" page (`503`, `Retry-After`).
    pub fn unavailable(&self) -> Response {
        let mut response = self.message(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE, UNAVAILABLE_TEXT, None);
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
    pub fn sign_out_error(&self, message: Key) -> Response {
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
    pub fn claim(&self, status: StatusCode, action: &str, token: &str, errors: &[Message]) -> Response {
        let errors: Vec<String> = errors.iter().map(|m| self.texts.message(m)).collect();
        let html = self.render(
            "claim.html",
            context! { style => self.style, script => self.script, action, token, errors },
        );
        self.page(status, html, true, &FormAction::SelfOnly)
    }

    /// The "Link expired" page (`400`), with "Request a new link" to `forgot` (kn-dev spec p5/03
    /// C8) when given.
    pub fn link_expired(&self) -> Response {
        self.message(StatusCode::BAD_REQUEST, LINK_EXPIRED, LINK_EXPIRED_TEXT, None)
    }

    /// The claim page's "Link expired" page (`400`) with the way to a new link.
    pub fn link_expired_with(&self, forgot: &str) -> Response {
        self.notice(Notice {
            status: StatusCode::BAD_REQUEST,
            title: LINK_EXPIRED,
            message: self.text(LINK_EXPIRED_TEXT),
            message_id: None,
            link: Some((forgot, RESET_AGAIN, "request-new-link")),
            info: false,
            tokens: None,
        })
    }

    /// The forgot-password page (`200`): the form, or after a post the "Check your email" page.
    pub fn forgot(&self, form: &ForgotForm<'_>, sent: Option<(&str, u64)>) -> Response {
        let sent = sent.map(|(email, minutes)| {
            self.texts.message(&Message::with(
                RESET_SENT,
                vec![("email", email.to_owned()), ("minutes", minutes.to_string())],
            ))
        });
        let html = self.render(
            "forgot.html",
            context! {
                style => self.style,
                action => form.action,
                auth_request => form.auth_request,
                email => form.email,
                invalid => form.invalid,
                back => form.back,
                sent,
            },
        );
        self.page(StatusCode::OK, html, false, &FormAction::SelfOnly)
    }

    /// The "Not found" page (`404`): `I/forgot-password` while recovery is off.
    pub fn not_found(&self) -> Response {
        self.message(StatusCode::NOT_FOUND, NOT_FOUND, NOT_FOUND, None)
    }

    /// A reset's success page (`200`): `#continue` to `continue_url` (the pending request or the
    /// shell's sign-in), and `#tokens-notice` with the shell's tokens page.
    pub fn password_reset(&self, continue_url: Option<&str>, tokens: Option<&str>) -> Response {
        self.notice(Notice {
            status: StatusCode::OK,
            title: PASSWORD_SET_TITLE,
            message: self.text(RESET_DONE),
            message_id: None,
            link: continue_url.map(|url| (url, CONTINUE_TO_SIGN_IN, "continue")),
            info: true,
            tokens: Some(tokens),
        })
    }

    /// The verification landing (`200`): one form with the hidden token and one button; the
    /// page's script copies the fragment into the form, and only the button posts.
    pub fn verify_email(&self, action: &str, token: &str) -> Response {
        let html = self.render(
            "verify-email.html",
            context! { style => self.style, script => self.script, action, token },
        );
        self.page(StatusCode::OK, html, true, &FormAction::SelfOnly)
    }

    /// `#email-verified` (`200`), with "Continue" to the shell when set.
    pub fn email_verified(&self, continue_url: Option<&str>) -> Response {
        self.notice(Notice {
            status: StatusCode::OK,
            title: VERIFY_HEADING,
            message: self.text(VERIFY_DONE),
            message_id: Some("email-verified"),
            link: continue_url.map(|url| (url, VERIFY_CONTINUE, "continue")),
            info: true,
            tokens: None,
        })
    }

    /// `#verify-email-expired` (`400`): one page for every refused verification.
    pub fn verify_expired(&self) -> Response {
        self.notice(Notice {
            status: StatusCode::BAD_REQUEST,
            title: VERIFY_HEADING,
            message: self.text(VERIFY_EXPIRED),
            message_id: Some("verify-email-expired"),
            link: None,
            info: false,
            tokens: None,
        })
    }

    fn notice(&self, notice: Notice<'_>) -> Response {
        let (link, link_text, link_id) = match notice.link {
            Some((url, text, id)) => (Some(url), Some(self.text(text)), Some(id)),
            None => (None, None, None),
        };
        let html = self.render(
            "message.html",
            context! {
                style => self.style,
                title => self.text(notice.title),
                message => notice.message,
                message_id => notice.message_id,
                link,
                link_text,
                link_id,
                info => notice.info,
                tokens => notice.tokens.is_some(),
                tokens_link => notice.tokens.flatten(),
            },
        );
        self.page(notice.status, html, false, &FormAction::None)
    }

    /// "Check your email" (`200`; kn-dev spec p5/10 → The request, step 4): the address as typed
    /// (autoescaped), the TTL in minutes and a link back to the sign-in page. One answer for every
    /// address.
    pub fn magic_link_sent(&self, email: &str, minutes: u64, back: Option<&str>) -> Response {
        let text = self.texts.message(&Message::with(
            MAGIC_LINK_SENT_BODY,
            vec![("email", email.to_owned()), ("minutes", minutes.to_string())],
        ));
        let html = self.render(
            "magic-link.html",
            context! {
                style => self.style,
                mode => "sent",
                heading => self.text(MAGIC_LINK_SENT_HEADING),
                text,
                link => back,
            },
        );
        self.page(StatusCode::OK, html, false, &FormAction::None)
    }

    /// The landing (`200`; kn-dev spec p5/10 → `GET I/magic-link/continue`): one form posting the
    /// token, which the page's one hashed script copies from the fragment, and `csrf`. Its
    /// `form-action` is `'self'` and `redirect_origins` (space-separated), where the redeem may
    /// redirect: the shell and the clients a resumed request ends at.
    pub fn magic_link_continue(&self, action: &str, csrf: &str, redirect_origins: &str) -> Response {
        let html = self.render(
            "magic-link.html",
            context! {
                style => self.style,
                script => self.script,
                mode => "continue",
                heading => self.text(MAGIC_LINK_CONTINUE_HEADING),
                action,
                token => "",
                csrf,
            },
        );
        let form_action = if redirect_origins.is_empty() {
            FormAction::SelfOnly
        } else {
            FormAction::SelfAnd(redirect_origins.to_owned())
        };
        self.page(StatusCode::OK, html, true, &form_action)
    }

    /// "Continue as {masked email}" (`200`; redeem step 4): the landing's form again, with the
    /// token and the one-time `confirm`. Its `form-action` is `'self'` and `redirect_origin`, where
    /// the confirmed post may redirect (the issuer's own origin, or the shell's).
    pub fn magic_link_confirm(
        &self,
        action: &str,
        token: &str,
        csrf: &str,
        confirm: &str,
        masked: &str,
        redirect_origin: Option<&str>,
    ) -> Response {
        let heading = self.texts.message(&Message::with(
            MAGIC_LINK_CONFIRM_HEADING,
            vec![("email", masked.to_owned())],
        ));
        let html = self.render(
            "magic-link.html",
            context! {
                style => self.style,
                mode => "confirm",
                heading,
                text => self.text(MAGIC_LINK_CONFIRM_BODY),
                action,
                token,
                csrf,
                confirm,
            },
        );
        let form_action = match redirect_origin {
            Some(origin) => FormAction::SelfAnd(origin.to_owned()),
            None => FormAction::SelfOnly,
        };
        self.page(StatusCode::OK, html, false, &form_action)
    }

    /// The refused redeem (`400`, `#magic-link-expired`; redeem step 2): the same bytes for every
    /// case, with a link to the tenant's shell sign-in when a base is set.
    pub fn magic_link_expired(&self, sign_in: Option<&str>) -> Response {
        let html = self.render(
            "magic-link.html",
            context! {
                style => self.style,
                mode => "expired",
                heading => self.text(LINK_EXPIRED),
                text => self.text(MAGIC_LINK_EXPIRED),
                link => sign_in,
            },
        );
        self.page(StatusCode::BAD_REQUEST, html, false, &FormAction::None)
    }

    /// "You are signed in" (`200`, `#magic-link-signed-in`; redeem step 6 with no shell base).
    pub fn magic_link_signed_in(&self) -> Response {
        let html = self.render(
            "magic-link.html",
            context! {
                style => self.style,
                mode => "signed-in",
                heading => self.text(MAGIC_LINK_CONTINUE_HEADING),
                text => self.text(MAGIC_LINK_SIGNED_IN),
            },
        );
        self.page(StatusCode::OK, html, false, &FormAction::None)
    }

    /// The claim success page (`200`), with a link to sign in when the UI base URL is set.
    pub fn password_set(&self, sign_in: Option<&str>) -> Response {
        self.message(
            StatusCode::OK,
            PASSWORD_SET_TITLE,
            PASSWORD_SET,
            sign_in.map(|url| (url, CONTINUE_TO_SIGN_IN)),
        )
    }
}

/// A message page's parts (kn-dev spec p5/03's pages).
struct Notice<'a> {
    status: StatusCode,
    title: Key,
    message: String,
    message_id: Option<&'static str>,
    link: Option<(&'a str, Key, &'static str)>,
    info: bool,
    /// `#tokens-notice`, with the tokens page's link when known.
    tokens: Option<Option<&'a str>>,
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
        let response = pages.sign_in(&[SignInMethod::seeded_password()], &form, "https://app.test");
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
            tenant.sign_in(
                &[SignInMethod::seeded_password()],
                &SignInForm::default(),
                "https://app.test",
            ),
            tenant.claim(StatusCode::OK, "/acme/claim", "", &[]),
            tenant.signed_out(),
            tenant.sign_out_confirm(&SignOutForm::default(), None),
        ] {
            let html = body(response).await;
            assert!(html.contains("<title>Acme &lt;script&gt;&amp; Co</title>"), "{html}");
            assert!(!html.contains("<title>Acme <script>"));
        }
        let generic = body(pages.sign_in(
            &[SignInMethod::seeded_password()],
            &SignInForm::default(),
            "https://app.test",
        ))
        .await;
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
        let html = body(pages.sign_in(&[SignInMethod::seeded_password()], &form, "https://app.test")).await;
        assert!(!html.contains("<script>alert(1)"));
        assert!(html.contains("&quot;&gt;&lt;script&gt;"));
    }

    #[tokio::test]
    async fn error_page_shows_no_request_value() {
        let pages = Pages::new();
        let response = pages.sign_in_error(crate::oidc::authorize::NOT_VALID);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap_or_default()
            .to_owned();
        assert!(csp.contains("form-action 'none'"));
        let html = body(response).await;
        assert!(html.contains(&format!(
            r#"<p id="error">{}</p>"#,
            crate::oidc::authorize::NOT_VALID.en()
        )));
        assert!(html.contains("<title>Sign-in error</title>"));
    }

    /// Security headers (ASVS 5.0 V3.4.4, V3.4.5, V3.4.6, V14.3.2): every page sends `nosniff`,
    /// `no-referrer`, `no-store` and a CSP that frames nothing.
    #[test]
    fn every_page_sends_the_security_headers() {
        let pages = Pages::new();
        for (name, response) in [
            (
                "sign-in",
                pages.sign_in(
                    &[SignInMethod::seeded_password()],
                    &SignInForm::default(),
                    "https://app.test",
                ),
            ),
            ("sign-in error", pages.sign_in_error(crate::oidc::authorize::NOT_VALID)),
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
                pages.sign_out_error(crate::oidc::logout::NOT_VALID),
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
            assert!(html.contains(&format!("<title>{}</title>", title.en())), "{html}");
            assert!(!html.contains("<form"));
            assert_eq!(html.contains(r#"<p id="error">"#), status != StatusCode::OK, "{html}");
        }
        let unfinished = pages.sign_out_unfinished();
        assert_eq!(unfinished.headers()[header::RETRY_AFTER], "1");
        assert!(body(unfinished).await.contains(SIGN_OUT_UNFINISHED.en()));
        assert!(
            body(pages.signed_out())
                .await
                .contains(&format!(r#"<p id="message">{}</p>"#, SIGNED_OUT_TEXT.en()))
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
            error: &[CURRENT_PASSWORD_INCORRECT.into()],
            expired: false,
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
        // kn-dev spec p5/04 C8: an expired password's notice.
        let expired = ChangeForm {
            expired: true,
            ..ChangeForm::default()
        };
        let html = body(pages.change_password(&expired, "https://app.test")).await;
        assert!(
            html.contains(
                r#"<div class="alert-info" role="status">Your password has expired. Choose a new one.</div>"#
            )
        );
        assert!(!html.contains("You must change your password"));
        let escaped = ChangeForm {
            error: &[Message::with(
                crate::password::policy::TOO_SHORT,
                vec![("min", "<script>alert(1)</script>".to_owned())],
            )],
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

    fn consent_form<'a>(scopes: &'a [ConsentScope], destination: crate::consent::Destination) -> ConsentForm<'a> {
        ConsentForm {
            action: "/acme/consent",
            request: "req-1",
            app_name: "<b>Acme & Co</b>",
            description: Some("Reports \"for\" <you>"),
            email: "ann@example.test",
            destination,
            scopes,
            publisher: None,
            resource: None,
        }
    }

    /// Kn-dev spec p8/07 C12: a URL client's page shows "published by" and its host as
    /// prominently as its name, the notice that the name is its claim, and the resource line.
    #[tokio::test]
    async fn consent_shows_publisher_host_and_resource() {
        let pages = Pages::new();
        let mut form = consent_form(&[], crate::consent::destination("https://agent.example.test/cb"));
        form.app_name = "Acme Agent";
        form.description = None;
        form.publisher = Some("agent.example.test");
        form.resource = Some(ConsentResource {
            title: "Acme MCP".into(),
            tenant: "acme".into(),
        });
        let html = body(pages.consent(&form, "https://agent.example.test")).await;
        let by = &copy::packaged()[CONSENT_PUBLISHER_BY.0];
        assert!(
            html.contains(&format!(
                r#"id="consent-publisher">{by} <strong>agent.example.test</strong>"#
            )),
            "{html}"
        );
        assert!(html.contains(r#"id="consent-publisher-notice""#), "{html}");
        assert!(html.contains("Act as you through Acme MCP in"), "{html}");
        assert!(!html.contains(r#"id="consent-scopes""#), "{html}");
        let app = body(pages.consent(
            &consent_form(
                &[ConsentScope::new("openid", true)],
                crate::consent::destination("https://app.test/cb"),
            ),
            "https://app.test",
        ))
        .await;
        assert!(
            !app.contains("consent-publisher") && !app.contains("consent-resource"),
            "{app}"
        );
    }

    /// C7: the page is framed by nobody, its `form-action` names only `'self'` and the
    /// redirect's origin, and the app's name and description are escaped.
    #[tokio::test]
    async fn consent_page_headers_and_escaping() {
        let pages = Pages::new();
        let scopes = [ConsentScope::new("openid", false)];
        let form = consent_form(&scopes, crate::consent::destination("https://app.test/cb"));
        let response = pages.consent(&form, &crate::consent::form_target("https://app.test/cb"));
        assert_eq!(response.status(), StatusCode::OK);
        let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap_or_default()
            .to_owned();
        assert!(csp.contains("form-action 'self' https://app.test"), "{csp}");
        assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let html = body(response).await;
        assert!(!html.contains("<b>Acme"), "{html}");
        assert!(html.contains("&lt;b&gt;Acme &amp; Co"), "{html}");
        assert!(!html.contains("<you>"), "{html}");
        assert!(html.contains(r#"name="request" value="req-1""#), "{html}");
        assert!(html.contains(r#"id="approve""#) && html.contains(r#"id="deny""#));
    }

    /// C7: a web redirect shows as its ASCII origin; a loopback or private-use one as "an app on
    /// this device" with what identifies it.
    #[tokio::test]
    async fn redirect_shown_as_ascii_host_or_this_device() {
        let pages = Pages::new();
        let scopes = [ConsentScope::new("openid", false)];
        let site = body(pages.consent(
            &consent_form(&scopes, crate::consent::destination("https://bücher.example/cb")),
            "https://xn--bcher-kva.example",
        ))
        .await;
        assert!(
            site.contains("<code>https:&#x2f;&#x2f;xn--bcher-kva.example</code>"),
            "{site}"
        );
        assert!(!site.contains("bücher"), "{site}");
        let device_text = copy::packaged()["module.kn-identity.consent.device"].clone();
        for (uri, shown) in [
            ("http://127.0.0.1:4711/cb", "http:&#x2f;&#x2f;127.0.0.1:4711"),
            ("com.example.app:/cb", "com.example.app:"),
        ] {
            let html = body(pages.consent(
                &consent_form(&scopes, crate::consent::destination(uri)),
                &crate::consent::form_target(uri),
            ))
            .await;
            assert!(html.contains(&device_text), "{uri}: {html}");
            assert!(html.contains(&format!("(<code>{shown}</code>)")), "{uri}: {html}");
        }
    }

    /// C7: new scopes first, each `<li>` with `data-scope` and `data-new`, the copy's text and
    /// the "new" badge only on new ones.
    #[tokio::test]
    async fn consent_scopes_new_first_with_data_attributes() {
        let scope: Vec<String> = ["openid", "email", "api"].iter().map(|s| (*s).to_owned()).collect();
        let listed = crate::consent::page_scopes(&scope, &["openid".to_owned()]);
        let order: Vec<(&str, bool)> = listed.iter().map(|s| (s.scope.as_str(), s.new)).collect();
        assert_eq!(order, [("email", true), ("api", true), ("openid", false)]);
        let pages = Pages::new();
        let html = body(pages.consent(
            &consent_form(&listed, crate::consent::destination("https://app.test/cb")),
            "https://app.test",
        ))
        .await;
        let email = html.find(r#"data-scope="email" data-new="true""#).unwrap_or(usize::MAX);
        let api = html.find(r#"data-scope="api" data-new="true""#).unwrap_or(usize::MAX);
        let openid = html
            .find(r#"data-scope="openid" data-new="false""#)
            .unwrap_or(usize::MAX);
        assert!(email < api && api < openid && openid < usize::MAX, "{html}");
        assert!(html.contains(&copy::packaged()["module.kn-identity.consent.scope.api"]));
        assert_eq!(html.matches(r#"class="badge""#).count(), 2, "{html}");
    }

    /// C7: every scope's text and the page's copy are seeded rows of the package.
    #[test]
    fn consent_copy_keys_are_seeded() {
        for key in CONSENT_SCOPE_KEYS {
            let full = format!("{}{key}", copy::PREFIX);
            assert!(copy::packaged().contains_key(&full), "{full}");
        }
        for scope in ["openid", "profile", "email", "api"] {
            assert!(
                CONSENT_SCOPE_KEYS.contains(&ConsentScope::new(scope, true).key.as_str()),
                "{scope}"
            );
        }
        assert!(copy::packaged().contains_key(CONSENT_HEADING.0));
        for key in [CONSENT_PUBLISHER_BY, CONSENT_PUBLISHER_NOTICE, CONSENT_RESOURCE_ACT] {
            assert!(copy::packaged().contains_key(key.0), "{}", key.0);
        }
    }

    // ---- Spec p5/02: sign-in methods, the theme and the copy -------------------------------

    use std::collections::BTreeMap;

    use serde_json::json;
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    use uuid::Uuid;

    use crate::core_client::sign_in::{Theme, ThemeLogo, ThemeTokens};
    use crate::pages::copy::locales;
    use crate::pages::read::{request_locales, ui_locales_of};
    use crate::pages::theme::{Look, checked_url, token_names};

    const ORIGIN: &str = "https://app.test";

    /// minijinja's HTML escaping of an attribute value.
    fn escaped(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#x27;")
            .replace('/', "&#x2f;")
    }

    fn colors(value: &str) -> BTreeMap<String, serde_json::Value> {
        token_names().iter().map(|name| (name.clone(), json!(value))).collect()
    }

    fn theme(mode: &str, light: &str, dark: &str, logo: Option<ThemeLogo>) -> Theme {
        Theme {
            name: "brand".to_owned(),
            tokens: ThemeTokens {
                light: colors(light),
                dark: colors(dark),
            },
            default_mode: mode.to_owned(),
            logo,
        }
    }

    fn logo(light: Option<&str>, dark: Option<&str>) -> Option<ThemeLogo> {
        Some(ThemeLogo {
            light: light.map(str::to_owned),
            dark: dark.map(str::to_owned),
        })
    }

    fn data(methods: Vec<SignInMethod>, theme: Option<Theme>, messages: &[(&str, &str)]) -> SignInData {
        SignInData {
            tenant_id: uuid::Uuid::nil(),
            seeded: true,
            methods,
            theme,
            locale: "en".to_owned(),
            messages: messages
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            org_node_id: None,
            brand_name: None,
            discovery_path: Vec::new(),
            home_realm_form: false,
            home_realm: None,
        }
    }

    /// `data` at a node branded `brand` (sign-in data v1.5, kn-dev spec p9/08 R14).
    fn branded(brand: &str, theme: Option<Theme>, messages: &[(&str, &str)]) -> SignInData {
        SignInData {
            org_node_id: Some(uuid::Uuid::from_u128(7)),
            brand_name: Some(brand.to_owned()),
            ..data(vec![], theme, messages)
        }
    }

    /// Kn-dev spec p9/08 R14: the brand name is plain text wherever it goes: the title, the logo's
    /// `alt`, the name shown without a logo. A name that fails the check is the tenant's.
    #[tokio::test]
    async fn brand_name_is_escaped() {
        let attack = "<b>Sales</b> \" onmouseover=\"x";
        let html = body(Pages::new().for_data("Acme", &branded(attack, None, &[])).signed_out()).await;
        let escaped_name = "&lt;b&gt;Sales&lt;&#x2f;b&gt; &quot; onmouseover=&quot;x";
        assert!(html.contains(&format!("<title>{escaped_name}</title>")), "{html}");
        assert!(
            html.contains(&format!(r#"<span id="brand-name">{escaped_name}</span>"#)),
            "{html}"
        );
        assert!(!html.contains("<b>Sales") && !html.contains("Acme"), "{html}");
        let with_logo = branded(
            attack,
            Some(theme(
                "light",
                "#112233",
                "#445566",
                logo(Some("https://cdn.test/l.png"), None),
            )),
            &[],
        );
        let html = body(Pages::new().for_data("Acme", &with_logo).signed_out()).await;
        assert!(html.contains(&format!(r#"alt="{escaped_name}""#)), "{html}");
        let long = "x".repeat(101);
        for refused in ["", "   ", "a\u{202e}b", "tab\there", long.as_str()] {
            let html = body(Pages::new().for_data("Acme", &branded(refused, None, &[])).signed_out()).await;
            assert!(html.contains("<title>Acme</title>"), "{refused:?}: {html}");
        }
    }

    /// Kn-dev spec p9/08 R14: every `{tenant}` of the copy takes the brand name, else the
    /// tenant's name.
    #[tokio::test]
    async fn tenant_placeholder_takes_the_brand_name() {
        let messages = [("module.kn-identity.sign-in.heading", "Sign in to {tenant}")];
        let pages = Pages::new().for_data("Acme", &branded("Sales EMEA", None, &messages));
        let html = body(pages.sign_in(&[SignInMethod::seeded_password()], &SignInForm::default(), ORIGIN)).await;
        assert!(html.contains("<h1>Sign in to Sales EMEA</h1>"), "{html}");
        assert!(!html.contains("Acme"), "{html}");
        let root = Pages::new().for_data("Acme", &data(vec![], None, &messages));
        let html = body(root.sign_in(&[SignInMethod::seeded_password()], &SignInForm::default(), ORIGIN)).await;
        assert!(html.contains("<h1>Sign in to Acme</h1>"), "{html}");
    }

    /// Kn-dev spec p9/08 R14: a node's theme is handled as the tenant's: its style is written
    /// once and hashed in the CSP, never `unsafe-inline`.
    #[tokio::test]
    async fn theme_style_is_hashed_in_the_csp() {
        let at_node = branded("Sales", Some(theme("light", "#112233", "#445566", None)), &[]);
        let pages = Pages::new().for_data("Acme", &at_node);
        let text = Look::of(at_node.theme.as_ref().unwrap()).style.unwrap();
        for response in [
            pages.sign_in(&[SignInMethod::seeded_password()], &SignInForm::default(), ORIGIN),
            pages.signed_out(),
        ] {
            let csp = csp_of(&response);
            assert!(csp.contains(&csp_hash(&text)), "{csp}");
            assert!(!csp.contains("unsafe-inline"), "{csp}");
            let html = body(response).await;
            assert!(
                html.contains(&format!(r#"<style id="kn-theme">{text}</style>"#)),
                "{html}"
            );
        }
    }

    /// Kn-dev spec p9/08 R14: a node's logo origin is the page's `img-src`, as the tenant's is.
    #[test]
    fn the_logo_origin_is_in_img_src() {
        let at_node = branded(
            "Sales",
            Some(theme(
                "light",
                "#112233",
                "#445566",
                logo(Some("https://nodes.test/sales.png"), None),
            )),
            &[],
        );
        let csp = csp_of(&Pages::new().for_data("Acme", &at_node).signed_out());
        assert!(csp.contains("img-src https://nodes.test;"), "{csp}");
        let bare = csp_of(&Pages::new().for_data("Acme", &branded("Sales", None, &[])).signed_out());
        assert!(bare.contains("img-src 'none';"), "{bare}");
    }

    fn method(name: &str, kind: &str, position: u32, user_types: &[&str]) -> SignInMethod {
        SignInMethod {
            name: name.to_owned(),
            kind: kind.to_owned(),
            label: None,
            position,
            user_types: user_types.iter().map(|t| (*t).to_owned()).collect(),
            profiles: None,
            provider: None,
            mfa: json!({ "required": "never" }),
            oidc: None,
            id: uuid::Uuid::from_u128(u128::from(position) + 1),
            org_node_id: None,
        }
    }

    fn csp_of(response: &Response) -> String {
        response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// Every field of every event `run` logs, as `name=value`.
    fn logged<T>(run: impl FnOnce() -> T) -> (T, Vec<String>) {
        let captured = crate::it::Captured::default();
        let subscriber = tracing_subscriber::registry().with(
            captured
                .clone()
                .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
        );
        let out = tracing::subscriber::with_default(subscriber, run);
        let lines = captured.0.lock().map(|l| l.clone()).unwrap_or_default();
        (out, lines)
    }

    /// C7 (review finding 2): `ui_locales` first, then `Accept-Language` by `q`; lower-cased,
    /// checked against the locale pattern, `*` and duplicates dropped, at most 8.
    #[test]
    fn locales_are_normalized_before_core() {
        assert_eq!(
            locales(
                Some("FR-CA de fr-ca"),
                Some("en-US;q=0.5, nl, *;q=0.9, x;q=1, <script>, es;q=0, pt;q=bad, it;q=0.7")
            ),
            ["fr-ca", "de", "nl", "it", "en-us"]
        );
        assert!(locales(None, None).is_empty());
        assert!(locales(Some("a-b"), Some("toolongtag-abcdefghij-x1")).is_empty());
        assert!(locales(Some("en\u{0}"), Some("\"en\"")).is_empty());
        let many = "aa ab ac ad ae af ag ah ai aj";
        assert_eq!(locales(Some(many), None).len(), copy::MAX_LOCALES);
        // The pending request's `ui_locales` comes first, read from its authorize URL.
        let url = "/acme/oauth2/authorize?client_id=c&ui_locales=nl-BE%20en";
        assert_eq!(ui_locales_of(url).as_deref(), Some("nl-BE en"));
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_LANGUAGE, HeaderValue::from_static("de;q=0.8, en"));
        assert_eq!(
            request_locales(&headers, ui_locales_of(url).as_deref()),
            ["nl-be", "en", "de"]
        );
    }

    /// C8 (review finding 14): a value that is not `#rrggbb` writes no theme style and no logo;
    /// `ERROR theme.invalid` names the theme, never the value.
    #[tokio::test]
    async fn an_invalid_token_writes_no_theme_style() {
        let pages = Pages::new();
        for bad in ["#FFFFFF", "red", "#fff", "#000000;}body{x:y", "</style><script>", ""] {
            let mut bad_theme = theme(
                "light",
                "#112233",
                "#445566",
                logo(Some("https://cdn.test/l.png"), None),
            );
            bad_theme.tokens.dark.insert(token_names()[0].clone(), json!(bad));
            let (look, lines) = logged(|| Look::of(&bad_theme));
            assert_eq!(look, Look::built_in(), "{bad}");
            assert!(lines.iter().any(|l| l == "event=theme.invalid"), "{lines:?}");
            assert!(lines.iter().any(|l| l == "theme=brand"), "{lines:?}");
            assert!(!bad.is_empty() && lines.iter().all(|l| !l.contains(bad)) || bad.is_empty());
            let response = pages
                .for_data(
                    "Acme",
                    &data(vec![SignInMethod::seeded_password()], Some(bad_theme), &[]),
                )
                .sign_in(&[SignInMethod::seeded_password()], &SignInForm::default(), ORIGIN);
            let csp = csp_of(&response);
            assert_eq!(
                csp,
                pages
                    .for_tenant("Acme")
                    .csp(false, &FormAction::SelfAnd(ORIGIN.to_owned()))
            );
            assert!(csp.contains("img-src 'none'"), "{csp}");
            let html = body(response).await;
            assert!(!html.contains("kn-theme") && !html.contains("brand-logo"), "{html}");
        }
        // A number is not a color either.
        let mut numeric = theme("light", "#112233", "#445566", None);
        numeric.tokens.light.insert(token_names()[0].clone(), json!(1));
        assert_eq!(Look::of(&numeric), Look::built_in());
    }

    /// C8: a token name kn-identity does not know is skipped, never written, and does not fail
    /// the theme.
    #[test]
    fn an_unknown_token_name_is_skipped() {
        let mut t = theme("light", "#112233", "#445566", None);
        t.tokens.light.insert("made-up".to_owned(), json!("#abcdef"));
        t.tokens.light.insert("x}body{color".to_owned(), json!("not a color"));
        let style = Look::of(&t).style.unwrap_or_default();
        assert!(!style.contains("made-up") && !style.contains("body"), "{style}");
        let expected: Vec<String> = token_names().iter().map(|n| format!("--kn-{n}:#112233")).collect();
        assert_eq!(style, format!(":root{{{}}}", expected.join(";")));
        assert!(!token_names().is_empty());
    }

    /// C8 (review finding 14): `system` writes both maps, the dark one under
    /// `prefers-color-scheme: dark`, the exact text the CSP hash covers, plus the color-scheme
    /// meta; `light` and `dark` write their own map only.
    #[tokio::test]
    async fn system_mode_writes_both_maps() {
        let light: Vec<String> = token_names().iter().map(|n| format!("--kn-{n}:#112233")).collect();
        let dark: Vec<String> = token_names().iter().map(|n| format!("--kn-{n}:#445566")).collect();
        let (light, dark) = (light.join(";"), dark.join(";"));
        let system = Look::of(&theme("system", "#112233", "#445566", None));
        let text = format!(":root{{{light}}}@media (prefers-color-scheme: dark){{:root{{{dark}}}}}");
        assert_eq!(system.style.as_deref(), Some(text.as_str()));
        assert!(system.color_scheme);
        let only_light = Look::of(&theme("light", "#112233", "#445566", None));
        assert_eq!(only_light.style, Some(format!(":root{{{light}}}")));
        assert!(!only_light.color_scheme);
        let only_dark = Look::of(&theme("dark", "#112233", "#445566", None));
        assert_eq!(only_dark.style, Some(format!(":root{{{dark}}}")));
        assert_eq!(Look::of(&theme("sepia", "#112233", "#445566", None)), Look::built_in());

        let pages = Pages::new().for_data(
            "Acme",
            &data(vec![], Some(theme("system", "#112233", "#445566", None)), &[]),
        );
        for response in [
            pages.sign_in(&[SignInMethod::seeded_password()], &SignInForm::default(), ORIGIN),
            pages.signed_out(),
            pages.claim(StatusCode::OK, "/acme/claim", "", &[]),
        ] {
            let csp = csp_of(&response);
            assert!(csp.contains(&csp_hash(&text)), "{csp}");
            assert!(!csp.contains("unsafe-inline"), "{csp}");
            let html = body(response).await;
            assert!(
                html.contains(&format!(r#"<style id="kn-theme">{text}</style>"#)),
                "{html}"
            );
            assert!(html.contains(r#"<meta name="color-scheme" content="light dark">"#));
        }
        let plain = body(Pages::new().for_tenant("Acme").signed_out()).await;
        assert!(!plain.contains("color-scheme") && !plain.contains("kn-theme"));
    }

    /// C8: `img-src` lists the logo's origins (both of `system` mode's), else `'none'`.
    #[test]
    fn img_src_is_the_logo_origins_or_none() {
        let pages = Pages::new();
        let page = |t: Option<Theme>| csp_of(&pages.for_data("Acme", &data(vec![], t, &[])).signed_out());
        assert!(page(None).contains("img-src 'none';"));
        assert!(page(Some(theme("light", "#112233", "#445566", None))).contains("img-src 'none';"));
        let one = logo(Some("https://cdn.test/l.png"), Some("https://cdn.test/d.png"));
        assert!(page(Some(theme("light", "#112233", "#445566", one.clone()))).contains("img-src https://cdn.test;"));
        assert!(page(Some(theme("system", "#112233", "#445566", one))).contains("img-src https://cdn.test;"));
        let two = logo(Some("https://a.test:8443/l.png"), Some("https://b.test/d.png"));
        assert!(
            page(Some(theme("system", "#112233", "#445566", two)))
                .contains("img-src https://a.test:8443 https://b.test;")
        );
        // A URL that fails the check adds no origin.
        let bad = logo(Some("http://cdn.test/l.png"), Some("https://user:pw@cdn.test/d.png"));
        assert!(page(Some(theme("system", "#112233", "#445566", bad))).contains("img-src 'none';"));
    }

    /// C8 (review finding 14): the logo URL is parsed again and its serialization is written.
    #[tokio::test]
    async fn the_serialized_logo_url_is_written() {
        let raw = "https://CDN.Test:443/a/../logo.png?v=1&x=\"y\"";
        let serialized = checked_url(raw).map(|u| u.to_string()).unwrap_or_default();
        assert_eq!(serialized, "https://cdn.test/logo.png?v=1&x=%22y%22");
        for refused in [
            "http://cdn.test/l.png",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "https://u@cdn.test/l.png",
            "not a url",
        ] {
            assert_eq!(checked_url(refused), None, "{refused}");
        }
        let response = Pages::new()
            .for_data(
                "Acme <b>",
                &data(
                    vec![],
                    Some(theme("light", "#112233", "#445566", logo(Some(raw), None))),
                    &[],
                ),
            )
            .signed_out();
        let html = body(response).await;
        assert!(html.contains(&format!(r#"src="{}""#, escaped(&serialized))), "{html}");
        assert!(!html.contains("CDN.Test") && !html.contains("/../"));
        assert!(html.contains(r#"alt="Acme &lt;b&gt;""#) && html.contains(r#"referrerpolicy="no-referrer""#));
    }

    /// C8 (review finding 14): `dark` mode shows the dark logo (else the light one); `system`
    /// shows the light one with the dark one as a `prefers-color-scheme: dark` source.
    #[tokio::test]
    async fn dark_mode_uses_the_dark_logo() {
        let both = logo(Some("https://cdn.test/light.png"), Some("https://cdn.test/dark.png"));
        let src = |mode: &str, l: Option<ThemeLogo>| {
            Look::of(&theme(mode, "#112233", "#445566", l))
                .logo
                .map(|l| (l.src, l.dark_source))
        };
        assert_eq!(
            src("dark", both.clone()),
            Some(("https://cdn.test/dark.png".to_owned(), None))
        );
        assert_eq!(
            src("light", both.clone()),
            Some(("https://cdn.test/light.png".to_owned(), None))
        );
        assert_eq!(
            src("system", both.clone()),
            Some((
                "https://cdn.test/light.png".to_owned(),
                Some("https://cdn.test/dark.png".to_owned())
            ))
        );
        let light_only = logo(Some("https://cdn.test/light.png"), None);
        assert_eq!(
            src("dark", light_only),
            Some(("https://cdn.test/light.png".to_owned(), None))
        );
        assert_eq!(src("light", logo(None, Some("https://cdn.test/dark.png"))), None);
        let html = body(
            Pages::new()
                .for_data(
                    "Acme",
                    &data(vec![], Some(theme("system", "#112233", "#445566", both)), &[]),
                )
                .signed_out(),
        )
        .await;
        assert!(
            html.contains(&format!(
                r#"<picture><source media="(prefers-color-scheme: dark)" srcset="{}">"#,
                escaped("https://cdn.test/dark.png")
            )),
            "{html}"
        );
    }

    /// C9 (review finding 12): a key the sign-in data lacks takes the embedded `en` text, one key
    /// at a time; `lang` is the data's locale.
    #[tokio::test]
    async fn a_missing_key_takes_the_embedded_copy() {
        let mut d = data(
            vec![SignInMethod::seeded_password()],
            None,
            &[("module.kn-identity.sign-in.submit", "Anmelden")],
        );
        d.locale = "de-AT".to_owned();
        let html = body(
            Pages::new()
                .for_data("Acme", &d)
                .sign_in(&d.methods, &SignInForm::default(), ORIGIN),
        )
        .await;
        assert!(html.contains(r#"<html lang="de-at">"#), "{html}");
        assert!(html.contains(r#"class="btn-primary">Anmelden</button>"#), "{html}");
        assert!(html.contains("<h1>Sign In</h1>"), "{html}");
        assert!(html.contains(r#"<label for="password">Password</label>"#));
        assert!(!html.contains("module.kn-identity."), "{html}");
        // A locale that does not match the pattern renders as `en`.
        d.locale = "\"><x".to_owned();
        let html = body(Pages::new().for_data("Acme", &d).signed_out()).await;
        assert!(html.contains(r#"<html lang="en">"#), "{html}");
    }

    /// C9 (review finding 12): a plural map renders its `other` form; any other non-text value
    /// is dropped, and the key takes the embedded text.
    #[tokio::test]
    async fn a_plural_map_renders_other() {
        let d: SignInData = serde_json::from_value(json!({
            "tenantId": uuid::Uuid::nil(),
            "seeded": true,
            "methods": [{"id": uuid::Uuid::from_u128(1), "name":"password","kind":"password","label":null,"position":100,
                "userTypes":["INTERNAL","PORTAL"],"provider":null,"mfa":{"required":"never"}}],
            "theme": null,
            "locale": "en",
            "messages": {
                "module.kn-identity.sign-in.heading": {"one": "Log in once", "other": "Log in"},
                "module.kn-identity.sign-in.submit": {"one": "Go"},
                "module.kn-identity.sign-in.password": 7
            }
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let html = body(
            Pages::new()
                .for_data("Acme", &d)
                .sign_in(&d.methods, &SignInForm::default(), ORIGIN),
        )
        .await;
        assert!(html.contains("<h1>Log in</h1>"), "{html}");
        assert!(html.contains(r#"class="btn-primary">Sign In</button>"#), "{html}");
        assert!(html.contains(r#"<label for="password">Password</label>"#), "{html}");
    }

    /// C9: the embedded copy is kn-protocol's packaged file (vendored byte for byte): it parses,
    /// holds only `module.kn-identity.*` rows of area `identity` in `en`, once each and sorted, and
    /// holds every key the templates and the code show.
    #[test]
    fn packaged_copy_equals_the_package() {
        let package: serde_json::Value = serde_json::from_str(copy::PACKAGED_JSON).unwrap_or_else(|e| panic!("{e}"));
        let records = package["records"].as_array().cloned().unwrap_or_default();
        assert!(!records.is_empty());
        let keys: Vec<&str> = records.iter().filter_map(|r| r["key"].as_str()).collect();
        assert_eq!(keys.len(), records.len());
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(keys, sorted, "rows sorted by key, once each");
        for record in &records {
            let key = record["key"].as_str().unwrap_or_default();
            assert!(key.starts_with(copy::PREFIX), "{key}");
            assert_eq!(record["locale"], "en", "{key}");
            assert_eq!(record["area"], "identity", "{key}");
            assert!(record["text"].as_str().is_some_and(|t| !t.is_empty()), "{key}");
        }
        assert_eq!(copy::packaged().len(), records.len());
        // Every `t["…"]` key of the templates.
        for (name, source) in TEMPLATES {
            for part in source.split("t[\"").skip(1) {
                let short = part.split('"').next().unwrap_or_default();
                let key = format!("{}{short}", copy::PREFIX);
                assert!(copy::packaged().contains_key(&key), "{name}: {key}");
            }
        }
        // Every key constant of the code, and the served kinds' labels.
        let constants = [
            SIGN_IN_ERROR,
            UNAVAILABLE,
            UNAVAILABLE_TEXT,
            LINK_EXPIRED,
            LINK_EXPIRED_TEXT,
            PASSWORD_SET_TITLE,
            PASSWORD_SET,
            CONTINUE_TO_SIGN_IN,
            PASSWORDS_DIFFER,
            CURRENT_PASSWORD_INCORRECT,
            PASSWORD_REUSED,
            PASSWORD_CHANGED_MEANWHILE,
            TOO_MANY_ATTEMPTS,
            PASSWORD_EXPIRED_NOTICE,
            SIGN_OUT_ERROR,
            SIGNED_OUT,
            SIGNED_OUT_TEXT,
            SIGN_OUT_UNFINISHED,
            SIGN_OUT_CONFIRM,
            SIGN_OUT_QUESTION,
            crate::oidc::authorize::NOT_VALID,
            crate::oidc::signin::NO_REQUEST,
            crate::oidc::signin::OTHER_BROWSER,
            crate::oidc::logout::NOT_VALID,
            crate::oidc::logout::BAD_HINT,
            crate::oidc::logout::BAD_CLIENT,
            crate::oidc::logout::BAD_REDIRECT,
            crate::oidc::logout::NO_CLIENT,
            crate::oidc::logout::CONFIRM_INVALID,
            crate::oidc::logout::OTHER_BROWSER,
            crate::password::policy::TOO_SHORT,
            crate::password::policy::TOO_LONG,
            crate::password::policy::TOO_COMMON,
            crate::password::policy::PERSONAL_DATA,
            crate::password::policy::NO_UPPERCASE,
            crate::password::policy::NO_LOWERCASE,
            crate::password::policy::NO_DIGIT,
            crate::password::policy::NO_SYMBOL,
            OIDC_LABEL,
            FEDERATION_FAILED,
            FEDERATION_CONFIRM_TEXT,
            CONSENT_HEADING,
        ];
        for key in constants {
            assert!(copy::packaged().contains_key(key.0), "{}", key.0);
        }
        for kind in crate::core_client::sign_in::SERVED_KINDS {
            let key = format!("{METHOD_LABEL_PREFIX}{kind}");
            assert!(copy::packaged().contains_key(&key), "{key}");
        }
    }

    /// C10: the served kinds, by `position`, then `name`, whatever their user types (kn-dev spec
    /// p5/10 C2); a divider between two sections; a label row, then the row's label, then the
    /// kind's copy.
    #[tokio::test]
    async fn sections_follow_position_then_name() {
        let mut labelled = method("zeta", "password", 10, &["INTERNAL"]);
        labelled.label = Some("Row label".to_owned());
        let methods = vec![
            method("password", "password", 100, &["INTERNAL"]),
            labelled,
            method("alpha", "password", 100, &["INTERNAL", "PORTAL"]),
            method("portal-only", "password", 1, &["PORTAL"]),
            method("sso", "oidc", 0, &["INTERNAL"]),
        ];
        let d = data(
            methods.clone(),
            None,
            &[("label.auth-methods.alpha.label", "Translated")],
        );
        let pages = Pages::new().for_data("Acme", &d);
        let names: Vec<String> = pages.sections(&methods).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["portal-only", "zeta", "alpha", "password"]);
        let labels: Vec<String> = pages.sections(&methods).into_iter().map(|s| s.label).collect();
        assert_eq!(
            labels,
            ["Email and password", "Row label", "Translated", "Email and password"]
        );
        let html = body(pages.sign_in(&methods, &SignInForm::default(), ORIGIN)).await;
        let at = |needle: &str| html.find(needle).unwrap_or_else(|| panic!("{needle}: {html}"));
        assert!(at(r#"id="method-zeta""#) < at(r#"id="method-alpha""#));
        assert!(at(r#"id="method-alpha""#) < at(r#"id="method-password""#));
        assert_eq!(html.matches(r#"class="method-divider""#).count(), 3, "{html}");
        assert!(at(r#"id="method-portal-only""#) < at(r#"id="method-zeta""#));
        assert!(!html.contains("method-sso"));
        assert!(!html.contains(r#"id="no-method""#));
        // One section: no divider, and today's form byte for byte.
        let one = body(pages.sign_in(&[SignInMethod::seeded_password()], &SignInForm::default(), ORIGIN)).await;
        assert!(!one.contains(r#"class="method-divider""#));
        assert!(one.contains(concat!(
            r#"<section class="method" id="method-password" data-method-kind="password" aria-label="Email and password">"#,
            "\n",
            r#"<form method="post" action="">"#,
        )), "{one}");
    }

    /// C10: no section to show renders `#no-method` and no form.
    #[tokio::test]
    async fn no_section_shows_the_no_method_notice() {
        let pages = Pages::new().for_tenant("Acme");
        for methods in [vec![], vec![method("sso", "oidc", 0, &["INTERNAL"])]] {
            let html = body(pages.sign_in(&methods, &SignInForm::default(), ORIGIN)).await;
            assert!(
                html.contains(concat!(
                    r#"<div class="alert-info" id="no-method" role="status">"#,
                    "No sign-in method is available. Contact your administrator.</div>"
                )),
                "{html}"
            );
            assert!(!html.contains("<form") && !html.contains(r#"id="password""#), "{html}");
        }
    }

    /// Kn-dev spec p5/10 C2: one page shows every enabled method an internal or a portal user
    /// signs in with, in order: the password form and the magic-link form, each in its section.
    #[tokio::test]
    async fn every_enabled_method_has_a_section() {
        let pages = Pages::new().for_tenant("Acme");
        let methods = vec![
            method("password", "password", 100, &["INTERNAL"]),
            method("email-link", "magic-link", 200, &["PORTAL"]),
        ];
        let form = SignInForm {
            magic_link_action: "/acme/magic-link",
            auth_request: "req",
            ..SignInForm::default()
        };
        let html = body(pages.sign_in(&methods, &form, ORIGIN)).await;
        let at = |needle: &str| html.find(needle).unwrap_or_else(|| panic!("{needle}: {html}"));
        assert!(at(r#"id="method-password""#) < at(r#"id="method-email-link""#));
        assert!(html.contains(r#"data-method-kind="magic-link""#), "{html}");
        assert!(html.contains(r#"action="&#x2f;acme&#x2f;magic-link""#), "{html}");
        assert!(html.contains(r#"id="method-email-link-email""#), "{html}");
        assert!(html.contains(r#"id="method-email-link-submit""#), "{html}");
        assert!(html.contains(r#"name="method" value="email-link""#), "{html}");
        assert_eq!(html.matches(r#"class="method-divider""#).count(), 1, "{html}");
    }

    /// C9, V3.2.1 (finding 19): tenant copy, labels and the tenant name are plain text, escaped
    /// on every page; `{tenant}` is filled, and its value escaped too.
    #[tokio::test]
    async fn copy_is_escaped() {
        let attack = r#"<script>alert(1)</script>"#;
        let mut m = method("password", "password", 100, &["INTERNAL"]);
        m.label = Some(attack.to_owned());
        let d = data(
            vec![m],
            None,
            &[
                (
                    "module.kn-identity.sign-in.heading",
                    "Hi {tenant} <img src=x onerror=alert(1)>",
                ),
                ("module.kn-identity.sign-out.done.text", attack),
                ("module.kn-identity.sign-in.failed", "\" onmouseover=\"alert(1)"),
            ],
        );
        let pages = Pages::new().for_data("<b>Acme</b>", &d);
        let form = SignInForm {
            failed: true,
            ..SignInForm::default()
        };
        let sign_in = body(pages.sign_in(&d.methods, &form, ORIGIN)).await;
        assert!(
            sign_in.contains("<h1>Hi &lt;b&gt;Acme&lt;&#x2f;b&gt; &lt;img src=x onerror=alert(1)&gt;</h1>"),
            "{sign_in}"
        );
        assert!(
            sign_in.contains(r#"aria-label="&lt;script&gt;alert(1)&lt;&#x2f;script&gt;""#),
            "{sign_in}"
        );
        assert!(sign_in.contains("&quot; onmouseover=&quot;alert(1)"), "{sign_in}");
        let signed_out = body(pages.signed_out()).await;
        for html in [&sign_in, &signed_out] {
            assert!(
                !html.contains("<script>") && !html.contains("<img src=x") && !html.contains("<b>Acme"),
                "{html}"
            );
        }
        assert!(
            signed_out.contains(r#"<span id="brand-name">&lt;b&gt;Acme&lt;&#x2f;b&gt;</span>"#),
            "{signed_out}"
        );
    }

    /// Kn-dev spec p9/09 R20: the sign-in data of a tenant with a tenant-wide password method and
    /// four `oidc` methods bound to the host node `h`, its ancestor `a`, its child `c` and its
    /// sibling `s`; core's `discoveryPath` is `path`.
    fn node_data(path: &[Uuid], nodes: [(&str, Uuid); 4]) -> crate::core_client::sign_in::SignInData {
        let mut data = crate::testing::seeded_sign_in();
        data["methods"][0]["id"] = serde_json::json!(Uuid::from_u128(899));
        for (i, (name, node)) in nodes.into_iter().enumerate() {
            data["methods"].as_array_mut().unwrap().push(serde_json::json!({
                "id": Uuid::from_u128(900 + i as u128), "name": name, "kind": "oidc", "label": name,
                "position": 10 + i, "userTypes": ["INTERNAL"], "provider": format!("{name}-idp"),
                "mfa": {"required": "never"}, "orgNodeId": node,
                "oidc": {"displayName": name, "issuer": format!("https://{name}.test"), "clientId": "c",
                         "authorizationEndpoint": format!("https://{name}.test/a"),
                         "tokenEndpoint": format!("https://{name}.test/t"),
                         "jwksUri": format!("https://{name}.test/j"),
                         "tokenEndpointAuthMethod": "client_secret_basic",
                         "scopes": ["openid", "email"], "idTokenSigningAlgs": ["RS256"],
                         "linkRule": "confirm-password", "emailTrust": "claim",
                         "issParameterSupported": false, "emailDomains": []}
            }));
        }
        data["discoveryPath"] = serde_json::json!(path);
        serde_json::from_value(data).unwrap()
    }

    /// R20 (C6): the page offers the tenant-wide methods and a node-bound one only at the
    /// discovery node or an ancestor: the host node's and its ancestor's, never its child's or
    /// its sibling's; at the root only the tenant-wide ones. The host node is the discovery node.
    #[tokio::test]
    async fn node_methods_follow_the_discovery_node() {
        let (tenant, a, h, c, s) = (
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(4),
            Uuid::from_u128(5),
        );
        let nodes = [("ancestor", a), ("host", h), ("child", c), ("sibling", s)];
        assert_eq!(discovery_node(tenant, Branding::host(h)), Some(h));
        assert_eq!(
            discovery_node(tenant, Branding::default().discovering(Some(c))),
            Some(c)
        );
        assert_eq!(discovery_node(tenant, Branding::default()), None, "the root");
        let names = |data: &crate::core_client::sign_in::SignInData| -> Vec<String> {
            data.page_methods().into_iter().map(|m| m.name).collect()
        };
        let at_host = node_data(&[h, a, tenant], nodes);
        assert_eq!(names(&at_host), ["password", "ancestor", "host"]);
        let at_root = node_data(&[tenant], nodes);
        assert_eq!(names(&at_root), ["password"]);
        // The page renders exactly those, and starting any enabled method stays possible (R20).
        let form = SignInForm {
            action: "/acme/login",
            start_action: "/acme/federation/start",
            ..SignInForm::default()
        };
        let html = body(Pages::new().sign_in_data(&at_host, &form, "https://app.test")).await;
        for (name, shown) in [("ancestor", true), ("host", true), ("child", false), ("sibling", false)] {
            assert_eq!(html.contains(&format!("id=\"method-{name}\"")), shown, "{name}: {html}");
        }
        assert!(at_root.oidc_method("child").is_some());
    }

    /// R20: the `kn_org_node` hint brands the page and never chooses its methods: an
    /// authorization naming a node as its hint, with no host, discovers at the root.
    #[test]
    fn the_hint_never_chooses_methods() {
        let (tenant, node) = (Uuid::from_u128(1), Uuid::from_u128(3));
        let url = format!("/acme/oauth2/authorize?client_id=x&kn_org_node={node}");
        let request = Branding::request(&url, None);
        assert_eq!(branding_node(tenant, request), Some(node), "the hint brands");
        assert_eq!(discovery_node(tenant, request), None, "and never discovers");
        // On a host, the hint at or below it brands; the host node discovers.
        let host = Uuid::from_u128(2);
        let hinted = Branding {
            host_node: Some(host),
            host_hint: Some(node),
            ..Branding::request(&url, None)
        };
        assert_eq!(branding_node(tenant, hinted), Some(node));
        assert_eq!(discovery_node(tenant, hinted), Some(host));
    }
}
