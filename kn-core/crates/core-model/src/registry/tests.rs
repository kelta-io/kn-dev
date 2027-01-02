//! The registry from the binary alone (C1).

#![allow(clippy::unwrap_used)]

use super::*;
use crate::package;

/// C1: `serve` builds the registry from the kernel and the embedded package; no database is
/// involved (this test has none).
#[test]
fn built_from_embedded_package_without_db() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let names: Vec<&str> = registry.collections().iter().map(Collection::name).collect();
    assert_eq!(
        names,
        [
            "tenants",
            "users",
            "profiles",
            "collections",
            "fields",
            "field-types",
            "components",
            "audit-events",
            "config-applies",
            "event-types",
            "global-picklists",
            "setting-values",
            "permissions",
            "profile-system-permissions",
            "profile-object-permissions",
            "profile-field-permissions",
            "activity-sources",
            "ui-setup-categories",
            "ui-routes",
            "ui-views",
            "ui-menus",
            "list-views",
            "ui-themes",
            "ui-hierarchies",
            "org-node-types",
            "org-nodes",
            "org-assignments",
            "org-assignment-nodes",
            "org-node-domains",
            "org-node-templates",
            "org-node-offboardings",
            "org-node-tombstones",
            "org-node-domain-checks",
            "org-node-email-domains",
            "org-node-email-domain-checks",
            "ui-messages",
            "ui-record-actions",
            "ui-slot-assignments",
            "ui-view-templates",
            "currencies",
            "fx-rates",
            "decision-tables",
            "reach-relations",
            "field-definition-sets",
            "field-definitions",
            "lifecycles",
            "record-transitions",
            "retention-policies",
            "erasure-rules",
            "erasure-reasons",
            "legal-holds",
            "erasure-requests",
            "erasure-request-items",
            "erasure-tombstones",
            "seal-rules",
            "analytics-schemas",
            "analytics-columns",
            "analytics-schema-changes",
            "calendars",
            "calendar-rules",
            "calendar-days",
            "period-schedules",
            "cutoff-rules",
            "snapshot-specs",
            "calculation-runs",
            "defined-value-revalidation-results",
            "llm-models",
            "llm-prompts",
            "llm-calls",
            "llm-recordings",
            "llm-protocols",
            "calculation-kinds",
            "data-snapshots",
            "validation-rules",
            "job-types",
            "scheduled-jobs",
            "job-runs",
            "trigger-types",
            "flow-tools",
            "flows",
            "flow-runs",
            "flow-run-steps",
            "flow-signals",
            "credential-types",
            "credentials",
            "credential-tests",
            "config-git-pushes",
            "sandboxes",
            "approval-processes",
            "record-entries",
            "approval-requests",
            "approval-assignments",
            "module-tasks",
            "user-entitlements",
            "member-quotas",
            "node-quotas",
            "node-entitlements",
            "tenant-module-applies",
            "tenant-modules",
            "tenant-module-dead-letters",
            "message-templates",
            "auth-methods",
            "email-suppressions",
            "connected-apps",
            "oidc-providers",
            "egress-hosts",
            "apis",
            "connectors",
            "connector-requests",
            "connector-events",
            "notification-channels",
            "channel-providers",
            "notification-categories",
            "notification-destinations",
            "notification-preferences",
            "notifications",
            "bulk-jobs",
            "bulk-job-results",
            "document-templates",
            "document-assets",
            "form-templates",
            "metrics",
            "reports",
            "report-folders",
            "report-shares",
            "report-runs",
        ]
    );
    assert_eq!(registry.package().key(), "core");
    assert_eq!(registry.package().hash.len(), 64);
    let keys: Vec<&str> = registry.catalog().entries().map(|e| e.key.as_str()).collect();
    assert_eq!(keys.len(), 31);
    assert!(keys.contains(&"FORMULA"));
    for collection in registry.collections() {
        let audit: Vec<&str> = collection.fields.iter().take(4).map(Field::name).collect();
        assert_eq!(
            audit,
            crate::spec::AUDIT_FIELDS,
            "{}: audit fields first (R2)",
            collection.name()
        );
        assert!(collection.fields.iter().take(4).all(|f| f.audit));
    }
    let collection_id = registry.get("fields").unwrap().field("collectionId").unwrap().clone();
    assert!(collection_id.required, "MASTER_DETAIL is required by default");
    assert_eq!(collection_id.column, "collection_id");
}

/// The package hash changes with the content and with the kernel.
#[test]
fn package_hash_follows_content() {
    let core = package::core().unwrap();
    let again = package::core().unwrap();
    assert_eq!(core.hash, again.hash);
    let mut files = package::CORE_FILES.to_vec();
    let profiles = files.iter_mut().find(|(p, _)| *p == "records/profiles.json").unwrap();
    let edited = profiles.1.replacen("Standard User", "Standard Users", 1);
    profiles.1 = &edited;
    let changed = Package::parse(&files, &kernel::collections(), package::CORE_VERSION).unwrap();
    assert_ne!(core.hash, changed.hash);
    let no_kernel = Package::parse(package::CORE_FILES, &[], package::CORE_VERSION).unwrap();
    assert_ne!(core.hash, no_kernel.hash);
}

/// Spec p1/07: a user collection with no field of its own resolves to its four audit fields,
/// and the record engine serves it; a package collection still needs one (spec p1/03).
#[test]
fn user_collection_without_fields_resolves() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let mut spec = registry.get("profiles").unwrap().spec.clone();
    spec.name = "empty-things".to_owned();
    spec.table = "empty-things".to_owned();
    spec.fields.clear();
    spec.natural_key = None;
    spec.display_field = None;
    spec.immutable_fields.clear();
    spec.owner = None;
    let collection = registry.resolve_user(&spec).unwrap();
    let names: Vec<&str> = collection.fields.iter().map(Field::name).collect();
    // Kn-dev spec p9/03 R16: every user collection has its `orgNode` after the audit fields.
    let mut want = crate::spec::AUDIT_FIELDS.to_vec();
    want.push(crate::tree::ORG_NODE_FIELD);
    // Kn-dev spec p10/08 R36: and `erasedAt`.
    want.push(crate::tree::ERASED_AT_FIELD);
    assert_eq!(names, want);
    assert!(
        collection
            .fields
            .iter()
            .all(|f| f.audit == (f.name() != crate::tree::ORG_NODE_FIELD && f.name() != crate::tree::ERASED_AT_FIELD))
    );

    let problems = resolve_problems(&registry, &spec, Origin::Package);
    assert!(
        problems.contains(&"collection empty-things: a collection needs at least one field".to_owned()),
        "{problems:?}"
    );
}

fn resolve_problems(registry: &SystemCollectionRegistry, spec: &CollectionSpec, origin: Origin) -> Vec<String> {
    let tenancy_of: BTreeMap<&str, Tenancy> = registry.collections.iter().map(|c| (c.name(), c.tenancy())).collect();
    let mut problems = Vec::new();
    resolve(
        spec,
        origin,
        &registry.catalog,
        &tenancy_of,
        &registry.backtrack_limit,
        &mut problems,
    );
    problems
}

fn module_package(label: &str) -> Package {
    let record = serde_json::json!({"collection":"permissions","records":[{
        "name":"SEND_EMAIL","displayName":label,"description":"Send templated mail",
        "category":"Email","setupGrade":false,"platformOnly":false,"dataActions":[]
    }]})
    .to_string();
    Package::parse(&[
        ("package.json", r#"{"formatVersion":1,"id":"kn-notify"}"#),
        ("collections/mail-drafts.json", r#"{"name":"mail-drafts","displayName":"Mail drafts","table":"mail_draft","naturalKey":["key","locale"],"fields":[{"name":"key","type":"STRING","required":true},{"name":"locale","type":"STRING","required":true}]}"#),
        ("records/permissions.json", &record),
    ], &[], "0.1.0").unwrap()
}

#[test]
fn system_modules_share_one_checked_graph_and_keep_install_identity() {
    let core = package::core_without_platform();
    let module = module_package("Send email");
    let build = |module| {
        SystemCollectionRegistry::build_with_modules(
            core.clone(),
            vec![module],
            Vec::new(),
            &[],
            DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    };
    let registry = build(module.clone());
    assert!(registry.get("mail-drafts").is_some());
    assert_eq!(registry.content_packages(), &[core.clone(), module.clone()]);
    assert_ne!(registry.package().hash, core.hash);
    assert_ne!(
        registry.package().hash,
        build(module_package("Send mail")).package().hash
    );
    let merged = registry.package().records_of("permissions").unwrap();
    assert!(
        merged
            .records
            .iter()
            .any(|row| row.get("name").and_then(Value::as_str) == Some("SEND_EMAIL"))
    );
    assert!(
        !core
            .records_of("permissions")
            .unwrap()
            .records
            .iter()
            .any(|row| row.get("name").and_then(Value::as_str) == Some("SEND_EMAIL"))
    );
    assert!(
        SystemCollectionRegistry::build_with_modules(
            core.clone(),
            vec![module.clone(), module],
            Vec::new(),
            &[],
            DEFAULT_REGEX_BACKTRACK_LIMIT
        )
        .unwrap_err()
        .iter()
        .any(|error| error.contains("declared twice"))
    );
}

#[test]
fn modules_cannot_collide_on_collections_or_record_natural_keys() {
    let core = package::core_without_platform();
    let mut module = module_package("Send email");
    module.records[0].records[0].insert("name".into(), Value::String("API_ACCESS".into()));
    assert!(
        SystemCollectionRegistry::build_with_modules(
            core.clone(),
            vec![module],
            Vec::new(),
            &[],
            DEFAULT_REGEX_BACKTRACK_LIMIT
        )
        .unwrap_err()
        .iter()
        .any(|error| error.contains("listed twice"))
    );
    let mut module = module_package("Send email");
    module.collections[0].name = "permissions".into();
    assert!(
        SystemCollectionRegistry::build_with_modules(
            core,
            vec![module],
            Vec::new(),
            &[],
            DEFAULT_REGEX_BACKTRACK_LIMIT
        )
        .is_err()
    );
}

/// Kn-dev spec p5/13 C24: `nativeWrite` is core's own package's, and lists declared fields only.
#[test]
fn native_write_is_core_only_and_names_declared_fields() {
    let core = package::core_without_platform();
    let mut module = module_package("Send email");
    module.collections[0].native_write = Some(crate::NativeWrite {
        module: "kn-notify".into(),
        fields: vec!["key".into()],
    });
    let problems = SystemCollectionRegistry::build_with_modules(
        core.clone(),
        vec![module],
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("nativeWrite is core's package's only")),
        "{problems:?}"
    );

    let mut broken = core.clone();
    let spec = broken
        .collections
        .iter_mut()
        .find(|c| c.name == "email-suppressions")
        .unwrap();
    let native = spec.native_write.as_mut().unwrap();
    native.fields.push("nowhere".into());
    native.fields.push("address".into());
    let problems = SystemCollectionRegistry::build(broken, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("nativeWrite field nowhere is not a field")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("nativeWrite lists address twice")),
        "{problems:?}"
    );
}

/// Kn-dev spec p4/02 C15a: `serviceGrantable` is a catalog attribute, default `true`, and the
/// core seed sets it `false` on exactly the entries that would let a principal reach beyond its
/// install: spec p4/02's six, kn-dev spec p4/03 C4's four (`MANAGE_MODULES` and the three that
/// gate access-model writes in code), kn-dev spec p6/03's `MANAGE_SANDBOXES` and kn-dev spec
/// p6/10's `MANAGE_EGRESS` and kn-dev spec p9/12 R22's `OFFBOARD_ORG_NODES`.
#[test]
fn service_grantable_defaults_and_seeds() {
    let core = package::core_without_platform();
    let registry =
        SystemCollectionRegistry::build(core.clone(), Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
    let field = registry.get(PERMISSIONS).unwrap().field("serviceGrantable").unwrap();
    assert_eq!(field.spec.default, Some(serde_json::json!(true)));
    let refused = not_service_grantable(&core);
    assert_eq!(
        refused.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "BULK_RECORD_JOBS",
            "CREATE_REPORTS",
            "CUSTOMIZE_APPLICATION",
            "DELETE_DOCUMENTS",
            "ERASE_PERSONAL_DATA",
            "EXPORT_RECORDS",
            "EXPORT_REPORTS",
            "GENERATE_DOCUMENTS",
            "IMPERSONATE_USERS",
            "IMPERSONATE_USERS_WRITE",
            "MANAGE_ANALYTICS",
            "MANAGE_CALENDARS",
            "MANAGE_CONNECTED_APPS",
            "MANAGE_CONNECTORS",
            "MANAGE_CREDENTIALS",
            "MANAGE_DELEGATED_ADMINS",
            "MANAGE_DOMAINS",
            "MANAGE_EGRESS",
            "MANAGE_GROUPS",
            "MANAGE_LEGAL_HOLDS",
            "MANAGE_LLM_MODELS",
            "MANAGE_MODULES",
            "MANAGE_ORG_TREE",
            "MANAGE_REPORTS",
            "MANAGE_SANDBOXES",
            "MANAGE_SHARING",
            "MANAGE_SNAPSHOTS",
            "MANAGE_TENANTS",
            "MANAGE_USERS",
            "MANAGE_WORKFLOWS",
            "OFFBOARD_ORG_NODES",
            "OVERRIDE_SEAL",
            "PUBLISH_REPORTS",
            "RUN_BULK_ACTIONS",
            "RUN_CALCULATIONS",
            "SEND_REPORT_COPIES",
            "SHARE_REPORTS",
            "START_FORM_DOCUMENTS",
            "VIEW_AUDIT",
            "WRITE_AUDIT",
        ]
    );
    // Every other entry is grantable, by default or by an explicit `true`.
    let records = &core.records_of(PERMISSIONS).unwrap().records;
    assert!(records.len() > refused.len());
    for record in records {
        let name = record["name"].as_str().unwrap();
        let flag = record.get("serviceGrantable").and_then(serde_json::Value::as_bool);
        assert_eq!(flag.unwrap_or(true), !refused.contains(name), "{name}");
    }
}

/// Kn-dev spec p5/01 C2: `delegationGrantable` is a catalog attribute, default `true`; every core
/// permission declares it, `false` on every `platformOnly` entry and on the ones that create a
/// credential or a standing authority that outlives a delegated token.
#[test]
fn every_permission_declares_delegation_grantable() {
    let core = package::core_without_platform();
    let registry =
        SystemCollectionRegistry::build(core.clone(), Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
    let field = registry.get(PERMISSIONS).unwrap().field("delegationGrantable").unwrap();
    assert_eq!(field.spec.default, Some(serde_json::json!(true)));
    let refused = not_delegation_grantable(&core);
    assert_eq!(
        refused.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "BULK_RECORD_JOBS",
            "CALL_CONNECTORS",
            "DELETE_DOCUMENTS",
            "ERASE_PERSONAL_DATA",
            "EXPORT_RECORDS",
            "EXPORT_REPORTS",
            "IMPERSONATE_USERS",
            "IMPERSONATE_USERS_WRITE",
            "MANAGE_ANALYTICS",
            "MANAGE_CONNECTED_APPS",
            "MANAGE_CONNECTORS",
            "MANAGE_CREDENTIALS",
            "MANAGE_DELEGATED_ADMINS",
            "MANAGE_DOMAINS",
            "MANAGE_EGRESS",
            "MANAGE_FX_RATES",
            "MANAGE_LEGAL_HOLDS",
            "MANAGE_LLM_MODELS",
            "MANAGE_MODULES",
            "MANAGE_ORG_TREE",
            "MANAGE_REPORTS",
            "MANAGE_SANDBOXES",
            "MANAGE_TENANTS",
            "MANAGE_USERS",
            "MODIFY_ALL_DATA",
            "OFFBOARD_ORG_NODES",
            "OVERRIDE_SEAL",
            "RUN_BULK_ACTIONS",
            "SEND_REPORT_COPIES",
            "VIEW_AUDIT",
            "WRITE_AUDIT",
        ]
    );
    for record in &core.records_of(PERMISSIONS).unwrap().records {
        let name = record["name"].as_str().unwrap();
        let flag = record.get("delegationGrantable").and_then(serde_json::Value::as_bool);
        assert!(flag.is_some(), "{name} declares delegationGrantable");
        if record.get("platformOnly").and_then(serde_json::Value::as_bool) == Some(true) {
            assert_eq!(flag, Some(false), "{name} is platformOnly");
        }
    }
}

/// Kn-dev spec p4/03 C7: a module's permission names carry `<MODULE_ID>__`, so no core permission
/// name holds `__` and no module can name a core permission.
#[test]
fn core_permission_names_hold_no_double_underscore() {
    let core = package::core_without_platform();
    let records = &core.records_of(PERMISSIONS).unwrap().records;
    assert!(!records.is_empty());
    for record in records {
        let name = record["name"].as_str().unwrap();
        assert!(!name.contains("__"), "{name}");
    }
}

/// Kn-dev spec p5/12 D16: a distribution module's `setupGrade` permission is setup-grade, as
/// core's are; one that is not marked stays out.
#[test]
fn setup_grade_holds_core_and_module_permissions() {
    let core = package::core_without_platform();
    let record = serde_json::json!({"collection":"permissions","records":[
        {"name":"SEND_EMAIL","displayName":"Send email","description":"Send templated mail",
         "category":"Email","setupGrade":false,"platformOnly":false,"dataActions":[]},
        {"name":"MANAGE_EMAIL_RELAY","displayName":"Manage the email relay","description":"Point mail at a relay",
         "category":"Email","setupGrade":true,"platformOnly":false,"dataActions":[]}
    ]})
    .to_string();
    let module = Package::parse(
        &[
            ("package.json", r#"{"formatVersion":1,"id":"kn-notify"}"#),
            ("records/permissions.json", &record),
        ],
        &[],
        "0.1.0",
    )
    .unwrap();
    let registry = SystemCollectionRegistry::build_with_modules(
        core,
        vec![module],
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    assert!(registry.is_setup_grade("VIEW_SETUP"));
    assert!(registry.is_setup_grade("MANAGE_EMAIL_RELAY"));
    assert!(!registry.is_setup_grade("SEND_EMAIL"));
    assert!(registry.setup_grade().windows(2).all(|pair| pair[0] < pair[1]));
}

fn embedded() -> SystemCollectionRegistry {
    SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap()
}

/// Kn-dev spec p8/43 R9, R11: every field of every system collection, the audit fields and the
/// kernel's included, is named in words, and no two fields of one collection alike.
#[test]
fn every_system_field_has_a_unique_label_in_words() {
    // Words start with a capital or a digit, and never run together as in an API name.
    let words = fancy_regex::Regex::new(r"^[A-Z0-9](?!.*(?:_|[a-z][A-Z])).*$").unwrap();
    let mut wrong = Vec::new();
    for collection in embedded().collections() {
        let mut labels: BTreeMap<String, &str> = BTreeMap::new();
        for field in &collection.fields {
            let label = field.spec.display_name.clone().unwrap_or_default();
            let at = format!("{}.{}: {label:?}", collection.name(), field.name());
            // DPoP (RFC 9449) is written so.
            if !words.is_match(&label.replace("DPoP", "DPOP")).unwrap() {
                wrong.push(at.clone());
            }
            if let Some(other) = labels.insert(label.to_lowercase(), field.name()) {
                wrong.push(format!("{at} is also {other}'s"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Kn-dev spec p8/43 R13: a tenant's own field without a display name is served without one; the
/// fields the platform adds to its collection are named as a system collection's.
#[test]
fn a_tenant_field_without_a_display_name_is_served_without_one() {
    let registry = embedded();
    let mut spec = registry.get("profiles").unwrap().spec.clone();
    spec.name = "orders".to_owned();
    spec.table = "orders".to_owned();
    spec.fields = vec![
        FieldSpec::new("dueDate", "DATE"),
        FieldSpec {
            display_name: Some("Order total".to_owned()),
            ..FieldSpec::new("total", "INTEGER")
        },
    ];
    spec.natural_key = None;
    spec.display_field = None;
    spec.immutable_fields.clear();
    spec.owner = None;
    let collection = registry.resolve_user(&spec).unwrap();
    let label = |name: &str| collection.field(name).unwrap().spec.display_name.clone();
    assert_eq!(label("dueDate"), None);
    assert_eq!(label("total").as_deref(), Some("Order total"));
    assert_eq!(label("createdAt").as_deref(), Some("Created at"));
    assert_eq!(label(crate::tree::ORG_NODE_FIELD).as_deref(), Some("Org node"));
}

/// Kn-dev spec p8/43 R14: what the kernel and the package say about a collection or a field is for
/// people, so it names no spec and no rule. kn-protocol's `served-text.test.mjs` reads the rest.
#[test]
fn no_description_cites_a_spec() {
    let citation = fancy_regex::Regex::new(
        r"(?i)\bspecs? (?:p\d|ops/)|\bp\d{1,2}/\d{2}\b|\((?:[RCDQSX]\d{1,3}[a-z]?)(?:[,;) –-]|$)|\brule \d",
    )
    .unwrap();
    let mut wrong = Vec::new();
    for collection in embedded().collections() {
        let fields = collection
            .fields
            .iter()
            .filter_map(|field| Some((field.name(), field.spec.description.as_deref()?)));
        let agent = collection.spec.agent.as_ref().and_then(|agent| agent.detail.as_deref());
        for (at, text) in collection
            .spec
            .description
            .as_deref()
            .map(|text| ("", text))
            .into_iter()
            .chain(agent.map(|text| ("agent", text)))
            .chain(fields)
        {
            if citation.is_match(text).unwrap() {
                wrong.push(format!("{}.{at}: {text}", collection.name()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
