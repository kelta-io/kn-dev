//! The package format and its checks (C9, C10).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::*;
use crate::FlowAccess;
use crate::registry::{DEFAULT_REGEX_BACKTRACK_LIMIT, SystemCollectionRegistry};
use crate::schema;
use crate::testing::dump;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `KN_UPDATE_DOCS=1` rewrites a generated file; otherwise a stale one fails. `schemas/` is a link
/// to kn-protocol's (kn-dev spec ops/monorepo D6), so a schema is written where kn-protocol
/// publishes it, and one PR changes both.
fn check_generated(relative: &str, generated: &str) {
    let path = repo_root().join(relative);
    if std::env::var_os("KN_UPDATE_DOCS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, generated).unwrap();
        return;
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk == generated,
        "{relative} differs from the generated file: run KN_UPDATE_DOCS=1 cargo test -p core-model"
    );
}

/// The embedded list is exactly `metadata/system/`, but the edge's files (kn-core reads those).
#[test]
fn core_files_are_the_directory() {
    let root = repo_root().join("metadata/system");
    let mut on_disk = BTreeSet::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                on_disk.insert(path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    on_disk.retain(|path| !EDGE_FILES.contains(&path.as_str()));
    let embedded: BTreeSet<String> = CORE_FILES.iter().map(|(p, _)| (*p).to_owned()).collect();
    assert_eq!(embedded, on_disk, "CORE_FILES lists every file of metadata/system/");
}

/// C10, check 1: every core file is one of the four documents, with no unknown key, and the
/// published schemas are the generated ones (kn-protocol validates the same files, its
/// `examples`, with a JSON Schema validator).
#[test]
fn files_match_schema() {
    for (path, contents) in CORE_FILES {
        let value: Value = serde_json::from_str(contents).unwrap();
        let document: PackageDocument = serde_json::from_value(value.clone()).unwrap();
        let expected = match *path {
            "package.json" => matches!(document, PackageDocument::Manifest(_)),
            p if p.starts_with("records/") => matches!(document, PackageDocument::Records(_)),
            p if p.starts_with("platform/") => matches!(document, PackageDocument::Platform(_)),
            p if p.starts_with("collections/") => matches!(document, PackageDocument::Collection(_)),
            _ => false,
        };
        assert!(expected, "{path} parsed as {document:?}");
        assert_eq!(serde_json::to_value(&document).unwrap(), value, "{path} round-trips");
    }
    check_generated(
        &format!("schemas/metadata/{}", schema::PACKAGE_SCHEMA),
        &schema::package_schema(),
    );
    check_generated(
        &format!("schemas/metadata/{}", schema::FIELD_TYPE_SCHEMA),
        &schema::field_type_schema(),
    );
    let package: Value = serde_json::from_str(&schema::package_schema()).unwrap();
    assert_eq!(package["$id"], format!("{}{}", schema::ID_BASE, schema::PACKAGE_SCHEMA));
    assert!(package["anyOf"].as_array().is_some_and(|a| a.len() == 4), "{package}");
}

/// Check 1: an unknown key, a document of the wrong kind, a file outside the layout.
#[test]
fn malformed_files_are_listed() {
    let files = [
        ("package.json", r#"{"formatVersion": 2, "id": "core"}"#),
        (
            "collections/things.json",
            r#"{"name": "other", "displayName": "X", "table": "x", "fields": [{"name": "a", "type": "STRING"}]}"#,
        ),
        (
            "records/profiles.json",
            r#"{"collection": "profiles", "records": [], "extra": 1}"#,
        ),
        ("readme.md", "{}"),
    ];
    let problems = Package::parse(&files, &[], "0.0.0").unwrap_err();
    assert_eq!(
        problems,
        [
            "collections/things.json: declares collection other, not things",
            "records/profiles.json: unknown field `extra`, expected `collection` or `records`",
            "readme.md: not a package file (package.json, collections/, records/ or platform/)",
            "package.json: formatVersion 2 is not 1",
        ]
    );
}

fn with_core(extra: &[(&str, &str)]) -> Result<SystemCollectionRegistry, Vec<String>> {
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(p, _)| !p.starts_with("platform/"))
        .copied()
        .collect();
    files.extend_from_slice(extra);
    let package = Package::parse(&files, &crate::kernel::collections(), "0.0.0")?;
    SystemCollectionRegistry::build(package, Vec::new(), &["me".to_owned()], DEFAULT_REGEX_BACKTRACK_LIMIT)
}

/// C9: a pattern that does not compile is refused when the package is loaded.
#[test]
fn invalid_pattern_refused() {
    let file = r#"{"name": "widgets", "displayName": "Widgets", "table": "widget",
        "fields": [{"name": "name", "type": "STRING", "validation": {"pattern": "[a-z"}}]}"#;
    let problems = with_core(&[("collections/widgets.json", file)]).unwrap_err();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with("collection widgets: field name: pattern does not compile:"),
        "{problems:?}"
    );
    // Look-around and back-references compile (Q16).
    let file = r#"{"name": "widgets", "displayName": "Widgets", "table": "widget",
        "fields": [{"name": "name", "type": "STRING", "validation": {"pattern": "(?=.*[0-9])(a)\\1.*"}}]}"#;
    let registry = with_core(&[("collections/widgets.json", file)]).unwrap();
    let pattern = registry
        .get("widgets")
        .unwrap()
        .field("name")
        .unwrap()
        .pattern
        .clone()
        .unwrap();
    assert!(pattern.matches("aa1"));
    assert!(!pattern.matches("ab1"));
    assert!(!pattern.matches("xaa1"), "the whole value must match");
}

/// A pattern that backtracks past the cap fails the value instead of hanging (Q16).
#[test]
fn backtrack_cap_fails_the_value() {
    let pattern = crate::registry::Pattern::compile(r"(a|a)*\1b", 1_000).unwrap();
    assert!(!pattern.matches(&"a".repeat(64)));
}

/// C10: one run lists every problem of checks 2 to 6 and 9.
#[test]
fn semantic_checks_report_every_problem() {
    let gadgets = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget", "tenancy": "self",
        "displayField": "label", "immutableFields": ["ghost"],
        "owner": {"field": "maker", "scope": "ALL"},
        "fields": [
          {"name": "name", "type": "STRING"},
          {"name": "name", "type": "STRING"},
          {"name": "type", "type": "STRING"},
          {"name": "size", "type": "SIZE"},
          {"name": "parent", "type": "MASTER_DETAIL", "reference": {"collection": "tenants"}},
          {"name": "maker", "type": "LOOKUP", "reference": {"collection": "profiles"}},
          {"name": "other", "type": "LOOKUP", "reference": {"collection": "nowhere"}},
          {"name": "plain", "type": "INTEGER", "reference": {"collection": "users"}},
          {"name": "bare", "type": "LOOKUP"}
        ]}"#;
    let me = r#"{"name": "me", "displayName": "Me", "table": "gadget", "naturalKey": ["nope"],
        "fields": [{"name": "label", "type": "STRING"}]}"#;
    let records =
        r#"{"collection": "gadgets", "records": [{"name": "a", "colour": "red"}, {"name": "a"}, {"createdAt": "x"}]}"#;
    let platform = r#"{"resource": "tiers", "records": []}"#;
    let manifest = r#"{"formatVersion": 1, "id": "core", "settingNamespaces": ["ui", "ui", "Bad_ns"]}"#;
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(p, _)| *p != "package.json" && !p.starts_with("platform/"))
        .copied()
        .collect();
    files.extend([
        ("package.json", manifest),
        ("collections/gadgets.json", gadgets),
        ("collections/me.json", me),
        ("records/gadgets.json", records),
        ("platform/tiers.json", platform),
    ]);
    let package = Package::parse(&files, &crate::kernel::collections(), "0.0.0").unwrap();
    let problems =
        SystemCollectionRegistry::build(package, Vec::new(), &["me".to_owned()], DEFAULT_REGEX_BACKTRACK_LIMIT)
            .unwrap_err();
    insta::assert_snapshot!(problems.join("\n"));
}

/// C10: the format represents all 95 reference definitions. Each converts to a collection
/// document, round-trips through it, and converts back to the same definition (without the
/// keys kn names differently: table tenancy flags, audit fields, implied reference details).
#[test]
fn format_covers_reference_definitions() {
    let mut converted = 0;
    for reference in dump() {
        let document = to_document(reference);
        let spec: CollectionSpec = serde_json::from_value(document.clone())
            .unwrap_or_else(|e| panic!("{}: {e}\n{document:#}", reference["name"]));
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            document,
            "{} round-trips",
            reference["name"]
        );
        let back = from_document(&spec);
        assert!(
            back == comparable(reference),
            "{}\nback:\n{back:#}\nreference:\n{:#}",
            reference["name"],
            comparable(reference)
        );
        converted += 1;
    }
    assert_eq!(converted, 95);
}

const AUDIT: [&str; 4] = ["createdAt", "createdBy", "updatedAt", "updatedBy"];

fn to_document(reference: &Value) -> Value {
    let mut out = Map::new();
    out.insert("name".into(), reference["name"].clone());
    out.insert("displayName".into(), reference["displayName"].clone());
    if !reference["description"].is_null() {
        out.insert("description".into(), reference["description"].clone());
    }
    out.insert("table".into(), reference["tableName"].clone());
    if reference["readOnly"] == true {
        out.insert("readOnly".into(), json!(true));
    }
    if reference["selfScoped"] == true {
        out.insert("tenancy".into(), json!("self"));
    }
    if !reference["displayFieldName"].is_null() {
        out.insert("displayField".into(), reference["displayFieldName"].clone());
    }
    if reference["immutableFields"].as_array().is_some_and(|a| !a.is_empty()) {
        out.insert("immutableFields".into(), reference["immutableFields"].clone());
    }
    if !reference["ownerField"].is_null() {
        let mut owner = Map::new();
        owner.insert("field".into(), reference["ownerField"].clone());
        owner.insert("scope".into(), reference["ownerScope"].clone());
        if reference["ownerScopeReads"] == false {
            owner.insert("scopeReads".into(), json!(false));
        }
        out.insert("owner".into(), Value::Object(owner));
    }
    let fields: Vec<Value> = reference["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| !AUDIT.contains(&f["name"].as_str().unwrap()))
        .map(|f| {
            let mut field = Map::new();
            field.insert("name".into(), f["name"].clone());
            field.insert("type".into(), f["type"].clone());
            if !f["columnName"].is_null() {
                field.insert("column".into(), f["columnName"].clone());
            }
            if !f["description"].is_null() {
                field.insert("description".into(), f["description"].clone());
            }
            let required = f["nullable"] == false;
            if required != (f["type"] == "MASTER_DETAIL") {
                field.insert("required".into(), json!(required));
            }
            if f["unique"] == true {
                field.insert("unique".into(), json!(true));
            }
            if !f["defaultValue"].is_null() {
                field.insert("default".into(), f["defaultValue"].clone());
            }
            if !f["enumValues"].is_null() {
                field.insert("enum".into(), f["enumValues"].clone());
            }
            if let Some(rules) = f["validationRules"].as_object() {
                let set: Map<String, Value> = rules
                    .iter()
                    .filter(|(_, v)| !v.is_null())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if !set.is_empty() {
                    field.insert("validation".into(), Value::Object(set));
                }
            }
            if let Some(reference) = f["reference"].as_object() {
                let mut r = Map::new();
                r.insert("collection".into(), reference["targetCollection"].clone());
                if !reference["relationshipName"].is_null() {
                    r.insert("relationshipName".into(), reference["relationshipName"].clone());
                }
                field.insert("reference".into(), Value::Object(r));
            }
            for (key, name) in [
                ("immutable", "immutable"),
                ("serverOnly", "serverOnly"),
                ("systemMaintained", "systemMaintained"),
            ] {
                if f[key] == true {
                    field.insert(name.into(), json!(true));
                }
            }
            if !f["fieldTypeConfig"].is_null() {
                field.insert("typeConfig".into(), f["fieldTypeConfig"].clone());
            }
            Value::Object(field)
        })
        .collect();
    out.insert("fields".into(), Value::Array(fields));
    Value::Object(out)
}

/// The reference definition without what the format makes implicit.
fn comparable(reference: &Value) -> Value {
    let mut out = reference.clone();
    let map = out.as_object_mut().unwrap();
    map.remove("tenantScoped");
    map.remove("sharesSystemRows");
    let fields = map["fields"].as_array_mut().unwrap();
    fields.retain(|f| !AUDIT.contains(&f["name"].as_str().unwrap()));
    for field in fields {
        let f = field.as_object_mut().unwrap();
        // trackHistory is false on every system field; the reference's other parts follow
        // from the type (targetField id, relationshipType, cascadeDelete).
        f.remove("trackHistory");
        if let Some(r) = f.get_mut("reference").and_then(Value::as_object_mut) {
            r.remove("targetField");
            r.remove("relationshipType");
            r.remove("cascadeDelete");
        }
        // A rules object with every rule null says nothing.
        if f["validationRules"]
            .as_object()
            .is_some_and(|r| r.values().all(Value::is_null))
        {
            f.insert("validationRules".into(), Value::Null);
        }
    }
    out
}

fn from_document(spec: &CollectionSpec) -> Value {
    let mut immutable = spec.immutable_fields.clone();
    immutable.sort();
    let fields: Vec<Value> = spec
        .fields
        .iter()
        .map(|f| {
            let rules = f.validation.as_ref().map(|r| {
                json!({"minValue": r.min_value, "maxValue": r.max_value, "minLength": r.min_length,
                       "maxLength": r.max_length, "pattern": r.pattern})
            });
            json!({
                "name": f.name,
                "type": f.type_key,
                "nullable": !f.required.unwrap_or(f.type_key == "MASTER_DETAIL"),
                "immutable": f.immutable,
                "unique": f.unique,
                "defaultValue": f.default,
                "validationRules": rules,
                "enumValues": f.enum_values,
                "reference": f.reference.as_ref().map(|r| json!({"targetCollection": r.target(), "relationshipName": r.relationship_name})),
                "fieldTypeConfig": f.type_config,
                "columnName": f.column,
                "description": f.description,
                "serverOnly": f.server_only,
                "systemMaintained": f.system_maintained,
            })
        })
        .collect();
    json!({
        "name": spec.name,
        "displayName": spec.display_name,
        "description": spec.description,
        "tableName": spec.table,
        "readOnly": spec.read_only,
        "selfScoped": spec.tenancy == crate::spec::Tenancy::SelfScoped,
        "immutableFields": immutable,
        "displayFieldName": spec.display_field,
        "ownerField": spec.owner.as_ref().map(|o| &o.field),
        "ownerScope": spec.owner.as_ref().map_or(json!("NONE"), |o| serde_json::to_value(o.scope).unwrap()),
        "ownerScopeReads": spec.owner.as_ref().is_none_or(|o| o.scope_reads),
        "fields": fields,
    })
}

/// Spec p1/08 Q9 (check 10): each `readPermission` and `writePermission` name is a system
/// permission the package knows (its `permissions` records, spec p2/04 C1); an empty list, a
/// repeated name and a malformed name are refused too.
/// N20: a permission that serves stored copies cannot also gate a collection.
#[test]
fn a_copying_permission_cannot_gate_a_collection() {
    let gadgets = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget",
        "readPermission": ["VIEW_ALL_DATA"],
        "fields": [{"name": "name", "type": "STRING"}]}"#;
    let catalog = CORE_FILES
        .iter()
        .find(|(path, _)| *path == "records/permissions.json")
        .unwrap()
        .1
        .replacen(
            r#"{"name": "VIEW_ALL_DATA","#,
            r#"{"name": "VIEW_ALL_DATA", "copies": ["users.email"],"#,
            1,
        );
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/") && *path != "records/permissions.json")
        .copied()
        .collect();
    files.push(("records/permissions.json", &catalog));
    files.push(("collections/gadgets.json", gadgets));
    let package = Package::parse(&files, &crate::kernel::collections(), "0.0.0").unwrap();
    let problems =
        SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap_err();
    assert!(
        problems.iter().any(|p| p.contains("VIEW_ALL_DATA lists copies")),
        "{problems:?}"
    );
}

#[test]
fn unknown_permission_name_is_refused() {
    let gadgets = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget",
        "readPermission": ["VIEW_ALL_DATA", "MANAGE_GADGETS"],
        "writePermission": ["MODIFY_ALL_DATA", "MODIFY_ALL_DATA", "lower_case"],
        "fields": [{"name": "name", "type": "STRING"}]}"#;
    let widgets = r#"{"name": "widgets", "displayName": "Widgets", "table": "widget", "readPermission": [],
        "fields": [{"name": "name", "type": "STRING"}]}"#;
    let problems = with_core(&[
        ("collections/gadgets.json", gadgets),
        ("collections/widgets.json", widgets),
    ])
    .unwrap_err();
    assert_eq!(
        problems,
        [
            "collection gadgets: readPermission MANAGE_GADGETS is not a known system permission",
            "collection gadgets: writePermission lists MODIFY_ALL_DATA twice",
            "collection gadgets: writePermission lower_case must match ^[A-Z][A-Z0-9_]*$",
            "collection widgets: readPermission is empty",
        ]
    );
    let known = crate::registry::known_permissions(&crate::package::core().unwrap());
    assert!(known.contains("VIEW_SETUP") && known.contains("MANAGE_USERS") && known.contains("MANAGE_TENANTS"));
    assert_eq!(
        known.len(),
        54,
        "core's catalog: 48 grantable entries (spec p11/06 R21: SEND_REPORT_COPIES; spec p11/05 R17: EXPORT_REPORTS; spec p11/02 R45: SHARE_REPORTS, PUBLISH_REPORTS, MANAGE_REPORTS; spec p11/01 R45: CREATE_REPORTS; spec p6/17 R8: START_FORM_DOCUMENTS; spec p8/26 R9, R21: RUN_BULK_ACTIONS, EXPORT_RECORDS; spec p8/25 R11: MANAGE_RECORD_ENTRIES; spec p10/14 R38: IMPERSONATE_USERS, IMPERSONATE_USERS_WRITE; spec p10/13 R43: VIEW_NOTIFICATION_LOG; spec p10/16 R42: MANAGE_CONNECTORS, CALL_CONNECTORS, VIEW_CONNECTOR_LOG; spec p9/01 C9: MANAGE_ORG_TREE; p9/10 R4: MANAGE_DOMAINS; \
         p9/11 R25: VIEW_NODE_USAGE; p9/12 R22: OFFBOARD_ORG_NODES; p2/47 R9: OVERRIDE_SEAL; p10/03 R13: MANAGE_FX_RATES; p10/20 R20: MANAGE_CALENDARS; p10/07 R3: MANAGE_SNAPSHOTS; p10/06 R22: RUN_CALCULATIONS; p10/19 R21: VIEW_AUDIT, WRITE_AUDIT; p10/17 R26: VIEW_ANALYTICS and MANAGE_ANALYTICS; p10/12 R2: MANAGE_LLM_MODELS) and MANAGE_TENANTS"
    );
}

/// Spec p2/04 C1, C14: a system grant names a catalog entry that is not platform-only, and an
/// entry's `dataActions` are distinct record actions.
#[test]
fn grant_records_name_grantable_catalog_entries() {
    let core_catalog = CORE_FILES
        .iter()
        .find(|(p, _)| *p == "records/permissions.json")
        .unwrap()
        .1;
    let mut catalog: serde_json::Value = serde_json::from_str(core_catalog).unwrap();
    let records = catalog["records"].as_array_mut().unwrap();
    records.push(
        serde_json::json!({"name": "MANAGE_GADGETS", "displayName": "Manage Gadgets", "category": "Gadgets",
        "dataActions": ["read", "read"]}),
    );
    records.push(
        serde_json::json!({"name": "RUN_GADGETS", "displayName": "Run Gadgets", "category": "Gadgets",
        "dataActions": ["fly"]}),
    );
    let catalog = catalog.to_string();
    let catalog = catalog.as_str();
    let grants = r#"{"collection": "profile-system-permissions", "records": [
        {"profileId": "Standard User", "permissionName": "MANAGE_TENANTS"},
        {"profileId": "Standard User", "permissionName": "NO_SUCH_PERMISSION"}]}"#;
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(p, _)| !p.starts_with("platform/"))
        .map(|&(path, content)| match path {
            "records/permissions.json" => (path, catalog),
            "records/profile-system-permissions.json" => (path, grants),
            _ => (path, content),
        })
        .collect();
    let package = Package::parse(&files, &crate::kernel::collections(), "0.0.0").unwrap();
    let problems =
        SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap_err();
    for expected in [
        "records/permissions.json: MANAGE_GADGETS: dataActions must be distinct values of read, create, edit, delete",
        "records/permissions.json: RUN_GADGETS: dataActions must be distinct values of read, create, edit, delete",
        "records/profile-system-permissions.json: MANAGE_TENANTS is held only through the platform-admin grant",
        "records/profile-system-permissions.json: NO_SUCH_PERMISSION is not a known system permission",
    ] {
        assert!(problems.iter().any(|p| p == expected), "{expected} not in {problems:?}");
    }
}

/// Spec p2/41 R6, C7: every catalog entry states `setupGrade`, the seeded catalog marks all but
/// the ordinary-member permissions, and no ordinary member's profile holds a setup-grade
/// one. `MANAGE_APPROVALS` is admin-grade (kn-dev spec p3/11 C17); `BULK_RECORD_JOBS` is not
/// setup-grade (kn-dev spec p6/09 C4: it admits a job, not a setup screen), nor are
/// `GENERATE_DOCUMENTS` and `DELETE_DOCUMENTS` (kn-dev spec p6/12 C34: they act on records), nor
/// `START_FORM_DOCUMENTS` (kn-dev spec p6/17 R8), `CREATE_REPORTS` (kn-dev spec p11/01 R45), the three report permissions of kn-dev spec p11/02, `SEND_REPORT_COPIES` (kn-dev spec p11/06 R21), nor
/// `VIEW_NODE_USAGE` (kn-dev spec p9/11 R25: a read of counts, which a node's own readers use).
#[test]
fn no_ordinary_profile_holds_a_setup_grade_permission() {
    let core = crate::package::core().unwrap();
    let grade = crate::registry::setup_grade_permissions(&core);
    let known = crate::registry::known_permissions(&core);
    let ordinary: BTreeSet<String> = [
        "API_ACCESS",
        "BULK_RECORD_JOBS",
        "DELETE_DOCUMENTS",
        "EXPORT_RECORDS",
        "EXPORT_REPORTS",
        "CREATE_REPORTS",
        "GENERATE_DOCUMENTS",
        "MANAGE_FX_RATES",
        "MANAGE_LISTVIEWS",
        "MANAGE_RECORD_ENTRIES",
        "MANAGE_REPORTS",
        "PUBLISH_REPORTS",
        "SEND_REPORT_COPIES",
        "SHARE_REPORTS",
        "RUN_BULK_ACTIONS",
        "START_FORM_DOCUMENTS",
        "VIEW_CONNECTOR_LOG",
        "VIEW_CREDENTIALS",
        "VIEW_NOTIFICATION_LOG",
        "VIEW_NODE_USAGE",
    ]
    .map(str::to_owned)
    .into();
    assert_eq!(
        grade,
        &known - &ordinary,
        "every catalog entry but the ordinary ones is setup-grade"
    );
    assert!(crate::registry::no_ordinary_profile_holds_a_setup_grade_permission(&core).is_empty());

    let core_catalog = CORE_FILES
        .iter()
        .find(|(p, _)| *p == "records/permissions.json")
        .unwrap()
        .1;
    let mut catalog: serde_json::Value = serde_json::from_str(core_catalog).unwrap();
    let records = catalog["records"].as_array_mut().unwrap();
    for record in records.iter_mut() {
        if record["name"] == "MANAGE_SHARING" {
            record.as_object_mut().unwrap().remove("setupGrade");
        }
    }
    let catalog = catalog.to_string();
    let grants = r#"{"collection": "profile-system-permissions", "records": [
        {"profileId": "Standard User", "permissionName": "API_ACCESS"},
        {"profileId": "Standard User", "permissionName": "MANAGE_USERS"},
        {"profileId": "Solution Manager", "permissionName": "API_ACCESS"},
        {"profileId": "Solution Manager", "permissionName": "VIEW_SETUP"},
        {"profileId": "Solution Manager", "permissionName": "MANAGE_USERS"},
        {"profileId": "Read Only", "permissionName": "VIEW_ALL_DATA"}]}"#;
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(p, _)| !p.starts_with("platform/"))
        .map(|&(path, content)| match path {
            "records/permissions.json" => (path, catalog.as_str()),
            "records/profile-system-permissions.json" => (path, grants),
            _ => (path, content),
        })
        .collect();
    let package = Package::parse(&files, &crate::kernel::collections(), "0.0.0").unwrap();
    let problems =
        SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap_err();
    let ours: Vec<&String> = problems
        .iter()
        .filter(|p| p.contains("setup-grade") || p.contains("setupGrade"))
        .collect();
    assert_eq!(
        ours,
        [
            "records/permissions.json: MANAGE_SHARING: setupGrade must be stated, true or false",
            "records/profile-system-permissions.json: profile Standard User is an ordinary member's (API_ACCESS without VIEW_SETUP) and holds the setup-grade MANAGE_USERS",
        ]
    );
}

/// Spec p1/11 X6: every Phase 1 field type names the shell control that renders it (spec p1/11
/// → Field controls); the keys are catalog data, so a module's type can name its own.
#[test]
fn every_phase1_field_type_has_a_catalog_renderer() {
    let expected = [
        ("FORMULA", "formula"),
        ("ROLLUP_SUMMARY", "number"),
        ("ROLLUP_SUMMARY_DATE", "date"),
        ("ROLLUP_SUMMARY_DATETIME", "datetime"),
        ("ROLLUP_SUMMARY_MONEY", "money"),
        ("AUTO_NUMBER", "text"),
        ("PICKLIST", "picklist"),
        ("MULTI_PICKLIST", "multi_picklist"),
        ("STRING", "text"),
        ("TEXT", "textarea"),
        ("INTEGER", "integer"),
        ("LONG", "integer"),
        ("DOUBLE", "number"),
        ("BOOLEAN", "checkbox"),
        ("DATE", "date"),
        ("DATETIME", "datetime"),
        ("JSON", "json"),
        ("LOOKUP", "reference"),
        ("MASTER_DETAIL", "reference"),
        // Spec p2/05 D12.
        ("MONEY", "money"),
        ("RATE", "number"),
        ("PERCENT", "percent"),
        ("PHONE", "phone"),
        ("EMAIL", "email"),
        ("URL", "url"),
        ("RICH_TEXT", "rich_text"),
        ("EXTERNAL_ID", "text"),
        ("ARRAY", "json"),
        // Kn-dev spec p4/13 C4.
        ("ENTITLEMENTS", "json"),
        ("GEOLOCATION", "geolocation"),
        // Kn-dev spec p10/11 R9.
        ("DEFINED_VALUES", "json"),
    ];
    let package = core().unwrap();
    let records = &package.records_of("field-types").unwrap().records;
    let renderers: Vec<(&str, &str)> = records
        .iter()
        .map(|r| {
            (
                r["key"].as_str().unwrap(),
                r.get("renderer").and_then(Value::as_str).unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(renderers, expected);
}

/// Spec p2/03 → Inverse name contract, items 2–5: a package's inverse names are relationship
/// names, only on reference fields, unique on their target against its fields and the other
/// inverse names; the registry derives each target's to-many relationships (item 7).
#[test]
fn inverse_names_unique_per_target() {
    let parent = r#"{"name": "widgets", "displayName": "Widgets", "table": "widget",
        "fields": [{"name": "name", "type": "STRING"}]}"#;
    let child = |name: &str, inverse: &str| {
        format!(
            r#"{{"name": "{name}", "displayName": "X", "table": "{table}",
            "fields": [{{"name": "name", "type": "STRING"}},
                       {{"name": "widget", "type": "MASTER_DETAIL",
                        "reference": {{"collection": "widgets", "inverseName": "{inverse}"}}}},
                       {{"name": "label", "type": "STRING", "reference": {{"collection": "widgets", "inverseName": "labels"}}}}]}}"#,
            table = name.replace('-', "_"),
        )
    };
    let parts = child("widget-parts", "parts");
    let clash = child("widget-bits", "parts");
    let field = child("widget-names", "name");
    let reserved = child("widget-links", "links");
    let problems = with_core(&[
        ("collections/widgets.json", parent),
        ("collections/widget-parts.json", &parts),
        ("collections/widget-bits.json", &clash),
        ("collections/widget-names.json", &field),
        ("collections/widget-links.json", &reserved),
    ])
    .unwrap_err();
    let has = |needle: &str| problems.iter().any(|p| p.contains(needle));
    assert!(
        has("'parts' is already a field or relationship of 'widgets'"),
        "{problems:?}"
    );
    assert!(
        has("'name' is already a field or relationship of 'widgets'"),
        "{problems:?}"
    );
    assert!(
        has("inverseName links is not a valid relationship name"),
        "{problems:?}"
    );
    assert!(
        has("field label: inverseName applies only to a reference field"),
        "{problems:?}"
    );

    let parts = r#"{"name": "widget-parts", "displayName": "Parts", "table": "widget_part",
        "fields": [{"name": "name", "type": "STRING"},
                   {"name": "widget", "type": "MASTER_DETAIL",
                    "reference": {"collection": "widgets", "inverseName": "parts"}}]}"#;
    let registry = with_core(&[
        ("collections/widgets.json", parent),
        ("collections/widget-parts.json", parts),
    ])
    .unwrap();
    let widgets = registry.get("widgets").unwrap();
    let to_many = widgets.to_many("parts").unwrap();
    assert_eq!(
        (to_many.child.as_str(), to_many.field.as_str()),
        ("widget-parts", "widget")
    );
    // Core's seeds (the table of the inverse name contract).
    let profiles = registry.get("profiles").unwrap();
    for (name, child) in [
        ("systemPermissions", "profile-system-permissions"),
        ("objectPermissions", "profile-object-permissions"),
        ("fieldPermissions", "profile-field-permissions"),
    ] {
        assert_eq!(profiles.to_many(name).unwrap().child, child);
    }
    assert_eq!(
        registry.get("collections").unwrap().to_many("fields").unwrap().child,
        "fields"
    );
}

/// The `ui-messages` records generated from `copy` (area `setup`)
/// and `app` (area `app`, kn-dev spec p3/12): one row per key, in key order, locale `en`, each on
/// its own line (spec p2/41 → Copy).
fn generated_ui_messages(copy: &str, app: &str) -> String {
    let setup: Map<String, Value> = serde_json::from_str(copy).unwrap();
    let app: Map<String, Value> = serde_json::from_str(app).unwrap();
    let duplicated: Vec<&String> = app.keys().filter(|key| setup.contains_key(*key)).collect();
    assert!(duplicated.is_empty(), "keys in both copies: {duplicated:?}");
    let mut messages: Vec<(&String, &str, &Value)> = setup
        .iter()
        .map(|(key, text)| (key, "setup", text))
        .chain(app.iter().map(|(key, text)| (key, "app", text)))
        .collect();
    messages.sort_by(|a, b| a.0.cmp(b.0));
    let rows: Vec<String> = messages
        .iter()
        .map(|(key, area, text)| {
            format!(
                "    {{\"key\":{},\"locale\":\"en\",\"area\":\"{area}\",\"text\":{}}}",
                serde_json::to_string(key).unwrap(),
                serde_json::to_string(text).unwrap()
            )
        })
        .collect();
    format!(
        "{{\n  \"collection\": \"ui-messages\",\n  \"records\": [\n{}\n  ]\n}}\n",
        rows.join(",\n")
    )
}

/// Spec p2/41 → Source of the seed: `records/ui-messages.json` is generated from kn-shell's
/// `mfe/setup/messages/en.json` (read in place through the link `metadata/ui-messages.en.json`,
/// kn-dev spec ops/monorepo D6) and kn-core's own app copy, and both copies are in canonical form
/// (sorted keys, two-space indent, final newline). `KN_UPDATE_DOCS=1` rewrites the records.
#[test]
fn ui_messages_seed_is_generated() {
    let copy = include_str!("../../../../metadata/ui-messages.en.json");
    let app = include_str!("../../../../metadata/ui-messages.app.en.json");
    let records = "metadata/system/records/ui-messages.json";
    check_generated(records, &generated_ui_messages(copy, app));
    for (name, text) in [("ui-messages.en.json", copy), ("ui-messages.app.en.json", app)] {
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            format!("{}\n", serde_json::to_string_pretty(&parsed).unwrap()),
            text,
            "metadata/{name} is not in canonical form"
        );
    }
    let in_package = CORE_FILES
        .iter()
        .find(|(path, _)| *path == "records/ui-messages.json")
        .map(|(_, text)| *text);
    assert_eq!(
        in_package.map(str::to_owned),
        std::fs::read_to_string(repo_root().join(records)).ok()
    );
}

/// The records of the core package file `path`.
fn core_records(path: &str) -> Vec<Value> {
    let (_, text) = CORE_FILES.iter().find(|(p, _)| *p == path).unwrap();
    let file: Value = serde_json::from_str(text).unwrap();
    file["records"].as_array().unwrap().clone()
}

/// Spec p3/06 C17 (b): no seeded profile but System Administrator authors flows, since a flow
/// acts as other users.
#[test]
fn solution_manager_has_no_manage_workflows() {
    let holders: BTreeSet<String> = core_records("records/profile-system-permissions.json")
        .iter()
        .filter(|grant| grant["permissionName"] == "MANAGE_WORKFLOWS")
        .map(|grant| grant["profileId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(holders, BTreeSet::from(["System Administrator".to_owned()]));
}

/// Spec p3/06 C17 (a): the catalog says `MANAGE_WORKFLOWS` is admin-grade.
#[test]
fn manage_workflows_description_says_admin_grade() {
    let permissions = core_records("records/permissions.json");
    let manage = permissions
        .iter()
        .find(|permission| permission["name"] == "MANAGE_WORKFLOWS")
        .unwrap();
    assert_eq!(
        manage["description"],
        "Create and modify flows and scheduled jobs. Admin-grade: a flow acts as other users."
    );
    assert_eq!(manage["setupGrade"], true);
}

/// Spec p3/06 C12: a package collection has no flow access unless its package sets it; kn-core's
/// sets `users` to `read`, and a user collection's `flowAccess` defaults to `write`.
#[test]
fn flow_access_defaults() {
    let opted = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget", "flowAccess": "read",
        "fields": [{"name": "name", "type": "STRING"}]}"#;
    let registry = with_core(&[("collections/gadgets.json", opted)]).unwrap();
    assert_eq!(registry.get("users").unwrap().spec.flow_access, FlowAccess::Read);
    assert_eq!(registry.get("gadgets").unwrap().spec.flow_access, FlowAccess::Read);
    for name in [
        "tenants",
        "profiles",
        "collections",
        "fields",
        "flows",
        "flow-tools",
        "scheduled-jobs",
    ] {
        assert_eq!(registry.get(name).unwrap().spec.flow_access, FlowAccess::None, "{name}");
    }
    let collections = registry.get("collections").unwrap();
    let field = collections.field("flowAccess").unwrap();
    assert_eq!(field.spec.default, Some(json!("write")));
    assert!(
        field.spec.access.is_declared(),
        "raising it lets flows write: a plan asks consent"
    );
    assert_eq!(FlowAccess::parse("write"), FlowAccess::Write);
    assert_eq!(FlowAccess::parse("bogus"), FlowAccess::None);
}

/// Kn-dev spec p3/11 C17: `MANAGE_APPROVALS` is setup-grade and says what it grants.
#[test]
fn manage_approvals_is_setup_grade() {
    let core = crate::package::core().unwrap();
    assert!(crate::registry::setup_grade_permissions(&core).contains("MANAGE_APPROVALS"));
    let catalog: serde_json::Value = serde_json::from_str(
        CORE_FILES
            .iter()
            .find(|(p, _)| *p == "records/permissions.json")
            .unwrap()
            .1,
    )
    .unwrap();
    let entry = catalog["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "MANAGE_APPROVALS")
        .unwrap();
    assert!(entry["description"].as_str().unwrap().contains("Admin-grade"));
}

/// Kn-dev spec p3/11 C17 (b): the package no longer grants `MANAGE_APPROVALS` to Contract Manager.
#[test]
fn contract_manager_has_no_manage_approvals() {
    let grants: serde_json::Value = serde_json::from_str(
        CORE_FILES
            .iter()
            .find(|(p, _)| *p == "records/profile-system-permissions.json")
            .unwrap()
            .1,
    )
    .unwrap();
    let held: Vec<&str> = grants["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["permissionName"] == "MANAGE_APPROVALS")
        .filter_map(|r| r["profileId"].as_str())
        .collect();
    assert_eq!(held, ["System Administrator"]);
}

/// The core package with `path` replaced by `text`.
fn with_core_file(path: &str, text: &str) -> Result<SystemCollectionRegistry, Vec<String>> {
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(p, _)| !p.starts_with("platform/") && *p != path)
        .copied()
        .collect();
    files.push((path, text));
    let package = Package::parse(&files, &crate::kernel::collections(), "0.0.0")?;
    SystemCollectionRegistry::build(package, Vec::new(), &["me".to_owned()], DEFAULT_REGEX_BACKTRACK_LIMIT)
}

/// Kn-dev spec p3/12 C9: the timeline's approval and run sources are four `entries` rows of the
/// package, after record history, each titled by a message and loaded by the package checks.
#[test]
fn activity_sources_rows_load() {
    with_core(&[]).unwrap();
    let rows = core_records("records/activity-sources.json");
    let names: Vec<&str> = rows.iter().map(|row| row["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "record-versions",
            "approval-submissions",
            "approval-decisions",
            "approval-endings",
            "flow-runs",
            // Kn-dev spec p8/25 R21: the record's notes and tasks.
            "record-entries"
        ]
    );
    let entries = rows.iter().find(|row| row["name"] == "record-entries").unwrap();
    assert_eq!(entries["kind"], "notes");
    assert_eq!(entries["path"], "/api/record-entries");
    let row = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap().clone();
    let pair = json!({"filter[collection][eq]": "{collection}", "filter[record][eq]": "{id}"});
    for (name, path, time, actor, title, variant, detail) in [
        (
            "approval-submissions",
            "/api/approval-requests",
            "submittedAt",
            "submittedBy",
            "core.activity.approvalSubmitted",
            None,
            Some("comment"),
        ),
        (
            "approval-decisions",
            "/api/approval-assignments",
            "decidedAt",
            "approver",
            "core.activity.approvalDecision",
            Some("status"),
            Some("comment"),
        ),
        (
            "approval-endings",
            "/api/approval-requests",
            "completedAt",
            "completedBy",
            "core.activity.approvalEnded",
            Some("status"),
            Some("completionComment"),
        ),
        (
            "flow-runs",
            "/api/flow-runs",
            "queuedAt",
            "actor",
            "core.activity.flowRun",
            Some("status"),
            None,
        ),
    ] {
        let row = row(name);
        assert_eq!(
            (
                &row["kind"],
                &row["path"],
                &row["timeField"],
                &row["actorField"],
                &row["titleMessage"]
            ),
            (
                &json!("entries"),
                &json!(path),
                &json!(time),
                &json!(actor),
                &json!(title)
            ),
            "{name}"
        );
        assert_eq!(row.get("titleVariant"), variant.map(|v| json!(v)).as_ref(), "{name}");
        assert_eq!(row.get("detailField"), detail.map(|v| json!(v)).as_ref(), "{name}");
        assert!(row.get("titleField").is_none(), "{name}");
        if name != "flow-runs" {
            for (key, value) in pair.as_object().unwrap() {
                assert_eq!(&row["params"][key], value, "{name}");
            }
        }
    }
    assert_eq!(
        row("approval-decisions")["params"]["filter[status][in]"],
        "APPROVED,REJECTED"
    );
    assert_eq!(
        row("approval-endings")["params"]["filter[status][in]"],
        "RECALLED,CANCELLED"
    );
    assert_eq!(
        row("flow-runs")["params"],
        json!({"filter[collection]": "{collection}", "filter[record]": "{id}", "sort": "-queuedAt"}),
        "the run record scope takes the plain filters (C6)"
    );
}

/// Kn-dev spec p3/12 C9: every source's title has its `app` message and one per value its
/// variant can serve, with the spec's `en` copy; a missing variant message fails the load.
#[test]
fn every_activity_message_has_its_variants() {
    let app: Map<String, Value> =
        serde_json::from_str(include_str!("../../../../metadata/ui-messages.app.en.json")).unwrap();
    for (key, text) in [
        ("core.activity.approvalSubmitted", "Submitted for approval"),
        ("core.activity.approvalDecision.APPROVED", "Approved at {step}"),
        ("core.activity.approvalDecision.REJECTED", "Rejected at {step}"),
        ("core.activity.approvalEnded.RECALLED", "Recalled"),
        ("core.activity.approvalEnded.CANCELLED", "Approval cancelled"),
        ("core.activity.flowRun.QUEUED", "{flowDisplayName} queued"),
        ("core.activity.flowRun.RUNNING", "{flowDisplayName} running"),
        ("core.activity.flowRun.WAITING", "{flowDisplayName} waiting"),
        ("core.activity.flowRun.SUCCEEDED", "{flowDisplayName} succeeded"),
        ("core.activity.flowRun.FAILED", "{flowDisplayName} failed"),
        ("core.activity.flowRun.CANCELLED", "{flowDisplayName} cancelled"),
    ] {
        assert_eq!(app.get(key), Some(&json!(text)), "{key}");
    }
    let seeded = core_records("records/ui-messages.json");
    for key in app.keys() {
        assert!(
            seeded.iter().any(|row| row["key"] == *key && row["area"] == "app"),
            "{key} is an app message of the seed"
        );
    }

    // Drop one variant's message: the package no longer loads, naming the row.
    let without: Vec<Value> = seeded
        .iter()
        .filter(|row| row["key"] != "core.activity.flowRun.WAITING")
        .cloned()
        .collect();
    let text = serde_json::to_string(&json!({"collection": "ui-messages", "records": without})).unwrap();
    let problems = with_core_file("records/ui-messages.json", &text).unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("flow-runs") && p.contains("core.activity.flowRun.WAITING")),
        "{problems:?}"
    );
}

/// Kn-dev spec p3/12 C12: the inbox view, its route and the default menu's counted link.
#[test]
fn approvals_inbox_view_route_and_link() {
    let views = core_records("records/ui-views.json");
    let view = views.iter().find(|v| v["name"] == "core.approvals.inbox").unwrap();
    assert_eq!(
        (&view["area"], &view["active"], &view["published"]),
        (&json!("app"), &json!(true), &json!(true)),
        "{view}"
    );
    let definition = &view["definition"];
    let text = definition.to_string();
    for needle in [
        "\"kn.page-header\"",
        "\"core.approvals.inbox.title\"",
        "\"core.approvals.inbox.waiting\"",
        "\"core.approvals.inbox.submitted\"",
        "\"approval-assignments\"",
        "\"approval-requests\"",
    ] {
        assert!(text.contains(needle), "{needle} in {text}");
    }
    let routes = core_records("records/ui-routes.json");
    let route = routes.iter().find(|r| r["name"] == "core.app.approvals").unwrap();
    assert_eq!(
        (&route["path"], &route["area"], &route["chrome"], &route["target"]),
        (
            &json!("/app/approvals"),
            &json!("app"),
            &json!("app"),
            &json!({"kind": "view", "ref": "core.approvals.inbox"})
        ),
        "{route}"
    );
    assert!(
        route
            .get("permissions")
            .is_none_or(|p| p.as_array().is_some_and(Vec::is_empty)),
        "{route}"
    );
    let menus = core_records("records/ui-menus.json");
    let default = menus.iter().find(|m| m["name"] == "default").unwrap();
    let link = default["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == "approvals")
        .unwrap();
    assert_eq!(
        link,
        &json!({"key": "approvals", "route": "core.app.approvals", "icon": "inbox", "count": {
            "collection": "approval-assignments",
            "filters": [
                {"field": "approver", "op": "eq", "value": {"$user": "id"}},
                {"field": "status", "op": "eq", "value": "PENDING"},
            ],
        }})
    );
}

/// Kn-dev spec p6/09 C17: the bulk jobs pages are seeded views behind `BULK_RECORD_JOBS`: the list,
/// the job (its results filtered by the route's job) and the form with C18's file input, their app
/// routes and a link under the default menu's Data group.
#[test]
fn bulk_jobs_pages_are_seeded() {
    let routes = core_records("records/ui-routes.json");
    for (name, path, view) in [
        ("core.bulk-jobs", "/bulk-jobs", "core.bulk-jobs.list"),
        ("core.bulk-jobs.new", "/bulk-jobs/new", "core.bulk-jobs.new"),
        ("core.bulk-jobs.detail", "/bulk-jobs/:id", "core.bulk-jobs.detail"),
    ] {
        let route = routes.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(
            (
                &route["path"],
                &route["area"],
                &route["chrome"],
                &route["target"],
                &route["permissions"]
            ),
            (
                &json!(path),
                &json!("app"),
                &json!("app"),
                &json!({"kind": "view", "ref": view}),
                &json!(["BULK_RECORD_JOBS"])
            ),
            "{route}"
        );
    }

    let views = core_records("records/ui-views.json");
    let view = |name: &str| {
        let view = views.iter().find(|v| v["name"] == name).unwrap();
        assert_eq!(
            (&view["area"], &view["active"], &view["published"]),
            (&json!("app"), &json!(true), &json!(true)),
            "{view}"
        );
        view["definition"]["nodes"].as_array().unwrap().clone()
    };
    let list = view("core.bulk-jobs.list");
    let jobs = list.iter().find(|n| n["type"] == "kn.record-list").unwrap();
    assert_eq!(jobs["props"]["collection"], json!("bulk-jobs"));
    assert_eq!(jobs["props"]["defaultSort"], json!("-createdAt"));
    assert_eq!(
        jobs["props"]["routes"],
        json!({"list": "core.bulk-jobs", "detail": "core.bulk-jobs.detail", "new": "core.bulk-jobs.new"})
    );

    let detail = view("core.bulk-jobs.detail");
    let job = detail.iter().find(|n| n["type"] == "kn.record-detail").unwrap();
    assert_eq!(
        (&job["props"]["collection"], &job["props"]["id"]),
        (&json!("bulk-jobs"), &json!({"$route": "id"}))
    );
    let results = detail.iter().find(|n| n["type"] == "kn.record-list").unwrap();
    assert_eq!(results["props"]["collection"], json!("bulk-job-results"));
    assert_eq!(
        results["props"]["fixedFilters"],
        json!([{"field": "job", "op": "eq", "value": {"$route": "id"}}])
    );
    assert_eq!(results["props"]["defaultSort"], json!("row"));

    let new = view("core.bulk-jobs.new");
    let form = new.iter().find(|n| n["type"] == "kn.record-form").unwrap();
    assert_eq!(form["props"]["collection"], json!("bulk-jobs"));
    let text = form.to_string();
    for needle in [
        "\"kn.file-input\"",
        "\"bulk.max-file-bytes\"",
        "\"operation\"",
        "\"collection\"",
        "\"matchField\"",
        "\"delimiter\"",
        "\"dryRun\"",
    ] {
        assert!(text.contains(needle), "{needle} in {text}");
    }

    let menus = core_records("records/ui-menus.json");
    let default = menus.iter().find(|m| m["name"] == "default").unwrap();
    let data = default["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == "data")
        .unwrap();
    assert_eq!(data["label"], json!("Data"));
    assert_eq!(
        data["children"],
        json!([{"key": "bulk-jobs", "route": "core.bulk-jobs", "icon": "layers"}])
    );

    let app: Map<String, Value> =
        serde_json::from_str(include_str!("../../../../metadata/ui-messages.app.en.json")).unwrap();
    for key in ["core.bulkJobs.list.title", "core.bulkJobs.detail.results"] {
        assert!(app.contains_key(key), "{key}");
    }
}

/// Kn-dev spec p3/12 C2, C3: the record route lists the five approval actions, and each is a
/// catalog entry of placement `record-action` with no bundle.
#[test]
fn record_route_lists_the_approval_actions() {
    let keys = [
        "core.approvals.submit",
        "core.approvals.approve",
        "core.approvals.reject",
        "core.approvals.recall",
        "core.approvals.cancel",
    ];
    let routes = core_records("records/ui-routes.json");
    let route = routes.iter().find(|r| r["name"] == "core.app.record").unwrap();
    let actions: Vec<&str> = route["target"]["params"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for key in keys {
        assert!(actions.contains(&key), "{key} in {actions:?}");
    }
    let components = core_records("records/components.json");
    for key in keys {
        let entry = components.iter().find(|c| c["key"] == key).unwrap();
        assert_eq!(entry["placements"], json!(["record-action"]), "{key}");
        assert!(entry.get("bundle").is_none_or(Value::is_null), "{key}");
    }
}

/// Kn-dev spec p5/10 C14: the users list offers "New portal user" and shows `userType`; that
/// route opens the record form over `users` with `userType` `PORTAL` preset and the profile
/// choices narrowed to `Portal User`, behind the same permissions as "New user". The user detail
/// keeps the Invite action, which the issuer decides for a portal user.
#[test]
fn users_pages_offer_a_new_portal_user() {
    let views = core_records("records/ui-views.json");
    let view = |name: &str| views.iter().find(|v| v["name"] == name).unwrap().clone();
    let list = view("core.users");
    let nodes = list["definition"]["nodes"].as_array().unwrap();
    let button = nodes.iter().find(|n| n["type"] == "kn.action-button").unwrap();
    assert_eq!(button["props"]["route"], json!("core.users.new-portal"), "{list}");
    assert_eq!(button["props"]["label"], json!("New portal user"), "{list}");
    let records = nodes.iter().find(|n| n["type"] == "kn.record-list").unwrap();
    assert!(
        records["props"]["columnLayout"]
            .as_array()
            .unwrap()
            .iter()
            .any(|column| column["field"] == "userType"),
        "{records}"
    );

    let form = view("core.users.new-portal");
    assert_eq!(form["area"], json!("setup"));
    let node = &form["definition"]["nodes"][0];
    assert_eq!(node["type"], json!("kn.record-form"));
    assert_eq!(node["props"]["collection"], json!("users"));
    assert_eq!(
        node["props"]["fieldControls"],
        json!({"userType": {"value": "PORTAL"}, "profileId": {"filter": {"name": "Portal User"}}})
    );

    let routes = core_records("records/ui-routes.json");
    let route = |name: &str| routes.iter().find(|r| r["name"] == name).unwrap().clone();
    let portal = route("core.users.new-portal");
    assert_eq!(
        (&portal["target"]["kind"], &portal["target"]["ref"]),
        (&json!("view"), &json!("core.users.new-portal"))
    );
    assert_eq!(portal["permissions"], route("core.users.new")["permissions"]);

    let detail = view("core.users.detail");
    assert!(
        detail["definition"]["nodes"][0]["props"]["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("core.users.invite")),
        "{detail}"
    );
}

/// Kn-dev spec p5/10 C15: the portal's seeded rows: `core.portal` redirects to `core.portal.home`,
/// which shows the portal view `core.portal.home` (its heading the app message
/// `core.portal.home.heading`) in the app chrome; neither names a permission.
#[test]
fn the_portal_home_is_seeded() {
    let routes = core_records("records/ui-routes.json");
    let route = |name: &str| routes.iter().find(|r| r["name"] == name).unwrap().clone();
    let root = route("core.portal");
    assert_eq!(
        (&root["path"], &root["area"], &root["chrome"], &root["target"]),
        (
            &json!("/portal"),
            &json!("portal"),
            &json!("none"),
            &json!({"kind": "redirect", "ref": "core.portal.home"})
        )
    );
    let home = route("core.portal.home");
    assert_eq!(
        (&home["path"], &home["area"], &home["chrome"], &home["target"]),
        (
            &json!("/portal/home"),
            &json!("portal"),
            &json!("app"),
            &json!({"kind": "view", "ref": "core.portal.home"})
        )
    );
    for row in [&root, &home] {
        assert!(row.get("permissions").is_none(), "{row}");
    }
    let views = core_records("records/ui-views.json");
    let view = views.iter().find(|v| v["name"] == "core.portal.home").unwrap();
    assert_eq!(view["area"], json!("portal"));
    assert!(view["definition"].to_string().contains("\"core.portal.home.heading\""));
    let app: Map<String, Value> =
        serde_json::from_str(include_str!("../../../../metadata/ui-messages.app.en.json")).unwrap();
    assert_eq!(app.get("core.portal.home.heading"), Some(&json!("Welcome")));
}

// Kn-dev spec p8/04 → Test map R7, R8, R11: every system collection states its agent path.

/// `collections/<name>.json` of core's package with its `agent` member replaced (`None` drops it).
fn with_agent(name: &str, agent: Option<Value>) -> Result<Package, Vec<String>> {
    let path = format!("collections/{name}.json");
    let (_, text) = CORE_FILES.iter().find(|(p, _)| *p == path).unwrap();
    let mut value: Value = serde_json::from_str(text).unwrap();
    match agent {
        Some(agent) => value["agent"] = agent,
        None => {
            value.as_object_mut().unwrap().remove("agent");
        }
    }
    let text = value.to_string();
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .map(|(p, t)| if *p == path { (*p, text.as_str()) } else { (*p, *t) })
        .collect();
    Package::parse_system(&files, &crate::kernel::collections(), "0.0.0")
}

fn refused(result: Result<Package, Vec<String>>, needle: &str) {
    let problems = result.expect_err("the package is refused");
    assert!(problems.iter().any(|p| p.contains(needle)), "{needle} in {problems:?}");
}

/// R7: core's system package refuses a collection without `agent`; every kernel and file
/// collection has one; a module package (plain [`Package::parse`]) is not checked.
#[test]
fn system_collection_needs_agent() {
    refused(
        with_agent("flows", None),
        "collection flows: a system collection needs `agent`",
    );
    let package = core().unwrap();
    for spec in crate::kernel::collections().iter().chain(&package.collections) {
        assert!(spec.agent.is_some(), "{} carries agent", spec.name);
        assert_eq!(agent_problems(spec), Vec::<String>::new(), "{}", spec.name);
    }
    let mut kernel = crate::kernel::collections();
    kernel[0].agent = None;
    let problems = Package::parse_system(CORE_FILES, &kernel, "0.0.0").unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("collection tenants: a system collection needs `agent`")),
        "{problems:?}"
    );
    let module = Package::parse(
        &[
            ("package.json", r#"{"formatVersion": 1, "id": "kn-widgets"}"#),
            (
                "collections/widgets.json",
                r#"{"name": "widgets", "displayName": "Widgets", "table": "widget", "fields": [{"name": "name", "type": "STRING"}]}"#,
            ),
        ],
        &[],
        "0.0.0",
    );
    assert!(module.is_ok(), "{module:?}");
}

/// R7: `reason` is required when `read` is false or `write` is `never`, and is one of R4's.
#[test]
fn agent_reason_required() {
    refused(
        with_agent("flows", Some(json!({"read": true, "write": "never"}))),
        "agent needs a reason",
    );
    refused(
        with_agent("flows", Some(json!({"read": false, "write": "plan"}))),
        "agent needs a reason",
    );
    refused(
        with_agent(
            "flows",
            Some(json!({"read": true, "write": "never", "reason": "too-hard"})),
        ),
        "collections/flows.json",
    );
    refused(
        with_agent("flows", Some(json!({"read": true, "write": "sometimes"}))),
        "collections/flows.json",
    );
    refused(
        with_agent("flows", Some(json!({"read": true, "write": "direct", "why": "x"}))),
        "collections/flows.json",
    );
    with_agent(
        "flows",
        Some(json!({"read": false, "write": "never", "reason": "secret"})),
    )
    .unwrap();
    with_agent("flows", Some(json!({"read": true, "write": "direct"}))).unwrap();
}

/// R8: a `readOnly` collection is never `write: direct`; unless it is `never` for
/// `module-principal` or `public`, its `detail` names who writes it.
#[test]
fn read_only_collection_never_writes() {
    refused(
        with_agent(
            "audit-events",
            Some(json!({"read": true, "write": "direct", "detail": "x"})),
        ),
        "a readOnly collection is never agent write direct",
    );
    refused(
        with_agent(
            "audit-events",
            Some(json!({"read": true, "write": "never", "reason": "platform"})),
        ),
        "names who writes it",
    );
    refused(
        with_agent("tenant-modules", Some(json!({"read": true, "write": "plan"}))),
        "names who writes it",
    );
    with_agent(
        "audit-events",
        Some(json!({"read": true, "write": "never", "reason": "module-principal"})),
    )
    .unwrap();
    let package = core().unwrap();
    for spec in crate::kernel::collections().iter().chain(&package.collections) {
        if spec.read_only {
            assert_ne!(
                spec.agent.as_ref().unwrap().write,
                crate::AgentWrite::Direct,
                "{}",
                spec.name
            );
        }
    }
}

/// R11 (decision D-A): no collection of a security area (kn-protocol
/// `schemas/agent/security-areas.json`) is `write: direct`.
#[test]
fn security_area_write_is_plan() {
    let areas: Value =
        serde_json::from_str(&std::fs::read_to_string(repo_root().join("schemas/agent/security-areas.json")).unwrap())
            .unwrap();
    let package = core().unwrap();
    let kernel = crate::kernel::collections();
    let all: Vec<&CollectionSpec> = kernel.iter().chain(&package.collections).collect();
    let mut named = 0;
    for area in areas["areas"].as_array().unwrap() {
        for name in area["collections"].as_array().unwrap() {
            let name = name.as_str().unwrap();
            let spec = all
                .iter()
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("{name} is a system collection"));
            let write = spec.agent.as_ref().unwrap().write;
            assert_ne!(
                write,
                crate::AgentWrite::Direct,
                "{name} in {} is plan or never",
                area["name"]
            );
            named += 1;
        }
    }
    assert!(named > 10, "the areas name their collections");
}

/// R9's input: kn-protocol `generated/system-collection-agents.json`, every system collection
/// with its agent tag, which `scripts/agent-surface.mjs` reads.
#[test]
fn system_collection_agents_are_generated() {
    let package = core().unwrap();
    let kernel = crate::kernel::collections();
    let mut rows: Vec<Value> = kernel
        .iter()
        .map(|s| (s, "kernel".to_owned()))
        .chain(
            package
                .collections
                .iter()
                .map(|s| (s, format!("collections/{}.json", s.name))),
        )
        .map(|(spec, source)| {
            json!({
                "name": spec.name,
                "kind": spec.kind,
                "readOnly": spec.read_only,
                "readPermission": spec.read_permission,
                "source": source,
                "agent": spec.agent,
            })
        })
        .collect();
    rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let document = json!({
        "description": "Every system collection of core's package and kernel with its agent tag (kn-dev spec p8/04 R7) and its `readPermission` (an any-of list; null is no permission beyond `API_ACCESS`; kn-dev spec p8/06 R2). Generated by core-model's test `package::tests::system_collection_agents_are_generated` (KN_UPDATE_DOCS=1 cargo nextest run -p core-model); do not edit.",
        "collections": rows,
    });
    let mut text = serde_json::to_string_pretty(&schema::sorted(document)).unwrap();
    text.push('\n');
    check_generated("../kn-protocol/generated/system-collection-agents.json", &text);

    // Kn-dev spec p9/04 R8: every system collection with its `treeScope` (p9/03 R13), as the
    // registry resolves it, which `scripts/tree-parity.mjs` reads: a `reach` records operation
    // reaches a collection only when its scope is not `root`.
    let registry = with_core(&[]).unwrap();
    let mut trees: Vec<Value> = kernel
        .iter()
        .chain(&package.collections)
        .map(|spec| {
            let tree = registry
                .get(&spec.name)
                .unwrap_or_else(|| panic!("{} is resolved", spec.name))
                .tree;
            json!({
                "name": spec.name,
                "treeScope": tree.scope.as_str(),
                "treeReads": tree.served_reads(),
            })
        })
        .collect();
    trees.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let document = json!({
        "description": "Every system collection of core's package and kernel with its org-tree scope (kn-dev spec p9/03 R13; p9/04 R8): `root` is reached only by a root binding, whatever the operation's x-kn-tree. Generated by core-model's test `package::tests::system_collection_agents_are_generated` (KN_UPDATE_DOCS=1 cargo nextest run -p core-model); do not edit.",
        "collections": trees,
    });
    let mut text = serde_json::to_string_pretty(&schema::sorted(document)).unwrap();
    text.push('\n');
    check_generated("../kn-protocol/generated/system-collection-trees.json", &text);
}

/// The system collections of core's package, one by one.
mod system_collections {
    use super::*;

    /// Kn-dev spec p8/09 R1: `metrics` is a config type of core's package (not a kernel
    /// collection), keyed by an immutable `name`, read with `VIEW_SETUP`, written with
    /// `CUSTOMIZE_APPLICATION`, and written by an agent through the config tools.
    #[test]
    fn metrics_has_agent_and_kind() {
        let package = crate::package::core().unwrap();
        let metrics = package
            .collections
            .iter()
            .find(|c| c.name == "metrics")
            .expect("core's package holds metrics");
        assert!(crate::kernel::collections().iter().all(|k| k.name != "metrics"));
        assert_eq!(metrics.kind, crate::spec::Kind::Config);
        assert_eq!(metrics.tenancy, crate::spec::Tenancy::Tenant);
        assert_eq!(metrics.table, "metric");
        assert_eq!(metrics.natural_key, Some(vec!["name".to_owned()]));
        assert_eq!(metrics.immutable_fields, vec!["name".to_owned()]);
        assert_eq!(metrics.display_field.as_deref(), Some("displayName"));
        assert_eq!(metrics.read_permission, Some(vec!["VIEW_SETUP".to_owned()]));
        assert_eq!(metrics.write_permission, Some(vec!["CUSTOMIZE_APPLICATION".to_owned()]));
        let agent = metrics.agent.as_ref().expect("metrics carries agent");
        assert!(agent.read);
        assert_eq!(agent.write, crate::spec::AgentWrite::Direct);
        assert_eq!(agent_problems(metrics), Vec::<String>::new());
        let names: Vec<&str> = metrics.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "name",
                "displayName",
                "description",
                "synonyms",
                "collection",
                "measure",
                "filter",
                "timeField",
                "dimensions",
                "format",
                "goodDirection",
                "defaultRange",
                "active",
            ]
        );
    }
}

/// Kn-dev spec p9/01 C10: no collection is `write: direct` for agents when its `writePermission`
/// holds only permissions no delegation grants: a delegated write is the meet of the caller and
/// the delegation profile, so it could never pass (the tier is `plan`, run in the approver's own
/// session).
#[test]
fn agent_tiers_match_the_write_permission() {
    let package = core().unwrap();
    let refused = crate::registry::not_delegation_grantable(&package);
    let kernel = crate::kernel::collections();
    let mut unreachable = Vec::new();
    for spec in kernel.iter().chain(&package.collections) {
        let Some(permissions) = spec.write_permission.as_ref().filter(|p| !p.is_empty()) else {
            continue;
        };
        let direct = spec
            .agent
            .as_ref()
            .is_some_and(|a| a.write == crate::AgentWrite::Direct);
        if direct && permissions.iter().all(|p| refused.contains(p)) {
            unreachable.push(spec.name.clone());
        }
    }
    assert_eq!(unreachable, Vec::<String>::new(), "direct tiers no delegation can use");
    for name in ["org-nodes", "org-node-types"] {
        let spec = package.collections.iter().find(|s| s.name == name).unwrap();
        assert_eq!(spec.agent.as_ref().unwrap().write, crate::AgentWrite::Plan, "{name}");
    }
    // Kn-dev spec p6/09 C4: `BULK_RECORD_JOBS` is not delegable, so `bulk-jobs` is `never`,
    // `refused`, as its create and results routes are (spec p8/04).
    let jobs = package.collections.iter().find(|s| s.name == "bulk-jobs").unwrap();
    let agent = jobs.agent.as_ref().unwrap();
    assert_eq!(agent.write, crate::AgentWrite::Never);
    assert_eq!(agent.reason, Some(crate::AgentReason::Refused));
}

/// The component nodes of a view definition, depth first, slots included.
fn view_components(definition: &Value) -> Vec<&Value> {
    fn walk<'a>(nodes: &'a Value, out: &mut Vec<&'a Value>) {
        for node in nodes.as_array().into_iter().flatten() {
            out.push(node);
            for slot in node["slots"].as_object().into_iter().flat_map(|s| s.values()) {
                walk(slot, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&definition["nodes"], &mut out);
    out
}

/// Kn-dev spec p9/13 R6, R9, R13, R15: the console is seeded data. The tree `core.org-tree` starts
/// at the caller's binding node (`top`) and recurses on `parent` (`nodes`); the nodes page is one
/// `kn.tree` of it; the node page a `kn.record-detail` with the health badge and the Usage, Below
/// and People tabs; the edit and assignment pages `kn.record-form`s. Each is a published `setup`
/// view of its route's name. The People list never asks for `include=profile` (R13); the
/// validator's admission of every seeded view is `core_views::tests::seeded_and_packaged_views_pass`.
#[test]
fn console_views_admit() {
    let hierarchies = core_records("records/ui-hierarchies.json");
    let tree = hierarchies.iter().find(|h| h["name"] == "core.org-tree").unwrap();
    let shared = json!({"label": "name", "badge": "nodeType", "status": "status", "open": "core.org.nodes.detail"});
    let levels = tree["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 2);
    let (top, nodes) = (&levels[0], &levels[1]);
    for (level, key) in [(top, "top"), (nodes, "nodes")] {
        assert_eq!(
            (&level["key"], &level["collection"]),
            (&json!(key), &json!("org-nodes"))
        );
        for (member, value) in shared.as_object().unwrap() {
            assert_eq!(&level[member], value, "{key}.{member}");
        }
    }
    assert_eq!(
        top["filter"],
        json!([{"field": "id", "op": "eq", "value": {"$user": "orgNode"}}])
    );
    assert!(top.get("parent").is_none() && top.get("recursive").is_none());
    assert_eq!(nodes["parent"], json!({"level": "top", "field": "parent"}));
    assert_eq!(nodes["recursive"], json!("parent"));
    assert_eq!(nodes["searchFields"], json!(["name", "externalKey"]));
    assert!(nodes.get("filter").is_none());

    let views = core_records("records/ui-views.json");
    let routes = core_records("records/ui-routes.json");
    let view = |name: &str| -> Vec<&Value> {
        let view = views
            .iter()
            .find(|v| v["name"] == name)
            .unwrap_or_else(|| panic!("{name} is seeded"));
        assert_eq!(
            (&view["area"], &view["active"], &view["published"]),
            (&json!("setup"), &json!(true), &json!(true)),
            "{name}"
        );
        let route = routes.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(route["target"]["ref"], json!(name));
        view_components(&view["definition"])
    };
    let of_type = |nodes: &[&Value], kind: &str| -> Vec<Value> {
        nodes
            .iter()
            .filter(|n| n["type"] == kind)
            .map(|n| n["props"].clone())
            .collect()
    };

    let tree_page = view("core.org.nodes");
    assert_eq!(tree_page.len(), 1);
    let props = &of_type(&tree_page, "kn.tree")[0];
    assert_eq!(props["hierarchy"], json!("core.org-tree"));
    assert_eq!(
        (&props["breadcrumbs"], &props["reparent"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(props["persistKey"], json!("core.org-tree"));
    let presets: Vec<(&Value, &Value)> = props["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (&p["level"], &p["statuses"]))
        .collect();
    assert_eq!(
        presets,
        [
            (&json!("nodes"), &json!(["ACTIVE"])),
            (&json!("nodes"), &json!(["SUSPENDED"]))
        ]
    );

    let node_page = view("core.org.nodes.detail");
    let detail = &of_type(&node_page, "kn.record-detail")[0];
    assert_eq!(
        (&detail["collection"], &detail["id"]),
        (&json!("org-nodes"), &json!({"$route": "id"}))
    );
    assert_eq!(detail["routes"]["edit"], json!("core.org.nodes.edit"));
    let fields: Vec<Value> = of_type(&node_page, "kn.record-field")
        .into_iter()
        .map(|p| p["field"].clone())
        .collect();
    assert_eq!(
        fields,
        json!([
            "name",
            "nodeType",
            "status",
            "externalKey",
            "parent",
            "description",
            "entitlementOverrides"
        ])
        .as_array()
        .unwrap()
        .clone()
    );
    let usage = of_type(&node_page, "kn.org-node-usage");
    let modes: Vec<(&Value, &Value)> = usage.iter().map(|p| (&p["mode"], &p["compact"])).collect();
    assert_eq!(
        modes,
        [
            (&json!("node"), &json!(true)),
            (&json!("node"), &Value::Null),
            (&json!("children"), &Value::Null)
        ]
    );
    assert!(usage.iter().all(|p| p["node"] == json!({"$route": "id"})));
    assert_eq!(usage[2]["meters"], json!(["seats", "quota:*"]));
    assert_eq!(usage[2]["open"], json!("core.org.nodes.detail"));
    let detail_node = node_page.iter().find(|n| n["type"] == "kn.record-detail").unwrap();
    let tabs: Vec<&Value> = detail_node["slots"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["props"]["title"])
        .collect();
    assert_eq!(
        tabs,
        [&json!("Usage"), &json!("Below"), &json!("People"), &json!("Add below")]
    );
    // R9, R16: Add below places the provision block under this node. Its gate is the route's
    // MANAGE_ORG_TREE (every caller of the page holds it), and the block reads nothing without it.
    let provision = of_type(&node_page, "core.org-node-provision");
    assert_eq!(provision.len(), 1);
    assert_eq!(provision[0]["parent"], json!({"$route": "id"}));
    assert_eq!(provision[0]["nodeRoute"], json!("core.org.nodes.detail"));
    let route = core_records("records/ui-routes.json")
        .into_iter()
        .find(|r| r["name"] == "core.org.nodes.detail")
        .unwrap();
    assert_eq!(route["permissions"], json!(["MANAGE_ORG_TREE"]));
    let people = of_type(&node_page, "kn.record-list");
    assert_eq!(people.len(), 1);
    let people = &people[0];
    assert_eq!(people["collection"], json!("org-assignments"));
    assert_eq!(
        people["fixedFilters"],
        json!([{"field": "orgNode", "op": "eq", "value": {"$route": "id"}}])
    );
    let columns: Vec<&Value> = people["columnLayout"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["field"])
        .collect();
    assert_eq!(
        columns,
        [
            &json!("user"),
            &json!("profile"),
            &json!("status"),
            &json!("lastUsedAt")
        ]
    );
    assert_eq!(people["routes"]["new"], json!("core.org.assignments.new"));
    assert!(!people.to_string().contains("include"), "no include=profile (R13)");

    for (name, id, node_value) in [
        ("core.org.nodes.edit", true, None),
        ("core.org.assignments.new", false, Some(json!({"$route": "orgNode"}))),
        ("core.org.assignments.edit", true, None),
    ] {
        let page = view(name);
        let form = &of_type(&page, "kn.record-form")[0];
        assert_eq!(form.get("id").is_some(), id, "{name}");
        if name.starts_with("core.org.assignments.") {
            assert_eq!(form["collection"], json!("org-assignments"), "{name}");
            let controls = &form["fieldControls"];
            assert_eq!(
                controls["profile"]["choicesFrom"],
                json!("/api/assignable-profiles"),
                "{name}"
            );
            assert_eq!(controls["orgNode"].get("value").cloned(), node_value, "{name}");
        } else {
            assert_eq!(form["collection"], json!("org-nodes"));
        }
    }
}

/// Kn-dev spec p9/07 R34: the People pages are seeded data. The directory offers an invitation
/// (an action button to `core.org.people.invite`, whose view places `core.org-node-invite`, the
/// block over 07 R20's `POST /api/org-node-invitations`); a person's page keeps its account actions
/// and lists their assignments through 07's literal `GET /api/org-assignments` (`user eq` the
/// route's id), which answers only the rows in the caller's reach (R14), with edit, delete and New
/// through the assignment forms of p9/13 R15, the person prefilled from the route.
#[test]
fn people_views_invite_and_list_assignments() {
    let views = core_records("records/ui-views.json");
    let view = |name: &str| -> Vec<&Value> {
        let view = views
            .iter()
            .find(|v| v["name"] == name)
            .unwrap_or_else(|| panic!("{name} is seeded"));
        assert_eq!(
            (&view["area"], &view["active"], &view["published"]),
            (&json!("setup"), &json!(true), &json!(true)),
            "{name}"
        );
        view_components(&view["definition"])
    };
    let of_type = |nodes: &[&Value], kind: &str| -> Vec<Value> {
        nodes
            .iter()
            .filter(|n| n["type"] == kind)
            .map(|n| n["props"].clone())
            .collect()
    };

    let list = view("core.org.people");
    let buttons = of_type(&list, "kn.action-button");
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0]["route"], json!("core.org.people.invite"));
    let directory = &of_type(&list, "kn.record-list")[0];
    assert_eq!(directory["collection"], json!("users"));
    assert_eq!(directory["routes"]["detail"], json!("core.org.people.detail"));

    let invite = view("core.org.people.invite");
    let block = &of_type(&invite, "core.org-node-invite")[0];
    assert_eq!(block["personRoute"], json!("core.org.people.detail"));

    let person = view("core.org.people.detail");
    let detail = &of_type(&person, "kn.record-detail")[0];
    assert_eq!(
        (&detail["collection"], &detail["id"]),
        (&json!("users"), &json!({"$route": "id"}))
    );
    assert!(
        detail["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("core.users.invite")),
        "the account actions stay"
    );
    let lists = of_type(&person, "kn.record-list");
    assert_eq!(lists.len(), 1);
    let assignments = &lists[0];
    assert_eq!(assignments["collection"], json!("org-assignments"));
    assert_eq!(
        assignments["fixedFilters"],
        json!([{"field": "user", "op": "eq", "value": {"$route": "id"}}])
    );
    let columns: Vec<&Value> = assignments["columnLayout"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["field"])
        .collect();
    assert_eq!(
        columns,
        [
            &json!("orgNode"),
            &json!("profile"),
            &json!("status"),
            &json!("lastUsedAt")
        ]
    );
    assert_eq!(
        assignments["routes"],
        json!({
            "list": "core.org.people",
            "detail": "core.org.assignments.edit",
            "new": "core.org.people.assignments.new",
            "edit": "core.org.assignments.edit"
        })
    );
    assert_eq!(assignments["rowActions"], json!(["edit", "delete"]));
    assert!(
        !assignments.to_string().contains("include"),
        "no include=profile (p9/13 R13)"
    );

    let form = &of_type(&view("core.org.assignments.new"), "kn.record-form")[0];
    let controls = &form["fieldControls"];
    assert_eq!(controls["user"]["value"], json!({"$route": "user"}));
    assert_eq!(controls["orgNode"]["value"], json!({"$route": "orgNode"}));
}
