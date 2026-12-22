//! Who may read and write `record-entries` (kn-dev spec p8/25 §B, a security path). An entry has
//! no grants of its own: every decision is the parent record's. The write is judged here, in the
//! write's transaction, by [`judge`] (asked by [`crate::records::CedarPermission`]); the reads are
//! [`crate::read_scope`]'s record scope and the caller's own assignments.
//!
//! A user may **read** the parent when the bundle reads its collection, the row passes the
//! collection's owner rule and the node is in their read reach. They **may update** it when they
//! read it, the bundle edits it (with its owner rule) and the node is in their write reach. An
//! approval lock does not count: an entry is no field write (R10).

use core_identity_data::me::Principal;
use core_metadata::WriteError;
use core_metadata::hooks::{Access, HookContext};
use core_metadata::store::{Record, Tx};
use core_model::{Collection, TreeScope};
use kn_db::TenantTx;
use uuid::Uuid;

use crate::compiler::{Decision, Subject};

/// The collection.
pub const RECORD_ENTRIES: &str = "record-entries";
/// The collection's scope over a record (R8).
pub const PAIR: core_api::record_scope::RecordPair = core_api::record_scope::RecordPair {
    collection: "recordCollection",
    record: "record",
    whole: false,
};
/// May edit, complete and delete any entry whose record they read (R11 to R13).
pub const MANAGE_RECORD_ENTRIES: &str = "MANAGE_RECORD_ENTRIES";

/// Whether `node` is in the reach of the caller's own binding: its subtree, with `up` its
/// ancestors, and the live extra nodes of its assignment (`write`: those that grant write).
/// The transaction may be bound elsewhere (R12), so the binding's settings are not read.
const REACH: &str = "SELECT EXISTS(SELECT 1 FROM public.org_assignment a \
     JOIN public.org_node_closure c ON c.tenant_id = a.tenant_id \
     AND ((c.ancestor_id = a.org_node_id AND c.descendant_id = $3) \
       OR ($4 AND c.ancestor_id = $3 AND c.descendant_id = a.org_node_id)) \
     WHERE a.tenant_id = $1 AND a.id = $2) \
  OR EXISTS(SELECT 1 FROM public.org_node_closure c \
     JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id \
     WHERE c.tenant_id = $1 AND c.descendant_id = $3 AND x.assignment_id = $2 \
     AND (NOT $5 OR x.access = 'write') AND (x.expires_at IS NULL OR x.expires_at > now()) \
     AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s \
       ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id \
       WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED'))";

/// What the caller may do with a parent record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parent {
    pub(crate) read: bool,
    pub(crate) update: bool,
}

/// What a write of an entry asks, beside who the caller is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked {
    pub(crate) access: Access,
    /// The caller wrote the entry.
    pub(crate) author: bool,
    /// The caller is its assignee.
    pub(crate) assignee: bool,
    /// The caller holds [`MANAGE_RECORD_ENTRIES`].
    pub(crate) manage: bool,
    /// An update that changes `status` alone.
    pub(crate) status_only: bool,
}

/// The rules of R10 to R13: `Ok` when the write goes on, `NotFound` for a record the caller
/// cannot read, `Forbidden` otherwise.
pub(crate) fn allowed(asked: Asked, parent: Parent) -> Result<(), bool> {
    if !parent.read {
        return Err(true);
    }
    let author = asked.author && parent.update;
    let allowed = match asked.access {
        Access::Create => parent.update,
        Access::Update if asked.status_only => parent.update || asked.manage || asked.assignee,
        Access::Update | Access::Delete => author || asked.manage,
    };
    if allowed { Ok(()) } else { Err(false) }
}

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(serde_json::Value::as_str)
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

/// The user collection `name` of the transaction's tenant; a system collection and an unknown
/// name are `None` (R3).
pub(crate) async fn parent_collection(
    context: &HookContext<'_>,
    tx: &mut TenantTx<'_>,
    name: &str,
) -> Result<Option<Collection>, WriteError> {
    if context.registry.get(name).is_some() {
        return Ok(None);
    }
    let Some(user) = core_storage::definition::load_by_name(tx, name, false).await? else {
        return Ok(None);
    };
    user.resolve(context.registry)
        .map(Some)
        .map_err(|problems| WriteError::Internal(problems.join("; ")))
}

/// The write of an entry by `principal`, the caller: judged by its record.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn judge(
    authorization: &crate::runtime::TenantAuthorization,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    principal: &Principal,
    assignment: Option<Uuid>,
    stamp: core_model::AuthorizationVersion,
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> Result<(), WriteError> {
    let converging = || WriteError::Unavailable {
        code: "DATABASE_BUSY",
        detail: "Authorization is converging; retry shortly".into(),
        retry_after_secs: 1,
    };
    let forbidden = || WriteError::Forbidden(crate::records::forbidden_detail(verb(access), RECORD_ENTRIES));
    let Some(entry) = stored.or(body) else {
        return Err(forbidden());
    };
    let (Some(name), Some(record)) = (text(entry, "recordCollection"), id_of(entry, "record")) else {
        // A create that names no record: the field rules answer it.
        return if stored.is_none() { Ok(()) } else { Err(forbidden()) };
    };
    let Tx::Tenant(tenant_tx) = tx else {
        return Err(forbidden());
    };
    let Some(collection) = parent_collection(context, tenant_tx, name).await? else {
        return Err(WriteError::NotFound);
    };
    let tenant = principal.tenant_id;
    let subject = Subject::User(principal);
    let decide = |action| {
        authorization
            .row_decision(tenant, subject, stamp, &collection, action)
            .ok_or_else(converging)
    };
    let read = decide(crate::access::Action::Read)?;
    if matches!(read, Decision::Deny) {
        return Err(WriteError::NotFound);
    }
    let edit = decide(crate::access::Action::Edit)?;
    let Some(row) = core_metadata::store::find(tx, &collection, record, false).await? else {
        return Err(WriteError::NotFound);
    };
    let owned = |decision: &Decision| match decision {
        Decision::All(_) => true,
        Decision::Deny => false,
        Decision::Conditions(condition) => crate::records::owner_scoped(&collection, Some(&row), condition),
    };
    let Tx::Tenant(tenant_tx) = tx else {
        return Err(forbidden());
    };
    let node = id_of(&row, core_model::tree::ORG_NODE_FIELD);
    let (reads, writes) = match (collection.tree.scope, node, assignment) {
        // The root binding reaches every node.
        (_, _, None) => (true, true),
        (TreeScope::Node, Some(node), Some(assignment)) => (
            reaches(tenant_tx, assignment, node, collection.tree.up(), false).await?,
            reaches(tenant_tx, assignment, node, false, true).await?,
        ),
        // A shared or configuration collection is read at every node and written at the root.
        (_, _, Some(assignment)) => (
            true,
            reaches(tenant_tx, assignment, tenant.as_uuid(), false, true).await?,
        ),
    };
    let parent = Parent {
        read: owned(&read) && reads,
        update: owned(&read) && reads && owned(&edit) && writes,
    };
    let changed = |field: &str| match (stored, body) {
        (Some(stored), Some(body)) => body.get(field).is_some_and(|value| stored.get(field) != Some(value)),
        _ => false,
    };
    let status_only = access == Access::Update
        && changed("status")
        && body.is_some_and(|body| body.keys().all(|key| key == "status" || !changed(key)));
    let asked = Asked {
        access,
        author: stored.is_some_and(|stored| id_of(stored, "createdBy") == Some(principal.user_id)),
        assignee: stored.is_some_and(|stored| id_of(stored, "assignee") == Some(principal.user_id)),
        manage: authorization
            .with_input(tenant, |input| {
                crate::delegated::holds(input, principal, MANAGE_RECORD_ENTRIES)
            })
            .ok_or_else(converging)?,
        status_only,
    };
    match allowed(asked, parent) {
        Ok(()) => Ok(()),
        Err(true) => Err(WriteError::NotFound),
        Err(false) => Err(forbidden()),
    }
}

/// The verb of a refusal.
fn verb(access: Access) -> &'static str {
    match access {
        Access::Create => "create",
        Access::Update => "edit",
        Access::Delete => "delete",
    }
}

/// [`REACH`] for one assignment and node.
async fn reaches(
    tx: &mut TenantTx<'_>,
    assignment: Uuid,
    node: Uuid,
    up: bool,
    write: bool,
) -> Result<bool, WriteError> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(REACH)
        .bind(tenant)
        .bind(assignment)
        .bind(node)
        .bind(up)
        .bind(write)
        .fetch_one(tx.conn())
        .await
        .map_err(WriteError::Database)
}

/// The node of the entry `id` when `user` is its assignee and `assignment` does not write
/// there (R12).
pub(crate) async fn assigned_above(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    user: Uuid,
    assignment: Uuid,
) -> Result<Option<Uuid>, WriteError> {
    let tenant = tx.tenant().as_uuid();
    let node: Option<Uuid> = sqlx::query_scalar(
        "SELECT org_node_id FROM record_entry WHERE tenant_id = $1 AND id = $2 AND assignee_id = $3",
    )
    .bind(tenant)
    .bind(id)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?
    .flatten();
    let Some(node) = node else {
        return Ok(None);
    };
    Ok((!reaches(tx, assignment, node, false, true).await?).then_some(node))
}

/// The record entry `id` is about, for its read by id (R8).
pub(crate) async fn subject_of(
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    id: &str,
) -> Result<Option<(String, Uuid)>, core_api::ApiError> {
    let Ok(id) = collection.prefixes.stored_or_bare(collection.name(), id) else {
        return Ok(None);
    };
    let tenant = tx.tenant().as_uuid();
    sqlx::query_as("SELECT record_collection, record_id FROM record_entry WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| core_api::ApiError::internal(&e))
}

/// The records of the entries assigned to `caller` (R17), each once; `user`, the filter's
/// value, must name the caller.
pub(crate) async fn assigned(
    caller: &crate::records::RecordCaller,
    tx: &mut TenantTx<'_>,
    user: Uuid,
) -> Result<Vec<(String, Uuid)>, core_api::ApiError> {
    let crate::records::RecordCaller::User(principal) = caller else {
        return Err(core_api::ApiError::no_credential());
    };
    if user != principal.user_id {
        return Err(core_api::ApiError::forbidden("read", RECORD_ENTRIES));
    }
    let tenant = tx.tenant().as_uuid();
    sqlx::query_as(
        "SELECT DISTINCT record_collection, record_id FROM record_entry WHERE tenant_id = $1 AND assignee_id = $2",
    )
    .bind(tenant)
    .bind(principal.user_id)
    .fetch_all(tx.conn())
    .await
    .map_err(|e| core_api::ApiError::internal(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDITOR: Parent = Parent {
        read: true,
        update: true,
    };
    const READER: Parent = Parent {
        read: true,
        update: false,
    };

    fn asked(access: Access) -> Asked {
        Asked {
            access,
            author: false,
            assignee: false,
            manage: false,
            status_only: false,
        }
    }

    #[test]
    fn create_needs_update_of_the_record() {
        assert_eq!(allowed(asked(Access::Create), EDITOR), Ok(()));
        assert_eq!(allowed(asked(Access::Create), READER), Err(false));
        assert_eq!(allowed(asked(Access::Create), Parent::default()), Err(true));
    }

    #[test]
    fn the_author_edits_while_they_update_the_record() {
        for access in [Access::Update, Access::Delete] {
            let author = Asked {
                author: true,
                ..asked(access)
            };
            assert_eq!(allowed(author, EDITOR), Ok(()));
            assert_eq!(allowed(author, READER), Err(false));
            assert_eq!(allowed(asked(access), EDITOR), Err(false));
            let manage = Asked {
                manage: true,
                ..asked(access)
            };
            assert_eq!(allowed(manage, READER), Ok(()));
            assert_eq!(allowed(manage, Parent::default()), Err(true));
        }
    }

    #[test]
    fn an_assignee_sets_status_and_nothing_else() {
        let assignee = Asked {
            assignee: true,
            ..asked(Access::Update)
        };
        assert_eq!(allowed(assignee, READER), Err(false));
        let status = Asked {
            status_only: true,
            ..assignee
        };
        assert_eq!(allowed(status, READER), Ok(()));
        assert_eq!(allowed(status, Parent::default()), Err(true));
        let other = Asked {
            status_only: true,
            ..asked(Access::Update)
        };
        assert_eq!(allowed(other, READER), Err(false));
        assert_eq!(allowed(other, EDITOR), Ok(()));
        let delete = Asked {
            assignee: true,
            ..asked(Access::Delete)
        };
        assert_eq!(allowed(delete, EDITOR), Err(false));
    }
}
