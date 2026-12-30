//! Kn-dev spec p8/17 R4, R5: `describe_view_components` and the resources `kn://components` and
//! `kn://components/{key}`: the blocks a view may place, as the caller may know them.
//!
//! Two catalogs. `tenant` is the tenant's `components` rows, read as the caller through
//! `GET /api/admin/config/types/components/items`: only a config reader (`VIEW_SETUP` on the meet)
//! may ask for it, and it is a reader's default. `view-app` is the view app's catalog (kn-protocol
//! `ui/mcp-view/catalog.json`, the blocks `show_view` draws), with each block's `displayName` and
//! `description` from the tenant catalog when the caller reads it, else from kn-shell's seeded
//! catalog (`kn-shell/catalog/components.json`, the `@kn/blocks` entries as packaged).
//!
//! Without `keys` the answer is an index (one short entry per block, by key); with `keys` it is the
//! whole descriptor of each named block. Both documents are kn-protocol
//! `schemas/mcp/components.v1.schema.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use http::StatusCode;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::describe::{Definition, refusal};
use crate::metrics::{CatalogPart, Metrics};
use crate::parts::{Needs, Source};
use crate::platform::{Api, ApiCall, ApiError};
use crate::results::Over;
use crate::tools::{ToolResult, platform_error, problems, sized};

/// The tool's name.
pub const DESCRIBE_VIEW_COMPONENTS: &str = "describe_view_components";
/// An unknown or unreadable block key.
pub const COMPONENT_NOT_FOUND: &str = "COMPONENT_NOT_FOUND";
/// The index resource.
pub const COMPONENTS_URI: &str = "kn://components";
/// A descriptor resource's prefix.
pub const COMPONENT_PREFIX: &str = "kn://components/";
/// The descriptor template.
pub const COMPONENT_TEMPLATE: &str = "kn://components/{key}";

/// kn-protocol `schemas/mcp/components.v1.schema.json`, through the link `mcp-schemas`: the
/// documents R4 and R5 answer.
pub const SCHEMA: &str = include_str!("../mcp-schemas/components.v1.schema.json");
/// `catalog: tenant`.
pub const TENANT: &str = "tenant";
/// `catalog: view-app`.
pub const VIEW_APP: &str = "view-app";
/// At most this many keys per call.
pub const MAX_KEYS: usize = 20;
/// At most this many tenant rows are read.
pub const MAX_TENANT_ROWS: usize = 500;

/// What a block keeps in an index that is over the bound: enough to choose it, then `keys` reads it.
/// A `setup` block, which no view of a tenant places, keeps no `description` either.
const SHORT: [&str; 6] = [
    "key",
    "version",
    "displayName",
    "description",
    "viewApp",
    "setup",
];

/// kn-shell's seeded catalog: the packaged `displayName` and `description` of every block.
const SHELL_CATALOG: &str = include_str!("../shell-catalog/components.json");

/// kn-shell's seeded rows, by key.
static SEEDED: LazyLock<BTreeMap<String, Value>> = LazyLock::new(|| {
    let document: Value = serde_json::from_str(SHELL_CATALOG).unwrap_or(Value::Null);
    let rows = match &document {
        Value::Array(rows) => rows.clone(),
        Value::Object(members) => members
            .get("records")
            .or_else(|| members.get("components"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    rows.into_iter()
        .filter_map(|row| Some((row.get("key")?.as_str()?.to_owned(), row)))
        .collect()
});

/// The view app's rows, by key (kn-protocol `ui/mcp-view/catalog.json`).
static VIEW_APP_ROWS: LazyLock<BTreeMap<String, Value>> = LazyLock::new(|| {
    let document: Value = serde_json::from_str(crate::view::VIEW_CATALOG).unwrap_or(Value::Null);
    document
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row.get("key")?.as_str()?.to_owned(), row.clone())))
        .collect()
});

/// Whether `catalog`'s caller gets the tool: `show_view` is listed to them, or they read config
/// types (R4).
pub fn listed(catalog: &Catalog) -> bool {
    crate::view::listed(catalog) || catalog.reads_config()
}

/// The catalogs this caller may name, its default first.
pub fn choices(catalog: &Catalog) -> Vec<&'static str> {
    if catalog.reads_config() {
        vec![TENANT, VIEW_APP]
    } else {
        vec![VIEW_APP]
    }
}

/// The tool's input schema for this caller.
pub fn input(catalog: &Catalog) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "keys": {"type": "array", "minItems": 1, "maxItems": MAX_KEYS, "uniqueItems": true,
                "items": {"type": "string", "minLength": 1, "maxLength": 200},
                "description": "The blocks to describe in full. Without keys, the index of every block."},
            "catalog": {"type": "string", "enum": choices(catalog),
                "description": "tenant: the blocks a saved view may place in this workspace (config readers). view-app: the blocks show_view draws."}
        }
    })
}

/// `tools/list`'s entry, when [`listed`].
pub fn definition(catalog: &Catalog) -> Option<Definition> {
    listed(catalog).then(|| Definition::own(json!({
        "name": DESCRIBE_VIEW_COMPONENTS,
        "title": "Describe view components",
        "description": "Describes the blocks a view.v1 definition may place: without keys an index (each block's key, version, description, placements, slots, events, bindable props and required props), with keys each block's whole descriptor (its props schema with the x-kn-* annotations, stateInit and a11y). Read it before writing a view for show_view, show_record or plan_config; read kn://docs/views for the language. The plan checks views and fields, so plan_config names a wrong prop at its pointer.",
        "inputSchema": input(catalog),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
    })))
}

/// The JSON pointers, into a block's props, of the props whose schema says `x-kn-bindable: true`,
/// at any depth (`*` stands for any array index or map key).
pub fn bindable(schema: &Value) -> Vec<String> {
    let mut found = BTreeSet::new();
    walk(schema, "", &mut found);
    found.into_iter().collect()
}

fn walk(schema: &Value, at: &str, found: &mut BTreeSet<String>) {
    let Some(members) = schema.as_object() else {
        return;
    };
    if !at.is_empty() && members.get("x-kn-bindable") == Some(&Value::Bool(true)) {
        found.insert(at.to_owned());
    }
    if let Some(properties) = members.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            walk(
                property,
                &format!("{at}/{}", crate::tools::escape(name)),
                found,
            );
        }
    }
    for any in ["items", "additionalProperties"] {
        if let Some(inner) = members.get(any) {
            walk(inner, &format!("{at}/*"), found);
        }
    }
    for combinator in ["oneOf", "anyOf", "allOf"] {
        for branch in members
            .get(combinator)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            walk(branch, at, found);
        }
    }
    for branch in ["then", "else"] {
        if let Some(inner) = members.get(branch) {
            walk(inner, at, found);
        }
    }
}

/// One block's index entry. `row` is the catalog's row (a tenant item's `content`, or a view app
/// row); `named` the row whose `displayName` and `description` it shows.
fn entry(row: &Value, named: Option<&Value>, view_app: bool) -> Value {
    let props = row.get("propsSchema").cloned().unwrap_or(Value::Null);
    let text = |member: &str| {
        named
            .and_then(|n| n.get(member))
            .or_else(|| row.get(member))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let slots: Vec<Value> = row
        .get("slots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|slot| {
            Some(json!({"name": slot.get("name")?.as_str()?,
                "multiple": slot.get("multiple").and_then(Value::as_bool).unwrap_or(false)}))
        })
        .collect();
    let events: Vec<Value> = row
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|event| {
            event
                .as_str()
                .or_else(|| event.get("name")?.as_str())
                .map(|name| json!(name))
        })
        .collect();
    let mut entry = json!({
        "key": row.get("key").cloned().unwrap_or(Value::Null),
        "version": row.get("version").cloned().unwrap_or(Value::Null),
        "displayName": text("displayName"),
        "description": text("description"),
        "placements": row.get("placements").cloned().unwrap_or_else(|| json!([])),
        "slots": slots,
        "events": events,
        "bindable": bindable(&props),
        "required": props.get("required").cloned().unwrap_or_else(|| json!([])),
        "viewApp": view_app,
    });
    if row.get("bundle").and_then(Value::as_str) == Some("setup") {
        entry["setup"] = json!(true);
    }
    entry
}

/// One block's whole descriptor: its index entry, its props schema as stored, `stateInit` and
/// `a11y`.
fn descriptor(row: &Value, named: Option<&Value>, view_app: bool) -> Value {
    let mut whole = entry(row, named, view_app);
    whole["propsSchema"] = row.get("propsSchema").cloned().unwrap_or_else(|| json!({}));
    whole["stateInit"] = row.get("stateInit").cloned().unwrap_or(Value::Null);
    whole["a11y"] = named
        .and_then(|n| n.get("a11y"))
        .or_else(|| row.get("a11y"))
        .cloned()
        .unwrap_or(Value::Null);
    whole
}

/// The blocks of one catalog, by key, for this caller: `(row, named row, viewApp)`.
struct Blocks {
    name: &'static str,
    rows: BTreeMap<String, (Value, Option<Value>, bool)>,
}

impl Blocks {
    /// The view app's blocks, named from `tenant` (the caller's rows, when read) or the seed.
    fn view_app(tenant: Option<&BTreeMap<String, Value>>) -> Self {
        let rows = VIEW_APP_ROWS
            .iter()
            .map(|(key, row)| {
                let named = tenant
                    .and_then(|rows| rows.get(key))
                    .or_else(|| SEEDED.get(key))
                    .cloned();
                (key.clone(), (row.clone(), named, true))
            })
            .collect();
        Self {
            name: VIEW_APP,
            rows,
        }
    }

    /// The tenant's rows; a block the view app draws says so.
    fn tenant(rows: &BTreeMap<String, Value>) -> Self {
        let rows = rows
            .iter()
            .map(|(key, row)| {
                (
                    key.clone(),
                    (row.clone(), None, VIEW_APP_ROWS.contains_key(key)),
                )
            })
            .collect();
        Self { name: TENANT, rows }
    }

    fn index(&self) -> Value {
        let components: Vec<Value> = self
            .rows
            .values()
            .map(|(row, named, view_app)| entry(row, named.as_ref(), *view_app))
            .collect();
        json!({"catalog": self.name, "components": components})
    }

    /// The index, or over `max_bytes` each block's [`SHORT`] members only (kn-dev spec p8/41 R21).
    fn listing(&self, max_bytes: usize, over: &Over) -> ToolResult {
        let mut index = self.index();
        if serde_json::to_vec(&index).is_ok_and(|bytes| bytes.len() <= max_bytes) {
            return ToolResult::ok(index);
        }
        for entry in index["components"].as_array_mut().into_iter().flatten() {
            if let Some(entry) = entry.as_object_mut() {
                let setup = entry.contains_key("setup");
                entry.retain(|member, _| {
                    SHORT.contains(&member.as_str()) && !(setup && member == "description")
                });
            }
        }
        index["shortened"] = json!(true);
        sized(ToolResult::ok(index), max_bytes, over)
    }
}

/// `GET /api/admin/config/types/components/items` as the caller: the live rows' `content`, by key.
async fn tenant_rows(api: &dyn Api) -> Result<BTreeMap<String, Value>, ApiError> {
    let query = vec![
        ("page[size]".to_owned(), MAX_TENANT_ROWS.to_string()),
        ("page[number]".to_owned(), "1".to_owned()),
    ];
    let document = api
        .send(ApiCall::get(
            &["admin", "config", "types", "components", "items"],
            query,
        ))
        .await?;
    Ok(document
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.pointer("/attributes/deleted").and_then(Value::as_bool) != Some(true))
        .filter_map(|item| {
            let content = item.pointer("/attributes/content")?.clone();
            let key = content.get("key")?.as_str()?.to_owned();
            Some((key, content))
        })
        .collect())
}

/// The catalog `asked` (or the caller's default), read as the caller.
async fn blocks(
    catalog: &Catalog,
    api: &dyn Api,
    asked: Option<&str>,
    metrics: &Metrics,
) -> Result<Blocks, ApiError> {
    let name = asked.unwrap_or(choices(catalog)[0]);
    let tenant = if catalog.reads_config() {
        let read = tenant_rows(api).await;
        metrics.catalog_read(CatalogPart::Components, read.is_ok());
        match (read, name) {
            (Ok(rows), _) => Some(rows),
            (Err(error), TENANT) => return Err(error),
            // The view app's catalog stands without the tenant's names.
            (Err(_), _) => None,
        }
    } else {
        None
    };
    Ok(match (name, tenant) {
        (TENANT, Some(rows)) => Blocks::tenant(&rows),
        (_, tenant) => Blocks::view_app(tenant.as_ref()),
    })
}

/// `describe_view_components` (R4).
pub async fn call(
    catalog: &Catalog,
    api: &dyn Api,
    arguments: &Value,
    max_result_bytes: usize,
    metrics: &Metrics,
) -> ToolResult {
    if let Some(refused) = refusal(problems(&input(catalog), arguments)) {
        return refused;
    }
    let over = Over::of(DESCRIBE_VIEW_COMPONENTS, arguments);
    let asked = arguments.get("catalog").and_then(Value::as_str);
    let blocks = match blocks(catalog, api, asked, metrics).await {
        Ok(blocks) => blocks,
        Err(error) => return platform_error(error, max_result_bytes, &over),
    };
    let Some(keys) = arguments.get("keys").and_then(Value::as_array) else {
        return blocks.listing(max_result_bytes, &over);
    };
    let (found, errors) = described(&blocks, keys.iter().filter_map(Value::as_str));
    let mut document = json!({"catalog": blocks.name, "components": found});
    if !errors.is_empty() {
        document["errors"] = json!(errors);
    }
    if found_none(&document) {
        let mut extra = Map::new();
        extra.insert("errors".into(), json!(errors));
        return ToolResult::local(
            StatusCode::NOT_FOUND,
            COMPONENT_NOT_FOUND,
            format!(
                "No block of the {} catalog has these keys; call describe_view_components without keys for the index",
                blocks.name
            ),
            extra,
        );
    }
    sized(ToolResult::ok(document), max_result_bytes, &over)
}

fn found_none(document: &Value) -> bool {
    document["components"].as_array().is_none_or(Vec::is_empty)
}

/// The descriptors of `keys`, and a `COMPONENT_NOT_FOUND` error at `/keys/<n>` for each unknown one.
fn described<'k>(blocks: &Blocks, keys: impl Iterator<Item = &'k str>) -> (Vec<Value>, Vec<Value>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    for (index, key) in keys.enumerate() {
        match blocks.rows.get(key) {
            Some((row, named, view_app)) => found.push(descriptor(row, named.as_ref(), *view_app)),
            None => errors.push(json!({
                "status": "404",
                "code": COMPONENT_NOT_FOUND,
                "detail": format!("The {} catalog has no block {key}", blocks.name),
                "source": {"pointer": format!("/keys/{index}")},
            })),
        }
    }
    (found, errors)
}

/// `resources/read` of `kn://components` or `kn://components/{key}` (R5), as the caller: the
/// documents of R4 in the caller's default catalog. `None` for a URI of neither form, `-32002`
/// (`Ok(None)` inside) for a key the catalog lacks or a caller who gets no tool.
pub async fn read(
    uri: &str,
    api: &dyn Api,
    source: &Source<'_>,
    metrics: &Metrics,
) -> Option<Result<Option<Value>, ApiError>> {
    let key = if uri == COMPONENTS_URI {
        None
    } else {
        Some(uri.strip_prefix(COMPONENT_PREFIX)?)
    };
    Some(read_inner(key, api, source, metrics).await)
}

async fn read_inner(
    key: Option<&str>,
    api: &dyn Api,
    source: &Source<'_>,
    metrics: &Metrics,
) -> Result<Option<Value>, ApiError> {
    if key.is_some_and(|key| key.is_empty() || key.contains('/')) {
        return Ok(None);
    }
    let catalog = source.read(Needs::INDEX, None).await?.catalog;
    if !listed(&catalog) {
        return Ok(None);
    }
    let blocks = blocks(&catalog, api, None, metrics).await?;
    Ok(match key {
        None => Some(blocks.index()),
        Some(key) => blocks
            .rows
            .get(key)
            .map(|(row, named, view_app)| descriptor(row, named.as_ref(), *view_app)),
    })
}

/// The resources and template (R5).
pub fn resources() -> Value {
    json!({
        "uri": COMPONENTS_URI,
        "name": "components",
        "title": "View components",
        "description": "The index of the blocks a view may place (the describe_view_components answer without keys).",
        "mimeType": "application/json",
    })
}

/// The descriptor template (R5).
pub fn template() -> Value {
    json!({
        "uriTemplate": COMPONENT_TEMPLATE,
        "name": "component",
        "title": "A view component",
        "description": "One block's whole descriptor: its props schema, slots, events, stateInit and a11y (the describe_view_components answer with keys).",
        "mimeType": "application/json",
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// R4: a bindable prop is found at any depth, as a pointer into the props.
    #[test]
    fn bindable_pointers_at_any_depth() {
        let schema = json!({"type": "object", "properties": {
            "title": {"type": "string", "x-kn-bindable": true},
            "count": {"type": "integer"},
            "columns": {"type": "array", "items": {"type": "object", "properties": {
                "label": {"type": "string", "x-kn-bindable": true},
                "field": {"type": "string"}}}},
            "a/b": {"oneOf": [{"type": "string", "x-kn-bindable": true}, {"type": "null"}]},
            "map": {"type": "object", "additionalProperties": {"type": "string", "x-kn-bindable": true}}
        }});
        assert_eq!(
            bindable(&schema),
            ["/a~1b", "/columns/*/label", "/map/*", "/title"]
        );
        assert!(bindable(&json!({"x-kn-bindable": true})).is_empty());
    }

    /// R4: every view app entry carries a display name and a description from the seeded catalog,
    /// and the view app's index marks every entry `viewApp`.
    #[test]
    fn view_app_entries_carry_descriptions() {
        let blocks = Blocks::view_app(None);
        assert!(!blocks.rows.is_empty());
        let index = blocks.index();
        assert_eq!(index["catalog"], VIEW_APP);
        for entry in index["components"].as_array().unwrap() {
            assert!(
                entry["description"].as_str().is_some_and(|d| !d.is_empty()),
                "{entry}"
            );
            assert!(
                entry["displayName"].as_str().is_some_and(|d| !d.is_empty()),
                "{entry}"
            );
            assert_eq!(entry["viewApp"], true);
            assert!(entry.get("setup").is_none(), "{entry}");
        }
        let (found, errors) = described(&blocks, ["kn.page-header", "kn.nothing"].into_iter());
        assert_eq!(found.len(), 1);
        assert!(found[0]["propsSchema"].is_object());
        assert_eq!(errors[0]["code"], COMPONENT_NOT_FOUND);
        assert_eq!(errors[0]["source"]["pointer"], "/keys/1");
    }

    /// R4: in the tenant catalog a setup block says `setup: true`, and a view app block says so.
    #[test]
    fn tenant_catalog_marks_setup_and_view_app_blocks() {
        let rows: BTreeMap<String, Value> = SEEDED.clone();
        let index = Blocks::tenant(&rows).index();
        let entries = index["components"].as_array().unwrap();
        assert!(entries.iter().any(|e| e["setup"] == true));
        assert!(
            entries
                .iter()
                .any(|e| e["key"] == "kn.page-header" && e["viewApp"] == true)
        );
        assert!(
            entries
                .iter()
                .all(|e| e["setup"] != true || e["viewApp"] == false)
        );
    }

    /// R26: the index and the descriptors are kn-protocol `components.v1` documents.
    #[test]
    fn documents_match_the_contract() {
        let schema: Value = serde_json::from_str(SCHEMA).unwrap();
        let validator = jsonschema::draft202012::options().build(&schema).unwrap();
        let tenant = Blocks::tenant(&SEEDED.clone());
        for blocks in [Blocks::view_app(None), tenant] {
            let index = blocks.index();
            assert!(
                validator.is_valid(&index),
                "{:?}",
                validator.iter_errors(&index).next()
            );
            let keys: Vec<&str> = blocks
                .rows
                .keys()
                .map(String::as_str)
                .chain(["kn.nothing"])
                .collect();
            let (found, errors) = described(&blocks, keys.into_iter());
            let document = json!({"catalog": blocks.name, "components": found, "errors": errors});
            assert!(
                validator.is_valid(&document),
                "{:?}",
                validator.iter_errors(&document).next()
            );
        }
    }

    /// Kn-dev spec p8/41 R21: the seeded tenant's index is over the model's bound, so it is
    /// answered short, with every block's key; `keys` is asked for only when that is too large.
    #[test]
    fn an_index_over_the_bound_is_shortened() {
        let over = Over::of(DESCRIBE_VIEW_COMPONENTS, &json!({}));
        let blocks = Blocks::tenant(&SEEDED);
        let bytes = |document: &Value| serde_json::to_vec(document).expect("json").len();
        let bound = crate::results::DEFAULT_MAX_MODEL_RESULT_BYTES;
        assert!(bytes(&blocks.index()) > bound);
        let answered = blocks.listing(bound, &over);
        assert!(!answered.is_error);
        let document = answered.structured;
        assert!(bytes(&document) <= bound, "{}", bytes(&document));
        assert_eq!(document["shortened"], true);
        assert_eq!(
            document["components"].as_array().map(Vec::len),
            Some(SEEDED.len())
        );
        let schema: Value = serde_json::from_str(SCHEMA).expect("json");
        let validator = jsonschema::validator_for(&schema).expect("compiles");
        assert!(validator.is_valid(&document));

        let refused = blocks.listing(1024, &over);
        assert!(refused.is_error);
        let error = &refused.structured["errors"][0];
        assert_eq!(error["code"], crate::tools::RESULT_TOO_LARGE);
        assert!(error["detail"].as_str().is_some_and(|d| d.contains("keys")));

        // The view app's own index fits whole.
        let whole = Blocks::view_app(None).listing(bound, &over).structured;
        assert!(whole.get("shortened").is_none());
        assert!(whole["components"][0].get("bindable").is_some());
    }
}
