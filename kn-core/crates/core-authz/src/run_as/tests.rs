use std::collections::{BTreeMap, BTreeSet};

use kn_db::TenantId;
use uuid::Uuid;

use super::covers;
use crate::access::{Action, CatalogEntry, CollectionAccess, Crud};
use crate::compiler::{CollectionInput, Input, ProfileInput};
use crate::snapshot::Generation;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn collection(n: u128, system: bool, permissions: Option<Vec<String>>) -> CollectionInput {
    CollectionInput {
        id: id(n),
        access: CollectionAccess {
            name: format!("c{n}"),
            system,
            read_only: false,
            read_permission: permissions.clone(),
            write_permission: permissions,
            create_permission: None,
            writers: None,
        },
        owner: None,
        config: false,
        closed: false,
    }
}

/// Collection 1 is data, readable through `VIEW_ALL_DATA`; collection 2 a system collection that
/// needs `MANAGE_WORKFLOWS`.
fn input() -> Input {
    Input {
        tenant: TenantId::generate(),
        generation: Generation::new(1).unwrap(),
        profiles: BTreeMap::new(),
        catalog: vec![CatalogEntry {
            name: "VIEW_ALL_DATA".into(),
            platform_only: false,
            data_actions: BTreeSet::from([Action::Read]),
            copies: Vec::new(),
        }],
        collections: vec![
            collection(1, false, None),
            collection(2, true, Some(vec!["MANAGE_WORKFLOWS".into()])),
        ],
        fields: BTreeMap::new(),
        field_rows: Vec::new(),
        guest_profile: None,
        module_routes: Vec::new(),
    }
}

fn profile(permissions: &[&str], objects: &[(u128, Crud)], hidden: &[u128], read_only: &[u128]) -> ProfileInput {
    ProfileInput {
        permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
        objects: objects.iter().map(|(c, crud)| (id(*c), *crud)).collect(),
        field_grants: BTreeMap::new(),
        hidden_fields: hidden.iter().map(|f| id(*f)).collect(),
        read_only_fields: read_only.iter().map(|f| id(*f)).collect(),
        user_collections: Crud::default(),
        direct_actions: std::collections::BTreeSet::new(),
        read_only: std::collections::BTreeSet::new(),
    }
}

const READ: Crud = Crud {
    create: false,
    read: true,
    edit: false,
    delete: false,
};

/// Spec p3/06 C17 (c): one comparison over system permissions, what each profile may do on each
/// collection (an object grant or a permission that grants the action), and field visibility; a
/// profile always covers itself.
#[test]
fn a_writer_covers_a_target_only_with_every_grant() {
    let input = input();
    let admin = profile(&["MANAGE_WORKFLOWS", "VIEW_ALL_DATA"], &[], &[], &[]);
    let member = profile(&["MANAGE_WORKFLOWS"], &[(1, READ)], &[10], &[11]);
    assert!(
        covers(&input, &admin, &member),
        "VIEW_ALL_DATA reads what the object grant reads"
    );
    assert!(covers(&input, &member, &member));
    assert!(!covers(&input, &member, &admin), "VIEW_ALL_DATA missing");

    let no_object = profile(&["MANAGE_WORKFLOWS"], &[], &[], &[]);
    assert!(!covers(&input, &no_object, &member), "collection 1 read missing");
    let no_system = profile(&[], &[(1, READ)], &[10], &[11]);
    assert!(
        !covers(&input, &no_system, &member),
        "collection 2 needs MANAGE_WORKFLOWS"
    );
    let field_hidden = profile(&["MANAGE_WORKFLOWS"], &[(1, READ)], &[10, 11], &[]);
    assert!(
        !covers(&input, &field_hidden, &member),
        "field 11 is read only for the target"
    );
    let field_read_only = profile(&["MANAGE_WORKFLOWS"], &[(1, READ)], &[10], &[11, 12]);
    assert!(
        !covers(&input, &field_read_only, &member),
        "field 12 is visible for the target"
    );
    let wider = profile(&["MANAGE_WORKFLOWS"], &[(1, READ)], &[], &[10]);
    assert!(
        covers(&input, &wider, &member),
        "read only where the target is hidden is more"
    );
}
