//! The rules of `ui-hierarchies` (kn-dev spec p2/42 C1, C2): `levels` meets kn-protocol's
//! `ui-hierarchy-levels.v1` (a `JSON` field's `schema` documents the value; this hook checks it),
//! its keys are unique, the root level has no parent, and every other level names an earlier
//! level's key as its parent or recurses on its own lookup. Field names are the list grammar's: a
//! level that names one its collection does not serve answers its read `400`. A level filter's
//! relative value (kn-dev spec p8/18 R13, kn-protocol `relative-value.v1`) stands where R11 says
//! on the level's collection: `invalidToken` at the value otherwise.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_model::Collection;
use core_views::relative::{self, FieldKind};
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

/// Whether a filter value is meant as a relative value: an object with a `$` member.
fn tokenish(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|members| members.keys().any(|key| key.starts_with('$')))
}

/// The `(collection, field)` pairs whose kind the tokens of `levels` need.
fn token_fields(levels: &[Value]) -> Vec<(String, String)> {
    let mut wanted = Vec::new();
    for level in levels {
        let collection = level.get("collection").and_then(Value::as_str).unwrap_or_default();
        for filter in level.get("filter").and_then(Value::as_array).into_iter().flatten() {
            if filter.get("value").is_some_and(tokenish)
                && let Some(field) = filter.get("field").and_then(Value::as_str)
            {
                wanted.push((collection.to_owned(), field.to_owned()));
            }
        }
    }
    wanted
}

/// Each level filter's token against its field (kn-dev spec p8/18 R10, R11, R13). `kind` names
/// a field's kind, `None` for a collection or field the tenant does not have: that name answers
/// the level's read `400`, so its token is not judged here.
pub fn token_problems(levels: &[Value], kind: impl Fn(&str, &str) -> Option<FieldKind>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        let collection = level.get("collection").and_then(Value::as_str).unwrap_or_default();
        for (at, filter) in level
            .get("filter")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(value) = filter.get("value").filter(|value| tokenish(value)) else {
                continue;
            };
            let field = filter.get("field").and_then(Value::as_str).unwrap_or_default();
            let op = filter.get("op").and_then(Value::as_str).unwrap_or_default();
            let Some(kind) = kind(collection, field) else {
                continue;
            };
            if let Some(message) = relative::problem(value, kind, op) {
                errors.push(FieldError::new(
                    &format!("levels/{index}/filter/{at}/value"),
                    relative::INVALID_TOKEN,
                    message,
                ));
            }
        }
    }
    errors
}

/// The kind of each wanted field: a system collection's from the registry, a user collection's
/// from its stored definition, read in the write's transaction.
async fn field_kinds(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    wanted: Vec<(String, String)>,
) -> Result<BTreeMap<(String, String), FieldKind>, WriteError> {
    let mut kinds = BTreeMap::new();
    let mut loaded: BTreeMap<String, Option<core_storage::definition::UserCollection>> = BTreeMap::new();
    for (collection, field) in wanted {
        // Kn-dev spec p9/13 R5: `id` is a kind of its own, of any collection that exists.
        let found = if field == relative::ID_FIELD {
            let exists = context.registry.get(&collection).is_some() || {
                if !loaded.contains_key(&collection) {
                    let user = match tx {
                        Tx::Tenant(tenant) => {
                            core_storage::definition::load_by_name(tenant, &collection, false).await?
                        }
                        _ => None,
                    };
                    loaded.insert(collection.clone(), user);
                }
                loaded.get(&collection).is_some_and(Option::is_some)
            };
            exists.then(|| FieldKind::id_of(&collection))
        } else if let Some(system) = context.registry.get(&collection) {
            system.field(&field).map(|field| {
                FieldKind::of(
                    &field.spec.type_key,
                    field.spec.reference.as_ref().map(core_model::ReferenceSpec::target),
                )
            })
        } else {
            if !loaded.contains_key(&collection) {
                let user = match tx {
                    Tx::Tenant(tenant) => core_storage::definition::load_by_name(tenant, &collection, false).await?,
                    _ => None,
                };
                loaded.insert(collection.clone(), user);
            }
            loaded
                .get(&collection)
                .and_then(Option::as_ref)
                .and_then(|user| user.field(&field))
                .and_then(|user| user.spec().ok())
                .map(|spec| {
                    FieldKind::of(
                        &spec.type_key,
                        spec.reference.as_ref().map(core_model::ReferenceSpec::target),
                    )
                })
        };
        if let Some(kind) = found {
            kinds.insert((collection, field), kind);
        }
    }
    Ok(kinds)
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
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let errors = problems(after);
            if !errors.is_empty() {
                return Ok(errors);
            }
            let levels = after
                .get("levels")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let wanted = token_fields(levels);
            if wanted.is_empty() {
                return Ok(errors);
            }
            let kinds = field_kinds(&context, tx, wanted).await?;
            Ok(token_problems(levels, |collection, field| {
                kinds.get(&(collection.to_owned(), field.to_owned())).copied()
            }))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored levels on an update that does not send them; a level filter's
        // relative value is judged against its collection's fields (kn-dev spec p8/18 R13).
        let mut reads = StoredRead::each(&Trigger::AnyUpdate, UI_HIERARCHIES, &["levels"]);
        for trigger in [Trigger::AnyCreate, Trigger::AnyUpdate] {
            reads.extend(StoredRead::each(
                &trigger,
                "fields",
                &["name", "fieldType", "active", "referenceTarget"],
            ));
            reads.push(StoredRead::new(trigger, "collections", "name"));
        }
        reads
    }
}

#[cfg(test)]
mod tests;
