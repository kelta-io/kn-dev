//! Invitations to an org node and the caller's assignable profiles (kn-dev spec p9/07 R8,
//! R20–R23, R36).
//!
//! - `GET /{slug}/api/assignable-profiles` (R8, tag `self`): the profiles the caller may grant
//!   now. At the root, every profile but service and delegation profiles; below it, the profiles
//!   of the bound profile's `assignableProfiles` that pass R6 ([`crate::node_admin::judge`]).
//!   Each resource serves `name` and `description` only, sorted by `name`.
//! - `POST /{slug}/api/org-node-invitations` (R20–R23, tag `subtree-admin`): in one `TenantTx`
//!   bound to the caller's node, the rate limit under the inviter's advisory lock (R23), the node
//!   (below the binding node, R3) and the profile (the ceiling, R6), the user with the email (found
//!   or created, R21; its own email is `403 NODE_ADMIN_SELF`, R4), the assignment, the
//!   `org_node_invitation` row and the audit event `org-node-invitation.sent` (R36). It answers
//!   `202` with the same shape whether the email had a user (R21).
//!
//! The user and the assignment are written through the pipeline as
//! [`PlatformWriter::ORG_INVITATIONS`], after this route has judged the inviter's binding itself:
//! `node_admin`'s hooks judge a node admin's own record writes, where a new user can be in no
//! directory yet and a user create is refused (R19); every other stage of both collections runs,
//! the quota stage included (R21: a full `quota.max-users` is `409` for a new email).
//!
//! R22: the row is the delivery trigger's receipt. It keeps the user's spec p2/17 subject
//! generation and the inviter's credential, and the same transaction enqueues
//! `identity.invitation-requested` with origin `NODE_INVITATION` and the row's id as its
//! operation id; kn-identity reads the row back through [`internal`]'s
//! `GET /internal/tenants/{tenantId}/org-node-invitations/{id}`. The rows are kept
//! `org-tree.invitations.retention.max-age-days` (core-jobs `core.org-node-invitations.retention`).
//!
//! [`internal`]: crate::internal

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_events::invitations::{Initiator, WorkReference};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, PlatformWriter, Request};
use core_settings::api::RequestHead;
use kn_audit::Target as AuditTarget;
use kn_audit::details::OrgNodeInvitationSent;
use kn_db::TenantTx;
use kn_jsonapi::{LinkBuilder, Policy, QueryParams};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document};
use crate::node_admin::{self, MANAGE_USERS, ProfileFacts};

/// The resource type of R8's list.
pub const ASSIGNABLE_PROFILES: &str = "assignable-profiles";
/// The resource type of an invitation.
pub const ORG_NODE_INVITATIONS: &str = "org-node-invitations";
/// R23's setting.
pub const MAX_PER_HOUR_KEY: &str = "org-tree.invitations.max-per-hour";
/// R23's seeded default.
pub const DEFAULT_MAX_PER_HOUR: u64 = 100;
/// `429 INVITATION_LIMIT_EXCEEDED` (R23).
pub const INVITATION_LIMIT_EXCEEDED: &str = "INVITATION_LIMIT_EXCEEDED";
/// The audit event of R36.
pub const SENT: &str = "org-node-invitation.sent";
/// The advisory lock class of an inviter's invitations (`knni`, R23).
const LOCK_CLASS: i32 = 0x6b6e_6e69;
/// The audit target of an invitation: the assignment it created.
const TARGET: &str = "org-assignment";

/// `GET /{slug}/api/assignable-profiles`: number pages.
pub const LIST: Policy = Policy::new().page();
/// `POST /{slug}/api/org-node-invitations`: no parameter.
pub const NONE: Policy = Policy::NONE;

/// A profile as R8 lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    id: Uuid,
    name: String,
    description: Option<String>,
}

const ROOT_PROFILES: &str = "SELECT id, name, description FROM profile \
     WHERE tenant_id = $1 AND NOT service_principal AND NOT delegation ORDER BY name, id";
const NAMED_PROFILES: &str = "SELECT id, name, description FROM profile \
     WHERE tenant_id = $1 AND name = ANY($2) ORDER BY name, id";

fn database(error: sqlx::Error) -> ApiError {
    ApiError::internal(&error)
}

/// The caller of a node-admin route: signed in, `MANAGE_USERS` on the bound profile (R1, R2), not
/// a delegated request (R31).
async fn open(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    if caller.principal.delegation.is_some() {
        return Err(ApiError::forbidden(
            "A delegated request does not administer users or assignments",
        ));
    }
    if !caller.principal.has_write(MANAGE_USERS) {
        return Err(ApiError::forbidden("Insufficient permissions: MANAGE_USERS required"));
    }
    Ok(caller)
}

/// The signed-in caller of `head`, for a command that invites (kn-dev spec p9/12 R12). The command
/// checks R1, R2 and R31 itself, at its own pointer.
///
/// # Errors
/// `401` without a signed-in user.
pub async fn inviter(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    Ok(state.auth.signed_in(head).await?)
}

/// The caller's transaction: bound to its node and user, so its own assignment is readable below
/// the root (kn-dev spec p9/07 R14's self branch).
async fn begin<'d>(state: &'d AuthzState, caller: &Caller) -> Result<TenantTx<'d>, ApiError> {
    let binding = if caller.binding.is_root(caller.tenant.id.as_uuid()) {
        caller.node_binding()
    } else {
        kn_db::NodeBinding::node_of_user(caller.binding.node, caller.principal.user_id)
    };
    Ok(state.db.begin_tenant(&caller.tenant.scope(), binding).await?)
}

/// R8: the profiles `caller` may grant, read in `tx`.
async fn assignable(tx: &mut TenantTx<'_>, caller: &Caller) -> Result<Vec<Listed>, ApiError> {
    let tenant = tx.tenant().as_uuid();
    if tx.is_root() {
        let rows: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(ROOT_PROFILES)
            .bind(tenant)
            .fetch_all(tx.conn())
            .await
            .map_err(database)?;
        return Ok(rows.into_iter().map(listed).collect());
    }
    let user = caller.principal.user_id;
    let Some(bound) = node_admin::bound_profile(tx, user).await.map_err(database)? else {
        return Ok(Vec::new());
    };
    let Some(granter) = node_admin::profile_facts(tx, bound).await.map_err(database)? else {
        return Ok(Vec::new());
    };
    let names: Vec<String> = granter.assignable.iter().cloned().collect();
    let rows: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(NAMED_PROFILES)
        .bind(tenant)
        .bind(&names)
        .fetch_all(tx.conn())
        .await
        .map_err(database)?;
    let mut kept = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(target) = node_admin::profile_facts(tx, row.0).await.map_err(database)? else {
            continue;
        };
        if passes(&granter, &target) {
            kept.push(listed(row));
        }
    }
    Ok(kept)
}

fn passes(granter: &ProfileFacts, target: &ProfileFacts) -> bool {
    node_admin::judge(granter, target).is_none()
}

fn listed((id, name, description): (Uuid, String, Option<String>)) -> Listed {
    Listed { id, name, description }
}

/// `GET /{slug}/api/assignable-profiles` (R8).
pub(crate) async fn list(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let caller = open(&state, &head).await?;
    let settings = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let page = crate::api::page(
        &query,
        settings.u64_or(crate::api::PAGE_SIZE_DEFAULT, 20),
        settings.u64_or(crate::api::PAGE_SIZE_MAX, 200),
    );
    let mut tx = begin(&state, &caller).await?;
    let rows = assignable(&mut tx, &caller).await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let total = rows.len() as u64;
    let total_pages = total.div_ceil(page.size);
    let start = usize::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(usize::MAX);
    let take = usize::try_from(page.size).unwrap_or(usize::MAX);
    let data: Vec<Value> = rows
        .iter()
        .skip(start)
        .take(take)
        .map(|row| {
            json!({
                "type": ASSIGNABLE_PROFILES,
                "id": row.id.to_string(),
                "attributes": {"name": row.name, "description": row.description},
            })
        })
        .collect();
    let path = links.path(&[ASSIGNABLE_PROFILES]);
    let page_links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, total_pages);
    let meta = json!({"page": kn_jsonapi::page_meta(page.number, page.size, total, total_pages, page.requested)});
    Ok(document(
        StatusCode::OK,
        json!({"data": data, "links": Value::Object(page_links), "meta": meta}),
    ))
}

/// A parsed invitation (R20).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    /// The email, trimmed and lower-cased.
    pub email: String,
    /// The attributes a created user takes: `firstName`, `lastName`, `locale`, `timezone`.
    pub given: Map<String, Value>,
    /// `INTERNAL` or `PORTAL`.
    pub user_type: String,
    /// The node.
    pub org_node: Uuid,
    /// The profile.
    pub profile: Uuid,
}

const GIVEN: [&str; 4] = ["firstName", "lastName", "locale", "timezone"];

fn payload(detail: impl Into<String>, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn relationship(
    prefixes: &core_model::Prefixes,
    relationships: &Map<String, Value>,
    name: &str,
    kind: &str,
) -> Result<Uuid, ApiError> {
    let pointer = format!("/data/relationships/{name}");
    let data = relationships
        .get(name)
        .and_then(|r| r.get("data"))
        .ok_or_else(|| payload(format!("The invitation names its {name}"), &pointer))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(payload(format!("{name} is a {kind} resource"), &pointer));
    }
    data.get("id")
        .and_then(Value::as_str)
        .and_then(|id| prefixes.stored(kind, id).ok().or_else(|| Uuid::try_parse(id).ok()))
        .ok_or_else(|| payload(format!("{name} names no id"), &pointer))
}

/// Who an invitation is for: `email`, `userType` and the attributes a created user takes.
#[derive(Clone, Debug)]
pub struct Invitee {
    /// The email, trimmed and lower-cased.
    pub email: String,
    /// `firstName`, `lastName`, `locale`, `timezone`.
    pub given: Map<String, Value>,
    /// `INTERNAL` or `PORTAL`.
    pub user_type: String,
}

/// The invitee's attributes, each refusal at `<base>/<member>` (`/data/attributes` for an
/// invitation; a provision's `admin` object for kn-dev spec p9/12 R12).
///
/// # Errors
/// `400` at the first member that is unknown or not valid.
pub fn invitee(attributes: &Map<String, Value>, base: &str) -> Result<Invitee, ApiError> {
    if let Some(name) = attributes
        .keys()
        .find(|name| name.as_str() != "email" && name.as_str() != "userType" && !GIVEN.contains(&name.as_str()))
    {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            format!("An invitation has no attribute {name}"),
            &format!("{base}/{name}"),
        ));
    }
    let email = attributes
        .get("email")
        .and_then(Value::as_str)
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 255 && e.contains('@'))
        .ok_or_else(|| {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                "The invitation names an email",
                &format!("{base}/email"),
            )
        })?;
    let user_type = match attributes.get("userType") {
        None | Some(Value::Null) => "INTERNAL".to_owned(),
        Some(Value::String(kind)) if kind == "INTERNAL" || kind == "PORTAL" => kind.clone(),
        Some(_) => {
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                "userType is INTERNAL or PORTAL",
                &format!("{base}/userType"),
            ));
        }
    };
    let mut given = Map::new();
    for name in GIVEN {
        match attributes.get(name) {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) => {
                given.insert(name.to_owned(), Value::String(value.clone()));
            }
            Some(_) => {
                return Err(ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_FAILED",
                    format!("{name} is a string"),
                    &format!("{base}/{name}"),
                ));
            }
        }
    }
    Ok(Invitee {
        email,
        given,
        user_type,
    })
}

/// The body of `POST /{slug}/api/org-node-invitations` (kn-protocol `org-node-invitation.v1`'s
/// `create`): every other member is refused.
pub fn parse(bytes: &[u8]) -> Result<Invitation, ApiError> {
    parse_with_prefixes(bytes, &core_model::Prefixes::default())
}

fn parse_with_prefixes(bytes: &[u8], prefixes: &core_model::Prefixes) -> Result<Invitation, ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| payload("The document has a resource object", "/data"))?;
    if let Some(name) = data
        .keys()
        .find(|name| !matches!(name.as_str(), "type" | "attributes" | "relationships"))
    {
        return Err(payload(
            "An invitation takes attributes and relationships",
            &format!("/data/{name}"),
        ));
    }
    if data.get("type").and_then(Value::as_str) != Some(ORG_NODE_INVITATIONS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource is an org-node-invitations resource",
            "/data/type",
        ));
    }
    let empty = Map::new();
    let attributes = match data.get("attributes") {
        None => &empty,
        Some(Value::Object(attributes)) => attributes,
        Some(_) => return Err(payload("The attributes are an object", "/data/attributes")),
    };
    let invitee = invitee(attributes, "/data/attributes")?;
    let relationships = match data.get("relationships") {
        Some(Value::Object(relationships)) => relationships,
        _ => {
            return Err(payload(
                "The invitation names its orgNode and profile",
                "/data/relationships",
            ));
        }
    };
    if let Some(name) = relationships
        .keys()
        .find(|name| name.as_str() != "orgNode" && name.as_str() != "profile")
    {
        return Err(payload(
            format!("An invitation has no relationship {name}"),
            &format!("/data/relationships/{name}"),
        ));
    }
    Ok(Invitation {
        email: invitee.email,
        given: invitee.given,
        user_type: invitee.user_type,
        org_node: relationship(prefixes, relationships, "orgNode", "org-nodes")?,
        profile: relationship(prefixes, relationships, "profile", "profiles")?,
    })
}

const RECENT: &str = "SELECT count(*) FROM org_node_invitation \
     WHERE tenant_id = $1 AND inviter_id = $2 AND created_at > now() - interval '1 hour'";
const OLDEST_RECENT: &str = "SELECT ceil(extract(epoch FROM (min(created_at) + interval '1 hour' - now())))::bigint \
     FROM org_node_invitation WHERE tenant_id = $1 AND inviter_id = $2 AND created_at > now() - interval '1 hour'";
const FIND_USER: &str = "SELECT id FROM platform_user WHERE tenant_id = $1 AND email = $2 \
     AND user_type <> 'SERVICE' AND status <> 'ANONYMIZED' FOR UPDATE";
const NODE_EXISTS: &str = "SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2)";
const INSERT: &str = "INSERT INTO org_node_invitation (id, tenant_id, org_node_id, inviter_id, binding_node_id, \
     profile_id, org_assignment_id, user_id, existing_user, user_type, subject_generation, initiator) \
     VALUES ($2, $1, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12::jsonb)";

/// R23: the inviter's invitations of the last hour, counted under its advisory lock; past `max`
/// the `429` with the seconds until the oldest leaves the window.
async fn rate_limit(tx: &mut TenantTx<'_>, inviter: Uuid, max: u64) -> Result<(), ApiError> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(LOCK_CLASS)
        .bind(format!("{tenant}:{inviter}"))
        .execute(tx.conn())
        .await
        .map_err(database)?;
    let count: i64 = sqlx::query_scalar(RECENT)
        .bind(tenant)
        .bind(inviter)
        .fetch_one(tx.conn())
        .await
        .map_err(database)?;
    if u64::try_from(count).unwrap_or(0) < max {
        return Ok(());
    }
    let wait: Option<i64> = sqlx::query_scalar(OLDEST_RECENT)
        .bind(tenant)
        .bind(inviter)
        .fetch_one(tx.conn())
        .await
        .map_err(database)?;
    let secs = u32::try_from(wait.unwrap_or(1).max(1)).unwrap_or(3600);
    Err(limited(secs))
}

fn limited(secs: u32) -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        INVITATION_LIMIT_EXCEEDED,
        "This user sent the most invitations an hour allows",
    )
    .with_retry_after(secs)
}

fn refused(error: core_metadata::WriteError) -> ApiError {
    ApiError::from(error)
}

/// R20 (1): a node admin's node strictly below its binding node and its profile within the
/// ceiling; a root binding names any node of the tenant.
async fn judge_binding(
    tx: &mut TenantTx<'_>,
    caller: &Caller,
    invitation: &Invitation,
    at: &Pointers<'_>,
) -> Result<(), ApiError> {
    if tx.is_root() {
        return Ok(());
    }
    let node = tx.node();
    let pointer = at.org_node;
    if invitation.org_node == node {
        return Err(ApiError::at(
            StatusCode::FORBIDDEN,
            node_admin::ORG_NODE_NOT_BELOW,
            "A node admin invites only below its own node",
            pointer,
        ));
    }
    if !node_admin::in_subtree(tx, node, invitation.org_node, true)
        .await
        .map_err(database)?
    {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            node_admin::ORG_NODE_NOT_IN_REACH,
            "The node is not in this binding's reach",
            pointer,
        ));
    }
    if let Some(refused) = node_admin::ceiling(tx, caller.principal.user_id, invitation.profile)
        .await
        .map_err(database)?
    {
        return Err(node_admin::refusal_at(&refused, at.profile).into());
    }
    Ok(())
}

/// `POST /{slug}/api/org-node-invitations` (R20–R23, R36).
pub(crate) async fn create(
    State(state): State<AuthzState>,
    request_id: kn_service::RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = open(&state, &head).await?;
    let invitation = parse_with_prefixes(&bytes, state.pipeline.registry().prefixes())?;
    let correlation = request_id.to_string();
    let mut tx = begin(&state, &caller).await?;
    let (sent, pending) = send(
        &state,
        &caller,
        &mut tx,
        &invitation,
        &Pointers::INVITATION,
        &correlation,
    )
    .await?;
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    Ok(document(
        StatusCode::ACCEPTED,
        answer(sent.id, sent.user, sent.assignment),
    ))
}

/// Where an invitation's refusals point.
#[derive(Clone, Copy, Debug)]
pub struct Pointers<'a> {
    /// The node's (reach, existence).
    pub org_node: &'a str,
    /// The profile's (R6's ceiling).
    pub profile: &'a str,
    /// The email's (R4: a node admin's own).
    pub email: &'a str,
}

impl Pointers<'static> {
    /// `POST /{slug}/api/org-node-invitations`' own.
    pub const INVITATION: Self = Self {
        org_node: "/data/relationships/orgNode",
        profile: "/data/relationships/profile",
        email: "/data/attributes/email",
    };
}

/// What an invitation wrote.
#[derive(Clone, Copy, Debug)]
pub struct Sent {
    /// The `org_node_invitation` row.
    pub id: Uuid,
    /// The user, found or created.
    pub user: Uuid,
    /// The assignment.
    pub assignment: Uuid,
}

/// **An invitation in `tx`** (R20–R23, R36), the caller's transaction bound to its node: the rate
/// limit, the binding's judgement (node and ceiling), the user, the assignment, the row, its audit
/// and its event, nothing committed. The caller has passed R1, R2 and R31 (`MANAGE_USERS`, no
/// delegation). Kn-dev spec p9/12 R12 sends a provision's first admin through it, with its own
/// pointers.
///
/// # Errors
/// R20–R23's refusals at `at`'s pointers.
pub async fn send(
    state: &AuthzState,
    caller: &Caller,
    tx: &mut TenantTx<'_>,
    invitation: &Invitation,
    at: &Pointers<'_>,
    correlation: &str,
) -> Result<(Sent, Vec<kn_outbox::PendingReceipt>), ApiError> {
    let max = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .map_err(|e| ApiError::busy(&e))?
        .u64_or(MAX_PER_HOUR_KEY, DEFAULT_MAX_PER_HOUR);
    let pipeline = &state.pipeline;
    let registry = pipeline.registry();
    let users = registry
        .get(node_admin::USERS)
        .ok_or_else(|| ApiError::internal(&"the users collection is not registered"))?
        .clone();
    let assignments = registry
        .get(node_admin::ORG_ASSIGNMENTS)
        .ok_or_else(|| ApiError::internal(&"the org-assignments collection is not registered"))?
        .clone();
    let inviter = caller.principal.user_id;
    let tenant = caller.tenant.id.as_uuid();
    let correlation = correlation.to_owned();
    // R22: the user's generation is read under the tenant's metadata fence, as a users write
    // takes it, before any lock or row.
    Tx::Tenant(tx).security_fence(&users).await.map_err(refused)?;
    rate_limit(tx, inviter, max).await?;
    judge_binding(tx, caller, invitation, at).await?;
    if tx.is_root() {
        let exists: bool = sqlx::query_scalar(NODE_EXISTS)
            .bind(tenant)
            .bind(invitation.org_node)
            .fetch_one(tx.conn())
            .await
            .map_err(database)?;
        if !exists {
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                core_metadata::guards::references::REFERENCE,
                "No such org node",
                at.org_node,
            ));
        }
    }
    let found: Option<Uuid> = sqlx::query_scalar(FIND_USER)
        .bind(tenant)
        .bind(&invitation.email)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    if found == Some(inviter) {
        return Err(ApiError::at(
            StatusCode::FORBIDDEN,
            node_admin::NODE_ADMIN_SELF,
            "A node admin does not invite itself",
            at.email,
        ));
    }
    let request = Request::platform(
        PlatformWriter::ORG_INVITATIONS,
        Some(&correlation),
        caller.client.as_ref(),
    );
    let mut pending = Vec::new();
    let user = match found {
        Some(user) => user,
        None => {
            // R21: only a created user takes the given attributes.
            let mut record: Record = invitation.given.clone();
            record.insert("email".into(), json!(invitation.email));
            record.insert("userType".into(), json!(invitation.user_type));
            record.insert("status".into(), json!("PENDING_ACTIVATION"));
            let written = pipeline
                .create(&mut Tx::Tenant(tx), &request, &users, record)
                .await
                .map_err(refused)?;
            pending.extend(written.pending);
            id_of(&written.record)?
        }
    };
    let mut assignment = Record::new();
    assignment.insert("user".into(), json!(user.to_string()));
    assignment.insert("orgNode".into(), json!(invitation.org_node.to_string()));
    assignment.insert("profile".into(), json!(invitation.profile.to_string()));
    let written = pipeline
        .create(&mut Tx::Tenant(tx), &request, &assignments, assignment)
        .await
        .map_err(refused)?;
    pending.extend(written.pending);
    let assignment = id_of(&written.record)?;
    let id = Uuid::now_v7();
    let binding_node = tx.node();
    // R22: the delivery trigger's receipt is this row: the user's generation now, and the
    // inviter's credential (only a session's is issuance authority; any other is held as a PAT).
    let generation = core_identity_data::security::target(tx, user)
        .await
        .map_err(database)?
        .ok_or_else(|| ApiError::internal(&"the invited user has no generation"))?
        .subject_generation;
    let initiator = match caller.amr {
        Some(kn_service::assertion::Amr::Oidc) => Initiator::Oidc {
            tenant_id: tenant,
            user_id: inviter,
        },
        _ => Initiator::Pat {
            tenant_id: tenant,
            user_id: inviter,
        },
    };
    let initiator_json = serde_json::to_string(&initiator).map_err(|e| ApiError::internal(&e))?;
    sqlx::query(INSERT)
        .bind(tenant)
        .bind(id)
        .bind(invitation.org_node)
        .bind(inviter)
        .bind(binding_node)
        .bind(invitation.profile)
        .bind(assignment)
        .bind(user)
        .bind(found.is_some())
        .bind(&invitation.user_type)
        .bind(&generation)
        .bind(&initiator_json)
        .execute(tx.conn())
        .await
        .map_err(database)?;
    let audit = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"invitations need the audit queue"))?;
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: inviter,
        via: None,
        credential: Default::default(),
    };
    let event = core_metadata::audit::builder(SENT, &actor, Some(&correlation), caller.client.as_ref())
        .user(Some(user))
        .target(Some(AuditTarget::new(TARGET, assignment.to_string(), None)))
        .details(&OrgNodeInvitationSent {
            invitation: id,
            binding_node,
            org_node: invitation.org_node,
            profile: invitation.profile,
            user,
            existing_user: found.is_some(),
        })
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    pending.push(core_metadata::audit::record(audit, &mut Tx::Tenant(tx), event).await?);
    // Kn-dev spec p9/06 R36: an event about a node names it; the invited node is in the
    // transaction's reach (`judge_binding`), which the emitter probes (R38).
    let context = kn_nats::EventContext {
        correlation_id: Some(correlation.clone()),
        user_id: Some(inviter),
        org_node: Some(invitation.org_node),
    };
    let work = WorkReference {
        id,
        subject_generation: generation,
    };
    pending.push(
        core_events::invitations::emit_node_invitation(pipeline.emitter(), tx, &context, user, &work, &initiator)
            .await
            .map_err(|e| ApiError::internal(&e))?,
    );
    Ok((Sent { id, user, assignment }, pending))
}

/// R20, R21: the `202` body, the same shape whether the email had a user.
pub fn answer(id: Uuid, user: Uuid, assignment: Uuid) -> Value {
    json!({
        "data": {
            "type": ORG_NODE_INVITATIONS,
            "id": id.to_string(),
            "relationships": {
                "user": {"data": {"type": "users", "id": user.to_string()}},
                "orgAssignment": {"data": {"type": node_admin::ORG_ASSIGNMENTS, "id": assignment.to_string()}},
            },
        }
    })
}

fn id_of(record: &Record) -> Result<Uuid, ApiError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| ApiError::internal(&"a written row has no id"))
}

/// R22: kn-identity's read of one invitation, the receipt of its `identity.invitation-requested`.
pub const INTERNAL_PATH: &str = "/internal/tenants/{tenantId}/org-node-invitations/{id}";

/// The receipt row and the invited node's name.
const RECEIPT: &str = "SELECT i.user_id, i.org_node_id, n.name, i.user_type, i.subject_generation, \
     i.initiator::text, i.created_at::text, i.existing_user, \
     (extract(epoch FROM clock_timestamp()) * 1000000)::bigint \
     FROM org_node_invitation i JOIN org_node n ON n.tenant_id = i.tenant_id AND n.id = i.org_node_id \
     WHERE i.tenant_id = $1 AND i.id = $2";

/// One receipt row.
type ReceiptRow = (Uuid, Uuid, String, String, String, String, String, bool, i64);

/// `GET /internal/tenants/{tenantId}/org-node-invitations/{id}` (R22; kn-protocol
/// `openapi/internal/org-node-invitations.yaml`): `KN_INTERNAL_TOKEN` (`401`, no body), then the
/// invitation of a routable tenant, read in that tenant's `TenantTx` at its root (`404` for any
/// other id or tenant, a malformed one included). The answer is uncacheable and carries a lease
/// of 30 seconds from the database clock, as spec p2/17's creation receipts do.
pub(crate) async fn internal_read(
    State(state): State<crate::internal::InternalState>,
    headers: axum::http::HeaderMap,
    Path((tenant, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    crate::internal::check(&state, &headers)?;
    let not_found = || ApiError::not_found("Org node invitation not found");
    let (Some(tenant), Ok(id)) = (
        Uuid::parse_str(&tenant)
            .ok()
            .and_then(|t| kn_db::TenantId::from_uuid(t).ok()),
        Uuid::parse_str(&id),
    ) else {
        return Err(not_found());
    };
    let Some(found) = crate::internal::named(&state, tenant).await? else {
        return Err(not_found());
    };
    let mut tx = state
        .db
        .begin_tenant(
            &found.scope(),
            kn_db::NodeBinding::root("core-authz:internal/org-node-invitations"),
        )
        .await?;
    let row: Option<ReceiptRow> = sqlx::query_as(RECEIPT)
        .bind(tenant.as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    tx.commit().await?;
    let Some((user, node, name, user_type, generation, initiator, created_at, existing, now)) = row else {
        return Err(not_found());
    };
    let initiator: Initiator =
        serde_json::from_str(&initiator).map_err(|_| ApiError::busy(&"invitation provenance unavailable"))?;
    let observed = jiff::Timestamp::from_microsecond(now).map_err(|_| ApiError::busy(&"database clock unavailable"))?;
    let expires = observed
        .checked_add(jiff::SignedDuration::from_secs(30))
        .map_err(|_| ApiError::busy(&"database clock unavailable"))?;
    let created_at: jiff::Timestamp = created_at
        .parse()
        .map_err(|_| ApiError::busy(&"invitation time unavailable"))?;
    let body = json!({
        "schemaVersion": 1,
        "id": id,
        "tenantId": tenant.as_uuid(),
        "userId": user,
        "orgNodeId": node,
        "orgNodeName": name,
        "userType": user_type,
        "existingUser": existing,
        "subjectGeneration": generation,
        "origin": "NODE_INVITATION",
        "initiator": initiator,
        "createdAt": created_at.to_string(),
        "observedAt": observed.to_string(),
        "expiresAt": expires.to_string(),
    });
    Ok(crate::identity_security::no_store(crate::error::json(
        StatusCode::OK,
        body,
    )))
}

#[cfg(test)]
mod tests;
