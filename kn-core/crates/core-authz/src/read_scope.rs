//! The read scope (spec p2/03 → Access contract; a security path, rule 10): what one caller may
//! read of one collection. **This module is the only maker of a [`ReadScope`]** (D5, rule 4's
//! pattern): the list, the get, every include level, the aggregate and the realtime socket read
//! through the scope the access stage answered, so a read path cannot skip authorization, and
//! slices 14, 24 and 25 (Cedar row predicates, field security, owner scope) change
//! [`read_scope`] alone.
//!
//! [`ReadScope`]'s fields are private, so no other crate can write one out:
//!
//! ```compile_fail
//! let scope = core_query::ReadScope { rows: None, fields: None };
//! ```
//!
//! and its one constructor, `ReadScope::from_access_stage`, is called here and nowhere else
//! (`tests::only_the_access_stage_builds_a_scope` reads every crate's sources).

use core_api::{ApiError, Operation};
use core_model::Collection;
use core_query::ReadScope;
use core_query::grammar::{Condition, query_field};

use crate::records::{RecordCaller, admits, needed};

/// What the access stage answers for a read of `collection` by `caller` (Access contract,
/// item 1): `None` when denied, else the scope. It runs step 7's checks for the operation
/// `read`: the anonymous rule (no record collection admits an anonymous caller yet), the
/// permission hook (`readPermission`), and the collection's narrowing hooks (none until slices
/// 14, 24 and 25: every admitted read sees every row and every served field), [`personal_rows`]
/// and [`read_through`]. Without a bundle no collection's readability is known, so a
/// `readThrough` collection reads no row.
pub fn read_scope(caller: &RecordCaller, collection: &Collection) -> Option<ReadScope> {
    let RecordCaller::User(principal) = caller else {
        return None;
    };
    if !admits(needed(collection, Operation::Read), |name| principal.has(name)) {
        return None;
    }
    let mut rows = personal_rows(collection, Some(principal.user_id));
    // Without a binding no share is read (kn-dev spec p11/02 R8).
    if collection.sharing.is_some() {
        rows.get_or_insert_with(Vec::new).push(Condition::Nothing);
    }
    if collection.spec.read_through.is_some() {
        rows.get_or_insert_with(Vec::new).push(Condition::Nothing);
    }
    Some(ReadScope::from_access_stage(rows, None, None))
}

/// The `personal-rows` narrowing hook (spec p2/22 P1): the generic routes serve shared rows only,
/// to every caller. `/api/me/<type>` is the one way to a personal row.
///
/// With `personalRead: self` (kn-dev spec p8/27 R27) the generic reads serve exactly the caller's
/// own rows, to every caller; a caller that is no user (`None`) reads none.
fn personal_rows(collection: &Collection, user: Option<uuid::Uuid>) -> Option<Vec<Condition>> {
    let field = collection.spec.personal_field.as_deref()?;
    let field = query_field(collection, field)?;
    if collection.spec.personal_read.as_deref() == Some("self") {
        return Some(vec![match user {
            Some(user) => Condition::Compare {
                field,
                op: core_query::Operator::Eq,
                value: core_query::Typed::Uuid(user),
            },
            None => Condition::Nothing,
        }]);
    }
    Some(vec![Condition::IsNull { field, null: true }])
}

/// The `read-through` narrowing hook (spec p2/28 C13): a row of a `readThrough` collection is
/// read only when the caller may read the collection it names. `readable` is the bundle's answer;
/// none readable reads no row. A field the collection does not serve denies.
fn read_through(collection: &Collection, readable: &[uuid::Uuid]) -> Option<Condition> {
    let field = query_field(collection, collection.spec.read_through.as_deref()?)?;
    Some(if readable.is_empty() {
        Condition::Nothing
    } else {
        Condition::In {
            field,
            values: readable.iter().copied().map(core_query::Typed::Uuid).collect(),
        }
    })
}

/// `readThrough`'s collection set at a binding (kn-dev spec p9/05 R25): the bundle's readable
/// collections, less every `root` one below the root, since the binding reads none of their rows.
fn readable_through(readable: &[uuid::Uuid], root: &[uuid::Uuid], at_root: bool) -> Vec<uuid::Uuid> {
    readable
        .iter()
        .copied()
        .filter(|id| at_root || !root.contains(id))
        .collect()
}

/// The access stage's answer to `operation` on `collection` (spec p1/08 step 7): a read's
/// [`read_scope`], or for a write the permission rule, whose scope the write ignores. Denied is
/// `401` for an anonymous caller, else `403 FORBIDDEN` `Insufficient permissions for <action>
/// on <collection>` (Access contract, item 2).
pub fn access(caller: &RecordCaller, collection: &Collection, operation: Operation) -> Result<ReadScope, ApiError> {
    let denied = || match caller {
        RecordCaller::Anonymous | RecordCaller::Guest { .. } => ApiError::no_credential(),
        RecordCaller::User(_) => ApiError::forbidden(operation.action(), collection.name()),
    };
    match operation {
        Operation::Read => read_scope(caller, collection).ok_or_else(denied),
        Operation::Create | Operation::Update | Operation::Delete => match caller {
            RecordCaller::User(principal) if admits(needed(collection, operation), |name| principal.has(name)) => {
                Ok(ReadScope::from_access_stage(None, None, None))
            }
            _ => Err(denied()),
        },
    }
}

/// Kn-dev spec p9/05 A1, R2, R26: what a binding admits of `collection` before any scope is
/// made. Below the root a `root` collection is `403 ORG_NODE_NOT_ENFORCED` on every surface that
/// asks the access stage (lists, gets, includes, `_aggregate`, search, metrics, realtime), and a
/// write of a `root-write` collection is `403 ORG_NODE_READ_ONLY`. The root admits all, as
/// before (R28).
///
/// # Errors
/// The two refusals above.
pub fn tree_admission(at_root: bool, collection: &Collection, operation: Operation) -> Result<(), ApiError> {
    if at_root {
        return Ok(());
    }
    match system_tree_scope(collection) {
        core_model::TreeScope::Root => Err(ApiError::org_node_not_enforced()),
        // Kn-dev spec p11/02 R10: a row a person owns, and its shares, are written at any node; the
        // write judge refuses the rows that have no owner.
        core_model::TreeScope::RootWrite if collection.owned_below_root() => Ok(()),
        core_model::TreeScope::RootWrite if operation != Operation::Read => Err(ApiError::org_node_read_only()),
        core_model::TreeScope::Node | core_model::TreeScope::Tenant | core_model::TreeScope::RootWrite => Ok(()),
    }
}

/// A collection's tree scope as the admission below the root reads it (kn-dev spec p9/07 R33): a
/// node admin's collection placed in the tree (`org-assignments`, `core_model::tree::NODE_ADMIN_PLACED`) is
/// reached below the root only through a node admin's literal operations, which admit their
/// caller as at the root, so it is refused as a `root` one everywhere else. Every other
/// collection's is its own: kn-dev spec p9/06's placed system collections (`flow-runs`,
/// `bulk-jobs`, `approval-requests`, …) are read and written at a node within its reach.
pub fn system_tree_scope(collection: &Collection) -> core_model::TreeScope {
    match collection.tree.scope {
        scope if collection.origin != core_model::Origin::User => {
            core_model::tree::below_root_scope(collection.name(), scope)
        }
        scope => scope,
    }
}

/// Where a read is bound: the node, and whether it is the root.
#[derive(Clone, Copy, Debug)]
pub struct Bound {
    /// The bound node.
    pub node: uuid::Uuid,
    /// Whether it is the root.
    pub root: bool,
}

impl Bound {
    /// `tx`'s binding.
    pub fn of(tx: &kn_db::TenantTx<'_>) -> Self {
        Self {
            node: tx.node(),
            root: tx.is_root(),
        }
    }
}

/// Whether a delegated `principal`'s agent has its own grant of `operation` on `collection`; every
/// other caller has no such side.
fn side_grants(
    authorization: &crate::runtime::TenantAuthorization,
    tenant: kn_db::TenantId,
    principal: &core_identity_data::me::Principal,
    stamp: core_model::AuthorizationVersion,
    collection: &Collection,
    operation: Operation,
) -> bool {
    let Some(side) = crate::delegated::side(principal) else {
        return true;
    };
    let action = match operation {
        Operation::Read => crate::access::Action::Read,
        Operation::Create => crate::access::Action::Create,
        Operation::Update => crate::access::Action::Edit,
        Operation::Delete => crate::access::Action::Delete,
    };
    authorization
        .row_decision(tenant, crate::compiler::Subject::User(&side), stamp, collection, action)
        .is_some_and(|decision| !matches!(decision, crate::compiler::Decision::Deny))
}

/// Cedar access stage for the explicitly wired production authorization bundle. The same
/// partial constant read decision covers list/get/includes/aggregates/history/realtime.
/// `at` is the binding: below the root a `readThrough` row of a `root` collection is not read
/// (kn-dev spec p9/05 R25), and its node is what an org node share names (kn-dev spec p11/02 R8).
pub fn cedar_access(
    authorization: &crate::runtime::TenantAuthorization,
    caller: &RecordCaller,
    collection: &Collection,
    operation: Operation,
    at: Bound,
) -> Result<ReadScope, ApiError> {
    let (tenant, subject) = subject(caller)?;
    let denied = || match subject {
        crate::compiler::Subject::User(_) => ApiError::forbidden(operation.action(), collection.name()),
        crate::compiler::Subject::Guest => ApiError::no_credential(),
    };
    let stamp = collection.authorization_version.ok_or_else(denied)?;
    // Kn-dev spec p8/25 R8, R10: no caller reads the entries as a list of their own (the record
    // scope and the assignee's read follow this refusal), and a signed-in user's write goes to
    // the decision about its record (`record_entries::judge`).
    if collection.name() == crate::record_entries::RECORD_ENTRIES {
        return match (operation, subject) {
            (Operation::Read, _) | (_, crate::compiler::Subject::Guest) => Err(denied()),
            (_, crate::compiler::Subject::User(principal)) if principal.has("API_ACCESS") => {
                // A delegated write also needs the agent's own grant of the action (R16).
                if !side_grants(authorization, tenant, principal, stamp, collection, operation) {
                    return Err(denied());
                }
                Ok(entries_all(collection, Some(stamp)))
            }
            _ => Err(denied()),
        };
    }
    // Kn-dev spec p11/02 R10: whose row it is decides, in the write (`sharing::judge`).
    if operation.is_write() && collection.owned_below_root() {
        return match subject {
            crate::compiler::Subject::User(principal)
                if principal.has("API_ACCESS")
                    && side_grants(authorization, tenant, principal, stamp, collection, operation) =>
            {
                // A write checks the locked row against its scope, so this one holds every row.
                Ok(ReadScope::from_access_stage(
                    None,
                    Some(crate::field_access::FieldAccess::default().readable(collection)),
                    Some(stamp),
                ))
            }
            _ => Err(denied()),
        };
    }
    let action = match operation {
        Operation::Read => crate::access::Action::Read,
        Operation::Create => crate::access::Action::Create,
        Operation::Update => crate::access::Action::Edit,
        Operation::Delete => crate::access::Action::Delete,
    };
    let decided = authorization
        .subject_decision(tenant, subject, stamp, collection, action)
        .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"))?;
    if !decided.allowed {
        // R27: a pending assignment lets its approver read the proposal and its model
        // provenance. The model's rendered input and other call rows remain withheld.
        if matches!(operation, Operation::Read)
            && collection.name() == "llm-calls"
            && let crate::compiler::Subject::User(principal) = subject
            && principal.has("API_ACCESS")
        {
            return Ok(ReadScope::from_access_stage(
                Some(vec![Condition::PendingApprover {
                    tenant: tenant.as_uuid(),
                    collection: collection.name().to_owned(),
                    approver: principal.user_id,
                    pending: None,
                }]),
                Some(
                    ["output", "promptVersion", "model"]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                ),
                Some(stamp),
            ));
        }
        // Kn-dev spec p8/19 R5: a signed-in user's launch reaches the member launch, which
        // `records::CedarPermission` judges in the write (`flow_launch::decide`). A write's scope
        // is not read; this one reads no row.
        if matches!(operation, Operation::Create)
            && matches!(subject, crate::compiler::Subject::User(_))
            && collection.name() == crate::flow_launch::FLOW_RUNS
        {
            return Ok(ReadScope::from_access_stage(
                Some(vec![Condition::Nothing]),
                Some(decided.access.readable(collection)),
                Some(stamp),
            ));
        }
        return Err(denied());
    }
    // Kn-dev spec p3/12 C5 (amends p3/11 C13): a guest is never among those involved, so its one
    // way in would be the record path, which no guest takes: `403` on every path of both.
    if decided.approvals.is_some() && matches!(subject, crate::compiler::Subject::Guest) {
        return Err(ApiError::forbidden(operation.action(), collection.name()));
    }
    let personal = matches!(operation, Operation::Read)
        .then(|| {
            personal_rows(
                collection,
                match subject {
                    crate::compiler::Subject::User(principal) => Some(principal.user_id),
                    crate::compiler::Subject::Guest => None,
                },
            )
        })
        .flatten();
    let mut rows = match (personal, removed_rows(collection, &decided.removed_rows)) {
        (Some(mut personal), Some(removed)) => {
            personal.extend(removed);
            Some(personal)
        }
        (personal, removed) => personal.or(removed),
    };
    // Kn-dev spec p11/02 R8, R9: an owned row is its owner's and that of whoever a share names.
    if matches!(operation, Operation::Read) && collection.sharing.is_some() {
        let crate::compiler::Subject::User(principal) = subject else {
            return Err(denied());
        };
        rows.get_or_insert_with(Vec::new)
            .push(crate::sharing::rows(collection, principal, tenant.as_uuid(), at.node).unwrap_or(Condition::Nothing));
    }
    if let Some(condition) = decided.decision.condition() {
        let owner = owner_condition(collection, condition).ok_or_else(denied)?;
        // Kn-dev spec p3/11 C14: a read admits a record its caller is a pending approver of.
        let row = match (operation, subject) {
            (Operation::Read, crate::compiler::Subject::User(principal)) => {
                crate::approvals::pending_approver(collection, tenant.as_uuid(), principal.user_id, owner)
            }
            _ => owner,
        };
        rows.get_or_insert_with(Vec::new).push(row);
    }
    // Kn-dev spec p3/11 C13: an approval row is read by those involved and its record's readers;
    // a write reaches no other row either, so an outsider's write is `404`.
    if let (Some(reach), crate::compiler::Subject::User(principal)) = (&decided.approvals, subject)
        && let Some(condition) = crate::approvals::participants(collection, tenant.as_uuid(), principal.user_id, reach)
    {
        rows.get_or_insert_with(Vec::new).push(condition);
    }
    if matches!(operation, Operation::Read) && collection.spec.read_through.is_some() {
        let readable = readable_through(
            decided.readable_collections.as_deref().unwrap_or_default(),
            &decided.root_collections,
            at.root,
        );
        rows.get_or_insert_with(Vec::new)
            .push(read_through(collection, &readable).ok_or_else(denied)?);
    }
    let scope = ReadScope::from_access_stage(rows, Some(decided.access.readable(collection)), Some(stamp))
        .with_identities(decided.readable_identities, decided.governance);
    // Kn-dev spec p11/02 R25: what a list leaves out of a shared row says more than its reader may
    // know, so no filter, sort, group or fieldset names it, and the collection's extension decides
    // who gets it.
    let withheld = collection.sharing.as_ref().map_or(&[][..], |_| collection.list_omit());
    Ok(withheld
        .iter()
        .fold(scope, |scope, field| scope.with_reduced(field, &[])))
}

/// **The record scope of flow runs** (kn-dev spec p3/12 C6): what a signed-in reader of one
/// record, whom the access stage refused the run list, reads of that record's runs: the rows and
/// the projection of [`crate::run_scope`], stamped with the run collection's bundle. The record
/// path ran the record's read gate as the caller first (`through.record`); without a readable
/// record the scope reads no row. A guest or an anonymous caller is refused as the list was.
///
/// # Errors
/// The list's refusal for a caller who is no signed-in user; `500` on a database error.
pub async fn run_record_scope(
    caller: &RecordCaller,
    tx: &mut kn_db::TenantTx<'_>,
    runs: &Collection,
    through: &core_api::record_scope::Through<'_>,
) -> Result<ReadScope, ApiError> {
    let denied = || ApiError::forbidden(Operation::Read.action(), runs.name());
    match caller {
        RecordCaller::User(_) => {}
        RecordCaller::Guest { .. } | RecordCaller::Anonymous => return Err(ApiError::no_credential()),
    }
    if runs.name() != crate::run_scope::FLOW_RUNS {
        return Err(denied());
    }
    let rows = match &through.record {
        None => vec![Condition::Nothing],
        Some(record) => {
            let pinned = crate::run_scope::pinned(tx, record.collection.name(), record.id)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let excluded: Vec<_> = pinned
                .into_iter()
                .filter(|pinned| crate::run_scope::reveals(pinned, record.collection, record.scope))
                .collect();
            crate::run_scope::rows(runs, record.collection.name(), record.id, &excluded).ok_or_else(denied)?
        }
    };
    let (reduced, members) = crate::run_scope::TRIGGER;
    Ok(
        ReadScope::from_access_stage(Some(rows), Some(crate::run_scope::fields()), runs.authorization_version)
            .with_reduced(reduced, &members),
    )
}

/// **The record scope of `record-transitions`** (kn-dev spec p10/01 R28): the rows about the one
/// record the caller's read gate admitted (`through.record`), or about a whole collection they read
/// whole; no readable record reads no row.
///
/// # Errors
/// As [`crate::transition_scope::record_rows`].
pub fn transition_record_scope(
    caller: &RecordCaller,
    transitions: &Collection,
    through: &core_api::record_scope::Through<'_>,
) -> Result<ReadScope, ApiError> {
    let rows = crate::transition_scope::record_rows(caller, transitions, through)?;
    Ok(ReadScope::from_access_stage(
        Some(rows),
        None,
        transitions.authorization_version,
    ))
}

/// **A launcher's own runs** (kn-dev spec p8/19 R18, R19): what a signed-in user whom the access
/// stage refused the read of `flow-runs` reads of one run by id and of their launch's answer: the
/// runs whose `actor` is the caller, `actorSource` `CALLER`, not `test` and with no `parentRun`,
/// projected as p3/12 C6's record scope projects a run. A delegated request reads them only when
/// its delegation side holds `MANAGE_WORKFLOWS` (R8). `None` for every other caller or collection:
/// the refusal stands. Never a list's scope (core-api asks only for one record by id).
///
/// # Errors
/// `503` while the bundle converges.
pub fn own_run_scope(
    authorization: &crate::runtime::TenantAuthorization,
    caller: &RecordCaller,
    runs: &Collection,
) -> Result<Option<ReadScope>, ApiError> {
    let RecordCaller::User(principal) = caller else {
        return Ok(None);
    };
    if runs.name() != crate::run_scope::FLOW_RUNS {
        return Ok(None);
    }
    let reach = authorization
        .with_input(principal.tenant_id, |input| crate::flow_launch::reach(input, principal))
        .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"))?;
    if reach == crate::flow_launch::Reach::Nothing {
        return Ok(None);
    }
    let Some(rows) = crate::run_scope::own_rows(runs, principal.user_id) else {
        return Ok(None);
    };
    let (reduced, members) = crate::run_scope::TRIGGER;
    Ok(Some(
        ReadScope::from_access_stage(Some(rows), Some(crate::run_scope::fields()), runs.authorization_version)
            .with_reduced(reduced, &members),
    ))
}

/// Every row and served field of `record-entries`: a write's scope, whose decision the write
/// hook makes, and the answer of a write it admitted.
pub(crate) fn entries_all(collection: &Collection, stamp: Option<core_model::AuthorizationVersion>) -> ReadScope {
    ReadScope::from_access_stage(
        None,
        Some(crate::field_access::FieldAccess::default().readable(collection)),
        stamp,
    )
}

/// **The record scope of `record-entries`** (kn-dev spec p8/25 R8): the entries of the one user
/// collection's record the caller's read gate admitted, or none.
///
/// # Errors
/// `401` for a caller with no user.
pub fn entries_record_scope(
    caller: &RecordCaller,
    entries: &Collection,
    through: &core_api::record_scope::Through<'_>,
) -> Result<ReadScope, ApiError> {
    if !matches!(caller, RecordCaller::User(_)) {
        return Err(ApiError::no_credential());
    }
    let rows = through
        .record
        .as_ref()
        .filter(|record| record.collection.origin == core_model::Origin::User)
        .and_then(|record| {
            Some(vec![
                eq(
                    entries,
                    "recordCollection",
                    core_query::Typed::Text(record.collection.name().to_owned()),
                )?,
                eq(entries, "record", core_query::Typed::Uuid(record.id))?,
            ])
        })
        .unwrap_or_else(|| vec![Condition::Nothing]);
    Ok(ReadScope::from_access_stage(
        Some(rows),
        Some(crate::field_access::FieldAccess::default().readable(entries)),
        entries.authorization_version,
    ))
}

/// **The caller's own assignments** (kn-dev spec p8/25 R17): the entries assigned to them on the
/// records of `readable`, which the route read through the access stage as the caller.
///
/// # Errors
/// `401` for a caller with no user.
pub fn entries_assigned_scope(
    caller: &RecordCaller,
    entries: &Collection,
    readable: &[uuid::Uuid],
) -> Result<ReadScope, ApiError> {
    let RecordCaller::User(principal) = caller else {
        return Err(ApiError::no_credential());
    };
    let mine = eq(entries, "assignee", core_query::Typed::Uuid(principal.user_id));
    let records = core_query::grammar::query_field(entries, "record").map(|field| Condition::In {
        field,
        values: readable.iter().map(|id| core_query::Typed::Uuid(*id)).collect(),
    });
    let rows = match (mine, records) {
        (Some(mine), Some(records)) if !readable.is_empty() => vec![mine, records],
        _ => vec![Condition::Nothing],
    };
    Ok(ReadScope::from_access_stage(
        Some(rows),
        Some(crate::field_access::FieldAccess::default().readable(entries)),
        entries.authorization_version,
    ))
}

fn eq(collection: &Collection, name: &str, value: core_query::Typed) -> Option<Condition> {
    Some(Condition::Compare {
        field: core_query::grammar::query_field(collection, name)?,
        op: core_query::Operator::Eq,
        value,
    })
}

/// The Cedar subject of `caller`. No subject is the `401` of a request with no credential.
fn subject(caller: &RecordCaller) -> Result<(kn_db::TenantId, crate::compiler::Subject<'_>), ApiError> {
    match caller {
        RecordCaller::User(principal) => Ok((principal.tenant_id, crate::compiler::Subject::User(principal))),
        RecordCaller::Guest { tenant } => Ok((*tenant, crate::compiler::Subject::Guest)),
        RecordCaller::Anonymous => Err(ApiError::no_credential()),
    }
}

/// A narrowed action's row condition (spec p2/25 → Owner template), built from the snapshot's typed
/// rule, never from a residual. `None` for an owner field the collection does not serve, which the
/// caller denies.
pub(crate) fn owner_condition(
    collection: &Collection,
    condition: &crate::compiler::OwnerCondition,
) -> Option<core_query::Condition> {
    let field = owner_query_field(collection, &condition.field)?;
    let mine = core_query::Condition::Compare {
        field: field.clone(),
        op: core_query::Operator::Eq,
        value: core_query::Typed::Uuid(condition.owner),
    };
    // Kn-dev spec p4/13 C1: a row with no owner is readable by every reader of the collection.
    Some(if condition.ownerless {
        core_query::Condition::Any(vec![mine, core_query::Condition::IsNull { field, null: true }])
    } else {
        mine
    })
}

/// The owner field, whatever the caller may see of it (spec p2/25 A2).
fn owner_query_field(collection: &Collection, name: &str) -> Option<core_query::grammar::QueryField> {
    core_query::grammar::query_field(collection, name)
}

/// The row predicate of D3 (spec p2/24 §6): `id` not one of the `fields` rows the bundle removed
/// from this caller's reads. `None`, every row, when nothing was removed.
fn removed_rows(collection: &Collection, removed: &[uuid::Uuid]) -> Option<Vec<core_query::Condition>> {
    let field = core_query::grammar::query_field(collection, "id")?;
    (!removed.is_empty()).then(|| {
        removed
            .iter()
            .map(|id| core_query::Condition::Compare {
                field: field.clone(),
                op: core_query::Operator::Neq,
                value: core_query::Typed::Uuid(*id),
            })
            .collect()
    })
}

/// The write admissions of `collection` for `caller`, from the bundle its stamp names (spec
/// p2/24 → Where admission runs).
pub fn cedar_admissions(
    authorization: &crate::runtime::TenantAuthorization,
    caller: &RecordCaller,
    collection: &Collection,
    operation: Operation,
) -> Result<core_metadata::Admissions, ApiError> {
    let (tenant, subject) = subject(caller)?;
    let stamp = collection
        .authorization_version
        .ok_or_else(|| ApiError::forbidden(operation.action(), collection.name()))?;
    authorization
        .subject_admissions(tenant, subject, stamp, collection)
        .ok_or_else(|| ApiError::busy("authorization snapshot unavailable"))
}

/// `scope` narrowed to the reach of `tx`'s binding (kn-dev spec p9/03 R20): on a `node` user
/// collection below the root, the array of at most `max` node ids or the closure subquery; at
/// the root, on a `tenant` collection and on a system collection, `scope` as it is.
pub async fn with_reach(
    tx: &mut kn_db::TenantTx<'_>,
    collection: &Collection,
    scope: ReadScope,
    max: u64,
) -> Result<ReadScope, ApiError> {
    if !reaches(tx.is_root(), collection) {
        return Ok(scope);
    }
    let tenant = tx.tenant().as_uuid();
    let reach = core_org_tree::reach(tx, collection.tree.up(), max)
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
    Ok(narrowed(scope, reach, tenant))
}

/// Whether a read of `collection` is narrowed to a reach (kn-dev spec p9/03 R20): below the root,
/// on a user collection with `treeScope: node`. A `tenant` collection is read by every binding,
/// and a system collection is refused below the root before it is read (R36).
fn reaches(at_root: bool, collection: &Collection) -> bool {
    !at_root && collection.origin == core_model::Origin::User && collection.tree.scope == core_model::TreeScope::Node
}

/// `scope` narrowed for a node admin (kn-dev spec p9/07): below the root, on the org tree's system
/// collections the tree gate opened ([`crate::node_admin::admits`]), the bound profile needs the
/// slice's permission (R1: `MANAGE_USERS` for users and assignments, `MANAGE_ORG_TREE` for nodes
/// and their types, or `VIEW_SETUP` to read nodes), and the rows are the reach: the bound node
/// and below for nodes (R10), the assignments below plus the caller's own (R14), the users with
/// an assignment in reach and only the directory's members (R16, R17). At the root, and on every
/// other collection, `scope` as it is.
pub fn node_admin(
    at: Option<(uuid::Uuid, uuid::Uuid)>,
    caller: &RecordCaller,
    collection: &Collection,
    operation: Operation,
    scope: ReadScope,
) -> Result<ReadScope, ApiError> {
    use crate::node_admin::{DIRECTORY_FIELDS, ORG_ASSIGNMENTS, ORG_NODES, USERS};
    let Some((tenant, node)) = at else {
        return Ok(scope);
    };
    let name = collection.name();
    if crate::node_admin::needed(name, operation.is_write()).is_none() {
        return Ok(scope);
    }
    let RecordCaller::User(principal) = caller else {
        return Err(ApiError::forbidden(operation.action(), name));
    };
    if !crate::node_admin::holds(name, operation.is_write(), |p| principal.has(p)) {
        return Err(ApiError::forbidden(operation.action(), name));
    }
    Ok(match name {
        ORG_NODES => scope.with_condition(Condition::Subtree { tenant, node }),
        USERS => scope
            .with_condition(Condition::Directory { tenant, node })
            .restrict_fields(crate::node_admin::member_fields(USERS).unwrap_or(&DIRECTORY_FIELDS)),
        ORG_ASSIGNMENTS => scope.with_condition(Condition::Any(vec![
            Condition::Reach(core_query::Reach::Subtree {
                tenant,
                node,
                up: false,
                assignment: None,
            }),
            Condition::Column {
                column: "user_id".to_owned(),
                id: principal.user_id,
            },
        ])),
        _ => scope,
    })
}

/// `scope` with `reach`'s row condition `AND`ed to its own (R20): the array of ids, or the
/// closure subquery of the bound node in `tenant`; the root's `All` adds none.
fn narrowed(scope: ReadScope, reach: core_org_tree::Reach, tenant: uuid::Uuid) -> ReadScope {
    match reach {
        core_org_tree::Reach::All => scope,
        core_org_tree::Reach::Nodes(ids) => scope.with_reach(core_query::Reach::Nodes(ids.into())),
        core_org_tree::Reach::Subtree { node, up, assignment } => scope.with_reach(core_query::Reach::Subtree {
            tenant,
            node,
            up,
            assignment,
        }),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use axum::http::StatusCode;
    use core_identity_data::me::Principal;
    use core_model::CollectionSpec;
    use uuid::Uuid;

    use super::*;

    fn principal(permissions: &[&str]) -> RecordCaller {
        RecordCaller::User(Box::new(Principal {
            tenant_id: kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap(),
            user_id: Uuid::nil(),
            email: Some("member@example.test".into()),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            retired_at: None,
            email_verified_at: None,
            profile_id: None,
            profile_name: None,
            display_name: "Member".into(),
            system_permissions: permissions
                .iter()
                .map(|p| ((*p).to_owned(), true))
                .collect::<BTreeMap<_, _>>(),
            platform_admin: false,
            delegation: None,
            read_only_system: std::collections::BTreeSet::new(),
            read_intent: false,
            staff: None,
            credential: None,
            assignment: None,
        }))
    }

    fn collection(read: Option<&[&str]>) -> Collection {
        use core_model::package::{CORE_FILES, CORE_VERSION};
        let files: Vec<(&str, &str)> = CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        let mut collection = registry.get("users").expect("users").clone();
        collection.spec = CollectionSpec {
            read_permission: read.map(|names| names.iter().map(|n| (*n).to_owned()).collect()),
            ..collection.spec
        };
        collection
    }

    /// Access contract, item 2: denied is `401` for an anonymous caller, else `403 FORBIDDEN`;
    /// admitted is every row and every served field until slices 14, 24 and 25.
    #[test]
    fn denied_maps_to_401_or_403() {
        let guarded = collection(Some(&["VIEW_ALL_DATA"]));
        let anonymous = access(&RecordCaller::Anonymous, &guarded, Operation::Read).unwrap_err();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        let member = access(&principal(&[]), &guarded, Operation::Read).unwrap_err();
        assert_eq!(member.status(), StatusCode::FORBIDDEN);
        assert_eq!(member.code(), "FORBIDDEN");
        assert!(read_scope(&principal(&[]), &guarded).is_none());
        let admin = read_scope(&principal(&["VIEW_ALL_DATA"]), &guarded).unwrap();
        assert!(admin.is_all() && admin.fields().is_none());
        let open = collection(None);
        assert!(read_scope(&principal(&[]), &open).is_some());
        assert!(read_scope(&RecordCaller::Anonymous, &open).is_none());
    }

    /// Kn-dev spec p8/27 R27: `personalRead: self` serves the caller's own rows to every caller;
    /// no user reads none; without it `recipient IS NULL` stays.
    #[test]
    fn personal_read_self_is_the_caller_only() {
        let mut inbox = collection(None);
        inbox.spec.personal_field = Some("createdBy".into());
        let shared = personal_rows(&inbox, Some(Uuid::nil())).unwrap();
        assert!(matches!(shared.as_slice(), [Condition::IsNull { null: true, .. }]));
        inbox.spec.personal_read = Some("self".into());
        let user = Uuid::now_v7();
        match personal_rows(&inbox, Some(user)).unwrap().as_slice() {
            [
                Condition::Compare {
                    op: core_query::Operator::Eq,
                    value,
                    ..
                },
            ] => {
                assert_eq!(*value, core_query::Typed::Uuid(user));
            }
            other => panic!("not the caller's rows: {other:?}"),
        }
        assert_eq!(personal_rows(&inbox, None).unwrap(), vec![Condition::Nothing]);
        // A caller with VIEW_ALL_DATA gets the same condition.
        let scope = read_scope(&principal(&["VIEW_ALL_DATA", "MODIFY_ALL_DATA"]), &inbox).unwrap();
        assert!(!scope.is_all());
    }

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// D5: `ReadScope::from_access_stage` is called only by this module (and defined in
    /// core-query's `scope`): every other read path gets its scope from the access stage.
    #[test]
    fn only_the_access_stage_builds_a_scope() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&crates).unwrap() {
            let src = entry.unwrap().path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        assert!(files.len() > 50, "the crates' sources were found");
        let allowed = ["core-authz/src/read_scope.rs", "core-query/src/scope.rs"];
        let callers: Vec<String> = files
            .iter()
            .filter(|path| !allowed.iter().any(|a| path.ends_with(a)))
            .filter(|path| {
                std::fs::read_to_string(path)
                    .unwrap()
                    .contains(concat!("ReadScope::from_access", "_stage("))
            })
            .map(|path| path.display().to_string())
            .collect();
        assert!(
            callers.is_empty(),
            "a ReadScope made outside the access stage: {callers:?}"
        );
    }

    /// `users` as a user collection with tree settings `tree` (kn-dev spec p9/03 R13).
    fn user_collection(tree: core_model::Tree) -> Collection {
        let mut collection = collection(None);
        collection.origin = core_model::Origin::User;
        collection.tree = tree;
        collection
    }

    fn reach_conditions(scope: &ReadScope) -> Vec<&core_query::Reach> {
        scope
            .conditions()
            .iter()
            .filter_map(|c| match c {
                Condition::Reach(reach) => Some(reach),
                _ => None,
            })
            .collect()
    }

    /// Kn-dev spec p9/03 R20: a reach is one more row condition beside the owner scope's, so the
    /// read is their intersection (`AND`), never a union, and the owner condition is kept as it
    /// was.
    #[test]
    fn reach_is_intersected_with_owner_scope() {
        let collection = user_collection(core_model::Tree::default());
        let owner = Uuid::now_v7();
        let rule = crate::compiler::OwnerCondition {
            field: "createdBy".into(),
            owner,
            ownerless: false,
        };
        let mine = owner_condition(&collection, &rule).expect("users serves createdBy");
        let scope = ReadScope::from_access_stage(Some(vec![mine.clone()]), None, None);
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let read = narrowed(scope.clone(), core_org_tree::Reach::Nodes(vec![a, b]), Uuid::now_v7());
        assert!(!read.is_all());
        assert_eq!(read.conditions().len(), 2, "both conditions hold: {read:?}");
        assert_eq!(read.conditions()[0], mine, "the owner condition is unchanged");
        assert_eq!(reach_conditions(&read), [&core_query::Reach::Nodes(vec![a, b].into())]);
        // Everything else the access stage answered is unchanged.
        assert_eq!(read.fields(), scope.fields());
        assert_eq!(read.stamp(), scope.stamp());
        // An admitted scope with no condition gets the reach alone.
        let open = narrowed_open(core_org_tree::Reach::Nodes(vec![a]));
        assert_eq!(open.conditions().len(), 1);
    }

    /// Kn-dev spec p9/05 R19: the access stage puts a reach only as a top-level conjunct, so a
    /// subscription can take it out and keep the other conditions' meaning; one nested in an
    /// `Any` is not top level.
    #[test]
    fn reach_is_a_top_level_conjunct() {
        let collection = user_collection(core_model::Tree::default());
        let rule = crate::compiler::OwnerCondition {
            field: "createdBy".into(),
            owner: Uuid::now_v7(),
            ownerless: false,
        };
        let mine = owner_condition(&collection, &rule).expect("users serves createdBy");
        for reach in [
            core_org_tree::Reach::Nodes(vec![Uuid::now_v7()]),
            core_org_tree::Reach::Subtree {
                node: Uuid::now_v7(),
                up: true,
                assignment: None,
            },
        ] {
            let scope = narrowed(
                ReadScope::from_access_stage(Some(vec![mine.clone()]), None, None),
                reach,
                Uuid::now_v7(),
            );
            assert!(scope.reach_is_top_level(), "{scope:?}");
        }
        let nested = ReadScope::from_access_stage(
            Some(vec![Condition::Any(vec![
                mine,
                Condition::Reach(core_query::Reach::Nodes(vec![Uuid::now_v7()].into())),
            ])]),
            None,
            None,
        );
        assert!(!nested.reach_is_top_level());
    }

    /// Kn-dev spec p9/05 R19 (reviewer bot B1): a subscription keeps the scope without its reach,
    /// so the node-id array the subscribe read is dropped and no event is decided against it;
    /// every other condition, the fields and the stamp are kept. A scope with no reach (the root,
    /// a `tenant` collection) has nothing to take out.
    #[test]
    fn subscription_scope_holds_no_reach() {
        let collection = user_collection(core_model::Tree::default());
        let rule = crate::compiler::OwnerCondition {
            field: "createdBy".into(),
            owner: Uuid::now_v7(),
            ownerless: false,
        };
        let mine = owner_condition(&collection, &rule).expect("users serves createdBy");
        let scope = ReadScope::from_access_stage(Some(vec![mine.clone()]), None, None);
        let read = narrowed(
            scope.clone(),
            core_org_tree::Reach::Nodes(vec![Uuid::now_v7()]),
            Uuid::now_v7(),
        );
        let held = read.without_reach().expect("a reach to take out");
        assert_eq!(held.conditions(), [mine], "only the owner condition is held");
        assert!(reach_conditions(&held).is_empty());
        assert_eq!(held.fields(), read.fields());
        assert_eq!(held.stamp(), read.stamp());
        assert!(scope.without_reach().is_none(), "no reach, nothing held apart");
        let open = narrowed_open(core_org_tree::Reach::Subtree {
            node: Uuid::now_v7(),
            up: false,
            assignment: None,
        });
        let held = open.without_reach().expect("a reach to take out");
        assert!(held.conditions().is_empty());
        assert!(!held.is_all(), "a held scope that had a reach is never all-row");
    }

    /// Kn-dev spec p9/05 R25: below the root `readThrough` reads no row of a `root` collection,
    /// whatever the bundle says the profile reads; the root's set is the bundle's (R28).
    #[test]
    fn read_through_drops_root_collections_off_root() {
        let (user, root, root_write) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let readable = [user, root, root_write];
        assert_eq!(readable_through(&readable, &[root], false), [user, root_write]);
        assert_eq!(readable_through(&readable, &[root], true), readable);
        assert!(readable_through(&[root], &[root], false).is_empty());
    }

    /// Kn-dev spec p9/05 A1, R26: the binding's admission. Below the root a `root` collection is
    /// `403 ORG_NODE_NOT_ENFORCED` for every operation, a `root-write` one is read and its writes
    /// are `403 ORG_NODE_READ_ONLY`, and `node` and `tenant` collections pass to the grants. The
    /// root admits every one.
    #[test]
    fn tree_admission_below_the_root() {
        let operations = [Operation::Read, Operation::Create, Operation::Update, Operation::Delete];
        let code = |at_root: bool, tree: core_model::Tree, operation: Operation| {
            tree_admission(at_root, &user_collection(tree), operation)
                .err()
                .map(|refused| refused.code().to_owned())
        };
        let tenant = core_model::Tree {
            scope: core_model::TreeScope::Tenant,
            ..core_model::Tree::default()
        };
        for operation in operations {
            assert_eq!(
                code(false, core_model::Tree::ROOT, operation).as_deref(),
                Some("ORG_NODE_NOT_ENFORCED")
            );
            let write = (operation != Operation::Read).then_some("ORG_NODE_READ_ONLY");
            assert_eq!(code(false, core_model::Tree::ROOT_WRITE, operation).as_deref(), write);
            assert_eq!(code(false, core_model::Tree::default(), operation), None);
            assert_eq!(code(false, tenant, operation), None);
            for tree in [
                core_model::Tree::ROOT,
                core_model::Tree::ROOT_WRITE,
                core_model::Tree::default(),
                tenant,
            ] {
                assert_eq!(code(true, tree, operation), None, "the root admits {tree:?}");
            }
        }
    }

    /// Kn-dev spec p9/07 R33 with p9/05 A1: a system collection placed in the tree
    /// (`org-assignments`) is refused below the root like a `root` one; only a node admin's
    /// literal operation, which the access stage admits as at the root, reaches it.
    #[test]
    fn a_placed_system_collection_is_refused_below_the_root() {
        let mut placed = collection(None);
        placed.spec.name = "org-assignments".to_owned();
        placed.origin = core_model::Origin::Package;
        placed.tree = core_model::Tree::default();
        assert_eq!(placed.tree.scope, core_model::TreeScope::Node);
        for operation in [Operation::Read, Operation::Create, Operation::Update, Operation::Delete] {
            assert_eq!(
                tree_admission(false, &placed, operation)
                    .err()
                    .map(|e| e.code().to_owned()),
                Some("ORG_NODE_NOT_ENFORCED".to_owned()),
            );
            assert!(tree_admission(true, &placed, operation).is_ok());
        }
        assert_eq!(
            system_tree_scope(&user_collection(core_model::Tree::default())),
            core_model::TreeScope::Node
        );
    }

    /// Kn-dev spec p9/06 R1, R30: a placed system collection that is not a node admin's
    /// (`bulk-jobs`) keeps `node` below the root, so its operations reach the grants.
    #[test]
    fn a_placed_work_collection_passes_below_the_root() {
        let mut placed = collection(None);
        placed.spec.name = "bulk-jobs".to_owned();
        placed.origin = core_model::Origin::Package;
        placed.tree = core_model::Tree::default();
        assert_eq!(placed.name(), "bulk-jobs");
        assert_eq!(system_tree_scope(&placed), core_model::TreeScope::Node);
        for operation in [Operation::Read, Operation::Create, Operation::Update, Operation::Delete] {
            assert!(tree_admission(false, &placed, operation).is_ok());
        }
    }

    fn narrowed_open(reach: core_org_tree::Reach) -> ReadScope {
        narrowed(ReadScope::from_access_stage(None, None, None), reach, Uuid::now_v7())
    }

    /// Kn-dev spec p9/03 R20, C6: at most K (`org-tree.reach-array-max`) nodes are an array of
    /// ids; one more is the closure subquery of the bound node, in the caller's tenant, with
    /// `down-and-up` carried.
    #[test]
    fn reach_above_k_is_a_subquery() {
        let (tenant, node) = (Uuid::now_v7(), Uuid::now_v7());
        let k = 4u64;
        let ids = |n: u64| -> Vec<Uuid> { (0..n).map(|_| Uuid::now_v7()).collect() };
        let at_k = core_org_tree::classify(ids(k), node, false, k);
        assert!(
            matches!(&at_k, core_org_tree::Reach::Nodes(found) if found.len() == 4),
            "{at_k:?}"
        );
        for up in [false, true] {
            let above = core_org_tree::classify(ids(k + 1), node, up, k);
            assert_eq!(
                above,
                core_org_tree::Reach::Subtree {
                    node,
                    up,
                    assignment: None
                }
            );
            let scope = narrowed(ReadScope::from_access_stage(None, None, None), above, tenant);
            assert_eq!(
                reach_conditions(&scope),
                [&core_query::Reach::Subtree {
                    tenant,
                    node,
                    up,
                    assignment: None
                }]
            );
        }
        // The array is sorted and holds each node once (an ancestor read twice with `up`).
        let (x, y) = (Uuid::from_u128(2), Uuid::from_u128(1));
        assert_eq!(
            core_org_tree::classify(vec![x, y, x], node, true, k),
            core_org_tree::Reach::Nodes(vec![y, x])
        );
        assert_eq!(core_org_tree::REACH_ARRAY_MAX_DEFAULT, 2048);
    }

    /// Kn-dev spec p9/03 R20, R37: the root binding adds no condition (`is_all()` stays true), and
    /// neither does a `tenant` collection or a system collection at any binding.
    #[test]
    fn root_adds_no_condition() {
        let node = user_collection(core_model::Tree::default());
        let up = user_collection(core_model::Tree::stored(Some("node"), Some("down-and-up")));
        let tenant = user_collection(core_model::Tree::stored(Some("tenant"), None));
        let system = collection(None);
        assert!(!reaches(true, &node) && !reaches(true, &up));
        assert!(reaches(false, &node) && reaches(false, &up));
        assert!(!reaches(false, &tenant), "every binding reads a tenant collection");
        assert!(
            !reaches(false, &system),
            "a system collection is refused below the root, not narrowed"
        );
        let all = read_scope(&principal(&[]), &node).unwrap();
        assert!(all.is_all());
        let root = narrowed(all.clone(), core_org_tree::Reach::All, Uuid::now_v7());
        assert!(root.is_all(), "the root's reach is every row");
        assert_eq!(root, all);
    }
}
