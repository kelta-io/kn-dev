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
        profile_id: Some(profile),
        profile_name: None,
        display_name: "Caller".into(),
        system_permissions: BTreeMap::new(),
        platform_admin,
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
        },
        owner: None,
        config: false,
        closed: false,
        writers,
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
    changed.collections[0].writers = None;
    assert_ne!(
        Compiled::compile(&changed).unwrap().metadata().input_hash,
        compiled.metadata().input_hash
    );
}
