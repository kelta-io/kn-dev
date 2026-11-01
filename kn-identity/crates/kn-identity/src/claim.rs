//! Claim links (spec p1/09a → Claim links): the mint route `POST I/claim-links`, the claim page
//! `GET` and `POST I/claim`, the revocation on `kn.inval.principal.<userId>`, and the sweep.
//!
//! The token is 32 CSPRNG bytes, base64url; only its SHA-256 is stored, as a `Secret<[u8; 32]>`.
//! The URL is `I/claim#<token>`: the fragment reaches no server. No log line carries the token
//! or the URL; every mint, redeem, revoke and refused redeem writes one `security` line.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::core_client::{CoreError, Principal};
use crate::pages::{PASSWORDS_DIFFER, security_headers};
use crate::password::policy;
use crate::store::sql::{self, LinkInsertError, NewLink};
use crate::util::{b64url, b64url_decode, random_bytes, sha256};
use crate::web::{AppState, Identity, cors, pairs, resolve, single};

pub use crate::web::JSON_API;
/// `MANAGE_USERS`.
pub const MANAGE_USERS: &str = "MANAGE_USERS";
/// The durable consumer of `kn.inval.principal.>`.
pub const INVAL_CONSUMER: &str = "kn-identity-claim-links";
/// The stream of invalidations.
pub const INVAL_STREAM: &str = "KN_INVAL";

/// A new token: the plain value (for the URL only) and its stored hash.
pub struct NewToken {
    /// base64url of 32 random bytes.
    pub token: Secret<String>,
    /// SHA-256 of the 32 bytes.
    pub hash: Secret<[u8; 32]>,
}

impl std::fmt::Debug for NewToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NewToken")
    }
}

/// 256 bits from the OS CSPRNG.
pub fn new_token() -> NewToken {
    let bytes = random_bytes::<32>();
    NewToken {
        token: Secret::new(b64url(&bytes)),
        hash: Secret::new(sha256(&bytes)),
    }
}

/// The stored hash of a presented token; `None` when it is not 32 base64url bytes.
pub fn hash_of(token: &str) -> Option<Secret<[u8; 32]>> {
    let bytes = b64url_decode(token)?;
    (bytes.len() == 32).then(|| Secret::new(sha256(&bytes)))
}

/// Who minted a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Minter {
    /// The caller's tenant and user; `None` for `kn bootstrap`.
    pub caller: Option<(Uuid, Uuid)>,
    /// A platform admin or `kn bootstrap`.
    pub platform_admin: bool,
}

/// A minted link.
pub struct Minted {
    /// The link id.
    pub id: Uuid,
    /// The token (for the URL only).
    pub token: Secret<String>,
    /// The expiry.
    pub expires_at: Timestamp,
}

impl std::fmt::Debug for Minted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Minted")
            .field("id", &self.id)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Why a mint failed in the database.
#[derive(Debug, thiserror::Error)]
pub enum MintError {
    /// The user has a credential.
    #[error("the user has a credential")]
    CredentialExists,
    /// A concurrent mint won twice.
    #[error("a concurrent mint won")]
    Conflict,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// One `security` line of a link action.
pub fn audit(action: &str, link: Uuid, tenant: Uuid, user: Uuid, minter: Option<(Uuid, Uuid)>, reason: Option<&str>) {
    tracing::info!(
        target: "security",
        action,
        link_id = %link,
        tenant_id = %tenant,
        user_id = %user,
        actor_tenant_id = ?minter.map(|m| m.0),
        actor_user_id = ?minter.map(|m| m.1),
        reason = reason.unwrap_or_default(),
        "claim link"
    );
}

/// Mints a link for `user` (email `login`) in `tx`: refuses a user with a credential, revokes
/// the user's open links (`superseded`) and inserts the new one. A concurrent mint's open link
/// answers [`MintError::Conflict`]: the unique violation ends the transaction, so the caller
/// retries once in a new one and answers `409 CONFLICT` if that fails too (finding 16). The
/// caller commits.
pub async fn mint(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    login: &str,
    expires_at: Timestamp,
    minter: Minter,
) -> Result<Minted, MintError> {
    let tenant = tx.tenant().as_uuid();
    if sql::has_credential(tx, user).await? {
        return Err(MintError::CredentialExists);
    }
    for revoked in sql::revoke_open_links(tx, user, "superseded", None).await? {
        audit(
            "claim_link.revoked",
            revoked,
            tenant,
            user,
            minter.caller,
            Some("superseded"),
        );
    }
    let token = new_token();
    let link = NewLink {
        user_id: user,
        token_hash: &token.hash,
        login,
        expires_at,
        created_by_tenant_id: minter.caller.map(|c| c.0),
        created_by_user_id: minter.caller.map(|c| c.1),
        minted_by_platform_admin: minter.platform_admin,
    };
    match sql::insert_link(tx, &link).await {
        Ok(id) => {
            audit("claim_link.minted", id, tenant, user, minter.caller, None);
            Ok(Minted {
                id,
                token: token.token,
                expires_at,
            })
        }
        Err(LinkInsertError::OpenLinkExists) => Err(MintError::Conflict),
        Err(LinkInsertError::Db(e)) => Err(MintError::Db(e)),
    }
}

/// The URL of a link under the tenant issuer `I`.
pub fn url(issuer: &str, token: &Secret<String>) -> Secret<String> {
    Secret::new(format!("{issuer}/claim#{}", token.expose()))
}

fn api_error(status: StatusCode, code: &str, detail: &str, pointer: Option<&str>) -> Response {
    let mut error = json!({
        "status": status.as_str(),
        "code": code,
        "title": status.canonical_reason().unwrap_or("Error"),
        "detail": detail,
    });
    if let (Some(pointer), Some(object)) = (pointer, error.as_object_mut()) {
        object.insert("source".into(), json!({ "pointer": pointer }));
    }
    let mut response = (status, json!({ "errors": [error] }).to_string()).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_API));
    response
}

/// The mint body.
#[derive(Debug, PartialEq, Eq)]
pub struct MintBody {
    /// The target user.
    pub user_id: Uuid,
    /// The target tenant, when given.
    pub tenant_id: Option<Uuid>,
}

/// Reads `{"data":{"type":"claim-links","attributes":{"userId","tenantId"?}}}`.
pub fn parse_body(body: &str) -> Option<MintBody> {
    let value: Value = serde_json::from_str(body).ok()?;
    let data = value.get("data")?;
    if data.get("type")?.as_str()? != "claim-links" {
        return None;
    }
    let attributes = data.get("attributes")?.as_object()?;
    let uuid = |name: &str| {
        attributes
            .get(name)
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok())
    };
    Some(MintBody {
        user_id: uuid("userId")?,
        tenant_id: match attributes.get("tenantId") {
            None | Some(Value::Null) => None,
            Some(_) => Some(uuid("tenantId")?),
        },
    })
}

/// The mint decision (Q5) from the two principals, before any write.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Mint.
    Allow,
    /// `403` with this detail.
    Forbidden(&'static str),
    /// `400` at `/data/attributes/userId`.
    NotEligible,
}

/// Who may mint for whom: a platform admin for anyone; `MANAGE_USERS` for its own tenant's
/// users; nobody but a platform admin for a grant holder. The target must be `ACTIVE` and
/// `INTERNAL`.
pub fn decide(caller: &Principal, target: &Principal) -> Decision {
    let same_tenant = caller.tenant_id == target.tenant_id;
    if !same_tenant && !caller.platform_admin {
        return Decision::Forbidden("Platform admin required");
    }
    if same_tenant && !caller.platform_admin && !caller.has(MANAGE_USERS) {
        return Decision::Forbidden("MANAGE_USERS required");
    }
    if !target.is_active_internal() {
        return Decision::NotEligible;
    }
    if target.platform_admin && !caller.platform_admin {
        return Decision::Forbidden("Platform admins are managed by platform admins");
    }
    Decision::Allow
}

/// `POST I/claim-links`.
pub async fn mint_route(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let mut response = mint_answer(&state, &ctx, &body).await;
    security_headers(response.headers_mut());
    cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

async fn mint_answer(state: &Identity, ctx: &crate::web::TenantCtx, body: &str) -> Response {
    let unavailable = || api_error(StatusCode::SERVICE_UNAVAILABLE, "UNAVAILABLE", "Try again later", None);
    let Some(sub) = ctx.assertion.subject else {
        return api_error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Authentication required",
            None,
        );
    };
    let Some(request) = parse_body(body) else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "The body is not a claim-links document",
            None,
        );
    };
    let caller = match state.core.principal(ctx.id(), sub).await {
        Ok(p) if p.status == "ACTIVE" => p,
        Ok(_) | Err(CoreError::NotFound) => {
            return api_error(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Authentication required",
                None,
            );
        }
        Err(CoreError::Unavailable(_)) => return unavailable(),
    };
    let target_tenant = request.tenant_id.unwrap_or(ctx.id());
    if target_tenant != ctx.id() && !caller.platform_admin {
        return api_error(StatusCode::FORBIDDEN, "FORBIDDEN", "Platform admin required", None);
    }
    if target_tenant == ctx.id() && !caller.platform_admin && !caller.has(MANAGE_USERS) {
        return api_error(StatusCode::FORBIDDEN, "FORBIDDEN", "MANAGE_USERS required", None);
    }
    let not_found = || api_error(StatusCode::NOT_FOUND, "NOT_FOUND", "User not found", None);
    let Some(tenant) = state.tenants.by_id(target_tenant).filter(|t| t.is_routable()) else {
        return not_found();
    };
    let target = match state.core.principal(target_tenant, request.user_id).await {
        Ok(p) => p,
        Err(CoreError::NotFound) => return not_found(),
        Err(CoreError::Unavailable(_)) => return unavailable(),
    };
    match decide(&caller, &target) {
        Decision::Allow => {}
        Decision::Forbidden(detail) => return api_error(StatusCode::FORBIDDEN, "FORBIDDEN", detail, None),
        Decision::NotEligible => {
            return api_error(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The user is not an ACTIVE INTERNAL user",
                Some("/data/attributes/userId"),
            );
        }
    }
    let Ok(tenant_id) = kn_db::TenantId::from_uuid(tenant.id) else {
        return not_found();
    };
    let ttl = match state.settings.tenant(tenant_id).await {
        Ok(v) => v.claim_link_ttl(),
        Err(_) => return unavailable(),
    };
    let minter = Minter {
        caller: Some((ctx.id(), sub)),
        platform_admin: caller.platform_admin,
    };
    let expires_at = state.clock.now() + ttl;
    let scope = crate::store::scope(tenant_id);
    let mut minted = None;
    for _ in 0..2 {
        let Ok(mut tx) = state.db.begin_tenant(&scope).await else {
            return unavailable();
        };
        match mint(&mut tx, target.user_id, &target.email, expires_at, minter).await {
            Ok(m) => {
                if tx.commit().await.is_err() {
                    return unavailable();
                }
                minted = Some(m);
                break;
            }
            Err(MintError::CredentialExists) => {
                return api_error(
                    StatusCode::CONFLICT,
                    "CREDENTIAL_EXISTS",
                    "The user already has a password",
                    None,
                );
            }
            Err(MintError::Conflict) => continue,
            Err(MintError::Db(_)) => return unavailable(),
        }
    }
    let Some(minted) = minted else {
        return api_error(
            StatusCode::CONFLICT,
            "CONFLICT",
            "A concurrent request minted a link",
            None,
        );
    };
    let issuer = state.issuer.tenant_issuer(&tenant.slug);
    let link = url(&issuer, &minted.token);
    let document = json!({
        "data": {
            "type": "claim-links",
            "id": minted.id,
            "attributes": {
                "tenantId": tenant.id,
                "userId": target.user_id,
                "url": link.expose(),
                "expiresAt": minted.expires_at.to_string(),
            }
        }
    });
    let mut response = (StatusCode::CREATED, document.to_string()).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_API));
    response
}

/// `GET I/claim`: the static form; a token in the query is ignored (finding 15).
pub async fn page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    state.pages.claim(StatusCode::OK, &ctx.path("/claim"), "", &[])
}

/// `POST I/claim`: steps 1 to 5 of the claim page.
pub async fn redeem(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let token = field("token");
    let (new_password, confirm) = (field("newPassword"), field("confirmPassword"));
    let action = ctx.path("/claim");
    let (Some(scope), Some(tenant_id)) = (ctx.scope(), ctx.tenant_id()) else {
        return state.pages.unavailable();
    };
    // Step 1: the open link.
    let Some(hash) = hash_of(&token) else {
        return state.pages.link_expired();
    };
    let link = async {
        let mut tx = state.db.begin_tenant(&scope).await.ok()?;
        let link = sql::open_link(&mut tx, &hash, false).await.ok()?;
        tx.commit().await.ok()?;
        Some(link)
    }
    .await;
    let Some(link) = link else {
        return state.pages.unavailable();
    };
    let Some(link) = link else {
        return state.pages.link_expired();
    };
    // Step 2: the password rules.
    let values = match state.settings.tenant(tenant_id).await {
        Ok(v) => v,
        Err(_) => return state.pages.unavailable(),
    };
    let principal = match state.core.principal(ctx.id(), link.user_id).await {
        Ok(p) => Some(p),
        Err(CoreError::NotFound) => None,
        Err(CoreError::Unavailable(_)) => return state.pages.unavailable(),
    };
    let display_name = principal.as_ref().map(|p| p.name().to_owned()).unwrap_or_default();
    let mut errors = Vec::new();
    if new_password != confirm {
        errors.push(PASSWORDS_DIFFER.to_owned());
    }
    errors.extend(policy::violations(
        &values.password_rules(),
        &new_password,
        &link.login,
        &display_name,
    ));
    if !errors.is_empty() {
        return state.pages.claim(StatusCode::BAD_REQUEST, &action, &token, &errors);
    }
    // Step 3: the user still matches the link.
    let reason = match &principal {
        None => Some("user-changed"),
        Some(p) if !p.is_active_internal() || p.email != link.login => Some("user-changed"),
        Some(p) if p.platform_admin && !link.minted_by_platform_admin => Some("grant-holder"),
        Some(_) => None,
    };
    if let Some(reason) = reason {
        let revoked = async {
            let mut tx = state.db.begin_tenant(&scope).await.ok()?;
            sql::revoke_link(&mut tx, link.id, reason).await.ok()?;
            tx.commit().await.ok()
        }
        .await;
        if revoked.is_none() {
            return state.pages.unavailable();
        }
        audit(
            "claim_link.refused",
            link.id,
            ctx.id(),
            link.user_id,
            None,
            Some(reason),
        );
        return state.pages.link_expired();
    }
    // Step 4: the credential, once.
    let hashed = match state
        .hasher
        .hash(Secret::new(new_password), values.argon2(), values.hash_queue())
        .await
    {
        Ok(Some(hash)) => hash,
        Ok(None) | Err(_) => return state.pages.unavailable(),
    };
    let stored = async {
        let mut tx = state.db.begin_tenant(&scope).await.ok()?;
        let Some(open) = sql::open_link(&mut tx, &hash, true).await.ok()? else {
            return Some(false);
        };
        if !sql::insert_credential(&mut tx, open.user_id, &hashed, false)
            .await
            .ok()?
        {
            return Some(false);
        }
        if !sql::redeem_link(&mut tx, open.id).await.ok()? {
            return Some(false);
        }
        tx.commit().await.ok()?;
        Some(true)
    }
    .await;
    match stored {
        None => state.pages.unavailable(),
        Some(false) => state.pages.link_expired(),
        Some(true) => {
            audit("claim_link.redeemed", link.id, ctx.id(), link.user_id, None, None);
            // Step 5.
            let sign_in = values.ui_base_url().map(|base| format!("{base}/{}", ctx.tenant.slug));
            state.pages.password_set(sign_in.as_deref())
        }
    }
}

/// Revokes `user`'s open links created before `before` (the `kn.inval.principal` rule,
/// finding 16). Answers the revoked link ids.
pub async fn revoke_for_event(
    state: &Identity,
    tenant: Uuid,
    user: Uuid,
    before: Timestamp,
) -> Result<Vec<Uuid>, String> {
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|e| e.to_string())?;
    let mut tx = state
        .db
        .begin_tenant(&crate::store::scope(tenant_id))
        .await
        .map_err(|e| e.to_string())?;
    let revoked = sql::revoke_open_links(&mut tx, user, "user-changed", Some(before))
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    for link in &revoked {
        audit("claim_link.revoked", *link, tenant, user, None, Some("user-changed"));
    }
    Ok(revoked)
}

/// The sweep (start, reconnect, gap): revokes every open link whose user's principal no longer
/// matches (missing, not `ACTIVE` `INTERNAL`, or another email).
pub async fn sweep(state: &Identity) -> Result<usize, String> {
    let mut revoked = 0;
    for tenant in state.tenants.routable() {
        let tenant_id = kn_db::TenantId::from_uuid(tenant.id).map_err(|e| e.to_string())?;
        let scope = crate::store::scope(tenant_id);
        let open = {
            let mut tx = state.db.begin_tenant(&scope).await.map_err(|e| e.to_string())?;
            let open = sql::users_with_open_links(&mut tx).await.map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())?;
            open
        };
        for (user, login) in open {
            let stale = match state.core.principal(tenant.id, user).await {
                Ok(p) => !p.is_active_internal() || p.email != login,
                Err(CoreError::NotFound) => true,
                Err(CoreError::Unavailable(e)) => return Err(e),
            };
            if stale {
                let mut tx = state.db.begin_tenant(&scope).await.map_err(|e| e.to_string())?;
                let links = sql::revoke_open_links(&mut tx, user, "user-changed", None)
                    .await
                    .map_err(|e| e.to_string())?;
                tx.commit().await.map_err(|e| e.to_string())?;
                for link in &links {
                    audit("claim_link.revoked", *link, tenant.id, user, None, Some("user-changed"));
                }
                revoked += links.len();
            }
        }
    }
    Ok(revoked)
}

/// The revocation task on 09a's durable work consumer of `kn.inval.principal.>` on `KN_INVAL`
/// (spec 09b → User status, Missed events): the consumer first, then the gap sweep
/// ([`crate::sweeps::gap_sweep`], which ends with the claim-link sweep) beside it, so events are
/// handled while the sweep runs (review finding 1). Each event goes through
/// [`crate::sweeps::on_principal_event`]: acked when handled, nakked for redelivery when it
/// failed. A user or tenant the sweep could not finish is left for the next run; only a consumer
/// error ends the run, and the restartable task sweeps again on its next start (reconnect and gap
/// rule).
pub async fn run_revocations(
    state: &Identity,
    jetstream: &async_nats::jetstream::Context,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<(), String> {
    use async_nats::jetstream::consumer::{AckPolicy, DeliverPolicy, pull};

    let stream = jetstream.get_stream(INVAL_STREAM).await.map_err(|e| e.to_string())?;
    let consumer = stream
        .get_or_create_consumer(
            INVAL_CONSUMER,
            pull::Config {
                durable_name: Some(INVAL_CONSUMER.to_owned()),
                filter_subject: "kn.inval.principal.>".to_owned(),
                ack_policy: AckPolicy::Explicit,
                deliver_policy: DeliverPolicy::New,
                ack_wait: Duration::from_secs(30),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut messages = consumer.messages().await.map_err(|e| e.to_string())?;
    let sweep = crate::sweeps::gap_sweep(state);
    tokio::pin!(sweep);
    let mut sweeping = true;
    loop {
        let next = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            _swept = &mut sweep, if sweeping => {
                sweeping = false;
                continue;
            }
            next = messages.next() => next,
        };
        let Some(message) = next else {
            return Err("the invalidation consumer ended".to_owned());
        };
        let message = message.map_err(|e| e.to_string())?;
        let header = message
            .headers
            .as_ref()
            .and_then(|h| h.get(kn_nats::headers::TENANT_ID))
            .map(|v| v.as_str().to_owned());
        let handled =
            crate::sweeps::on_principal_event(state, &message.subject, header.as_deref(), &message.payload).await;
        crate::sweeps::settle(&message, handled).await?;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    pub(crate) fn principal(tenant: u128, user: u128) -> Principal {
        Principal {
            user_id: Uuid::from_u128(user),
            tenant_id: Uuid::from_u128(tenant),
            email: format!("u{user}@x.test"),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: Timestamp::UNIX_EPOCH,
            profile_id: None,
            profile_name: None,
            display_name: None,
            system_permissions: Vec::new(),
            platform_admin: false,
        }
    }

    #[test]
    fn token_has_256_bits() {
        let token = new_token();
        let bytes = b64url_decode(token.token.expose()).unwrap();
        assert_eq!(bytes.len(), 32);
        assert_eq!(hash_of(token.token.expose()).unwrap().expose(), token.hash.expose());
        assert!(hash_of("short").is_none());
        assert_ne!(new_token().token.expose(), token.token.expose());
    }

    #[test]
    fn link_url_holds_the_token_in_the_fragment() {
        let token = Secret::new("abc".to_owned());
        assert_eq!(
            url("https://auth.test/acme", &token).expose(),
            "https://auth.test/acme/claim#abc"
        );
    }

    /// Q5.
    #[test]
    fn authz_matrix() {
        let mut admin = principal(1, 10);
        admin.platform_admin = true;
        let mut manager = principal(1, 11);
        manager.system_permissions = vec![MANAGE_USERS.into()];
        let member = principal(1, 12);
        let target = principal(1, 20);
        let other_tenant_target = principal(2, 21);
        let mut holder = principal(1, 22);
        holder.platform_admin = true;
        let mut inactive = principal(1, 23);
        inactive.status = "INACTIVE".into();
        let mut portal = principal(1, 24);
        portal.user_type = "PORTAL".into();

        assert_eq!(decide(&admin, &target), Decision::Allow);
        assert_eq!(decide(&admin, &other_tenant_target), Decision::Allow);
        assert_eq!(decide(&admin, &holder), Decision::Allow);
        assert_eq!(decide(&manager, &target), Decision::Allow);
        assert_eq!(
            decide(&manager, &other_tenant_target),
            Decision::Forbidden("Platform admin required")
        );
        assert_eq!(
            decide(&manager, &holder),
            Decision::Forbidden("Platform admins are managed by platform admins")
        );
        assert_eq!(decide(&member, &target), Decision::Forbidden("MANAGE_USERS required"));
        assert_eq!(decide(&manager, &inactive), Decision::NotEligible);
        assert_eq!(decide(&manager, &portal), Decision::NotEligible);
    }

    #[test]
    fn mint_body() {
        let user = Uuid::now_v7();
        let body = json!({"data": {"type": "claim-links", "attributes": {"userId": user}}}).to_string();
        assert_eq!(
            parse_body(&body),
            Some(MintBody {
                user_id: user,
                tenant_id: None
            })
        );
        assert_eq!(parse_body(r#"{"data":{"type":"users","attributes":{}}}"#), None);
        assert_eq!(parse_body("nope"), None);
    }
}
