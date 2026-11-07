#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use serde_json::json;

use super::*;
use crate::testing::{World, map, node};

fn accounts() -> World {
    let mut world = World::new();
    world.collection("accounts");
    world.field("accounts", "name", "STRING");
    world
}

fn actions(plan: &Plan) -> Vec<(Action, String)> {
    plan.steps.iter().map(|s| (s.action, s.node.to_string())).collect()
}

/// An exported tree plans empty, in both modes.
#[test]
fn defaults_do_not_plan_updates() {
    let world = accounts();
    assert!(world.plan(world.exported(), Mode::Full).unwrap().is_empty());
    assert!(world.plan(world.exported(), Mode::Merge).unwrap().is_empty());
    // An authored file that omits the default still plans nothing.
    let mut tree = world.exported();
    tree.get_mut(&node("collections", "accounts"))
        .unwrap()
        .remove("ownerScope");
    assert!(world.plan(tree, Mode::Full).unwrap().is_empty());
}

#[test]
fn hook_filled_omission_keeps_stored() {
    let mut world = accounts();
    world.set("fields", "accounts.name", "fieldOrder", json!(7));
    let mut tree = world.exported();
    tree.get_mut(&node("fields", "accounts.name"))
        .unwrap()
        .remove("fieldOrder");
    assert!(world.plan(tree, Mode::Merge).unwrap().is_empty());
}

#[test]
fn a_missing_item_is_a_delete_in_full_only() {
    let world = accounts();
    let mut tree = world.exported();
    tree.remove(&node("fields", "accounts.name"));
    let plan = world.plan(tree.clone(), Mode::Full).unwrap();
    assert_eq!(plan.steps[0].action, Action::Delete);
    assert!(plan.steps[0].destructive);
    assert_eq!(plan.steps[0].ddl[0].op, "DropColumn");
    assert!(world.plan(tree, Mode::Merge).unwrap().is_empty());
}

#[test]
fn alias_of_a_stored_type_is_not_a_replace() {
    let world = accounts();
    let entry = world
        .types
        .registry()
        .catalog()
        .entries()
        .find(|e| e.key == "STRING")
        .unwrap();
    let Some(alias) = entry.aliases.as_ref().and_then(|a| a.first()).cloned() else {
        return;
    };
    let mut tree = world.exported();
    tree.get_mut(&node("fields", "accounts.name"))
        .unwrap()
        .insert("fieldType".into(), json!(alias));
    assert!(world.plan(tree, Mode::Merge).unwrap().is_empty());
}

#[test]
fn a_changed_type_is_a_replace_with_both_ddls() {
    let world = accounts();
    let mut tree = world.exported();
    tree.get_mut(&node("fields", "accounts.name"))
        .unwrap()
        .insert("fieldType".into(), json!("INTEGER"));
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert_eq!(plan.steps[0].action, Action::Replace);
    assert!(plan.steps[0].destructive);
    let ops: Vec<&str> = plan.steps[0].ddl.iter().map(|d| d.op.as_str()).collect();
    assert_eq!(ops.first(), Some(&"DropColumn"));
    assert!(ops.contains(&"AddColumn"));
    assert!(matches!(plan.ops[0], Op::Remove { .. }));
    assert!(matches!(plan.ops[1], Op::Create { .. }));
}

fn with_grant() -> World {
    let mut world = accounts();
    let profile = world.row("profiles", "sales", json!({"name": "sales"}));
    let field = world.id("fields", "accounts.name");
    world.row(
        "profile-field-permissions",
        "sales:accounts.name",
        json!({"profileId": profile.to_string(), "fieldId": field.to_string(), "visibility": "HIDDEN"}),
    );
    world
}

fn retype(tree: &mut BTreeMap<NodeId, Map<String, Value>>) {
    tree.get_mut(&node("fields", "accounts.name"))
        .unwrap()
        .insert("fieldType".into(), json!("INTEGER"));
}

fn grant_of(world: &World) -> NodeId {
    world
        .snapshot()
        .of_type("profile-field-permissions")
        .next()
        .unwrap()
        .node
        .clone()
}

#[test]
fn replace_keeps_tree_held_grants() {
    let world = with_grant();
    let grant = grant_of(&world);
    let mut tree = world.exported();
    retype(&mut tree);
    let plan = world.plan(tree, Mode::Merge).unwrap();
    let step = plan.steps.iter().find(|s| s.node == grant).unwrap();
    assert_eq!(step.action, Action::Replace);
    let order: Vec<&NodeId> = plan
        .ops
        .iter()
        .filter_map(|o| match o {
            Op::Create { node, .. } => Some(node),
            _ => None,
        })
        .collect();
    assert_eq!(order.len(), 2, "the field, then its grant");
    assert_eq!(order[1], &grant);
}

#[test]
fn merge_replace_refuses_unnamed_cascade_member() {
    let world = with_grant();
    let grant = grant_of(&world);
    let mut tree = world.exported();
    tree.remove(&grant);
    retype(&mut tree);
    let refused = world.plan(tree, Mode::Merge).unwrap_err();
    assert!(matches!(refused, PlanError::InUse { dependants, .. } if dependants == vec![grant]));
}

#[test]
fn package_cascade_member_refuses_replace() {
    let mut world = with_grant();
    let grant = grant_of(&world);
    let key = grant.key.clone();
    world.package("profile-field-permissions", "sales:accounts.name", "core", false);
    let mut tree = world.exported();
    assert!(!tree.contains_key(&node("profile-field-permissions", &key)));
    retype(&mut tree);
    let refused = world.plan(tree, Mode::Full).unwrap_err();
    assert!(matches!(refused, PlanError::InUse { .. }));
}

#[test]
fn replace_of_public_reference_is_refused() {
    let mut world = accounts();
    let id = world.field("accounts", "owner", "LOOKUP");
    let _ = id;
    world.set("fields", "accounts.owner", "referenceTarget", json!("users"));
    let mut tree = world.exported();
    tree.get_mut(&node("fields", "accounts.owner"))
        .unwrap()
        .insert("fieldType".into(), json!("STRING"));
    let refused = world.plan(tree, Mode::Merge).unwrap_err();
    assert_eq!(refused, PlanError::ReplacePublic(node("fields", "accounts.owner")));
}

#[test]
fn deferred_drop_pulls_its_parent_table() {
    let mut world = World::new();
    world.collection("orders");
    world.collection("order_lines");
    world.field("orders", "owner", "LOOKUP");
    world.set("fields", "orders.owner", "referenceTarget", json!("users"));
    world.lookup("order_lines", "order", "orders");
    world.field("order_lines", "owner", "LOOKUP");
    world.set("fields", "order_lines.owner", "referenceTarget", json!("users"));
    let plan = world
        .plan(
            BTreeMap::from([(node("collections", "z"), map(json!({"name": "z", "displayName": "z"})))]),
            Mode::Full,
        )
        .unwrap();
    assert!(plan.public.tables.contains("orders"));
    assert!(plan.public.tables.contains("order_lines"));
}

#[test]
fn removal_order_child_sorts_before_parent() {
    let mut world = World::new();
    world.collection("orders");
    world.collection("order_lines");
    world.lookup("order_lines", "order", "orders");
    let plan = world
        .plan(
            BTreeMap::from([(node("collections", "z"), map(json!({"name": "z", "displayName": "z"})))]),
            Mode::Full,
        )
        .unwrap();
    let removed: Vec<String> = plan
        .ops
        .iter()
        .filter_map(|o| match o {
            Op::Remove { node, .. } => Some(node.to_string()),
            _ => None,
        })
        .collect();
    let lines = removed.iter().position(|n| n.contains("order_lines")).unwrap();
    let orders = removed.iter().position(|n| n.contains("'orders'")).unwrap();
    assert!(lines < orders, "{removed:?}");
}

#[test]
fn mutual_references_promote_a_field() {
    let mut world = World::new();
    world.collection("accounts");
    world.collection("contacts");
    world.lookup("accounts", "primary_contact", "contacts");
    world.lookup("contacts", "account", "accounts");
    let plan = world
        .plan(
            BTreeMap::from([(node("collections", "z"), map(json!({"name": "z", "displayName": "z"})))]),
            Mode::Full,
        )
        .unwrap();
    let first = plan
        .ops
        .iter()
        .find_map(|o| match o {
            Op::Remove { node, .. } => Some(node.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(first, node("fields", "accounts.primary_contact"));
    assert!(
        plan.steps
            .iter()
            .any(|s| s.node == first && s.ddl.iter().any(|d| d.op == "DropColumn"))
    );
}

#[test]
fn order_and_deferred() {
    let world = World::new();
    let tree = BTreeMap::from([
        (
            node("collections", "accounts"),
            map(json!({"name": "accounts", "displayName": "a", "displayFieldId": "accounts.name"})),
        ),
        (
            node("fields", "accounts.name"),
            map(json!({"collectionId": "accounts", "name": "name", "fieldType": "STRING"})),
        ),
    ]);
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert_eq!(
        actions(&plan),
        vec![
            (Action::Create, "collections 'accounts'".to_owned()),
            (Action::Create, "fields 'accounts.name'".to_owned())
        ]
    );
    let Op::Create { body, .. } = &plan.ops[0] else {
        panic!()
    };
    assert!(!body.contains_key("displayFieldId"));
    assert!(matches!(&plan.ops[2], Op::Update { body, .. } if body.contains_key("displayFieldId")));
}

#[test]
fn deferred_edge_is_never_replace_on_change() {
    let world = accounts();
    let graph = &world.snapshot().graph;
    assert!(graph.deferred().iter().all(|e| !e.replace_on_change));
}

#[test]
fn a_display_field_repoints_and_the_old_field_goes() {
    let mut world = accounts();
    world.field("accounts", "title", "STRING");
    let display = world.id("fields", "accounts.name").to_string();
    world.set("collections", "accounts", "displayFieldId", json!(display));
    let mut tree = world.exported();
    tree.remove(&node("fields", "accounts.name"));
    tree.get_mut(&node("collections", "accounts"))
        .unwrap()
        .insert("displayFieldId".into(), json!("accounts.title"));
    let plan = world.plan(tree, Mode::Full).unwrap();
    assert!(matches!(&plan.ops[0], Op::Update { node, .. } if node.kind == "collections"));
    assert!(matches!(&plan.ops[1], Op::Remove { .. }));
}

#[test]
fn a_delete_in_use_is_refused() {
    let mut world = accounts();
    let display = world.id("fields", "accounts.name").to_string();
    world.set("collections", "accounts", "displayFieldId", json!(display));
    let mut tree = world.exported();
    tree.remove(&node("fields", "accounts.name"));
    assert!(matches!(
        world.plan(tree, Mode::Full).unwrap_err(),
        PlanError::InUse { .. }
    ));
}

#[test]
fn an_unresolved_reference_is_refused() {
    let world = World::new();
    let tree = BTreeMap::from([(
        node("fields", "ghost.name"),
        map(json!({"collectionId": "ghost", "name": "name", "fieldType": "STRING"})),
    )]);
    assert!(matches!(
        world.plan(tree, Mode::Merge).unwrap_err(),
        PlanError::Unresolved(_)
    ));
}

#[test]
fn early_delete_frees_quota_and_column() {
    let world = accounts();
    let mut tree = world.exported();
    tree.remove(&node("fields", "accounts.name"));
    tree.insert(
        node("fields", "accounts.title"),
        map(json!({"collectionId": "accounts", "name": "title", "fieldType": "STRING"})),
    );
    let plan = world.plan(tree, Mode::Full).unwrap();
    assert!(matches!(&plan.ops[0], Op::Remove { .. }));
    assert!(matches!(&plan.ops[1], Op::Create { .. }));
}

fn modified_package_row(world: &mut World, package: &str) -> NodeId {
    world.row("profiles", "sales", json!({"name": "sales"}));
    world.package("profiles", "sales", package, true);
    node("profiles", "sales")
}

#[test]
fn reset_returns_package_content() {
    let mut world = accounts();
    let row = modified_package_row(&mut world, "core");
    world.packages.0.insert(
        row.clone(),
        Packaged {
            form: map(json!({"name": "sales", "description": "packaged"})),
            package: "core".into(),
            version: "1.0.0".into(),
        },
    );
    let mut tree = world.exported();
    tree.remove(&row);
    let plan = world.plan(tree, Mode::Full).unwrap();
    assert_eq!(plan.steps[0].action, Action::Reset);
    assert!(plan.steps[0].destructive);
    assert!(!plan.steps[0].blocked);
    assert!(matches!(&plan.ops[0], Op::Reset { body, .. } if body["description"] == "packaged"));
}

#[test]
fn bundle_reset_is_blocked() {
    let mut world = accounts();
    let row = modified_package_row(&mut world, "bundle:crm");
    let mut tree = world.exported();
    tree.remove(&row);
    let plan = world.plan(tree, Mode::Full).unwrap();
    assert_eq!(plan.blocked(), vec![&row]);
    assert!(plan.ops.is_empty());
}

#[test]
fn adopted_reset_is_blocked() {
    let mut world = accounts();
    let row = modified_package_row(&mut world, "core");
    let id = world.id("profiles", "sales");
    world
        .provenance
        .get_mut(&("profiles".to_owned(), id))
        .unwrap()
        .ownership = Some(Ownership::Adopted);
    let mut tree = world.exported();
    tree.remove(&row);
    assert_eq!(world.plan(tree, Mode::Full).unwrap().blocked(), vec![&row]);
}

#[test]
fn digest_differs_across_tenants_and_ddl() {
    let mut world = accounts();
    let mut tree = world.exported();
    tree.remove(&node("fields", "accounts.name"));
    let first = world.plan(tree.clone(), Mode::Full).unwrap();
    assert_eq!(first.digest, world.plan(tree.clone(), Mode::Full).unwrap().digest);
    world.tenant = Uuid::from_u128(2);
    assert_ne!(first.digest, world.plan(tree, Mode::Full).unwrap().digest);
    let mut changed = first.steps[0].clone();
    let hashed = step_digest(&changed);
    changed.ddl.clear();
    assert_ne!(hashed, step_digest(&changed));
}

#[test]
fn count_is_outside_the_digest() {
    let world = accounts();
    let mut tree = world.exported();
    tree.remove(&node("fields", "accounts.name"));
    let plan = world.plan(tree, Mode::Full).unwrap();
    let mut counted = plan.steps[0].clone();
    counted.ddl[0].count = Some(3);
    assert_eq!(step_digest(&plan.steps[0]), step_digest(&counted));
}

struct Managed;

impl PlatformRows for Managed {
    fn row(&self, _resource: &str, _key: &str) -> Option<Value> {
        None
    }

    fn platform_managed(&self, kind: &str, _record: &Map<String, Value>) -> bool {
        kind == "profiles"
    }
}

#[test]
fn platform_exposure_rows_do_not_refuse_a_plan() {
    let mut world = accounts();
    world.row("profiles", "sales", json!({"name": "sales"}));
    let tree = world
        .snapshot_with(&Managed)
        .items
        .into_values()
        .filter(|i| i.in_tree)
        .map(|i| (i.node, i.content))
        .collect();
    assert!(world.plan_with(tree, Mode::Full, &Managed).unwrap().is_empty());
    let named = BTreeMap::from([(node("profiles", "sales"), map(json!({"name": "sales"})))]);
    assert!(matches!(
        world.plan_with(named, Mode::Merge, &Managed).unwrap_err(),
        PlanError::NotWritable(_)
    ));
}

#[test]
fn a_new_grant_on_an_existing_field_is_access() {
    let mut world = accounts();
    world.row("profiles", "sales", json!({"name": "sales"}));
    let key = format!(
        "sales{}accounts.name",
        world.types.separator("profile-field-permissions")
    );
    let tree = BTreeMap::from([(
        node("profile-field-permissions", &key),
        map(json!({"profileId": "sales", "fieldId": "accounts.name", "visibility": "HIDDEN"})),
    )]);
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert!(plan.steps[0].destructive);
    assert_eq!(plan.access[0].change, "added");
}

#[test]
fn a_grant_on_a_created_field_is_not_access() {
    let mut world = accounts();
    world.row("profiles", "sales", json!({"name": "sales"}));
    let key = format!(
        "sales{}accounts.title",
        world.types.separator("profile-field-permissions")
    );
    let tree = BTreeMap::from([
        (
            node("fields", "accounts.title"),
            map(json!({"collectionId": "accounts", "name": "title", "fieldType": "STRING"})),
        ),
        (
            node("profile-field-permissions", &key),
            map(json!({"profileId": "sales", "fieldId": "accounts.title", "visibility": "HIDDEN"})),
        ),
    ]);
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert!(plan.access.is_empty());
    assert!(!plan.destructive());
}

#[test]
fn an_owner_scope_change_is_access() {
    let world = accounts();
    let mut tree = world.exported();
    tree.get_mut(&node("collections", "accounts"))
        .unwrap()
        .insert("ownerScope".into(), json!("USER"));
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert_eq!(plan.access[0].attributes, vec!["ownerScope".to_owned()]);
    assert!(plan.steps[0].destructive);
}

fn root(name: &str, member: &str) -> Root {
    let node = self::node("collections", name);
    Root {
        members: BTreeSet::from([node.clone(), self::node("fields", member)]),
        node,
    }
}

#[test]
fn root_after_a_late_root_is_late() {
    let ordered = vec![
        root("first", "first.a"),
        root("second", "second.a"),
        root("third", "third.a"),
    ];
    let held = node("fields", "second.a");
    let late = late_roots(&ordered, &BTreeSet::from([&held]));
    assert_eq!(
        late,
        BTreeSet::from([node("collections", "second"), node("collections", "third")])
    );
    assert!(late_roots(&ordered, &BTreeSet::new()).is_empty());
}

#[test]
fn over_max_steps_is_refused_whole() {
    let mut world = accounts();
    world.max_steps = 1;
    let mut tree = world.exported();
    tree.insert(node("collections", "a"), map(json!({"name": "a", "displayName": "a"})));
    tree.insert(node("collections", "b"), map(json!({"name": "b", "displayName": "b"})));
    assert!(matches!(
        world.plan(tree, Mode::Merge).unwrap_err(),
        PlanError::Limit("config.apply.max-steps")
    ));
}

/// R37: a modified package row the tree does not name is kept on purpose, so the convergence pass
/// never compares it.
#[test]
fn keep_modified_is_not_compared() {
    let mut world = accounts();
    let row = node("profiles", "sales");
    world.row("profiles", "sales", json!({"name": "sales", "description": "edited"}));
    world.package("profiles", "sales", "core", true);
    let mut tree = world.exported();
    tree.remove(&row);
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert!(!plan.expected.contains_key(&row));
}
