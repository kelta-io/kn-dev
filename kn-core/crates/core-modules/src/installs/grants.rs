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
    /// `delegationReadable` (default `false`, kn-dev spec p8/06 R3): may a module use it for a
    /// caller's reads only.
    pub delegation_readable: bool,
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
    /// `CollectionSpec::agent_writes_directly` (kn-dev specs p8/04, p11/02 R43): an agent writes it as
    /// the caller, with the caller's own gates. Only a delegated grant may use this (p8/25 R16); never a principal's.
    pub agent_writes_directly: bool,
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
/// Only here: `userCollections` (kn-dev spec p5/14 C5) and `directActions` (kn-dev spec p5/16
/// C6), which `permissions` never holds.
pub fn declared_delegated(manifest: &Value) -> Grants {
    let delegated = manifest.get("permissions").and_then(|p| p.get("delegated"));
    let mut grants = of_set(delegated);
    grants.user_collections = user_collections_of(delegated);
    grants.direct_actions = direct_actions_of(delegated);
    grants.read_only_system = read_only_system_of(delegated);
    grants.module_routes = module_routes_of(delegated);
    grants
}

/// A grant set's `moduleRoutes` (kn-dev spec p8/05 C9, p8/06 R7): one entry per module, sorted by
/// module, its keys sorted without repeats; an entry without a module id or a key is left out.
fn module_routes_of(set: Option<&Value>) -> Vec<crate::principals::ModuleRouteGrant> {
    let mut by_module: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in set
        .and_then(|s| s.get("moduleRoutes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(module) = entry.get("module").and_then(Value::as_str) else {
            continue;
        };
        let keys = entry
            .get("routes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned);
        by_module.entry(module.to_owned()).or_default().extend(keys);
    }
    by_module
        .into_iter()
        .filter(|(_, routes)| !routes.is_empty())
        .map(|(module, routes)| crate::principals::ModuleRouteGrant {
            module,
            routes: routes.into_iter().collect(),
        })
        .collect()
}

/// The stored or declared `moduleRoutes` as JSON, in its fixed order.
fn module_routes_json(grants: &Grants) -> Value {
    json!(
        grants
            .module_routes
            .iter()
            .map(|grant| json!({"module": grant.module, "routes": grant.routes}))
            .collect::<Vec<_>>()
    )
}

/// A grant set's `readOnlySystem` (kn-dev spec p8/06 R3), in its order, without repeats.
fn read_only_system_of(set: Option<&Value>) -> Vec<String> {
    set.and_then(|s| s.get("readOnlySystem"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .fold(Vec::new(), |mut names, name| {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
            names
        })
}

/// A grant set's `directActions` (kn-dev spec p5/16 C6): only `true` counts.
fn direct_actions_of(set: Option<&Value>) -> bool {
    set.and_then(|s| s.get("directActions")).and_then(Value::as_bool) == Some(true)
}

/// The `userCollections.actions` of a grant set, in its order (kn-dev spec p5/14 C5).
fn user_collections_of(set: Option<&Value>) -> Vec<RecordAction> {
    set.and_then(|s| s.pointer("/userCollections/actions"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(action_of)
        .fold(Vec::new(), |mut actions, action| {
            if !actions.contains(&action) {
                actions.push(action);
            }
            actions
        })
}

/// Whether the manifest has `permissions.delegated` (the `DELEGATED_UNUSED` warning, C2).
pub fn declares_delegated(manifest: &Value) -> bool {
    manifest
        .get("permissions")
        .and_then(|p| p.get("delegated"))
        .is_some_and(Value::is_object)
}

/// Kn-dev spec p5/01 C2: the warning `DELEGATED_UNUSED` when the manifest declares
/// `permissions.delegated` and the version has no acting route (`acting`).
pub fn delegated_unused(manifest: &Value, acting: bool) -> Option<Finding> {
    (declares_delegated(manifest) && !acting).then(|| {
        Finding::at(
            "DELEGATED_UNUSED",
            "The version declares delegated grants but no route acts for its callers".to_owned(),
            "/permissions/delegated",
        )
    })
}

/// Kn-dev spec p5/01 C22: the warning `PRINCIPAL_UNUSED` when the version has a route that
/// declares `principal` (`principal`) and its principal holds nothing beyond `API_ACCESS`.
pub fn principal_unused(declared: &Grants, principal: bool) -> Option<Finding> {
    let empty = declared.system.is_empty() && declared.objects.is_empty() && declared.fields.is_empty();
    (principal && empty).then(|| {
        Finding::at(
            "PRINCIPAL_UNUSED",
            "The version has a principal route but its principal holds no grant beyond API_ACCESS".to_owned(),
            "/permissions",
        )
    })
}

/// Kn-dev spec p5/01 C22 (decided by Craig, 2026-12-13): the warning `PRINCIPAL_PLATFORM_REACH`
/// when a `principal` route is opened below the root (`tree: self`, `principal_below_root`) and the
/// principal's grants name collections the package does not create (`own`), so the consent shows
/// the module's reach on platform collections.
pub fn principal_platform_reach(
    declared: &Grants,
    principal_below_root: bool,
    own: &BTreeSet<String>,
) -> Option<Finding> {
    if !principal_below_root {
        return None;
    }
    let foreign: Vec<(usize, &str)> = declared
        .objects
        .iter()
        .enumerate()
        .filter(|(_, grant)| !own.contains(&grant.collection))
        .map(|(n, grant)| (n, grant.collection.as_str()))
        .collect();
    let (first, _) = foreign.first()?;
    let collections: BTreeSet<&str> = foreign.iter().map(|(_, c)| *c).collect();
    Some(
        Finding::at(
            "PRINCIPAL_PLATFORM_REACH",
            "A principal route opened below the root can read platform collections with the module's own access"
                .to_owned(),
            &format!("/permissions/objects/{first}"),
        )
        .with_meta(serde_json::json!({ "collections": collections })),
    )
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
        user_collections: Vec::new(),
        direct_actions: false,
        read_only_system: Vec::new(),
        module_routes: Vec::new(),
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
    let mut value = json!({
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
    });
    // Kn-dev spec p5/14 C5: only delegated grants hold it, and only when declared, so every other
    // stored attribute and its digest are unchanged.
    let user = grants.user_collection_words();
    if !user.is_empty() {
        value["userCollections"] = json!({ "actions": user });
    }
    // Kn-dev spec p5/16 C6: the same, for `directActions`.
    if grants.direct_actions {
        value["directActions"] = json!(true);
    }
    // Kn-dev spec p8/06 R3: the same, for `readOnlySystem`, sorted.
    if !grants.read_only_system.is_empty() {
        let names: BTreeSet<&str> = grants.read_only_system.iter().map(String::as_str).collect();
        value["readOnlySystem"] = json!(names);
    }
    // Kn-dev spec p8/05 C9, p8/06 R7: the same, for `moduleRoutes`, sorted by module and key.
    if !grants.module_routes.is_empty() {
        value["moduleRoutes"] = module_routes_json(grants);
    }
    value
}

/// The grants a stored `grants` attribute holds, `API_ACCESS` left out (it is never declared).
pub fn of_stored(value: &Value) -> Grants {
    let mut grants = declared(&json!({ "permissions": value }));
    grants.system.retain(|name| name != API_ACCESS);
    grants.user_collections = user_collections_of(Some(value));
    grants.direct_actions = direct_actions_of(Some(value));
    grants.read_only_system = read_only_system_of(Some(value));
    grants.module_routes = module_routes_of(Some(value));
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
/// never by `serviceGrantable`, since the caller's own access bounds it. A delegated object grant may write a system collection only when its `agent.write` is `direct` (p8/25 R16: the caller's own gates still decide each write); any other system collection keeps `SYSTEM_COLLECTION_WRITE`.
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
    // Kn-dev spec p8/06 R3: a read-only name is `delegationReadable`, not `platformOnly`, and not
    // also in `system`. Another module's permission is allowed (§5 Q5): only the catalog decides.
    for (i, name) in grants.read_only_system.iter().enumerate() {
        let pointer = format!("{base}/readOnlySystem/{i}");
        let Some(entry) = catalog.permissions.get(name) else {
            found.push(Finding::at(
                "PERMISSION_UNKNOWN",
                format!("No permission named {name}"),
                &pointer,
            ));
            continue;
        };
        if !entry.delegation_readable || entry.platform_only || grants.system.contains(name) {
            found.push(
                Finding::at(
                    "PERMISSION_NOT_GRANTABLE",
                    format!("{name} cannot be used by a module for a caller's reads"),
                    &pointer,
                )
                .with_meta(json!({"reason": "delegated-read"})),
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
        let delegated_direct = side == Side::Delegated && collection.agent_writes_directly;
        if collection.system && !collection.writable_by_modules && !delegated_direct && writes {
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

/// Whether `caller` holds a permission whose catalog `dataActions` has `action`: that action on
/// every data collection (spec p2/04 `allowed`, step 4), whatever collections the tenant has.
fn data_wide(caller: &access::Inputs, action: Action) -> bool {
    caller
        .catalog
        .iter()
        .any(|entry| caller.grants.held.contains(&entry.name) && entry.data_actions.contains(&action))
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
    // Kn-dev spec p5/14 C5: `userCollections` is data-wide, so the admin must hold each action on
    // every user collection: a permission whose catalog `dataActions` has it (`VIEW_ALL_DATA` for
    // `read`, `MODIFY_ALL_DATA` for the writes in the shipped catalog). Bounds (c) and (d) below
    // never see it: each field's visibility is the caller's side of every request.
    for action in &grants.user_collections {
        if !data_wide(caller, record_action(*action)) {
            found.push(exceeds(
                format!("{base}/userCollections/actions"),
                json!({"userCollections": action.as_str()}),
                format!("You cannot {} every collection of this workspace", action.as_str()),
            ));
        }
    }
    // Kn-dev spec p8/06 R3, §5 Q4: the consenting admin holds each read-only name in full.
    for (i, name) in grants.read_only_system.iter().enumerate() {
        if owned.permissions.contains(name) || !catalog.permissions.contains_key(name) {
            continue;
        }
        if !caller.grants.held.contains(name) {
            found.push(exceeds(
                format!("{base}/readOnlySystem/{i}"),
                json!({"readOnlySystem": name}),
                format!("You do not hold {name}"),
            ));
        }
    }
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

/// Kn-dev spec p5/01 C3, C4: `consent.delegated`, present when the manifest declares delegated
/// grants or the version has an acting route (then `API_ACCESS` alone), so the digest covers it;
/// absent otherwise, which keeps every other plan's consent and digest.
pub fn delegated_consent(manifest: &Value, acting: bool, catalog: &Catalog, owned: &Owned) -> Option<Value> {
    (declares_delegated(manifest) || acting).then(|| {
        let grants = declared_delegated(manifest);
        let mut consent = consent(&grants, catalog, owned);
        // Kn-dev spec p5/14 C5: every user collection, data-wide, with its disclosure.
        if !grants.user_collections.is_empty() {
            consent["userCollections"] = json!({
                "kind": "userCollections",
                "actions": grants.user_collections.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
                "dataWide": true,
                "disclosure": USER_COLLECTIONS_DISCLOSURE,
            });
        }
        // Kn-dev spec p5/16 C6: every direct action of the tenant's installs, data-wide.
        if grants.direct_actions {
            consent["directActions"] = json!({
                "kind": "directActions",
                "dataWide": true,
                "disclosure": DIRECT_ACTIONS_DISCLOSURE,
            });
        }
        // Kn-dev spec p8/06 R3: the read-only grants, with their disclosure.
        if !grants.read_only_system.is_empty() {
            consent["readOnlySystem"] = json!({
                "kind": "readOnlySystem",
                "permissions": grants.read_only_system,
                "setupGrade": grants
                    .read_only_system
                    .iter()
                    .any(|name| catalog.permissions.get(name).is_some_and(|e| e.setup_grade)),
                "disclosure": READ_ONLY_SYSTEM_DISCLOSURE,
            });
        }
        // Kn-dev spec p8/05 C9, p8/06 R7: other modules' routes the module may read for a caller.
        if !grants.module_routes.is_empty() {
            consent["moduleRoutes"] = json!({
                "kind": "moduleRoutes",
                "routes": module_routes_json(&grants),
                "disclosure": MODULE_ROUTES_DISCLOSURE,
            });
        }
        // Kn-dev spec p5/16 C8: approvals declare no permission list, so every delegated grant
        // passes them, decisions included.
        consent["disclosure"] = json!(APPROVALS_DISCLOSURE);
        consent
    })
}

/// Kn-dev spec p8/06 R3: what the consent screen says of `readOnlySystem`.
pub const READ_ONLY_SYSTEM_DISCLOSURE: &str = "This module may read what these permissions show, for each signed-in \
     caller who holds them. It can never use them to change anything.";

/// Kn-dev spec p8/05 C9, p8/06 R7: what the consent screen says of `moduleRoutes`.
pub const MODULE_ROUTES_DISCLOSURE: &str = "This module may read these routes of other modules for each signed-in \
     caller, only with GET, never beyond what the caller may read there, and only where the caller and this module \
     both hold the route's permission.";

/// Kn-dev spec p5/16 C6: what the consent screen says of `directActions`.
pub const DIRECT_ACTIONS_DISCLOSURE: &str = "This module may call, for each signed-in caller, every module action \
     that its module lets users call directly, including actions of modules installed later, never one the caller may \
     not call.";

/// Kn-dev spec p5/16 C8, amended by p8/05 C10: what the consent screen says of every delegated grant.
pub const APPROVALS_DISCLOSURE: &str =
    "This module can submit, read, recall and decide approvals assigned to each caller, as that caller.";

/// Kn-dev spec p5/14 C5: what the consent screen says of `userCollections`.
pub const USER_COLLECTIONS_DISCLOSURE: &str = "This module may use these record actions on every collection of this \
     workspace that is not a system collection, including collections created later, for each signed-in caller, never \
     beyond what the caller may do.";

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
            delegation_readable: false,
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
                agent_writes_directly: false,
            },
        );
        c.collections.insert(
            "invoices".into(),
            CollectionFacts {
                system: false,
                fields: ["label".to_owned(), "total".to_owned()].into(),
                write_permission: Vec::new(),
                writable_by_modules: false,
                agent_writes_directly: false,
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
                    create_permission: None,
                    writers: None,
                },
                CollectionAccess {
                    name: "invoices".into(),
                    system: false,
                    read_only: false,
                    read_permission: None,
                    write_permission: None,
                    create_permission: None,
                    writers: None,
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
                    agent_writes_directly: false,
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
            create_permission: None,
            writers: None,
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
            create_permission: None,
            writers: None,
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

    fn delegated(manifest: Value) -> Grants {
        declared_delegated(&json!({ "permissions": { "delegated": manifest } }))
    }

    /// Kn-dev spec p5/01 C2: a delegated system permission is checked by `delegationGrantable`
    /// alone: not `serviceGrantable`, not the system-write rule (the caller's access bounds it).
    #[test]
    fn delegated_checks_delegation_grantable_not_service_grantable() {
        let mut catalog = catalog();
        let facts = |service: bool, delegation: bool| PermissionFacts {
            setup_grade: true,
            data_actions: BTreeSet::new(),
            platform_only: false,
            service_grantable: service,
            delegation_grantable: delegation,
            delegation_readable: false,
        };
        catalog.permissions.insert("ADMIN_ONLY".into(), facts(false, true));
        catalog.permissions.insert("STANDING".into(), facts(true, false));
        let set = json!({"system": ["ADMIN_ONLY", "STANDING", "MANAGE_ROWS", "WRITE_ALL"]});
        let found = check_delegated(&delegated(set.clone()), &catalog);
        assert_eq!(
            codes(&found),
            vec![("PERMISSION_NOT_GRANTABLE", Some("/permissions/delegated/system/1"))]
        );
        assert_eq!(found[0].meta.as_ref().unwrap()["reason"], "delegated");
        // The same names as the principal's own grants: three refusals, none of them `delegated`.
        let principal = check(&grants(set), &catalog);
        let reasons: Vec<&str> = principal
            .iter()
            .map(|f| f.meta.as_ref().unwrap()["reason"].as_str().unwrap())
            .collect();
        assert_eq!(reasons, vec!["catalog", "system-write", "system-write"]);
        // The two sets are read apart: `permissions` does not reach `delegated` or back.
        let both = json!({"permissions": {"system": ["VIEW_ALL"], "delegated": {"system": ["STANDING"]}}});
        assert_eq!(declared(&both).system, vec!["VIEW_ALL".to_owned()]);
        assert_eq!(declared_delegated(&both).system, vec!["STANDING".to_owned()]);
        assert!(
            declared_delegated(&json!({"permissions": {"system": ["VIEW_ALL"]}}))
                .system
                .is_empty()
        );
    }

    /// Kn-dev spec p5/01 C2, Q3: a platform-only permission is never delegated, and core's seeded
    /// catalog marks Q3's list (and `MANAGE_MODULES`) not delegation-grantable, every other row
    /// grantable.
    #[test]
    fn delegated_refuses_platform_only_and_q3_list() {
        let mut catalog = catalog();
        catalog.permissions.insert(
            "PLATFORM_THING".into(),
            PermissionFacts {
                setup_grade: true,
                data_actions: BTreeSet::new(),
                platform_only: true,
                service_grantable: true,
                delegation_grantable: true,
                delegation_readable: false,
            },
        );
        let found = check_delegated(&delegated(json!({"system": ["PLATFORM_THING"]})), &catalog);
        assert_eq!(
            codes(&found),
            vec![("PERMISSION_NOT_GRANTABLE", Some("/permissions/delegated/system/0"))]
        );
        let seed: Value =
            serde_json::from_str(include_str!("../../../../metadata/system/records/permissions.json")).unwrap();
        let mut refused: Vec<&str> = seed["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["delegationGrantable"] == json!(false))
            .map(|row| row["name"].as_str().unwrap())
            .collect();
        refused.sort_unstable();
        assert_eq!(
            refused,
            vec![
                "BULK_RECORD_JOBS",
                // Kn-dev spec p10/16, p10/08, p10/17, p10/03, p10/12, p10/19: the connector, erasure,
                // analytics, FX-rate, LLM-model and audit-write permissions are never delegated.
                "CALL_CONNECTORS",
                "DELETE_DOCUMENTS",
                "ERASE_PERSONAL_DATA",
                // Kn-dev spec p8/26 R9, R21: running bulk actions and exporting a list.
                "EXPORT_RECORDS",
                // Kn-dev spec p11/05 R17: taking a report as a file.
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
                // Kn-dev spec p11/02 R25: every member's private reports.
                "MANAGE_REPORTS",
                "MANAGE_SANDBOXES",
                "MANAGE_TENANTS",
                "MANAGE_USERS",
                "MODIFY_ALL_DATA",
                // Kn-dev spec p9/12 R22: offboarding is never delegated.
                "OFFBOARD_ORG_NODES",
                "OVERRIDE_SEAL",
                "RUN_BULK_ACTIONS",
                // Kn-dev spec p11/06 R21: sending one's own figures to others.
                "SEND_REPORT_COPIES",
                "VIEW_AUDIT",
                "WRITE_AUDIT",
            ]
        );
        for row in seed["records"].as_array().unwrap() {
            if row["platformOnly"] == json!(true) {
                assert_eq!(row["delegationGrantable"], json!(false), "{}", row["name"]);
            }
        }
    }

    /// Kn-dev spec p5/01 C2: `SYSTEM_COLLECTION_WRITE` and the resolution rules still hold for a
    /// delegated object or field grant, at `/permissions/delegated`.
    #[test]
    fn delegated_keeps_system_collection_write() {
        let found = check_delegated(
            &delegated(json!({
                "system": ["NOPE"],
                "objects": [{"collection": "users", "actions": ["read", "edit"]}, {"collection": "invoices", "actions": ["edit"]}],
                "fields": [{"collection": "invoices", "field": "nope", "visibility": "HIDDEN"}],
            })),
            &catalog(),
        );
        assert_eq!(
            codes(&found),
            vec![
                ("PERMISSION_UNKNOWN", Some("/permissions/delegated/system/0")),
                (
                    "SYSTEM_COLLECTION_WRITE",
                    Some("/permissions/delegated/objects/0/actions")
                ),
                ("FIELD_UNKNOWN", Some("/permissions/delegated/fields/0/field")),
            ]
        );
    }

    /// Kn-dev spec p8/25 R16: a delegated object grant may write a system collection that is
    /// `kind: data` with `agent.write: direct`; the principal's own grants and every other system
    /// collection keep `SYSTEM_COLLECTION_WRITE`.
    #[test]
    fn delegated_write_needs_a_direct_agent_data_collection() {
        let mut catalog = catalog();
        catalog.collections.insert(
            "record-entries".into(),
            CollectionFacts {
                system: true,
                fields: BTreeSet::new(),
                write_permission: Vec::new(),
                writable_by_modules: false,
                agent_writes_directly: true,
            },
        );
        let set = json!({"objects": [
            {"collection": "record-entries", "actions": ["read", "create", "edit"]},
            {"collection": "users", "actions": ["edit"]}]});
        let found = check_delegated(&delegated(set.clone()), &catalog);
        assert_eq!(
            codes(&found),
            vec![(
                "SYSTEM_COLLECTION_WRITE",
                Some("/permissions/delegated/objects/1/actions")
            )]
        );
        let own = check(&grants(set), &catalog);
        assert_eq!(
            codes(&own),
            vec![
                ("SYSTEM_COLLECTION_WRITE", Some("/permissions/objects/0/actions")),
                ("SYSTEM_COLLECTION_WRITE", Some("/permissions/objects/1/actions")),
            ]
        );
    }

    /// Kn-dev spec p5/01 C2: the consenting admin holds every delegated grant, as every grant
    /// (spec p4/03 C9), at the delegated pointers.
    #[test]
    fn delegated_is_bound_by_the_consenting_user() {
        let set = delegated(json!({
            "system": ["VIEW_ALL"],
            "objects": [{"collection": "invoices", "actions": ["read"]}],
        }));
        let found = bound_delegated(&set, &catalog(), &Owned::default(), &caller(&[], &[], &[]));
        assert_eq!(
            codes(&found),
            vec![
                ("CONSENT_EXCEEDS_CALLER", Some("/permissions/delegated/system/0")),
                (
                    "CONSENT_EXCEEDS_CALLER",
                    Some("/permissions/delegated/objects/0/actions")
                ),
            ]
        );
        let held = caller(&["VIEW_ALL"], &[], &[]);
        assert_eq!(bound_delegated(&set, &catalog(), &Owned::default(), &held), Vec::new());
    }

    /// Kn-dev spec p5/01 C2: `delegated` with no acting route warns; an acting route, or no
    /// `delegated`, does not.
    #[test]
    fn delegated_unused_warns() {
        let with = json!({"permissions": {"delegated": {"system": ["VIEW_ALL"]}}});
        let warning = delegated_unused(&with, false).unwrap();
        assert_eq!(
            (warning.code, warning.pointer.as_deref()),
            ("DELEGATED_UNUSED", Some("/permissions/delegated"))
        );
        assert!(delegated_unused(&with, true).is_none());
        assert!(delegated_unused(&json!({"permissions": {"system": ["VIEW_ALL"]}}), false).is_none());
        assert!(delegated_unused(&json!({}), false).is_none());
    }

    /// Kn-dev spec p5/01 C22: `PRINCIPAL_UNUSED` for a principal route whose principal holds
    /// nothing beyond `API_ACCESS`; none without the route or with a grant.
    #[test]
    fn principal_unused_warns() {
        let bare = declared(&json!({"permissions": {"system": ["API_ACCESS"]}}));
        let warning = principal_unused(&bare, true).unwrap();
        assert_eq!(
            (warning.code, warning.pointer.as_deref()),
            ("PRINCIPAL_UNUSED", Some("/permissions"))
        );
        assert!(principal_unused(&bare, false).is_none());
        assert!(principal_unused(&declared(&json!({})), true).is_some());
        let granted = declared(&json!({"permissions": {"objects": [{"collection": "plans", "actions": ["read"]}]}}));
        assert!(principal_unused(&granted, true).is_none());
    }

    /// Kn-dev spec p5/01 C22 (Craig, 2026-12-13): `PRINCIPAL_PLATFORM_REACH` for a principal route
    /// opened below the root whose principal reaches a collection the package does not create;
    /// none when its grants are only on the package's own collections, or the route is at the root.
    #[test]
    fn principal_platform_reach_warns_only_off_the_packages_collections() {
        let own: BTreeSet<String> = ["plans".to_owned(), "passes".to_owned()].into();
        let mixed = declared(&json!({"permissions": {"objects": [
            {"collection": "plans", "actions": ["read"]},
            {"collection": "org-nodes", "actions": ["read"]},
            {"collection": "users", "actions": ["read"]},
        ]}}));
        let warning = principal_platform_reach(&mixed, true, &own).unwrap();
        assert_eq!(
            (warning.code, warning.pointer.as_deref()),
            ("PRINCIPAL_PLATFORM_REACH", Some("/permissions/objects/1"))
        );
        assert_eq!(warning.meta.unwrap()["collections"], json!(["org-nodes", "users"]));
        assert!(principal_platform_reach(&mixed, false, &own).is_none(), "at the root");
        let only_own = declared(&json!({"permissions": {"objects": [
            {"collection": "plans", "actions": ["read", "update"]},
            {"collection": "passes", "actions": ["read"]},
        ]}}));
        assert!(
            principal_platform_reach(&only_own, true, &own).is_none(),
            "own collections only"
        );
    }

    /// Kn-dev spec p5/01 C3: the consent lists the delegated grants with `API_ACCESS` first and
    /// the setup flag, and an acting route alone consents to `API_ACCESS` for its callers.
    #[test]
    fn consent_lists_delegated_and_acting_routes() {
        let mut catalog = catalog();
        catalog.permissions.get_mut("MANAGE_X").unwrap().setup_grade = true;
        let manifest = json!({"permissions": {
            "system": ["VIEW_ALL"],
            "delegated": {"system": ["MANAGE_X"], "objects": [{"collection": "invoices", "actions": ["read"]}]},
        }});
        let listed = delegated_consent(&manifest, true, &catalog, &Owned::default()).unwrap();
        let names: Vec<&str> = listed["system"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec![API_ACCESS, "MANAGE_X"]);
        assert_eq!(listed["system"][1]["setupGrade"], true);
        assert_eq!(listed["objects"][0]["collection"], "invoices");
        // Declared but unused still consents (and warns, `delegated_unused_warns`).
        assert!(delegated_consent(&manifest, false, &catalog, &Owned::default()).is_some());
        let plain = json!({"permissions": {"system": ["VIEW_ALL"]}});
        let only_acting = delegated_consent(&plain, true, &catalog, &Owned::default()).unwrap();
        assert_eq!(only_acting["system"].as_array().unwrap().len(), 1);
        assert_eq!(only_acting["system"][0]["name"], API_ACCESS);
        assert!(delegated_consent(&plain, false, &catalog, &Owned::default()).is_none());
    }

    /// Kn-dev spec p8/05 C9, p8/06 R7: `moduleRoutes` is read per module with its keys sorted
    /// and unique, stored and read back as declared, allows only a listed key of a listed module,
    /// and is consented with its disclosure.
    #[test]
    fn module_routes_are_stored_and_consented() {
        let set = delegated(json!({
            "system": ["VIEW_ALL"],
            "moduleRoutes": [
                {"module": "kn-observability", "routes": ["requests", "logs"]},
                {"module": "kn-files", "routes": ["content", "attachments", "content"]},
            ],
        }));
        let listed: Vec<(&str, Vec<&str>)> = set
            .module_routes
            .iter()
            .map(|g| (g.module.as_str(), g.routes.iter().map(String::as_str).collect()))
            .collect();
        assert_eq!(
            listed,
            [
                ("kn-files", vec!["attachments", "content"]),
                ("kn-observability", vec!["logs", "requests"]),
            ]
        );
        assert!(set.allows_module_route("kn-files", "content"));
        assert!(!set.allows_module_route("kn-files", "upload"));
        assert!(!set.allows_module_route("acc-crm", "content"));
        let kept = stored(&set);
        assert_eq!(
            kept["moduleRoutes"],
            json!([
                {"module": "kn-files", "routes": ["attachments", "content"]},
                {"module": "kn-observability", "routes": ["logs", "requests"]},
            ])
        );
        assert_eq!(of_stored(&kept).module_routes, set.module_routes);
        assert!(
            stored(&delegated(json!({"system": ["VIEW_ALL"]})))
                .get("moduleRoutes")
                .is_none()
        );
        assert!(of_stored(&json!({"system": ["VIEW_ALL"]})).module_routes.is_empty());

        let manifest = json!({"permissions": {"delegated": {
            "system": ["VIEW_ALL"],
            "moduleRoutes": [{"module": "kn-files", "routes": ["attachments"]}],
        }}});
        let consent = delegated_consent(&manifest, true, &catalog(), &Owned::default()).unwrap();
        assert_eq!(
            consent["moduleRoutes"],
            json!({
                "kind": "moduleRoutes",
                "routes": [{"module": "kn-files", "routes": ["attachments"]}],
                "disclosure": MODULE_ROUTES_DISCLOSURE,
            })
        );
        let without = json!({"permissions": {"delegated": {"system": ["VIEW_ALL"]}}});
        let consent = delegated_consent(&without, true, &catalog(), &Owned::default()).unwrap();
        assert!(consent.get("moduleRoutes").is_none());
    }

    /// Kn-dev spec p5/14 C5: a caller whose catalog holds `MODIFY_ALL` (every data action) beside
    /// `VIEW_ALL` (`read`), as the shipped catalog's `MODIFY_ALL_DATA` and `VIEW_ALL_DATA`.
    fn data_wide_caller(held: &[&str], hidden: &[(&str, &str, Seen)]) -> access::Inputs {
        let mut inputs = caller(held, &[], hidden);
        inputs.catalog.push(CatalogEntry {
            name: "MODIFY_ALL".into(),
            platform_only: false,
            data_actions: Action::ALL.into(),
            copies: Vec::new(),
        });
        inputs
    }

    /// Kn-dev spec p5/14 C5: `userCollections` needs the consenting admin to hold each action on
    /// every data collection (`VIEW_ALL_DATA` for `read`, `MODIFY_ALL_DATA` for the writes), one
    /// `CONSENT_EXCEEDS_CALLER` per missing action; the consent lists it data-wide with its
    /// disclosure, and the stored grants keep it in the fixed order.
    #[test]
    fn user_collections_needs_view_and_modify_all() {
        let set = delegated(json!({"userCollections": {"actions": ["edit", "read", "delete", "create"]}}));
        assert_eq!(
            set.user_collections,
            vec![
                RecordAction::Edit,
                RecordAction::Read,
                RecordAction::Delete,
                RecordAction::Create
            ]
        );
        let pointer = Some("/permissions/delegated/userCollections/actions");
        let none = bound_delegated(&set, &catalog(), &Owned::default(), &data_wide_caller(&[], &[]));
        assert_eq!(codes(&none), vec![("CONSENT_EXCEEDS_CALLER", pointer); 4]);
        assert_eq!(
            none[1].meta.as_ref().unwrap()["grant"],
            json!({"userCollections": "read"})
        );
        let view = bound_delegated(
            &set,
            &catalog(),
            &Owned::default(),
            &data_wide_caller(&["VIEW_ALL"], &[]),
        );
        let missing: Vec<&Value> = view.iter().map(|f| &f.meta.as_ref().unwrap()["grant"]).collect();
        assert_eq!(
            missing,
            vec![
                &json!({"userCollections": "edit"}),
                &json!({"userCollections": "delete"}),
                &json!({"userCollections": "create"}),
            ]
        );
        let both = data_wide_caller(&["VIEW_ALL", "MODIFY_ALL"], &[]);
        assert_eq!(bound_delegated(&set, &catalog(), &Owned::default(), &both), Vec::new());
        // A read alone needs only the read-wide permission.
        let read = delegated(json!({"userCollections": {"actions": ["read"]}}));
        let viewer = data_wide_caller(&["VIEW_ALL"], &[]);
        assert_eq!(
            bound_delegated(&read, &catalog(), &Owned::default(), &viewer),
            Vec::new()
        );
        // An object grant on a collection is no substitute: the grant covers collections to come.
        let objects_only = caller(&[], &[("invoices", READ)], &[]);
        assert_eq!(
            codes(&bound_delegated(&read, &catalog(), &Owned::default(), &objects_only)),
            vec![("CONSENT_EXCEEDS_CALLER", pointer)]
        );
        // No resolution finding: it names no permission, collection or field.
        assert_eq!(check_delegated(&set, &catalog()), Vec::new());
        // The consent entry.
        let manifest = json!({"permissions": {"delegated": {"userCollections": {"actions": ["read", "edit"]}}}});
        let listed = delegated_consent(&manifest, true, &catalog(), &Owned::default()).unwrap();
        assert_eq!(
            listed["userCollections"],
            json!({
                "kind": "userCollections",
                "actions": ["read", "edit"],
                "dataWide": true,
                "disclosure": "This module may use these record actions on every collection of this workspace that is \
                    not a system collection, including collections created later, for each signed-in caller, never \
                    beyond what the caller may do.",
            })
        );
        let without = json!({"permissions": {"delegated": {"system": ["VIEW_ALL"]}}});
        let plain = delegated_consent(&without, true, &catalog(), &Owned::default()).unwrap();
        assert!(plain.get("userCollections").is_none());
        // Stored in the fixed order, read back, and absent when none is declared (digests kept).
        let value = stored(&set);
        assert_eq!(
            value["userCollections"],
            json!({"actions": ["read", "create", "edit", "delete"]})
        );
        assert_eq!(
            of_stored(&value).user_collection_words(),
            vec!["read", "create", "edit", "delete"]
        );
        assert!(
            stored(&delegated(json!({"system": ["VIEW_ALL"]})))
                .get("userCollections")
                .is_none()
        );
        assert!(set.names().contains("userCollections:read,create,edit,delete"));
    }

    /// Kn-dev spec p5/16 C6: `directActions` is allowed only in `permissions.delegated`: the
    /// manifest refuses it under `permissions`, a principal's own grants never read it, and the
    /// stored delegated grants keep it, so the delegation profile gets `delegatedDirectActions`.
    #[test]
    fn direct_actions_only_delegated() {
        let manifest = |permissions: Value| {
            json!({
                "protocolVersion": 2,
                "id": "acme-example",
                "version": "1.0.0",
                "name": "Example",
                "tier": "tenant",
                "package": {
                    "path": "kn-package.json",
                    "sha256": "5b0f1e0a3c7d2b9e8f4a6c1d0e9b8a7f6e5d4c3b2a1908f7e6d5c4b3a2918070",
                },
                "permissions": permissions,
            })
        };
        let check = |document: &Value| {
            crate::manifest::check(&serde_json::to_vec(document).unwrap(), crate::manifest::Source::Fetched)
        };
        let own = manifest(json!({"directActions": true}));
        let problems = check(&own).unwrap_err();
        assert!(
            problems.iter().any(|p| matches!(
                p,
                crate::manifest::Problem::Invalid { pointer, constraint, .. }
                    if pointer == "/permissions/directActions" && *constraint == "additionalProperties"
            )),
            "{problems:?}"
        );
        assert!(!declared(&own).direct_actions);
        let delegated_only = manifest(json!({"delegated": {"directActions": true}}));
        assert!(check(&delegated_only).is_ok());
        assert!(!declared(&delegated_only).direct_actions);
        let grants = declared_delegated(&delegated_only);
        assert!(grants.direct_actions);
        assert!(grants.system.is_empty(), "it is no permission");
        assert!(grants.names().contains("directActions"));
        let stored_grants = stored(&grants);
        assert_eq!(stored_grants["directActions"], json!(true));
        assert_eq!(stored_grants["system"], json!(["API_ACCESS"]));
        assert!(of_stored(&stored_grants).direct_actions);
        // `false` and absence are the same: no entry, so every other stored attribute is unchanged.
        let off = declared_delegated(&manifest(json!({"delegated": {"directActions": false}})));
        assert!(!off.direct_actions);
        assert!(stored(&off).get("directActions").is_none());
    }

    /// Kn-dev spec p5/14 C5: `userCollections` is allowed only in `permissions.delegated`: the
    /// manifest refuses it under `permissions`, and a principal's own grants never read it.
    #[test]
    fn user_collections_only_delegated() {
        let manifest = |permissions: Value| {
            json!({
                "protocolVersion": 2,
                "id": "acme-example",
                "version": "1.0.0",
                "name": "Example",
                "tier": "tenant",
                "package": {
                    "path": "kn-package.json",
                    "sha256": "5b0f1e0a3c7d2b9e8f4a6c1d0e9b8a7f6e5d4c3b2a1908f7e6d5c4b3a2918070",
                },
                "permissions": permissions,
            })
        };
        let check = |document: &Value| {
            crate::manifest::check(&serde_json::to_vec(document).unwrap(), crate::manifest::Source::Fetched)
        };
        let own = manifest(json!({"userCollections": {"actions": ["read"]}}));
        let problems = check(&own).unwrap_err();
        assert!(
            problems.iter().any(|p| matches!(
                p,
                crate::manifest::Problem::Invalid { pointer, constraint, .. }
                    if pointer == "/permissions/userCollections" && *constraint == "additionalProperties"
            )),
            "{problems:?}"
        );
        assert!(declared(&own).user_collections.is_empty());
        let delegated_only = manifest(json!({"delegated": {"userCollections": {"actions": ["read", "create"]}}}));
        assert!(check(&delegated_only).is_ok());
        assert!(declared(&delegated_only).user_collections.is_empty());
        assert_eq!(
            declared_delegated(&delegated_only).user_collections,
            vec![RecordAction::Read, RecordAction::Create]
        );
        // The shape: one to four distinct actions.
        for bad in [
            json!({"actions": []}),
            json!({"actions": ["read", "read"]}),
            json!({"actions": ["share"]}),
            json!({}),
        ] {
            let document = manifest(json!({"delegated": {"userCollections": bad}}));
            assert!(check(&document).is_err(), "{bad}");
        }
    }

    /// Kn-dev spec p5/14 C5: bounds (c) and (d) of spec p4/03 C9 do not apply to
    /// `userCollections`: an admin with a field hidden from them may consent, since each field's
    /// visibility is decided on the caller's side of every request. An object grant on that
    /// collection still needs the field restricted.
    #[test]
    fn a_hidden_field_does_not_block_consent() {
        let admin = data_wide_caller(
            &["VIEW_ALL", "MODIFY_ALL"],
            &[
                ("invoices", "total", Seen::Hidden),
                ("invoices", "label", Seen::ReadOnly),
            ],
        );
        let set = delegated(json!({"userCollections": {"actions": ["read", "create", "edit", "delete"]}}));
        assert_eq!(bound_delegated(&set, &catalog(), &Owned::default(), &admin), Vec::new());
        let objects = delegated(json!({
            "userCollections": {"actions": ["read"]},
            "objects": [{"collection": "invoices", "actions": ["read"]}],
        }));
        assert_eq!(
            codes(&bound_delegated(&objects, &catalog(), &Owned::default(), &admin)),
            vec![("CONSENT_EXCEEDS_CALLER", Some("/permissions/delegated/fields"))]
        );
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
