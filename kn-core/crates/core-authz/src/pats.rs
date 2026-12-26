//! The personal access token API (spec p2/01 → Self-service API, Admin API; kn-protocol
//! `openapi/core/tokens.yaml`), JSON:API 1.1 through kn-jsonapi (spec p2/40): negotiation by
//! the route's [`Policy`], documents, links and error documents.
//!
//! - `/{slug}/api/me/tokens[/{id}]`: the caller's own tokens. The mint needs
//!   `pat.self-service-enabled`; list, read and revoke do not.
//! - `/{slug}/api/admin/users/{userId}/tokens[/{id}]`: a user's tokens, for a caller with
//!   `MANAGE_USERS`; the user must be of the URL's tenant (`404`); a platform-admin grant holder's
//!   tokens are minted and revoked only by a platform admin (C12).
//!
//! A PAT never mints: the edge's `pat-no-credential-issuance` policy refuses the two mint routes
//! to a PAT caller before core sees the request (C2). The rules themselves are
//! [`core_identity_data::pats`].

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_api::body::{Target, resource_object};
use core_identity_data::pats::{
    self, Limits, MAX_LIFETIME_DEFAULT, MAX_LIFETIME_SETTING, MAX_LIVE_DEFAULT, MAX_LIVE_SETTING, MarkerTx,
    MintBinding, PERSONAL_ACCESS_TOKENS, PatError, RevokeReason, SELF_SERVICE_SETTING, TOO_MANY_TOKENS,
    TURNED_OFF_DETAIL, Token,
};
use core_metadata::{Actor, Pipeline, WriteError};
use core_model::{IdProblem, Prefixes};
use core_settings::api::RequestHead;
use kn_jsonapi::{Document, Identifier, LinkBuilder, Policy, Relationship, Rendered, Resource};
use kn_service::Routes;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, enveloped};
use crate::principal;

/// The token routes admit no query parameter.
static POLICY: Policy = Policy::NONE;

/// The permission the admin routes need.
pub const MANAGE_USERS: &str = "MANAGE_USERS";

/// The admin routes' `403` without [`MANAGE_USERS`].
pub const MANAGE_USERS_REQUIRED: &str = "Insufficient permissions: MANAGE_USERS required";

/// The `403` of a grant holder's tokens for a caller that is not a platform admin (C12).
pub const PLATFORM_ADMINS_DETAIL: &str = "Platform admins are managed by platform admins";

/// The `403` of a mint by a caller that is not on a signed-in session: a PAT or a service
/// principal's token (spec p2/01; spec p4/02 C18). The edge refuses them first
/// (`pat-no-credential-issuance`); core checks again.
pub const MINT_NEEDS_SESSION_DETAIL: &str = "A personal access token is issued only on a signed-in session";

/// The routes of this module.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AuthzState: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/me/tokens", &POLICY, enveloped(list_own))
        .post_api("/{slug}/api/me/tokens", &POLICY, enveloped(mint_own))
        .get_api("/{slug}/api/me/tokens/{id}", &POLICY, enveloped(get_own))
        .delete_api("/{slug}/api/me/tokens/{id}", &POLICY, enveloped(revoke_own))
        .get_api("/{slug}/api/admin/users/{userId}/tokens", &POLICY, enveloped(list_user))
        .post_api("/{slug}/api/admin/users/{userId}/tokens", &POLICY, enveloped(mint_user))
        .get_api(
            "/{slug}/api/admin/users/{userId}/tokens/{id}",
            &POLICY,
            enveloped(get_user),
        )
        .delete_api(
            "/{slug}/api/admin/users/{userId}/tokens/{id}",
            &POLICY,
            enveloped(revoke_user),
        )
}

fn refused(error: PatError) -> ApiError {
    match error {
        PatError::Validation(fields) => WriteError::Validation(fields).into(),
        PatError::NotActive => ApiError::new(StatusCode::CONFLICT, "CONFLICT", error.to_string()),
        PatError::Service => ApiError::forbidden(&error.to_string()),
        PatError::TooMany(_) => ApiError::new(StatusCode::CONFLICT, TOO_MANY_TOKENS, error.to_string()),
        PatError::NotFound(_) | PatError::UserNotFound(_) => ApiError::not_found(error.to_string()),
        PatError::Assignment => assignment_refused(),
        PatError::Audit(e) => core_metadata::audit::refused(e).into(),
        PatError::Db(e) => ApiError::from(kn_db::DbError::from(e)),
        e @ (PatError::Outbox(_) | PatError::Random(_)) => ApiError::internal(&e),
    }
}

/// Whose tokens a route serves, and its links.
struct Scope {
    caller: Caller,
    owner: Uuid,
    links: LinkBuilder,
    admin: bool,
    /// A node admin's binding node (kn-dev spec p9/07 R27): only the owner's tokens bound to an
    /// assignment strictly below it are listed, read and revoked; `None` at the root.
    below: Option<Uuid>,
}

impl Scope {
    fn self_link(&self, pipeline: &Pipeline, id: Uuid) -> String {
        let id = pipeline.wire_id(PERSONAL_ACCESS_TOKENS, id);
        if self.admin {
            let owner = pipeline.wire_id("users", self.owner);
            self.links
                .path(&["admin", "users", owner.as_str(), "tokens", id.as_str()])
        } else {
            self.links.path(&["me", "tokens", id.as_str()])
        }
    }

    fn actor(&self) -> Actor {
        Actor::User {
            tenant_id: self.caller.tenant.id,
            user_id: self.caller.principal.user_id,
            via: None,
            credential: Default::default(),
        }
    }

    fn resource(&self, pipeline: &Pipeline, token: &Token, secret: Option<&str>) -> Result<Value, ApiError> {
        let mut resource = Resource::new(
            PERSONAL_ACCESS_TOKENS,
            pipeline.wire_id(PERSONAL_ACCESS_TOKENS, token.id),
        )
        .attribute("name", token.name.clone())
        .attribute("tokenPrefix", token.token_prefix.clone())
        .attribute("expiresAt", token.expires_at.to_string())
        .attribute(
            "lastUsedAt",
            token.last_used_at.map_or(Value::Null, |t| Value::String(t.to_string())),
        )
        .attribute("createdAt", token.created_at.to_string())
        .relationship(
            "createdBy",
            Relationship::to_one(
                token
                    .created_by
                    .map(|u| Identifier::new("users", pipeline.wire_id("users", u))),
            ),
        )
        .self_link(self.self_link(pipeline, token.id));
        if let Some(secret) = secret {
            resource = resource.attribute("token", secret.to_owned());
        }
        resource.build().map_err(|e| ApiError::internal(&e))
    }
}

/// A signed-in caller acting on its own tokens.
async fn own(state: &AuthzState, head: &RequestHead) -> Result<Scope, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    let owner = caller.principal.user_id;
    let links = LinkBuilder::new(&caller.tenant.slug);
    Ok(Scope {
        caller,
        owner,
        links,
        admin: false,
        below: None,
    })
}

/// Admin checks 1 and 2: `MANAGE_USERS`, then the user of the URL's tenant.
async fn admin(state: &AuthzState, head: &RequestHead, user: &str) -> Result<Scope, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    if !caller.principal.granted().any(|p| p == MANAGE_USERS) {
        return Err(ApiError::forbidden(MANAGE_USERS_REQUIRED));
    }
    let not_found = || ApiError::not_found(format!("User '{user}' not found"));
    let owner = state
        .pipeline
        .registry()
        .prefixes()
        .stored("users", user)
        .map_err(|problem| not_found().with_id_problem(&problem))?;
    let tenant = caller.tenant.id.as_uuid();
    let below = (!caller.binding.is_root(tenant)).then_some(caller.binding.node);
    let mut tx = match below {
        Some(node) => {
            state
                .db
                .begin_tenant(
                    &caller.tenant.scope(),
                    kn_db::NodeBinding::node_of_user(node, caller.principal.user_id),
                )
                .await?
        }
        None => {
            state
                .db
                .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:pats"))
                .await?
        }
    };
    let exists: bool = match below {
        // Kn-dev spec p9/07 R27: a node admin reaches the users of its directory (R16) only.
        Some(node) => crate::node_admin::in_directory(&mut tx, node, owner).await?,
        None => {
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2)")
                .bind(tenant)
                .bind(owner)
                .fetch_one(tx.conn())
                .await?
        }
    };
    tx.commit().await?;
    if !exists {
        return Err(not_found());
    }
    let links = LinkBuilder::new(&caller.tenant.slug);
    Ok(Scope {
        caller,
        owner,
        links,
        admin: true,
        below,
    })
}

/// Admin check 3 (mint and revoke): a grant holder is managed only by a platform admin.
async fn grant_holder_check(state: &AuthzState, scope: &Scope) -> Result<(), ApiError> {
    if scope.caller.principal.platform_admin {
        return Ok(());
    }
    if principal::grant_held(&state.db, scope.caller.tenant.id, scope.owner).await? {
        return Err(ApiError::forbidden(PLATFORM_ADMINS_DETAIL));
    }
    Ok(())
}

/// Kn-dev spec p9/07 R27: whether a node admin's `scope` reaches `token`, bound to an assignment
/// strictly below its node; every token at the root.
async fn below(tx: &mut kn_db::TenantTx<'_>, scope: &Scope, token: &Token) -> Result<bool, ApiError> {
    let Some(node) = scope.below else {
        return Ok(true);
    };
    match token.org_node_id {
        Some(at) => Ok(crate::node_admin::in_subtree(tx, node, at, true).await?),
        None => Ok(false),
    }
}

async fn list(state: &AuthzState, scope: &Scope) -> Result<Response, ApiError> {
    let mut tx = state
        .db
        .begin_tenant(
            &scope.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:pats"),
        )
        .await?;
    let tokens = pats::list(&mut tx, scope.owner).await?;
    let mut shown = Vec::with_capacity(tokens.len());
    for token in tokens {
        if below(&mut tx, scope, &token).await? {
            shown.push(token);
        }
    }
    let tokens = shown;
    tx.commit().await?;
    let data = tokens
        .iter()
        .map(|t| scope.resource(&state.pipeline, t, None))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Document::collection(data).render(StatusCode::OK).into_response())
}

async fn get(state: &AuthzState, scope: &Scope, id: &str) -> Result<Response, ApiError> {
    let not_found = || refused(PatError::NotFound(id.to_owned()));
    let token_id = state
        .pipeline
        .registry()
        .prefixes()
        .stored(PERSONAL_ACCESS_TOKENS, id)
        .map_err(|problem| not_found().with_id_problem(&problem))?;
    let mut tx = state
        .db
        .begin_tenant(
            &scope.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:pats"),
        )
        .await?;
    let token = pats::get(&mut tx, scope.owner, token_id).await?;
    let token = match token {
        Some(token) if below(&mut tx, scope, &token).await? => Some(token),
        _ => None,
    };
    tx.commit().await?;
    let token = token.ok_or_else(not_found)?;
    Ok(Document::resource(scope.resource(&state.pipeline, &token, None)?)
        .render(StatusCode::OK)
        .into_response())
}

/// The pointer of a mint's assignment (kn-dev spec p9/02 R24).
const ORG_ASSIGNMENT_POINTER: &str = "/data/relationships/orgAssignment";

/// `400` `reference` at the mint's `orgAssignment` (kn-dev spec p9/02 R24).
fn assignment_refused() -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        "reference",
        "The assignment is not a live assignment of the token's owner",
        ORG_ASSIGNMENT_POINTER,
    )
}

/// Mint step 1: a `personal-access-tokens` document without an id (spec p2/40 rule 6); its
/// attributes and the `orgAssignment` relationship it names, if any (kn-dev spec p9/02 R24,
/// `personal-access-token.v1` `$defs/create`).
fn mint_attributes(body: &Bytes, prefixes: &Prefixes) -> Result<(Map<String, Value>, Option<Uuid>), ApiError> {
    let data = resource_object(body, Target::Create(PERSONAL_ACCESS_TOKENS))?;
    let attributes = match data.get("attributes") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(attributes)) => attributes.clone(),
        Some(_) => return Err(ApiError::invalid("data.attributes must be an object")),
    };
    let assignment = match data.get("relationships").and_then(|r| r.get("orgAssignment")) {
        None => None,
        Some(relationship) => {
            let data = relationship.get("data").ok_or_else(assignment_refused)?;
            let id = match (
                data.get("type").and_then(Value::as_str),
                data.get("id").and_then(Value::as_str),
            ) {
                (Some("org-assignments"), Some(id)) => {
                    prefixes.stored("org-assignments", id).map_err(|problem: IdProblem| {
                        ApiError::at(
                            StatusCode::BAD_REQUEST,
                            "INVALID_ID",
                            "Invalid id",
                            "/data/relationships/orgAssignment/data/id",
                        )
                        .with_id_problem(&problem)
                    })?
                }
                _ => return Err(assignment_refused()),
            };
            Some(id)
        }
    };
    Ok((attributes, assignment))
}

/// Mint steps 3 to 7 for `scope.owner`, after the route's own checks.
async fn mint(
    state: &AuthzState,
    scope: &Scope,
    attributes: &Map<String, Value>,
    binding: MintBinding,
) -> Result<Response, ApiError> {
    if scope.caller.amr != Some(kn_service::assertion::Amr::Oidc) {
        return Err(ApiError::forbidden(MINT_NEEDS_SESSION_DETAIL));
    }
    let view = state
        .settings
        .tenant(scope.caller.tenant.id)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let limits = Limits {
        max_live: view.u64_or(MAX_LIVE_SETTING, MAX_LIVE_DEFAULT),
        max_lifetime_days: view.u64_or(MAX_LIFETIME_SETTING, MAX_LIFETIME_DEFAULT),
    };
    let audit = audit(state, &scope.caller)?;
    let mut tx = state
        .db
        .begin_tenant(
            &scope.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:pats"),
        )
        .await?;
    let mut minted = pats::mint(
        &mut tx,
        &audit,
        scope.owner,
        &scope.actor(),
        attributes,
        limits,
        binding,
    )
    .await
    .map_err(refused)?;
    let pending = std::mem::take(&mut minted.pending);
    state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let resource = scope.resource(&state.pipeline, &minted.token, Some(minted.secret.expose()))?;
    let location = scope.self_link(&state.pipeline, minted.token.id);
    let rendered = Document::resource(resource)
        .render(StatusCode::CREATED)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(match HeaderValue::from_str(&location) {
        Ok(value) => rendered.header(header::LOCATION, value),
        Err(_) => rendered,
    }
    .into_response())
}

/// A token's audit values for `caller`'s request.
fn audit<'a>(state: &'a AuthzState, caller: &'a Caller) -> Result<pats::Audit<'a>, ApiError> {
    let queue = state
        .pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"no audit queue"))?;
    Ok(pats::Audit {
        queue,
        correlation_id: None,
        client: caller.client.as_ref(),
    })
}

async fn revoke(state: &AuthzState, scope: &Scope, id: &str, reason: RevokeReason) -> Result<Response, ApiError> {
    let not_found = || refused(PatError::NotFound(id.to_owned()));
    let token_id = state
        .pipeline
        .registry()
        .prefixes()
        .stored(PERSONAL_ACCESS_TOKENS, id)
        .map_err(|problem| not_found().with_id_problem(&problem))?;
    let outbox = state.pipeline.emitter().outbox();
    let audit = audit(state, &scope.caller)?;
    let mut tx = state
        .db
        .begin_tenant(
            &scope.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:pats"),
        )
        .await?;
    if scope.below.is_some() {
        // Kn-dev spec p9/07 R27: a token not bound below the node admin's node is not found.
        let held = pats::get(&mut tx, scope.owner, token_id).await?;
        let reached = match held {
            Some(token) => below(&mut tx, scope, &token).await?,
            None => false,
        };
        if !reached {
            return Err(not_found());
        }
    }
    let pending = {
        let mut marker_tx = MarkerTx::Tenant(&mut tx);
        pats::revoke(
            &mut marker_tx,
            outbox,
            &audit,
            scope.owner,
            &token_id.to_string(),
            &scope.actor(),
            reason,
        )
        .await
        .map_err(|error| match error {
            PatError::NotFound(_) => not_found(),
            other => refused(other),
        })?
    };
    outbox.commit(tx, pending).await.map_err(|e| ApiError::internal(&e))?;
    Ok(Rendered::no_content().into_response())
}

async fn list_own(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    let scope = own(&state, &head).await?;
    list(&state, &scope).await
}

async fn get_own(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let scope = own(&state, &head).await?;
    get(&state, &scope, &id).await
}

async fn mint_own(State(state): State<AuthzState>, head: RequestHead, body: Bytes) -> Result<Response, ApiError> {
    let scope = own(&state, &head).await?;
    // Kn-dev spec p9/02 R24: a self-service token takes the caller's own binding; a named
    // `orgAssignment` is ignored.
    let (attributes, _) = mint_attributes(&body, state.pipeline.registry().prefixes())?;
    let view = state
        .settings
        .tenant(scope.caller.tenant.id)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    if !view.get_or(SELF_SERVICE_SETTING, true) {
        return Err(ApiError::forbidden(TURNED_OFF_DETAIL));
    }
    let binding = MintBinding::Assignment(scope.caller.binding.assignment);
    mint(&state, &scope, &attributes, binding).await
}

async fn revoke_own(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let scope = own(&state, &head).await?;
    revoke(&state, &scope, &id, RevokeReason::SelfService).await
}

async fn list_user(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, user)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let scope = admin(&state, &head, &user).await?;
    list(&state, &scope).await
}

async fn get_user(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, user, id)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let scope = admin(&state, &head, &user).await?;
    get(&state, &scope, &id).await
}

async fn mint_user(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, user)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let scope = admin(&state, &head, &user).await?;
    grant_holder_check(&state, &scope).await?;
    let (attributes, assignment) = mint_attributes(&body, state.pipeline.registry().prefixes())?;
    let binding = assignment.map_or(MintBinding::Root, MintBinding::Assignment);
    mint(&state, &scope, &attributes, binding).await
}

async fn revoke_user(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, user, id)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let scope = admin(&state, &head, &user).await?;
    grant_holder_check(&state, &scope).await?;
    revoke(&state, &scope, &id, RevokeReason::Admin).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn mint_document_checks() {
        let prefixes = Prefixes::of([("org-assignments", "oas")]);
        let attrs = |body: &str| mint_attributes(&Bytes::from(body.to_owned()), &prefixes);
        assert_eq!(attrs("{}").unwrap_err().code(), "INVALID_PAYLOAD");
        assert_eq!(
            attrs(r#"{"name":"x","expiresInDays":1}"#).unwrap_err().code(),
            "INVALID_PAYLOAD"
        );
        assert_eq!(attrs("not json").unwrap_err().code(), "INVALID_PAYLOAD");
        assert_eq!(
            attrs(r#"{"data":{"type":"users"}}"#).unwrap_err().code(),
            "TYPE_CONFLICT"
        );
        assert_eq!(
            attrs(r#"{"data":{"type":"personal-access-tokens","id":"x"}}"#)
                .unwrap_err()
                .code(),
            "CLIENT_ID_UNSUPPORTED"
        );
        assert!(
            attrs(r#"{"data":{"type":"personal-access-tokens"}}"#)
                .unwrap()
                .0
                .is_empty()
        );
        let ok =
            attrs(r#"{"data":{"type":"personal-access-tokens","attributes":{"name":"n","scopes":["x"]}}}"#).unwrap();
        assert_eq!(ok.0.get("name"), Some(&Value::String("n".into())));
        assert_eq!(ok.1, None);
        let bound = Uuid::now_v7();
        let assignment_id = prefixes.wire("org-assignments", &bound.to_string());
        let with = attrs(&format!(
            r#"{{"data":{{"type":"personal-access-tokens","relationships":{{"orgAssignment":{{"data":{{"type":"org-assignments","id":"{assignment_id}"}}}}}}}}}}"#
        ))
        .unwrap();
        assert_eq!(with.1, Some(bound));
    }
}
