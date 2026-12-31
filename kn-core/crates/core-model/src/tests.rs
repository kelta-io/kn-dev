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
        // `event-types` (spec p2/11), `activity-sources` (spec p2/30), `ui-themes` (spec p2/23),
        // `list-views` (spec p2/28), `ui-messages` (spec p2/41), `job-types`, `scheduled-jobs` and
        // `job-runs` (spec p3/01), `flow-runs` and `flow-run-steps` (spec p3/03), `credential-types`,
        // `credentials` and `credential-tests` (spec p3/05), `flow-signals` (spec p3/08),
        // `tenant-modules` and `tenant-module-applies` (kn-dev spec p4/03), `module-tasks` (kn-dev
        // spec p4/04), `tenant-module-dead-letters` (kn-dev spec p4/05), `egress-hosts` and `apis`
        // (kn-dev spec p6/10), `bulk-jobs` and `bulk-job-results` (kn-dev spec p6/09),
        // `document-templates` and `document-assets` (kn-dev spec p6/12), `org-node-types` and
        // `org-nodes` (kn-dev spec p9/01), `org-node-domains` and `org-node-domain-checks` (kn-dev
        // spec p9/10), `org-node-email-domains` and `org-node-email-domain-checks` (kn-dev spec p9/09), `seal-rules` (kn-dev spec p2/47).
        // `record-entries` (kn-dev spec p8/25).
        if ![
            "activity-sources",
            "record-entries",
            "audit-events",
            "config-applies",
            "components",
            "event-types",
            "field-types",
            "job-runs",
            "job-types",
            "scheduled-jobs",
            "setting-values",
            "ui-routes",
            "ui-setup-categories",
            "ui-menus",
            "ui-record-actions",
            "ui-slot-assignments",
            "ui-view-templates",
            "ui-themes",
            "ui-hierarchies",
            "org-node-types",
            "org-nodes",
            "org-assignments",
            "org-node-domains",
            "org-node-domain-checks",
            "org-node-templates",
            "org-node-offboardings",
            "org-node-tombstones",
            "org-node-email-domains",
            "org-node-email-domain-checks",
            "metrics",
            "ui-messages",
            "ui-views",
            "list-views",
            "validation-rules",
            "seal-rules",
            "connector-events",
            "connector-requests",
            "connectors",
            "notification-channels",
            "channel-providers",
            "notification-categories",
            "notification-destinations",
            "notification-preferences",
            "notifications",
            "llm-models",
            "llm-prompts",
            "llm-calls",
            "llm-recordings",
            "llm-protocols",
            "calculation-kinds",
            "calculation-runs",
            "analytics-schemas",
            "analytics-columns",
            "analytics-schema-changes",
            "field-definitions",
            "defined-value-revalidation-results",
            "field-definition-sets",
            "reach-relations",
            "decision-tables",
            "org-assignment-nodes",
            "currencies",
            "fx-rates",
            "lifecycles",
            "record-transitions",
            "calendars",
            "calendar-rules",
            "calendar-days",
            "period-schedules",
            "cutoff-rules",
            "snapshot-specs",
            "data-snapshots",
            "credential-types",
            "credentials",
            "credential-tests",
            "config-git-pushes",
            "sandboxes",
            "permissions",
            "trigger-types",
            "flow-tools",
            "flow-runs",
            "flow-run-steps",
            "flow-signals",
            "approval-requests",
            "approval-assignments",
            "tenant-modules",
            "tenant-module-applies",
            "module-tasks",
            "tenant-module-dead-letters",
            "message-templates",
            "user-entitlements",
            "member-quotas",
            "node-quotas",
            "node-entitlements",
            "auth-methods",
            "email-suppressions",
            "egress-hosts",
            "apis",
            "bulk-jobs",
            "bulk-job-results",
            "document-templates",
            "document-assets",
            "form-templates",
            "org-assignment-nodes",
            "connector-events",
            "connector-requests",
            "connectors",
            "llm-models",
            "llm-prompts",
            "llm-calls",
            "llm-recordings",
            "llm-protocols",
            "calculation-kinds",
            "calculation-runs",
            "analytics-schemas",
            "analytics-columns",
            "analytics-schema-changes",
            "reach-relations",
            "decision-tables",
            "field-definition-sets",
            "field-definitions",
            "defined-value-revalidation-results",
            "retention-policies",
            "erasure-rules",
            "erasure-reasons",
            "legal-holds",
            "erasure-requests",
            "erasure-request-items",
            "erasure-tombstones",
            "report-folders",
            "report-shares",
            "report-runs",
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

/// Spec p2/24: the render, manifest and `/api/me` routes read these with no read scope, so a field
/// grant could not hold there and must be refused.
#[test]
fn view_definitions_take_no_field_grants() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    assert!(!registry.get("ui-views").unwrap().spec.field_grants);
    assert!(!registry.get("ui-menus").unwrap().spec.field_grants);
    assert!(!registry.get("ui-slot-assignments").unwrap().spec.field_grants);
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

/// Spec p2/23 C5: each preference is a seeded setting; no free-form preference collection exists.
#[test]
fn no_user_preference_collection() {
    let package = crate::package::core().unwrap();
    assert!(package.collections.iter().all(|c| c.name != "user-ui-preferences"));
}

/// Spec p3/05 C4, C11: no system collection maps to a credential's secret, state or test budget,
/// or to a platform credential table, so no generic read path can select them.
#[test]
fn no_collection_maps_to_a_vault_side_table() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let tables: Vec<&str> = registry.collections().iter().map(|c| c.table()).collect();
    assert!(
        tables.contains(&"credential") && tables.contains(&"credential_test"),
        "{tables:?}"
    );
    for table in tables {
        assert!(
            !["credential_secret", "credential_state", "credential_test_budget"].contains(&table)
                && !table.starts_with("platform_credential"),
            "a collection maps to {table}"
        );
    }
}
