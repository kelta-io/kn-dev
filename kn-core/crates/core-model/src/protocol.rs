//! The kn-protocol schemas kn-core embeds (spec p2/08 → Definition keys added, Publishing): the
//! schemas a `JSON` field's `schema` may name, and the config type meta-schema. `kn-core/schemas`
//! is a link to kn-protocol's `schemas/`, so they are read in place (kn-dev spec ops/monorepo D6).

use std::sync::LazyLock;

use serde_json::Value;

/// The `$id` base of kn-protocol's schemas.
pub const PROTOCOL_BASE: &str = "https://schemas.kelta.io/kn-protocol/schemas/";

/// The `$id` base of core's generated config type schemas.
pub const CONFIG_TYPES_BASE: &str = "https://schemas.kelta.io/kn-protocol/schemas/config/types/";

/// `config-type-schema.v1`: what a generated config type schema may contain.
pub const META_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/config/config-type-schema.v1.schema.json";

/// `assignable-profiles.v1`: the value of `profiles.assignableProfiles` (kn-dev spec p9/07 R5).
pub const ASSIGNABLE_PROFILES_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/authz/assignable-profiles.v1.schema.json";
/// `unique-constraints.v1`: the value of `collections.uniqueConstraints` (spec p2/05, p2/08).
pub const UNIQUE_CONSTRAINTS_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/metadata/unique-constraints.v1.schema.json";

/// `ledger.v1`: the value of `collections.ledger` (kn-dev spec p10/04).
pub const LEDGER_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/metadata/ledger.v1.schema.json";
/// `range-keys.v1`: the value of `collections.rangeKeys` (kn-dev spec p2/48).
pub const RANGE_KEYS_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/metadata/range-keys.v1.schema.json";

/// `related-lists.v1`: the value of `collections.relatedLists` (kn-dev spec p8/23 R1).
pub const RELATED_LISTS_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/metadata/related-lists.v1.schema.json";

/// `key-fields.v1`: the value of `collections.keyFields` (kn-dev spec p8/23 R8).
pub const KEY_FIELDS_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/metadata/key-fields.v1.schema.json";

/// `composer.v1`: the value of `collections.composer` (kn-dev spec p8/25 R9).
pub const COMPOSER_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/metadata/composer.v1.schema.json";

/// `field-display.v1`: the value of `fields.display` (kn-dev spec p8/14 R17).
pub const FIELD_DISPLAY_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/metadata/field-display.v1.schema.json";

/// `column-display.v1`: the value of `list-views.columnDisplay` (kn-dev spec p8/14 R24).
pub const COLUMN_DISPLAY_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/ui/column-display.v1.schema.json";

/// `derive.v1`: the value of `fields.derive` (kn-dev spec p8/16).
pub const DERIVE_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/metadata/derive.v1.schema.json";

/// `money-field.v1`: the value of `fields.money` (kn-dev spec p10/03 R2).
pub const MONEY_FIELD_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/metadata/money-field.v1.schema.json";

/// The embedded files: (path under kn-protocol's `schemas/`, contents).
const FILES: [(&str, &str); 65] = [
    (
        "config/org-node-template-seed.v1.schema.json",
        include_str!("../../../schemas/config/org-node-template-seed.v1.schema.json"),
    ),
    (
        "config/org-node-template-settings.v1.schema.json",
        include_str!("../../../schemas/config/org-node-template-settings.v1.schema.json"),
    ),
    (
        "config/org-node-type-parents.v1.schema.json",
        include_str!("../../../schemas/config/org-node-type-parents.v1.schema.json"),
    ),
    (
        "metadata/money-field.v1.schema.json",
        include_str!("../../../schemas/metadata/money-field.v1.schema.json"),
    ),
    (
        "metadata/derive.v1.schema.json",
        include_str!("../../../schemas/metadata/derive.v1.schema.json"),
    ),
    (
        "metadata/formula.v1.schema.json",
        include_str!("../../../schemas/metadata/formula.v1.schema.json"),
    ),
    (
        "metadata/rollup.v1.schema.json",
        include_str!("../../../schemas/metadata/rollup.v1.schema.json"),
    ),
    (
        "metadata/auto-number.v1.schema.json",
        include_str!("../../../schemas/metadata/auto-number.v1.schema.json"),
    ),
    (
        "metadata/picklist-options.v1.schema.json",
        include_str!("../../../schemas/metadata/picklist-options.v1.schema.json"),
    ),
    (
        "ui/component.v1.schema.json",
        include_str!("../../../schemas/ui/component.v1.schema.json"),
    ),
    (
        "ui/ui-route-target.v1.schema.json",
        include_str!("../../../schemas/ui/ui-route-target.v1.schema.json"),
    ),
    (
        "ui/ui-menu-items.v1.schema.json",
        include_str!("../../../schemas/ui/ui-menu-items.v1.schema.json"),
    ),
    (
        "ui/ui-theme-tokens.v1.schema.json",
        include_str!("../../../schemas/ui/ui-theme-tokens.v1.schema.json"),
    ),
    (
        "ui/ui-hierarchy-levels.v1.schema.json",
        include_str!("../../../schemas/ui/ui-hierarchy-levels.v1.schema.json"),
    ),
    (
        "ui/ui-theme-logo.v1.schema.json",
        include_str!("../../../schemas/ui/ui-theme-logo.v1.schema.json"),
    ),
    (
        "ui/list-view-columns.v1.schema.json",
        include_str!("../../../schemas/ui/list-view-columns.v1.schema.json"),
    ),
    (
        "ui/relative-value.v1.schema.json",
        include_str!("../../../schemas/ui/relative-value.v1.schema.json"),
    ),
    (
        "ui/list-view-filters.v1.schema.json",
        include_str!("../../../schemas/ui/list-view-filters.v1.schema.json"),
    ),
    (
        "ui/list-view-sort.v1.schema.json",
        include_str!("../../../schemas/ui/list-view-sort.v1.schema.json"),
    ),
    (
        "ui/list-view-modes.v1.schema.json",
        include_str!("../../../schemas/ui/list-view-modes.v1.schema.json"),
    ),
    (
        "ui/ui-record-action-config.v1.schema.json",
        include_str!("../../../schemas/ui/ui-record-action-config.v1.schema.json"),
    ),
    (
        "ui/ui-record-action-confirm.v1.schema.json",
        include_str!("../../../schemas/ui/ui-record-action-confirm.v1.schema.json"),
    ),
    // Kn-dev spec p8/33 R2: `ui-view-templates.definition`.
    (
        "ui/view-template.v1.schema.json",
        include_str!("../../../schemas/ui/view-template.v1.schema.json"),
    ),
    (
        "ui/ui-slot-target.v1.schema.json",
        include_str!("../../../schemas/ui/ui-slot-target.v1.schema.json"),
    ),
    (
        "metadata/unique-constraints.v1.schema.json",
        include_str!("../../../schemas/metadata/unique-constraints.v1.schema.json"),
    ),
    // Kn-dev spec p2/48: `collections.rangeKeys`.
    (
        "metadata/range-keys.v1.schema.json",
        include_str!("../../../schemas/metadata/range-keys.v1.schema.json"),
    ),
    // Kn-dev spec p8/23 R1: `collections.relatedLists`.
    (
        "metadata/related-lists.v1.schema.json",
        include_str!("../../../schemas/metadata/related-lists.v1.schema.json"),
    ),
    // Kn-dev spec p8/23 R8: `collections.keyFields`.
    (
        "metadata/key-fields.v1.schema.json",
        include_str!("../../../schemas/metadata/key-fields.v1.schema.json"),
    ),
    // Kn-dev spec p8/25 R9: `collections.composer`.
    (
        "metadata/composer.v1.schema.json",
        include_str!("../../../schemas/metadata/composer.v1.schema.json"),
    ),
    // Kn-dev spec p10/04: `collections.ledger`.
    (
        "metadata/ledger.v1.schema.json",
        include_str!("../../../schemas/metadata/ledger.v1.schema.json"),
    ),
    // Kn-dev spec p9/07 R5: `profiles.assignableProfiles`.
    (
        "authz/assignable-profiles.v1.schema.json",
        include_str!("../../../schemas/authz/assignable-profiles.v1.schema.json"),
    ),
    (
        "settings/definition-schema.v1.schema.json",
        include_str!("../../../schemas/settings/definition-schema.v1.schema.json"),
    ),
    (
        "config/config-type-schema.v1.schema.json",
        include_str!("../../../schemas/config/config-type-schema.v1.schema.json"),
    ),
    (
        "flows/flow-definition.v1.schema.json",
        include_str!("../../../schemas/flows/flow-definition.v1.schema.json"),
    ),
    (
        "flows/flow-trigger.v1.schema.json",
        include_str!("../../../schemas/flows/flow-trigger.v1.schema.json"),
    ),
    (
        "flows/flow-run-trigger.v1.schema.json",
        include_str!("../../../schemas/flows/flow-run-trigger.v1.schema.json"),
    ),
    (
        "flows/flow-run-error.v1.schema.json",
        include_str!("../../../schemas/flows/flow-run-error.v1.schema.json"),
    ),
    (
        "flows/flow-layout.v1.schema.json",
        include_str!("../../../schemas/flows/flow-layout.v1.schema.json"),
    ),
    (
        "flows/flow-signals.v1.schema.json",
        include_str!("../../../schemas/flows/flow-signals.v1.schema.json"),
    ),
    // Kn-dev spec p6/10: an `apis` item's operations, and the api tool row derived from each.
    (
        "flows/api-operations.v1.schema.json",
        include_str!("../../../schemas/flows/api-operations.v1.schema.json"),
    ),
    (
        "flows/api-tool-io.v1.schema.json",
        include_str!("../../../schemas/flows/api-tool-io.v1.schema.json"),
    ),
    (
        "catalogs/trigger-types.v1.schema.json",
        include_str!("../../../schemas/catalogs/trigger-types.v1.schema.json"),
    ),
    (
        "catalogs/flow-tools.v1.schema.json",
        include_str!("../../../schemas/catalogs/flow-tools.v1.schema.json"),
    ),
    (
        "approvals/approval-process.v1.schema.json",
        include_str!("../../../schemas/approvals/approval-process.v1.schema.json"),
    ),
    // Kn-dev spec p10/05: the four JSON fields of `decision-tables`.
    (
        "decisions/decision-table.v1.schema.json",
        include_str!("../../../schemas/decisions/decision-table.v1.schema.json"),
    ),
    // Kn-dev spec p10/01: the states and transitions of `lifecycles`.
    (
        "lifecycles/lifecycle.v1.schema.json",
        include_str!("../../../schemas/lifecycles/lifecycle.v1.schema.json"),
    ),
    // Kn-dev spec p5/02: the two JSON fields of `auth-methods`.
    (
        "identity/auth-method-user-types.v1.schema.json",
        include_str!("../../../schemas/identity/auth-method-user-types.v1.schema.json"),
    ),
    (
        "identity/auth-method-mfa.v1.schema.json",
        include_str!("../../../schemas/identity/auth-method-mfa.v1.schema.json"),
    ),
    // Kn-dev spec p5/08: the four JSON fields of `connected-apps`.
    (
        "identity/connected-app-grant-types.v1.schema.json",
        include_str!("../../../schemas/identity/connected-app-grant-types.v1.schema.json"),
    ),
    (
        "identity/connected-app-redirect-uris.v1.schema.json",
        include_str!("../../../schemas/identity/connected-app-redirect-uris.v1.schema.json"),
    ),
    (
        "identity/connected-app-scopes.v1.schema.json",
        include_str!("../../../schemas/identity/connected-app-scopes.v1.schema.json"),
    ),
    (
        "identity/connected-app-permissions.v1.schema.json",
        include_str!("../../../schemas/identity/connected-app-permissions.v1.schema.json"),
    ),
    // Kn-dev spec p5/06: `oidc-providers.scopes` and `auth-methods.profiles`.
    (
        "identity/oidc-provider-scopes.v1.schema.json",
        include_str!("../../../schemas/identity/oidc-provider-scopes.v1.schema.json"),
    ),
    (
        "identity/auth-method-profiles.v1.schema.json",
        include_str!("../../../schemas/identity/auth-method-profiles.v1.schema.json"),
    ),
    // Kn-dev spec p9/11 R1: `node-quotas.nodeTypes`.
    (
        "quotas/node-quota-node-types.v1.schema.json",
        include_str!("../../../schemas/quotas/node-quota-node-types.v1.schema.json"),
    ),
    (
        "identity/oidc-provider-provisioning.v1.schema.json",
        include_str!("../../../schemas/identity/oidc-provider-provisioning.v1.schema.json"),
    ),
    // Kn-dev spec p6/12 C4: a document template's block tree and page setup.
    (
        "documents/document-template.v1.schema.json",
        include_str!("../../../schemas/documents/document-template.v1.schema.json"),
    ),
    // Kn-dev spec p6/17 A: a form template's fields, rules, signature and writes.
    (
        "documents/form-template.v1.schema.json",
        include_str!("../../../schemas/documents/form-template.v1.schema.json"),
    ),
    // Kn-dev spec p8/45 R27: a mail designed from blocks, `message-templates.body`.
    (
        "notify/message-body.v1.schema.json",
        include_str!("../../../schemas/notify/message-body.v1.schema.json"),
    ),
    // Kn-dev spec p8/09 R1, R3: a metric's JSON members, and the value format its `format` names.
    (
        "metadata/metric-definition.v1.schema.json",
        include_str!("../../../schemas/metadata/metric-definition.v1.schema.json"),
    ),
    (
        "ui/value-format.v1.schema.json",
        include_str!("../../../schemas/ui/value-format.v1.schema.json"),
    ),
    // Kn-dev spec p8/14 R17, R24: a field's `display` and a list view's `columnDisplay`.
    (
        "metadata/field-display.v1.schema.json",
        include_str!("../../../schemas/metadata/field-display.v1.schema.json"),
    ),
    (
        "ui/column-display.v1.schema.json",
        include_str!("../../../schemas/ui/column-display.v1.schema.json"),
    ),
    // Kn-dev spec p8/17 R1: `ui-views.definition`, the view language an agent reads.
    (
        "ui/view.v1.schema.json",
        include_str!("../../../schemas/ui/view.v1.schema.json"),
    ),
    // Kn-dev spec p11/02 R1: `reports.definition`.
    (
        "reporting/report.v1.schema.json",
        include_str!("../../../schemas/reporting/report.v1.schema.json"),
    ),
];

/// One embedded schema.
#[derive(Clone, Debug)]
pub struct ProtocolSchema {
    /// Its `$id`.
    pub id: String,
    /// The `$defs` key a self-contained schema embeds it under: its file name without
    /// `.schema.json` (`ui-route-target.v1`).
    pub name: String,
    /// The document.
    pub document: Value,
}

static SCHEMAS: LazyLock<Vec<ProtocolSchema>> = LazyLock::new(|| {
    FILES
        .iter()
        .filter_map(|(path, text)| {
            let document: Value = serde_json::from_str(text).ok()?;
            let file = path.rsplit('/').next()?;
            Some(ProtocolSchema {
                id: format!("{PROTOCOL_BASE}{path}"),
                name: file.trim_end_matches(".schema.json").to_owned(),
                document,
            })
        })
        .collect()
});

/// Every embedded schema.
pub fn schemas() -> &'static [ProtocolSchema] {
    &SCHEMAS
}

/// The embedded schema whose `$id` is `id`.
pub fn schema(id: &str) -> Option<&'static ProtocolSchema> {
    SCHEMAS.iter().find(|s| s.id == id)
}

/// An embedded schema or one of its JSON-pointer fragments, without a network lookup.
pub fn schema_node(id: &str) -> Option<(&'static ProtocolSchema, &'static Value)> {
    let (uri, fragment) = id.split_once('#').unwrap_or((id, ""));
    let root = schema(uri)?;
    let node = if fragment.is_empty() {
        &root.document
    } else {
        root.document.pointer(fragment)?
    };
    (node.is_object() || node.is_boolean()).then_some((root, node))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn schema_fragments_resolve_only_existing_schema_nodes() {
        let id = "https://schemas.kelta.io/kn-protocol/schemas/ui/component.v1.schema.json";
        let (_, node) = schema_node(&format!("{id}#/properties/placements")).unwrap();
        assert_eq!(node["type"], "array");
        assert!(schema_node(&format!("{id}#/missing")).is_none());
        assert!(schema_node(&format!("{id}#/title")).is_none());
    }

    /// Every file parses, and its `$id` is its kn-protocol path.
    #[test]
    fn embedded_schemas_are_named_by_their_path() {
        assert_eq!(schemas().len(), FILES.len());
        for schema in schemas() {
            assert_eq!(
                schema.document["$id"],
                Value::String(schema.id.clone()),
                "{}",
                schema.name
            );
        }
        assert!(schema(META_SCHEMA_ID).is_some());
    }
}
