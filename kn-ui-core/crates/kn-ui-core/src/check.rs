//! What the runtime reads of a definition: binding references, source inputs and order, the
//! node walk, and the per-node checks against the catalog (`contract_broken`,
//! `state_refs_broken`, `source_refs_broken`) that draw one node as an error instead of refusing
//! the view (spec p2/29 R7). Whole-view admission is `core_views`' (kn-dev spec p2/46 R3,
//! `crate::admission`); the effective limits are read here.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::json::{is_binding, is_safe_integer, is_token, members};
use crate::values::{Patterns, value_problem};

/// A nesting no bounded view has, refused before a recursive walk could exhaust the stack.
pub(crate) const MAX_WALK_DEPTH: usize = 256;
pub(crate) const MEASURES: [&str; 4] = ["sumOf", "avgOf", "minOf", "maxOf"];

/// Whether a source runs with no consumer (`activation: control`).
pub(crate) fn is_control(source: Option<&Value>) -> bool {
    source
        .and_then(|source| source.get("activation"))
        .and_then(Value::as_str)
        == Some("control")
}

/// What a binding refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RefKind {
    Route,
    State,
    Source,
}

/// One reference of a binding.
#[derive(Debug, Clone)]
pub(crate) struct BindingRef {
    pub(crate) kind: RefKind,
    pub(crate) name: String,
}

/// The references of one binding, formula inputs and message values included.
pub(crate) fn binding_refs(binding: &Value) -> Vec<BindingRef> {
    let Some(map) = binding.as_object() else {
        return Vec::new();
    };
    for (member, kind) in [
        ("$route", RefKind::Route),
        ("$state", RefKind::State),
        ("$source", RefKind::Source),
    ] {
        if let Some(name) = map.get(member).and_then(Value::as_str) {
            return vec![BindingRef {
                kind,
                name: name.to_owned(),
            }];
        }
    }
    let nested = map
        .get("values")
        .filter(|values| values.is_object())
        .or_else(|| map.get("inputs").filter(|inputs| inputs.is_object()));
    members(nested)
        .flat_map(|(_, inner)| binding_refs(inner))
        .collect()
}

/// Every value held in a source's input, with its pointer below the source.
pub(crate) fn source_inputs(source: Option<&Value>) -> Vec<(Value, String)> {
    let Some(source) = source.filter(|source| source.is_object()) else {
        return Vec::new();
    };
    let kind = source.get("kind").and_then(Value::as_str);
    if kind == Some("record") {
        return vec![(
            source.get("id").cloned().unwrap_or(Value::Null),
            "/id".to_owned(),
        )];
    }
    if kind == Some("module-route") {
        let mut inputs: Vec<(Value, String)> = source
            .get("params")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, value)| (value.clone(), format!("/params/{index}")))
            .collect();
        inputs.extend(
            members(source.get("query"))
                .map(|(name, value)| (value.clone(), format!("/query/{name}"))),
        );
        return inputs;
    }
    let mut inputs: Vec<(Value, String)> =
        members(source.get("filter").filter(|filter| filter.is_object()))
            .flat_map(|(field, operations)| {
                members(Some(operations)).map(move |(operator, value)| {
                    (value.clone(), format!("/filter/{field}/{operator}"))
                })
            })
            .collect();
    if kind == Some("aggregate")
        && let Some(bucket) = source.get("timeBucket")
    {
        inputs.push((bucket.clone(), "/timeBucket".to_owned()));
    }
    // Kn-dev spec p8/09 R18: a metric source's bindable members besides its filter.
    if kind == Some("metric") {
        for member in METRIC_INPUTS {
            if let Some(value) = source.get(member) {
                inputs.push((value.clone(), format!("/{member}")));
            }
        }
    }
    inputs
}

/// A `metric` source's members that may be bound, besides `filter/*` (kn-dev spec p8/09 R18).
pub(crate) const METRIC_INPUTS: [&str; 4] = ["rangePreset", "rangeFrom", "rangeTo", "timeBucket"];

/// The source names a source's input depends on.
pub(crate) fn source_dependencies(source: Option<&Value>) -> Vec<String> {
    source_inputs(source)
        .iter()
        .filter(|(value, _)| is_binding(value))
        .flat_map(|(value, _)| binding_refs(value))
        .filter(|reference| reference.kind == RefKind::Source)
        .map(|reference| reference.name)
        .collect()
}

/// The source names in dependency order, or `None` for a cycle.
pub(crate) fn source_order(sources: &Map<String, Value>) -> Option<Vec<String>> {
    fn visit(
        name: &str,
        sources: &Map<String, Value>,
        marks: &mut BTreeMap<String, bool>,
        order: &mut Vec<String>,
    ) -> bool {
        if let Some(done) = marks.get(name) {
            return *done;
        }
        marks.insert(name.to_owned(), false);
        for dependency in source_dependencies(sources.get(name)) {
            if sources.contains_key(&dependency) && !visit(&dependency, sources, marks, order) {
                return false;
            }
        }
        marks.insert(name.to_owned(), true);
        order.push(name.to_owned());
        true
    }
    let mut marks = BTreeMap::new();
    let mut order = Vec::new();
    sources
        .keys()
        .all(|name| visit(name, sources, &mut marks, &mut order))
        .then_some(order)
}

/// Every node of a definition, in document order (admission bounded the depth).
pub(crate) fn walk_nodes(nodes: Option<&Value>) -> Vec<&Value> {
    fn walk<'a>(nodes: &'a Value, depth: usize, out: &mut Vec<&'a Value>) {
        let Some(items) = nodes.as_array() else {
            return;
        };
        for node in items {
            out.push(node);
            if depth < MAX_WALK_DEPTH {
                for (_, children) in members(node.get("slots").filter(|slots| slots.is_object())) {
                    walk(children, depth + 1, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(nodes) = nodes {
        walk(nodes, 1, &mut out);
    }
    out
}

/// A view's effective limits (`view-render.v1`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) max_bytes: u64,
    pub(crate) max_nodes: u64,
    pub(crate) max_depth: u64,
    pub(crate) max_sources: u64,
    pub(crate) max_actions: u64,
    pub(crate) max_source_concurrency: u64,
    pub(crate) max_source_page_size: u64,
    pub(crate) max_binding_segments: u64,
    pub(crate) source_timeout_ms: u64,
    pub(crate) max_actions_per_event: u64,
}

/// The seeded defaults of the `ui.views.*` limits (kn-core's settings): the limits of a session
/// with no render read, a component target's (spec p2/46 R37).
pub(crate) const DEFAULT_LIMITS: Limits = Limits {
    max_bytes: 262_144,
    max_nodes: 500,
    max_depth: 32,
    max_sources: 12,
    max_actions: 64,
    max_source_concurrency: 4,
    max_source_page_size: 200,
    max_binding_segments: 16,
    source_timeout_ms: 5000,
    max_actions_per_event: 8,
};

/// The schema ceilings of `view-render.v1`: each effective limit is at least 1 and at most this.
const LIMIT_CEILINGS: [(&str, u64); 10] = [
    ("maxBytes", 16_777_216),
    ("maxNodes", 10_000),
    ("maxDepth", 128),
    ("maxSources", 64),
    ("maxActions", 1024),
    ("maxSourceConcurrency", 16),
    ("maxSourcePageSize", 1000),
    ("maxBindingSegments", 64),
    ("sourceTimeoutMs", 5000),
    ("maxActionsPerEvent", 64),
];

/// The limits, when every one is an integer in its range.
pub(crate) fn limits_of(value: &Value) -> Option<Limits> {
    let mut read = [0_u64; 10];
    for (slot, (name, ceiling)) in read.iter_mut().zip(LIMIT_CEILINGS) {
        let limit = value
            .get(name)
            .filter(|limit| is_safe_integer(limit))
            .and_then(Value::as_f64)?;
        if !(1.0..=ceiling as f64).contains(&limit) {
            return None;
        }
        *slot = limit as u64;
    }
    let [
        max_bytes,
        max_nodes,
        max_depth,
        max_sources,
        max_actions,
        max_source_concurrency,
        max_source_page_size,
        max_binding_segments,
        source_timeout_ms,
        max_actions_per_event,
    ] = read;
    Some(Limits {
        max_bytes,
        max_nodes,
        max_depth,
        max_sources,
        max_actions,
        max_source_concurrency,
        max_source_page_size,
        max_binding_segments,
        source_timeout_ms,
        max_actions_per_event,
    })
}

fn major(version: &str) -> &str {
    version.split('.').next().unwrap_or_default()
}

/// Whether a node of `component_version` may render with a contract of `version` (the same major).
pub(crate) fn compatible(version: &str, component_version: Option<&Value>) -> bool {
    component_version
        .and_then(Value::as_str)
        .is_some_and(|node| major(node) == major(version))
}

/// Whether a binding sits where the props schema does not mark the value bindable.
fn binding_misplaced(schema: &Value, value: &Value) -> bool {
    if is_token(value) {
        return false;
    }
    if is_binding(value) {
        return schema.get("x-kn-bindable") != Some(&Value::Bool(true));
    }
    match value {
        Value::Array(items) => schema
            .get("items")
            .is_some_and(|inner| items.iter().any(|item| binding_misplaced(inner, item))),
        Value::Object(map) => map.iter().any(|(name, member)| {
            schema
                .get("properties")
                .and_then(|properties| properties.get(name))
                .or_else(|| {
                    schema
                        .get("additionalProperties")
                        .filter(|inner| inner.is_object())
                })
                .is_some_and(|inner| binding_misplaced(inner, member))
        }),
        _ => false,
    }
}

fn has_binding(value: &Value) -> bool {
    if is_token(value) {
        return false;
    }
    if is_binding(value) {
        return true;
    }
    match value {
        Value::Array(items) => items.iter().any(has_binding),
        Value::Object(map) => map.values().any(has_binding),
        _ => false,
    }
}

/// Whether a prop names the split's own state entry, which is outside the grammar of an author's
/// name (kn-dev spec p8/36 R22): `state_refs_broken` still wants the entry to exist.
pub(crate) fn is_split_state(prop: &Value, value: &Value) -> bool {
    prop.get("x-kn-state").is_some() && value == crate::controller::split::SPLIT
}

/// Whether one node breaks its component's contract: props, slots and events.
pub(crate) fn contract_broken(patterns: &Patterns, node: &Value, entry: &Value) -> bool {
    let props = node.get("props").and_then(Value::as_object);
    let schema = entry.get("props").unwrap_or(&Value::Null);
    let declared = schema.get("properties").and_then(Value::as_object);
    for name in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !props.is_some_and(|props| props.contains_key(name)) {
            return true;
        }
    }
    for (name, value) in props.into_iter().flatten() {
        let Some(prop) = declared.and_then(|declared| declared.get(name)) else {
            return true;
        };
        if binding_misplaced(prop, value)
            || (!has_binding(value)
                && !is_split_state(prop, value)
                && value_problem(patterns, prop, value).is_some())
        {
            return true;
        }
    }
    let slots = entry.get("slots").and_then(Value::as_array);
    for (name, children) in members(node.get("slots").filter(|slots| slots.is_object())) {
        let slot = slots
            .into_iter()
            .flatten()
            .find(|slot| slot.get("name").and_then(Value::as_str) == Some(name));
        match slot {
            None => return true,
            Some(slot) => {
                let multiple = slot.get("multiple") == Some(&Value::Bool(true));
                if !multiple
                    && children
                        .as_array()
                        .is_some_and(|children| children.len() > 1)
                {
                    return true;
                }
            }
        }
    }
    let events = entry.get("events").and_then(Value::as_array);
    members(node.get("events").filter(|events| events.is_object())).any(|(name, _)| {
        !events
            .into_iter()
            .flatten()
            .any(|event| event.as_str() == Some(name))
    })
}

/// The concrete type of a state entry's schema: its one type other than `null`.
fn state_entry_type(entry: &Value) -> Option<&str> {
    let kind = entry.get("schema")?.get("type")?;
    let types: Vec<&Value> = match kind {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let concrete: Vec<&Value> = types
        .into_iter()
        .filter(|t| t.as_str() != Some("null"))
        .collect();
    match concrete.as_slice() {
        [one] => one.as_str(),
        _ => None,
    }
}

/// Whether a node's `x-kn-state` props name a missing entry or one of another type.
pub(crate) fn state_refs_broken(node: &Value, entry: &Value, state: &Map<String, Value>) -> bool {
    let props = node.get("props");
    members(entry.get("props").and_then(|props| props.get("properties"))).any(|(name, schema)| {
        let Some(writes) = schema.get("x-kn-state") else {
            return false;
        };
        let Some(target) = props
            .and_then(|props| props.get(name))
            .and_then(Value::as_str)
        else {
            return false;
        };
        match state.get(target).filter(|entry| entry.is_object()) {
            None => true,
            Some(declared) => !state_fits(declared, writes.as_str()),
        }
    })
}

/// Whether a state entry holds what an `x-kn-state` prop writes: its one concrete type, or for
/// `string-array` (kn-dev spec p2/44 R4) an `array` of strings.
fn state_fits(declared: &Value, writes: Option<&str>) -> bool {
    if writes != Some("string-array") {
        return state_entry_type(declared) == writes;
    }
    state_entry_type(declared) == Some("array")
        && declared
            .get("schema")
            .and_then(|schema| schema.get("items"))
            .is_some_and(|items| {
                state_entry_type(&serde_json::json!({ "schema": items })) == Some("string")
            })
}

/// The props of `node` marked `x-kn-source`: `(names a declared source, the name)`.
fn source_props<'a>(node: &'a Value, entry: &'a Value) -> impl Iterator<Item = &'a str> + 'a {
    let props = node.get("props");
    members(entry.get("props").and_then(|props| props.get("properties"))).filter_map(
        move |(name, schema)| {
            let marked = schema.get("x-kn-source") == Some(&Value::Bool(true));
            props
                .and_then(|props| props.get(name))
                .and_then(Value::as_str)
                .filter(|_| marked)
        },
    )
}

/// Whether an `x-kn-source` prop names an undeclared source (kn-dev spec p4/16 G2).
pub(crate) fn source_refs_broken(
    node: &Value,
    entry: &Value,
    sources: &Map<String, Value>,
) -> bool {
    source_props(node, entry).any(|name| !sources.contains_key(name))
}

/// The declared sources a node's `x-kn-source` props name: what it reads whole.
pub(crate) fn source_refs(
    node: &Value,
    entry: &Value,
    sources: &Map<String, Value>,
) -> Vec<String> {
    source_props(node, entry)
        .filter(|name| sources.contains_key(*name))
        .map(str::to_owned)
        .collect()
}

/// Whether a contract is authoring code (kn-dev spec ops/ui-portability R6).
pub(crate) fn is_authoring(entry: &Value) -> bool {
    match entry.get("surface").and_then(Value::as_str) {
        None => entry.get("bundle").and_then(Value::as_str) == Some("setup"),
        Some(surface) => surface == "authoring",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{source_dependencies, source_inputs};

    /// Kn-dev spec p8/09 R18: a metric source's inputs are its range members, its bucket and each
    /// filter value, with their pointers; `metric`, `groupBy` and `compareTo` are literals and add
    /// none. A source binding among them is a dependency.
    #[test]
    fn metric_bindings_are_inputs() {
        let source = json!({
            "kind": "metric",
            "metric": "open-tickets",
            "rangePreset": {"$state": "preset"},
            "rangeFrom": {"$state": "from"},
            "rangeTo": "2026-04-01T00:00:00Z",
            "timeBucket": {"$source": "unit", "path": ["data", "unit"]},
            "groupBy": ["team"],
            "filter": {"team": {"eq": {"$route": "team"}}},
            "compareTo": "previous"
        });
        let pointers: Vec<String> = source_inputs(Some(&source))
            .into_iter()
            .map(|(_, pointer)| pointer)
            .collect();
        assert_eq!(
            pointers,
            [
                "/filter/team/eq",
                "/rangePreset",
                "/rangeFrom",
                "/rangeTo",
                "/timeBucket"
            ]
        );
        assert_eq!(source_dependencies(Some(&source)), ["unit"]);
        let bare = json!({"kind": "metric", "metric": "open-tickets"});
        assert!(source_inputs(Some(&bare)).is_empty());
    }
}
