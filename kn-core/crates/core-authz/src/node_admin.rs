//! Delegated node administration (kn-dev spec p9/07): what a credential bound below the tenant's
//! root may do to the nodes, users and assignments below its node.
//!
//! The tree gate admits a non-root binding on the literal `subtree-admin` operations of
//! kn-protocol's `openapi/core/org-admin.yaml` (R31) and records the matched scope; [`admits`] is
//! true only there, so the record entry opens [`COLLECTIONS`] to a node admin on those operations
//! and on no generic route (R33). Reads are narrowed by `read_scope::node_admin` (R10, R14, R16,
//! R17); writes are judged by [`NodeAdminHooks`], one validator, delete guard and effect bound on
//! each collection, which acts only in a tenant transaction bound below the root (R3, R4, R6,
//! R11, R12, R15, R18, R19 and the suspensions only an admin above undoes).
//!
//! Every check reads the bound assignment's profile, never `users.profileId` (R2).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_metadata::hooks::{DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, ConflictAt, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use kn_routes::tree::Scope;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// `users`.
pub const USERS: &str = "users";
/// `org-nodes`.
pub const ORG_NODES: &str = "org-nodes";
/// `org-node-types`.
pub const ORG_NODE_TYPES: &str = "org-node-types";
/// `org-assignments`.
pub const ORG_ASSIGNMENTS: &str = "org-assignments";
/// `org-node-templates` (kn-dev spec p9/12 R6): read by a node admin, written at the root only.
pub const ORG_NODE_TEMPLATES: &str = "org-node-templates";
/// The collections a node admin reaches through the literal operations (R31, R33; kn-dev spec
/// p9/12 R6 adds the templates, read-only: their writes are `root-only`).
pub const COLLECTIONS: [&str; 5] = [USERS, ORG_NODES, ORG_NODE_TYPES, ORG_ASSIGNMENTS, ORG_NODE_TEMPLATES];

/// `MANAGE_USERS`: users, assignments and account actions (R1).
pub const MANAGE_USERS: &str = "MANAGE_USERS";
/// `MANAGE_ORG_TREE`: nodes (R1).
pub const MANAGE_ORG_TREE: &str = "MANAGE_ORG_TREE";
/// `VIEW_SETUP`: also reads nodes (R10).
pub const VIEW_SETUP: &str = "VIEW_SETUP";

/// The hook's name on each collection.
pub const HOOK: &str = "node-admin";

/// `403 ORG_NODE_NOT_BELOW` (R3).
pub const ORG_NODE_NOT_BELOW: &str = "ORG_NODE_NOT_BELOW";
/// `403 NODE_ADMIN_SELF` (R4).
pub const NODE_ADMIN_SELF: &str = "NODE_ADMIN_SELF";
/// `403 PROFILE_NOT_ASSIGNABLE` (R6).
pub const PROFILE_NOT_ASSIGNABLE: &str = "PROFILE_NOT_ASSIGNABLE";
/// `403 USER_NOT_OWNED` (R19).
pub const USER_NOT_OWNED: &str = "USER_NOT_OWNED";
/// `403 SUSPENDED_ABOVE`: a suspension or deactivation made above the binding.
pub const SUSPENDED_ABOVE: &str = "SUSPENDED_ABOVE";
/// `400 orgNodeNotInReach` (03 R24): a node out of reach is no reference.
pub const ORG_NODE_NOT_IN_REACH: &str = core_metadata::placement::NOT_IN_REACH;

/// R17: the `users` members a node admin reads.
pub const DIRECTORY_FIELDS: [&str; 12] = [
    "id",
    "email",
    "firstName",
    "lastName",
    "username",
    "userType",
    "status",
    "locale",
    "timezone",
    "emailVerifiedAt",
    "mfaEnabled",
    "createdAt",
];

/// R19: the `users` attributes a node admin writes on an owned user.
pub const USER_WRITABLE: [&str; 5] = ["firstName", "lastName", "locale", "timezone", "status"];

/// Members the pipeline maintains, never the caller's: no part of R19's comparison.
const MAINTAINED: [&str; 6] = ["updatedAt", "updatedBy", "createdAt", "createdBy", "id", "version"];

const ACTIVE: &str = "ACTIVE";
const INACTIVE: &str = "INACTIVE";
const SUSPENDED: &str = "SUSPENDED";
const SERVICE: &str = "SERVICE";

/// Whether this request reaches `collection` as a node admin: the tree gate admitted a non-root
/// binding on a `subtree-admin` operation (R33). `false` at the root, where nothing is narrowed.
pub fn admits(collection: &str) -> bool {
    COLLECTIONS.contains(&collection) && crate::tree_gate::admitted_scope() == Some(Scope::SubtreeAdmin)
}

/// The permission a non-root binding needs on `collection` (R1, R10, R13): `None` when the
/// collection is not a node admin's. A read of nodes also passes with `VIEW_SETUP`.
pub fn needed(collection: &str, write: bool) -> Option<&'static [&'static str]> {
    match collection {
        USERS | ORG_ASSIGNMENTS => Some(&[MANAGE_USERS]),
        ORG_NODES if !write => Some(&[MANAGE_ORG_TREE, VIEW_SETUP]),
        ORG_NODES | ORG_NODE_TYPES | ORG_NODE_TEMPLATES => Some(&[MANAGE_ORG_TREE]),
        _ => None,
    }
}

/// The members of `collection` a node admin reads (R17): the directory's for `users`, `None` (every
/// member the caller's field access shows) for the others. The one allow-list both the read
/// (`read_scope::node_admin`) and the served definition (kn-dev spec p9/13 R4) take.
pub fn member_fields(collection: &str) -> Option<&'static [&'static str]> {
    (collection == USERS).then_some(&DIRECTORY_FIELDS[..])
}

/// Kn-dev spec p9/13 R4: whether a binding below the root is served the definition of the `root`
/// collection `collection`: the tree table holds a `subtree-admin` `GET /api/<collection>` entry
/// of core's (07 R31) and `held` passes [`holds`] for a read of it (07 R10, R13, R16). The table,
/// not a list here, decides which collections; [`needed`] only names their permissions.
pub fn definition_served(collection: &str, held: impl Fn(&str) -> bool) -> bool {
    let Ok(table) = crate::tree_gate::table() else {
        return false;
    };
    let pattern = format!("/api/{collection}");
    let listed = table.entries().any(|entry| {
        entry.owner == "core"
            && entry.tenant
            && entry.base == kn_routes::Base::Root
            && entry.method == kn_routes::Method::Get
            && entry.pattern == pattern
            && entry.tree.scope == Scope::SubtreeAdmin
    });
    listed && needed(collection, false).is_some() && holds(collection, false, held)
}

/// Kn-dev spec p9/13 R7: the fields a node admin's `_aggregate` of `org-nodes` groups by.
pub const AGGREGATE_GROUPS: [&str; 3] = ["parent", "nodeType", "status"];
/// Kn-dev spec p9/13 R7: the fields it filters on (the groups and `id`).
pub const AGGREGATE_FILTERS: [&str; 4] = ["parent", "nodeType", "status", "id"];
/// Kn-dev spec p9/13 R7: the operators it filters with.
pub const AGGREGATE_OPERATORS: [&str; 3] = ["eq", "neq", "in"];

/// Kn-dev spec p9/13 R7 (G5): `GET /api/org-nodes/_aggregate` at a binding below the root is a
/// count only. `groupBy` names fields among [`AGGREGATE_GROUPS`]; `filter[<f>]` and
/// `filter[<f>][<op>]` name a field of [`AGGREGATE_FILTERS`] with an operator of
/// [`AGGREGATE_OPERATORS`]. Anything else (a measure, `timeBucket`, `timeZone`, another field, a
/// hierarchy operator) is `400 INVALID_QUERY` at the offending parameter. The count is over the
/// rows [`crate::read_scope::node_admin`] lists (07 R10), so it reveals nothing new.
///
/// # Errors
/// `400 INVALID_QUERY` at the first refused parameter.
pub fn aggregate_count_only(params: &[(String, String)]) -> Result<(), core_api::ApiError> {
    let refused = |parameter: &str, detail: String| -> core_api::ApiError {
        core_query::QueryError::new(parameter, detail).into()
    };
    for (name, value) in params {
        if name == "groupBy" {
            if let Some(field) = value
                .split(',')
                .map(str::trim)
                .find(|field| !AGGREGATE_GROUPS.contains(field))
            {
                return Err(refused(
                    name,
                    format!("A node admin groups nodes by parent, nodeType or status, not '{field}'"),
                ));
            }
            continue;
        }
        if let Some(rest) = name.strip_prefix("filter[") {
            let mut parts = rest.split("][");
            let field = parts.next().unwrap_or_default().trim_end_matches(']');
            let operator = parts.next().map_or("eq", |op| op.trim_end_matches(']'));
            let admitted = AGGREGATE_FILTERS.contains(&field)
                && AGGREGATE_OPERATORS.contains(&operator)
                && parts.next().is_none()
                && rest.ends_with(']');
            if !admitted {
                return Err(refused(
                    name,
                    "A node admin filters nodes by parent, nodeType, status or id, with eq, neq or in".to_owned(),
                ));
            }
            continue;
        }
        return Err(refused(
            name,
            format!("A node admin's aggregate of nodes is a count: '{name}' is not taken"),
        ));
    }
    Ok(())
}

/// Whether `held` passes [`needed`] (R1: `MODIFY_ALL_DATA` is a records permission only).
pub fn holds(collection: &str, write: bool, held: impl Fn(&str) -> bool) -> bool {
    needed(collection, write).is_none_or(|any| any.iter().any(|p| held(p)))
}

/// A profile as R6 compares it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileFacts {
    /// The profile's id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// The system permissions it holds.
    pub permissions: BTreeSet<String>,
    /// Its `assignableProfiles` (R5).
    pub assignable: BTreeSet<String>,
    /// A service or delegation profile: never assignable.
    pub service: bool,
}

/// Why R6 refuses a grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ceiling {
    /// (a): the profile is not in the granter's `assignableProfiles`.
    NotListed,
    /// (b): the permissions the granter lacks.
    ExceedsPermissions(Vec<String>),
    /// (c): the `assignableProfiles` names the granter's lack.
    ExceedsCeiling(Vec<String>),
}

impl Ceiling {
    /// `meta.reason`.
    pub fn reason(&self) -> &'static str {
        match self {
            Ceiling::NotListed => "not-listed",
            Ceiling::ExceedsPermissions(_) => "exceeds-permissions",
            Ceiling::ExceedsCeiling(_) => "exceeds-ceiling",
        }
    }

    /// `403 PROFILE_NOT_ASSIGNABLE` at `/data/relationships/<member>`.
    pub fn refusal(&self, member: &str) -> WriteError {
        self.refusal_at(&format!("/data/relationships/{member}"))
    }

    /// `403 PROFILE_NOT_ASSIGNABLE` at `pointer`.
    pub fn refusal_at(&self, pointer: &str) -> WriteError {
        let mut meta = Map::new();
        meta.insert("reason".into(), json!(self.reason()));
        match self {
            Ceiling::ExceedsPermissions(names) => {
                meta.insert("permissions".into(), json!(names));
            }
            Ceiling::ExceedsCeiling(names) => {
                meta.insert("profiles".into(), json!(names));
            }
            Ceiling::NotListed => {}
        }
        refused_at(
            PROFILE_NOT_ASSIGNABLE,
            "The profile is outside what this binding may assign",
            pointer,
            meta,
        )
    }
}

/// R6: whether `granter` may grant `target`. A service or delegation profile is never granted.
pub fn judge(granter: &ProfileFacts, target: &ProfileFacts) -> Option<Ceiling> {
    if target.service || !granter.assignable.contains(&target.name) {
        return Some(Ceiling::NotListed);
    }
    let lacked: Vec<String> = target.permissions.difference(&granter.permissions).cloned().collect();
    if !lacked.is_empty() {
        return Some(Ceiling::ExceedsPermissions(lacked));
    }
    let wider: Vec<String> = target.assignable.difference(&granter.assignable).cloned().collect();
    if !wider.is_empty() {
        return Some(Ceiling::ExceedsCeiling(wider));
    }
    None
}

const PROFILE: &str = "SELECT name, coalesce(assignable_profiles, '[]'::jsonb), service_principal OR delegation \
     FROM profile WHERE tenant_id = $1 AND id = $2";
const PERMISSIONS: &str =
    "SELECT permission_name FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2";

/// The profile `id` of `tx`'s tenant as R6 compares it, read in the write's transaction.
pub async fn profile_facts(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<ProfileFacts>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<(String, Value, bool)> = sqlx::query_as(PROFILE)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    let Some((name, assignable, service)) = row else {
        return Ok(None);
    };
    let permissions: Vec<(String,)> = sqlx::query_as(PERMISSIONS)
        .bind(tenant)
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
    Ok(Some(ProfileFacts {
        id,
        name,
        permissions: permissions.into_iter().map(|(p,)| p).collect(),
        assignable: names(&assignable),
        service,
    }))
}

fn names(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

const PROFILE_NAMES: &str = "SELECT id, name FROM profile WHERE tenant_id = $1 AND id = ANY($2)";

/// The profile an assignment resource's `profile` linkage names, if any survived the projection.
fn linked_profile(resource: &Value) -> Option<Uuid> {
    let linkage = resource.pointer("/relationships/profile/data")?;
    if linkage.get("type")?.as_str()? != "profiles" {
        return None;
    }
    Uuid::parse_str(linkage.get("id")?.as_str()?).ok()
}

/// Puts `meta.label`, the profile's name, on each resource's `profile` relationship that `names`
/// knows.
fn put_profile_labels(resources: &mut [Value], names: &std::collections::HashMap<Uuid, String>) {
    for resource in resources {
        if let Some(name) = linked_profile(resource).and_then(|id| names.get(&id))
            && let Some(relationship) = resource
                .pointer_mut("/relationships/profile")
                .and_then(Value::as_object_mut)
        {
            relationship.insert("meta".to_owned(), json!({ "label": name }));
        }
    }
}

/// R33 (and kn-dev spec p9/13 R13): every served assignment's `profile` relationship carries
/// `meta.label`, the profile's `name`, so a page names a profile it may not include (`include=profile`
/// is refused below the root). Only linkage the projection kept is labelled; it grants no read of
/// `profiles`.
pub(crate) async fn label_profiles(tx: &mut TenantTx<'_>, resources: &mut [Value]) -> Result<(), core_api::ApiError> {
    let ids: Vec<Uuid> = resources
        .iter()
        .filter_map(linked_profile)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let rows: Vec<(Uuid, String)> = sqlx::query_as(PROFILE_NAMES)
        .bind(tx.tenant().as_uuid())
        .bind(&ids)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| core_api::ApiError::internal(&error))?;
    put_profile_labels(resources, &rows.into_iter().collect());
    Ok(())
}

const BOUND_PROFILE: &str = "SELECT profile_id FROM org_assignment \
     WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3 AND status = 'ACTIVE'";

/// The profile of `user`'s live assignment at `tx`'s bound node (R2), `None` without one.
pub async fn bound_profile(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let node = tx.node();
    let row: Option<(Uuid,)> = sqlx::query_as(BOUND_PROFILE)
        .bind(tenant)
        .bind(user)
        .bind(node)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(|(p,)| p))
}

/// R6 for `user` bound at `tx`'s node granting `target`: `None` when it may.
pub async fn ceiling(tx: &mut TenantTx<'_>, user: Uuid, target: Uuid) -> Result<Option<Ceiling>, sqlx::Error> {
    let Some(granter) = bound_profile(tx, user).await? else {
        return Ok(Some(Ceiling::NotListed));
    };
    let Some(granter) = profile_facts(tx, granter).await? else {
        return Ok(Some(Ceiling::NotListed));
    };
    let Some(target) = profile_facts(tx, target).await? else {
        return Ok(Some(Ceiling::NotListed));
    };
    Ok(judge(&granter, &target))
}

/// The bound profile's system permissions, read in the write's transaction (R1, R2).
async fn bound_permissions(tx: &mut TenantTx<'_>, user: Uuid) -> Result<BTreeSet<String>, sqlx::Error> {
    let Some(profile) = bound_profile(tx, user).await? else {
        return Ok(BTreeSet::new());
    };
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(String,)> = sqlx::query_as(PERMISSIONS)
        .bind(tenant)
        .bind(profile)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows.into_iter().map(|(p,)| p).collect())
}

const IN_SUBTREE: &str = "SELECT EXISTS (SELECT 1 FROM org_node_closure \
     WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3 AND depth >= $4)";

/// Whether `node` is at `top` or below it (`strict`: below only).
pub async fn in_subtree(tx: &mut TenantTx<'_>, top: Uuid, node: Uuid, strict: bool) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (held,): (bool,) = sqlx::query_as(IN_SUBTREE)
        .bind(tenant)
        .bind(top)
        .bind(node)
        .bind(i32::from(strict))
        .fetch_one(tx.conn())
        .await?;
    Ok(held)
}

const IN_DIRECTORY: &str = "SELECT EXISTS (SELECT 1 FROM org_assignment a JOIN org_node_closure c \
     ON c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id AND c.ancestor_id = $3 \
     WHERE a.tenant_id = $1 AND a.user_id = $2)";

/// R16: whether `user` holds an assignment (any status) at `node` or below.
pub async fn in_directory(tx: &mut TenantTx<'_>, node: Uuid, user: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (held,): (bool,) = sqlx::query_as(IN_DIRECTORY)
        .bind(tenant)
        .bind(user)
        .bind(node)
        .fetch_one(tx.conn())
        .await?;
    Ok(held)
}

/// R10, R14: the stored row of an update or a delete must be in the binding's reach, else it
/// is not found, as on a read. The write's locked read carries no subtree condition (the org
/// tree's tables are not reach-policied for these reads, and `core_query::scope::in_scope`
/// answers a subtree condition true), so the check is made here, in SQL.
async fn target_in_reach(tx: &mut TenantTx<'_>, node: Uuid, target: Option<Uuid>) -> Result<(), WriteError> {
    match target {
        Some(target) if in_subtree(tx, node, target, false).await.map_err(db)? => Ok(()),
        _ => Err(WriteError::NotFound),
    }
}

/// R18 in one statement: the user's assignment count, its assignments strictly below `node`, its
/// type and whether it holds a platform-admin grant. No out-of-reach row is read: the count is
/// `platform_user.assignment_count`, kept by a trigger on every writer.
const OWNERSHIP: &str = "SELECT u.assignment_count, \
     (SELECT count(*) FROM org_assignment a JOIN org_node_closure c ON c.tenant_id = a.tenant_id \
       AND c.descendant_id = a.org_node_id AND c.ancestor_id = $3 AND c.depth > 0 \
       WHERE a.tenant_id = $1 AND a.user_id = $2), \
     u.user_type, \
     EXISTS (SELECT 1 FROM platform_admin WHERE grantee_tenant_id = $1 AND grantee_user_id = $2 \
       AND revoked_at IS NULL) \
     FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2";

/// R18's facts of one user, as the owning check reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ownership {
    /// Every assignment of the user.
    pub assignments: i64,
    /// Its assignments strictly below the binding node.
    pub below: i64,
    /// A `SERVICE` user.
    pub service: bool,
    /// Holds a platform-admin grant.
    pub platform_admin: bool,
}

impl Ownership {
    /// R18: owned when every assignment is below, at least one, not a principal or a platform admin.
    pub fn owned(self) -> bool {
        self.assignments > 0 && self.below == self.assignments && !self.service && !self.platform_admin
    }
}

/// R18's facts of `user` for a binding at `node`; `None` for an unknown user.
pub async fn ownership(tx: &mut TenantTx<'_>, node: Uuid, user: Uuid) -> Result<Option<Ownership>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<(i32, i64, String, bool)> = sqlx::query_as(OWNERSHIP)
        .bind(tenant)
        .bind(user)
        .bind(node)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(|(assignments, below, user_type, platform_admin)| Ownership {
        assignments: i64::from(assignments),
        below,
        service: user_type == SERVICE,
        platform_admin,
    }))
}

/// Whether `user` is owned by a binding at `node` (R18); never the caller itself.
pub async fn owns(tx: &mut TenantTx<'_>, node: Uuid, caller: Uuid, user: Uuid) -> Result<bool, sqlx::Error> {
    if caller == user {
        return Ok(false);
    }
    Ok(ownership(tx, node, user).await?.is_some_and(Ownership::owned))
}

fn refused_at(code: &'static str, detail: &str, pointer: &str, meta: Map<String, Value>) -> WriteError {
    WriteError::RefusedAt(Box::new(ConflictAt {
        code,
        detail: detail.to_owned(),
        pointer: pointer.to_owned(),
        meta,
    }))
}

fn not_below(pointer: &str) -> WriteError {
    refused_at(
        ORG_NODE_NOT_BELOW,
        "A node admin writes only below its own node",
        pointer,
        Map::new(),
    )
}

fn own_user(pointer: &str) -> WriteError {
    refused_at(
        NODE_ADMIN_SELF,
        "A node admin does not change its own user or assignments",
        pointer,
        Map::new(),
    )
}

/// `403 FORBIDDEN` at `pointer`, `meta.reason` `nodeAdmin` (R12, R19).
fn not_for_node_admin(pointer: &str) -> WriteError {
    let meta = Map::from_iter([("reason".to_owned(), json!("nodeAdmin"))]);
    WriteError::RefusedAt(Box::new(ConflictAt {
        code: "FORBIDDEN",
        detail: "A node admin does not write this member".to_owned(),
        pointer: pointer.to_owned(),
        meta,
    }))
}

fn suspended_above() -> WriteError {
    refused_at(
        SUSPENDED_ABOVE,
        "An admin above this node suspended it; only an admin above lifts it",
        "/data/attributes/status",
        Map::new(),
    )
}

fn db(error: sqlx::Error) -> WriteError {
    WriteError::Database(error)
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    record
        .get(field)
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

fn str_of<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

fn changed(before: Option<&Record>, after: &Record, field: &str) -> bool {
    before.is_none_or(|b| b.get(field) != after.get(field))
}

/// The binding of a write that is a node admin's: the tenant transaction bound below the root and
/// the acting user. `None` for every other write, which this module leaves alone.
fn node_admin_of<'t, 'db>(context: &HookContext<'_>, tx: &'t mut Tx<'_, 'db>) -> Option<(&'t mut TenantTx<'db>, Uuid)> {
    let Tx::Tenant(tenant_tx) = tx else {
        return None;
    };
    if tenant_tx.is_root() {
        return None;
    }
    let Actor::User { user_id, .. } = context.actor else {
        return None;
    };
    Some((&mut **tenant_tx, *user_id))
}

async fn need(tx: &mut TenantTx<'_>, user: Uuid, collection: &str) -> Result<(), WriteError> {
    let held = bound_permissions(tx, user).await.map_err(db)?;
    if holds(collection, true, |p| held.contains(p)) {
        Ok(())
    } else {
        Err(WriteError::Forbidden(format!(
            "Insufficient permissions to administer {collection} below the root"
        )))
    }
}

/// The checks of R3, R4, R6, R11, R12, R15, R19 for one write by a node admin.
pub struct NodeAdminHooks;

/// Binds [`NodeAdminHooks`] on [`COLLECTIONS`]' writable three. Bind it before every other
/// validator of these collections, so its refusals come first.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let hooks = Arc::new(NodeAdminHooks);
    let mut builder = builder;
    for collection in [USERS, ORG_NODES, ORG_ASSIGNMENTS] {
        builder = builder
            .validator(collection, HOOK, hooks.clone())
            .delete_guard(collection, HOOK, hooks.clone())
            .effect(collection, HOOK, hooks.clone());
    }
    builder
}

async fn assignment_rules(
    tx: &mut TenantTx<'_>,
    actor: Uuid,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    need(tx, actor, ORG_ASSIGNMENTS).await?;
    let node = tx.node();
    if let Some(before) = before
        && id_of(before, "user") != Some(actor)
    {
        target_in_reach(tx, node, id_of(before, "orgNode")).await?;
    }
    // R4 before R3.
    if id_of(after, "user") == Some(actor) || before.and_then(|b| id_of(b, "user")) == Some(actor) {
        return Err(own_user("/data/relationships/user"));
    }
    if let Some(before) = before {
        // R15: only `profile` and `status` change.
        for member in ["user", "orgNode"] {
            if changed(Some(before), after, member) {
                return Err(not_for_node_admin(&format!("/data/relationships/{member}")));
            }
        }
        if id_of(before, "orgNode") == Some(node) {
            return Err(not_below("/data/relationships/orgNode"));
        }
    }
    let target = id_of(after, "orgNode");
    if target == Some(node) {
        return Err(not_below("/data/relationships/orgNode"));
    }
    let mut errors = Vec::new();
    if before.is_none()
        && let Some(user) = id_of(after, "user")
        && !in_directory(tx, node, user).await.map_err(db)?
    {
        // R15: a user outside the directory is no reference, as an unknown id.
        errors.push(FieldError::new(
            "user",
            core_metadata::guards::references::REFERENCE,
            "No such user",
        ));
        return Ok(errors);
    }
    if changed(before, after, "profile")
        && let Some(profile) = id_of(after, "profile")
        && let Some(refused) = ceiling(tx, actor, profile).await.map_err(db)?
    {
        return Err(refused.refusal("profile"));
    }
    if let Some(before) = before {
        undo_check(tx, "org_assignment", before, after, SUSPENDED).await?;
    }
    Ok(errors)
}

async fn node_rules(
    tx: &mut TenantTx<'_>,
    actor: Uuid,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    need(tx, actor, ORG_NODES).await?;
    let node = tx.node();
    if let Some(before) = before {
        target_in_reach(tx, node, id_of(before, "id")).await?;
    }
    // R12: the provider's key.
    if changed(before, after, "externalKey") && after.get("externalKey").is_some_and(|v| !v.is_null()) {
        return Err(not_for_node_admin("/data/attributes/externalKey"));
    }
    if before.is_some_and(|b| changed(Some(b), after, "externalKey")) {
        return Err(not_for_node_admin("/data/attributes/externalKey"));
    }
    if let Some(before) = before
        && id_of(before, "id") == Some(node)
    {
        return Err(not_below("/data/id"));
    }
    let mut errors = Vec::new();
    if changed(before, after, "parent") {
        let in_reach = match id_of(after, "parent") {
            Some(parent) => in_subtree(tx, node, parent, false).await.map_err(db)?,
            None => false,
        };
        if !in_reach {
            errors.push(FieldError::new(
                "parent",
                ORG_NODE_NOT_IN_REACH,
                "The parent is not in this binding's reach",
            ));
            return Ok(errors);
        }
    }
    if let Some(before) = before {
        undo_check(tx, "org_node", before, after, SUSPENDED).await?;
    }
    overrides_within(tx, before, after).await?;
    Ok(errors)
}

/// `403 ORG_NODE_OVERRIDE_EXCEEDS` (kn-dev spec p9/11 R13).
pub const ORG_NODE_OVERRIDE_EXCEEDS: &str = "ORG_NODE_OVERRIDE_EXCEEDS";

/// Kn-dev spec p9/11 R13: a node admin sets an override key only to an integer or `false` no
/// higher than the cap the node has without it, and removes one only from at or above that cap.
/// So a reseller divides or lowers its customers' caps and never raises them. The node is
/// strictly below the binding (R3's check above).
async fn overrides_within(tx: &mut TenantTx<'_>, before: Option<&Record>, after: &Record) -> Result<(), WriteError> {
    const FIELD: &str = "entitlementOverrides";
    if !changed(before, after, FIELD) {
        return Ok(());
    }
    let Some(node) = before.and_then(|b| id_of(b, "id")).or_else(|| id_of(after, "id")) else {
        return Ok(());
    };
    let empty = Map::new();
    let old = before
        .and_then(|b| b.get(FIELD))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let new = after.get(FIELD).and_then(Value::as_object).unwrap_or(&empty);
    let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for key in keys {
        let (was, now) = (old.get(key), new.get(key));
        if was == now {
            continue;
        }
        let cap = core_metadata::quota::node::cap_without_override(&mut Tx::Tenant(&mut *tx), node, key).await?;
        if !core_metadata::quota::node::override_allowed(was, now, cap) {
            let mut meta = Map::new();
            if let Some(cap) = cap {
                meta.insert("limit".into(), json!(cap));
            }
            return Err(refused_at(
                ORG_NODE_OVERRIDE_EXCEEDS,
                "A node admin may only lower a node's cap: an integer or false, no higher than what the node has without it",
                &format!("/data/attributes/{FIELD}/{}", key.replace('~', "~0").replace('/', "~1")),
                meta,
            ));
        }
    }
    Ok(())
}

async fn user_rules(
    tx: &mut TenantTx<'_>,
    actor: Uuid,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    need(tx, actor, USERS).await?;
    let Some(before) = before else {
        // A create is `root-only` at the tree gate; never reached here.
        return Err(WriteError::Forbidden(
            "A node admin adds users by invitation".to_owned(),
        ));
    };
    let user = id_of(before, "id");
    if user == Some(actor) {
        return Err(own_user("/data/id"));
    }
    let node = tx.node();
    let Some(user) = user else {
        return Err(WriteError::NotFound);
    };
    // R16: a user outside the directory is not found, as on a read.
    if !in_directory(tx, node, user).await.map_err(db)? {
        return Err(WriteError::NotFound);
    }
    if !owns(tx, node, actor, user).await.map_err(db)? {
        return Err(refused_at(
            USER_NOT_OWNED,
            "The user holds an assignment outside this binding's subtree",
            "/data/id",
            Map::new(),
        ));
    }
    let mut keys: BTreeSet<&str> = after.keys().map(String::as_str).collect();
    keys.extend(before.keys().map(String::as_str));
    for key in keys {
        if MAINTAINED.contains(&key) || USER_WRITABLE.contains(&key) {
            continue;
        }
        if before.get(key) != after.get(key) {
            return Err(not_for_node_admin(&format!("/data/attributes/{key}")));
        }
    }
    let from = str_of(before, "status").unwrap_or(ACTIVE);
    let to = str_of(after, "status").unwrap_or(from);
    if from != to {
        if !matches!((from, to), (ACTIVE, INACTIVE) | (INACTIVE, ACTIVE)) {
            return Err(not_for_node_admin("/data/attributes/status"));
        }
        undo_check(tx, "platform_user", before, after, INACTIVE).await?;
    }
    Ok(Vec::new())
}

/// Who suspended a row last, per table: `suspended_by_node` or `deactivated_by_node`.
fn marker(table: &str) -> &'static str {
    match table {
        "platform_user" => "deactivated_by_node",
        _ => "suspended_by_node",
    }
}

fn marker_read(table: &str) -> &'static str {
    match table {
        "platform_user" => "SELECT deactivated_by_node FROM platform_user WHERE tenant_id = $1 AND id = $2",
        "org_node" => "SELECT suspended_by_node FROM org_node WHERE tenant_id = $1 AND id = $2",
        _ => "SELECT suspended_by_node FROM org_assignment WHERE tenant_id = $1 AND id = $2",
    }
}

fn marker_write(table: &str) -> &'static str {
    match table {
        "platform_user" => "UPDATE platform_user SET deactivated_by_node = $3 WHERE tenant_id = $1 AND id = $2",
        "org_node" => "UPDATE org_node SET suspended_by_node = $3 WHERE tenant_id = $1 AND id = $2",
        _ => "UPDATE org_assignment SET suspended_by_node = $3 WHERE tenant_id = $1 AND id = $2",
    }
}

/// A suspension (`held`: `SUSPENDED`, or a user's `INACTIVE`) is lifted only by an admin at or
/// above the node that set it: a root binding's (no marker) only by the root.
async fn undo_check(
    tx: &mut TenantTx<'_>,
    table: &str,
    before: &Record,
    after: &Record,
    held: &str,
) -> Result<(), WriteError> {
    let lifting = str_of(before, "status") == Some(held) && str_of(after, "status").is_some_and(|s| s != held);
    if !lifting {
        return Ok(());
    }
    let Some(id) = id_of(before, "id") else {
        return Ok(());
    };
    debug_assert!(!marker(table).is_empty());
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Option<Uuid>,)> = sqlx::query_as(marker_read(table))
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(db)?;
    let node = tx.node();
    let by = row.and_then(|(by,)| by);
    let ours = match by {
        Some(by) => in_subtree(tx, node, by, false).await.map_err(db)?,
        None => false,
    };
    if ours { Ok(()) } else { Err(suspended_above()) }
}

fn table_of(collection: &str) -> Option<&'static str> {
    match collection {
        USERS => Some("platform_user"),
        ORG_NODES => Some("org_node"),
        ORG_ASSIGNMENTS => Some("org_assignment"),
        _ => None,
    }
}

impl ValidatorHook for NodeAdminHooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some((tx, actor)) = node_admin_of(&context, tx) else {
                return Ok(Vec::new());
            };
            match context.collection.name() {
                ORG_ASSIGNMENTS => assignment_rules(tx, actor, before, after).await,
                ORG_NODES => node_rules(tx, actor, before, after).await,
                USERS => user_rules(tx, actor, before, after).await,
                _ => Ok(Vec::new()),
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let name = collection.name();
        match name {
            ORG_ASSIGNMENTS => StoredRead::each(&Trigger::AnyUpdate, name, &["user", "orgNode", "profile", "status"]),
            ORG_NODES => StoredRead::each(
                &Trigger::AnyUpdate,
                name,
                &["parent", "externalKey", "status", "entitlementOverrides"],
            ),
            _ => Vec::new(),
        }
    }
}

impl DeleteGuard for NodeAdminHooks {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if context.in_cascade {
                return Ok(());
            }
            let Some((tx, actor)) = node_admin_of(&context, tx) else {
                return Ok(());
            };
            let name = context.collection.name();
            need(tx, actor, name).await?;
            let node = tx.node();
            match name {
                ORG_ASSIGNMENTS => {
                    if id_of(record, "user") == Some(actor) {
                        return Err(own_user("/data/relationships/user"));
                    }
                    target_in_reach(tx, node, id_of(record, "orgNode")).await?;
                    if id_of(record, "orgNode") == Some(node) {
                        return Err(not_below("/data/relationships/orgNode"));
                    }
                    Ok(())
                }
                ORG_NODES if id_of(record, "id") == Some(node) => Err(not_below("/data/id")),
                ORG_NODES => target_in_reach(tx, node, id_of(record, "id")).await,
                _ => Err(WriteError::Forbidden("A node admin deletes no user".to_owned())),
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let name = collection.name();
        match name {
            ORG_ASSIGNMENTS => StoredRead::each(&Trigger::Delete, name, &["user", "orgNode"]),
            _ => Vec::new(),
        }
    }
}

/// Records who suspended a row (`suspended_by_node`, a user's `deactivated_by_node`): the bound
/// node below the root, none at the root; cleared when the row is live again.
impl EffectHook for NodeAdminHooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Tx::Tenant(tx) = tx else {
                return Ok(Vec::new());
            };
            let name = context.collection.name();
            let Some(table) = table_of(name) else {
                return Ok(Vec::new());
            };
            let held = if name == USERS { INACTIVE } else { SUSPENDED };
            let status = str_of(stored, "status");
            let was = previous.and_then(|p| str_of(p, "status"));
            if status == was {
                return Ok(Vec::new());
            }
            let Some(id) = id_of(stored, "id") else {
                return Ok(Vec::new());
            };
            let by = (status == Some(held) && !tx.is_root()).then(|| tx.node());
            let tenant = tx.tenant().as_uuid();
            sqlx::query(marker_write(table))
                .bind(tenant)
                .bind(id)
                .bind(by)
                .execute(tx.conn())
                .await
                .map_err(db)?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests;
