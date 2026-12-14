//! The internal tenancy API (spec p1/06 → Internal tenancy API; kn-protocol
//! `openapi/internal/tenancy.yaml`): what kn-edge and kn-identity read from core. The edge never
//! routes it. Every route checks `KN_INTERNAL_TOKEN` (constant time) before it reads anything
//! (`401`). Tenant data comes from the `tenant` table in a `PlatformTx` labelled
//! `internal-tenants`, never the registry (finding 3); user data from the named tenant's
//! `TenantTx`. A tenant that is not routable has no principal and no sign-in (C20, C24).
//!
//! The PAT routes (spec p2/01 → Internal API; `openapi/internal/pats.yaml`): the edge's lookup,
//! read in the named tenant's `TenantTx` only (C5), and its batched last-use report, one
//! `TenantTx` per tenant (rule 4).

use axum::body::Bytes;
use axum::extract::{FromRef, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use core_identity_data::assignments::{self, Bound};
use core_identity_data::{pats, signin};
use core_tenancy::{Tenant, reads};
use kn_config::Secret;
use kn_db::{Db, TenantId};
use kn_service::{Routes, is_internal_caller};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

use crate::error::{ApiError, json};
use crate::principal;

pub mod sign_in;
pub mod sign_in_policy;
pub mod template_variants;

/// The internal routes' state.
#[derive(Clone)]
pub struct InternalState {
    pub(crate) db: Db,
    token: Secret<String>,
    template_registry: Option<Arc<core_model::SystemCollectionRegistry>>,
    pub(crate) authorization: Option<Arc<crate::runtime::TenantAuthorization>>,
    pub(crate) settings: Option<kn_settings::Settings>,
}

impl std::fmt::Debug for InternalState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InternalState").finish_non_exhaustive()
    }
}

impl InternalState {
    /// Reads `db` for callers that present `token`.
    pub fn new(db: Db, token: Secret<String>) -> Self {
        Self {
            db,
            token,
            template_registry: None,
            authorization: None,
            settings: None,
        }
    }
    /// Supplies the settings view the brand and the sign-in data read (`ui.theme.active`,
    /// `edge.image-origins`; spec p5/02 C7, C17).
    pub fn with_settings(mut self, settings: kn_settings::Settings) -> Self {
        self.settings = Some(settings);
        self
    }
    /// Supplies current complete permission bundles for strict Identity admissions.
    pub fn with_authorization(mut self, authorization: Arc<crate::runtime::TenantAuthorization>) -> Self {
        self.authorization = Some(authorization);
        self
    }
    /// Supplies compiled template classifications for the authenticated template read.
    pub fn with_templates(mut self, registry: Arc<core_model::SystemCollectionRegistry>) -> Self {
        self.template_registry = Some(registry);
        self
    }
}

/// The internal tenancy routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    InternalState: FromRef<S>,
{
    routes
        .post(
            "/internal/identity-security/creation-receipts",
            crate::identity_security::uncached(crate::identity_security::creation_receipt),
        )
        .post(
            "/internal/identity-security/automatic-policy",
            crate::identity_security::uncached(crate::identity_policy::automatic),
        )
        .post(
            "/internal/identity-security/password-policy",
            crate::identity_security::uncached(crate::identity_policy::password),
        )
        .post(
            "/internal/identity-security/admissions",
            crate::identity_security::uncached(crate::identity_security::admit),
        )
        .post(
            "/internal/identity-security/subjects",
            crate::identity_security::uncached(crate::identity_security::subject),
        )
        .get("/internal/tenants", list_tenants)
        .get("/internal/tenants/by-slug/{slug}", get_tenant_by_slug)
        .get("/internal/tenants/{id}", get_tenant)
        .get("/internal/tenants/{id}/authz-head", get_authz_head)
        .get("/internal/message-templates/{tenantId}/{key}", get_message_templates)
        .get(sign_in::PATH, sign_in::get)
        .get("/internal/principals/{tenantId}/{userId}", get_principal)
        .post("/internal/users/lookup", lookup)
        .post("/internal/users/{userId}/logins", record_login)
        .get("/internal/pats/{tenantId}/{sha256}", pat_lookup)
        .post("/internal/org-assignments/{tenantId}/{id}/uses", assignment_used)
        .get("/internal/org-nodes/{tenantId}/{id}/subtree", node_subtree)
        .get(
            crate::org_invitations::INTERNAL_PATH,
            crate::identity_security::uncached(crate::org_invitations::internal_read),
        )
        .post("/internal/pats/last-used", pat_last_used)
}

pub(crate) fn check(state: &InternalState, headers: &HeaderMap) -> Result<(), ApiError> {
    if is_internal_caller(headers, &state.token) {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}

fn uuid(raw: &str, name: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::invalid(format!("{name} is not a UUID")))
}

fn tenant_id(raw: Uuid) -> Result<TenantId, ApiError> {
    TenantId::from_uuid(raw).map_err(|_| ApiError::invalid("tenantId is not a tenant id"))
}

fn body<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| ApiError::invalid(format!("The body is not valid: {e}")))
}

/// The tenant `id` when it is routable, read from the table (C20, C24).
async fn routable(state: &InternalState, id: TenantId) -> Result<Option<Tenant>, ApiError> {
    Ok(reads::tenant(&state.db, id).await?.filter(Tenant::is_routable))
}

/// [`routable`], and the handler's span stamped with the tenant once it is (kn-dev spec p5/17
/// C5: after the token check and the tenant read, never before).
pub(crate) async fn named(state: &InternalState, id: TenantId) -> Result<Option<Tenant>, ApiError> {
    let found = routable(state, id).await?;
    if found.is_some() {
        stamp(id);
    }
    Ok(found)
}

/// Stamps the current span (the handler's) with `tenant`: call it only after the call's own
/// checks passed.
pub(crate) fn stamp(tenant: TenantId) {
    kn_telemetry::tenant::record(&tracing::Span::current(), tenant.as_uuid());
}

async fn list_tenants(State(state): State<InternalState>, headers: HeaderMap) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let tenants: Vec<_> = reads::tenants(&state.db).await?.iter().map(reads::tenant_doc).collect();
    Ok(json(StatusCode::OK, json!({ "tenants": tenants })))
}

async fn get_tenant(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let id = tenant_id(uuid(&id, "id")?)?;
    match reads::tenant(&state.db, id).await? {
        Some(tenant) => {
            stamp(id);
            Ok(json(StatusCode::OK, reads::tenant_doc(&tenant)))
        }
        None => Err(ApiError::not_found(format!("Tenant '{}' not found", id.as_uuid()))),
    }
}

/// `GET /internal/tenants/by-slug/{slug}` (spec p2/14 read-your-writes): the same document as
/// `get_tenant`, for an edge that does not know the slug yet.
async fn get_tenant_by_slug(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    match reads::tenant_by_slug(&state.db, &slug).await? {
        Some(tenant) => Ok(json(StatusCode::OK, reads::tenant_doc(&tenant))),
        None => Err(ApiError::not_found(format!("Tenant '{slug}' not found"))),
    }
}

/// `GET /internal/tenants/{id}/authz-head` (spec p2/14 read-your-writes): the durable committed
/// authorization revision, read from the database now; never the installed bundle's generation.
async fn get_authz_head(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let id = tenant_id(uuid(&id, "id")?)?;
    let Some(tenant) = reads::tenant(&state.db, id).await? else {
        return Err(ApiError::not_found(format!("Tenant '{}' not found", id.as_uuid())));
    };
    stamp(id);
    let (generation, _) = crate::loader::head(&state.db, &tenant.scope())
        .await
        .map_err(|e| ApiError::busy(&e))?;
    Ok(json(StatusCode::OK, json!({ "generation": generation.value() })))
}

async fn get_message_templates(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path((tenant, key)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let Ok(tenant) = uuid(&tenant, "tenantId").and_then(tenant_id) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let valid_key = key.len() <= 100
        && key.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        });
    if !valid_key {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let query = query.unwrap_or_default();
    if query.len() > 512 {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    // Kn-dev spec p9/08 R18: `locales`, and an optional `orgNode`, each once.
    let Some((raw_locales, org_node)) = sign_in::node_query(&query, "locales", true) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let Some(locales) = core_metadata::message_templates::candidates(&raw_locales) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let Some(found) = named(&state, tenant).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let registry = state.template_registry.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Template configuration is unavailable",
        )
    })?;
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    let variants = core_metadata::message_templates::read(&mut tx, &key, &locales, registry).await?;
    let brand = match (&variants, state.settings.as_ref()) {
        (Some(_), Some(settings)) => {
            let branding = template_variants::at(settings, &mut tx, org_node).await?;
            Some(template_variants::brand(
                branding.theme.as_ref(),
                &branding.origins,
                branding.brand_name.as_deref(),
            ))
        }
        _ => None,
    };
    tx.commit().await?;
    match variants {
        Some(mut variants) => {
            // C17: the tenant's brand for its mail; a core without settings sends none.
            if let (Some(brand), Some(object)) = (brand, variants.as_object_mut()) {
                object.insert("brand".to_owned(), brand);
            }
            Ok(json(StatusCode::OK, variants))
        }
        None => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

/// The principal read's query parameters (kn-dev spec p8/06 R5 (a), p9/02 C14): `via`, a uuid,
/// and `orgAssignment`, a uuid or `root`, each at most once; any other parameter is `400`.
fn principal_query(query: Option<&str>) -> Result<(Option<Uuid>, Bound), ApiError> {
    let mut via = None;
    let mut bound = Bound::Unbound;
    let Some(query) = query.filter(|q| !q.is_empty()) else {
        return Ok((via, bound));
    };
    let mut seen = std::collections::BTreeSet::new();
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if !seen.insert(name.to_string()) {
            return Err(ApiError::invalid("A query parameter is given twice"));
        }
        match name.as_ref() {
            "via" => via = Some(uuid(&value, "via")?),
            "orgAssignment" if value == "root" => bound = Bound::Root,
            "orgAssignment" => bound = Bound::Assignment(uuid(&value, "orgAssignment")?),
            _ => return Err(ApiError::invalid("The only query parameters are via and orgAssignment")),
        }
    }
    Ok((via, bound))
}

async fn get_principal(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path((tenant, user)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let tenant = tenant_id(uuid(&tenant, "tenantId")?)?;
    let user = uuid(&user, "userId")?;
    let (via, bound) = principal_query(query.as_deref())?;
    let not_found = || ApiError::not_found("Principal not found");
    let Some(found) = named(&state, tenant).await? else {
        return Err(not_found());
    };
    let platform_admin = principal::grant_held(&state.db, tenant, user).await?;
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    // Kn-dev spec p8/06 R5 (a): with `via`, the two-sided principal a delegated request of this
    // caller through that install holds; a `via` that is no enabled install's principal is 404.
    let read = principal::read_caller(&mut tx, user, platform_admin, via, bound).await?;
    let install = principal::service_install(&mut tx, user).await?;
    tx.commit().await?;
    match read {
        Some(principal) => Ok(json(
            StatusCode::OK,
            principal::internal_doc(&principal, install, bound),
        )),
        None => Err(not_found()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LookupBody {
    tenant_id: Uuid,
    login: String,
    /// Kn-dev spec p5/03: match the normalized email in any status (`SERVICE` excluded) and answer
    /// the status too. Absent or `false`: the sign-in lookup, unchanged.
    #[serde(default)]
    any_status: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoginBody {
    tenant_id: Uuid,
}

async fn lookup(State(state): State<InternalState>, headers: HeaderMap, bytes: Bytes) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let request: LookupBody = body(&bytes)?;
    let not_found = || ApiError::not_found("User not found");
    let Some(found) = named(&state, tenant_id(request.tenant_id)?).await? else {
        return Err(not_found());
    };
    // Kn-dev spec p9/09 R25: each assignment's policy is the tenant's settings view at its path.
    let Some(settings) = state.settings.as_ref() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "The sign-in lookup is unavailable",
        ));
    };
    let view = settings.tenant(found.id).await.map_err(|e| ApiError::busy(&e))?;
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    let (doc, status) = if request.any_status {
        match signin::by_email(&mut tx, &request.login).await? {
            Some((user, status)) => (Some(user.doc()), Some(status)),
            None => (None, None),
        }
    } else {
        (
            signin::lookup(&mut tx, &request.login).await?.map(|user| user.doc()),
            None,
        )
    };
    let Some(mut doc) = doc else {
        tx.commit().await?;
        return Err(not_found());
    };
    sign_in_policy::annotate(&mut tx, &view, &mut doc).await?;
    tx.commit().await?;
    if let Some(status) = status {
        doc["status"] = json!(status);
    }
    Ok(json(StatusCode::OK, doc))
}

async fn record_login(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(user): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let user = uuid(&user, "userId")?;
    let request: LoginBody = body(&bytes)?;
    let not_found = || ApiError::not_found("User not found");
    let Some(found) = named(&state, tenant_id(request.tenant_id)?).await? else {
        return Err(not_found());
    };
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    let recorded = signin::record_login(&mut tx, user).await?;
    tx.commit().await?;
    if recorded {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(not_found())
    }
}

/// The span of one tenant's part of a cross-tenant internal call.
pub const UNIT_SPAN: &str = "kn.internal.tenant-unit";

/// The most tokens one last-use report may carry.
pub const LAST_USED_MAX: usize = 100_000;

/// 64 lower-case hex digits as 32 bytes.
fn sha256(raw: &str) -> Option<[u8; 32]> {
    if raw.len() != 64 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0_u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// `GET /internal/pats/{tenantId}/{sha256}`: the token of that hash in that tenant, not revoked
/// (expired or not); anything else, a malformed hash included, is `404`.
async fn pat_lookup(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path((tenant, hash)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let not_found = || ApiError::not_found("Personal access token not found");
    let (Some(tenant), Some(hash)) = (
        Uuid::parse_str(&tenant).ok().and_then(|t| TenantId::from_uuid(t).ok()),
        sha256(&hash),
    ) else {
        return Err(not_found());
    };
    let Some(found) = named(&state, tenant).await? else {
        return Err(not_found());
    };
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    let token = pats::lookup(&mut tx, &hash).await?;
    tx.commit().await?;
    match token {
        Some(token) => Ok(json(
            StatusCode::OK,
            json!({
                "id": token.id,
                "userId": token.user_id,
                "expiresAt": token.expires_at.to_string(),
                "createdAt": token.created_at.to_string(),
                "orgAssignmentId": token.org_assignment_id,
                "orgNodeId": token.org_node_id,
            }),
        )),
        None => Err(not_found()),
    }
}

/// `POST /internal/org-assignments/{tenantId}/{id}/uses` (kn-dev spec p9/02 R11): the assignment
/// was used to sign in or switch; `204`, or `404` for an unknown tenant or assignment.
async fn assignment_used(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path((tenant, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let not_found = || ApiError::not_found("Assignment not found");
    let (Some(tenant), Ok(id)) = (
        Uuid::parse_str(&tenant).ok().and_then(|t| TenantId::from_uuid(t).ok()),
        Uuid::parse_str(&id),
    ) else {
        return Err(not_found());
    };
    let Some(found) = named(&state, tenant).await? else {
        return Err(not_found());
    };
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    let used = assignments::mark_used(&mut tx, id).await?;
    tx.commit().await?;
    if used {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(not_found())
    }
}

/// `GET /internal/org-nodes/{tenantId}/{id}/subtree` (kn-dev spec p9/02 R30,
/// `org-node-subtree.v1`): the node and every descendant with its effective cutoff; `404` for an
/// unknown tenant or node.
async fn node_subtree(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path((tenant, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let not_found = || ApiError::not_found("Org node not found");
    let (Some(tenant), Ok(id)) = (
        Uuid::parse_str(&tenant).ok().and_then(|t| TenantId::from_uuid(t).ok()),
        Uuid::parse_str(&id),
    ) else {
        return Err(not_found());
    };
    let Some(found) = named(&state, tenant).await? else {
        return Err(not_found());
    };
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
        .await?;
    let nodes = assignments::subtree(&mut tx, id).await?;
    tx.commit().await?;
    let Some(nodes) = nodes else {
        return Err(not_found());
    };
    let nodes: Vec<_> = nodes
        .into_iter()
        .map(|(id, at)| json!({ "id": id, "accessCutoffAt": at.map(|at| at.to_string()) }))
        .collect();
    Ok(json(StatusCode::OK, json!({ "nodes": nodes })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LastUsedBody {
    at: String,
    tokens: Vec<LastUsedToken>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LastUsedToken {
    tenant_id: Uuid,
    sha256: String,
}

/// `POST /internal/pats/last-used`: stamps each tenant's tokens in its own `TenantTx`; an
/// unknown or non-routable tenant is skipped.
async fn pat_last_used(
    State(state): State<InternalState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let request: LastUsedBody = body(&bytes)?;
    let at: jiff::Timestamp = request
        .at
        .parse()
        .map_err(|_| ApiError::invalid("at is not an RFC 3339 date-time"))?;
    if request.tokens.is_empty() || request.tokens.len() > LAST_USED_MAX {
        return Err(ApiError::invalid(format!(
            "tokens must hold 1 to {LAST_USED_MAX} items"
        )));
    }
    let mut by_tenant: std::collections::BTreeMap<Uuid, Vec<[u8; 32]>> = std::collections::BTreeMap::new();
    for token in &request.tokens {
        let hash = sha256(&token.sha256).ok_or_else(|| ApiError::invalid("sha256 is not 64 lower-case hex digits"))?;
        by_tenant.entry(token.tenant_id).or_default().push(hash);
    }
    for (tenant, hashes) in by_tenant {
        let Ok(tenant) = TenantId::from_uuid(tenant) else {
            continue;
        };
        let Some(found) = routable(&state, tenant).await? else {
            continue;
        };
        // One unit per tenant, each stamped with its own (kn-dev spec p5/17 C5).
        let unit = tracing::info_span!(UNIT_SPAN);
        kn_telemetry::tenant::record(&unit, tenant.as_uuid());
        tracing::Instrument::instrument(
            async {
                let mut tx = state
                    .db
                    .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal"))
                    .await?;
                pats::stamp_last_used(&mut tx, at, &hashes).await?;
                tx.commit().await?;
                Ok::<(), ApiError>(())
            },
            unit,
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn sha256_is_lower_case_hex() {
        let hex = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        assert_eq!(sha256(hex).unwrap()[0], 0x9f);
        assert!(sha256(&hex.to_uppercase()).is_none());
        assert!(sha256(&hex[1..]).is_none());
        assert!(sha256(&format!("{}g", &hex[1..])).is_none());
    }
}
