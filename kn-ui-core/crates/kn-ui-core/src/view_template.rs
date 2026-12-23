//! View templates (kn-dev spec p8/33): a `view.v1` definition that names no collection and no
//! field, filled against one collection definition into an ordinary view. One generic function
//! fills any template; no template has code. The markers (`view-template.v1`): `{"$fill":
//! <selector>}` where a value stands, `{"$nodes": <selector>}` as an item of a node list, and the
//! node members `when`, `unless` and `optional`. The fill is pure and deterministic; the node
//! builders of `fields.*` and `relatedTabs` are the generated record page's own
//! (`record_view`). Permissions are not applied here: the collection definition is the one the
//! author reads, so a field the author cannot read is not placed.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::fields::{fields_of, is_audit_field, name_of};
use crate::json::str_of;
use crate::record_view::{Nodes, highlight_fields_of, related_of, related_sources, stage_field_of};

/// What the template makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An ordinary view.
    View,
    /// A record page: the fill's root must be a `kn.record-detail` of the collection.
    DetailPage,
}

impl Kind {
    /// `view` or `detail.page`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "view" => Some(Self::View),
            "detail.page" => Some(Self::DetailPage),
            _ => None,
        }
    }
}

/// Why the template cannot be filled: a required component the author lacks, or a record page
/// without its root.
enum Unavailable {
    Component(String),
    Root,
}

impl Unavailable {
    fn to_json(&self) -> Value {
        match self {
            Self::Component(key) => json!({"reason": "component", "component": key}),
            Self::Root => json!({"reason": "root"}),
        }
    }
}

/// The selectors of R3: a value, or nothing (`$fill` then removes its member).
struct Values<'a> {
    schema: &'a Value,
}

impl Values<'_> {
    fn fields(&self) -> &[Value] {
        fields_of(self.schema)
    }

    fn display(&self) -> Option<&str> {
        let name = str_of(self.schema, "displayField")?;
        self.fields()
            .iter()
            .any(|field| name_of(field) == name)
            .then_some(name)
    }

    fn stage(&self) -> Option<&str> {
        stage_field_of(self.schema).map(name_of)
    }

    /// The first key field that is a to-one reference, else the first such field that is not an
    /// audit field.
    fn reference(&self) -> Option<&str> {
        let reference =
            |field: &&Value| matches!(str_of(field, "type"), Some("LOOKUP" | "MASTER_DETAIL"));
        let key = highlight_fields_of(self.schema);
        key.iter()
            .filter_map(|name| self.fields().iter().find(|field| name_of(field) == name))
            .find(reference)
            .or_else(|| {
                self.fields()
                    .iter()
                    .filter(|field| !is_audit_field(field))
                    .find(reference)
            })
            .map(name_of)
    }

    fn value(&self, selector: &str) -> Option<Value> {
        let strings = |names: Vec<String>| (!names.is_empty()).then(|| Value::from(names));
        match selector {
            "collection" => str_of(self.schema, "name").map(Value::from),
            "displayField" => self.display().map(Value::from),
            "stageField" => self.stage().map(Value::from),
            "referenceField" => self.reference().map(Value::from),
            "keyFields" => strings(highlight_fields_of(self.schema)),
            "listColumns" => {
                let mut columns: Vec<String> = Vec::new();
                let head = [self.display(), self.stage()];
                for name in head
                    .into_iter()
                    .flatten()
                    .map(str::to_owned)
                    .chain(highlight_fields_of(self.schema))
                {
                    if !columns.contains(&name) {
                        columns.push(name);
                    }
                }
                strings(columns)
            }
            _ => None,
        }
    }

    /// The fields of a `fields.*` selector. `key` and `rest` share no field with each other or
    /// with `audit` (R4).
    fn node_fields(&self, selector: &str) -> Vec<&Value> {
        let own = || self.fields().iter().filter(|field| !is_audit_field(field));
        let key = highlight_fields_of(self.schema);
        match selector {
            "fields.key" => key
                .iter()
                .filter_map(|name| own().find(|field| name_of(field) == name))
                .collect(),
            "fields.rest" => own()
                .filter(|field| !key.iter().any(|name| name == name_of(field)))
                .collect(),
            "fields.audit" => self
                .fields()
                .iter()
                .filter(|field| is_audit_field(field))
                .collect(),
            "fields.all" => own().collect(),
            _ => Vec::new(),
        }
    }

    /// Whether the selector of a `when` or `unless` has nothing to give.
    fn is_empty(&self, selector: &str) -> bool {
        match selector {
            "relatedTabs" => related_of(self.schema).is_empty(),
            other if other.starts_with("fields.") => self.node_fields(other).is_empty(),
            other => self.value(other).is_none(),
        }
    }
}

struct Fill<'a> {
    values: Values<'a>,
    nodes: Nodes<'a>,
    omitted: Vec<Value>,
    /// Whether `relatedTabs` was placed: its count sources are then added.
    related: bool,
}

impl Fill<'_> {
    /// A value with every `$fill` replaced, or removed when its selector is empty.
    fn value(&self, value: &Value) -> Option<Value> {
        match value {
            Value::Object(map) if map.contains_key("$fill") => map
                .get("$fill")
                .and_then(Value::as_str)
                .and_then(|selector| self.values.value(selector)),
            Value::Object(map) => Some(Value::Object(
                map.iter()
                    .filter_map(|(key, inner)| Some((key.clone(), self.value(inner)?)))
                    .collect(),
            )),
            Value::Array(items) => Some(Value::Array(
                items.iter().filter_map(|item| self.value(item)).collect(),
            )),
            other => Some(other.clone()),
        }
    }

    fn list(&mut self, items: &[Value]) -> Result<Vec<Value>, Unavailable> {
        let mut out = Vec::new();
        for item in items {
            if let Some(selector) = str_of(item, "$nodes") {
                out.extend(self.expand(selector));
            } else if let Some(node) = self.node(item)? {
                out.push(node);
            }
        }
        Ok(out)
    }

    fn expand(&mut self, selector: &str) -> Vec<Value> {
        if selector == "relatedTabs" {
            let related = related_of(self.values.schema);
            if related.is_empty() {
                // R14 words this one too: nothing else says why there are no tabs.
                self.omitted
                    .push(json!({"reason": "selector", "selector": selector}));
            } else {
                self.related = true;
            }
            return self.nodes.related_tabs(&related);
        }
        let fields = self.values.node_fields(selector);
        self.nodes.fields(&fields)
    }

    /// Whether the author's catalog has `node`'s component for a view, at its major version.
    fn catalogued(&self, node: &Value) -> Option<&str> {
        let entry = self.nodes.catalog.get(str_of(node, "type")?)?;
        let version = str_of(entry, "version")?;
        let placed = entry
            .get("placements")
            .and_then(Value::as_array)
            .is_none_or(|list| list.is_empty() || list.iter().any(|p| p == "view"));
        let major = |text: &str| text.split('.').next().map(str::to_owned);
        (placed && major(version) == str_of(node, "componentVersion").and_then(major))
            .then_some(version)
    }

    /// The filled node; `None` when `when`, `unless` or an unbuilt optional block dropped it.
    fn node(&mut self, node: &Value) -> Result<Option<Value>, Unavailable> {
        let id = str_of(node, "id").unwrap_or_default().to_owned();
        for (member, wanted) in [("when", false), ("unless", true)] {
            if let Some(selector) = str_of(node, member)
                && self.values.is_empty(selector) != wanted
            {
                self.omitted
                    .push(json!({"id": id, "reason": "selector", "selector": selector}));
                return Ok(None);
            }
        }
        let mut version = None;
        if str_of(node, "kind") == Some("component") {
            match self.catalogued(node) {
                Some(found) => version = Some(found.to_owned()),
                None => {
                    let component = str_of(node, "type").unwrap_or_default().to_owned();
                    if node.get("optional") == Some(&Value::Bool(true)) {
                        self.omitted
                            .push(json!({"id": id, "reason": "component", "component": component}));
                        return Ok(None);
                    }
                    return Err(Unavailable::Component(component));
                }
            }
        }
        let mut out = Map::new();
        for (key, value) in node.as_object().into_iter().flatten() {
            match key.as_str() {
                "when" | "unless" | "optional" => {}
                "slots" => {
                    let mut slots = Map::new();
                    // By name, so `omitted` does not depend on the JSON map's key order.
                    let named: BTreeMap<&String, &Value> =
                        value.as_object().into_iter().flatten().collect();
                    for (name, children) in named {
                        let children = children.as_array().map_or(&[][..], Vec::as_slice);
                        slots.insert(name.clone(), Value::Array(self.list(children)?));
                    }
                    out.insert(key.clone(), Value::Object(slots));
                }
                _ => {
                    if let Some(filled) = self.value(value) {
                        out.insert(key.clone(), filled);
                    }
                }
            }
        }
        if let Some(version) = version {
            out.insert("componentVersion".to_owned(), Value::from(version));
        }
        Ok(Some(Value::Object(out)))
    }

    fn definition(&mut self, template: &Value) -> Result<Value, Unavailable> {
        let mut out = Map::new();
        for (key, value) in template.as_object().into_iter().flatten() {
            if key == "nodes" {
                let nodes = value.as_array().map_or(&[][..], Vec::as_slice);
                out.insert(key.clone(), Value::Array(self.list(nodes)?));
            } else if let Some(filled) = self.value(value) {
                out.insert(key.clone(), filled);
            }
        }
        if self.related {
            let sources = out
                .entry("sources")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(sources) = sources.as_object_mut() {
                sources.extend(related_sources(&related_of(self.values.schema)));
            }
        }
        match self.nodes.missing.take() {
            Some(key) => Err(Unavailable::Component(key)),
            None => Ok(Value::Object(out)),
        }
    }
}

/// Fills `template` (a `view-template.v1` definition) against `schema` (a collection definition's
/// attributes) at `catalog`'s versions: `{definition, omitted}` or `{unavailable, omitted}`
/// (kn-dev spec p8/33 R7–R11). `omitted` lists what a selector or an unbuilt optional block left
/// out, a node list in order and a node's slots by name.
pub(crate) fn fill(
    template: &Value,
    kind: Kind,
    schema: &Value,
    catalog: &BTreeMap<String, Value>,
) -> Value {
    let mut fill = Fill {
        values: Values { schema },
        nodes: Nodes {
            catalog,
            missing: None,
        },
        omitted: Vec::new(),
        related: false,
    };
    let filled = fill.definition(template).and_then(|definition| {
        let collection = str_of(schema, "name").unwrap_or_default();
        if kind == Kind::DetailPage
            && !core_views::is_record_page(&definition, core_views::RECORD_DETAIL, collection)
        {
            return Err(Unavailable::Root);
        }
        Ok(definition)
    });
    let omitted = Value::Array(fill.omitted);
    match filled {
        Ok(definition) => json!({"definition": definition, "omitted": omitted}),
        Err(unavailable) => json!({"unavailable": unavailable.to_json(), "omitted": omitted}),
    }
}

#[cfg(test)]
mod tests;
