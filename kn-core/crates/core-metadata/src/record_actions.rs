//! The rules of `ui-record-actions` (kn-dev spec p8/23 R11-R14): the row's `config` meets its
//! kind's shape (`ui-record-action-config.v1`), every `{"$record": <field>}` token and every field
//! the config names is a field of the collection (`recordActionFieldUnknown`), and `visibleWhen`
//! compiles as a BOOLEAN formula over the collection's fields (`recordActionWhenInvalid`).
//!
//! What the config graph keeps: `collection` and `profile` (reference fields), a `flow` action's
//! flow and a `create-related` action's collection and field (`x-kn-ref`s of the config schema),
//! all `restrict`.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_model::kernel::FIELDS;
use core_storage::definition;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

use crate::definitions::{invalid, tenant_tx, text};
use crate::error::{FieldError, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection.
pub const UI_RECORD_ACTIONS: &str = "ui-record-actions";
/// The hook name in the binding snapshot.
pub const NAME: &str = "ui-record-action-rules";
/// `400`: the config names a field the collection does not have.
pub const FIELD_UNKNOWN: &str = "recordActionFieldUnknown";
/// `400`: `visibleWhen` is not a BOOLEAN formula over the collection's fields.
pub const WHEN_INVALID: &str = "recordActionWhenInvalid";

/// `400` at `kind`: a `selection` action is an `update` or a `flow` (kn-dev spec p8/26 R8).
pub const SCOPE_KIND: &str = "recordActionScopeKind";
/// `400` at `visibleWhen`: a `selection` action has no record to judge (R8).
pub const SCOPE_WHEN: &str = "recordActionScopeWhen";
/// `400` at the token: a `selection` action takes no `{"$record": …}` value (R10).
pub const SCOPE_BINDING: &str = "recordActionScopeBinding";

/// The `$id` of the config schema.
pub const CONFIG_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/ui/ui-record-action-config.v1.schema.json";
/// The `$id` of the confirmation schema.
pub const CONFIRM_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/ui/ui-record-action-confirm.v1.schema.json";

/// The kinds, and the member each one's config must carry.
const KINDS: [(&str, &str); 6] = [
    ("route", "route"),
    ("update", "set"),
    ("flow", "flow"),
    ("module", "action"),
    ("create-related", "collection"),
    ("log-activity", "entryType"),
];

/// The save hooks of `ui-record-actions`.
pub struct Rules {
    settings: Settings,
}

impl Rules {
    /// Binds the validator.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        builder.validator(
            UI_RECORD_ACTIONS,
            NAME,
            Arc::new(Self {
                settings: settings.clone(),
            }),
        )
    }
}

/// The paths under `value` that hold a `$`-keyed binding (R10), as pointers below `at`.
fn bindings(value: &Value, at: &str, found: &mut Vec<String>) {
    match value {
        Value::Object(map) if map.keys().any(|key| key.starts_with('$')) => found.push(at.to_owned()),
        Value::Object(map) => {
            for (key, inner) in map {
                bindings(inner, &format!("{at}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                bindings(inner, &format!("{at}/{index}"), found);
            }
        }
        _ => {}
    }
}

/// The problems of a `scope: selection` row that need no other record (kn-dev spec p8/26 R8, R10).
pub fn scope_problems(scope: &str, kind: &str, config: &Value, visible_when: Option<&str>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if scope != "selection" {
        return errors;
    }
    if !matches!(kind, "update" | "flow") {
        errors.push(FieldError::new(
            "kind",
            SCOPE_KIND,
            "A selection action is an update or a flow",
        ));
    }
    if visible_when.is_some_and(|e| !e.trim().is_empty()) {
        errors.push(FieldError::new(
            "visibleWhen",
            SCOPE_WHEN,
            "A selection action has no record to judge: eligibility is per row when it runs",
        ));
    }
    let mut found = Vec::new();
    bindings(config, "config", &mut found);
    for at in found {
        errors.push(FieldError::new(
            &at,
            SCOPE_BINDING,
            "A selection action takes no value read from a record; a value that differs per row is a flow's job",
        ));
    }
    errors
}

/// Every `{"$record": …}` token under `value` (R13): one key naming a field of `fields`; any other
/// `$`-keyed object is an unknown binding.
fn tokens(value: &Value, at: &str, fields: &BTreeSet<String>, errors: &mut Vec<FieldError>) {
    match value {
        Value::Object(map) if map.keys().any(|key| key.starts_with('$')) => {
            match (map.len(), map.get("$record").and_then(Value::as_str)) {
                (1, Some(field)) if fields.contains(field) => {}
                (1, Some(field)) => errors.push(FieldError::new(
                    at,
                    FIELD_UNKNOWN,
                    format!("The collection has no field '{field}' for the token to read"),
                )),
                _ => errors.push(invalid(
                    at,
                    "The only binding a record action takes is {\"$record\": \"<field>\"}",
                )),
            }
        }
        Value::Object(map) => {
            for (key, inner) in map {
                tokens(inner, &format!("{at}/{key}"), fields, errors);
            }
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                tokens(inner, &format!("{at}/{index}"), fields, errors);
            }
        }
        _ => {}
    }
}

/// Every problem of `config` that needs the names of the collection's fields. `child` is the
/// `create-related` child's fields, `None` when the child is not a user collection.
pub fn config_problems(
    kind: &str,
    config: &Value,
    fields: &BTreeSet<String>,
    child: Option<&BTreeSet<String>>,
) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let audit: BTreeSet<String> = core_model::spec::audit_fields()
        .iter()
        .map(|a| a.name.clone())
        .collect();
    match kind {
        "route" => {
            if let Some(params) = config.get("params") {
                tokens(params, "config/params", fields, &mut errors);
            }
        }
        "update" => {
            for (key, value) in config.get("set").and_then(Value::as_object).into_iter().flatten() {
                let at = format!("config/set/{key}");
                if !fields.contains(key) {
                    errors.push(FieldError::new(
                        &at,
                        FIELD_UNKNOWN,
                        format!("The collection has no field '{key}'"),
                    ));
                } else if audit.contains(key) {
                    errors.push(invalid(&at, format!("Field '{key}' is set by the platform")));
                }
                tokens(value, &at, fields, &mut errors);
            }
        }
        "module" => {
            if let Some(parameters) = config.get("parameters") {
                tokens(parameters, "config/parameters", fields, &mut errors);
            }
        }
        "create-related" => {
            if let Some(child) = child {
                let field = config.get("field").and_then(Value::as_str).unwrap_or_default();
                if !child.contains(field) {
                    errors.push(FieldError::new(
                        "config/field",
                        FIELD_UNKNOWN,
                        format!("The child collection has no field '{field}'"),
                    ));
                }
                for key in config
                    .get("values")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flat_map(Map::keys)
                {
                    if !child.contains(key) {
                        errors.push(FieldError::new(
                            &format!("config/values/{key}"),
                            FIELD_UNKNOWN,
                            format!("The child collection has no field '{key}'"),
                        ));
                    }
                }
            }
            if let Some(values) = config.get("values") {
                tokens(values, "config/values", fields, &mut errors);
            }
        }
        // Kn-dev spec p8/25 R27: the one token a `log-activity` takes is its assignee's.
        "log-activity" => {
            if let Some(assignee) = config.get("assignee").filter(|a| a.is_object()) {
                tokens(assignee, "config/assignee", fields, &mut errors);
            }
        }
        _ => {}
    }
    errors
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
            let null = Value::Null;
            let mut errors = crate::theme::shape("config", CONFIG_SCHEMA_ID, after.get("config").unwrap_or(&null));
            if let Some(confirm) = after.get("confirm").filter(|v| !v.is_null()) {
                errors.extend(crate::theme::shape("confirm", CONFIRM_SCHEMA_ID, confirm));
            }
            if !errors.is_empty() {
                return Ok(errors);
            }
            let kind = text(after, "kind").unwrap_or_default();
            let config = after.get("config").unwrap_or(&null);
            let scope_errors = scope_problems(
                text(after, "scope").unwrap_or("record"),
                kind,
                config,
                text(after, "visibleWhen"),
            );
            if !scope_errors.is_empty() {
                return Ok(scope_errors);
            }
            if !KINDS
                .iter()
                .any(|(name, member)| *name == kind && config.get(*member).is_some())
            {
                return Ok(vec![invalid(
                    "config",
                    format!("The config does not have the shape of kind '{kind}'"),
                )]);
            }
            let collection = text(after, "collection").unwrap_or_default();
            // A collection the tenant lacks is the reference check's (`400 reference`).
            let user = crate::related_lists::user_fields(tx, context.registry, collection).await?;
            let own: Option<BTreeSet<String>> = match (&user, context.registry.get(collection)) {
                (Some(fields), _) => Some(
                    fields
                        .iter()
                        .filter(|(_, f)| f.active)
                        .map(|(n, _)| n.clone())
                        .collect(),
                ),
                (None, Some(system)) => Some(system.fields.iter().map(|f| f.name().to_owned()).collect()),
                (None, None) => None,
            };
            let Some(own) = own else {
                return Ok(Vec::new());
            };
            let child = if kind == "create-related" {
                let name = config.get("collection").and_then(Value::as_str).unwrap_or_default();
                crate::related_lists::user_fields(tx, context.registry, name)
                    .await?
                    .map(|fields| fields.into_iter().filter(|(_, f)| f.active).map(|(n, _)| n).collect())
            } else {
                None
            };
            errors.extend(config_problems(kind, config, &own, child.as_ref()));
            // Kn-dev spec p8/25 R27: `{"$record": f}` as the assignee reads a to-one user reference.
            if kind == "log-activity"
                && let Some(field) = config.pointer("/assignee/$record").and_then(Value::as_str)
                && let Some(facts) = user.as_ref().and_then(|fields| fields.get(field))
                && (!facts.reference || facts.target.as_deref() != Some("users"))
            {
                errors.push(invalid(
                    "config/assignee",
                    format!("Field '{field}' does not reference a user"),
                ));
            }
            if kind == "create-related" {
                // The child's field must reference this collection.
                let name = config.get("collection").and_then(Value::as_str).unwrap_or_default();
                let field = config.get("field").and_then(Value::as_str).unwrap_or_default();
                if let Some(facts) = crate::related_lists::user_fields(tx, context.registry, name).await?
                    && let Some(facts) = facts.get(field)
                    && (!facts.reference || facts.target.as_deref() != Some(collection))
                {
                    errors.push(invalid(
                        "config/field",
                        format!("Field '{field}' of '{name}' does not reference '{collection}'"),
                    ));
                }
            }
            if let Some(expression) = text(after, "visibleWhen").filter(|e| !e.trim().is_empty()) {
                errors.extend(self.when_problems(&context, tx, collection, expression).await?);
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    FIELDS,
                    &[
                        "collectionId",
                        "name",
                        "columnName",
                        "fieldType",
                        "active",
                        "formula",
                        "referenceTarget",
                        "relationshipType",
                        "systemMaintained",
                    ],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    "field-types",
                    &["key", "computed", "storageType", "companions"],
                ));
                reads.extend(StoredRead::each(trigger, "collections", &["name", "systemCollection"]));
                reads
            })
            .collect()
    }
}

impl Rules {
    /// `visibleWhen` compiled as a BOOLEAN formula over the collection's fields (R14).
    async fn when_problems(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        collection: &str,
        expression: &str,
    ) -> Result<Vec<FieldError>, WriteError> {
        let problem = when_problem(&self.settings, context, tx, collection, expression, false).await?;
        Ok(problem
            .map(|(detail, diagnostics)| {
                FieldError::new("visibleWhen", WHEN_INVALID, detail)
                    .with_meta(Map::from_iter([("diagnostics".to_owned(), diagnostics)]))
            })
            .into_iter()
            .collect())
    }
}

/// What is wrong with `expression` as a BOOLEAN formula over the fields of the user collection
/// `collection`: a fixed sentence and its diagnostics. `refuse_protected` also refuses a
/// formula that reads an encrypted field (kn-dev spec p8/24 R4). Shared by a record action's
/// `visibleWhen` (p8/23 R14) and a related list's (p8/24 R19).
pub(crate) async fn when_problem(
    settings: &Settings,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    collection: &str,
    expression: &str,
    refuse_protected: bool,
) -> Result<Option<(&'static str, Value)>, WriteError> {
    if !matches!(tx, Tx::Tenant(_)) {
        return Ok(None);
    }
    let Some(mut user) = definition::load_by_name(tenant_tx(tx)?, collection, false).await? else {
        return Ok(Some((
            "visibleWhen needs a user collection: a system collection's fields are not formula sources",
            json!([]),
        )));
    };
    let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
    user.field_types = catalog.entries().cloned().collect();
    let options = FormulaOptions::resolve(settings, tx.tenant()).await?;
    let host = match tx.tenant() {
        Some(tenant) => context.pipeline.host_data(tenant).await,
        None => None,
    };
    let formulas =
        CollectionFormulas::compile_user_with(&user, context.registry, crate::rules::stored_limits(), host.as_ref())
            .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
    let program = match crate::rules::compile_validation_rule(&formulas, expression, options.limits)
        // Kn-dev spec p8/40 R41: the client judges it over the record alone.
        .and_then(|program| formulas.without_paths(program, expression))
    {
        Ok(program) => program,
        Err(diagnostic) => return Ok(Some(("The formula is invalid", json!([diagnostic])))),
    };
    if refuse_protected {
        let reads = formulas.closure(&program);
        if user
            .fields
            .iter()
            .any(|field| field.attributes.encrypted && reads.contains(&field.name))
        {
            let diagnostic = core_formula::Diagnostic {
                code: crate::conditions::PROTECTED_FIELD.to_owned(),
                message: "A condition cannot read a protected field".to_owned(),
                position: None,
            };
            return Ok(Some(("The formula is invalid", json!([diagnostic]))));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn at(errors: &[FieldError]) -> Vec<(&str, &str)> {
        errors
            .iter()
            .map(|e| (e.field.as_deref().unwrap_or_default(), e.code()))
            .collect()
    }

    /// R13: a token names a field of the collection; no other binding stands.
    #[test]
    fn tokens_name_fields_and_nothing_else_binds() {
        let own = fields(&["status", "owner", "createdAt"]);
        let ok = config_problems(
            "update",
            &json!({"set": {"status": "done", "owner": {"$record": "owner"}}}),
            &own,
            None,
        );
        assert!(ok.is_empty(), "{ok:?}");
        let bad = config_problems(
            "update",
            &json!({"set": {"status": {"$record": "nope"}, "missing": 1, "createdAt": 1, "owner": {"$route": "id"}}}),
            &own,
            None,
        );
        assert_eq!(
            at(&bad),
            [
                ("config/set/status", FIELD_UNKNOWN),
                ("config/set/missing", FIELD_UNKNOWN),
                ("config/set/createdAt", crate::error::VALIDATION_FAILED),
                ("config/set/owner", crate::error::VALIDATION_FAILED),
            ]
        );
    }

    /// Kn-dev spec p8/26 R8, R10: a selection action is an update or flow, has no `visibleWhen`
    /// and takes no `$record` value.
    #[test]
    fn selection_scope_rules() {
        let ok = scope_problems("selection", "update", &json!({"set": {"status": "done"}}), None);
        assert!(ok.is_empty(), "{ok:?}");
        assert!(scope_problems("record", "route", &json!({"route": "r"}), Some("a = 1")).is_empty());
        let bad = scope_problems(
            "selection",
            "route",
            &json!({"set": {"owner": {"$record": "owner"}}}),
            Some("status = 'x'"),
        );
        assert_eq!(
            at(&bad),
            [
                ("kind", SCOPE_KIND),
                ("visibleWhen", SCOPE_WHEN),
                ("config/set/owner", SCOPE_BINDING)
            ]
        );
    }

    /// R12/R13: a route's params, a module's parameters and a create-related action's values take
    /// tokens; a create-related child field must exist.
    #[test]
    fn other_kinds_check_their_tokens_and_child_fields() {
        let own = fields(&["status"]);
        let child = fields(&["parent", "title"]);
        assert!(
            config_problems(
                "route",
                &json!({"route": "r", "params": {"id": {"$record": "status"}}}),
                &own,
                None
            )
            .is_empty()
        );
        let route = config_problems(
            "route",
            &json!({"route": "r", "params": {"id": {"$record": "x"}}}),
            &own,
            None,
        );
        assert_eq!(at(&route), [("config/params/id", FIELD_UNKNOWN)]);
        let module = config_problems(
            "module",
            &json!({"action": "a", "parameters": {"p": [{"$record": "x"}]}}),
            &own,
            None,
        );
        assert_eq!(at(&module), [("config/parameters/p/0", FIELD_UNKNOWN)]);
        let related = config_problems(
            "create-related",
            &json!({"collection": "c", "field": "gone", "values": {"nope": {"$record": "status"}}}),
            &own,
            Some(&child),
        );
        assert_eq!(
            at(&related),
            [("config/field", FIELD_UNKNOWN), ("config/values/nope", FIELD_UNKNOWN)]
        );
    }
}
