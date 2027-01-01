//! Owned and shared rows (kn-dev spec p11/02 §B, a security path): a collection that declares
//! `sharing` is read through [`rows`], one condition for every read path, and written through
//! [`judge`], in the write's transaction, by [`crate::records::CedarPermission`]. No code here
//! names a collection.
//!
//! The reads: a row with no owner is every internal member's; an owned one is its owner's and that
//! of whoever a share names (R8, R9: `VIEW_ALL_DATA` adds nothing). The writes (R10, R12):
//!
//! | | create | update | delete |
//! |---|---|---|---|
//! | an owned row | `createPermission` | the owner; an `edit` person, `editable` only; both with `createPermission` | the owner, never through an assistant or an app |
//! | a row with no owner | never here | `writePermission`, at the root | `writePermission`, at the root |
//! | a share | the row's owner, `sharePermission` | the same | the row's owner |

use core_identity_data::me::Principal;
use core_metadata::WriteError;
use core_metadata::hooks::{Access, HookContext};
use core_metadata::store::{Record, Tx};
use core_model::{Collection, SHARE_ACCESS_EDIT, Sharing};
use core_query::grammar::{Condition, Shared};
use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

/// The one user type a row without an owner and an org node share reach (R8, R13).
const INTERNAL: &str = "INTERNAL";

/// The rows of `collection` that `principal`, working at `node`, may open; `None` when the
/// collection declares no `sharing`.
pub(crate) fn rows(collection: &Collection, principal: &Principal, tenant: Uuid, node: Uuid) -> Option<Condition> {
    let sharing = collection.sharing.clone()?;
    let internal = principal.user_type == INTERNAL;
    Some(Condition::Shared(Shared {
        tenant,
        user: principal.user_id,
        profile: principal.profile_id,
        node: internal.then_some(node),
        ownerless: internal,
        sharing,
    }))
}

/// How a row lets the caller in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// They own it.
    Owner,
    /// It has no owner, and they are an internal member.
    Ownerless,
    /// A share lets them change it.
    Edit,
    /// A share lets them open it.
    Open,
    /// They cannot open it.
    Nothing,
}

/// Whose row `row` is to `principal`: the owner's field, then the shares, with the same rule as
/// [`rows`].
pub(crate) async fn reach(
    tx: &mut TenantTx<'_>,
    sharing: &Sharing,
    principal: &Principal,
    row: Uuid,
    owner: Option<Uuid>,
) -> Result<Reach, WriteError> {
    let person = Person {
        user: principal.user_id,
        profile: principal.profile_id,
        internal: principal.user_type == INTERNAL,
        node: tx.node(),
    };
    reach_of(tx, sharing, &person, row, owner).await
}

/// Someone who is not asking, where they work (kn-dev spec p11/06 R3).
#[derive(Clone, Copy, Debug)]
pub struct Person {
    /// The user.
    pub user: Uuid,
    /// The profile they work with there.
    pub profile: Option<Uuid>,
    /// Whether an internal user, and no portal user.
    pub internal: bool,
    /// The org node.
    pub node: Uuid,
}

/// Whether `person` can open `row` of `owner`: [`reach`]'s one rule, for a word of advice before
/// anything is read as them. The gate decides when it is.
pub async fn opens(
    tx: &mut TenantTx<'_>,
    sharing: &Sharing,
    person: &Person,
    row: Uuid,
    owner: Option<Uuid>,
) -> Result<bool, WriteError> {
    Ok(reach_of(tx, sharing, person, row, owner).await? != Reach::Nothing)
}

async fn reach_of(
    tx: &mut TenantTx<'_>,
    sharing: &Sharing,
    person: &Person,
    row: Uuid,
    owner: Option<Uuid>,
) -> Result<Reach, WriteError> {
    match owner {
        None if person.internal => return Ok(Reach::Ownerless),
        None => return Ok(Reach::Nothing),
        Some(owner) if owner == person.user => return Ok(Reach::Owner),
        Some(_) => {}
    }
    let (tenant, node) = (tx.tenant().as_uuid(), person.internal.then_some(person.node));
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    // The names are the system registry's, never a request's.
    let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT bool_or(s.{access} = ",
        access = quoted(&sharing.access_column)
    ));
    query.push_bind(SHARE_ACCESS_EDIT);
    query.push(format!(
        ") FROM public.{} s WHERE s.tenant_id = ",
        quoted(&sharing.table)
    ));
    query.push_bind(tenant);
    query.push(format!(" AND s.{} = ", quoted(&sharing.item_column)));
    query.push_bind(row);
    query.push(format!(" AND (s.{} = ", quoted(&sharing.user_column)));
    query.push_bind(person.user);
    if let Some(profile) = person.profile {
        query.push(format!(" OR s.{} = ", quoted(&sharing.profile_column)));
        query.push_bind(profile);
    }
    if let Some(node) = node {
        let column = quoted(&sharing.node_column);
        query.push(format!(" OR s.{column} = "));
        query.push_bind(node);
        query.push(format!(
            " OR (s.{} AND s.{column} IN (SELECT c.ancestor_id FROM public.org_node_closure c WHERE c.tenant_id = ",
            quoted(&sharing.below_column)
        ));
        query.push_bind(tenant);
        query.push(" AND c.descendant_id = ");
        query.push_bind(node);
        query.push("))");
    }
    query.push(")");
    let edit: Option<bool> = query
        .build_query_scalar()
        .fetch_one(tx.conn())
        .await
        .map_err(WriteError::Database)?;
    Ok(match edit {
        Some(true) => Reach::Edit,
        Some(false) => Reach::Open,
        None => Reach::Nothing,
    })
}

/// What a write asks, beside [`Reach`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked {
    pub(crate) access: Access,
    /// Holds `createPermission`.
    pub(crate) create: bool,
    /// Holds one of `writePermission`.
    pub(crate) publish: bool,
    /// The request is bound to the root.
    pub(crate) at_root: bool,
    /// The body changes `editable` fields alone.
    pub(crate) editable: bool,
    /// An assistant or an app asks for its person (R43).
    pub(crate) delegated: bool,
}

/// Why a write is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// They cannot open the row: `404`.
    Unseen,
    /// They can, and may not do this: `403`.
    Forbidden,
    /// A row with no owner, below the root: `403 ORG_NODE_READ_ONLY`.
    BelowRoot,
}

/// R10's table for a stored row.
pub(crate) fn allowed(reach: Reach, asked: Asked) -> Result<(), Refused> {
    let ok = match (reach, asked.access) {
        (Reach::Nothing, _) => return Err(Refused::Unseen),
        (Reach::Ownerless, _) if !asked.publish => false,
        (Reach::Ownerless, _) if !asked.at_root => return Err(Refused::BelowRoot),
        (Reach::Ownerless, _) => true,
        (Reach::Owner, Access::Delete) => !asked.delegated,
        (Reach::Owner, _) => asked.create,
        (Reach::Edit, Access::Update) => asked.create && asked.editable,
        (Reach::Edit | Reach::Open, _) => false,
    };
    if ok { Ok(()) } else { Err(Refused::Forbidden) }
}

/// What `principal` may do with the stored row `id`, by the rule of [`row`]: nothing when it is not
/// there or they cannot open it.
pub(crate) async fn writes(
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    principal: &Principal,
    id: Uuid,
) -> Result<core_api::extension::RowWrites, WriteError> {
    let mut out = core_api::extension::RowWrites::default();
    let Some(sharing) = &collection.sharing else {
        return Ok(out);
    };
    let Some(owner) = owner_of(tx, sharing, collection.table(), id).await? else {
        return Ok(out);
    };
    let reach = reach(tx, sharing, principal, id, owner).await?;
    let can = |access, editable| {
        let asked = Asked {
            access,
            create: principal.has_write(&sharing.create_permission),
            publish: publishes(principal, collection),
            at_root: tx.is_root(),
            editable,
            delegated: principal.delegation.is_some(),
        };
        allowed(reach, asked).is_ok()
    };
    out.edit = can(Access::Update, true);
    out.change = can(Access::Update, false);
    out.delete = can(Access::Delete, false);
    Ok(out)
}

/// Whether `principal` may write a row with no owner. A delegated caller changes one through the
/// config tools (R43).
fn publishes(principal: &Principal, collection: &Collection) -> bool {
    holds(principal, collection.spec.write_permission.as_deref()) && principal.delegation.is_none()
}

/// The owner of the stored row `id`; `None` when there is no such row.
async fn owner_of(
    tx: &mut TenantTx<'_>,
    sharing: &Sharing,
    table: &str,
    id: Uuid,
) -> Result<Option<Option<Uuid>>, WriteError> {
    // The names are the system registry's, never a request's.
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT \"{}\" FROM public.\"{table}\" WHERE tenant_id = $1 AND id = $2",
        sharing.owner_column,
    ))
    .build_query_scalar()
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
    .map_err(WriteError::Database)
}

fn id_of(record: Option<&Record>, field: &str) -> Option<Uuid> {
    let text = record?.get(field).and_then(Value::as_str)?;
    Uuid::parse_str(text).ok()
}

fn holds(principal: &Principal, names: Option<&[String]>) -> bool {
    names.is_some_and(|names| names.iter().any(|name| principal.has_write(name)))
}

/// The write of a row of a `sharing` collection, or of one of its shares, by `principal`: the one
/// decision, `None` when `context`'s collection is neither. A cascade was judged whole on the row
/// the caller deleted, and a transfer by its own route (R14).
pub(crate) async fn judge(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    principal: &Principal,
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> Option<Result<(), WriteError>> {
    let collection = context.collection;
    if !collection.owned_below_root() {
        return None;
    }
    if context.transfer || (context.in_cascade && access == Access::Delete) {
        return Some(Ok(()));
    }
    Some(match (&collection.sharing, &collection.shares_of) {
        (Some(sharing), _) => row(context, tx, principal, sharing, access, stored, body).await,
        (None, Some(of)) => share(context, tx, principal, of, access, stored, body).await,
        (None, None) => Ok(()),
    })
}

fn forbidden(access: Access, collection: &Collection) -> WriteError {
    let action = match access {
        Access::Create => "create",
        Access::Update => "edit",
        Access::Delete => "delete",
    };
    WriteError::Forbidden(crate::records::forbidden_detail(action, collection.name()))
}

async fn row(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    principal: &Principal,
    sharing: &Sharing,
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> Result<(), WriteError> {
    let collection = context.collection;
    let refused = || forbidden(access, collection);
    let create = principal.has_write(&sharing.create_permission);
    let publish = holds(principal, collection.spec.write_permission.as_deref());
    let Tx::Tenant(tx) = tx else {
        return Err(refused());
    };
    let at_root = tx.is_root();
    // A config apply writes rows with no owner, and only them (R2, R3).
    if context.pipeline.apply().is_some() {
        let owned = id_of(stored, &sharing.owner).is_some() || id_of(body, &sharing.owner).is_some();
        return if publish && at_root && !owned {
            Ok(())
        } else {
            Err(refused())
        };
    }
    let Some(stored) = stored else {
        return if create { Ok(()) } else { Err(refused()) };
    };
    let Some(id) = id_of(Some(stored), "id") else {
        return Err(refused());
    };
    let reach = reach(tx, sharing, principal, id, id_of(Some(stored), &sharing.owner)).await?;
    let editable = body.is_none_or(|body| body.keys().all(|name| name == "id" || sharing.editable.contains(name)));
    let asked = Asked {
        access,
        create,
        publish: publishes(principal, collection),
        at_root,
        editable,
        delegated: principal.delegation.is_some(),
    };
    allowed(reach, asked).map_err(|why| match why {
        Refused::Unseen => WriteError::NotFound,
        Refused::Forbidden => refused(),
        Refused::BelowRoot => WriteError::Refused {
            code: "ORG_NODE_READ_ONLY",
            detail: "This row is changed from the top of the organization".into(),
        },
    })
}

async fn share(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    principal: &Principal,
    of: &str,
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> Result<(), WriteError> {
    let refused = || forbidden(access, context.collection);
    let (Tx::Tenant(tenant_tx), Some(parent)) = (&mut *tx, context.registry.get(of)) else {
        return Err(refused());
    };
    let Some(sharing) = &parent.sharing else {
        return Err(refused());
    };
    // The owner takes a share away whatever they hold now (R12).
    if access != Access::Delete && !principal.has_write(&sharing.share_permission) {
        return Err(refused());
    }
    // A create that names no row: the field rules answer it.
    let Some(item) = id_of(stored.or(body), &sharing.item) else {
        return if stored.is_none() { Ok(()) } else { Err(refused()) };
    };
    // Locked, so a transfer cannot change the owner between this answer and the write.
    let owner: Option<Option<Uuid>> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT \"{}\" FROM public.\"{}\" WHERE tenant_id = $1 AND id = $2 FOR SHARE",
        sharing.owner_column,
        parent.table()
    ))
    .build_query_scalar()
    .bind(tenant_tx.tenant().as_uuid())
    .bind(item)
    .fetch_optional(tenant_tx.conn())
    .await
    .map_err(WriteError::Database)?;
    let Some(owner) = owner else {
        return Err(WriteError::NotFound);
    };
    match reach(tenant_tx, sharing, principal, item, owner).await? {
        Reach::Owner => Ok(()),
        // Such a row takes no share, whoever asks: the share's owner is required, and the
        // collection's own rules say why.
        Reach::Ownerless if access == Access::Create => Ok(()),
        Reach::Nothing => Err(WriteError::NotFound),
        Reach::Ownerless | Reach::Edit | Reach::Open => Err(refused()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R10: the matrix, every reach against every write.
    #[test]
    fn write_table() {
        let asked = |access, create, publish, at_root, editable| Asked {
            access,
            create,
            publish,
            at_root,
            editable,
            delegated: false,
        };
        use Access::{Create, Delete, Update};
        for access in [Create, Update, Delete] {
            let all = asked(access, true, true, true, true);
            assert_eq!(allowed(Reach::Nothing, all), Err(Refused::Unseen));
            assert_eq!(allowed(Reach::Open, all), Err(Refused::Forbidden));
            assert_eq!(allowed(Reach::Ownerless, all), Ok(()));
            assert_eq!(
                allowed(Reach::Ownerless, asked(access, true, false, true, true)),
                Err(Refused::Forbidden)
            );
            assert_eq!(
                allowed(Reach::Ownerless, asked(access, true, true, false, true)),
                Err(Refused::BelowRoot)
            );
        }
        // The owner: no permission takes the delete away; an edit needs the create permission.
        assert_eq!(allowed(Reach::Owner, asked(Delete, false, false, false, true)), Ok(()));
        // An assistant changes its person's reports and deletes none of them (R43).
        let delegated = |access| Asked {
            delegated: true,
            ..asked(access, true, true, true, true)
        };
        assert_eq!(allowed(Reach::Owner, delegated(Update)), Ok(()));
        assert_eq!(allowed(Reach::Owner, delegated(Delete)), Err(Refused::Forbidden));
        assert_eq!(allowed(Reach::Owner, asked(Update, true, false, false, false)), Ok(()));
        assert_eq!(
            allowed(Reach::Owner, asked(Update, false, true, true, true)),
            Err(Refused::Forbidden)
        );
        // An editor: the editable fields, never a delete.
        assert_eq!(allowed(Reach::Edit, asked(Update, true, false, false, true)), Ok(()));
        for refused in [
            asked(Update, true, true, true, false),
            asked(Update, false, true, true, true),
            asked(Delete, true, true, true, true),
        ] {
            assert_eq!(allowed(Reach::Edit, refused), Err(Refused::Forbidden));
        }
    }
}
