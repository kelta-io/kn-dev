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

/// Kn-dev spec p2/48 R11, R15: a collection step lists the DDL of the range keys it adds and
/// drops; a removal loses no data, so it is not a destructive step.
#[test]
fn range_key_ddl_lines() {
    let mut world = accounts();
    // The plan's lines name the operation and the table; the test world's catalog has no dates.
    world.field("accounts", "startsOn", "INTEGER");
    world.field("accounts", "endsOn", "INTEGER");
    let key = json!([{"key": ["name"], "from": "startsOn", "to": "endsOn"}]);
    let mut tree = world.exported();
    tree.get_mut(&node("collections", "accounts"))
        .unwrap()
        .insert("rangeKeys".into(), key.clone());
    let plan = world.plan(tree, Mode::Merge).unwrap();
    assert_eq!(actions(&plan), [(Action::Update, "collections 'accounts'".to_owned())]);
    let lines: Vec<(&str, Option<&str>)> = plan.steps[0]
        .ddl
        .iter()
        .map(|d| (d.op.as_str(), d.table.as_deref()))
        .collect();
    assert_eq!(lines, [("CreateRangeKey", Some("accounts"))]);
    assert!(!plan.steps[0].destructive);

    // Stored with the key, the same tree plans nothing; without it, the key is dropped.
    world.set("collections", "accounts", "rangeKeys", key);
    assert!(world.plan(world.exported(), Mode::Merge).unwrap().is_empty());
    let mut tree = world.exported();
    tree.get_mut(&node("collections", "accounts"))
        .unwrap()
        .insert("rangeKeys".into(), json!([]));
    let plan = world.plan(tree, Mode::Merge).unwrap();
    let ops: Vec<&str> = plan.steps[0].ddl.iter().map(|d| d.op.as_str()).collect();
    assert_eq!(ops, ["DropRangeKey"]);
    assert!(!plan.steps[0].destructive);
}

/// Kn-dev spec p10/04 R6: a ledger collection's create step shows its guards as DDL; deleting
/// the collection is a destructive step (the signed approval of p2/37 R10).
#[test]
fn a_ledger_collection_plans_its_guards_and_its_delete_is_destructive() {
    let world = accounts();
    let mut tree = world.exported();
    tree.insert(
        node("collections", "books"),
        map(json!({"name": "books", "displayName": "books",
                   "ledger": {"account": "account", "amount": "amount", "effectiveDate": "on", "dimensions": []}})),
    );
    let proto = tree[&node("fields", "accounts.name")].clone();
    for field in ["account", "amount", "on"] {
        let mut row = proto.clone();
        row.insert("name".into(), json!(field));
        row.insert("columnName".into(), json!(field));
        row.insert("collectionId".into(), json!("books"));
        tree.insert(node("fields", &format!("books.{field}")), row);
    }
    let plan = world.plan(tree, Mode::Merge).unwrap();
    let step = plan
        .steps
        .iter()
        .find(|s| s.node == node("collections", "books"))
        .unwrap();
    let ops: Vec<&str> = step.ddl.iter().map(|d| d.op.as_str()).collect();
    assert!(ops.contains(&"CreateTable"), "{ops:?}");
    assert!(ops.contains(&"CreateLedgerGuards"), "{ops:?}");
    // Its delete drops the table: destructive.
    let mut world = accounts();
    world.set(
        "collections",
        "accounts",
        "ledger",
        json!({"account": "a", "amount": "b", "effectiveDate": "c"}),
    );
    let mut tree = world.exported();
    tree.remove(&node("collections", "accounts"));
    tree.remove(&node("fields", "accounts.name"));
    let plan = world.plan(tree, Mode::Full).unwrap();
    let delete = plan
        .steps
        .iter()
        .find(|s| s.action == Action::Delete && s.node == node("collections", "accounts"))
        .unwrap();
    assert!(delete.destructive);
    assert!(delete.ddl.iter().any(|d| d.op == "DropTable"));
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

/// Kn-dev spec p5/20 C3: a merge plan's named delete is a destructive step with its cascade set.
#[test]
fn merge_delete_lists_cascade() {
    let world = accounts();
    let deletes = [node("collections", "accounts")].into_iter().collect();
    let plan = world.plan_deletes(BTreeMap::new(), deletes).unwrap();
    let step = plan
        .steps
        .iter()
        .find(|s| s.node == node("collections", "accounts"))
        .unwrap();
    assert_eq!(step.action, Action::Delete);
    assert!(step.destructive);
    assert!(
        step.cascade.contains(&node("fields", "accounts.name")),
        "{:?}",
        step.cascade
    );
    assert!(world.plan(BTreeMap::new(), Mode::Merge).unwrap().is_empty());
}

/// C3: a delete is judged against the desired graph (R19).
#[test]
fn delete_restricted_is_in_use() {
    let mut world = accounts();
    let display = world.id("fields", "accounts.name").to_string();
    world.set("collections", "accounts", "displayFieldId", json!(display));
    let deletes = [node("fields", "accounts.name")].into_iter().collect();
    assert!(matches!(
        world.plan_deletes(BTreeMap::new(), deletes).unwrap_err(),
        PlanError::InUse { .. }
    ));
}

/// Kn-dev spec p10/05 R12, C5: a formula's lookup names its table and result field, so a plan
/// that deletes either while the formula stays is refused `InUse`; one that deletes the formula
/// too is not.
#[test]
fn lookup_refs_are_graph_edges() {
    let mut world = accounts();
    world.collection("rates");
    world.field("rates", "rate", "NUMBER");
    world.field("accounts", "total", "NUMBER");
    world.set(
        "fields",
        "accounts.total",
        "formula",
        json!({"expression": "LOOKUP('rates', 'rate', TODAY(), 'rate', total)", "returnType": "NUMBER"}),
    );
    for named in [node("collections", "rates"), node("fields", "rates.rate")] {
        let deletes = [named].into_iter().collect();
        assert!(
            matches!(
                world.plan_deletes(BTreeMap::new(), deletes).unwrap_err(),
                PlanError::InUse { .. }
            ),
            "a lookup's table and result field restrict their deletes"
        );
    }
    let both = [node("collections", "rates"), node("fields", "accounts.total")]
        .into_iter()
        .collect();
    assert!(world.plan_deletes(BTreeMap::new(), both).is_ok());
}

/// C3: the deletes are steps, so they are in the digest.
#[test]
fn deletes_are_in_the_digest() {
    let mut world = accounts();
    world.collection("contacts");
    let one = world
        .plan_deletes(BTreeMap::new(), [node("collections", "accounts")].into_iter().collect())
        .unwrap();
    let two = world
        .plan_deletes(
            BTreeMap::new(),
            [node("collections", "accounts"), node("collections", "contacts")]
                .into_iter()
                .collect(),
        )
        .unwrap();
    assert_ne!(one.digest, two.digest);
    let again = world
        .plan_deletes(BTreeMap::new(), [node("collections", "accounts")].into_iter().collect())
        .unwrap();
    assert_eq!(one.digest, again.digest);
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

// ---- Bundles (spec p2/36) ----------------------------------------------------------------------

mod bundles {
    use std::collections::BTreeMap;

    use serde_json::json;

    use crate::bundle::{self, Installed, ProvenanceRow, SeedPlan};
    use crate::plan::Action;
    use crate::testing::{World, node};
    use core_metadata::config::Ownership;

    fn installed(world: &World, version: &str, install: Option<(&str, &str)>) -> Installed {
        let request = bundle::parse(
            json!({"manifest": {"formatVersion": 1, "name": "crm", "version": version,
            "title": "CRM", "requires": {}}}),
        )
        .unwrap();
        let snapshot = world.snapshot();
        let mut provenance = BTreeMap::new();
        for ((kind, id), row) in &world.provenance {
            if row.package != "bundle:crm" {
                continue;
            }
            let key = snapshot
                .key_of(kind, &id.to_string())
                .map(str::to_owned)
                .unwrap_or_default();
            provenance.insert(
                node(kind, &key),
                ProvenanceRow {
                    ownership: row.ownership.unwrap_or(Ownership::Created),
                    hash: row.hash.clone(),
                },
            );
        }
        Installed {
            key: bundle::package_key("crm"),
            bundle: request,
            install: install.map(|(v, h)| (v.to_owned(), h.to_owned())),
            provenance,
            seed: SeedPlan::default(),
            keep: std::collections::BTreeSet::new(),
            host_types: std::collections::BTreeSet::new(),
            grants_follow: false,
        }
    }

    fn crm(world: &mut World) {
        world.collection("accounts");
        world.field("accounts", "name", "STRING");
        world.package("collections", "accounts", "bundle:crm", false);
        world.package("fields", "accounts.name", "bundle:crm", false);
    }

    fn tree_of(world: &World) -> BTreeMap<core_metadata::graph::NodeId, serde_json::Map<String, serde_json::Value>> {
        world
            .snapshot()
            .items
            .into_values()
            .filter(|i| !i.personal && i.provenance != "core")
            .map(|i| (i.node, i.content))
            .collect()
    }

    #[test]
    fn a_first_install_creates_and_stamps() {
        let mut source = World::new();
        crm(&mut source);
        let tree = tree_of(&source);
        let target = World::new();
        let plan = target.plan_bundle(tree, &installed(&target, "1.0.0", None)).unwrap();
        assert!(plan.steps.iter().all(|s| s.action == Action::Create));
        let writes = plan.bundle.as_ref().unwrap();
        assert!(writes.install);
        assert_eq!(writes.stamps.len(), plan.steps.len());
        assert!(writes.stamps.iter().all(|(_, o)| *o == Ownership::Created));
    }

    #[test]
    fn an_existing_row_is_adopted_and_not_written() {
        let mut source = World::new();
        crm(&mut source);
        let mut target = World::new();
        target.collection("accounts");
        let plan = target
            .plan_bundle(tree_of(&source), &installed(&target, "1.0.0", None))
            .unwrap();
        let adopt = plan
            .steps
            .iter()
            .find(|s| s.node == node("collections", "accounts"))
            .unwrap();
        assert_eq!(adopt.action, Action::Adopt);
        assert!(!adopt.destructive);
        assert!(
            !plan.ops.iter().any(
                |op| matches!(op, crate::plan::Op::Create { node: n, .. } if *n == node("collections", "accounts"))
            )
        );
        assert!(!plan.expected.contains_key(&node("collections", "accounts")));
        assert!(
            plan.bundle
                .unwrap()
                .stamps
                .contains(&(node("collections", "accounts"), Ownership::Adopted))
        );
    }

    #[test]
    fn a_tenant_edit_and_delete_are_kept() {
        let mut target = World::new();
        crm(&mut target);
        let tree = tree_of(&target);
        target.set("collections", "accounts", "displayName", json!("Mine"));
        // The provenance row still holds the installed hash.
        let plan = target
            .plan_bundle(tree.clone(), &installed(&target, "1.1.0", Some(("1.0.0", "h"))))
            .unwrap();
        let kept = plan
            .steps
            .iter()
            .find(|s| s.node == node("collections", "accounts"))
            .unwrap();
        assert_eq!(kept.action, Action::KeepModified);
        // A deleted field: provenance without a row.
        let mut gone = World::new();
        crm(&mut gone);
        let tree = tree_of(&gone);
        let installed_gone = installed(&gone, "1.0.0", Some(("1.0.0", "h")));
        gone.rows.get_mut("fields").unwrap().clear();
        let plan = gone.plan_bundle(tree, &installed_gone).unwrap();
        let deleted = plan
            .steps
            .iter()
            .find(|s| s.node == node("fields", "accounts.name"))
            .unwrap();
        assert_eq!(deleted.action, Action::KeepDeleted);
        assert!(!plan.ops.iter().any(|op| matches!(op, crate::plan::Op::Create { .. })));
    }

    #[test]
    fn keep_decisions_do_not_make_a_plan_non_empty() {
        let mut target = World::new();
        crm(&mut target);
        let tree = tree_of(&target);
        target.set("collections", "accounts", "displayName", json!("Mine"));
        let mut done = installed(&target, "1.0.0", None);
        done.install = Some(("1.0.0".into(), done.bundle.digest.clone()));
        let plan = target.plan_bundle(tree, &done).unwrap();
        assert_eq!(plan.steps.len(), 1);
        assert!(plan.is_empty());
    }

    #[test]
    fn an_upgrade_removes_an_unedited_row_and_orphans_an_edited_one() {
        let mut target = World::new();
        crm(&mut target);
        target.field("accounts", "dropped", "STRING");
        target.package("fields", "accounts.dropped", "bundle:crm", false);
        target.field("accounts", "edited", "STRING");
        target.package("fields", "accounts.edited", "bundle:crm", true);
        let mut tree = tree_of(&target);
        tree.remove(&node("fields", "accounts.dropped"));
        tree.remove(&node("fields", "accounts.edited"));
        let plan = target
            .plan_bundle(tree, &installed(&target, "2.0.0", Some(("1.0.0", "h"))))
            .unwrap();
        let dropped = plan
            .steps
            .iter()
            .find(|s| s.node == node("fields", "accounts.dropped"))
            .unwrap();
        assert_eq!(dropped.action, Action::Delete);
        assert!(dropped.destructive);
        let edited = plan
            .steps
            .iter()
            .find(|s| s.node == node("fields", "accounts.edited"))
            .unwrap();
        assert_eq!(edited.action, Action::Orphan);
        assert_eq!(plan.bundle.unwrap().orphans, vec![node("fields", "accounts.edited")]);
    }

    /// Kn-dev spec p4/03 C27: a module package's removed permission takes the grant rows that name
    /// it, as its cascade members, into the access section; a bundle's removal is in use instead.
    #[test]
    fn a_module_package_removal_takes_its_grant_rows() {
        let mut target = World::new();
        crm(&mut target);
        target.row(
            "permissions",
            "CRM_USE",
            json!({"name": "CRM_USE", "displayName": "Use CRM", "category": "CRM"}),
        );
        target.package("permissions", "CRM_USE", "bundle:crm", false);
        let profile = target.row("profiles", "sales", json!({"name": "sales"}));
        target.row(
            "profile-system-permissions",
            "sales:CRM_USE",
            json!({"profileId": profile.to_string(), "permissionName": "CRM_USE"}),
        );
        let permission = node("permissions", "CRM_USE");
        let grant = target
            .snapshot()
            .of_type("profile-system-permissions")
            .next()
            .unwrap()
            .node
            .clone();
        let mut tree = tree_of(&target);
        tree.remove(&permission);
        tree.remove(&grant);
        tree.remove(&node("profiles", "sales"));
        let mut module = installed(&target, "2.0.0", Some(("1.0.0", "h")));

        let refused = target.plan_bundle(tree.clone(), &module).unwrap_err();
        assert!(
            matches!(&refused, crate::plan::PlanError::InUse { node, dependants } if *node == permission && *dependants == vec![grant.clone()]),
            "{refused:?}"
        );

        module.grants_follow = true;
        let plan = target.plan_bundle(tree, &module).unwrap();
        let removed = plan.steps.iter().find(|s| s.node == permission).unwrap();
        assert_eq!(removed.action, Action::Delete);
        assert_eq!(plan.cascades[&permission], vec![grant.clone()]);
        assert!(
            plan.access
                .iter()
                .any(|entry| entry.node == grant && entry.change == "removed"),
            "{:?}",
            plan.access
        );
        assert!(!plan.expected.contains_key(&grant));
        assert!(
            !plan.steps.iter().any(|s| s.node == grant),
            "a member, not a step of its own"
        );
    }

    /// R8: a downgrade or a re-install is planned the same way; only `package_install` moves.
    #[test]
    fn reinstall_and_downgrade() {
        let mut target = World::new();
        crm(&mut target);
        let tree = tree_of(&target);
        let same = installed(&target, "1.0.0", None);
        let mut current = installed(&target, "1.0.0", None);
        current.install = Some(("1.0.0".into(), same.bundle.digest.clone()));
        assert!(target.plan_bundle(tree.clone(), &current).unwrap().is_empty());
        let down = installed(&target, "0.9.0", Some(("1.0.0", &same.bundle.digest)));
        let plan = target.plan_bundle(tree.clone(), &down).unwrap();
        assert!(plan.steps.is_empty());
        assert!(!plan.is_empty(), "the install row moves to the older version");
        assert!(plan.bundle.unwrap().install);
        assert_ne!(
            target.plan_bundle(tree.clone(), &down).unwrap().digest,
            target.plan(tree, crate::tree::Mode::Merge).unwrap().digest,
            "a bundle plan's digest binds its bundle"
        );
    }

    /// R16: a seed record still to create keeps the plan non-empty, so a repeat finishes it.
    #[test]
    fn seed_failure_is_partial_and_resumable() {
        let mut target = World::new();
        crm(&mut target);
        let tree = tree_of(&target);
        let request = bundle::parse(json!({"manifest": {"formatVersion": 1, "name": "crm", "version": "1.0.0",
            "title": "CRM", "requires": {}}, "seed": [{"collection": "accounts", "key": "acme", "attributes": {"name": "Acme"}}]}))
        .unwrap();
        let order = bundle::insert_order(&request.seed).unwrap();
        let id = bundle::seed_id("crm", "accounts", "acme");
        let mut current = installed(&target, "1.0.0", None);
        current.install = Some(("1.0.0".into(), request.digest.clone()));
        current.bundle = request.clone();
        // The config committed and the seed transaction failed: nothing is there yet.
        current.seed = bundle::decide_seed("crm", &request.seed, &order, &Default::default(), &Default::default());
        let plan = target.plan_bundle(tree.clone(), &current).unwrap();
        assert!(plan.steps.is_empty());
        assert!(!plan.is_empty());
        // Inserted, provenance not yet written: recorded on the repeat.
        current.seed = bundle::decide_seed("crm", &request.seed, &order, &[id].into(), &Default::default());
        assert!(!target.plan_bundle(tree.clone(), &current).unwrap().is_empty());
        // Done.
        current.seed = bundle::decide_seed("crm", &request.seed, &order, &[id].into(), &[id].into());
        assert!(target.plan_bundle(tree, &current).unwrap().is_empty());
    }
}

/// Spec p2/08 Tree membership, p2/31 R7: a pulled tree plans clean. A seeded row of a `readOnly`
/// type whose recorded hash no longer matches (a seed changed after install, as on an upgraded
/// tenant) reads `modified`, yet a tree may never name it, so the export leaves it out and a full
/// plan neither refuses it nor deletes it.
#[test]
fn a_modified_read_only_row_stays_out_of_the_tree() {
    let mut world = accounts();
    world.row(
        "permissions",
        "API_ACCESS",
        json!({"name": "API_ACCESS", "displayName": "API Access", "category": "Integration & API",
               "sortOrder": 20, "setupGrade": false, "platformOnly": false, "dataActions": []}),
    );
    world.package("permissions", "API_ACCESS", "core", true);
    let item = &world.snapshot().items[&node("permissions", "API_ACCESS")];
    assert!(item.modified);
    assert!(!item.in_tree);
    let tree = world.exported();
    assert!(!tree.contains_key(&node("permissions", "API_ACCESS")));
    assert!(world.plan(tree, Mode::Full).unwrap().is_empty());
    // Named anyway, it is still refused.
    let named = BTreeMap::from([(
        node("permissions", "API_ACCESS"),
        world.snapshot().items[&node("permissions", "API_ACCESS")]
            .content
            .clone(),
    )]);
    assert!(matches!(
        world.plan(named, Mode::Merge).unwrap_err(),
        PlanError::NotWritable(_)
    ));
}

/// Kn-dev spec p6/03 C18: a scoped `full` plan deletes what the tree lacks within its scope only.
#[test]
fn scoped_full_deletes_within_scope() {
    let mut world = accounts();
    world.collection("notes");
    let scope = crate::scope::Scope {
        excluded_types: ["fields".to_owned()].into(),
        excluded_settings: Default::default(),
    };
    let mut tree = world.exported();
    tree.remove(&node("collections", "notes"));
    tree.remove(&node("fields", "accounts.name"));
    tree.retain(|node, _| node.kind != "fields");
    let plan = world.plan_scoped(tree.clone(), &scope).unwrap();
    assert_eq!(plan.mode, Mode::Full);
    assert_eq!(
        actions(&plan),
        vec![(Action::Delete, node("collections", "notes").to_string())]
    );
    // An unscoped full plan of the same tree also drops the field.
    let unscoped = world.plan(tree, Mode::Full).unwrap();
    assert!(unscoped.steps.iter().any(|s| s.node == node("fields", "accounts.name")));
}

/// Kn-dev spec p6/03 C18: the scope is part of the digest, and an unscoped plan keeps v1's.
#[test]
fn scope_is_in_the_digest() {
    let world = accounts();
    let tree = world.exported();
    let none = world.plan(tree.clone(), Mode::Full).unwrap();
    let empty = world
        .plan_scoped(tree.clone(), &crate::scope::Scope::default())
        .unwrap();
    let typed = world
        .plan_scoped(
            tree,
            &crate::scope::Scope {
                excluded_types: ["auth-methods".to_owned()].into(),
                excluded_settings: Default::default(),
            },
        )
        .unwrap();
    assert!(empty.is_empty() && typed.is_empty());
    assert_ne!(none.digest, empty.digest);
    assert_ne!(empty.digest, typed.digest);
}

/// Kn-dev spec p6/03 C18: the base digest binds only the items within the scope.
#[test]
fn an_excluded_item_is_outside_the_base() {
    let mut world = accounts();
    let scope = crate::scope::Scope {
        excluded_types: ["fields".to_owned()].into(),
        excluded_settings: Default::default(),
    };
    let mut tree = world.exported();
    tree.retain(|node, _| node.kind != "fields");
    let before = world.plan_scoped(tree.clone(), &scope).unwrap();
    world.set("fields", "accounts.name", "displayName", json!("Account name"));
    let excluded_changed = world.plan_scoped(tree.clone(), &scope).unwrap();
    assert_eq!(before.base_digest, excluded_changed.base_digest);
    assert_eq!(before.digest, excluded_changed.digest);
    world.set("collections", "accounts", "displayName", json!("Customers"));
    let in_scope_changed = world.plan_scoped(tree, &scope).unwrap();
    assert_ne!(before.base_digest, in_scope_changed.base_digest);
}

/// Kn-dev spec p6/03 C18: a delete whose cascade reaches an excluded item refuses the plan.
#[test]
fn a_cascade_into_an_excluded_item_is_refused() {
    let world = accounts();
    let scope = crate::scope::Scope {
        excluded_types: ["fields".to_owned()].into(),
        excluded_settings: Default::default(),
    };
    let mut tree = world.exported();
    tree.retain(|node, _| node.kind != "fields" && *node != crate::testing::node("collections", "accounts"));
    let refused = world.plan_scoped(tree, &scope).unwrap_err();
    assert!(
        matches!(&refused, PlanError::ExcludedInCascade { node: root, dependants }
            if *root == node("collections", "accounts") && dependants.contains(&node("fields", "accounts.name"))),
        "{refused:?}"
    );
}
