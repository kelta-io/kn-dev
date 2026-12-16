//! `_diff` (kn-dev spec p10/07 R19): two item lists compared by kind and key.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::digest::Item;

/// One field's change in a changed item.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldChange {
    /// The attribute name; empty when the whole value is not an object.
    pub field: String,
    /// Its value on the left, `null` when absent there.
    pub from: Value,
    /// Its value on the right, `null` when absent there.
    pub to: Value,
}

/// The comparison of two item lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    /// Items only on the right.
    pub added: Vec<(String, String)>,
    /// Items only on the left.
    pub removed: Vec<(String, String)>,
    /// Items on both sides whose digests differ, with their field changes.
    pub changed: Vec<(String, String, Vec<FieldChange>)>,
    /// The two digests agree (no item differs).
    pub identical: bool,
}

type Identity = (super::digest::Kind, String);

fn by_identity(items: &[Item]) -> BTreeMap<Identity, &Item> {
    items
        .iter()
        .map(|item| ((item.kind, item.key_string()), item))
        .collect()
}

fn field_changes(left: &Value, right: &Value) -> Vec<FieldChange> {
    match (left, right) {
        (Value::Object(l), Value::Object(r)) => {
            let names: std::collections::BTreeSet<&String> = l.keys().chain(r.keys()).collect();
            names
                .into_iter()
                .filter(|name| l.get(*name) != r.get(*name))
                .map(|name| FieldChange {
                    field: name.clone(),
                    from: l.get(name).cloned().unwrap_or(Value::Null),
                    to: r.get(name).cloned().unwrap_or(Value::Null),
                })
                .collect()
        }
        _ => vec![FieldChange {
            field: String::new(),
            from: left.clone(),
            to: right.clone(),
        }],
    }
}

/// Compares `left` with `right`, matching by kind and key (R19). A redacted item has no value to
/// compare: it counts as changed only when its digest differs.
pub fn compare(left: &[Item], right: &[Item]) -> Diff {
    let (l, r) = (by_identity(left), by_identity(right));
    let mut diff = Diff::default();
    for (identity, item) in &l {
        let label = |i: &Identity| (i.0.as_str().to_owned(), i.1.clone());
        match r.get(identity) {
            None => diff.removed.push(label(identity)),
            Some(other) if other.digest != item.digest => {
                let changes = if item.redacted || other.redacted {
                    Vec::new()
                } else {
                    field_changes(&item.value, &other.value)
                };
                let (kind, key) = label(identity);
                diff.changed.push((kind, key, changes));
            }
            Some(_) => {}
        }
    }
    for identity in r.keys().filter(|identity| !l.contains_key(*identity)) {
        diff.added.push((identity.0.as_str().to_owned(), identity.1.clone()));
    }
    diff.identical = diff.added.is_empty() && diff.removed.is_empty() && diff.changed.is_empty();
    diff
}

/// The diff as the route's JSON members: `added`, `removed`, `changed`.
pub fn to_json(diff: &Diff) -> Map<String, Value> {
    let label = |(kind, key): &(String, String)| json!({"kind": kind, "key": serde_json::from_str::<Value>(key).unwrap_or(Value::Null)});
    let mut out = Map::new();
    out.insert("added".to_owned(), Value::Array(diff.added.iter().map(label).collect()));
    out.insert(
        "removed".to_owned(),
        Value::Array(diff.removed.iter().map(label).collect()),
    );
    out.insert(
        "changed".to_owned(),
        Value::Array(
            diff.changed
                .iter()
                .map(|(kind, key, changes)| {
                    json!({
                        "kind": kind,
                        "key": serde_json::from_str::<Value>(key).unwrap_or(Value::Null),
                        "fields": changes.iter().map(|c| json!({"field": c.field, "from": c.from, "to": c.to})).collect::<Vec<_>>(),
                    })
                })
                .collect(),
        ),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::super::digest::Kind;
    use super::*;

    fn record(id: &str, value: Value) -> Item {
        let key: Map<String, Value> = [("collection", "c"), ("id", id)]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), json!(v)))
            .collect();
        Item::new(Kind::Record, key, Some(1), value, Vec::new())
    }

    #[test]
    fn added_removed_changed_by_key() {
        let left = vec![record("1", json!({"a": 1, "b": 2})), record("2", json!({"a": 1}))];
        let right = vec![record("1", json!({"a": 1, "b": 3, "c": 4})), record("3", json!({}))];
        let diff = compare(&left, &right);
        assert!(!diff.identical);
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.changed.len(), 1);
        let fields: Vec<&str> = diff.changed[0].2.iter().map(|c| c.field.as_str()).collect();
        assert_eq!(fields, ["b", "c"]);
        assert_eq!(diff.changed[0].2[1].from, Value::Null);
        assert_eq!(to_json(&diff)["added"][0]["key"]["id"], json!("3"));
    }

    #[test]
    fn equal_lists_are_identical() {
        let items = vec![record("1", json!({"a": 1}))];
        assert!(compare(&items, &items.clone()).identical);
    }
}
