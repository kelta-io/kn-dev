#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::hooks::{StoredRead, Trigger};
use core_model::package::{CORE_FILES, CORE_VERSION};
use kn_db::TenantId;
use uuid::Uuid;

use super::*;
use crate::access::{CatalogEntry, CollectionAccess, Crud};
use crate::compiler::{CollectionInput, FieldRow, Input, ProfileInput};
use crate::snapshot::Generation;

fn users() -> Collection {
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
    registry.get("users").unwrap().clone()
}

struct World {
    input: Input,
    served: BTreeMap<Uuid, Collection>,
    profile: Uuid,
    ids: BTreeMap<String, Uuid>,
}

fn world() -> World {
    let collection = users();
    let collection_id = Uuid::now_v7();
    let profile = Uuid::now_v7();
    let ids: BTreeMap<String, Uuid> = collection
        .fields
        .iter()
        .map(|field| (field.name().to_owned(), Uuid::now_v7()))
        .collect();
    let field_rows = ids
        .iter()
        .map(|(name, id)| FieldRow {
            id: *id,
            collection: collection_id,
            name: name.clone(),
            active: true,
        })
        .collect();
    let objects = BTreeMap::from([(
        collection_id,
        Crud {
            create: true,
            read: true,
            edit: true,
            delete: true,
        },
    )]);
    let catalog = vec![CatalogEntry {
        name: "VIEW_LOG".into(),
        platform_only: false,
        data_actions: BTreeSet::new(),
        copies: vec!["users.email".into()],
    }];
    let collections = vec![CollectionInput {
        id: collection_id,
        access: CollectionAccess {
            name: "users".into(),
            system: true,
            read_only: false,
            read_permission: None,
            write_permission: None,
            create_permission: None,
            writers: None,
        },
        owner: None,
        config: false,
        closed: false,
    }];
    let profiles = BTreeMap::from([(
        profile,
        ProfileInput {
            permissions: BTreeSet::from(["VIEW_LOG".to_owned()]),
            objects,
            field_grants: BTreeMap::new(),
            hidden_fields: BTreeSet::new(),
            read_only_fields: BTreeSet::new(),
            user_collections: Crud::default(),
            direct_actions: std::collections::BTreeSet::new(),
            read_only: std::collections::BTreeSet::new(),
        },
    )]);
    World {
        input: Input {
            tenant: TenantId::generate(),
            generation: Generation::new(1).unwrap(),
            profiles,
            catalog,
            collections,
            fields: BTreeMap::new(),
            field_rows,
            guest_profile: None,
            module_routes: Vec::new(),
        },
        served: BTreeMap::from([(collection_id, collection)]),
        profile,
        ids,
    }
}

impl World {
    fn grant(&mut self, name: &str, visibility: Visibility) {
        let id = self.ids[name];
        self.input
            .profiles
            .get_mut(&self.profile)
            .unwrap()
            .field_grants
            .insert(id, visibility);
    }

    fn compile(&mut self, reads: &[StoredRead]) -> FieldAccess {
        let closure = BTreeMap::from([("users".to_owned(), reads.to_vec())]);
        let table = compile(&mut self.input, &self.served, &closure).unwrap();
        table.profile(self.profile).unwrap().access("users")
    }
}

/// R1: an absent grant is `VISIBLE`, so nothing is stored for an unrestricted profile.
#[test]
fn no_grant_means_visible() {
    let access = world().compile(&[]);
    assert!(access.is_open());
    assert_eq!(access.visibility("email"), Visibility::Visible);
}

/// §1: the worked example of the stored-value closure. Hidden `email` makes `username` read-only,
/// and `email` stays hidden.
#[test]
fn a_hook_reading_a_hidden_field_closes_its_trigger() {
    let mut world = world();
    world.grant("email", Visibility::Hidden);
    let read = StoredRead::new(Trigger::Field("username".into()), "users", "email");
    let access = world.compile(&[read]);
    assert_eq!(access.visibility("username"), Visibility::ReadOnly);
    assert_eq!(access.visibility("email"), Visibility::Hidden);
}

/// §1: hidden `status` closes updates, not creates.
#[test]
fn any_update_closes_updates_only() {
    let mut world = world();
    world.grant("status", Visibility::Hidden);
    let access = world.compile(&[StoredRead::new(Trigger::AnyUpdate, "users", "status")]);
    let entry = access.admission(true);
    assert!(entry.closes(core_metadata::admission::Write::Update));
    assert!(!entry.closes(core_metadata::admission::Write::Create));
}

/// §1: a declared read of a field the caller can read closes nothing.
#[test]
fn a_readable_stored_field_closes_nothing() {
    let read = StoredRead::new(Trigger::AnyUpdate, "users", "status");
    assert!(world().compile(&[read]).is_open());
}

/// §1: no READ on the stored field's collection counts as hidden.
#[test]
fn no_read_on_the_stored_collection_counts_as_hidden() {
    let mut world = world();
    let read = StoredRead::new(Trigger::Delete, "profiles", "name");
    assert!(world.compile(&[read]).admission(true).closes_delete());
}

/// Derived restrictions feed Cedar's sets, so the table and the policies agree (N10).
#[test]
fn derived_restrictions_reach_the_cedar_sets() {
    let mut world = world();
    world.grant("email", Visibility::Hidden);
    world.compile(&[StoredRead::new(Trigger::Field("username".into()), "users", "email")]);
    let profile = &world.input.profiles[&world.profile];
    assert!(profile.hidden_fields.contains(&world.ids["email"]));
    assert!(profile.read_only_fields.contains(&world.ids["username"]));
}

/// N20: an explicit `HIDDEN` on a copied field loses the permission, and only that.
#[test]
fn hiding_a_copied_field_loses_the_permission() {
    let mut world = world();
    world.grant("email", Visibility::ReadOnly);
    world.compile(&[]);
    assert!(world.input.profiles[&world.profile].permissions.contains("VIEW_LOG"));
    world.grant("email", Visibility::Hidden);
    world.compile(&[]);
    assert!(!world.input.profiles[&world.profile].permissions.contains("VIEW_LOG"));
}

/// N20: a listed name that resolves to no field counts as hidden.
#[test]
fn an_unresolved_copy_counts_as_hidden() {
    let known = BTreeSet::from(["users.email".to_owned()]);
    assert!(copies_lost(&["users.gone".to_owned()], &known, &BTreeSet::new()));
    assert!(!copies_lost(&["users.email".to_owned()], &known, &BTreeSet::new()));
    assert!(copies_lost(&["users.email".to_owned()], &known, &known));
}

/// Spec p2/27: a rollup is hidden with its aggregated field, a filter field or its child.
#[test]
fn rollup_needs_its_sources() {
    let mut world = world();
    let spec = serde_json::from_value(serde_json::json!({
        "childCollection": "users",
        "relationshipField": "manager",
        "function": "MAX",
        "field": "email",
        "filter": [{"field": "status", "op": "eq", "value": "ACTIVE"}],
    }))
    .unwrap();
    let served = world.served.values_mut().next().unwrap();
    let field = served
        .fields
        .iter_mut()
        .find(|field| field.name() == "username")
        .unwrap();
    field.spec.rollup = Some(spec);

    assert_eq!(world.compile(&[]).visibility("username"), Visibility::Visible);
    world.grant("status", Visibility::Hidden);
    assert_eq!(world.compile(&[]).visibility("username"), Visibility::Hidden);
    world.grant("status", Visibility::Visible);
    world.grant("email", Visibility::Hidden);
    assert_eq!(world.compile(&[]).visibility("username"), Visibility::Hidden);
    world.grant("email", Visibility::Visible);
    let objects = &mut world.input.profiles.get_mut(&world.profile).unwrap().objects;
    objects.values_mut().next().unwrap().read = false;
    world.input.collections[0].access.system = false;
    assert_eq!(world.compile(&[]).visibility("username"), Visibility::Hidden);
}

/// Kn-dev spec p8/40 R46: a formula field is hidden with any field on its paths, whatever stands
/// before the path in its expression, and with the target collection.
#[test]
fn closure_crosses_a_path() {
    let mut world = world();
    let (id, users) = world
        .served
        .iter()
        .next()
        .map(|(id, users)| (*id, users.clone()))
        .unwrap();
    let formula = |collection: &mut Collection, name: &str, expression: &str| {
        let field = collection.fields.iter_mut().find(|field| field.name() == name).unwrap();
        field.spec.formula = Some(core_model::FormulaSpec {
            expression: expression.to_owned(),
            return_type: core_model::FormulaReturnType::Text,
        });
        field.entry.computed = true;
    };
    let mut reading = users;
    formula(&mut reading, "username", "IF(true, 'x', managerId.email)");
    formula(&mut reading, "firstName", "username");
    world.served.insert(id, reading);
    let seen = |world: &mut World| {
        let access = world.compile(&[]);
        ["username", "firstName", "managerId"].map(|name| access.visibility(name))
    };
    let (open, shut) = (Visibility::Visible, Visibility::Hidden);
    assert_eq!(seen(&mut world), [open, open, open]);
    world.grant("email", shut);
    assert_eq!(seen(&mut world), [shut, shut, open], "the end");
    world.grant("email", open);
    world.grant("managerId", shut);
    assert_eq!(seen(&mut world), [shut, shut, shut], "the reference");
    world.grant("managerId", open);
    let objects = &mut world.input.profiles.get_mut(&world.profile).unwrap().objects;
    objects.values_mut().next().unwrap().read = false;
    world.input.collections[0].access.system = false;
    assert_eq!(seen(&mut world)[..2], [shut, shut], "the target collection");
}

/// An inactive row resolves to nothing, so its grant is ignored.
#[test]
fn an_inactive_field_row_is_ignored() {
    let mut world = world();
    let id = world.ids["email"];
    world.grant("email", Visibility::Hidden);
    for row in &mut world.input.field_rows {
        if row.id == id {
            row.active = false;
        }
    }
    assert!(world.compile(&[]).is_open());
}

#[test]
fn readable_drops_hidden_and_server_only() {
    let mut world = world();
    world.grant("email", Visibility::Hidden);
    let collection = world.served.values().next().unwrap().clone();
    let readable = world.compile(&[]).readable(&collection);
    assert!(!readable.contains("email"));
    assert!(readable.contains("firstName"));
    for field in collection.fields.iter().filter(|field| field.spec.server_only) {
        assert!(!readable.contains(field.name()));
    }
}

/// N10: every field's `FieldAccess` equals direct Cedar evaluation, derived restrictions included.
#[test]
fn field_access_agrees_with_cedar() {
    let mut world = world();
    world.grant("email", Visibility::Hidden);
    world.grant("firstName", Visibility::ReadOnly);
    let read = StoredRead::new(Trigger::Field("username".into()), "users", "email");
    let access = world.compile(&[read]);
    let compiled = crate::compiler::Compiled::compile(&world.input).unwrap();
    let principal = core_identity_data::me::Principal {
        tenant_id: world.input.tenant,
        user_id: Uuid::now_v7(),
        email: Some("member@example.test".into()),
        user_type: "INTERNAL".into(),
        status: "ACTIVE".into(),
        status_changed_at: jiff::Timestamp::UNIX_EPOCH,
        retired_at: None,
        email_verified_at: None,
        profile_id: Some(world.profile),
        profile_name: None,
        display_name: "Member".into(),
        system_permissions: BTreeMap::new(),
        platform_admin: false,
        delegation: None,
        read_only_system: std::collections::BTreeSet::new(),
        read_intent: false,
        staff: None,
        credential: None,
        assignment: None,
    };
    for (name, id) in &world.ids {
        let visibility = access.visibility(name);
        assert_eq!(
            compiled.field_allowed(&principal, *id, false).unwrap(),
            visibility != Visibility::Hidden,
            "read {name}"
        );
        assert_eq!(
            compiled.field_allowed(&principal, *id, true).unwrap(),
            visibility == Visibility::Visible,
            "write {name}"
        );
    }
}

/// Kn-dev spec p8/13 R13: a condition over a hidden field makes its field read-only and its row
/// unread, a `fields` write that sends such a condition is refused, and a hidden conditional field
/// makes what its condition reads read-only.
#[test]
fn condition_source_hidden_refuses_write() {
    let mut world = world();
    let served = world.served.values_mut().next().unwrap();
    served
        .fields
        .iter_mut()
        .find(|field| field.name() == "username")
        .unwrap()
        .applicable_when = Some("ISBLANK(email)".to_owned());
    let owner = served.clone();
    assert!(world.compile(&[]).is_open());

    world.grant("email", Visibility::Hidden);
    let closure = BTreeMap::from([("users".to_owned(), Vec::new())]);
    let table = compile(&mut world.input, &world.served, &closure).unwrap();
    let fields = table.profile(world.profile).unwrap();
    assert_eq!(fields.access("users").visibility("username"), Visibility::ReadOnly);
    assert!(fields.removed_rows().contains(&world.ids["username"]));
    let sent = |condition: &str| -> core_metadata::store::Record {
        serde_json::from_value(serde_json::json!({"applicableWhen": condition})).unwrap()
    };
    assert!(condition_refused(fields, &owner, Some(&sent("ISBLANK(email)"))));
    assert!(condition_refused(
        fields,
        &owner,
        Some(&sent("NOT ISBLANK(email) AND ("))
    ));
    assert!(!condition_refused(fields, &owner, Some(&sent("ISBLANK(status)"))));
    assert!(!condition_refused(fields, &owner, None));

    world.grant("email", Visibility::Visible);
    world.grant("username", Visibility::Hidden);
    let access = world.compile(&[]);
    assert_eq!(access.visibility("email"), Visibility::ReadOnly);
    assert_eq!(access.visibility("status"), Visibility::Visible);
}
