//! The rules of `ui-view-templates` (kn-dev spec p8/33 R1, R6): a row's `definition` has the
//! `view-template.v1` shape, and a new row's name is a tenant's own (`tenant.`) or one a module's
//! package apply or a reset of packaged content creates. Nothing else is checked at save: the
//! fill and the view save report a component or a prop to the same author.

use std::sync::Arc;

use core_model::{Collection, SystemCollectionRegistry};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;

use crate::actor::Actor;
use crate::error::{FieldError, VALIDATION_FAILED, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection.
pub const UI_VIEW_TEMPLATES: &str = "ui-view-templates";
/// The hook name in the binding snapshot.
pub const NAME: &str = "ui-view-template-rules";
/// The `$id` of the template definition schema.
pub const SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/ui/view-template.v1.schema.json";

const TENANT_PREFIX: &str = "tenant.";
/// What a reset re-creates a packaged row with.
const CONTENT: [&str; 6] = ["label", "description", "kind", "definition", "sortOrder", "active"];

/// The save hook of `ui-view-templates`.
#[derive(Debug, Default)]
pub struct Rules;

impl Rules {
    /// Binds the validator.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder.validator(UI_VIEW_TEMPLATES, NAME, Arc::new(Self))
    }
}

/// Whether a new row may be named `name`: a caller's own `tenant.` name, a name under the applying
/// module's `<id>.` (kn-dev spec p4/08 C13), or the packaged content of that name (a reset).
fn name_problem(
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    caller: bool,
    module: Option<&str>,
    after: &Record,
) -> Option<FieldError> {
    let name = after.get("name").and_then(Value::as_str).unwrap_or_default();
    let under_module = module.is_some_and(|id| {
        name.strip_prefix(id)
            .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1)
    });
    if !caller || name.starts_with(TENANT_PREFIX) || under_module {
        return None;
    }
    let packaged = crate::packaged::rows(registry, collection)
        .into_iter()
        .find(|row| row.get("name").and_then(Value::as_str) == Some(name));
    if packaged.is_some_and(|row| CONTENT.iter().all(|field| row.get(*field) == after.get(*field))) {
        return None;
    }
    Some(FieldError::new(
        "name",
        VALIDATION_FAILED,
        "A tenant's view template name starts tenant.",
    ))
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let definition = after.get("definition").unwrap_or(&Value::Null);
            let mut errors = crate::theme::shape("definition", SCHEMA_ID, definition);
            // The name is immutable: only a create chooses one.
            if before.is_none() {
                let caller = matches!(
                    context.actor,
                    Actor::User { .. } | Actor::Guest { .. } | Actor::PlatformAdmin { .. }
                );
                let module = context.pipeline.apply().and_then(crate::apply::ApplyContext::module);
                errors.extend(name_problem(
                    context.registry,
                    context.collection,
                    caller,
                    module,
                    after,
                ));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn registry() -> SystemCollectionRegistry {
        crate::testing::registry_with(&[], Vec::new())
    }

    fn at(errors: &[FieldError]) -> Vec<&str> {
        errors.iter().map(|e| e.field.as_deref().unwrap_or_default()).collect()
    }

    /// Spec p8/33 R6, R17, R18: every seeded row passes its own shape and name rule.
    #[test]
    fn seeded_rows_pass() {
        let registry = registry();
        let collection = registry.get(UI_VIEW_TEMPLATES).expect("the collection");
        let rows = crate::packaged::rows(&registry, collection);
        assert_eq!(rows.len(), 2);
        for row in rows {
            let definition = &row["definition"];
            assert_eq!(shape(definition), Vec::<&str>::new(), "{}", row["name"]);
            assert!(
                name_problem(&registry, collection, true, None, &row).is_none(),
                "a reset may create {}",
                row["name"]
            );
        }
    }

    fn shape(definition: &Value) -> Vec<String> {
        crate::theme::shape("definition", SCHEMA_ID, definition)
            .iter()
            .filter_map(|e| e.field.clone())
            .collect()
    }

    /// R2, R6: the four additions are closed; every other member is `view.v1`'s to judge.
    #[test]
    fn markers_are_closed_and_every_other_member_is_open() {
        let open = json!({"schemaVersion": 1, "anything": {"a": 1}, "nodes": [
            {"kind": "component", "extra": true, "when": "keyFields", "unless": "fields.all",
             "optional": true, "props": {"a": [{"$fill": "collection"}]},
             "slots": {"x": [{"$nodes": "relatedTabs"}]}},
        ]});
        assert_eq!(shape(&open), Vec::<String>::new());
        for (bad, at) in [
            (json!({"nodes": []}), "definition"),
            (json!({"schemaVersion": 1}), "definition"),
            (json!({"schemaVersion": 2, "nodes": []}), "definition/schemaVersion"),
            (
                json!({"schemaVersion": 1, "nodes": [{"when": "nope"}]}),
                "definition/nodes/0/when",
            ),
            (
                json!({"schemaVersion": 1, "nodes": [{"$nodes": "nope"}]}),
                "definition/nodes/0/$nodes",
            ),
            (
                json!({"schemaVersion": 1, "nodes": [{"props": {"a": {"$fill": "nope"}}}]}),
                "definition/nodes/0/props/a/$fill",
            ),
            (
                json!({"schemaVersion": 1, "nodes": [{"props": {"a": {"$nodes": "fields.all"}}}]}),
                "definition/nodes/0/props/a",
            ),
        ] {
            let found = shape(&bad);
            assert!(found.iter().any(|f| f.starts_with(at)), "{bad}: {found:?}");
        }
    }

    /// R1: a caller's own names start `tenant.`; a module's apply takes its own namespace.
    #[test]
    fn name_prefix() {
        let registry = registry();
        let collection = registry.get(UI_VIEW_TEMPLATES).expect("the collection");
        let row = |name: &str| Record::from_iter([("name".to_owned(), json!(name))]);
        let problem = |caller, module, name: &str| {
            let found: Vec<FieldError> = name_problem(&registry, collection, caller, module, &row(name))
                .into_iter()
                .collect();
            at(&found).len()
        };
        assert_eq!(problem(true, None, "tenant.queue"), 0);
        assert_eq!(problem(true, None, "core.templates.mine"), 1);
        assert_eq!(problem(true, None, "kn-x.queue"), 1);
        assert_eq!(problem(true, Some("kn-x"), "kn-x.queue"), 0);
        assert_eq!(problem(false, None, "core.templates.mine"), 0);
    }
}
