//! Crate-level tests.

#![allow(clippy::unwrap_used)]

use crate::package;
use crate::registry::{DEFAULT_REGEX_BACKTRACK_LIMIT, SystemCollectionRegistry};

/// R1: every collection is served at `/api/<name>`, its name as today (Appendix A).
#[test]
fn every_collection_is_served_at_api_name() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    for collection in registry.collections() {
        assert_eq!(collection.spec.path(), format!("/api/{}", collection.name()));
        // New in Kelta Next: `field-types` (spec p1/03), `setting-values` (spec p1/04),
        // `ui-routes` and `ui-setup-categories` (spec p1/11), `permissions` (spec p2/04 C1), `audit-events` and
        // `event-types` (spec p2/11).
        if ![
            "audit-events",
            "components",
            "event-types",
            "field-types",
            "setting-values",
            "ui-routes",
            "ui-setup-categories",
            "ui-menus",
            "ui-slot-assignments",
            "ui-views",
            "permissions",
        ]
        .contains(&collection.name())
        {
            assert!(
                crate::testing::dump().iter().any(|c| c["name"] == collection.name()),
                "{} is today's name",
                collection.name()
            );
        }
    }
}

#[test]
fn formula_source_configuration_is_closed_and_return_type_is_logical() {
    let source = serde_json::json!({"expression":"Amount + 1","returnType":"NUMBER"});
    let formula: crate::FormulaSpec = serde_json::from_value(source.clone()).unwrap();
    assert_eq!(formula.return_type, crate::FormulaReturnType::Number);
    assert_eq!(serde_json::to_value(formula).unwrap(), source);
    for invalid in [
        serde_json::json!({"expression":"1","returnType":"DOUBLE"}),
        serde_json::json!({"expression":"1","returnType":"NUMBER","hostFunction":"unapproved"}),
        serde_json::json!({"expression":"1"}),
    ] {
        assert!(serde_json::from_value::<crate::FormulaSpec>(invalid).is_err());
    }
}
