//! Crate-level rule tests.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use core_identity_data::me::Principal;
use kn_db::TenantId;
use uuid::Uuid;

use crate::access::{Action, CatalogEntry, CollectionAccess, Crud};
use crate::compiler::{CollectionInput, Compiled, Input, ProfileInput};
use crate::snapshot::Generation;

fn principal(tenant: TenantId, profile: Uuid, user_type: &str, platform_admin: bool) -> Principal {
    Principal {
        tenant_id: tenant,
        user_id: Uuid::now_v7(),
        email: None,
        user_type: user_type.into(),
        status: "ACTIVE".into(),
        status_changed_at: jiff::Timestamp::UNIX_EPOCH,
        retired_at: None,
        email_verified_at: None,
        profile_id: Some(profile),
        profile_name: None,
        display_name: "Caller".into(),
        system_permissions: BTreeMap::new(),
        platform_admin,
        delegation: None,
        read_only_system: std::collections::BTreeSet::new(),
        read_intent: false,
        staff: None,
        credential: None,
        assignment: None,
    }
}

fn collection(name: &str, writers: Option<BTreeSet<Uuid>>) -> CollectionInput {
    CollectionInput {
        id: Uuid::now_v7(),
        access: CollectionAccess {
            name: name.into(),
            system: false,
            read_only: false,
            read_permission: None,
            write_permission: None,
            create_permission: None,
            writers,
        },
        owner: None,
        config: false,
        closed: false,
    }
}

fn profile(permissions: &[&str], objects: &[Uuid]) -> ProfileInput {
    let all = Crud {
        create: true,
        read: true,
        edit: true,
        delete: true,
    };
    ProfileInput {
        permissions: permissions.iter().map(|name| (*name).to_owned()).collect(),
        objects: objects.iter().map(|id| (*id, all)).collect(),
        ..ProfileInput::default()
    }
}

/// Kn-dev spec p4/12 C32: on a `writableBy: module` collection only the owning module's install
/// principals write. A profile's full object grant, `MODIFY_ALL_DATA`, a platform admin and
/// another module's principal are all clamped to read; a plain collection is untouched.
#[test]
fn writable_by_module_clamps_grants_to_read() {
    let (owner, other_module, granted, modify_all) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mirror = collection("mirror", Some(BTreeSet::from([owner])));
    // The module was uninstalled or lost its provenance: nobody writes.
    let orphan = collection("orphan", Some(BTreeSet::new()));
    let plain = collection("plain", None);
    let ids = [mirror.id, orphan.id, plain.id];
    let input = Input {
        tenant: TenantId::generate(),
        generation: Generation::new(1).unwrap(),
        profiles: BTreeMap::from([
            (owner, profile(&[], &ids)),
            (other_module, profile(&[], &ids)),
            (granted, profile(&[], &ids)),
            (modify_all, profile(&["MODIFY_ALL_DATA"], &[])),
        ]),
        catalog: vec![CatalogEntry {
            name: "MODIFY_ALL_DATA".into(),
            platform_only: false,
            data_actions: Action::ALL.into_iter().collect(),
            copies: Vec::new(),
        }],
        collections: vec![mirror.clone(), orphan.clone(), plain.clone()],
        fields: BTreeMap::new(),
        field_rows: Vec::new(),
        guest_profile: None,
        module_routes: Vec::new(),
    };
    let compiled = Compiled::compile(&input).unwrap();
    let writes = [Action::Create, Action::Edit, Action::Delete];
    let allowed = |profile: Uuid, user_type: &str, admin: bool, collection: Uuid, action: Action| {
        compiled
            .allowed(&principal(input.tenant, profile, user_type, admin), collection, action)
            .unwrap()
    };
    // The owning module's principal writes its collection.
    for action in Action::ALL {
        assert!(
            allowed(owner, "SERVICE", false, mirror.id, action),
            "owner {}",
            action.word()
        );
    }
    // Everyone else reads it and writes nothing, whatever they hold.
    for (name, profile, user_type, admin) in [
        ("another module's principal", other_module, "SERVICE", false),
        ("a profile's object grant", granted, "INTERNAL", false),
        ("MODIFY_ALL_DATA", modify_all, "INTERNAL", false),
        ("a platform admin", modify_all, "INTERNAL", true),
    ] {
        assert!(
            allowed(profile, user_type, admin, mirror.id, Action::Read),
            "{name} reads"
        );
        for action in writes {
            assert!(
                !allowed(profile, user_type, admin, mirror.id, action),
                "{name} {}",
                action.word()
            );
            assert!(
                allowed(profile, user_type, admin, plain.id, action),
                "{name} plain {}",
                action.word()
            );
        }
    }
    // Without an owning install nobody writes, the former owner included.
    for profile in [owner, granted, modify_all] {
        assert!(allowed(profile, "INTERNAL", false, orphan.id, Action::Read));
        for action in writes {
            assert!(!allowed(profile, "INTERNAL", false, orphan.id, action));
        }
    }
    // The writers are part of the bundle's input hash.
    let mut changed = input.clone();
    changed.collections[0].access.writers = None;
    assert_ne!(
        Compiled::compile(&changed).unwrap().metadata().input_hash,
        compiled.metadata().input_hash
    );
}

fn system_collection(name: &str, writers: Option<BTreeSet<Uuid>>) -> CollectionInput {
    let mut input = collection(name, writers);
    input.access.system = true;
    input
}

/// Kn-dev spec p4/13 C2: on a core-package collection `writableBy: modules` only the install
/// principals of modules write. A profile's full object grant, `MODIFY_ALL_DATA`, a platform admin
/// (and so a personal access token, which carries its user's profile) are clamped to read; a plain
/// system collection is untouched by the rule.
#[test]
fn writable_by_modules_clamps_people_to_read() {
    let (module_a, module_b, granted, modify_all) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let entitlements = system_collection(
        "user-entitlements",
        Some(crate::loader::all_module_writers(&[
            ("module-a".into(), module_a),
            ("module-b".into(), module_b),
        ])),
    );
    // No install at all: nobody writes.
    let idle = system_collection("idle-entitlements", Some(crate::loader::all_module_writers(&[])));
    let ids = [entitlements.id, idle.id];
    let input = Input {
        tenant: TenantId::generate(),
        generation: Generation::new(1).unwrap(),
        profiles: BTreeMap::from([
            (module_a, profile(&[], &ids)),
            (module_b, profile(&[], &ids)),
            (granted, profile(&[], &ids)),
            (modify_all, profile(&["MODIFY_ALL_DATA"], &[])),
        ]),
        catalog: vec![CatalogEntry {
            name: "MODIFY_ALL_DATA".into(),
            platform_only: false,
            data_actions: Action::ALL.into_iter().collect(),
            copies: Vec::new(),
        }],
        collections: vec![entitlements.clone(), idle.clone()],
        fields: BTreeMap::new(),
        field_rows: Vec::new(),
        guest_profile: None,
        module_routes: Vec::new(),
    };
    let compiled = Compiled::compile(&input).unwrap();
    let allowed = |profile: Uuid, user_type: &str, admin: bool, collection: Uuid, action: Action| {
        compiled
            .allowed(&principal(input.tenant, profile, user_type, admin), collection, action)
            .unwrap()
    };
    for (name, profile, user_type, admin) in [
        ("a profile's object grant (and a PAT)", granted, "INTERNAL", false),
        ("MODIFY_ALL_DATA", modify_all, "INTERNAL", false),
        ("a platform admin", modify_all, "INTERNAL", true),
    ] {
        assert!(
            allowed(profile, user_type, admin, entitlements.id, Action::Read),
            "{name} reads"
        );
        for action in [Action::Create, Action::Edit, Action::Delete] {
            assert!(
                !allowed(profile, user_type, admin, entitlements.id, action),
                "{name} {}",
                action.word()
            );
        }
    }
    // With no install, even a module's former principal writes nothing.
    for action in [Action::Create, Action::Edit, Action::Delete] {
        assert!(!allowed(granted, "INTERNAL", false, idle.id, action));
    }
}

/// Kn-dev spec p4/13 C2: a module's principal writes `writableBy: modules` records under the
/// object grants its consent holds, and the service-grant rule keeps those write bits (a system
/// collection keeps `read` only otherwise).
#[test]
fn writable_by_modules_admits_consented_principals() {
    let (writer, reader, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let entitlements = system_collection(
        "user-entitlements",
        Some(crate::loader::all_module_writers(&[
            ("writer".into(), writer),
            ("reader".into(), reader),
        ])),
    );
    let plain_system = system_collection("tenant-modules", None);
    let all = Crud {
        create: true,
        read: true,
        edit: true,
        delete: true,
    };
    let read_only = Crud {
        create: false,
        read: true,
        edit: false,
        delete: false,
    };
    let mut profiles: BTreeMap<Uuid, ProfileInput> = BTreeMap::new();
    for (id, crud) in [(writer, all), (reader, read_only)] {
        let mut input = ProfileInput::default();
        input.objects.insert(entitlements.id, crud);
        input.objects.insert(plain_system.id, all);
        profiles.insert(id, input);
    }
    profiles.insert(other, profile(&[], &[entitlements.id]));
    // The compile's grantable rule withholds write bits on a plain system collection and keeps
    // them on a `modules` one.
    let grantable =
        crate::service_grants::Grantable::of(&[], &BTreeSet::new(), &[entitlements.clone(), plain_system.clone()]);
    for input in profiles.values_mut() {
        grantable.withhold(input);
    }
    assert_eq!(profiles[&writer].objects[&entitlements.id], all);
    assert!(!profiles[&writer].objects[&plain_system.id].create);
    let input = Input {
        tenant: TenantId::generate(),
        generation: Generation::new(1).unwrap(),
        profiles,
        catalog: Vec::new(),
        collections: vec![entitlements.clone(), plain_system.clone()],
        fields: BTreeMap::new(),
        field_rows: Vec::new(),
        guest_profile: None,
        module_routes: Vec::new(),
    };
    let compiled = Compiled::compile(&input).unwrap();
    let allowed = |profile: Uuid, user_type: &str, action: Action| {
        compiled
            .allowed(
                &principal(input.tenant, profile, user_type, false),
                entitlements.id,
                action,
            )
            .unwrap()
    };
    for action in Action::ALL {
        assert!(allowed(writer, "SERVICE", action), "the writer {}", action.word());
    }
    assert!(allowed(reader, "SERVICE", Action::Read));
    for action in [Action::Create, Action::Edit, Action::Delete] {
        assert!(
            !allowed(reader, "SERVICE", action),
            "a read-only consent {}",
            action.word()
        );
        assert!(!allowed(other, "INTERNAL", action), "a person {}", action.word());
    }
}

/// Kn-dev spec p4/13 C2: core's cascades are not callers' writes. A cascade's member in a
/// `writableBy: modules` collection skips the bundle's decision; any other collection does not.
#[test]
fn cascades_are_not_clamped() {
    use core_model::package::{CORE_FILES, CORE_VERSION};
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    let registry = core_model::SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let mut modules = registry.get("tenant-modules").unwrap().clone();
    assert!(!crate::records::cascade_unclamped(&modules));
    modules.spec.writable_by = Some(core_model::WritableBy::Modules);
    assert!(crate::records::cascade_unclamped(&modules));
}
