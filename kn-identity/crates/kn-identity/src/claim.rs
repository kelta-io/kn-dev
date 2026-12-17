//! Claim links (spec p1/09a → Claim links): the mint route `POST I/claim-links`, the claim page
//! `GET` and `POST I/claim`, the revocation on `kn.inval.principal.<userId>`, and the sweep.
//!
//! The token is 32 CSPRNG bytes, base64url; only its SHA-256 is stored, as a `Secret<[u8; 32]>`.
//! The URL is `I/claim#<token>`: the fragment reaches no server. No log line carries the token
//! or the URL; every mint, redeem, revoke and refused redeem writes one `security` line.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use kn_jsonapi::{ErrorObject, Resource};
use kn_service::RequestId;
use serde_json::Value;
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::attempt::{Attempt, detach};
use crate::audit::links::{self, Acting};
use crate::audit::outcome::{Refused, settle_redeem};
use crate::core_client::{CoreError, Principal};
use crate::pages::branding::with_node;
use crate::pages::read::tenant_pages_at;
use crate::pages::security_headers;
use crate::pages::{Branding, branding_node};
use crate::store::sql;
use crate::util::{b64url, b64url_decode, random_bytes, sha256};
use crate::web::{
    AppState, Identity, REQUIRED, api_created, api_error, cors, create_attributes, field_error, pairs, resolve, single,
};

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

/// The prefix of a link-code (kn-dev spec p5/11 → Terms): a sign-in link minted with a headless
/// request, redeemed only at the token endpoint.
pub const LINK_CODE_PREFIX: &str = "ksl_";

/// A link-code: `ksl_` and base64url of 32 CSPRNG bytes; only the bytes' SHA-256 is stored, as for
/// every claim link (`claim::mint` takes the prefix from the purpose and the request).
pub fn new_link_code() -> NewToken {
    let bytes = random_bytes::<32>();
    NewToken {
        token: Secret::new(format!("{LINK_CODE_PREFIX}{}", b64url(&bytes))),
        hash: Secret::new(sha256(&bytes)),
    }
}

/// The stored hash of a presented link-code; `None` when it has no `ksl_` prefix or its rest is
/// not 32 base64url bytes.
pub fn link_code_hash(code: &str) -> Option<Secret<[u8; 32]>> {
    code.strip_prefix(LINK_CODE_PREFIX).and_then(hash_of)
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

/// Explicit offline/bootstrap mint: captures the current Core semantic generation and
/// credential epoch under metadata-before-user locks. It creates no runtime work or mail;
/// the caller commits the one-time file/password handoff transaction.
pub async fn mint(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    login: &str,
    expires_at: Timestamp,
    minter: Minter,
    queue: &kn_audit::AuditQueue,
    staged: &mut Staged,
) -> Result<Minted, MintError> {
    let tenant = tx.tenant();
    tx.security_metadata_shared(tenant)
        .await
        .map_err(|_| sqlx::Error::Protocol("claim metadata guard unavailable".into()))?;
    let lock = sql::lock_user(tx, user).await?;
    let current = core_identity_data::security::target(tx, user)
        .await?
        .ok_or_else(|| sqlx::Error::Protocol("claim target unavailable".into()))?;
    if !current.tenant_active
        || current.status != "ACTIVE"
        || current.user_type != "INTERNAL"
        || current.email.as_deref() != Some(login)
    {
        return Err(MintError::Db(sqlx::Error::Protocol("claim target changed".into())));
    }
    if sql::has_credential(tx, user).await? {
        return Err(MintError::CredentialExists);
    }
    let generation =
        crate::core_client::security::Generation::parse(&current.subject_generation, tenant.as_uuid(), user)
            .map_err(|_| sqlx::Error::Protocol("claim generation unavailable".into()))?;
    let epoch = crate::delivery::store::credential_epoch(tx, &lock)
        .await
        .map_err(|_| sqlx::Error::Protocol("claim credential epoch unavailable".into()))?;
    let token = new_token();
    let id = Uuid::now_v7();
    let revoked = crate::delivery::store::insert_link(
        tx,
        &lock,
        crate::delivery::store::NewLink {
            id,
            row: sql::NewLink {
                user_id: user,
                token_hash: &token.hash,
                login,
                expires_at,
                created_by_tenant_id: minter.caller.map(|v| v.0),
                created_by_user_id: minter.caller.map(|v| v.1),
                minted_by_platform_admin: minter.platform_admin,
            },
            purpose: crate::delivery::crypto::Purpose::FirstPassword,
            generation: &generation,
            credential_epoch: epoch,
            resume: None,
            headless: None,
            activates: false,
        },
    )
    .await
    .map_err(|_| sqlx::Error::Protocol("claim link storage unavailable".into()))?;
    let acting = minter
        .caller
        .map_or_else(Acting::operator, |caller| Acting::caller(tenant.as_uuid(), caller));
    links::stage_minted(
        queue,
        tx,
        staged,
        &acting,
        user,
        id,
        expires_at,
        crate::delivery::crypto::Purpose::FirstPassword,
    )
    .await
    .map_err(|_| sqlx::Error::Protocol("claim link audit unavailable".into()))?;
    for old in revoked {
        audit(
            "claim_link.revoked",
            old,
            tenant.as_uuid(),
            user,
            minter.caller,
            Some("superseded"),
        );
    }
    audit("claim_link.minted", id, tenant.as_uuid(), user, minter.caller, None);
    Ok(Minted {
        id,
        token: token.token,
        expires_at,
    })
}

/// The URL of a link under the tenant issuer `I`.
pub fn url(issuer: &str, token: &Secret<String>) -> Secret<String> {
    Secret::new(format!("{issuer}/claim#{}", token.expose()))
}

/// The mint body.
#[derive(Debug, PartialEq, Eq)]
pub struct MintBody {
    /// The target user.
    pub user_id: Uuid,
    /// The target tenant, when given.
    pub tenant_id: Option<Uuid>,
}

/// The JSON:API type of the mint body and answer.
pub const TYPE: &str = "claim-links";

/// Reads `{"data":{"type":"claim-links","attributes":{"userId","tenantId"?}}}`: the document
/// checks of [`create_attributes`] (`400`, `409` `TYPE_CONFLICT`, `403` `CLIENT_ID_UNSUPPORTED`),
/// then `userId` (required, a UUID) and `tenantId` (absent, `null` or a UUID), each a field error
/// at its pointer.
// An error object is the refusal path's value, built once per refused request (as in
// kn-jsonapi); boxing it would only move the allocation.
#[allow(clippy::result_large_err)]
pub fn parse_body(body: &str) -> Result<MintBody, ErrorObject> {
    let attributes = create_attributes(body, TYPE)?;
    let uuid = |name: &str, prefix: &str| match attributes.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .and_then(|v| crate::wire::stored(prefix, v))
            .map(Some)
            .ok_or_else(|| {
                field_error(
                    "type",
                    "Invalid id, expected a wire id",
                    &format!("/data/attributes/{name}"),
                )
            }),
    };
    let user_id = uuid("userId", crate::wire::USER)?
        .ok_or_else(|| field_error("required", REQUIRED, "/data/attributes/userId"))?;
    Ok(MintBody {
        user_id,
        tenant_id: uuid("tenantId", crate::wire::TENANT)?,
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
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answers = Answers {
        request_id: &request_id,
        path: uri.path(),
    };
    let mut response = mint_answer(&state, &ctx, &body, &answers).await;
    security_headers(response.headers_mut());
    cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

/// The request id and path of one mint's error documents.
struct Answers<'a> {
    request_id: &'a RequestId,
    path: &'a str,
}

impl Answers<'_> {
    fn error(&self, status: StatusCode, code: &str, detail: &str) -> Response {
        self.object(ErrorObject::new(status, code, detail))
    }

    fn object(&self, error: ErrorObject) -> Response {
        api_error(self.request_id, self.path, error)
    }
}

async fn mint_answer(state: &Identity, ctx: &crate::web::TenantCtx, body: &str, answers: &Answers<'_>) -> Response {
    if ctx.assertion.subject.is_none() {
        return answers.error(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Authentication required");
    }
    if ctx.assertion.amr != Some(kn_service::assertion::Amr::Oidc) {
        return answers.error(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "A signed-in OIDC session is required",
        );
    }
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(error) => return answers.object(error),
    };
    let (minted, issuer) = match crate::delivery::manual::mint(
        state,
        ctx,
        crate::delivery::commands::Target {
            user: request.user_id,
            tenant: request.tenant_id,
        },
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return answers.object(error.object()),
    };
    let link = url(&issuer, &minted.token);
    let resource = Resource::new(TYPE, crate::wire::wire(crate::wire::CLAIM_LINK, minted.id))
        .attribute(
            "tenantId",
            crate::wire::wire(crate::wire::TENANT, request.tenant_id.unwrap_or(ctx.id())),
        )
        .attribute("userId", crate::wire::wire(crate::wire::USER, request.user_id))
        .attribute("url", link.expose().as_str())
        .attribute("expiresAt", minted.expires_at.to_string());
    api_created(answers.request_id, answers.path, resource)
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
    // Kn-dev spec p9/08 R15 (c): the mailed link's `kn_org_node` brands the page and its post.
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    let pages = tenant_pages_at(&state, &ctx, &headers, node).await;
    pages.claim(StatusCode::OK, &with_node(&ctx.path("/claim"), pages.node()), "", &[])
}

/// `POST I/claim`: steps 1 to 5 of the claim page, as one attempt detached from the request.
pub async fn redeem(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = tokio::time::Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    let node = branding_node(ctx.id(), Branding::page(uri.query()));
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| redeem_attempt(task, attempt, ctx, headers, body, node),
    )
    .await
}

/// A redeem that changes no password holds its permit through the floor, and answers there (spec
/// p2/11 → One answer for every failure); step 2 comes before its first read.
async fn redeem_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: crate::web::TenantCtx,
    headers: HeaderMap,
    body: String,
    node: Option<Uuid>,
) -> Response {
    // A tenant page: themed when the sign-in data reads, the built-in look otherwise (fail open).
    let pages = tenant_pages_at(&state, &ctx, &headers, node).await;
    if !attempt.admit(&ctx, &headers).await {
        return pages.unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return pages.unavailable();
    };
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let token = field("token");
    let (new_password, confirm) = (field("newPassword"), field("confirmPassword"));
    let action = with_node(&ctx.path("/claim"), pages.node());
    let (Some(scope), Some(tenant_id)) = (ctx.scope(), ctx.tenant_id()) else {
        attempt.pad().await;
        return pages.unavailable();
    };
    let Ok(values) = state.settings.tenant(tenant_id).await else {
        attempt.pad().await;
        return pages.unavailable();
    };
    attempt.set_floor(values.min_failure());
    // Step 1: the open link.
    let Some(hash) = hash_of(&token) else {
        return if settle_redeem(&attempt, decided, Refused::Malformed, &values).await {
            expired_page(&pages, &ctx, &values)
        } else {
            pages.unavailable()
        };
    };
    let link = tokio::time::timeout_at(deadline, async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:claim"))
            .await
            .ok()?;
        tx.bound_security_deadline(deadline).ok()?;
        let link = sql::open_link(&mut tx, &hash, false).await.ok()?;
        tx.commit().await.ok()?;
        Some(link)
    })
    .await
    .ok()
    .flatten();
    let Some(link) = link else {
        attempt.pad().await;
        return pages.unavailable();
    };
    let copy = Secret::new(*hash.expose());
    let Some(link) = link else {
        return if settle_redeem(&attempt, decided, Refused::Token(copy), &values).await {
            expired_page(&pages, &ctx, &values)
        } else {
            pages.unavailable()
        };
    };
    // A sign-in link (kn-dev spec p5/10) is redeemed only at `I/magic-link/redeem`: here it is
    // as unknown as any other token.
    // A link-code (kn-dev spec p5/11) only at the token endpoint.
    if matches!(link.purpose.as_str(), "MAGIC_LINK" | "PORTAL_INVITE" | "PORTAL_SIGNUP") || link.client_id.is_some() {
        return if settle_redeem(&attempt, decided, Refused::Token(copy), &values).await {
            pages.link_expired()
        } else {
            pages.unavailable()
        };
    }
    if link.subject_generation.is_none() || link.credential_epoch.is_none() {
        attempt.pad().await;
        return pages.unavailable();
    }
    use crate::delivery::redeem::{self, Outcome};
    match redeem::apply(
        &state,
        &attempt,
        tenant_id,
        &link,
        &hash,
        Secret::new(new_password),
        &confirm,
        deadline,
    )
    .await
    {
        Err(_) => {
            attempt.pad().await;
            pages.unavailable()
        }
        Ok(Outcome::Expired) => {
            if settle_redeem(&attempt, decided, Refused::Token(copy), &values).await {
                expired_page(&pages, &ctx, &values)
            } else {
                pages.unavailable()
            }
        }
        Ok(Outcome::Invalid(errors)) => {
            let refused = Refused::Policy {
                link: link.id,
                user: link.user_id,
                purpose: link.purpose.clone(),
            };
            if settle_redeem(&attempt, decided, refused, &values).await {
                pages.claim(StatusCode::BAD_REQUEST, &action, &token, &errors)
            } else {
                pages.unavailable()
            }
        }
        Ok(Outcome::TooMany(retry)) => {
            let refused = Refused::Policy {
                link: link.id,
                user: link.user_id,
                purpose: link.purpose.clone(),
            };
            if settle_redeem(&attempt, decided, refused, &values).await {
                let errors = [crate::pages::TOO_MANY_ATTEMPTS.into()];
                crate::audit::attempt::limited(pages.claim(StatusCode::BAD_REQUEST, &action, &token, &errors), retry)
            } else {
                pages.unavailable()
            }
        }
        Ok(Outcome::Busy) => {
            attempt.pad().await;
            let mut response = pages.unavailable();
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static("1"),
            );
            response
        }
        Ok(Outcome::Changed(changed)) => {
            audit("claim_link.redeemed", link.id, ctx.id(), link.user_id, None, None);
            // kn-dev spec p5/03 reset step 5: a mailed link proved the address.
            if changed.mailed {
                crate::recovery::stamp_after_redeem(&state, tenant_id, link.user_id, &link.login, changed.purpose)
                    .await;
            }
            if changed.purpose == crate::delivery::crypto::Purpose::PasswordReset {
                // Step 6: the same browser resumes its pending sign-in; any other gets the shell's.
                let resume = crate::recovery::resume_after_reset(&state, &ctx, &headers, &link).await;
                let slug = &ctx.tenant.slug;
                let next = resume.or_else(|| crate::recovery::shell_login(&values, slug));
                let tokens = crate::recovery::shell_tokens(&values, slug);
                return pages.password_reset(next.as_deref(), tokens.as_deref());
            }
            let sign_in = changed.base.map(|base| format!("{base}/{}", ctx.tenant.slug));
            pages.password_set(sign_in.as_deref())
        }
    }
}

/// The "Link expired" page; with recovery on, it links to `I/forgot-password` (kn-dev spec p5/03
/// C8).
fn expired_page(
    pages: &crate::pages::Pages,
    ctx: &crate::web::TenantCtx,
    values: &crate::settings::Values,
) -> Response {
    if values.recovery().enabled {
        pages.link_expired_with(&ctx.path(crate::recovery::FORGOT_PATH))
    } else {
        pages.link_expired()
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
        .begin_tenant(
            &crate::store::scope(tenant_id),
            kn_db::NodeBinding::root("kn-identity:claim"),
        )
        .await
        .map_err(|e| e.to_string())?;
    let revoked = sql::revoke_open_links(&mut tx, user, "user-changed", Some(before))
        .await
        .map_err(|e| e.to_string())?;
    let mut staged = Staged::new();
    links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), user)
        .await
        .map_err(|e| e.to_string())?;
    staged.commit(&state.audit, tx).await.map_err(|e| e.to_string())?;
    for link in &revoked {
        audit("claim_link.revoked", *link, tenant, user, None, Some("user-changed"));
    }
    Ok(revoked)
}

/// The sweep (start, reconnect, gap): revokes every open link whose user's principal no longer
/// matches (missing, not `ACTIVE` `INTERNAL` or `PORTAL`, or another email); a pending invitee's
/// activating link stays while the email matches (kn-dev spec p9/07 R22). A portal user only
/// ever holds sign-in links (kn-dev spec p5/10 → Sign-in links); the redeem re-checks the rest
/// (the offer, the grant holder) under the user lock.
pub async fn sweep(state: &Identity) -> Result<usize, String> {
    let mut revoked = 0;
    for tenant in state.tenants.routable() {
        let tenant_id = kn_db::TenantId::from_uuid(tenant.id).map_err(|e| e.to_string())?;
        let scope = crate::store::scope(tenant_id);
        let open = {
            let mut tx = state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:claim"))
                .await
                .map_err(|e| e.to_string())?;
            let open = sql::users_with_open_links(&mut tx).await.map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())?;
            open
        };
        for (user, login) in open {
            // Kn-dev spec p9/07 R22: a pending invitee keeps the link that activates it, while
            // its email is the link's; the redeem checks the rest under the user lock.
            let (stale, keep_activating) = match state.core.principal(tenant.id, user).await {
                Ok(p) => {
                    let same_email = p.email.as_deref() == Some(login.as_str());
                    let invitee = p.status == "PENDING_ACTIVATION"
                        && matches!(p.user_type.as_str(), "INTERNAL" | crate::core_client::sign_in::PORTAL);
                    (
                        !(p.is_active_internal() || p.is_active_portal()) || !same_email,
                        invitee && same_email,
                    )
                }
                Err(CoreError::NotFound) => (true, false),
                Err(CoreError::Unavailable(e)) => return Err(e),
            };
            if stale {
                let mut tx = state
                    .db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:claim"))
                    .await
                    .map_err(|e| e.to_string())?;
                let swept = sql::revoke_open_links_but(&mut tx, user, "user-changed", None, keep_activating)
                    .await
                    .map_err(|e| e.to_string())?;
                let mut staged = Staged::new();
                links::stage_revoked(&state.audit, &mut tx, &mut staged, &Acting::system(), user)
                    .await
                    .map_err(|e| e.to_string())?;
                staged.commit(&state.audit, tx).await.map_err(|e| e.to_string())?;
                for link in &swept {
                    audit("claim_link.revoked", *link, tenant.id, user, None, Some("user-changed"));
                }
                revoked += swept.len();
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
    // Kn-dev spec p9/02 R30: the node rule, its own durable consumer on the same stream.
    let nodes = stream
        .get_or_create_consumer(
            crate::sweeps::NODE_CONSUMER,
            pull::Config {
                durable_name: Some(crate::sweeps::NODE_CONSUMER.to_owned()),
                filter_subject: crate::sweeps::NODE_SUBJECTS.to_owned(),
                ack_policy: AckPolicy::Explicit,
                deliver_policy: DeliverPolicy::New,
                ack_wait: Duration::from_secs(30),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut node_messages = nodes.messages().await.map_err(|e| e.to_string())?;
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
            node = node_messages.next() => {
                let Some(message) = node else {
                    return Err("the org-node consumer ended".to_owned());
                };
                let message = message.map_err(|e| e.to_string())?;
                let (header, node) = crate::sweeps::relay_headers(&message);
                let handled = crate::sweeps::on_node_event(
                    state,
                    &message.subject,
                    header.as_deref(),
                    node.as_deref(),
                    &message.payload,
                )
                .await;
                crate::sweeps::settle(&message, handled, state.settings.platform().sweep_retry()).await?;
                continue;
            }
        };
        let Some(message) = next else {
            return Err("the invalidation consumer ended".to_owned());
        };
        let message = message.map_err(|e| e.to_string())?;
        let (header, node) = crate::sweeps::relay_headers(&message);
        let handled = crate::sweeps::on_principal_event(
            state,
            &message.subject,
            header.as_deref(),
            node.as_deref(),
            &message.payload,
        )
        .await;
        crate::sweeps::settle(&message, handled, state.settings.platform().sweep_retry()).await?;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    /// kn-dev spec p5/11 → Terms: `ksl_` and 43 base64url characters; the stored hash is the
    /// SHA-256 of the 32 bytes, never of the text, and a token without the prefix is no link-code.
    #[test]
    fn link_codes_carry_the_prefix_and_store_only_the_hash() {
        let code = super::new_link_code();
        let text = code.token.expose();
        assert!(text.starts_with("ksl_") && text.len() == 47, "{}", text.len());
        assert!(
            text[4..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let bytes = crate::util::b64url_decode(&text[4..]).unwrap();
        assert_eq!(code.hash.expose(), &crate::util::sha256(&bytes));
        assert_eq!(super::link_code_hash(text).unwrap().expose(), code.hash.expose());
        assert!(super::link_code_hash(&text[4..]).is_none(), "no prefix, no link-code");
        assert!(
            super::hash_of(text).is_none(),
            "the hosted pages never decode a link-code"
        );
        assert_ne!(super::new_link_code().token.expose(), text);
    }

    use kn_jsonapi::Source;

    use super::*;

    pub(crate) fn principal(tenant: u128, user: u128) -> Principal {
        Principal {
            user_id: Uuid::from_u128(user),
            tenant_id: Uuid::from_u128(tenant),
            email: Some(format!("u{user}@x.test")),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: Timestamp::UNIX_EPOCH,
            email_verified: false,
            profile_id: None,
            profile_name: None,
            display_name: None,
            system_permissions: Vec::new(),
            platform_admin: false,
            retired_at: None,
            tenant_module_id: None,
            delegation_profile_id: None,
            assignment: None,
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

    /// Kn-dev spec p5/03 C1: a reset or a verification link is a claim link like any other: only
    /// its SHA-256 is stored, and the token reaches only the URL's fragment.
    #[test]
    fn reset_and_verification_links_store_only_the_hash() {
        let token = new_token();
        let raw = b64url_decode(token.token.expose()).unwrap();
        assert_ne!(
            token.hash.expose().as_slice(),
            raw.as_slice(),
            "the stored value is not the token"
        );
        assert_eq!(hash_of(token.token.expose()).unwrap().expose(), token.hash.expose());
        for link in [
            url("https://auth.test/acme", &token.token),
            crate::recovery::verify_url("https://auth.test/acme", &token.token),
        ] {
            let (before, after) = link.expose().split_once('#').unwrap();
            assert!(!before.contains(token.token.expose()), "no token before the fragment");
            assert_eq!(after, token.token.expose());
        }
        // The link row takes only the hash: `NewLink` has no field for the token.
        let row = sql::NewLink {
            user_id: Uuid::nil(),
            token_hash: &token.hash,
            login: "a@x.test",
            expires_at: Timestamp::UNIX_EPOCH,
            created_by_tenant_id: None,
            created_by_user_id: None,
            minted_by_platform_admin: false,
        };
        assert!(!format!("{:?}", row.token_hash).contains(token.token.expose()));
    }

    /// Kn-dev spec p5/03 → The reset, step 1 (review finding 1): the claim page redeems exactly the
    /// three credential purposes; the match is closed, so a new purpose redeems nowhere.
    #[test]
    fn the_claim_page_redeems_only_credential_purposes() {
        use crate::delivery::crypto::Purpose;
        let mut setting = Vec::new();
        for tag in 0..=u8::MAX {
            if let Ok(purpose) = Purpose::try_from(tag)
                && purpose.sets_password()
            {
                setting.push(purpose);
            }
        }
        assert_eq!(
            setting,
            [Purpose::FirstPassword, Purpose::AdminReset, Purpose::PasswordReset]
        );
        assert!(!Purpose::EmailVerification.sets_password());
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
        let wire_user = crate::wire::wire(crate::wire::USER, user);
        let body =
            serde_json::json!({"data": {"type": "claim-links", "attributes": {"userId": wire_user}}}).to_string();
        assert_eq!(
            parse_body(&body).unwrap(),
            MintBody {
                user_id: user,
                tenant_id: None
            }
        );
        // Spec p2/40 rule 6, then the attributes.
        let refused = |body: &str| {
            let error = parse_body(body).unwrap_err();
            (
                error.status().as_u16(),
                error.code().to_owned(),
                error.source().cloned(),
            )
        };
        let at = |p: &str| Some(Source::Pointer(p.to_owned()));
        assert_eq!(
            refused(r#"{"data":{"type":"users","attributes":{}}}"#),
            (409, "TYPE_CONFLICT".to_owned(), at("/data/type"))
        );
        assert_eq!(
            refused(&format!(
                r#"{{"data":{{"type":"claim-links","id":"x","attributes":{{"userId":"{wire_user}"}}}}}}"#
            )),
            (403, "CLIENT_ID_UNSUPPORTED".to_owned(), at("/data/id"))
        );
        assert_eq!(refused("nope"), (400, "INVALID_PAYLOAD".to_owned(), None));
        assert_eq!(
            refused(r#"{"data":{"type":"claim-links","attributes":{}}}"#),
            (400, "required".to_owned(), at("/data/attributes/userId"))
        );
        assert_eq!(
            refused(&format!(
                r#"{{"data":{{"type":"claim-links","attributes":{{"userId":"{wire_user}","tenantId":"no"}}}}}}"#
            )),
            (400, "type".to_owned(), at("/data/attributes/tenantId"))
        );
    }
}
