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
        // `ui-routes` and `ui-setup-categories` (spec p1/11), `permissions` (spec p2/04 C1).
        if ![
            "components",
            "field-types",
            "setting-values",
            "ui-routes",
            "ui-setup-categories",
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
