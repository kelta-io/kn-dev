//! Admission (kn-dev spec p2/46 R3, R37, R45): a rendered view is checked with
//! `core_views::definition::validate`, the same code kn-core runs at write time, over the catalog
//! the core was given. The server stays the authority (R61); this refuses a skewed or malformed
//! answer as a whole. A problem that belongs to one node (its contract with the catalog, its
//! fields, its renderers) never refuses the view: the projection draws that node as an error
//! instead (spec p2/29 R7), so skew does not take a page down.

use std::collections::BTreeMap;

use core_formula::ValueType;
use core_views::{
    Area, Catalog, CollectionField, Descriptor, Input, Metric, ModuleRoute, Severity, Slot,
    validate,
};
use serde_json::Value;

use crate::check::Limits;
use crate::json::str_of;

/// The catalog the core holds, as `core_views` reads it. The core knows components only: every
/// tenant fact (routes, flows, adapters, module routes, fields) answers "may exist", so an
/// published check refuses only what the view itself gets wrong.
pub(crate) struct ServedCatalog {
    components: BTreeMap<String, Descriptor>,
}

impl ServedCatalog {
    /// Reads the served catalog entries (`kn-protocol/schemas/ui/catalog-entry`): `props` is the
    /// props schema and `events` a list of names.
    pub(crate) fn new(entries: &BTreeMap<String, Value>) -> Self {
        let components = entries
            .iter()
            .filter_map(|(key, entry)| Some((key.clone(), descriptor(key, entry)?)))
            .collect();
        Self { components }
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn descriptor(key: &str, entry: &Value) -> Option<Descriptor> {
    let row = entry.as_object()?;
    let mut placements = strings(entry.get("placements"));
    if placements.is_empty() {
        placements.push("view".to_owned());
    }
    Some(Descriptor {
        key: key.to_owned(),
        version: str_of(entry, "version")?.to_owned(),
        placements,
        bundle: str_of(entry, "bundle").map(str::to_owned),
        authoring: core_views::portability::is_authoring(row),
        renderers: core_views::portability::renderers_of(row),
        props_schema: entry
            .get("props")
            .or_else(|| entry.get("propsSchema"))
            .cloned()
            .unwrap_or(Value::Null),
        events: entry
            .get("events")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|event| {
                event
                    .as_str()
                    .or_else(|| str_of(event, "name"))
                    .map(str::to_owned)
            })
            .collect(),
        slots: entry
            .get("slots")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|slot| {
                Some(Slot {
                    name: str_of(slot, "name")?.to_owned(),
                    multiple: slot
                        .get("multiple")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    conditional: slot
                        .get("conditional")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    accepts: slot.get("accepts").and_then(Value::as_array).map(|keys| {
                        keys.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    }),
                })
            })
            .collect(),
        author_permission: None,
        state_init: str_of(entry, "stateInit").map(str::to_owned),
    })
}

impl Catalog for ServedCatalog {
    fn component(&self, key: &str) -> Option<&Descriptor> {
        self.components.get(key)
    }
    fn route(&self, _name: &str) -> bool {
        true
    }
    fn adapter(&self, _adapter: &str, _operation: &str) -> bool {
        true
    }
    fn flow(&self, _name: &str) -> bool {
        true
    }
    fn module_route(&self, _module: &str, _route: &str) -> Option<ModuleRoute> {
        Some(ModuleRoute {
            stars: None,
            readable: true,
        })
    }
    /// Kn-dev spec p8/09 R18: a client never refuses a view over a metric. Every well-formed name
    /// is a metric with any dimensions; that the caller may read it is the results route's answer.
    fn metric(&self, _name: &str) -> Option<Metric> {
        Some(Metric { dimensions: None })
    }
    fn field_type(&self, _collection: &str, _field: &str) -> Option<ValueType> {
        None
    }
    fn collection_fields(&self, _collection: &str) -> Option<&[CollectionField]> {
        None
    }
}

/// The codes that are one node's: its contract with the catalog, drawn as that node's error.
const NODE_LOCAL: [&str; 16] = [
    "VIEW_COMPONENT_UNKNOWN",
    "VIEW_COMPONENT_VERSION",
    "VIEW_COMPONENT_PLACEMENT",
    "VIEW_PROP_INVALID",
    "VIEW_PROP_UNKNOWN",
    "VIEW_PROP_REQUIRED",
    "VIEW_SLOT_INVALID",
    "VIEW_SLOT_UNKNOWN",
    "VIEW_EVENT_UNKNOWN",
    "VIEW_RENDERER_MISSING",
    "VIEW_SETUP_CODE",
    "VIEW_FIELD_UNKNOWN",
    "VIEW_FIELD_DUPLICATE",
    "VIEW_FORM_REQUIRED_FIELD_MISSING",
    "VIEW_STATE_ASSIGNMENT",
    "VIEW_ADAPTER_UNAVAILABLE",
];

/// Whether a diagnostic is about one node's props (a state or source a prop names): the
/// projection decides those per node (`state_refs_broken`, `source_refs_broken`).
fn in_props(pointer: &str) -> bool {
    pointer.starts_with("/nodes/") && pointer.contains("/props")
}

/// The view-wide refusals of `definition`, as `(code, pointer)`, in document order.
pub(crate) fn refusals(
    definition: &Value,
    area: &str,
    catalog: &ServedCatalog,
    limits: &Limits,
    report: bool,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if definition.to_string().len() as u64 > limits.max_bytes {
        out.push(("VIEW_LIMIT_EXCEEDED", String::new()));
    }
    let required: [String; 0] = [];
    let report = validate(&Input {
        definition,
        published: true,
        area: match area {
            "app" => Area::App,
            "portal" => Area::Portal,
            _ => Area::Setup,
        },
        catalog,
        limits: core_views::Limits {
            max_bytes: limits.max_bytes,
            max_nodes: limits.max_nodes,
            max_depth: limits.max_depth,
            max_sources: limits.max_sources,
            max_actions: limits.max_actions,
            max_source_concurrency: limits.max_source_concurrency,
            max_source_page_size: limits.max_source_page_size,
            max_binding_segments: limits.max_binding_segments,
            source_timeout_ms: limits.source_timeout_ms,
            max_actions_per_event: limits.max_actions_per_event,
        },
        required_renderers: &required,
        existing: true,
        report_layout: report,
    });
    out.extend(
        report
            .diagnostics
            .into_iter()
            .filter(|item| item.severity == Severity::Error)
            .filter(|item| !NODE_LOCAL.contains(&item.code) && !in_props(&item.pointer))
            .map(|item| (item.code, item.pointer)),
    );
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::{ServedCatalog, refusals};
    use crate::check::limits_of;

    const CORPUS: &str = include_str!("../../../../kn-protocol/schemas/ui/view-corpus.v1.json");
    const LIMITS: &str = r#"{"maxBytes":262144,"maxNodes":500,"maxDepth":32,"maxSources":12,"maxActions":64,
        "maxSourceConcurrency":4,"maxSourcePageSize":200,"maxBindingSegments":16,"sourceTimeoutMs":5000,
        "maxActionsPerEvent":8}"#;

    /// Kn-dev spec p8/09 R18: the served catalog answers every metric as found with any
    /// dimensions, so a metric source naming a metric the client cannot know, grouped and
    /// filtered by any field, is admitted; only its shape is refused.
    #[test]
    fn served_metric_is_permissive() {
        use super::Catalog as _;
        let catalog = ServedCatalog::new(&BTreeMap::new());
        assert_eq!(
            catalog.metric("anything"),
            Some(super::Metric { dimensions: None })
        );
        let limits = limits_of(&serde_json::from_str(LIMITS).unwrap()).unwrap();
        let view = |source: Value| {
            serde_json::json!({"schemaVersion": 1, "state": {}, "sources": {"m": source},
                "actions": {}, "nodes": []})
        };
        let admitted = view(
            serde_json::json!({"kind": "metric", "metric": "closed-tickets",
            "groupBy": ["region"], "filter": {"owner": {"eq": "me"}}, "timeBucket": "week"}),
        );
        assert_eq!(refusals(&admitted, "app", &catalog, &limits, false), []);
        let malformed = view(serde_json::json!({"kind": "metric", "metric": "Closed Tickets"}));
        assert_eq!(
            refusals(&malformed, "app", &catalog, &limits, false),
            [("VIEW_SOURCE_INVALID", "/sources/m/metric".to_owned())]
        );
    }

    /// Kn-dev spec p8/24 R1, R3, R4: the corpus's `visibleWhen` cases refuse the whole view
    /// here too, but those that need the collection's fields, which only the server holds.
    #[test]
    fn mirrors_visible_when_corpus() {
        let corpus: Value = serde_json::from_str(CORPUS).unwrap();
        let entries: BTreeMap<String, Value> = corpus["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry["key"].as_str().unwrap().to_owned(), entry.clone()))
            .collect();
        let catalog = ServedCatalog::new(&entries);
        let limits = limits_of(&serde_json::from_str(LIMITS).unwrap()).unwrap();
        let mut seen = 0;
        for case in corpus["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            if !name.starts_with("visible-when-") {
                continue;
            }
            seen += 1;
            let found = refusals(
                &case["definition"],
                "app",
                &catalog,
                &limits,
                case["report"] == true,
            );
            let expected: Vec<(&str, String)> = case["errors"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|_| case["serverOnly"] != Value::Bool(true))
                .map(|error| {
                    (
                        error["code"].as_str().unwrap(),
                        error["pointer"].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            assert_eq!(found, expected, "{name}");
        }
        assert!(seen >= 8, "{seen}");
    }

    /// Spec p2/46 R3: the shared corpus through the core's admission. Every valid case is
    /// admitted; each expected error is a refusal exactly when it is view-wide, and a node's
    /// error otherwise, unless the case is `serverOnly`.
    #[test]
    fn view_corpus() {
        let corpus: Value = serde_json::from_str(CORPUS).unwrap();
        let entries: BTreeMap<String, Value> = corpus["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry["key"].as_str().unwrap().to_owned(), entry.clone()))
            .collect();
        let catalog = ServedCatalog::new(&entries);
        let limits = limits_of(&serde_json::from_str(LIMITS).unwrap()).unwrap();
        for case in corpus["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let area = case["area"].as_str().unwrap_or("app");
            let found = refusals(
                &case["definition"],
                area,
                &catalog,
                &limits,
                case["report"] == true,
            );
            if case["valid"] == Value::Bool(true) {
                assert!(found.is_empty(), "{name}: refused {found:?}");
            }
            for expected in case["errors"].as_array().unwrap() {
                let code = expected["code"].as_str().unwrap();
                let pointer = expected["pointer"].as_str().unwrap();
                let wanted = found.iter().any(|(c, p)| *c == code && p == pointer);
                let left_to_node = super::NODE_LOCAL.contains(&code) || super::in_props(pointer);
                // A `serverOnly` case needs a tenant fact (a field's type, a record action's
                // placement) that only the server's catalog holds.
                let server_only = case["serverOnly"] == Value::Bool(true);
                assert!(
                    wanted != left_to_node || server_only,
                    "{name}: {code} at {pointer}: refused {wanted}, left to the node {left_to_node}"
                );
            }
        }
    }
}
