#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::testing::registry_with;

fn types() -> ConfigTypes {
    ConfigTypes::new(Arc::new(registry_with(&[], Vec::new())))
}

/// The config types are the kernel's and the core package's config-kind tenant collections.
#[test]
fn phase1_types() {
    let types = types();
    let names: Vec<&str> = types.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "activity-sources",
            "analytics-schemas",
            "apis",
            "approval-processes",
            "auth-methods",
            "calculation-kinds",
            "channel-providers",
            "collections",
            "components",
            "connected-apps",
            "connectors",
            "credential-types",
            "credentials",
            "currencies",
            "decision-tables",
            "document-assets",
            "document-templates",
            "egress-hosts",
            "erasure-reasons",
            "erasure-rules",
            "event-types",
            "field-types",
            "fields",
            "flow-tools",
            "flows",
            "form-templates",
            "global-picklists",
            "job-types",
            "lifecycles",
            "list-views",
            "llm-models",
            "llm-prompts",
            "llm-protocols",
            "llm-recordings",
            "member-quotas",
            "message-templates",
            "metrics",
            "node-quotas",
            "notification-categories",
            "notification-channels",
            "oidc-providers",
            "org-node-templates",
            "org-node-types",
            "permissions",
            "profile-field-permissions",
            "profile-object-permissions",
            "profile-system-permissions",
            "profiles",
            "reach-relations",
            "report-folders",
            "reports",
            "retention-policies",
            "scheduled-jobs",
            "seal-rules",
            "setting-values",
            "snapshot-specs",
            "trigger-types",
            "ui-hierarchies",
            "ui-menus",
            "ui-messages",
            "ui-record-actions",
            "ui-routes",
            "ui-setup-categories",
            "ui-slot-assignments",
            "ui-themes",
            "ui-view-templates",
            "ui-views",
            "validation-rules",
        ]
    );
    let fields = types.get("fields").unwrap();
    assert_eq!(fields.schema_id, schema::config_type_id("fields"));
    assert_eq!(fields.schema_hash, schema::schema_hash(&fields.schema));
    assert_eq!(fields.package, "core");
}

/// F1–F6: attributes only; no audit, system-maintained, derived or null attribute; a by-id
/// reference as its target's key; explicit values kept.
#[test]
fn item_form_rules() {
    let types = types();
    let fields = types.collection("fields").unwrap();
    let record: Record = json!({
        "id": "0190a0b0-0000-7000-8000-000000000001",
        "collectionId": "0190a0b0-0000-7000-8000-000000000002",
        "name": "title",
        "fieldType": "STRING",
        "columnName": "title",
        "referenceTarget": null,
        "indexed": false,
        "description": null,
        "required": false,
        "createdAt": "2026-01-01T00:00:00Z",
        "fieldTypeConfig": {"a": null}
    })
    .as_object()
    .cloned()
    .unwrap();
    let form = item_form(fields, &record, &mut |target, _| {
        (target == "collections").then(|| "orders".to_owned())
    });
    assert_eq!(
        Value::Object(form),
        json!({"collectionId": "orders", "name": "title", "fieldType": "STRING", "required": false,
               "fieldTypeConfig": {"a": null}})
    );
}

/// G5 runs only for a type on a cycle of the types its required properties may reference:
/// `ui-routes` (a redirect names a route), not `fields` (a collection's display field is
/// optional).
#[test]
fn required_cycles_by_type() {
    let types = types();
    assert!(types.may_close_required_cycle("ui-routes"));
    for name in ["fields", "collections", "setting-values", "profile-system-permissions"] {
        assert!(!types.may_close_required_cycle(name), "{name}");
    }
}

/// Kn-dev spec p9/08 C14: two nodes' values of one key are no tree item and no graph node; the
/// tenant's value of the key is.
#[test]
fn node_rows_are_not_tree_items() {
    let types = types();
    let value = |id: &str, scope: &str, node: Option<&str>| {
        json!({"id": id, "scope": scope, "key": "ui.theme.active", "value": "dark",
               "profileId": null, "userId": null, "orgNodeId": node})
        .as_object()
        .unwrap()
        .clone()
    };
    let rows = BTreeMap::from([(
        "setting-values".to_owned(),
        vec![
            value("019a3d6e-0000-7000-8000-000000000001", "tenant", None),
            value(
                "019a3d6e-0000-7000-8000-000000000002",
                "org-node",
                Some("019a3d6e-0000-7000-8000-0000000000a1"),
            ),
            value(
                "019a3d6e-0000-7000-8000-000000000003",
                "org-node",
                Some("019a3d6e-0000-7000-8000-0000000000a2"),
            ),
        ],
    )]);
    let snapshot = build(&types, &Hooks::default(), &NoPlatformRows, rows, &HashMap::new());
    let values: Vec<&NodeId> = snapshot.items.keys().filter(|n| n.kind == "setting-values").collect();
    assert_eq!(values.len(), 1, "{values:?}");
    assert_eq!(values[0].key, "tenant:ui.theme.active");
}
