//! A version's declared grants (manifest v2 `permissions`, spec p4/02 C15a) checked against the
//! tenant and bound by the consenting admin (kn-dev spec p4/03 C9), and their consent entries
//! (Annex B `consent.grants`).
//!
//! Every function here is pure: [`Catalog`] holds what the tenant has, read in the plan's or the
//! apply's transaction, and [`access::Inputs`] the caller's access model (spec p2/04), which
//! decides the same as the tenant's compiled Cedar bundle (spec p2/14's equivalence).

use std::collections::{BTreeMap, BTreeSet};

use core_authz::access::{self, Action, Visibility as Seen};
use serde_json::{Value, json};

use super::Finding;
use crate::principals::{API_ACCESS, FieldGrant, Grants, ObjectGrant, RecordAction, Visibility};

/// What a catalog entry says about granting it (C5, C9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionFacts {
    /// `setupGrade` (spec p2/41).
    pub setup_grade: bool,
    /// `dataActions`.
    pub data_actions: BTreeSet<String>,
    /// `platformOnly`.
    pub platform_only: bool,
    /// `serviceGrantable` (default `true`, spec p4/02).
    pub service_grantable: bool,
    /// `delegationGrantable` (default `true`, kn-dev spec p5/01 C2): may a module use it for a
    /// caller.
    pub delegation_grantable: bool,
}

/// What a collection the grants may name says (C9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionFacts {
    /// A system collection (the registry's).
    pub system: bool,
    /// Its field names.
    pub fields: BTreeSet<String>,
    /// `writePermission`.
    pub write_permission: Vec<String>,
    /// A system collection `writableBy: modules` (kn-dev spec p4/13 C2): the one kind a module's
    /// principal may write. Its writes are the consent's to give, never the admin's own.
    pub writable_by_modules: bool,
}

/// The tenant's catalog, collections and fields, with the package's own rows laid over them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    /// By permission name.
    pub permissions: BTreeMap<String, PermissionFacts>,
    /// By collection name.
    pub collections: BTreeMap<String, CollectionFacts>,
}

/// What this install owns (C8): permissions and collections it created or this plan creates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owned {
    /// Permission names.
    pub permissions: BTreeSet<String>,
    /// Collection names.
    pub collections: BTreeSet<String>,
}

/// The manifest's declared grants, in its order (`API_ACCESS` is never listed, spec p4/01).
pub fn declared(manifest: &Value) -> Grants {
    of_set(manifest.get("permissions"))
}

/// The manifest's delegated grants (`permissions.delegated`, kn-dev spec p5/01 C2), in its order;
/// empty without the member. `API_ACCESS` always holds on the delegation side and is never listed.
pub fn declared_delegated(manifest: &Value) -> Grants {
    of_set(manifest.get("permissions").and_then(|p| p.get("delegated")))
}

/// Whether the manifest has `permissions.delegated` (the `DELEGATED_UNUSED` warning, C2).
pub fn declares_delegated(manifest: &Value) -> bool {
    manifest
        .get("permissions")
        .and_then(|p| p.get("delegated"))
        .is_some_and(Value::is_object)
}

/// One grant set: `system`, `objects`, `fields`.
fn of_set(permissions: Option<&Value>) -> Grants {
    let list = |name: &str| {
        permissions
            .and_then(|p| p.get(name))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let text = |value: &Value, name: &str| value.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    let system = list("system")
        .iter()
        .filter_map(Value::as_str)
        .filter(|name| *name != API_ACCESS)
        .map(str::to_owned)
        .collect();
    let objects = list("objects")
        .iter()
        .map(|entry| ObjectGrant {
            collection: text(entry, "collection"),
            actions: entry
                .get("actions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(action_of)
                .collect(),
        })
        .collect();
    let fields = list("fields")
        .iter()
        .filter_map(|entry| {
            let visibility = match entry.get("visibility").and_then(Value::as_str) {
                Some("READ_ONLY") => Visibility::ReadOnly,
                Some("HIDDEN") => Visibility::Hidden,
                _ => return None,
            };
            Some(FieldGrant {
                collection: text(entry, "collection"),
                field: text(entry, "field"),
                visibility,
            })
        })
        .collect();
    Grants {
        system,
        objects,
        fields,
    }
}

fn action_of(word: &str) -> Option<RecordAction> {
    RecordAction::ALL.into_iter().find(|a| a.as_str() == word)
}

/// The install's `grants` attribute (Annex A, kn-protocol `tenant-module.v1` `grants`): `API_ACCESS`
/// included, every list in its fixed order, so `grantsDigest` is reproducible.
pub fn stored(grants: &Grants) -> Value {
    let mut system: BTreeSet<&str> = grants.system.iter().map(String::as_str).collect();
    system.insert(API_ACCESS);
    let mut objects: BTreeMap<&str, BTreeSet<RecordAction>> = BTreeMap::new();
    for object in &grants.objects {
        objects
            .entry(object.collection.as_str())
            .or_default()
            .extend(object.actions.iter().copied());
    }
    let mut fields: BTreeMap<(&str, &str), Visibility> = BTreeMap::new();
    for field in &grants.fields {
        fields.insert((field.collection.as_str(), field.field.as_str()), field.visibility);
    }
    json!({
        "system": system.into_iter().collect::<Vec<_>>(),
        "objects": objects
            .into_iter()
            .filter(|(_, actions)| !actions.is_empty())
            .map(|(collection, actions)| json!({
                "collection": collection,
                "actions": RecordAction::ALL
                    .into_iter()
                    .filter(|a| actions.contains(a))
                    .map(RecordAction::as_str)
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "fields": fields
            .into_iter()
            .map(|((collection, field), visibility)| json!({
                "collection": collection,
                "field": field,
                "visibility": visibility.as_str(),
            }))
            .collect::<Vec<_>>(),
    })
}

/// The grants a stored `grants` attribute holds, `API_ACCESS` left out (it is never declared).
pub fn of_stored(value: &Value) -> Grants {
    let mut grants = declared(&json!({ "permissions": value }));
    grants.system.retain(|name| name != API_ACCESS);
    grants
}

/// C13's `grantsDigest`: the SHA-256 of the canonical compact `grants` attribute.
pub fn grants_digest(stored: &Value) -> String {
    crate::sha256_hex(core_model::canonical::to_canonical_string(stored).as_bytes())
}

/// C9's resolution and grantable rule, and spec p4/02 C15a's `SYSTEM_COLLECTION_WRITE`: blockers
/// at the declared name's pointer, in the manifest's order. They read only the catalog and the
/// definitions, so they are in the digest and rerun at enable (C23).
pub fn check(grants: &Grants, catalog: &Catalog) -> Vec<Finding> {
    check_at(grants, catalog, Side::Principal)
}

/// [`check`] of the delegated grants (kn-dev spec p5/01 C2), at `/permissions/delegated`: the same
/// resolution and `SYSTEM_COLLECTION_WRITE`, but a system permission is grantable by its
/// `delegationGrantable` alone (`PERMISSION_NOT_GRANTABLE` with `meta.reason: "delegated"`),
/// never by `serviceGrantable` or the system-write rule, since the caller's own access bounds it.
pub fn check_delegated(grants: &Grants, catalog: &Catalog) -> Vec<Finding> {
    check_at(grants, catalog, Side::Delegated)
}

/// Which grant set: the principal's own, or what it may use for a caller (kn-dev spec p5/01).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Principal,
    Delegated,
}

impl Side {
    fn base(self) -> &'static str {
        match self {
            Self::Principal => "/permissions",
            Self::Delegated => "/permissions/delegated",
        }
    }
}

fn check_at(grants: &Grants, catalog: &Catalog, side: Side) -> Vec<Finding> {
    let base = side.base();
    let mut found = Vec::new();
    for (i, name) in grants.system.iter().enumerate() {
        let pointer = format!("{base}/system/{i}");
        let Some(entry) = catalog.permissions.get(name) else {
            found.push(Finding::at(
                "PERMISSION_UNKNOWN",
                format!("No permission named {name}"),
                &pointer,
            ));
            continue;
        };
        if side == Side::Delegated {
            if !entry.delegation_grantable || entry.platform_only {
                found.push(
                    Finding::at(
                        "PERMISSION_NOT_GRANTABLE",
                        format!("{name} cannot be used by a module for a caller"),
                        &pointer,
                    )
                    .with_meta(json!({"reason": "delegated"})),
                );
            }
            continue;
        }
        if !entry.service_grantable || entry.platform_only {
            found.push(
                Finding::at(
                    "PERMISSION_NOT_GRANTABLE",
                    format!("{name} cannot be granted to a module"),
                    &pointer,
                )
                .with_meta(json!({"reason": "catalog"})),
            );
            continue;
        }
        let writes: Vec<&str> = catalog
            .collections
            .iter()
            .filter(|(_, c)| c.system && c.write_permission.iter().any(|p| p == name))
            .map(|(collection, _)| collection.as_str())
            .collect();
        let data_writes = ["create", "edit", "delete"]
            .iter()
            .any(|word| entry.data_actions.contains(*word));
        if !writes.is_empty() || data_writes {
            found.push(
                Finding::at(
                    "PERMISSION_NOT_GRANTABLE",
                    format!("{name} confers a write on a system collection"),
                    &pointer,
                )
                .with_meta(json!({"reason": "system-write", "collections": writes})),
            );
        }
    }
    for (i, object) in grants.objects.iter().enumerate() {
        let Some(collection) = catalog.collections.get(&object.collection) else {
            found.push(Finding::at(
                "COLLECTION_UNKNOWN",
                format!("No collection named {}", object.collection),
                &format!("{base}/objects/{i}/collection"),
            ));
            continue;
        };
        let writes = object.actions.iter().any(|a| *a != RecordAction::Read);
        if collection.system && !collection.writable_by_modules && writes {
            found.push(Finding::at(
                "SYSTEM_COLLECTION_WRITE",
                format!("A module may only read the system collection {}", object.collection),
                &format!("{base}/objects/{i}/actions"),
            ));
        }
    }
    for (i, field) in grants.fields.iter().enumerate() {
        let Some(collection) = catalog.collections.get(&field.collection) else {
            found.push(Finding::at(
                "COLLECTION_UNKNOWN",
                format!("No collection named {}", field.collection),
                &format!("{base}/fields/{i}/collection"),
            ));
            continue;
        };
        if !collection.fields.contains(&field.field) {
            found.push(Finding::at(
                "FIELD_UNKNOWN",
                format!("{} has no field named {}", field.collection, field.field),
                &format!("{base}/fields/{i}/field"),
            ));
        }
    }
    found
}

/// The caller's view of one collection for [`access::allowed`].
fn collection_access<'a>(caller: &'a access::Inputs, name: &str) -> Option<&'a access::CollectionAccess> {
    caller.collections.iter().find(|c| c.name == name)
}

fn record_action(action: RecordAction) -> Action {
    match action {
        RecordAction::Read => Action::Read,
        RecordAction::Create => Action::Create,
        RecordAction::Edit => Action::Edit,
        RecordAction::Delete => Action::Delete,
    }
}

/// The actions the principal gets on each collection: its object grants, and the data actions of
/// its system grants on every data collection (spec p2/04 `allowed`, step 4).
fn principal_actions(grants: &Grants, catalog: &Catalog) -> BTreeMap<String, BTreeSet<RecordAction>> {
    let mut actions: BTreeMap<String, BTreeSet<RecordAction>> = BTreeMap::new();
    for object in &grants.objects {
        actions
            .entry(object.collection.clone())
            .or_default()
            .extend(object.actions.iter().copied());
    }
    let wide: BTreeSet<RecordAction> = grants
        .system
        .iter()
        .filter_map(|name| catalog.permissions.get(name))
        .flat_map(|entry| entry.data_actions.iter().filter_map(|word| action_of(word)))
        .collect();
    if !wide.is_empty() {
        for (name, collection) in &catalog.collections {
            if !collection.system {
                actions.entry(name.clone()).or_default().extend(wide.iter().copied());
            }
        }
    }
    actions
}

/// C9's bound for `caller` (spec p2/31 R49's shape: reported for the planning caller, checked
/// again for the applying one): `CONSENT_EXCEEDS_CALLER` for each grant beyond the caller's own
/// access, with `meta.grant`. Only what this install owns is exempt.
pub fn bound(grants: &Grants, catalog: &Catalog, owned: &Owned, caller: &access::Inputs) -> Vec<Finding> {
    bound_at(grants, catalog, owned, caller, Side::Principal)
}

/// [`bound`] of the delegated grants (kn-dev spec p5/01 C2: the consent bound applies unchanged),
/// at `/permissions/delegated`.
pub fn bound_delegated(grants: &Grants, catalog: &Catalog, owned: &Owned, caller: &access::Inputs) -> Vec<Finding> {
    bound_at(grants, catalog, owned, caller, Side::Delegated)
}

fn bound_at(grants: &Grants, catalog: &Catalog, owned: &Owned, caller: &access::Inputs, side: Side) -> Vec<Finding> {
    let base = side.base();
    let mut found = Vec::new();
    let exceeds = |pointer: String, grant: Value, detail: String| {
        Finding::at("CONSENT_EXCEEDS_CALLER", detail, &pointer).with_meta(json!({ "grant": grant }))
    };
    // (a)
    for (i, name) in grants.system.iter().enumerate() {
        if owned.permissions.contains(name) || !catalog.permissions.contains_key(name) {
            continue;
        }
        if !caller.grants.held.contains(name) {
            found.push(exceeds(
                format!("{base}/system/{i}"),
                json!({"system": name}),
                format!("You do not hold {name}"),
            ));
        }
    }
    // (b)
    for (i, object) in grants.objects.iter().enumerate() {
        if owned.collections.contains(&object.collection) {
            continue;
        }
        let Some(collection) = collection_access(caller, &object.collection) else {
            continue;
        };
        // A write to a `writableBy: modules` collection is clamped for every caller, the consenting
        // admin included: the consent grants it, and the one-writer rule (C3) bounds it.
        let modules_written = catalog
            .collections
            .get(&object.collection)
            .is_some_and(|facts| facts.writable_by_modules);
        for action in &object.actions {
            if modules_written && *action != RecordAction::Read {
                continue;
            }
            if !access::allowed(&caller.grants, &caller.catalog, collection, record_action(*action)) {
                found.push(exceeds(
                    format!("{base}/objects/{i}/actions"),
                    json!({"collection": object.collection, "action": action.as_str()}),
                    format!("You cannot {} {}", action.as_str(), object.collection),
                ));
            }
        }
    }
    // (c), (d)
    let declared: BTreeMap<(&str, &str), Visibility> = grants
        .fields
        .iter()
        .map(|f| ((f.collection.as_str(), f.field.as_str()), f.visibility))
        .collect();
    for (name, actions) in principal_actions(grants, catalog) {
        if owned.collections.contains(&name) || actions.is_empty() {
            continue;
        }
        let Some(collection) = catalog.collections.get(&name) else {
            continue;
        };
        let writes = actions.contains(&RecordAction::Create) || actions.contains(&RecordAction::Edit);
        for field in &collection.fields {
            let seen = access::visibility(&caller.grants, &name, field);
            let given = declared.get(&(name.as_str(), field.as_str())).copied();
            let required = match seen {
                Seen::Hidden => Some(Visibility::Hidden),
                Seen::ReadOnly if writes => Some(Visibility::ReadOnly),
                _ => None,
            };
            let Some(required) = required else {
                continue;
            };
            let enough = matches!(
                (required, given),
                (Visibility::Hidden, Some(Visibility::Hidden)) | (Visibility::ReadOnly, Some(_))
            );
            if !enough {
                let pointer = grants
                    .fields
                    .iter()
                    .position(|f| f.collection == name && f.field == *field)
                    .map_or_else(|| format!("{base}/fields"), |i| format!("{base}/fields/{i}"));
                found.push(exceeds(
                    pointer,
                    json!({"collection": name, "field": field, "visibility": required.as_str()}),
                    format!(
                        "{name}.{field} must be {} for the module, as it is for you",
                        required.as_str()
                    ),
                ));
            }
        }
    }
    found
}

/// Annex B's `consent.grants`: `API_ACCESS` first, then the manifest's lists in its order, each
/// with its flags.
pub fn consent(grants: &Grants, catalog: &Catalog, owned: &Owned) -> Value {
    let flags = |name: &str| {
        let entry = catalog.permissions.get(name);
        json!({
            "name": name,
            "setupGrade": entry.is_some_and(|e| e.setup_grade),
            "dataWide": entry.is_some_and(|e| !e.data_actions.is_empty()),
            "own": owned.permissions.contains(name),
        })
    };
    let mut system = vec![flags(API_ACCESS)];
    system.extend(grants.system.iter().map(|name| flags(name)));
    json!({
        "system": system,
        "objects": grants
            .objects
            .iter()
            .map(|o| json!({
                "collection": o.collection,
                "actions": o.actions.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
                "own": owned.collections.contains(&o.collection),
            }))
            .collect::<Vec<_>>(),
        "fields": grants
            .fields
            .iter()
            .map(|f| json!({
                "collection": f.collection,
                "field": f.field,
                "visibility": f.visibility.as_str(),
                "own": owned.collections.contains(&f.collection),
            }))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use core_authz::access::{CatalogEntry, CollectionAccess, Crud};

    fn catalog() -> Catalog {
        let mut c = Catalog::default();
        let p = |data: &[&str], grantable: bool| PermissionFacts {
            setup_grade: false,
            data_actions: data.iter().map(|s| (*s).to_owned()).collect(),
            platform_only: false,
            service_grantable: grantable,
            delegation_grantable: grantable,
        };
        c.permissions.insert("VIEW_ALL".into(), p(&["read"], true));
        c.permissions.insert("WRITE_ALL".into(), p(&["read", "edit"], true));
        c.permissions.insert("MANAGE_X".into(), p(&[], false));
        c.permissions.insert("MANAGE_ROWS".into(), p(&[], true));
        c.permissions.insert("ACC__OWN".into(), p(&[], true));
        c.collections.insert(
            "users".into(),
            CollectionFacts {
                system: true,
                fields: ["email".to_owned()].into(),
                write_permission: vec!["MANAGE_ROWS".into()],
                writable_by_modules: false,
            },
        );
        c.collections.insert(
            "invoices".into(),
            CollectionFacts {
                system: false,
                fields: ["label".to_owned(), "total".to_owned()].into(),
                write_permission: Vec::new(),
                writable_by_modules: false,
            },
        );
        c
    }

    fn grants(manifest: Value) -> Grants {
        declared(&json!({ "permissions": manifest }))
    }

    fn codes(found: &[Finding]) -> Vec<(&str, Option<&str>)> {
        found.iter().map(|f| (f.code, f.pointer.as_deref())).collect()
    }

    #[test]
    fn grantable_rule_reads_write_permission_and_data_actions() {
        let declared = grants(json!({
            "system": ["NOPE", "MANAGE_X", "MANAGE_ROWS", "WRITE_ALL", "VIEW_ALL"],
            "objects": [{"collection": "nope", "actions": ["read"]}, {"collection": "users", "actions": ["read", "edit"]}],
            "fields": [{"collection": "invoices", "field": "nope", "visibility": "HIDDEN"}],
        }));
        let found = check(&declared, &catalog());
        assert_eq!(
            codes(&found),
            vec![
                ("PERMISSION_UNKNOWN", Some("/permissions/system/0")),
                ("PERMISSION_NOT_GRANTABLE", Some("/permissions/system/1")),
                ("PERMISSION_NOT_GRANTABLE", Some("/permissions/system/2")),
                ("PERMISSION_NOT_GRANTABLE", Some("/permissions/system/3")),
                ("COLLECTION_UNKNOWN", Some("/permissions/objects/0/collection")),
                ("SYSTEM_COLLECTION_WRITE", Some("/permissions/objects/1/actions")),
                ("FIELD_UNKNOWN", Some("/permissions/fields/0/field")),
            ]
        );
        assert_eq!(found[1].meta.as_ref().unwrap()["reason"], "catalog");
        assert_eq!(found[2].meta.as_ref().unwrap()["reason"], "system-write");
        assert_eq!(found[2].meta.as_ref().unwrap()["collections"], json!(["users"]));
        assert_eq!(found[3].meta.as_ref().unwrap()["collections"], json!([]));
    }

    fn caller(held: &[&str], objects: &[(&str, Crud)], hidden: &[(&str, &str, Seen)]) -> access::Inputs {
        let mut inputs = access::Inputs {
            catalog: vec![CatalogEntry {
                name: "VIEW_ALL".into(),
                platform_only: false,
                data_actions: [Action::Read].into(),
                copies: Vec::new(),
            }],
            collections: vec![
                CollectionAccess {
                    name: "users".into(),
                    system: true,
                    read_only: false,
                    read_permission: None,
                    write_permission: Some(vec!["MANAGE_ROWS".into()]),
                },
                CollectionAccess {
                    name: "invoices".into(),
                    system: false,
                    read_only: false,
                    read_permission: None,
                    write_permission: None,
                },
            ],
            grants: access::Grants::default(),
        };
        inputs.grants.held = held.iter().map(|s| (*s).to_owned()).collect();
        inputs.grants.objects = objects.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect();
        for (collection, field, seen) in hidden {
            inputs
                .grants
                .fields
                .entry((*collection).to_owned())
                .or_default()
                .insert((*field).to_owned(), *seen);
        }
        inputs
    }

    const READ: Crud = Crud {
        create: false,
        read: true,
        edit: false,
        delete: false,
    };

    /// Kn-dev spec p4/13 C2, C3: a hyphenated core collection that is `writableBy: modules`
    /// resolves in a manifest's object grants; its writes are the consent's to give (no
    /// `SYSTEM_COLLECTION_WRITE`, and the consenting admin's own bound skips them though no one
    /// but a module writes it); any other hyphenated system collection stays read-only to a
    /// module; and an unknown hyphenated name is `COLLECTION_UNKNOWN`.
    #[test]
    fn a_hyphenated_core_collection_resolves_in_object_grants() {
        let mut catalog = catalog();
        for (name, modules) in [("user-entitlements", true), ("tenant-modules", false)] {
            catalog.collections.insert(
                name.into(),
                CollectionFacts {
                    system: true,
                    fields: ["values".to_owned()].into(),
                    write_permission: Vec::new(),
                    writable_by_modules: modules,
                },
            );
        }
        let declared = grants(json!({
            "objects": [
                {"collection": "user-entitlements", "actions": ["read", "create", "edit", "delete"]},
                {"collection": "tenant-modules", "actions": ["read", "edit"]},
                {"collection": "no-such-collection", "actions": ["read"]},
            ],
        }));
        assert_eq!(
            codes(&check(&declared, &catalog)),
            vec![
                ("SYSTEM_COLLECTION_WRITE", Some("/permissions/objects/1/actions")),
                ("COLLECTION_UNKNOWN", Some("/permissions/objects/2/collection")),
            ]
        );
        // The consenting admin holds no write on it (the compile clamps every person), and the
        // bound still asks for the read.
        let mut admin = caller(&[], &[], &[]);
        admin.collections.push(CollectionAccess {
            name: "user-entitlements".into(),
            system: true,
            read_only: false,
            read_permission: None,
            write_permission: Some(vec!["NEVER_HELD".into()]),
        });
        let writes = grants(json!({
            "objects": [{"collection": "user-entitlements", "actions": ["read", "create", "edit", "delete"]}],
        }));
        assert!(bound(&writes, &catalog, &Owned::default(), &admin).is_empty());
        // A system collection the rule does not name still binds the admin's write.
        admin.collections.push(CollectionAccess {
            name: "tenant-modules".into(),
            system: true,
            read_only: false,
            read_permission: None,
            write_permission: Some(vec!["NEVER_HELD".into()]),
        });
        let other = grants(json!({"objects": [{"collection": "tenant-modules", "actions": ["edit"]}]}));
        assert_eq!(bound(&other, &catalog, &Owned::default(), &admin).len(), 1);
    }

    #[test]
    fn consent_bound_system_object_and_field_rules() {
        let declared = grants(json!({
            "system": ["VIEW_ALL", "ACC__OWN"],
            "objects": [{"collection": "invoices", "actions": ["read", "edit"]}],
        }));
        let owned = Owned {
            permissions: ["ACC__OWN".to_owned()].into(),
            collections: BTreeSet::new(),
        };
        // (a) and (b): the caller holds nothing.
        let found = bound(&declared, &catalog(), &owned, &caller(&[], &[], &[]));
        assert_eq!(
            codes(&found),
            vec![
                ("CONSENT_EXCEEDS_CALLER", Some("/permissions/system/0")),
                ("CONSENT_EXCEEDS_CALLER", Some("/permissions/objects/0/actions")),
                ("CONSENT_EXCEEDS_CALLER", Some("/permissions/objects/0/actions")),
            ]
        );
        // (c), (d): the caller reads through VIEW_ALL and edits by object grant, but cannot
        // read `label` or write `total`.
        let edit = Crud { edit: true, ..READ };
        let limited = caller(
            &["VIEW_ALL"],
            &[("invoices", edit)],
            &[
                ("invoices", "label", Seen::Hidden),
                ("invoices", "total", Seen::ReadOnly),
            ],
        );
        let found = bound(&declared, &catalog(), &owned, &limited);
        let fields: Vec<String> = found
            .iter()
            .map(|f| f.meta.as_ref().unwrap()["grant"]["field"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(fields, vec!["label", "total"]);
        let narrowed = grants(json!({
            "system": ["VIEW_ALL"],
            "objects": [{"collection": "invoices", "actions": ["read", "edit"]}],
            "fields": [
                {"collection": "invoices", "field": "label", "visibility": "HIDDEN"},
                {"collection": "invoices", "field": "total", "visibility": "READ_ONLY"},
            ],
        }));
        assert_eq!(bound(&narrowed, &catalog(), &owned, &limited), Vec::new());
    }

    #[test]
    fn data_actions_cover_object_grants() {
        let declared = grants(json!({"objects": [{"collection": "invoices", "actions": ["read"]}]}));
        let found = bound(
            &declared,
            &catalog(),
            &Owned::default(),
            &caller(&["VIEW_ALL"], &[], &[]),
        );
        assert_eq!(found, Vec::new());
    }

    #[test]
    fn own_package_permissions_are_exempt() {
        let declared = grants(json!({
            "system": ["ACC__OWN"],
            "objects": [{"collection": "invoices", "actions": ["read", "create"]}],
        }));
        let owned = Owned {
            permissions: ["ACC__OWN".to_owned()].into(),
            collections: ["invoices".to_owned()].into(),
        };
        assert_eq!(bound(&declared, &catalog(), &owned, &caller(&[], &[], &[])), Vec::new());
        let consent = consent(&declared, &catalog(), &owned);
        assert_eq!(consent["system"][0]["name"], API_ACCESS);
        assert_eq!(consent["system"][1]["own"], true);
        assert_eq!(consent["objects"][0]["own"], true);
    }

    #[test]
    fn stored_grants_are_in_fixed_order() {
        let declared = grants(json!({
            "system": ["ZED", "ALPHA"],
            "objects": [
                {"collection": "b", "actions": ["edit", "read"]},
                {"collection": "a", "actions": ["read"]},
            ],
            "fields": [
                {"collection": "b", "field": "y", "visibility": "HIDDEN"},
                {"collection": "a", "field": "x", "visibility": "READ_ONLY"},
            ],
        }));
        let value = stored(&declared);
        assert_eq!(value["system"], json!(["ALPHA", "API_ACCESS", "ZED"]));
        assert_eq!(value["objects"][0], json!({"collection": "a", "actions": ["read"]}));
        assert_eq!(value["objects"][1]["actions"], json!(["read", "edit"]));
        assert_eq!(value["fields"][0]["collection"], "a");
        assert_eq!(of_stored(&value).system, vec!["ALPHA", "ZED"]);
    }
}
