//! The `org-node-types` hooks (kn-dev spec p9/01 R2, R3). Spec p2/08's reference guards already
//! check each `allowedParents` name (G1, `reference`) and keep a type another type lists (G2);
//! these add what the item schema cannot say and the use by nodes, a data collection's.

use std::collections::BTreeSet;

use core_metadata::hooks::{DeleteGuard, HookContext, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::closure;
use crate::{NODES, ROOT_TYPE, ROOT_TYPE_HAS_NO_PARENTS, TYPES};

const ALLOWED_PARENTS: &str = "allowedParents";
/// How many dependants a refused delete names (spec p2/08 G2's cap).
const DEPENDANTS: i64 = 50;
/// The collection whose fan-out names a type.
const SCHEDULES: &str = "scheduled-jobs";

/// The hooks; they read nothing but the write's transaction.
pub(crate) struct TypeHooks;

/// A field error at `allowedParents` or one of its items, as spec p2/08's guards report one.
fn at(item: Option<usize>, code: &str, message: impl Into<String>) -> FieldError {
    let mut meta = Map::new();
    meta.insert("field".into(), json!(ALLOWED_PARENTS));
    FieldError {
        field: Some(match item {
            Some(index) => format!("{ALLOWED_PARENTS}/{index}"),
            None => ALLOWED_PARENTS.to_owned(),
        }),
        code: Some(code.to_owned()),
        message: message.into(),
        meta,
    }
}

/// R2's checks of a type's `allowedParents`, beyond its schema and G1.
pub(crate) fn problems(name: &str, allowed_parents: &Value) -> Vec<FieldError> {
    let names = closure::names(allowed_parents);
    if name == ROOT_TYPE {
        if names.is_empty() {
            return Vec::new();
        }
        return vec![at(None, ROOT_TYPE_HAS_NO_PARENTS, "The type 'root' lists no parent")];
    }
    if names.is_empty() {
        return vec![at(None, "minItems", "A type lists at least one parent type")];
    }
    let mut seen = BTreeSet::new();
    names
        .iter()
        .enumerate()
        .filter(|(_, name)| !seen.insert(name.as_str()))
        .map(|(index, name)| at(Some(index), "uniqueItems", format!("'{name}' is listed twice")))
        .collect()
}

impl ValidatorHook for TypeHooks {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let name = after.get("name").and_then(Value::as_str).unwrap_or_default();
            Ok(match after.get(ALLOWED_PARENTS) {
                Some(value) if value.is_array() => problems(name, value),
                // The schema stage answers a missing or malformed list.
                _ => Vec::new(),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update judges the merged name and list.
        StoredRead::each(&Trigger::AnyUpdate, TYPES, &["name", ALLOWED_PARENTS])
    }
}

impl DeleteGuard for TypeHooks {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let name = record
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let (ids, nodes) = closure::nodes_of_type(tx, &name, DEPENDANTS).await?;
            // Kn-dev spec p9/06 R22: a schedule's fan-out names the type (restrict delete).
            let schedules = closure::schedules_of_type(tx, &name, DEPENDANTS).await?;
            let count = nodes + i64::try_from(schedules.len()).unwrap_or(i64::MAX);
            if count == 0 {
                return Ok(());
            }
            let mut dependants: Vec<Value> = ids
                .iter()
                .map(|id| json!({"type": NODES, "key": context.pipeline.wire_id(NODES, id), "path": "/nodeType"}))
                .collect();
            dependants.extend(
                schedules
                    .iter()
                    .map(|id| json!({"type": SCHEDULES, "key": context.pipeline.wire_id(SCHEDULES, id), "path": "/fanOut/nodeType"})),
            );
            let mut meta = Map::new();
            meta.insert("dependantCount".into(), json!(count));
            meta.insert("dependants".into(), Value::Array(dependants));
            Err(WriteError::Conflict {
                code: core_metadata::guards::references::IN_USE,
                detail: if schedules.is_empty() {
                    format!("'{name}' is the type of {nodes} org nodes")
                } else {
                    format!(
                        "'{name}' is the type of {nodes} org nodes and the fan-out of {} schedules",
                        schedules.len()
                    )
                },
                meta,
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Delete, TYPES, "name")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(name: &str, value: Value) -> Vec<(String, String)> {
        problems(name, &value)
            .into_iter()
            .map(|e| (e.field.unwrap_or_default(), e.code.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn allowed_parents_rules() {
        assert!(codes("root", json!([])).is_empty());
        assert_eq!(
            codes("root", json!(["root"])),
            [("allowedParents".to_owned(), "rootTypeHasNoParents".to_owned())]
        );
        assert_eq!(
            codes("reseller", json!([])),
            [("allowedParents".to_owned(), "minItems".to_owned())]
        );
        assert_eq!(
            codes("department", json!(["customer", "department", "customer"])),
            [("allowedParents/2".to_owned(), "uniqueItems".to_owned())]
        );
        // A type may list itself.
        assert!(codes("department", json!(["department"])).is_empty());
    }
}
