//! The owner configuration rules (spec p2/25 R11, C18, C19): a normalizer and a validator on
//! `collections`, and a validator and delete guard on `fields`. `collections.ownerField` is
//! deliberately no `x-kn-ref`: audit field rows are written after their collection, so
//! `createdBy` is accepted by name here.

use std::sync::Arc;

use core_model::Collection;
use core_model::registry::OWNER_AUDIT_FIELD;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use uuid::Uuid;

use crate::definitions::text;
use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx, on_conn};

/// `400`: the owner field does not satisfy R11.
pub const INVALID_OWNER_FIELD: &str = "INVALID_OWNER_FIELD";
/// `400`: a scope outside the exact enum (C18).
pub const INVALID_OWNER_SCOPE: &str = "INVALID_OWNER_SCOPE";

const NAME: &str = "owner-rules";
const COLLECTIONS: &str = "collections";
const FIELDS: &str = "fields";
const NONE: &str = "NONE";
const SCOPES: [&str; 3] = [NONE, "PORTAL", "ALL"];
const USERS: &str = "users";
const UPDATED_BY: &str = "updatedBy";
const LOOKUP: &str = "LOOKUP";

/// A field of the transaction's tenant, as R11 judges it: type, active, reference target.
const FIELD_ROW: &str = "SELECT type, coalesce(active, true), reference_target FROM field \
     WHERE tenant_id = $1 AND collection_id = $2 AND name = $3";
/// The owner configuration of a collection.
const OWNER_OF: &str = "SELECT owner_field, owner_scope FROM collection WHERE tenant_id = $1 AND id = $2";

/// Binds the hooks of this module.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let rules = Arc::new(OwnerRules);
    builder
        .normalize(COLLECTIONS, NAME, rules.clone())
        .validator(COLLECTIONS, NAME, rules.clone())
        .validator(FIELDS, NAME, rules.clone())
        .delete_guard(FIELDS, NAME, rules)
}

#[derive(Debug)]
struct OwnerRules;

fn refused(field: &str, code: &str, message: String) -> Vec<FieldError> {
    vec![FieldError::new(field, code, message)]
}

fn lookup_to_users(kind: &str, active: bool, target: Option<&str>) -> bool {
    kind == LOOKUP && active && target == Some(USERS)
}

fn invalid_field(name: &str) -> String {
    format!("Owner field '{name}' must be createdBy or an active LOOKUP to users")
}

/// Whether `name` holds a live owner scope of the collection `id`.
async fn is_owner(tx: &mut Tx<'_, '_>, collection: Uuid, name: &str) -> Result<bool, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(false);
    };
    let query = sqlx::query_as::<_, (Option<String>, Option<String>)>(OWNER_OF)
        .bind(tenant.as_uuid())
        .bind(collection);
    let row = on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?;
    Ok(row.is_some_and(|(field, scope)| names_owner(field.as_deref(), scope.as_deref(), name)))
}

impl OwnerRules {
    /// `in_apply`: the write is one step of a config or package apply, whose fields are written
    /// after their collection. An owner field that does not exist yet is then accepted here and
    /// judged when its row is created ([`Self::created`]); if the apply never creates it, the
    /// stored owner cannot resolve and the collection is closed (spec p2/25 C17).
    async fn collection(tx: &mut Tx<'_, '_>, after: &Record, in_apply: bool) -> Result<Vec<FieldError>, WriteError> {
        let scope = text(after, "ownerScope").unwrap_or(NONE);
        if !SCOPES.contains(&scope) {
            let message = format!("Unknown owner scope '{scope}'; expected NONE, PORTAL or ALL");
            return Ok(refused("ownerScope", INVALID_OWNER_SCOPE, message));
        }
        if scope == NONE {
            return Ok(Vec::new());
        }
        let field = text(after, "ownerField").unwrap_or_default();
        if field == OWNER_AUDIT_FIELD {
            return Ok(Vec::new());
        }
        // The last editor changes with every write, so it can own nothing (R11).
        if field == UPDATED_BY {
            return Ok(refused("ownerField", INVALID_OWNER_FIELD, invalid_field(field)));
        }
        let id = text(after, "id").and_then(|id| Uuid::parse_str(id).ok());
        let row = match (tx.tenant(), id) {
            (Some(tenant), Some(id)) => {
                let query = sqlx::query_as::<_, (String, bool, Option<String>)>(FIELD_ROW)
                    .bind(tenant.as_uuid())
                    .bind(id)
                    .bind(field.to_owned());
                on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?
            }
            _ => None,
        };
        if row.is_none() && in_apply {
            return Ok(Vec::new());
        }
        let valid =
            row.is_some_and(|row: (String, bool, Option<String>)| lookup_to_users(&row.0, row.1, row.2.as_deref()));
        if valid {
            Ok(Vec::new())
        } else {
            Ok(refused("ownerField", INVALID_OWNER_FIELD, invalid_field(field)))
        }
    }

    /// A new field that its collection already names as its owner field (an apply wrote the
    /// collection first) must be what R11 asks of an owner field.
    async fn created(tx: &mut Tx<'_, '_>, after: &Record) -> Result<Vec<FieldError>, WriteError> {
        let (Some(name), Some(parent)) = (
            text(after, "name"),
            text(after, "collectionId").and_then(|id| Uuid::parse_str(id).ok()),
        ) else {
            return Ok(Vec::new());
        };
        let owner = name != OWNER_AUDIT_FIELD && is_owner(tx, parent, name).await?;
        Ok(field_problem(owner, None, after).into_iter().collect())
    }

    async fn field(tx: &mut Tx<'_, '_>, before: &Record, after: &Record) -> Result<Vec<FieldError>, WriteError> {
        let (Some(name), Some(parent)) = (
            text(before, "name"),
            text(before, "collectionId").and_then(|id| Uuid::parse_str(id).ok()),
        ) else {
            return Ok(Vec::new());
        };
        let owner = name != OWNER_AUDIT_FIELD && is_owner(tx, parent, name).await?;
        Ok(field_problem(owner, Some(before), after).into_iter().collect())
    }
}

/// R11 for one `fields` write (kn-dev spec p8/17 C3: the save's hook and the plan share it):
/// `owner`, the field holds its collection's live owner scope (never `createdBy`). An owner field
/// stays an active `LOOKUP` to `users`.
pub(crate) fn field_problem(owner: bool, before: Option<&Record>, after: &Record) -> Option<FieldError> {
    let name = text(before.unwrap_or(after), "name")?;
    if !owner || name == OWNER_AUDIT_FIELD {
        return None;
    }
    let active = after.get("active").and_then(serde_json::Value::as_bool).unwrap_or(true);
    let kind = text(after, "fieldType").unwrap_or_default();
    if lookup_to_users(kind, active, text(after, "referenceTarget")) {
        return None;
    }
    let attribute = if before.is_some() { "active" } else { "fieldType" };
    Some(FieldError::new(attribute, INVALID_OWNER_FIELD, invalid_field(name)))
}

/// Whether a collection's `ownerField` and `ownerScope` name `field` as a live owner field.
pub(crate) fn names_owner(owner_field: Option<&str>, owner_scope: Option<&str>, field: &str) -> bool {
    owner_field == Some(field) && owner_scope.is_some_and(|scope| scope != NONE)
}

/// R11: a sent scope outside the enum is `INVALID_OWNER_SCOPE`. The field's `enum` (the
/// collections schema's, spec p2/25 §7) would refuse it with `enum` at stage 7, so this runs first.
impl NormalizeHook for OwnerRules {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        match body.get("ownerScope") {
            None | Some(serde_json::Value::Null) => Ok(()),
            Some(serde_json::Value::String(scope)) if SCOPES.contains(&scope.as_str()) => Ok(()),
            Some(sent) => {
                let shown = sent.as_str().map_or_else(|| sent.to_string(), str::to_owned);
                let message = format!("Unknown owner scope '{shown}'; expected NONE, PORTAL or ALL");
                Err(WriteError::Validation(refused(
                    "ownerScope",
                    INVALID_OWNER_SCOPE,
                    message,
                )))
            }
        }
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // It judges the sent value alone.
        Vec::new()
    }
}

impl ValidatorHook for OwnerRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if context.collection.name() == COLLECTIONS {
                return Self::collection(tx, after, context.pipeline.apply().is_some()).await;
            }
            match before {
                Some(before) => Self::field(tx, before, after).await,
                None => Self::created(tx, after).await,
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        if collection.name() == COLLECTIONS {
            return ["ownerField", "ownerScope"]
                .iter()
                .flat_map(|field| {
                    StoredRead::each(
                        &Trigger::Field((*field).to_owned()),
                        FIELDS,
                        &["active", "fieldType", "referenceTarget"],
                    )
                })
                .collect();
        }
        let mut reads = StoredRead::each(&Trigger::AnyUpdate, COLLECTIONS, &["ownerField", "ownerScope"]);
        reads.extend(StoredRead::each(
            &Trigger::AnyCreate,
            COLLECTIONS,
            &["ownerField", "ownerScope"],
        ));
        reads
    }
}

impl DeleteGuard for OwnerRules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            // A collection delete takes its fields with it.
            if *context.actor == crate::definitions::DEFINITIONS {
                return Ok(());
            }
            let (Some(name), Some(parent)) = (
                text(record, "name"),
                text(record, "collectionId").and_then(|id| Uuid::parse_str(id).ok()),
            ) else {
                return Ok(());
            };
            if name != OWNER_AUDIT_FIELD && is_owner(tx, parent, name).await? {
                return Err(WriteError::Validation(refused(
                    "name",
                    INVALID_OWNER_FIELD,
                    format!("Field '{name}' is the owner field of its collection"),
                )));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, COLLECTIONS, &["ownerField", "ownerScope"])
    }
}
