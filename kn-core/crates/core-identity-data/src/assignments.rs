//! A user's org assignments as callers read them (kn-dev spec p9/02): the bound assignment of a
//! request, a user's live assignments, the effective cutoffs. Reads only; every write is
//! core-org-tree's.
//!
//! A **live** assignment is `ACTIVE`, at a node that is not effectively suspended (kn-dev spec
//! p9/01 R14), of an `ACTIVE` user. Its **effective cutoff** is the greatest of its own
//! `access_cutoff_at` and the `access_cutoff_at` of its node and every ancestor (R34).

use kn_db::TenantTx;
use uuid::Uuid;

/// `ACTIVE`.
pub const ACTIVE: &str = "ACTIVE";

/// Which assignment a read binds to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Bound {
    /// The user's root assignment (its node is the tenant's root, whose id is the tenant's).
    #[default]
    Root,
    /// The assignment of this id, only if it is the user's.
    Assignment(Uuid),
    /// No assignment: no profile, no permission (kn-dev spec p9/02 C14).
    Unbound,
}

/// One assignment as a principal read answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assignment {
    /// The assignment.
    pub id: Uuid,
    /// Its node.
    pub org_node_id: Uuid,
    /// Its profile.
    pub profile_id: Uuid,
    /// The profile's name.
    pub profile_name: Option<String>,
    /// `ACTIVE` or `SUSPENDED`.
    pub status: String,
    /// Whether its node or an ancestor is `SUSPENDED`.
    pub effectively_suspended: bool,
    /// The effective cutoff.
    pub access_cutoff_at: Option<jiff::Timestamp>,
}

impl Assignment {
    /// `ACTIVE` at a node that is not effectively suspended (the user's status is the caller's).
    pub fn live(&self) -> bool {
        self.status == ACTIVE && !self.effectively_suspended
    }

    /// Whether it is at the tenant's root.
    pub fn is_root(&self, tenant: kn_db::TenantId) -> bool {
        self.org_node_id == tenant.as_uuid()
    }

    /// `principal.v1`'s `assignment` member.
    pub fn internal_doc(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "orgNodeId": self.org_node_id,
            "status": self.status,
            "effectivelySuspended": self.effectively_suspended,
            "accessCutoffAt": self.access_cutoff_at.map(|at| at.to_string()),
        })
    }
}

/// The effective-cutoff expression of the assignment row `a` (microseconds since the epoch).
macro_rules! cutoff {
    () => {
        "(extract(epoch FROM GREATEST(a.access_cutoff_at, \
     (SELECT max(s.access_cutoff_at) FROM org_node_closure c \
      JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
      WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id))) * 1000000)::bigint"
    };
}

/// Whether the node of the assignment row `a` or an ancestor is suspended.
macro_rules! suspended {
    () => {
        "EXISTS (SELECT 1 FROM org_node_closure c \
     JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
     WHERE c.tenant_id = a.tenant_id AND c.descendant_id = a.org_node_id AND s.status = 'SUSPENDED')"
    };
}

pub(crate) use {cutoff, suspended};

/// One assignment of `$2` in `$1`: the root (`$3` null) or the id `$3`.
const FIND: &str = concat!(
    "SELECT a.id, a.org_node_id, a.profile_id, p.name, a.status, ",
    suspended!(),
    ", ",
    cutoff!(),
    " FROM org_assignment a LEFT JOIN profile p ON p.tenant_id = a.tenant_id AND p.id = a.profile_id \
     WHERE a.tenant_id = $1 AND a.user_id = $2 \
       AND (($3::uuid IS NULL AND a.org_node_id = $1) OR a.id = $3)"
);

/// The live assignments of `$2` in `$1`, in the list's order.
const LIVE: &str = concat!(
    "SELECT a.id, a.org_node_id, n.name, n.node_type, t.display_name, a.profile_id, p.name, \
       (extract(epoch FROM a.last_used_at) * 1000000)::bigint, (extract(epoch FROM a.created_at) * 1000000)::bigint \
     FROM org_assignment a \
     JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
     JOIN org_node n ON n.tenant_id = a.tenant_id AND n.id = a.org_node_id \
     JOIN org_node_type t ON t.tenant_id = n.tenant_id AND t.name = n.node_type \
     JOIN profile p ON p.tenant_id = a.tenant_id AND p.id = a.profile_id \
     WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ACTIVE' AND u.status = 'ACTIVE' AND NOT ",
    suspended!(),
    " ORDER BY a.last_used_at DESC NULLS LAST, n.name, a.id"
);

/// [`LIVE`] of a `PENDING_ACTIVATION` user that is not a self-signup user: the assignments an
/// invitee's portal invite is offered by (kn-dev spec p9/07 R22).
const INVITEE_LIVE: &str = concat!(
    "SELECT a.id, a.org_node_id, n.name, n.node_type, t.display_name, a.profile_id, p.name, \
       (extract(epoch FROM a.last_used_at) * 1000000)::bigint, (extract(epoch FROM a.created_at) * 1000000)::bigint \
     FROM org_assignment a \
     JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
     JOIN org_node n ON n.tenant_id = a.tenant_id AND n.id = a.org_node_id \
     JOIN org_node_type t ON t.tenant_id = n.tenant_id AND t.name = n.node_type \
     JOIN profile p ON p.tenant_id = a.tenant_id AND p.id = a.profile_id \
     WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ACTIVE' \
       AND u.status = 'PENDING_ACTIVATION' AND u.signup_pending_until IS NULL AND NOT ",
    suspended!(),
    " ORDER BY a.last_used_at DESC NULLS LAST, n.name, a.id"
);

type Row = (Uuid, Uuid, Uuid, Option<String>, String, bool, Option<i64>);

fn micros(at: Option<i64>) -> Option<jiff::Timestamp> {
    at.and_then(|at| jiff::Timestamp::from_microsecond(at).ok())
}

/// `user`'s assignment `bound` names, in `tx`'s tenant: `None` for [`Bound::Unbound`], an id that
/// names no assignment of this user, or a user without a root assignment.
pub async fn find(tx: &mut TenantTx<'_>, user: Uuid, bound: Bound) -> Result<Option<Assignment>, sqlx::Error> {
    let id = match bound {
        Bound::Unbound => return Ok(None),
        Bound::Root => None,
        Bound::Assignment(id) => Some(id),
    };
    let row: Option<Row> = sqlx::query_as(FIND)
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(
        row.map(|(id, node, profile, name, status, suspended, cutoff)| Assignment {
            id,
            org_node_id: node,
            profile_id: profile,
            profile_name: name,
            status,
            effectively_suspended: suspended,
            access_cutoff_at: micros(cutoff),
        }),
    )
}

/// One live assignment as a list answers it (`user-lookup.v1`'s `assignments`, `GET /api/me/org-assignments`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The assignment.
    pub id: Uuid,
    /// Its node.
    pub org_node_id: Uuid,
    /// The node's name.
    pub org_node_name: String,
    /// The node's type name.
    pub org_node_type: String,
    /// The node type's display name.
    pub org_node_type_display_name: String,
    /// The profile.
    pub profile_id: Uuid,
    /// The profile's name.
    pub profile_name: String,
    /// When a credential bound to it was last used.
    pub last_used_at: Option<jiff::Timestamp>,
    /// When it was created.
    pub created_at: jiff::Timestamp,
}

impl Listed {
    /// `user-lookup.v1`'s member.
    pub fn lookup_doc(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "orgNodeId": self.org_node_id,
            "orgNodeName": self.org_node_name,
            "orgNodeTypeDisplayName": self.org_node_type_display_name,
            "profileId": self.profile_id,
            "profileName": self.profile_name,
            "lastUsedAt": self.last_used_at.map(|at| at.to_string()),
            "createdAt": self.created_at.to_string(),
        })
    }
}

type ListedRow = (Uuid, Uuid, String, String, String, Uuid, String, Option<i64>, i64);

/// `user`'s live assignments (the user must be `ACTIVE`), most recently used first, never used
/// last, then by node name and id.
pub async fn live_of(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<Listed>, sqlx::Error> {
    listed(tx, LIVE, user).await
}

/// The assignments that will be live once the invited `PENDING_ACTIVATION` user `user` is
/// activated (kn-dev spec p9/07 R22): [`live_of`]'s rule with the user pending instead of
/// `ACTIVE`; empty for any other user, a self-signup user included.
pub async fn invitee_live_of(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<Listed>, sqlx::Error> {
    listed(tx, INVITEE_LIVE, user).await
}

/// Someone who works in an assignment (kn-dev spec p11/06 R3, R4).
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Working {
    /// The user.
    pub user_id: Uuid,
    /// The assignment.
    pub assignment_id: Uuid,
    /// Its node.
    pub node_id: Uuid,
    /// Its profile.
    pub profile_id: Uuid,
    /// Whether a portal user.
    pub portal: bool,
}

/// The people of `$1`'s live assignments: each once, in the one they used last.
macro_rules! working {
    ($named:literal) => {
        concat!(
            "SELECT DISTINCT ON (a.user_id) a.user_id, a.id AS assignment_id, a.org_node_id AS node_id, \
               a.profile_id, u.user_type = 'PORTAL' AS portal \
             FROM org_assignment a \
             JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
             JOIN org_node n ON n.tenant_id = a.tenant_id AND n.id = a.org_node_id \
             WHERE a.tenant_id = $1 AND a.status = 'ACTIVE' AND u.status = 'ACTIVE' \
               AND u.user_type IN ('INTERNAL', 'PORTAL') AND NOT ",
            suspended!(),
            $named,
            " ORDER BY a.user_id, a.last_used_at DESC NULLS LAST, n.name, a.id LIMIT $3"
        )
    };
}

const WITH_PROFILE: &str = working!(" AND a.profile_id = $2");
const AT_NODE: &str = working!(" AND a.org_node_id = $2 AND u.user_type = 'INTERNAL'");
const AT_OR_BELOW: &str = working!(
    " AND u.user_type = 'INTERNAL' AND EXISTS (SELECT 1 FROM org_node_closure b \
       WHERE b.tenant_id = a.tenant_id AND b.ancestor_id = $2 AND b.descendant_id = a.org_node_id)"
);

/// Up to `most` of the people who work with `profile`.
pub async fn with_profile(tx: &mut TenantTx<'_>, profile: Uuid, most: i64) -> Result<Vec<Working>, sqlx::Error> {
    working(tx, WITH_PROFILE, profile, most).await
}

/// Up to `most` of the people who work at `node`, and with `below` also under it. Portal users work
/// at no node for this.
pub async fn at_node(tx: &mut TenantTx<'_>, node: Uuid, below: bool, most: i64) -> Result<Vec<Working>, sqlx::Error> {
    working(tx, if below { AT_OR_BELOW } else { AT_NODE }, node, most).await
}

async fn working(
    tx: &mut TenantTx<'_>,
    statement: &'static str,
    named: Uuid,
    most: i64,
) -> Result<Vec<Working>, sqlx::Error> {
    sqlx::query_as(statement)
        .bind(tx.tenant().as_uuid())
        .bind(named)
        .bind(most)
        .fetch_all(tx.conn())
        .await
}

async fn listed(tx: &mut TenantTx<'_>, statement: &'static str, user: Uuid) -> Result<Vec<Listed>, sqlx::Error> {
    let rows: Vec<ListedRow> = sqlx::query_as(statement)
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, node, node_name, node_type, type_name, profile, profile_name, used, created)| Listed {
                id,
                org_node_id: node,
                org_node_name: node_name,
                org_node_type: node_type,
                org_node_type_display_name: type_name,
                profile_id: profile,
                profile_name,
                last_used_at: micros(used),
                created_at: micros(Some(created)).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
            },
        )
        .collect())
}

/// The path of `node` in `tx`'s tenant, nearest first, the root (the tenant's id) last; `[root]`
/// for the root itself (kn-dev spec p9/09 R25's `orgNodePath`, for a lookup kn-identity makes in
/// its own transaction: an invitee's assignments, which core's user lookup does not answer).
pub async fn path_of(tx: &mut TenantTx<'_>, node: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    let root = tx.tenant().as_uuid();
    if node == root {
        return Ok(vec![root]);
    }
    let mut path: Vec<Uuid> = sqlx::query_scalar(
        "SELECT ancestor_id FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = $2 ORDER BY depth LIMIT 64",
    )
    .bind(root)
    .bind(node)
    .fetch_all(tx.conn())
    .await?;
    path.retain(|id| *id != root);
    path.push(root);
    Ok(path)
}

/// Sets the assignment's `last_used_at` to now; `false` when `tx`'s tenant has no such assignment.
pub async fn mark_used(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("UPDATE org_assignment SET last_used_at = now() WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// `node` and every descendant, each with its effective cutoff (`org-node-subtree.v1`); `None`
/// for a node `tx`'s tenant does not have.
pub async fn subtree(
    tx: &mut TenantTx<'_>,
    node: Uuid,
) -> Result<Option<Vec<(Uuid, Option<jiff::Timestamp>)>>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(Uuid, Option<i64>)> = sqlx::query_as(
        "SELECT d.descendant_id, (extract(epoch FROM (SELECT max(s.access_cutoff_at) FROM org_node_closure c \
            JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
            WHERE c.tenant_id = d.tenant_id AND c.descendant_id = d.descendant_id)) * 1000000)::bigint \
         FROM org_node_closure d WHERE d.tenant_id = $1 AND d.ancestor_id = $2 ORDER BY d.depth, d.descendant_id",
    )
    .bind(tenant)
    .bind(node)
    .fetch_all(tx.conn())
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(rows.into_iter().map(|(id, at)| (id, micros(at))).collect()))
}
