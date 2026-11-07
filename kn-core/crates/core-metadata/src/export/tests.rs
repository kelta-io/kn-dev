#![allow(clippy::unwrap_used)]

use core_model::OnDelete;
use serde_json::{Map, json};
use uuid::Uuid;

use super::*;
use crate::graph::Edge;

fn node(key: &str) -> NodeId {
    NodeId::new("t", key)
}

fn root(key: &str) -> ItemRef {
    ItemRef {
        kind: "t".to_owned(),
        key: key.to_owned(),
    }
}

fn edge(from: &str, to: &str) -> Edge {
    Edge {
        from: node(from),
        to: node(to),
        platform: false,
        path: "/x".to_owned(),
        on_delete: OnDelete::Restrict,
        required: false,
        by_key: false,
        replace_on_change: false,
        missing: false,
    }
}

/// `items` as `(key, in tree)`.
fn snapshot(items: &[(&str, bool)], edges: Vec<Edge>) -> Snapshot {
    let mut snapshot = Snapshot::default();
    for (key, in_tree) in items {
        let node = node(key);
        snapshot.items.insert(
            node.clone(),
            Item {
                node,
                id: Uuid::now_v7(),
                record: Default::default(),
                content: Map::new(),
                provenance: "tenant".to_owned(),
                ownership: None,
                modified: false,
                package_update: false,
                personal: false,
                in_tree: *in_tree,
                found: Vec::new(),
            },
        );
    }
    let nodes: Vec<NodeId> = snapshot.items.keys().cloned().collect();
    snapshot.graph = Graph::new(nodes, edges, &|_| false);
    snapshot
}

fn keys(selected: &BTreeSet<NodeId>) -> Vec<&str> {
    selected.iter().map(|n| n.key.as_str()).collect()
}

fn pick(snapshot: &Snapshot, roots: &[&str], closure: Closure) -> Vec<String> {
    let roots: Vec<ItemRef> = roots.iter().map(|r| root(r)).collect();
    let selected = select(snapshot, Some(&roots), closure, &BTreeSet::new()).unwrap();
    keys(&selected).into_iter().map(str::to_owned).collect()
}

/// `a → b → c`, `d → b`.
fn chain() -> Snapshot {
    let items = [("a", true), ("b", true), ("c", true), ("d", true)];
    snapshot(&items, vec![edge("a", "b"), edge("b", "c"), edge("d", "b")])
}

#[test]
fn whole_selection_is_the_tree() {
    let s = snapshot(&[("a", true), ("p", false)], Vec::new());
    assert_eq!(
        keys(&select(&s, None, Closure::Exact, &BTreeSet::new()).unwrap()),
        ["a"]
    );
}

#[test]
fn empty_roots_select_nothing() {
    assert!(pick(&chain(), &[], Closure::Exact).is_empty());
}

#[test]
fn closures_are_directed() {
    let s = chain();
    assert_eq!(pick(&s, &["b"], Closure::Exact), ["b"]);
    assert_eq!(pick(&s, &["b"], Closure::Dependencies), ["b", "c"]);
    assert_eq!(pick(&s, &["b"], Closure::Dependants), ["a", "b", "d"]);
}

/// The forward step never goes back up from a shared dependency.
#[test]
fn dependants_with_dependencies_freezes_the_reverse_closure() {
    let items = [("a", true), ("b", true), ("c", true), ("d", true)];
    let s = snapshot(&items, vec![edge("a", "b"), edge("a", "c"), edge("d", "c")]);
    assert_eq!(pick(&s, &["b"], Closure::DependantsWithDependencies), ["a", "b", "c"]);
}

#[test]
fn a_closure_walks_only_through_the_tree() {
    let items = [("a", true), ("p", false), ("c", true)];
    let s = snapshot(&items, vec![edge("a", "p"), edge("p", "c")]);
    assert_eq!(pick(&s, &["a"], Closure::Dependencies), ["a"]);
}

#[test]
fn cycles_end() {
    let s = snapshot(&[("a", true), ("b", true)], vec![edge("a", "b"), edge("b", "a")]);
    assert_eq!(pick(&s, &["a"], Closure::Dependencies), ["a", "b"]);
}

#[test]
fn excludes_come_off_last_and_become_requirements() {
    let s = chain();
    let excludes = BTreeSet::from(["t".to_owned()]);
    let roots = [root("a")];
    let selected = select(&s, Some(&roots), Closure::Dependencies, &excludes).unwrap();
    assert!(selected.is_empty());
    let selected = BTreeSet::from([node("a")]);
    let external = external_requirements(&s, &selected).unwrap();
    assert_eq!(external, BTreeSet::from([root("b")]));
}

#[test]
fn roots_refuse_when_missing_or_outside_the_tree() {
    let s = snapshot(&[("p", false)], Vec::new());
    let unknown = [root("x")];
    assert!(matches!(
        select(&s, Some(&unknown), Closure::Exact, &BTreeSet::new()),
        Err(ExportError::RootNotFound(_))
    ));
    let package = [root("p")];
    assert!(matches!(
        select(&s, Some(&package), Closure::Exact, &BTreeSet::new()),
        Err(ExportError::NotExportable(_))
    ));
}

#[test]
fn a_missing_target_is_never_a_requirement() {
    let mut missing = edge("a", "gone");
    missing.missing = true;
    let s = snapshot(&[("a", true)], vec![missing]);
    let selected = BTreeSet::from([node("a")]);
    assert!(matches!(
        external_requirements(&s, &selected),
        Err(ExportError::Unresolved(_))
    ));
}

#[test]
fn extent_counts_nodes_and_depth() {
    assert_eq!(extent(&json!(true)), (1, 1));
    assert_eq!(extent(&json!({"a": {"b": [1, 2]}})), (5, 4));
}
