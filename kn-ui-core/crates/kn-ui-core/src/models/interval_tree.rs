//! `kn.interval-tree`'s model (kn-dev spec p4/16 G6, p2/46 R25): a view source's `data` rows
//! nested by parent on one time axis. The port of `interval-tree/tree.ts` (`layout`, `ticks`) and
//! the derived data of `IntervalTree.tsx`: each row's depth, its bar's left and width as
//! percentages of the axis, its duration text, and whether it is the chosen row.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::format::{Locale, instant_of};
use crate::json::{js_number, object, path_value};
use crate::models::chart::SourceData;
use crate::models::data_table::{cell_text, rows_of};

struct Item {
    id: String,
    parent: Option<String>,
    start: f64,
    duration: f64,
    label: String,
}

fn path_of(props: &Map<String, Value>, name: &str, default: &str) -> Vec<Value> {
    props
        .get(name)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| vec![Value::from(default)])
}

/// An id or label: a non-empty string, or a finite number as JS writes it.
fn text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        _ => None,
    }
}

/// A start as milliseconds: a number, or an instant.
fn instant(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64().filter(|ms| ms.is_finite()),
        other @ Value::String(_) => instant_of(other).map(|at| at.as_millisecond() as f64),
        _ => None,
    }
}

/// The rows in tree order: each root by start (then id), then its children, depth first. A row
/// without an id or a start is left out, as is a second row of the same id; a row whose parent is
/// absent, or whose parent chain comes back to it, is a root. A missing or negative duration is 0.
pub(crate) fn layout(source: &[Value], props: &Map<String, Value>) -> (Vec<Value>, f64) {
    let id_path = path_of(props, "id", "id");
    let parent_path = path_of(props, "parent", "parentId");
    let start_path = path_of(props, "start", "start");
    let duration_path = path_of(props, "duration", "duration");
    let label_path = path_of(props, "label", "name");
    let mut items: BTreeMap<String, Item> = BTreeMap::new();
    for row in source {
        let (Some(id), Some(start)) = (
            text(path_value(row, &id_path)),
            instant(path_value(row, &start_path)),
        ) else {
            continue;
        };
        if items.contains_key(&id) {
            continue;
        }
        let duration = path_value(row, &duration_path)
            .and_then(Value::as_f64)
            .filter(|ms| ms.is_finite() && *ms > 0.0)
            .unwrap_or(0.0);
        let label = text(path_value(row, &label_path)).unwrap_or_else(|| id.clone());
        let parent = text(path_value(row, &parent_path));
        items.insert(
            id.clone(),
            Item {
                id,
                parent,
                start,
                duration,
                label,
            },
        );
    }
    if items.is_empty() {
        return (Vec::new(), 0.0);
    }
    let parent_of = |item: &Item| -> Option<String> {
        let parent = item.parent.as_ref().filter(|p| items.contains_key(*p))?;
        let mut seen = BTreeSet::from([item.id.as_str()]);
        let mut at = Some(parent.as_str());
        while let Some(current) = at {
            if !seen.insert(current) {
                return None;
            }
            at = items.get(current).and_then(|next| next.parent.as_deref());
        }
        Some(parent.clone())
    };
    let mut children: BTreeMap<Option<String>, Vec<&Item>> = BTreeMap::new();
    for item in items.values() {
        children.entry(parent_of(item)).or_default().push(item);
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| a.start.total_cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    }
    let first = items
        .values()
        .map(|i| i.start)
        .fold(f64::INFINITY, f64::min);
    let last = items
        .values()
        .map(|i| i.start + i.duration)
        .fold(f64::NEG_INFINITY, f64::max);
    let span = last - first;
    let mut rows = Vec::new();
    let mut stack: Vec<(Option<String>, usize, usize)> = vec![(None, 0, 0)];
    // Depth first, iteratively: (parent, depth, next child index).
    while let Some((parent, depth, index)) = stack.pop() {
        let Some(item) = children.get(&parent).and_then(|list| list.get(index)) else {
            continue;
        };
        stack.push((parent, depth, index + 1));
        let offset = item.start - first;
        let (left, width) = if span == 0.0 {
            (0.0, 100.0)
        } else {
            (offset / span * 100.0, item.duration / span * 100.0)
        };
        rows.push((
            item.id.clone(),
            item.label.clone(),
            depth,
            item.duration,
            left,
            width,
        ));
        stack.push((Some(item.id.clone()), depth + 1, 0));
    }
    let rows = rows
        .into_iter()
        .map(|(id, label, depth, duration, left, width)| {
            object([
                ("key", Value::from(id)),
                ("label", Value::from(label)),
                ("depth", Value::from(depth)),
                ("duration", number(duration)),
                ("left", number(left)),
                ("width", number(width)),
            ])
        })
        .collect();
    (rows, span)
}

/// A finite number as JSON, an integer when it is whole.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// The model (`render-models/kn.interval-tree.v1`).
pub(crate) fn interval_tree_model(
    props: &Map<String, Value>,
    data: SourceData,
    selected: Option<&Value>,
    time_zone: &str,
    locale: &dyn Locale,
) -> Value {
    let result = match data {
        SourceData::Pending => return object([("data", Value::from("pending"))]),
        SourceData::Error => return object([("data", Value::from("error"))]),
        SourceData::Ready(result) => result,
    };
    let (rows, span) = layout(rows_of(&result), props);
    let selectable = props.get("select").is_some_and(Value::is_string);
    let duration_text = |ms: &Value| cell_text(Some(ms), "duration", time_zone, locale);
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|mut row| {
            if let Some(map) = row.as_object_mut() {
                let text = duration_text(map.get("duration").unwrap_or(&Value::Null));
                let chosen = selectable && selected == map.get("key");
                map.insert("durationText".into(), Value::from(text));
                map.insert("selected".into(), Value::Bool(chosen));
            }
            row
        })
        .collect();
    let parts: &[f64] = if rows.is_empty() {
        &[]
    } else {
        &[0.0, 0.25, 0.5, 0.75, 1.0]
    };
    let ticks: Vec<Value> = parts
        .iter()
        .map(|part| {
            let at = number(span * part);
            object([("text", Value::from(duration_text(&at))), ("at", at)])
        })
        .collect();
    object([
        ("data", Value::from("ready")),
        ("empty", Value::Bool(rows.is_empty())),
        ("rows", Value::Array(rows)),
        ("span", number(span)),
        ("ticks", Value::Array(ticks)),
        ("selectable", Value::Bool(selectable)),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rows_nest_by_parent_and_a_cycle_breaks_into_roots() {
        let source = [
            json!({"id": "b", "parentId": "a", "start": 10, "duration": 30, "name": "B"}),
            json!({"id": "a", "start": 0, "duration": 100, "name": "A"}),
            json!({"id": "c", "parentId": "a", "start": 5, "duration": -1}),
            json!({"id": "x", "parentId": "y", "start": 0}),
            json!({"id": "y", "parentId": "x", "start": 0}),
            json!({"start": 0}),
            json!({"id": "a", "start": 50}),
        ];
        let (rows, span) = layout(&source, &Map::new());
        let order: Vec<(&str, u64)> = rows
            .iter()
            .map(|r| (r["key"].as_str().unwrap(), r["depth"].as_u64().unwrap()))
            .collect();
        assert_eq!(order, [("a", 0), ("c", 1), ("b", 1), ("x", 0), ("y", 0)]);
        assert_eq!(span, 100.0);
        assert_eq!(rows[2]["left"], json!(10));
        assert_eq!(rows[2]["width"], json!(30));
        assert_eq!(rows[1]["duration"], json!(0));
        assert_eq!(rows[1]["label"], json!("c"));
    }
}
