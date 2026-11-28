//! The rules of `ui-hierarchies` (kn-dev spec p2/42 C1, C2): `levels` meets kn-protocol's
//! `ui-hierarchy-levels.v1` (a `JSON` field's `schema` documents the value; this hook checks it),
//! its keys are unique, the root level has no parent, and every other level names an earlier
//! level's key as its parent or recurses on its own lookup. Field names are the list grammar's: a
//! level that names one its collection does not serve answers its read `400`.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection.
pub const UI_HIERARCHIES: &str = "ui-hierarchies";

/// The hook name in the binding snapshot.
pub const NAME: &str = "ui-hierarchy-rules";

/// The `$id` of the levels schema.
pub const LEVELS_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/ui/ui-hierarchy-levels.v1.schema.json";

/// The code of a level whose parent is not an earlier level, or a repeated key.
pub const LEVEL: &str = "level";

/// Every problem of a `ui-hierarchies` row: the shape of `levels`, then, when the shape holds,
/// the order of its keys.
pub fn problems(record: &Record) -> Vec<FieldError> {
    let null = Value::Null;
    let levels = record.get("levels").unwrap_or(&null);
    let errors = crate::theme::shape("levels", LEVELS_SCHEMA_ID, levels);
    if !errors.is_empty() {
        return errors;
    }
    order(levels.as_array().map(Vec::as_slice).unwrap_or_default())
}

/// Keys unique; the root has no parent; each other level's parent is an earlier key, or it recurses.
fn order(levels: &[Value]) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, level) in levels.iter().enumerate() {
        let key = level.get("key").and_then(Value::as_str).unwrap_or_default();
        let parent = level.pointer("/parent/level").and_then(Value::as_str);
        let recursive = level.get("recursive").is_some_and(|r| !r.is_null());
        if index == 0 && parent.is_some() {
            errors.push(FieldError::new(
                "levels/0/parent",
                LEVEL,
                "The root level has no parent".to_owned(),
            ));
        }
        match parent {
            Some(parent) if !seen.contains(parent) => errors.push(FieldError::new(
                &format!("levels/{index}/parent/level"),
                LEVEL,
                format!("Level '{key}' names parent '{parent}', which is not an earlier level"),
            )),
            None if index > 0 && !recursive => errors.push(FieldError::new(
                &format!("levels/{index}/parent"),
                LEVEL,
                format!("Level '{key}' needs a parent level or a recursive lookup"),
            )),
            _ => {}
        }
        if !seen.insert(key) {
            errors.push(FieldError::new(
                &format!("levels/{index}/key"),
                LEVEL,
                format!("Level key '{key}' is used twice"),
            ));
        }
    }
    errors
}

/// The `ui-hierarchies` validator.
#[derive(Debug, Default)]
pub struct Rules;

impl Rules {
    /// Binds the rules on `ui-hierarchies`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder.validator(UI_HIERARCHIES, NAME, Arc::new(Self))
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { Ok(problems(after)) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored levels on an update that does not send them.
        StoredRead::each(&Trigger::AnyUpdate, UI_HIERARCHIES, &["levels"])
    }
}

#[cfg(test)]
mod tests;
