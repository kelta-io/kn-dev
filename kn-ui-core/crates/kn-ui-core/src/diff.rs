//! The patch diff, as `render-patch.v1`'s description states it: nodes are compared by id; a
//! changed kind or key replaces the node; the other members are diffed in sorted order (RFC 6902
//! inside the node: an array that only grew gets `add` at `-`, one of the same length is diffed
//! item by item, anything else is replaced); then each slot in sorted order: removed children
//! first, then the new children walked in place, moved or inserted.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::json::{object, same_json, str_of};

fn pointer(segment: &str) -> String {
    format!("/{}", segment.replace('~', "~0").replace('/', "~1"))
}

fn diff_value(id: &str, path: &str, before: &Value, after: &Value, ops: &mut Vec<Value>) {
    if same_json(before, after) {
        return;
    }
    match (before, after) {
        (Value::Array(old), Value::Array(new)) => {
            if new.len() > old.len() && old.iter().zip(new).all(|(a, b)| same_json(a, b)) {
                for item in &new[old.len()..] {
                    ops.push(op("add", id, &format!("{path}/-"), Some(item.clone())));
                }
            } else if new.len() == old.len() {
                for (index, (a, b)) in old.iter().zip(new).enumerate() {
                    diff_value(
                        id,
                        &format!("{path}{}", pointer(&index.to_string())),
                        a,
                        b,
                        ops,
                    );
                }
            } else {
                ops.push(op("replace", id, path, Some(after.clone())));
            }
        }
        (Value::Object(old), Value::Object(new)) => diff_members(id, path, old, new, ops, &[]),
        _ => ops.push(op("replace", id, path, Some(after.clone()))),
    }
}

fn op(kind: &str, id: &str, path: &str, value: Option<Value>) -> Value {
    let mut out = object([
        ("op", Value::from(kind)),
        ("id", Value::from(id)),
        ("path", Value::from(path)),
    ]);
    if let (Some(value), Some(map)) = (value, out.as_object_mut()) {
        map.insert("value".to_owned(), value);
    }
    out
}

fn diff_members(
    id: &str,
    path: &str,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    ops: &mut Vec<Value>,
    skip: &[&str],
) {
    let names: BTreeSet<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|name| !skip.contains(&name.as_str()))
        .collect();
    for name in names {
        let at = || format!("{path}{}", pointer(name));
        match (before.get(name), after.get(name)) {
            (Some(_), None) => ops.push(op("remove", id, &at(), None)),
            (None, Some(value)) => ops.push(op("add", id, &at(), Some(value.clone()))),
            // Most members are unchanged: compare before building the member's path.
            (Some(old), Some(new)) if !same_json(old, new) => diff_value(id, &at(), old, new, ops),
            _ => {}
        }
    }
}

fn id_of(node: &Value) -> &str {
    str_of(node, "id").unwrap_or_default()
}

/// The ops that turn `before` into `after`, two nodes with one id.
pub(crate) fn diff_node(before: &Value, after: &Value, ops: &mut Vec<Value>) {
    let id = id_of(after);
    if before.get("kind") != after.get("kind") || before.get("key") != after.get("key") {
        ops.push(object([
            ("op", Value::from("replace")),
            ("id", Value::from(id)),
            ("node", after.clone()),
        ]));
        return;
    }
    let empty = Map::new();
    diff_members(
        id,
        "",
        before.as_object().unwrap_or(&empty),
        after.as_object().unwrap_or(&empty),
        ops,
        &["slots"],
    );
    let old_slots = before
        .get("slots")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let new_slots = after
        .get("slots")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let names: BTreeSet<&String> = old_slots.keys().chain(new_slots.keys()).collect();
    let none = Vec::new();
    for slot in names {
        let old = old_slots
            .get(slot)
            .and_then(Value::as_array)
            .unwrap_or(&none);
        let next = new_slots
            .get(slot)
            .and_then(Value::as_array)
            .unwrap_or(&none);
        let kept: BTreeSet<&str> = next.iter().map(id_of).collect();
        // The old children still there, in their current order: borrowed, never copied (a copy
        // per level made each diff cost the tree's size times its depth).
        let mut current: Vec<&Value> = Vec::new();
        for child in old {
            if kept.contains(id_of(child)) {
                current.push(child);
            } else {
                ops.push(object([
                    ("op", Value::from("remove")),
                    ("id", Value::from(id_of(child))),
                ]));
            }
        }
        for (index, child) in next.iter().enumerate() {
            let at = current.iter().position(|node| id_of(node) == id_of(child));
            match at {
                Some(at) if at == index => diff_node(current[index], child, ops),
                Some(at) => {
                    let moved = current.remove(at);
                    current.insert(index, moved);
                    ops.push(object([
                        ("op", Value::from("move")),
                        ("id", Value::from(id_of(child))),
                        ("parent", Value::from(id)),
                        ("slot", Value::from(slot.as_str())),
                        ("index", Value::from(index)),
                    ]));
                    diff_node(moved, child, ops);
                }
                None => {
                    current.insert(index.min(current.len()), child);
                    ops.push(object([
                        ("op", Value::from("insert")),
                        ("parent", Value::from(id)),
                        ("slot", Value::from(slot.as_str())),
                        ("index", Value::from(index)),
                        ("node", child.clone()),
                    ]));
                }
            }
        }
    }
}
