//! R4 (kn-dev spec p10/06): a kind is checked when it is written, which is when its package
//! installs. `subjectCollection` and every output's collection are active user collections of the
//! tenant; an output's `runField`, `subjectField` and `lineField` are fields of it; the output
//! collection holds a unique constraint over exactly `[runField, subjectField]` plus `lineField`
//! when present (`outputNotUnique`: this is what makes a result write idempotent, R19). The
//! collections and fields a kind names cannot be deleted while it does (`409 IN_USE`).

use std::collections::BTreeSet;

use core_metadata::FieldError;
use core_metadata::WriteError;
use core_metadata::guards::references::IN_USE;
use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use core_storage::definition::{self, UserCollection};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use std::sync::Arc;

use super::store;

/// The hook name in the binding snapshot.
pub(crate) const NAME: &str = "calculation-kind-rules";
/// The constraint code of an output collection without the unique key.
pub(crate) const OUTPUT_NOT_UNIQUE: &str = "outputNotUnique";

struct Rules;
struct InUse;

/// Binds the validator to `calculation-kinds` and the delete guards to `collections` and `fields`.
pub(crate) fn bind(builder: HooksBuilder) -> HooksBuilder {
    let guard = Arc::new(InUse);
    builder
        .validator("calculation-kinds", NAME, Arc::new(Rules))
        .delete_guard("collections", NAME, guard.clone())
        .delete_guard("fields", NAME, guard)
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

/// What a kind's check reads of an active user collection.
pub(crate) struct Shape {
    pub(crate) name: String,
    pub(crate) fields: Vec<String>,
    pub(crate) unique: Vec<Vec<String>>,
}

impl Shape {
    fn of(collection: &UserCollection) -> Self {
        Self {
            name: collection.name.clone(),
            fields: collection.fields.iter().map(|f| f.name.clone()).collect(),
            unique: collection.unique_constraints.iter().map(|u| u.fields.clone()).collect(),
        }
    }
}

/// The problems of one kind against the tenant's active user collections.
pub(crate) fn problems(kind: &Record, all: &[Shape]) -> Vec<FieldError> {
    let find = |name: &str| all.iter().find(|c| c.name == name);
    let mut found = Vec::new();
    let subject = text(kind, "subjectCollection").unwrap_or_default();
    if find(subject).is_none() {
        found.push(FieldError::new(
            "subjectCollection",
            "reference",
            format!("Collection '{subject}' is not a user collection of the tenant"),
        ));
    }
    let outputs = kind
        .get("outputs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (i, output) in outputs.iter().enumerate() {
        let pointer = |member: &str| format!("outputs/{i}/{member}");
        let named = |member: &str| output.get(member).and_then(Value::as_str);
        let collection = named("collection").unwrap_or_default();
        let Some(target) = find(collection) else {
            found.push(FieldError::new(
                &pointer("collection"),
                "reference",
                format!("Collection '{collection}' is not a user collection of the tenant"),
            ));
            continue;
        };
        let mut key = BTreeSet::new();
        for member in ["runField", "subjectField", "lineField"] {
            let Some(field) = named(member) else {
                if member != "lineField" {
                    found.push(FieldError::new(
                        &pointer(member),
                        "required",
                        format!("{member} is required"),
                    ));
                }
                continue;
            };
            if target.fields.iter().any(|f| f == field) {
                key.insert(field.to_owned());
            } else {
                found.push(FieldError::new(
                    &pointer(member),
                    "reference",
                    format!("'{field}' is not a field of '{collection}'"),
                ));
            }
        }
        let unique = target
            .unique
            .iter()
            .any(|fields| fields.iter().cloned().collect::<BTreeSet<_>>() == key);
        if !unique && found.iter().all(|e| e.field.as_deref() != Some(&pointer("collection"))) && !key.is_empty() {
            found.push(FieldError::new(
                &pointer("collection"),
                OUTPUT_NOT_UNIQUE,
                format!(
                    "'{collection}' needs a unique constraint over {}",
                    key.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    found
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Tx::Tenant(tx) = tx else {
                return Ok(Vec::new());
            };
            let all: Vec<Shape> = definition::load_all(tx)
                .await?
                .iter()
                .filter(|c| c.active)
                .map(Shape::of)
                .collect();
            Ok(problems(after, &all))
        }
        .boxed()
    }

    fn reads(&self, _: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl DeleteGuard for InUse {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Tx::Tenant(tx) = tx else {
                return Ok(());
            };
            let name = text(record, "name").unwrap_or_default().to_owned();
            let (collection, field) = if context.collection.name() == "fields" {
                let all = definition::load_all(tx).await?;
                let owner = text(record, "collectionId")
                    .and_then(|id| uuid::Uuid::parse_str(id).ok())
                    .and_then(|id| all.into_iter().find(|c| c.id == id));
                match owner {
                    // A collection's own delete takes its fields with it.
                    Some(owner) if owner.active => (owner.name, Some(name)),
                    _ => return Ok(()),
                }
            } else {
                (name, None)
            };
            let kinds = store::kinds_naming(tx, &collection, field.as_deref()).await?;
            if kinds.is_empty() {
                return Ok(());
            }
            let dependants: Vec<Value> = kinds
                .iter()
                .map(|k| json!({"type": "calculation-kinds", "key": k}))
                .collect();
            let mut meta = Map::new();
            meta.insert("dependantCount".into(), json!(dependants.len()));
            meta.insert("dependants".into(), Value::Array(dependants));
            Err(WriteError::Conflict {
                code: IN_USE,
                detail: format!(
                    "{}{} is named by the calculation kind(s) {}",
                    collection,
                    field.map(|f| format!(".{f}")).unwrap_or_default(),
                    kinds.join(", ")
                ),
                meta,
            })
        }
        .boxed()
    }

    fn reads(&self, _: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::Delete, "fields", &["collectionId", "name"]);
        reads.push(StoredRead::new(Trigger::Delete, "collections", "name"));
        reads
    }
}

#[cfg(test)]
mod tests;
