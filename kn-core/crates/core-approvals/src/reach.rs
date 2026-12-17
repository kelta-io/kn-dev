//! Reach relations (kn-dev spec p10/10 Part A, **security path**: it decides who may approve which
//! records): the `reach-relations` config type's save check (R1, R2) and the resolution of an
//! approver entry `{reach, subject}` to users (R4, R8).
//!
//! A relation names a collection of the tenant's own whose rows relate a user to a subject (a
//! reporting line, a coordinator list). The platform does not know what a relation means: it reads
//! the rows. The relation collection is `treeScope: tenant` (every binding reads it), so the
//! resolution reads the same rows for every caller and step, whatever node the request is bound at;
//! a collection that only some bindings read would make the approvers of a step depend on who
//! submitted it.
//!
//! The rows are read in the request's own transaction through the generic store, at most
//! `reach.resolve.max-rows` of them (one more is `409 REACH_TOO_WIDE`). `core-formula` does not
//! lower a formula to SQL, so `activeWhen` is evaluated in the application over those rows, with
//! `TODAY()` and `NOW()` in the tenant's zone.

use std::sync::Arc;

use core_metadata::formulas::FormulaOptions;
use core_metadata::hooks::{HookContext, StoredRead, Trigger, ValidatorHook};
use core_metadata::rules;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, Field, TreeScope};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, json};
use uuid::Uuid;

use crate::process::{is_computed, is_user_field, not_allowed};
use crate::{Approvals, id_of, system, tenant_tx, text, user_collection};

/// The config type.
pub const RELATIONS: &str = "reach-relations";
/// `reach.relations.max` (R2).
pub const MAX_RELATIONS: &str = "reach.relations.max";
/// `reach.resolve.max-rows` (R8).
pub const MAX_ROWS: &str = "reach.resolve.max-rows";
const DEFAULT_MAX_RELATIONS: u64 = 20;
const DEFAULT_MAX_ROWS: u64 = 1000;

/// `409`: a relation resolves more rows than `reach.resolve.max-rows` (R8).
pub const REACH_TOO_WIDE: &str = "REACH_TOO_WIDE";
/// `400` at an approver entry's `subject`: its target is not the relation's subject target (R3).
pub const SUBJECT_MISMATCH: &str = "reachSubjectMismatch";
/// `400` at `collection`: a relation collection that not every binding reads (R2).
pub const RELATION_SCOPE: &str = "reachRelationScope";
/// `400`: a system collection is no relation collection (R2).
pub const SYSTEM_COLLECTION: &str = "systemCollection";

/// The hook of `reach-relations`.
pub struct RelationHooks(pub(crate) Arc<Approvals>);

/// Whether `field` is a single-valued relationship to some collection.
fn is_reference_field(field: Option<&Field>) -> bool {
    field.is_some_and(|f| {
        matches!(f.spec.type_key.as_str(), "LOOKUP" | "MASTER_DETAIL")
            && f.companion_of.is_none()
            && f.target().is_some()
    })
}

/// The problems of a relation's two fields on its collection (R2): `userField` a single-valued
/// `LOOKUP` to `users`, `subjectField` a single-valued relationship, the two distinct, neither
/// protected nor computed.
fn field_problems(collection: &Collection, user_field: &str, subject_field: &str) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let reference = |name: &str, message: &str| FieldError::new(name, "reference", message);
    let user = collection.field(user_field);
    let subject = collection.field(subject_field);
    if !is_user_field(user) {
        errors.push(reference(
            "userField",
            "userField is a single-valued LOOKUP to users on the relation collection",
        ));
    }
    if !is_reference_field(subject) {
        errors.push(reference(
            "subjectField",
            "subjectField is a single-valued LOOKUP on the relation collection",
        ));
    }
    if user_field == subject_field {
        errors.push(reference(
            "subjectField",
            "userField and subjectField are distinct fields",
        ));
    }
    for (name, field) in [("userField", user), ("subjectField", subject)] {
        if let Some(field) = field
            && (is_computed(field) || not_allowed(collection, field))
        {
            errors.push(reference(
                name,
                "the field is computed or protected: a relation reads a plain field",
            ));
        }
    }
    errors
}

/// Whether an approver entry's `subject` field of the process's collection targets what the
/// relation's `subjectField` does (R3).
pub(crate) fn subject_targets_match(entry: Option<&str>, relation: Option<&str>) -> bool {
    entry.is_some() && entry == relation
}

impl RelationHooks {
    async fn check(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let mut errors = Vec::new();
        let (Some(name), Some(user_field), Some(subject_field)) = (
            text(after, "collection"),
            text(after, "userField"),
            text(after, "subjectField"),
        ) else {
            return Ok(errors);
        };
        let Some(collection) = user_collection(&context, tx, name).await? else {
            errors.push(FieldError::new(
                "collection",
                SYSTEM_COLLECTION,
                "a relation collection is a user collection of the tenant",
            ));
            return Ok(errors);
        };
        if collection.tree.scope != TreeScope::Tenant {
            errors.push(FieldError::new(
                "collection",
                RELATION_SCOPE,
                "a relation collection has treeScope tenant: every binding reads the same relation rows",
            ));
        }
        errors.extend(field_problems(&collection, user_field, subject_field));
        let tenant = tx.tenant();
        if let Some(expression) = text(after, "activeWhen").filter(|e| !e.trim().is_empty()) {
            let limits = FormulaOptions::resolve(&self.0.settings, tenant).await?.limits;
            if let Err(diagnostic) = rules::check_condition(&collection, expression, limits) {
                errors.push(rules::invalid(
                    "activeWhen",
                    "activeWhen is not a BOOLEAN formula over the relation collection",
                    &[diagnostic],
                ));
            }
        }
        if before.is_none() {
            let max = self.0.limit(tenant, MAX_RELATIONS, DEFAULT_MAX_RELATIONS).await;
            let held = count(tx).await?;
            if held >= max {
                errors.push(FieldError::new(
                    "name",
                    "maxItems",
                    format!("a tenant has at most {max} reach relations"),
                ));
            }
        }
        Ok(errors)
    }
}

async fn count(tx: &mut Tx<'_, '_>) -> Result<u64, WriteError> {
    let tenant = tenant_tx(tx)?;
    let id = tenant.tenant().as_uuid();
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM reach_relation WHERE tenant_id = $1")
        .bind(id)
        .fetch_one(tenant.conn())
        .await
        .map_err(WriteError::Database)?;
    Ok(u64::try_from(held).unwrap_or(u64::MAX))
}

impl ValidatorHook for RelationHooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { self.check(context, tx, before, after).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(
            &Trigger::AnyUpdate,
            RELATIONS,
            &["collection", "userField", "subjectField", "activeWhen"],
        )
    }
}

/// `409 REACH_TOO_WIDE` naming the relation (R8).
fn too_wide(relation: &str, max: u64) -> WriteError {
    WriteError::Conflict {
        code: REACH_TOO_WIDE,
        detail: format!("The relation {relation} relates more than {max} rows to one subject"),
        meta: Map::from_iter([("relation".to_owned(), json!(relation)), ("max".to_owned(), json!(max))]),
    }
}

/// The distinct users relation `relation` relates to `subject` now (R4, R8): the rows of its
/// collection whose `subjectField` is `subject` and whose `activeWhen`, if any, is true. No such
/// relation, an inactive one or no row is nobody.
///
/// # Errors
/// `409 REACH_TOO_WIDE` past `reach.resolve.max-rows` rows; a database error.
pub(crate) async fn resolve(
    approvals: &Approvals,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    relation: &str,
    subject: Uuid,
) -> Result<Vec<Uuid>, WriteError> {
    let relations = system(context, RELATIONS)?;
    let found = store::find_by(tx, relations, "name", &json!(relation)).await?;
    let Some(row) = found.first().filter(|r| r.get("active") != Some(&json!(false))) else {
        return Ok(Vec::new());
    };
    let (Some(name), Some(user_field), Some(subject_field)) = (
        text(row, "collection"),
        text(row, "userField"),
        text(row, "subjectField"),
    ) else {
        return Ok(Vec::new());
    };
    let Some(collection) = user_collection(context, tx, name).await? else {
        return Ok(Vec::new());
    };
    // Resolution reads the relation as every binding does, which only a `tenant` collection
    // guarantees; a relation whose collection changed scope since it was saved resolves nobody.
    if collection.tree.scope != TreeScope::Tenant {
        return Ok(Vec::new());
    }
    let tenant = tx.tenant();
    let max = approvals.limit(tenant, MAX_ROWS, DEFAULT_MAX_ROWS).await;
    let rows = store::find_by_limit(
        tx,
        &collection,
        subject_field,
        &json!(subject.to_string()),
        Some(max.saturating_add(1)),
    )
    .await?;
    if u64::try_from(rows.len()).unwrap_or(u64::MAX) > max {
        return Err(too_wide(relation, max));
    }
    let when = text(row, "activeWhen").map(str::trim).filter(|e| !e.is_empty());
    let mut users: Vec<Uuid> = Vec::new();
    for record in &rows {
        if let Some(expression) = when {
            // A condition that does not evaluate counts the row out: a relation never grants on
            // an error.
            let answer =
                rules::evaluate_conditions(&approvals.settings, tx, &collection, record, &[expression]).await?;
            if answer.first().copied().flatten() != Some(true) {
                continue;
            }
        }
        if let Some(user) = id_of(record, user_field)
            && !users.contains(&user)
        {
            users.push(user);
        }
    }
    Ok(users)
}

/// Whether process step approver entry `reach` of a process on `collection` is well formed: the
/// relation is read by `name`, and the entry's `subject` is a single-valued relationship field of
/// the process's collection whose target is the relation's `subjectField` target (R3). `Err` is the
/// error at the entry's pointer `at`.
pub(crate) async fn check_entry(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    at: &str,
    relation: &str,
    subject: Option<&str>,
) -> Result<Option<FieldError>, WriteError> {
    let relations = system(context, RELATIONS)?;
    let found = store::find_by(tx, relations, "name", &json!(relation)).await?;
    let Some(row) = found.first() else {
        return Ok(Some(FieldError::new(
            &format!("{at}/reach"),
            "reference",
            format!("there is no reach relation {relation}"),
        )));
    };
    let Some(subject_field) = subject.filter(|s| is_reference_field(collection.field(s))) else {
        return Ok(Some(FieldError::new(
            &format!("{at}/subject"),
            SUBJECT_MISMATCH,
            "subject is a single-valued relationship field of the process's collection",
        )));
    };
    let relation_target = match (text(row, "collection"), text(row, "subjectField")) {
        (Some(name), Some(field)) => user_collection(context, tx, name)
            .await?
            .and_then(|c| c.field(field).and_then(|f| f.target().map(str::to_owned))),
        _ => None,
    };
    let entry_target = collection.field(subject_field).and_then(|f| f.target());
    if !subject_targets_match(entry_target, relation_target.as_deref()) {
        return Ok(Some(FieldError::new(
            &format!("{at}/subject"),
            SUBJECT_MISMATCH,
            "the subject field does not target what the relation's subjectField targets",
        )));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p10/10 R3: a subject's target must be the relation's.
    #[test]
    fn subjects_match_by_target() {
        assert!(subject_targets_match(Some("org-nodes"), Some("org-nodes")));
        assert!(!subject_targets_match(Some("accounts"), Some("org-nodes")));
        assert!(!subject_targets_match(None, None), "no target matches nothing");
        assert!(!subject_targets_match(Some("accounts"), None));
    }

    /// Kn-dev spec p10/10 R8: the refusal names the relation and the limit.
    #[test]
    fn too_wide_is_a_409_naming_the_relation() {
        let WriteError::Conflict { code, meta, .. } = too_wide("reporting-line", 1000) else {
            panic!("a conflict");
        };
        assert_eq!(code, REACH_TOO_WIDE);
        assert_eq!(meta["relation"], json!("reporting-line"));
        assert_eq!(meta["max"], json!(1000));
    }
}
