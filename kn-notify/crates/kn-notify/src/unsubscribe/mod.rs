//! One-click unsubscribe (kn-dev spec p5/13 C6–C11, a security path):
//! `GET`/`HEAD`/`POST /{slug}/notify/unsubscribe?t=…`.
//!
//! The token (C7) is the authenticator: it names the tenant, the message and the address, and
//! only a token of the edge assertion's tenant is valid. `GET` and `HEAD` show a confirmation
//! page and never write, since mail scanners prefetch every link; any `POST` unsubscribes,
//! whatever its body (RFC 8058's `List-Unsubscribe=One-Click` or the page's empty form). The
//! pages are the tenant's `message-templates` (C10), sanitized and served under a sandboxing CSP
//! (C11). Logs and metrics carry the outcome, never the address or the token.
pub mod token;

use crate::{
    api::Api,
    core_client::{Reason, Suppression},
    locale, metrics, template,
};
use axum::{
    body::{Body, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse as _, Response},
};
use kn_config::Secret;
use serde_json::json;
use std::{borrow::Cow, collections::HashSet, sync::Arc};
use uuid::Uuid;

/// The route (C13).
pub const PATH: &str = "/{slug}/notify/unsubscribe";
/// The largest body read (C9).
pub const MAX_BODY: usize = 4096;

/// A page and the template key it renders (C10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The confirmation, with the form (`200` on `GET`).
    Confirm,
    /// Unsubscribed (`200` on `POST`).
    Done,
    /// A bad token (`400`).
    Invalid,
    /// Core did not answer (`503`).
    Unavailable,
}
impl Page {
    /// The `message-templates` key.
    pub fn key(self) -> &'static str {
        match self {
            Self::Confirm => "notify.unsubscribe.confirm",
            Self::Done => "notify.unsubscribe.done",
            Self::Invalid => "notify.unsubscribe.invalid",
            Self::Unavailable => "notify.unsubscribe.unavailable",
        }
    }
    fn status(self) -> StatusCode {
        match self {
            Self::Confirm | Self::Done => StatusCode::OK,
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
    fn outcome(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Done => "unsubscribed",
            Self::Invalid => "invalid",
            Self::Unavailable => "unavailable",
        }
    }
    /// The fixed English page, used when the template read fails (C10): subject and body.
    pub fn fixed(self) -> (&'static str, &'static str) {
        match self {
            Self::Confirm => (
                "Unsubscribe",
                "<p>Confirm that you no longer want this workspace's newsletters and other optional mail. Account and security mail still reaches you.</p>",
            ),
            Self::Done => (
                "You are unsubscribed",
                "<p>You will no longer receive this workspace's optional mail.</p>",
            ),
            Self::Invalid => (
                "This link does not work",
                "<p>The unsubscribe link is not valid. Use the link of a recent message.</p>",
            ),
            Self::Unavailable => (
                "Try again later",
                "<p>We could not unsubscribe you just now. Please try the link again in a few minutes.</p>",
            ),
        }
    }
}

/// What a request's token and tenant come to.
enum Checked {
    /// A token of this tenant.
    Valid { tenant: Uuid, claims: token::Claims },
    /// The tenant, for its pages; the token is not valid here.
    Invalid(Option<Uuid>),
    /// Core could not answer.
    Unavailable(Option<Uuid>),
}

/// `GET` (and `HEAD`) `/{slug}/notify/unsubscribe` (C8): never writes.
pub async fn page(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let method = if parts.method == Method::HEAD {
        "HEAD"
    } else {
        "GET"
    };
    let page = match check(&api, &slug, &parts).await {
        Checked::Valid { tenant, .. } => (Page::Confirm, Some(tenant)),
        Checked::Invalid(tenant) => (Page::Invalid, tenant),
        Checked::Unavailable(tenant) => (Page::Unavailable, tenant),
    };
    respond(&api, &slug, &parts.headers, method, page).await
}

/// `POST /{slug}/notify/unsubscribe` (C9): the body is read and not interpreted.
pub async fn unsubscribe(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    if to_bytes(body, MAX_BODY).await.is_err() {
        metrics::unsubscribe("POST", "too_large");
        return (StatusCode::PAYLOAD_TOO_LARGE, Body::empty()).into_response();
    }
    let page = match check(&api, &slug, &parts).await {
        Checked::Valid { tenant, claims } => {
            let values = api.tenant_values(tenant).await;
            let written = match values {
                Ok(values) => {
                    let entry = Suppression {
                        address: claims.address.expose(),
                        reason: Reason::Unsubscribe,
                        message: Some(claims.message),
                        feedback_id: None,
                        detail: None,
                    };
                    api.core()
                        .suppress(tenant, &entry, values.core_timeout())
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                }
                Err(()) => false,
            };
            if written {
                (Page::Done, Some(tenant))
            } else {
                (Page::Unavailable, Some(tenant))
            }
        }
        Checked::Invalid(tenant) => (Page::Invalid, tenant),
        Checked::Unavailable(tenant) => (Page::Unavailable, tenant),
    };
    respond(&api, &slug, &parts.headers, "POST", page).await
}

/// The assertion's tenant (C13), `ACTIVE` with the path's slug, and a token of that tenant.
async fn check(api: &Api, slug: &str, parts: &axum::http::request::Parts) -> Checked {
    let Ok(assertion) = api
        .verifier
        .verify(&parts.headers, &parts.method, &parts.uri)
    else {
        return Checked::Invalid(None);
    };
    if !api.admitted() {
        return Checked::Unavailable(None);
    }
    let tenant = match api.active_tenant(assertion.tenant, slug).await {
        Ok(Some(tenant)) => tenant,
        Ok(None) => return Checked::Invalid(None),
        Err(()) => return Checked::Unavailable(None),
    };
    let token = parts.uri.query().and_then(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(name, _)| name == "t")
            .map(|(_, value)| value.into_owned())
    });
    match token
        .as_deref()
        .and_then(|token| token::open(&api.keys, token))
    {
        Some(claims) if claims.tenant == tenant => Checked::Valid { tenant, claims },
        _ => Checked::Invalid(Some(tenant)),
    }
}

/// The page's answer: the tenant's template (or the fixed page) and C11's headers.
async fn respond(
    api: &Api,
    slug: &str,
    request_headers: &HeaderMap,
    method: &'static str,
    (page, tenant): (Page, Option<Uuid>),
) -> Response {
    metrics::unsubscribe(method, page.outcome());
    let base = api.settings.platform().public_base_url();
    let action = form_action(base.as_deref(), slug);
    let rendered = match tenant {
        Some(tenant) => tenant_page(api, tenant, page, request_headers).await,
        None => None,
    };
    let document = match &rendered {
        Some((locale, subject, html)) => document(page, locale, subject, html),
        None => {
            let (subject, html) = page.fixed();
            document(page, "en", subject, html)
        }
    };
    let mut response = (page.status(), document).into_response();
    response.headers_mut().extend(headers(&action));
    if page == Page::Unavailable {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    }
    if method == "HEAD" {
        *response.body_mut() = Body::empty();
    }
    response
}

/// The CSP's `form-action` source: this page's URL without its query (C11).
pub fn form_action(base: Option<&str>, slug: &str) -> String {
    match base {
        Some(base) => format!("{base}/{slug}/notify/unsubscribe"),
        None => "'self'".to_owned(),
    }
}

/// C11's headers, every one set by kn-notify.
pub fn headers(form_action: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let csp = format!(
        "sandbox allow-forms; default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action {form_action}; frame-ancestors 'none'; base-uri 'none'"
    );
    let pairs = [
        (
            header::CONTENT_TYPE,
            Cow::Borrowed("text/html; charset=utf-8"),
        ),
        (header::CACHE_CONTROL, Cow::Borrowed("no-store")),
        (header::REFERRER_POLICY, Cow::Borrowed("no-referrer")),
        (header::X_CONTENT_TYPE_OPTIONS, Cow::Borrowed("nosniff")),
        (header::CONTENT_SECURITY_POLICY, Cow::Owned(csp)),
    ];
    for (name, value) in pairs {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    headers
}

/// The first language of `Accept-Language` that is a locale tag, if any.
pub fn accept_language(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::ACCEPT_LANGUAGE)?.to_str().ok()?;
    let mut ranges: Vec<(f32, usize, &str)> = value
        .split(',')
        .enumerate()
        .filter_map(|(index, range)| {
            let mut parts = range.split(';');
            let tag = parts.next()?.trim();
            let quality = parts
                .find_map(|part| part.trim().strip_prefix("q="))
                .map_or(Some(1.0), |q| q.trim().parse::<f32>().ok())?;
            (quality > 0.0 && locale::normalize(tag).is_some()).then_some((quality, index, tag))
        })
        .collect();
    ranges.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    ranges.first().map(|(_, _, tag)| (*tag).to_owned())
}

/// The tenant's page in the request's language (C10): `(locale, subject, html)`, or `None`
/// when the template read or its render fails.
async fn tenant_page(
    api: &Api,
    tenant: Uuid,
    page: Page,
    request_headers: &HeaderMap,
) -> Option<(String, String, String)> {
    let values = api.tenant_values(tenant).await.ok()?;
    let found = api
        .core()
        .tenant(tenant, values.core_timeout())
        .await
        .ok()
        .flatten()?;
    let requested = accept_language(request_headers);
    let candidates = locale::candidates(
        requested.as_deref(),
        &values.default_locale(),
        &values.default_locale(),
    )
    .ok()?;
    let templates = api
        .core()
        .templates(tenant, page.key(), &candidates, values.core_timeout())
        .await
        .ok()
        .flatten()?;
    let chosen = locale::choose(
        templates
            .variants
            .iter()
            .map(|variant| variant.locale.as_str()),
        requested.as_deref(),
        &values.default_locale(),
        &values.default_locale(),
    )
    .ok()
    .flatten()?;
    let variant = templates
        .variants
        .iter()
        .find(|variant| variant.locale == chosen)?;
    let rendered = template::render(
        template::Sources {
            subject: &variant.subject,
            html: &variant.html,
            text: None,
        },
        template::Context {
            tenant_name: &found.name,
            tenant_slug: &found.slug,
            tenant_brand: &template::Brand::checked(
                templates.brand.logo_url.as_deref(),
                templates.brand.primary_color.as_deref(),
            ),
            recipient: &Secret::new(String::new()),
            variables: &json!({}),
        },
        kn_template::Limits {
            fuel: values.fuel(),
            max_bytes: values.message_bytes(),
        },
    )
    .ok()?;
    Some((
        variant.locale.clone(),
        rendered.subject.expose().clone(),
        rendered.html.expose().clone(),
    ))
}

/// The fixed document (C10): `<title>` and `<h1>` from the subject (text-escaped), the
/// sanitized `html` part, and on the confirmation the form, whose button is the subject.
pub fn document(page: Page, locale: &str, subject: &str, html: &str) -> String {
    let subject = escape(subject);
    let lang = escape(locale);
    let body = sanitize(html);
    let form = if page == Page::Confirm {
        format!("<form method=\"post\"><button type=\"submit\">{subject}</button></form>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html>\n<html lang=\"{lang}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{subject}</title></head><body><main><h1>{subject}</h1>{body}{form}</main></body></html>\n"
    )
}

/// HTML-escapes text for an element or a quoted attribute.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The page's allowlist (C10): no `script`, `style`, `meta`, `base`, `link`, `form`, `input`,
/// `button`, `iframe`, `object` or `embed`; no `on*` attribute; inline `style` attributes kept;
/// `href` only `https:`, `http:` or `mailto:`; `img` `src` only `data:`.
pub fn sanitize(html: &str) -> String {
    let removed = [
        "script", "style", "meta", "base", "link", "form", "input", "button", "iframe", "object",
        "embed",
    ];
    let mut builder = ammonia::Builder::default();
    builder
        .rm_tags(removed)
        .add_generic_attributes(["style"])
        .url_schemes(HashSet::from(["https", "http", "mailto", "data"]))
        .url_relative(ammonia::UrlRelative::Deny)
        .attribute_filter(|element, attribute, value| {
            let lower = value.trim_start().to_ascii_lowercase();
            match (element, attribute) {
                ("img", "src") => lower.starts_with("data:").then_some(value.into()),
                (_, "src") => None,
                (_, "href") => (!lower.starts_with("data:")).then_some(value.into()),
                _ => Some(value.into()),
            }
        });
    builder.clean(html).to_string()
}

#[cfg(test)]
mod tests;
