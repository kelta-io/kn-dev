//! The kernel against today's API definitions (R23, C31, C32), through the golden dump.

#![allow(clippy::unwrap_used)]

use serde_json::{Map, Value, json};

use crate::registry::{Collection, DEFAULT_REGEX_BACKTRACK_LIMIT, SystemCollectionRegistry};
use crate::testing::{reference, reference_shape};

fn registry() -> SystemCollectionRegistry {
    SystemCollectionRegistry::build(
        crate::package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap()
}

fn kernel(registry: &SystemCollectionRegistry, name: &str) -> Collection {
    registry.get(name).unwrap().clone()
}

fn field_mut<'a>(collection: &'a mut Value, name: &str) -> &'a mut Map<String, Value> {
    collection["fields"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == name)
        .unwrap()
        .as_object_mut()
        .unwrap()
}

fn drop_fields(collection: &mut Value, names: &[&str]) {
    collection["fields"]
        .as_array_mut()
        .unwrap()
        .retain(|f| !names.contains(&f["name"].as_str().unwrap()));
}

/// R23: the five existing kernel collections are today's API definitions, without table and
/// column names, with exactly the differences the spec lists.
#[test]
fn kernel_matches_reference() {
    let registry = registry();
    for name in ["tenants", "users", "profiles", "collections", "fields"] {
        let mut expected = reference(name);
        match name {
            // C31: dropped fields. C32: no enum or default for edition.
            "tenants" => {
                drop_fields(
                    &mut expected,
                    &["settings", "limits", "ipAllowlistEnabled", "ipAllowlistCidrs"],
                );
                let edition = field_mut(&mut expected, "edition");
                edition.insert("enumValues".into(), Value::Null);
                edition.insert("defaultValue".into(), Value::Null);
                // Next P2/06 tier codes, unlike the reference, allow64 characters.
                edition["validationRules"]["maxLength"] = json!(64);
                // Spec p1/06 X2: read-only (C2), slug immutable (C5).
                expected["readOnly"] = json!(true);
                expected["immutableFields"] = json!(["slug"]);
            }
            // C31, C32.
            "users" => {
                drop_fields(&mut expected, &["settings"]);
                for f in ["locale", "timezone"] {
                    field_mut(&mut expected, f).insert("defaultValue".into(), Value::Null);
                }
                // Spec p1/06 X2: email unique with a pattern (C13), username pattern (C14), login
                // fields system-maintained (C15).
                let actual = reference_shape(&kernel(&registry, "users"));
                let rules = |name: &str| {
                    actual["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|f| f["name"] == name)
                        .unwrap()["validationRules"]
                        .clone()
                };
                let (email_rules, username_rules) = (rules("email"), rules("username"));
                assert_eq!(email_rules["pattern"], json!(crate::kernel::EMAIL_PATTERN));
                assert_eq!(username_rules["pattern"], json!(crate::kernel::USERNAME_PATTERN));
                let email = field_mut(&mut expected, "email");
                email.insert("unique".into(), json!(true));
                email.insert("validationRules".into(), email_rules);
                field_mut(&mut expected, "username").insert("validationRules".into(), username_rules);
                for f in ["lastLoginAt", "loginCount", "mfaEnabled"] {
                    field_mut(&mut expected, f).insert("systemMaintained".into(), json!(true));
                }
                // Kn-dev spec p4/02 C14, C16: a `SERVICE` row has no email (the `service-users`
                // hook requires it on every other), `SERVICE` is a stored kind, and `retiredAt`
                // is new.
                let users = reference_shape(&kernel(&registry, "users"));
                let added = |name: &str| {
                    users["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|f| f["name"] == name)
                        .unwrap()
                        .clone()
                };
                for name in ["email", "userType"] {
                    let field = added(name);
                    let into = field_mut(&mut expected, name);
                    for key in ["nullable", "enumValues", "description"] {
                        into.insert(key.into(), field[key].clone());
                    }
                }
                expected["fields"].as_array_mut().unwrap().push(added("retiredAt"));
                // Kn-dev spec p5/03 C9: the verification is new.
                expected["fields"]
                    .as_array_mut()
                    .unwrap()
                    .push(added("emailVerifiedAt"));
                // Kn-dev spec p5/11: a self-signup's pending end is new.
                expected["fields"]
                    .as_array_mut()
                    .unwrap()
                    .push(added("signupPendingUntil"));
            }
            // Spec p2/04: editable (it lifts spec p1/06 C25's read-only), names unique in a
            // tenant (R1), `isSystem` set only by packages (C15).
            "profiles" => {
                expected["readOnly"] = json!(false);
                field_mut(&mut expected, "name").insert("unique".into(), json!(true));
                field_mut(&mut expected, "isSystem").insert("systemMaintained".into(), json!(true));
                // Kn-dev spec p4/02 C15: the service profile's flag is new; kn-dev spec p5/01
                // C6: so is the delegation profile's, kn-dev spec p5/14 C5 its user collections
                // and kn-dev spec p5/16 C6 its direct actions.
                let profiles = reference_shape(&kernel(&registry, "profiles"));
                for name in [
                    "servicePrincipal",
                    "delegation",
                    "delegatedUserCollections",
                    "delegatedDirectActions",
                    // Kn-dev spec p8/06 R3.
                    "delegatedReadOnlySystem",
                    // Kn-dev spec p9/07 R5: the node admin's ceiling.
                    "assignableProfiles",
                    // Kn-dev spec p10/19: whether the audit log records touches.
                    "touchMode",
                ] {
                    let flag = profiles["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|f| f["name"] == name)
                        .unwrap()
                        .clone();
                    expected["fields"].as_array_mut().unwrap().push(flag);
                }
            }
            // C23: system-maintained here. Spec p1/08 (spec p1/07 C19): `path` and
            // `currentVersion` are platform-set, so a revert leaves them out.
            "collections" => {
                for f in ["systemCollection", "path", "currentVersion"] {
                    field_mut(&mut expected, f).insert("systemMaintained".into(), json!(true));
                }
                // Spec p2/05 C10: composite unique constraints are an attribute (after captureGeo).
                let added = reference_shape(&kernel(&registry, "collections"));
                expected["immutableFields"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("idPrefix"));
                let prefix = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|field| field["name"] == "idPrefix")
                    .unwrap()
                    .clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let after_name = fields.iter().position(|field| field["name"] == "name").unwrap() + 1;
                fields.insert(after_name, prefix);
                let field = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "uniqueConstraints")
                    .unwrap()
                    .clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let at = fields.iter().position(|f| f["name"] == "captureGeo").unwrap() + 1;
                fields.insert(at, field);
                // Kn-dev spec p2/48: range keys follow the unique constraints.
                let range = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "rangeKeys")
                    .unwrap()
                    .clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let at = fields.iter().position(|f| f["name"] == "uniqueConstraints").unwrap() + 1;
                fields.insert(at, range);
                // Kn-dev spec p10/04 R1: the ledger attribute follows the range keys.
                let ledger = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "ledger")
                    .unwrap()
                    .clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let at = fields.iter().position(|f| f["name"] == "rangeKeys").unwrap() + 1;
                fields.insert(at, ledger);
                // Kn-dev spec p10/08 R13: `erasureDeleteAllowed` follows the ledger.
                let erasure = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "erasureDeleteAllowed")
                    .unwrap()
                    .clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let at = fields.iter().position(|f| f["name"] == "ledger").unwrap() + 1;
                fields.insert(at, erasure);
                // Kn-dev spec p8/23 R1, R8: related lists and key fields follow `erasureDeleteAllowed`.
                for name in ["composer", "keyFields", "relatedLists"] {
                    let added_field = added["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|x| x["name"] == name)
                        .unwrap()
                        .clone();
                    let fields = expected["fields"].as_array_mut().unwrap();
                    let at = fields.iter().position(|f| f["name"] == "erasureDeleteAllowed").unwrap() + 1;
                    fields.insert(at, added_field);
                }
                // Spec p2/30: `trackHistory` says what it now does.
                let fields = added["fields"].as_array().unwrap();
                let track = fields.iter().find(|x| x["name"] == "trackHistory").unwrap();
                field_mut(&mut expected, "trackHistory").insert("description".into(), track["description"].clone());
                // Spec p3/06 C12: `flowAccess` is an access attribute (after `ownerScopeReads`).
                let flow = fields.iter().find(|x| x["name"] == "flowAccess").unwrap().clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let at = fields.iter().position(|f| f["name"] == "ownerScopeReads").unwrap() + 1;
                fields.insert(at, flow);
                // Kn-dev spec p4/12 C32: `writableBy` is an access attribute (after `ownerScopeReads`).
                let writable = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "writableBy")
                    .unwrap()
                    .clone();
                expected["fields"].as_array_mut().unwrap().insert(at, writable);
                // Spec p2/25 §7, C18: `ownerScope` is the exact enum.
                field_mut(&mut expected, "ownerScope").insert("enumValues".into(), json!(["NONE", "PORTAL", "ALL"]));
                // Kn-dev spec p8/14 R10: a collection's `icon` (after `description`).
                let icon = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "icon")
                    .unwrap()
                    .clone();
                let fields = expected["fields"].as_array_mut().unwrap();
                let at = fields.iter().position(|f| f["name"] == "description").unwrap() + 1;
                fields.insert(at, icon);
                // Kn-dev spec p10/15 R27, R28: `deprecated` follows `icon`.
                let deprecated = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "deprecated")
                    .unwrap()
                    .clone();
                expected["fields"].as_array_mut().unwrap().insert(at + 1, deprecated);
                let at = at + 1;
                // Kn-dev spec p8/27 R10: `inNewMenu` follows `deprecated`, the tree settings follow it.
                let in_new_menu = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "inNewMenu")
                    .unwrap()
                    .clone();
                expected["fields"].as_array_mut().unwrap().insert(at + 1, in_new_menu);
                let at = at + 1;
                // Kn-dev spec p9/03 R13, R14: the tree settings (after `deprecated`).
                for (offset, name) in ["treeScope", "treeReads"].into_iter().enumerate() {
                    let tree = added["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|x| x["name"] == name)
                        .unwrap()
                        .clone();
                    expected["fields"].as_array_mut().unwrap().insert(at + 1 + offset, tree);
                }
            }
            // Spec p1/07 Q6: `immutable` and `columnName` are new kernel fields.
            "fields" => {
                let fields = expected["fields"].as_array_mut().unwrap();
                let added = reference_shape(&kernel(&registry, "fields"));
                for f in ["immutable", "columnName", "encrypted", "classification"] {
                    let field = added["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|x| x["name"] == f)
                        .unwrap();
                    fields.push(field.clone());
                }
                // Kn-dev spec p10/08 R1, R4: the erasure attributes follow `classification`.
                for (offset, name) in [(1, "erasureAction"), (2, "erasureReplacement")] {
                    let added_field = added["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|field| field["name"] == name)
                        .unwrap()
                        .clone();
                    let at = fields
                        .iter()
                        .position(|field| field["name"] == "classification")
                        .unwrap();
                    fields.insert(at + offset, added_field);
                }
                // Spec p2/15 adds the field-owned picklist source next to the other constraints.
                let picklist = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|field| field["name"] == "picklist")
                    .unwrap()
                    .clone();
                let at = fields.iter().position(|field| field["name"] == "active").unwrap() + 1;
                fields.insert(at, picklist);
                // Spec p2/16 adds closed formula source metadata beside picklist options.
                let formula = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|field| field["name"] == "formula")
                    .unwrap()
                    .clone();
                fields.insert(at + 1, formula);
                // Spec p2/27 adds the closed rollup and auto-number attributes after it, and drops
                // the sequence name; kn-dev spec p8/16 puts `derive` between them, and kn-dev spec
                // p8/14 `display` after it.
                for (offset, name) in [
                    (2, "rollup"),
                    (3, "derive"),
                    (4, "money"),
                    (5, "display"),
                    (6, "autoNumber"),
                ] {
                    let field = added["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|field| field["name"] == name)
                        .unwrap()
                        .clone();
                    fields.insert(at + offset, field);
                }
                fields.retain(|field| field["name"] != "autoNumberSequenceName");
                // Spec p2/03: `inverseName` names a reference's to-many relationship on its
                // target (after `relationshipName`).
                let inverse = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "inverseName")
                    .unwrap()
                    .clone();
                let at = fields.iter().position(|f| f["name"] == "relationshipName").unwrap() + 1;
                fields.insert(at, inverse);
                // Kn-dev spec p8/13: `applicableWhen` follows `required`.
                let applicable = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "applicableWhen")
                    .unwrap()
                    .clone();
                let at = fields.iter().position(|f| f["name"] == "required").unwrap() + 1;
                fields.insert(at, applicable);
                // Kn-dev spec p10/15 R27, R28: `deprecated` follows `trackHistory`.
                let deprecated = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "deprecated")
                    .unwrap()
                    .clone();
                let at = fields.iter().position(|f| f["name"] == "trackHistory").unwrap() + 1;
                fields.insert(at, deprecated);
                // Kn-dev spec p2/42 C4: `hierarchical` follows `referenceCollectionId`.
                let hierarchical = added["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == "hierarchical")
                    .unwrap()
                    .clone();
                let at = fields
                    .iter()
                    .position(|f| f["name"] == "referenceCollectionId")
                    .unwrap()
                    + 1;
                fields.insert(at, hierarchical);
                // Spec p2/40: JSON:API forbids an attribute named `type`; the field is
                // `fieldType` (column `type`).
                for field in fields.iter_mut().filter(|x| x["name"] == json!("type")) {
                    field["name"] = json!("fieldType");
                }
                let immutable = expected["immutableFields"].as_array_mut().unwrap();
                immutable.push(json!("columnName"));
                for name in immutable.iter_mut().filter(|n| **n == json!("type")) {
                    *name = json!("fieldType");
                }
                // Spec p2/08: `fieldType` references its `field-types` entry by key.
                field_mut(&mut expected, "fieldType").insert(
                    "reference".into(),
                    json!({"cascadeDelete": false, "relationshipName": null, "relationshipType": null,
                           "targetCollection": "field-types", "targetField": "id"}),
                );
            }
            _ => {}
        }
        // The platform writes the audit fields, so no form offers them.
        for field in crate::spec::AUDIT_FIELDS {
            field_mut(&mut expected, field).insert("systemMaintained".into(), json!(true));
        }
        let actual = reference_shape(&kernel(&registry, name));
        assert!(
            actual == expected,
            "{name}\nkn:\n{}\nreference:\n{}",
            serde_json::to_string_pretty(&actual).unwrap(),
            serde_json::to_string_pretty(&expected).unwrap(),
        );
    }
}

/// C31: exactly the kept fields, besides `id` and the audit fields.
#[test]
fn kept_tenant_and_user_fields() {
    let registry = registry();
    let declared = |name: &str| -> Vec<String> {
        kernel(&registry, name)
            .fields
            .iter()
            .filter(|f| !f.audit)
            .map(|f| f.spec.name.clone())
            .collect()
    };
    assert_eq!(
        declared("tenants"),
        ["slug", "name", "edition", "status", "parentTenantId"]
    );
    assert_eq!(
        declared("users"),
        [
            "tenantId",
            "email",
            "userType",
            "username",
            "firstName",
            "lastName",
            "status",
            "locale",
            "timezone",
            "profileId",
            "managerId",
            "lastLoginAt",
            "loginCount",
            "mfaEnabled",
            // Kn-dev spec p4/02 C16.
            "retiredAt",
            // Kn-dev spec p5/03 C9.
            "emailVerifiedAt",
            // Kn-dev spec p5/11.
            "signupPendingUntil",
        ]
    );
}

/// C32: no value list and no default in code; slice p1/04 supplies both from data.
#[test]
fn no_enum_or_default_for_edition_locale_timezone() {
    let registry = registry();
    for (collection, field) in [("tenants", "edition"), ("users", "locale"), ("users", "timezone")] {
        let f = kernel(&registry, collection).field(field).unwrap().clone();
        assert_eq!(f.spec.enum_values, None, "{collection}.{field}");
        assert_eq!(f.spec.default, None, "{collection}.{field}");
    }
    let edition = kernel(&registry, "tenants").field("edition").unwrap().clone();
    assert!(edition.required);
    assert_eq!(edition.rules.max_length, Some(64));
}

/// A collection's seeded permission list.
type Seeded<'a> = Option<&'a [&'a str]>;

/// Spec p1/08 Q9: the kernel's `readPermission` and `writePermission` seeds, from today's
/// gateway gate (`COLLECTION_CHECKED_STATIC_ROUTES`) and spec p1/06 C19, R15.
#[test]
fn seeds_match_q9() {
    let customize = ["CUSTOMIZE_APPLICATION", "MODIFY_ALL_DATA"];
    let users_write = ["MANAGE_USERS", "MODIFY_ALL_DATA"];
    let users_read = ["VIEW_ALL_DATA", "MODIFY_ALL_DATA", "MANAGE_USERS"];
    let expected: [(&str, Seeded<'_>, Seeded<'_>); 6] = [
        ("tenants", None, None),
        ("users", Some(&users_read), Some(&users_write)),
        ("profiles", None, Some(&users_write)),
        ("collections", None, Some(&customize)),
        ("fields", None, Some(&customize)),
        ("field-types", None, Some(&customize)),
    ];
    let owned = |names: Option<&[&str]>| names.map(|n| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    for (name, read, write) in expected {
        let spec = crate::kernel::collections()
            .into_iter()
            .find(|c| c.name == name)
            .unwrap();
        assert_eq!(spec.read_permission, owned(read), "{name} readPermission");
        assert_eq!(spec.write_permission, owned(write), "{name} writePermission");
    }
    assert_eq!(
        crate::kernel::collections().len(),
        expected.len(),
        "every kernel collection is listed"
    );
}

/// P2.16's additive kernel fields retain explicit independent type/storage assertions.
#[test]
fn formula_metadata_has_closed_source_and_no_catalog_storage_requirement() {
    let registry = registry();
    let fields = registry.get("fields").unwrap();
    let formula = fields.field("formula").unwrap();
    assert_eq!(formula.storage(), core_catalogs::StorageType::Json);
    assert!(!formula.required);
    assert_eq!(
        formula.spec.schema.as_deref(),
        Some("https://schemas.kelta.io/kn-protocol/schemas/metadata/formula.v1.schema.json")
    );
    let types = registry.get("field-types").unwrap();
    let computed = types.field("computed").unwrap();
    assert_eq!(computed.storage(), core_catalogs::StorageType::Boolean);
    assert_eq!(computed.spec.default, Some(json!(false)));
    assert!(!types.field("storageType").unwrap().required);
}

/// Kn-dev spec p10/09 R9, R11: every system collection has a wire id prefix of three lowercase
/// letters, no two share one, and none is a prefix `kn-protocol/ids.yaml` reserves.
#[test]
fn system_prefixes_are_unique_and_complete() {
    let registry = registry();
    let mut seen = std::collections::BTreeMap::new();
    for collection in registry.collections() {
        let name = collection.name();
        let prefix = collection
            .spec
            .id_prefix
            .as_deref()
            .unwrap_or_else(|| panic!("system collection {name} has no idPrefix"));
        assert!(
            prefix.len() == 3 && prefix.bytes().all(|b| b.is_ascii_lowercase()),
            "{name}: {prefix}"
        );
        if let Some(other) = seen.insert(prefix.to_owned(), name.to_owned()) {
            panic!("{name} and {other} share the prefix {prefix}");
        }
    }
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../kn-protocol/ids.yaml")).unwrap();
    let mut register = std::collections::BTreeSet::new();
    for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        if let Some(rest) = line.split("prefix:").nth(1) {
            let prefix = rest.trim().trim_end_matches('}').trim().to_owned();
            assert!(register.insert(prefix.clone()), "ids.yaml repeats {prefix}");
            assert!(
                !seen.contains_key(&prefix),
                "ids.yaml prefix {prefix} is a collection's"
            );
        }
    }
    assert!(register.len() >= 10, "the register was read");
}
