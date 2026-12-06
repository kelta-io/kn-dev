//! Transactional picklist definition checks and merged-record validation (p2/15).
use crate::definitions::{invalid, text};
use crate::error::{FieldError, WriteError};
use crate::hooks::{DefaultsHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{self, Record, Tx};
use core_model::Collection;
use core_model::picklists::{OptionValue, Picklist, options_error};
use futures::{FutureExt as _, future::BoxFuture};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const GLOBAL: &str = "global-picklists";
const NAME: &str = "picklists";

/// Installs config checks; ordinary records use `validate_record` through the pipeline.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let rules = Arc::new(Rules);
    builder
        .validator("fields", NAME, rules.clone())
        .validator(GLOBAL, NAME, rules.clone())
        .defaults(GLOBAL, NAME, rules)
}

struct Rules;
impl DefaultsHook for Rules {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if let Some(name) = record.get("name").filter(|v| v.is_string())
                && !store::find_by(tx, context.collection, "name", name).await?.is_empty()
            {
                return Err(WriteError::Conflict {
                    code: "UNIQUE_VIOLATION",
                    detail: "A global picklist with this name already exists".into(),
                    meta: serde_json::Map::new(),
                });
            }
            if !record.contains_key("displayName") {
                record.insert("displayName".into(), record.get("name").cloned().unwrap_or(Value::Null));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Field("name".into()), GLOBAL, "name")]
    }
}

fn parse(value: &Value) -> Result<Picklist, String> {
    let config: Picklist = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if let Some(error) = config.config_error() {
        return Err(error);
    }
    Ok(config)
}

fn resolve(mut config: Picklist, globals: &BTreeMap<String, Record>) -> Result<Picklist, String> {
    if let Some(key) = config.global.take() {
        let source = globals
            .get(&key)
            .ok_or_else(|| format!("Global picklist '{key}' does not exist"))?;
        config.values = Some(
            serde_json::from_value(source.get("values").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?,
        );
        config.restricted = Some(source.get("restricted").and_then(Value::as_bool).unwrap_or(true));
    }
    Ok(config)
}

#[derive(Debug)]
enum ConfigurationError {
    Source(String),
    Default(String),
}
impl From<String> for ConfigurationError {
    fn from(value: String) -> Self {
        Self::Source(value)
    }
}
impl From<&str> for ConfigurationError {
    fn from(value: &str) -> Self {
        Self::Source(value.into())
    }
}
impl ConfigurationError {
    fn is_default(&self) -> bool {
        matches!(self, Self::Default(_))
    }
    fn message(self) -> String {
        match self {
            Self::Source(message) | Self::Default(message) => message,
        }
    }
}

/// Checks every source/controller in one collection without scanning or rewriting its records.
fn collection_error(fields: &[Record], globals: &BTreeMap<String, Record>) -> Result<(), ConfigurationError> {
    let mut configs = BTreeMap::new();
    for field in fields {
        let key = text(field, "fieldType").unwrap_or_default();
        let is_picklist = matches!(key, "PICKLIST" | "MULTI_PICKLIST");
        let config = field.get("picklist").filter(|v| !v.is_null());
        if is_picklist != config.is_some() {
            return Err("PICKLIST and MULTI_PICKLIST require picklist configuration; other types refuse it".into());
        }
        let Some(config) = config else {
            continue;
        };
        let config = parse(config)?;
        // Missing references belong to the generic p2/08 guard and its nested pointer/code.
        if config.global.as_ref().is_some_and(|name| !globals.contains_key(name)) {
            return Ok(());
        }
        let config = resolve(config, globals)?;
        if let Some(default) = field.get("defaultValue").filter(|v| !v.is_null())
            && let Some(error) = config.selection_error(
                default,
                None,
                key == "MULTI_PICKLIST",
                field.get("required").and_then(Value::as_bool).unwrap_or(false),
            )
        {
            return Err(ConfigurationError::Default(format!(
                "Invalid picklist default: {error}"
            )));
        }
        configs.insert(text(field, "name").unwrap_or_default().to_owned(), config);
    }
    for (name, config) in &configs {
        let Some(dependency) = &config.dependency else {
            continue;
        };
        let controller = fields
            .iter()
            .find(|f| text(f, "name") == Some(dependency.field.as_str()))
            .ok_or("Controller must belong to the same collection")?;
        if dependency.field == *name
            || text(controller, "fieldType") != Some("PICKLIST")
            || controller.get("active").and_then(Value::as_bool) == Some(false)
        {
            return Err("Controller must be an active scalar PICKLIST, never self".into());
        }
        let source = configs
            .get(&dependency.field)
            .ok_or("Controller has no picklist source")?;
        let controller_values: BTreeSet<&str> = source
            .values
            .iter()
            .flatten()
            .map(|option| option.value.as_str())
            .collect();
        let dependent_values: BTreeSet<&str> = config
            .values
            .iter()
            .flatten()
            .map(|option| option.value.as_str())
            .collect();
        for (key, values) in &dependency.mapping {
            if !controller_values.contains(key.as_str())
                || values.iter().any(|value| !dependent_values.contains(value.as_str()))
            {
                return Err("Dependency mapping must name existing controller and dependent options; deactivate referenced options instead of removing them".into());
            }
        }
        let mut visited = BTreeSet::new();
        let mut current = name.as_str();
        while let Some(next) = configs
            .get(current)
            .and_then(|c| c.dependency.as_ref())
            .map(|d| d.field.as_str())
        {
            if !visited.insert(current) {
                return Err("Picklist dependency cycle".into());
            }
            current = next;
        }
    }
    Ok(())
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(fields_type) = context.registry.get("fields") else {
                return Ok(Vec::new());
            };
            let Some(global_type) = context.registry.get(GLOBAL) else {
                return Ok(Vec::new());
            };
            let mut globals: BTreeMap<String, Record> = store::list(tx, global_type)
                .await?
                .into_iter()
                .filter_map(|r| text(&r, "name").map(str::to_owned).map(|name| (name, r)))
                .collect();
            // A global's write can change any collection's picklists. A field's write changes only
            // its own collection's (and, when it moves, the one it leaves): the other collections'
            // fields and the globals are as they were, so reading them would only cost a scan of
            // every field of the tenant per field write (a config apply writes hundreds).
            let mut fields = if context.collection.name() == GLOBAL {
                store::list(tx, fields_type).await?
            } else {
                let mut parents: Vec<&Value> = Vec::new();
                for parent in [after.get("collectionId"), before.and_then(|b| b.get("collectionId"))]
                    .into_iter()
                    .flatten()
                    .filter(|v| !v.is_null())
                {
                    if !parents.contains(&parent) {
                        parents.push(parent);
                    }
                }
                let mut fields = Vec::new();
                for parent in parents {
                    fields.extend(store::find_by(tx, fields_type, "collectionId", parent).await?);
                }
                fields
            };
            let attribute;
            if context.collection.name() == GLOBAL {
                attribute = "values";
                let options =
                    serde_json::from_value::<Vec<OptionValue>>(after.get("values").cloned().unwrap_or(Value::Null));
                let error = match options {
                    Ok(options) => options_error(&options),
                    Err(error) => Some(error.to_string()),
                };
                if let Some(error) = error {
                    return Ok(vec![invalid(attribute, error)]);
                }
                globals.insert(text(after, "name").unwrap_or_default().to_owned(), after.clone());
            } else {
                attribute = "picklist";
                fields.retain(|f| f.get("id") != after.get("id") || after.get("id").is_none());
                fields.push(after.clone());
            }
            let mut by_collection: BTreeMap<String, Vec<Record>> = BTreeMap::new();
            for field in fields {
                if let Some(parent) = text(&field, "collectionId") {
                    by_collection.entry(parent.into()).or_default().push(field);
                }
            }
            if context.collection.name() != GLOBAL {
                return Ok(by_collection
                    .values()
                    .find_map(|fields| field_problem(fields, &globals, before, after))
                    .into_iter()
                    .collect());
            }
            for fields in by_collection.values() {
                if let Err(error) = collection_error(fields, &globals) {
                    return Ok(vec![invalid(attribute, error.message())]);
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A global's write rechecks every collection's picklist fields against the globals; a
        // field's write rechecks its own collection's.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    "fields",
                    &[
                        "collectionId",
                        "name",
                        "fieldType",
                        "picklist",
                        "defaultValue",
                        "required",
                        "active",
                    ],
                );
                reads.extend(StoredRead::each(trigger, GLOBAL, &["name", "values", "restricted"]));
                reads
            })
            .collect()
    }
}

/// Membership and dependencies use one resolved definition snapshot, plus the locked record.
/// Unrelated PATCH does not require repairing historical invalid dependency pairs.
pub fn validate_record(collection: &Collection, body: &Record, before: Option<&Record>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let mut after = before.cloned().unwrap_or_default();
    after.extend(body.clone());
    for field in &collection.fields {
        let Some(config) = field
            .spec
            .picklist
            .as_ref()
            .and_then(|v| serde_json::from_value::<Picklist>(v.clone()).ok())
        else {
            continue;
        };
        let name = field.name();
        let value = after.get(name).unwrap_or(&Value::Null);
        // Types have already been checked by the generic validator.
        if (before.is_none() || body.contains_key(name))
            && let Some(error) = config.selection_error(
                value,
                before.and_then(|r| r.get(name)),
                field.config().many,
                field.required,
            )
        {
            errors.push(FieldError::new(name, "picklist", error));
        }
        if let Some(dependency) = &config.dependency {
            let changed = before.is_none()
                || before.is_some_and(|old| {
                    old.get(name) != after.get(name) || old.get(&dependency.field) != after.get(&dependency.field)
                });
            if changed && !config.dependency_allows(after.get(&dependency.field).unwrap_or(&Value::Null), value) {
                errors.push(FieldError::new(
                    name,
                    "picklist_dependency",
                    "Selection is not permitted by the controlling field",
                ));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn field(name: &str, config: Value) -> Record {
        serde_json::from_value(json!({"name":name,"fieldType":"PICKLIST","picklist":config})).unwrap()
    }
    #[test]
    fn dependencies_reject_cycles_foreign_controllers_and_removal_but_allow_inactive_mappings() {
        let source = json!({"values":[{"value":"x","active":false}]});
        let dependent = json!({"values":[{"value":"y"}],"dependency":{"field":"a","mapping":{"x":["y"]}}});
        let globals = BTreeMap::new();
        assert!(collection_error(&[field("a", source.clone()), field("b", dependent.clone())], &globals).is_ok());
        assert!(collection_error(&[field("b", dependent.clone())], &globals).is_err());
        let removed = json!({"values":[]});
        assert!(collection_error(&[field("a", removed), field("b", dependent.clone())], &globals).is_err());
        let cyclic = json!({"values":[{"value":"x"}],"dependency":{"field":"b","mapping":{"y":["x"]}}});
        assert!(collection_error(&[field("a", cyclic), field("b", dependent)], &globals).is_err());
        let mut multi = field("a", source);
        multi.insert("fieldType".into(), json!("MULTI_PICKLIST"));
        assert!(
            collection_error(
                &[
                    multi,
                    field("b", json!({"values":[],"dependency":{"field":"a","mapping":{}}}))
                ],
                &globals
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod record_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn merged_controller_patch_rejects_at_dependent_and_unrelated_history_is_untouched() {
        let mut collection = crate::testing::widgets();
        let mut controller = collection.field("name").unwrap().clone();
        controller.spec.picklist = Some(json!({"values":[{"value":"EU"},{"value":"NA"}]}));
        let mut dependent = controller.clone();
        dependent.spec.name = "country".into();
        dependent.required = false;
        dependent.spec.picklist = Some(
            json!({"values":[{"value":"DE"},{"value":"US"}],"dependency":{"field":"name","mapping":{"EU":["DE"],"NA":["US"]}}}),
        );
        collection.fields = vec![controller, dependent];
        let before: Record = serde_json::from_value(json!({"name":"EU","country":"DE"})).unwrap();
        let change = serde_json::from_value(json!({"name":"NA"})).unwrap();
        let errors = validate_record(&collection, &change, Some(&before));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code(), "picklist_dependency");
        assert_eq!(errors[0].pointer(), "/data/attributes/country");
        let cleared = serde_json::from_value(json!({"name":"NA","country":null})).unwrap();
        assert!(validate_record(&collection, &cleared, Some(&before)).is_empty());
        let invalid: Record = serde_json::from_value(json!({"name":"NA","country":"DE"})).unwrap();
        assert!(
            validate_record(
                &collection,
                &serde_json::from_value(json!({"notes":"update"})).unwrap(),
                Some(&invalid)
            )
            .is_empty()
        );
        assert!(
            validate_record(
                &collection,
                &serde_json::from_value(json!({"name":"NA"})).unwrap(),
                Some(&invalid)
            )
            .is_empty()
        );
    }
}

/// The picklist check of one `fields` write (kn-dev spec p8/17 C3: the save's hook and the plan
/// share it): `fields`, the written field's collection's fields with the merged row among them,
/// against the tenant's global picklists by name.
pub(crate) fn field_problem(
    fields: &[Record],
    globals: &BTreeMap<String, Record>,
    before: Option<&Record>,
    after: &Record,
) -> Option<FieldError> {
    let error = collection_error(fields, globals).err()?;
    let attribute =
        if error.is_default() && before.is_none_or(|old| old.get("defaultValue") != after.get("defaultValue")) {
            "defaultValue"
        } else {
            "picklist"
        };
    Some(invalid(attribute, error.message()))
}
