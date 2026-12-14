//! Home-realm discovery (kn-dev spec p9/09 R21, R22): an email's domain finds the sign-in method
//! of the tenant's `ACTIVE` email domain at or below the page's discovery node (R20), and starts it
//! exactly as `POST I/federation/start` does.
//!
//! - **The form** (`form#home-realm`, R21): shown when the sign-in data says the tenant has a
//!   discoverable domain (`homeRealmForm`); it posts `email`, `auth_request` and `authorize_url`
//!   to `POST I/federation/discover`, bound to the browser as the start is.
//! - **The post**: only the email's domain reaches core (`homeRealmDomain`), never the email, and
//!   nothing of it reaches the provider. A miss of any kind (no `@`, over 320 characters, an
//!   unknown, pending or lapsed domain, one without a method, outside the discovery node, a method
//!   disabled or not ready) answers the same sign-in page, `200`, with `#username` filled and
//!   `#home-realm-none`.
//! - **`login_hint`** (R22): an authorization request with no `idp_hint` whose `login_hint`
//!   discovers a method starts it instead of showing the page ([`hinted`]); the caller has already
//!   signed in from a session, and `prompt=none` never gets here.
//!
//! Core finds the domain (it holds the email domains and the tree); kn-identity starts only a
//! method its sign-in data names as enabled and ready ([`SignInData::oidc_method`]).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use kn_service::RequestId;
use tokio::time::Instant;

use super::flow::{Found, begin, pending_of};
use crate::audit::attempt::{Attempt, detach};
use crate::core_client::sign_in::{OidcProvider, SignInData, SignInMethod};
use crate::oidc::Pending;
use crate::oidc::signin::{OTHER_BROWSER, cookie_spec, form_data_with, origin_of, restart_sign_in};
use crate::pages::SignInForm;
use crate::pages::read::tenant_pages;
use crate::web::{AppState, Identity, TenantCtx, pairs, resolve, single};

/// `I/federation/discover`.
pub const DISCOVER: &str = "/federation/discover";

/// The longest email the form reads (RFC 5321's path limit, R21 step 1).
pub const MAX_EMAIL_CHARS: usize = 320;

/// The longest domain sent to core (`homeRealmDomain`, a DNS name).
pub const MAX_DOMAIN_CHARS: usize = 253;

/// `form#home-realm`'s action, or `""` when the page shows no form (R21: the tenant has no
/// discoverable email domain).
pub fn action(ctx: &TenantCtx, data: &SignInData) -> String {
    if data.home_realm_form {
        ctx.path(DISCOVER)
    } else {
        String::new()
    }
}

/// R21 step 1 (kn-dev spec p9/09 R2's match): the part after the email's last `@`, ASCII
/// lower-cased. `None` (a miss) for an email over [`MAX_EMAIL_CHARS`] characters, without an
/// `@`, or whose domain is empty or longer than [`MAX_DOMAIN_CHARS`].
pub fn domain_of(email: &str) -> Option<String> {
    let email = email.trim();
    if email.chars().count() > MAX_EMAIL_CHARS {
        return None;
    }
    let (_, domain) = email.rsplit_once('@')?;
    let domain = domain.to_ascii_lowercase();
    (!domain.is_empty() && domain.len() <= MAX_DOMAIN_CHARS).then_some(domain)
}

/// The method `data` discovered for `domain`: core's `homeRealm` for exactly that domain, naming
/// an enabled, ready `oidc` method. Anything else is a miss.
pub fn discovered<'d>(data: &'d SignInData, domain: &str) -> Option<(&'d SignInMethod, &'d OidcProvider)> {
    let realm = data.home_realm.as_ref()?;
    if !realm.domain.eq_ignore_ascii_case(domain) {
        return None;
    }
    data.oidc_method(&realm.method)
}

/// R22: the started method's `303` for `login_hint`, or `None` (the page renders) when it
/// discovers nothing or the start could not be stored.
pub async fn hinted(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    auth_request: &str,
    pending: &Pending,
    login_hint: &str,
) -> Option<Response> {
    let domain = domain_of(login_hint)?;
    let data = form_data_with(state, ctx, headers, pending.branding(), Some(&domain)).await?;
    if !data.home_realm_form {
        return None;
    }
    let (method, provider) = discovered(&data, &domain)?;
    let tenant_values = state.settings.tenant(ctx.tenant_id()?).await.ok()?;
    begin(state, ctx, &tenant_values, auth_request, pending, method, provider).await
}

/// `POST I/federation/discover` (form `auth_request`, `authorize_url`, `email`; R21).
pub async fn discover(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| discover_attempt(task, attempt, ctx, headers, body),
    )
    .await
}

async fn discover_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
) -> Response {
    let unavailable = || state.pages.for_tenant(&ctx.tenant.name).unavailable();
    if !attempt.admit(&ctx, &headers).await {
        return unavailable();
    }
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (auth_request, authorize_url, email) = (field("auth_request"), field("authorize_url"), field("email"));
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return unavailable();
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let pending = match pending_of(&state, &ctx, &headers, &spec, &auth_request).await {
        Found::Open(read) => read.value,
        Found::Gone => return restart_sign_in(&state, &ctx, &headers, &spec, &authorize_url).await,
        Found::Other => return tenant_pages(&state, &ctx, &headers).await.sign_in_error(OTHER_BROWSER),
        Found::Unavailable => return unavailable(),
    };
    let domain = domain_of(&email);
    let Some(data) = form_data_with(&state, &ctx, &headers, pending.branding(), domain.as_deref()).await else {
        return unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let found = domain
        .as_deref()
        .filter(|_| data.home_realm_form)
        .and_then(|domain| discovered(&data, domain));
    if let Some((method, provider)) = found {
        return begin(&state, &ctx, &tenant_values, &auth_request, &pending, method, provider)
            .await
            .unwrap_or_else(|| pages.unavailable());
    }
    // Every miss: the same page, `#username` filled, `#home-realm-none`.
    let login_action = ctx.path("/login");
    let start = ctx.path(super::flow::START);
    let magic_link_action = ctx.path(crate::magic_link::REQUEST);
    let forgot = crate::recovery::forgot_url(&ctx, &tenant_values, &auth_request, data.org_node_id);
    let home_realm_action = action(&ctx, &data);
    let form = SignInForm {
        action: &login_action,
        auth_request: &auth_request,
        authorize_url: &pending.authorize_url,
        login_hint: &email,
        failed: false,
        expired: false,
        start_action: &start,
        federation_failed: None,
        federation_pending: false,
        forgot_url: &forgot,
        password_reset: false,
        magic_link_action: &magic_link_action,
        magic_link: crate::pages::MagicLinkNotice::None,
        changed: false,
        home_realm_action: &home_realm_action,
        home_realm_none: true,
    };
    pages.sign_in_data(&data, &form, &origin_of(&pending.grant.redirect_uri))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R21 step 1: the part after the last `@`, lower-cased; a miss without `@` or over 320
    /// characters.
    #[test]
    fn domain_of_reads_the_last_at() {
        assert_eq!(domain_of("Ada@Example.TEST").as_deref(), Some("example.test"));
        assert_eq!(domain_of("\"a@b\"@acme.test").as_deref(), Some("acme.test"));
        assert_eq!(domain_of("no-at.test"), None);
        assert_eq!(domain_of("ada@"), None);
        let long = format!("{}@acme.test", "a".repeat(MAX_EMAIL_CHARS));
        assert_eq!(domain_of(&long), None);
        let edge = format!("{}@acme.test", "a".repeat(MAX_EMAIL_CHARS - "@acme.test".len()));
        assert_eq!(domain_of(&edge).as_deref(), Some("acme.test"));
    }
}
