//! The view app (kn-dev spec p8/08, MCP Apps): the view tool `show_view`, the app-only relay tool
//! `view_request` and the UI resource `ui://kn-mcp/view`.
//!
//! `show_view` checks an agent's `view.v1` definition with `core-views`' checker against the view
//! app's own catalog (kn-protocol `ui/mcp-view/catalog.json`) and the caller's non-system readable
//! collections, refuses what a View cannot do (writes, routes, module routes), and answers the
//! checked definition with the caller's permissions: never record data (R1–R5). The View reads its
//! own data, each read one `view_request` call, which kn-mcp admits only when a tool of the
//! caller's own catalog already serves that read (R13–R17): the relay adds a way to call the
//! tools, not a power. The one thing it runs is a report: `previewReport` and `runReport`, two
//! computations that change no data ([`COMPUTATIONS`], kn-dev spec p11/03 R8). Nothing of a view is kept between requests (K2); the catalog's parts may be
//! (kn-dev spec p8/37 R7).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use core_formula::ValueType;
use core_views::{
    Area, Catalog as ViewCatalogTrait, CollectionField, Descriptor, Input, Metric, ModuleRoute,
    Severity, record_collections,
};
use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, Collection, DESCRIBE_COLLECTION, GET_RECORD, LIST_RECORDS};
use crate::describe::{self, Bundler, Checked, Contract, Definition, refusal};
use crate::metrics::{Metrics, SavedViewOutcome, ToolOutcome, ViewRequestOutcome};
use crate::operations::{self, GateCollection, Operations};
use crate::parts::Definitions;
use crate::platform::{Api, ApiCall, ApiError};
use crate::results::Over;
use crate::schema_deref;
use crate::servers::Address;
use crate::tools::{ToolResult, escape, invalid, platform_error, problems, sized};
use crate::transport::Workspace;

/// The view tool (R1).
pub const SHOW_VIEW: &str = "show_view";
/// A collection's record page (kn-dev spec p8/10 R12).
pub const SHOW_RECORD: &str = "show_record";
/// The view app's relay tool (R13).
pub const VIEW_REQUEST: &str = "view_request";
/// The view tools, in listing order (C5: hand-written meta tools, listed after the record
/// tools); `show_report` is listed with the report tools ([`crate::reports`]).
pub const VIEW_TOOL_NAMES: [&str; 5] = [
    SHOW_VIEW,
    SHOW_RECORD,
    VIEW_REQUEST,
    crate::open::VIEW_OPEN,
    crate::reports::SHOW_REPORT,
];
/// The contract version kn-mcp sends of a view (kn-dev spec p8/10 R10).
pub const CONTRACT_VERSION: u64 = 3;
/// The contract version of a report (kn-dev spec p11/03 R7): `report` in place of `definition`.
pub const REPORT_CONTRACT_VERSION: u64 = 4;
/// No offered view of that name for this caller (kn-dev spec p8/10 R11).
pub const VIEW_NOT_FOUND: &str = "VIEW_NOT_FOUND";
/// A saved view or assigned page the view app cannot show (kn-dev spec p8/10 R11).
pub const VIEW_NOT_SHOWABLE: &str = "VIEW_NOT_SHOWABLE";
/// The default of the module setting `max-listed-views` (kn-dev spec p8/10 R9).
pub const DEFAULT_MAX_LISTED_VIEWS: usize = 50;
/// The most characters of a listed view's description in `show_view`'s (R9).
pub const MAX_LISTED_DESCRIPTION: usize = 120;
/// The caption origins (R10, R19).
const ORIGIN_AGENT: &str = "agent";
const ORIGIN_SAVED: &str = "saved";
const ORIGIN_RECORD: &str = "record";
/// Kn-dev spec p8/17 R21: an agent's unsaved record page.
const ORIGIN_DRAFT: &str = "draft";
/// Kn-dev spec p11/03 R7: a saved report, and one the agent wrote and nobody saved.
const ORIGIN_REPORT: &str = "report";
const ORIGIN_REPORT_DRAFT: &str = "report-draft";
/// The page of a saved report in the workspace: the seeded `ui-routes` row `core.app.report`.
const REPORT_ROUTE: (&str, &str) = ("core.app.report", "/app/reports/:id");
/// The view app's UI resource (R6).
pub const VIEW_URI: &str = "ui://kn-mcp/view";
/// The MCP Apps media type (R6).
pub const VIEW_MIME: &str = "text/html;profile=mcp-app";
/// The scheme of every UI resource: one kn-mcp does not serve is `-32002` (R6).
pub const UI_SCHEME: &str = "ui://";
/// The default of the module setting `max-view-bytes` (R3, R19).
pub const DEFAULT_MAX_VIEW_BYTES: usize = 65_536;
/// A definition the checker or R3's refusals refuse.
pub const VIEW_INVALID: &str = "VIEW_INVALID";
/// R3's code for what a View cannot do.
pub const VIEW_ACTION_INVALID: &str = "VIEW_ACTION_INVALID";
/// R14's refusal.
pub const VIEW_REQUEST_REFUSED: &str = "VIEW_REQUEST_REFUSED";
/// The default title (R2).
pub const DEFAULT_TITLE: &str = "Kelta view";
/// The relay's call ends this long before the route's deadline (R15).
pub const DEADLINE_MARGIN: Duration = Duration::from_secs(2);

/// The view app's HTML (R6, R21): `@kn/mcp-view`'s committed build, through the link
/// `crates/kn-mcp/view-app` (kn-sdk-web `packages/mcp-view/built/`).
pub const VIEW_HTML: &str = include_str!("../view-app/view.html");
/// The blocks the view app draws (R9), in the shape `Descriptor::from_record` reads: kn-protocol
/// `ui/mcp-view/catalog.json`, through the link `crates/kn-mcp/view-catalog`.
pub const VIEW_CATALOG: &str = include_str!("../view-catalog/catalog.json");
/// kn-protocol `schemas/ui/view.v1.schema.json`, through the link `crates/kn-mcp/ui-schemas`.
pub const VIEW_SCHEMA: &str = include_str!("../ui-schemas/view.v1.schema.json");
/// kn-protocol `schemas/mcp/view-result.v1.schema.json`, through the link
/// `crates/kn-mcp/mcp-schemas`.
pub const RESULT_SCHEMA: &str = include_str!("../mcp-schemas/view-result.v1.schema.json");
/// kn-protocol `generated/agent-operations.json`: every operation, the relay's match set (R14.2).
pub const AGENT_OPERATIONS: &str = include_str!("../agent/agent-operations.json");

const VIEW_FILE: &str = "view.v1.schema.json";

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

static VIEW_DOCUMENTS: LazyLock<[(&'static str, Value); 1]> =
    LazyLock::new(|| [(VIEW_FILE, parsed(VIEW_SCHEMA))]);

/// `properties` as an input schema whose `definition` is a whole `view.v1` with its shared
/// definitions under `$defs` (R2; kn-dev spec p8/41 R6), bundled once per process.
fn with_definition(description: Option<&str>, required: &[&str], properties: Value) -> Value {
    let files = schema_deref::Files(&*VIEW_DOCUMENTS);
    let mut bundler = Bundler::new(&files);
    let mut definition = VIEW_DOCUMENTS
        .first()
        .and_then(|(file, view)| bundler.copy(view, file))
        .unwrap_or(Value::Null);
    if let Some(description) = description {
        definition["description"] = json!(description);
    }
    let mut input =
        json!({"type": "object", "additionalProperties": false, "properties": properties});
    input["properties"]["definition"] = definition;
    if !required.is_empty() {
        input["required"] = json!(required);
    }
    describe::with_defs(input, bundler.defs())
}

static RESULT_DOCUMENT: LazyLock<Value> = LazyLock::new(|| parsed(RESULT_SCHEMA));

/// `view_request`'s input: `view-result.v1` `$defs/relayInput` (R13).
pub static RELAY_INPUT: LazyLock<Value> = LazyLock::new(|| {
    RESULT_DOCUMENT
        .pointer("/$defs/relayInput")
        .cloned()
        .unwrap_or(Value::Null)
});

/// The view app's blocks by key (R9).
pub static COMPONENTS: LazyLock<BTreeMap<String, Descriptor>> = LazyLock::new(|| {
    let document = parsed(VIEW_CATALOG);
    let records = match &document {
        Value::Array(records) => records.clone(),
        Value::Object(members) => members
            .get("components")
            .or_else(|| members.get("records"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    records
        .iter()
        .filter_map(Descriptor::from_record)
        .map(|descriptor| (descriptor.key.clone(), descriptor))
        .collect()
});

// ---------------------------------------------------------------------------------------------
// Listing (R1, R13)
// ---------------------------------------------------------------------------------------------

/// Whether this caller gets the view tools: its non-system read enum is not empty (R1, R13).
pub fn listed(catalog: &Catalog) -> bool {
    !user_enum(catalog, LIST_RECORDS).is_empty()
}

/// `tool`'s enum without its system collections: the read tools' enums also name the system
/// collections the agent may read (kn-dev spec p8/06 R6), and a view reads, and its relay serves,
/// only the caller's own collections (R1, R3, R14.3).
fn user_enum<'a>(catalog: &'a Catalog, tool: &str) -> Vec<&'a str> {
    catalog
        .enum_of(tool)
        .into_iter()
        .filter(|name| catalog.collection(name).is_some_and(|c| !c.system))
        .collect()
}

/// [`definitions`], each with the whole schema it is checked against.
#[cfg(test)]
pub(crate) fn tools(catalog: &Catalog, saved: Option<&SavedViews>) -> Vec<Value> {
    definitions(catalog, saved)
        .iter()
        .map(Definition::whole)
        .collect()
}

/// `tools/list`'s view tools for this caller: all or none. `saved` is the offered views read for
/// this request (kn-dev spec p8/10 R9), `None` when the read is off or failed.
pub fn definitions(catalog: &Catalog, saved: Option<&SavedViews>) -> Vec<Definition> {
    if !listed(catalog) {
        return Vec::new();
    }
    vec![
        show_view_tool(catalog, saved),
        show_record_tool(catalog),
        view_request_tool(),
    ]
}

/// One offered view as `GET /api/agent-views` lists it (kn-dev spec p8/10 R7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedView {
    /// Its name: `show_view`'s `view`.
    pub name: String,
    /// Its label.
    pub display_name: String,
    /// What it is for.
    pub description: Option<String>,
}

/// The offered views of one request (kn-dev spec p8/10 R9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedViews {
    /// The first page, in core's order.
    pub views: Vec<SavedView>,
    /// More views follow (`links.next`): `view` takes any name.
    pub more: bool,
}

/// R9: the offered views of this caller, one page of `max` (the module setting
/// `max-listed-views`). `None` for `0` and for a failed read, which leaves `view` out of the
/// schema and fails nothing.
pub async fn saved_views(api: &dyn Api, max: usize) -> Option<SavedViews> {
    if max == 0 {
        return None;
    }
    let call = ApiCall::get(
        &["agent-views"],
        vec![("page[size]".to_owned(), max.to_string())],
    );
    let document = api.send(call).await.ok()?;
    let views = document
        .get("data")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            Some(SavedView {
                name: item.get("id")?.as_str()?.to_owned(),
                display_name: item
                    .pointer("/attributes/displayName")?
                    .as_str()?
                    .to_owned(),
                description: item
                    .pointer("/attributes/description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect();
    let more = document
        .pointer("/links/next")
        .is_some_and(|next| next.is_string());
    Some(SavedViews { views, more })
}

/// The key pattern of a view name (`view.v1` `$defs/key`).
const VIEW_KEY_PATTERN: &str = "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9-]*)+$";

fn show_view_contract(saved: bool) -> Arc<Contract> {
    let mut properties = json!({
        "title": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "description": "The View's title (default: Kelta view)."
        },
        "params": {
            "type": "object",
            "additionalProperties": {"type": "string"},
            "description": "The $route values the definition or the saved view binds."
        }
    });
    if saved {
        properties["view"] = json!({"type": "string", "maxLength": 100, "pattern": VIEW_KEY_PATTERN,
            "description": "A saved view's name, instead of a definition."});
    }
    Arc::new(Contract::new(with_definition(None, &[], properties)))
}

/// `show_view`'s contracts, without and with `view`.
static SHOW_VIEW_INPUTS: LazyLock<[Arc<Contract>; 2]> =
    LazyLock::new(|| [show_view_contract(false), show_view_contract(true)]);

/// `show_view`'s input schema (R2; kn-dev spec p8/10 R10): `definition` or `view`, never both
/// (checked at the call: a top-level combinator is not drawn by every client). `view` is listed
/// only with `saved`: an enum of the offered names, or any key-shaped name when more exist.
pub fn show_view_input(saved: Option<&SavedViews>) -> Checked {
    let [without, with] = &*SHOW_VIEW_INPUTS;
    match saved {
        Some(saved) if saved.more => Checked::packaged(with.clone(), Value::Null),
        Some(saved) if !saved.views.is_empty() => {
            let names: Vec<&str> = saved.views.iter().map(|v| v.name.as_str()).collect();
            Checked::packaged(
                with.clone(),
                json!({"properties": {"view": {"enum": names}}}),
            )
        }
        _ => Checked::packaged(without.clone(), Value::Null),
    }
}

/// The most bytes the offered views take in `show_view`'s description (kn-dev spec p8/41 R13).
pub const MAX_SAVED_LINES_BYTES: usize = 2_000;

/// R9's part of `show_view`'s description: each offered view, `name: displayName — description`,
/// in core's order, as many as [`MAX_SAVED_LINES_BYTES`] holds; `view`'s enum names them all.
fn saved_lines(saved: Option<&SavedViews>) -> String {
    let Some(saved) = saved.filter(|saved| !saved.views.is_empty() || saved.more) else {
        return String::new();
    };
    const UNSAID: &str = "\nview names more, without a line here.";
    const MORE: &str = "\nMore views exist; ask the person for the view's name.";
    let mut text = String::from(
        " Saved views your admins offer (pass the name as view, with its params, instead of a definition):",
    );
    let end = if saved.more { MORE } else { "" };
    for (index, view) in saved.views.iter().enumerate() {
        let description = view
            .description
            .as_deref()
            .map(|d| format!(" — {}", describe::cut(d, MAX_LISTED_DESCRIPTION)))
            .unwrap_or_default();
        let line = format!("\n- {}: {}{description}", view.name, view.display_name);
        let last = index + 1 == saved.views.len();
        let after = if last { 0 } else { UNSAID.len() };
        if text.len() + line.len() + after + end.len() > MAX_SAVED_LINES_BYTES {
            text.push_str(UNSAID);
            break;
        }
        text.push_str(&line);
    }
    text.push_str(end);
    text
}

/// The blocks of a report's own page (core-views `REPORT_NODES`): the View draws them for
/// `show_report` (kn-dev spec p11/03 R6), and no written view may place one.
const REPORT_BLOCKS: [&str; 2] = ["kn.pivot", "kn.report-page"];

/// The blocks a written view may place.
fn block_keys() -> String {
    COMPONENTS
        .keys()
        .filter(|key| !REPORT_BLOCKS.contains(&key.as_str()))
        .cloned()
        .collect::<Vec<_>>()
        .join(", ")
}

fn show_view_tool(catalog: &Catalog, saved: Option<&SavedViews>) -> Definition {
    let head = json!({
        "name": SHOW_VIEW,
        "title": "Show a view",
        "description": format!(
            "Shows the person a Kelta view in their client, which loads its data as them. Prefer a saved view (view) when one answers the question, and show_record for one record. Otherwise write a view.v1 definition (state, sources, actions, nodes): use it for a series, a breakdown, a list longer than about ten rows or a KPI, instead of a wall of text. A written view only reads: no navigate, submitForm or invoke action, no module-route source, no data-table rowActions. The blocks it draws: {}. Read kn://docs/view-app first, and describe_view_components for the blocks' props; a definition that does not check is VIEW_INVALID with one error per problem at its pointer. {}{}",
            block_keys(),
            save_it(catalog.address(), "To keep one as a page, save it with"),
            saved_lines(saved)
        ),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": VIEW_URI}},
    });
    Definition::new(head, show_view_input(saved))
}

/// `lead` and `rest` around the server `plan_config` is on, when it is not this one.
fn keep_it(address: Address, lead: &str, rest: &str) -> String {
    match address {
        Address::Admin => format!("{lead}{rest}"),
        Address::User => format!(
            "{lead}, a tool of this workspace's {} server,{rest}",
            Address::Admin.server_title()
        ),
    }
}

/// Where a view that is to be kept is saved: `plan_config` is the admin address's (kn-dev spec
/// p8/41 R15).
fn save_it(address: Address, lead: &str) -> String {
    match address {
        Address::Admin => format!("{lead} plan_config: the plan checks views and fields."),
        Address::User => format!(
            "{lead} plan_config, a tool of this workspace's {} server: the plan checks views and fields.",
            Address::Admin.server_title()
        ),
    }
}

static SHOW_RECORD_INPUT: LazyLock<Arc<Contract>> = LazyLock::new(|| {
    let mut properties = record_arguments(&Value::Null);
    let properties = properties["properties"].take();
    Arc::new(Contract::new(with_definition(
        Some(
            "A draft record page (view.v1) to draw on this record instead of the saved one; it binds $route.id. Not saved.",
        ),
        &["collection", "id"],
        properties,
    )))
});

/// `show_record`'s input (kn-dev spec p8/10 R12): `collection` with the caller's non-system
/// readable collections as an enum, `id` a string of 1–200 characters.
pub fn show_record_input(catalog: &Catalog) -> Checked {
    Checked::packaged(
        SHOW_RECORD_INPUT.clone(),
        json!({"properties": {"collection": {"enum": catalog.enum_of(SHOW_RECORD)}}}),
    )
}

/// `show_record`'s arguments as checked before the draft's own check (kn-dev spec p8/17 R19):
/// `definition` an object here, checked by `max-view-bytes` and R20 after.
fn record_arguments(names: &Value) -> Value {
    let mut collection = json!({"type": "string", "description": "The record's collection."});
    if !names.is_null() {
        collection["enum"] = names.clone();
    }
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["collection", "id"],
        "properties": {
            "collection": collection,
            "id": {"type": "string", "minLength": 1, "maxLength": 200, "description": "The record's id."},
            "definition": {"type": "object"},
            "title": {"type": "string", "minLength": 1, "maxLength": 120,
                "description": "The draft's title; only with definition."}
        }
    })
}

fn show_record_tool(catalog: &Catalog) -> Definition {
    let head = json!({
        "name": SHOW_RECORD,
        "title": "Show a record",
        "description": format!(
            "Shows the person one record's page, as their Kelta app draws it: the fields, tabs and related lists the page has for them. Call it for \"show me this record\". When the person names a record by text, find its id first with search or list_records. It does not read the record: if the record does not exist or you cannot read it, the page says so. To preview a record page you are writing, pass it as definition (it binds $route.id): it is drawn on this record, unsaved, with its buttons inert; describe_view_components lists the blocks. {}",
            save_it(catalog.address(), "Save it with")
        ),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": VIEW_URI}},
    });
    Definition::new(head, show_record_input(catalog))
}

fn view_request_tool() -> Definition {
    Definition::own(json!({
        "name": VIEW_REQUEST,
        "title": "View request",
        "description": "Used by the Kelta view app only. One GET of a read a tool of yours already serves, or one live run of a report, as you. Call the named tools instead.",
        "inputSchema": RELAY_INPUT.clone(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": VIEW_URI, "visibility": ["app"]}},
    }))
}

/// The answer of `resources/read` of [`VIEW_URI`] (R6): the same bytes for every caller.
pub fn resource() -> Value {
    json!({"contents": [{
        "uri": VIEW_URI,
        "mimeType": VIEW_MIME,
        "text": VIEW_HTML,
        "_meta": {"ui": {
            "csp": {"connectDomains": [], "resourceDomains": [], "frameDomains": [], "baseUriDomains": []},
            "prefersBorder": true
        }}
    }]})
}

// ---------------------------------------------------------------------------------------------
// show_view (R2–R5)
// ---------------------------------------------------------------------------------------------

/// The type a `visibleWhen` reads a served property as (kn-dev spec p8/24 R2): a formula's
/// declared return type and a money value are not told by their JSON `type`.
fn condition_type(property: &Value) -> ValueType {
    if let Ok(declared) =
        serde_json::from_value::<ValueType>(property["x-kn-formula-return-type"].clone())
    {
        return declared;
    }
    if property["x-kn-money"] == Value::Bool(true) {
        return ValueType::Money;
    }
    value_type(property)
}

/// The catalog `core-views` checks a definition against (R3): the view app's blocks, the caller's
/// non-system readable collections with their fields and types, and nothing else (no routes,
/// adapters, flows or module routes).
pub struct ViewCatalog {
    collections: BTreeMap<String, Fields>,
    /// Kn-dev spec p8/10 R11: an admin-written page's route names, for its `navigate` actions;
    /// empty for a model-written view.
    routes: BTreeSet<String>,
    /// Kn-dev spec p8/10 R11 (2): an admin-written page's `submitForm` and `invoke` actions are
    /// admitted (they draw inert), so their adapters and flows answer as found.
    saved: bool,
}

struct Fields {
    list: Vec<CollectionField>,
    types: BTreeMap<String, ValueType>,
}

/// A served property's formula type, from its JSON Schema (`collection-type-schema.v1`): an array
/// or object is JSON, a `date` or `date-time` string a date or datetime.
fn value_type(property: &Value) -> ValueType {
    let types: Vec<&str> = match property.get("type") {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_str)
            .filter(|t| *t != "null")
            .collect(),
        _ => Vec::new(),
    };
    match types.as_slice() {
        ["boolean"] => ValueType::Boolean,
        ["number" | "integer"] => ValueType::Number,
        ["string"] => match property.get("format").and_then(Value::as_str) {
            Some("date") => ValueType::Date,
            Some("date-time") => ValueType::Datetime,
            _ => ValueType::Text,
        },
        _ => ValueType::Json,
    }
}

impl ViewCatalog {
    /// The view catalog of `catalog`'s caller.
    pub fn of(catalog: &Catalog) -> Self {
        let mut collections = BTreeMap::new();
        for name in user_enum(catalog, LIST_RECORDS) {
            let Some(collection) = catalog.collection(name) else {
                continue;
            };
            let required: Vec<&str> = collection
                .schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut list = Vec::new();
            let mut types = BTreeMap::new();
            if let Some(properties) = collection
                .schema
                .get("properties")
                .and_then(Value::as_object)
            {
                for (field, property) in properties {
                    let kind = value_type(property);
                    let flag =
                        |name: &str| property.get(name).and_then(Value::as_bool) == Some(true);
                    let formula = flag("x-kn-computed");
                    let references = collection.relationship_type(field).map(str::to_owned);
                    // Kn-dev spec p8/15 R1: `gt` takes number, date and text storage, never a
                    // reference, and nothing a field's own operators leave out.
                    let gt = property
                        .get("x-kn-operators")
                        .and_then(Value::as_array)
                        .is_none_or(|operators| operators.iter().any(|op| op["name"] == "gt"));
                    list.push(CollectionField {
                        name: field.clone(),
                        must_supply: required.contains(&field.as_str())
                            && property.get("default").is_none()
                            && !flag("readOnly"),
                        numeric: !formula && kind == ValueType::Number,
                        ordered: !formula
                            && references.is_none()
                            && gt
                            && matches!(
                                kind,
                                ValueType::Number
                                    | ValueType::Date
                                    | ValueType::Datetime
                                    | ValueType::Text
                            ),
                        stored: !formula && !flag("readOnly"),
                        formula,
                        references,
                        type_key: property["x-kn-field-type"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        value_type: Some(condition_type(property)),
                        protected: flag("x-kn-encrypted"),
                        // A field with an `applicableWhen` is in no `required` list.
                        conditional: false,
                    });
                    types.insert(field.clone(), kind);
                }
            }
            if !types.contains_key("id") {
                list.push(CollectionField {
                    name: "id".to_owned(),
                    value_type: Some(ValueType::Text),
                    ..CollectionField::default()
                });
                types.insert("id".to_owned(), ValueType::Text);
            }
            collections.insert(name.to_owned(), Fields { list, types });
        }
        Self {
            collections,
            routes: BTreeSet::new(),
            saved: false,
        }
    }

    /// The catalog of an admin-written page (kn-dev spec p8/10 R11): `routes` are the answer's.
    pub fn saved(catalog: &Catalog, routes: BTreeSet<String>) -> Self {
        Self {
            routes,
            saved: true,
            ..Self::of(catalog)
        }
    }
}

impl ViewCatalogTrait for ViewCatalog {
    fn component(&self, key: &str) -> Option<&Descriptor> {
        COMPONENTS.get(key)
    }
    fn route(&self, name: &str) -> bool {
        self.routes.contains(name)
    }
    fn adapter(&self, _adapter: &str, _operation: &str) -> bool {
        self.saved
    }
    fn flow(&self, _name: &str) -> bool {
        self.saved
    }
    fn module_route(&self, _module: &str, _route: &str) -> Option<ModuleRoute> {
        None
    }
    /// Kn-dev spec p8/09 R17, R18: a `metric` source is answered "exists, any dimensions", as
    /// kn-ui-core's served catalog answers it; whether the caller may read it is the results
    /// route's answer (`404 METRIC_NOT_FOUND` is the node's error), relayed by `view_request` as
    /// the `getMetricResults` operation tool.
    fn metric(&self, _name: &str) -> Option<Metric> {
        Some(Metric { dimensions: None })
    }
    fn field_type(&self, collection: &str, field: &str) -> Option<ValueType> {
        self.collections.get(collection)?.types.get(field).copied()
    }
    fn collection_fields(&self, collection: &str) -> Option<&[CollectionField]> {
        self.collections
            .get(collection)
            .map(|fields| fields.list.as_slice())
    }
}

/// One problem of a definition: its code, its pointer (rooted at the definition) and a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The diagnostic's code.
    pub code: String,
    /// The JSON pointer, rooted at the definition.
    pub pointer: String,
    /// A fixed sentence.
    pub message: String,
}

fn child(at: &str, token: &str) -> String {
    format!("{at}/{}", escape(token))
}

/// R3's refusals beyond the checker: a `module-route` source, a `navigate`, `submitForm` or
/// `invoke` action, a `kn.data-table` or `kn.record-list` with `rowActions`, at their pointers.
pub fn read_only_problems(definition: &Value) -> Vec<Problem> {
    refusals(definition, Written::Agent)
}

/// Who wrote the definition a check reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Written {
    /// A model's view for `show_view` (p8/08 R3): it only reads.
    Agent,
    /// An admin's saved view or record page (kn-dev spec p8/10 R11): its actions draw inert.
    Saved,
    /// A model's draft record page (kn-dev spec p8/17 R20): its actions draw inert, as a saved
    /// page's, and a model-written block still has no row actions.
    Draft,
}

/// R3's refusals for `written`: an agent's view admits no `navigate`, `submitForm` or `invoke`
/// (a saved page or a draft admits them: `navigate` to a listed route, which the checker
/// decides, and the other two draw inert); a module route is never read; a data table never has
/// row actions here, and a record list has none in a model-written definition (a saved one draws
/// them absent, kn-dev spec p8/17 R18).
fn refusals(definition: &Value, written: Written) -> Vec<Problem> {
    let mut found = Vec::new();
    if let Some(sources) = definition.get("sources").and_then(Value::as_object) {
        for (name, source) in sources {
            if source.get("kind").and_then(Value::as_str) == Some("module-route") {
                found.push(Problem {
                    code: "VIEW_SOURCE_INVALID".to_owned(),
                    pointer: child(&child("/sources", name), "kind"),
                    message: "A view in an agent's client reads no module route".to_owned(),
                });
            }
        }
    }
    if let Some(actions) = definition.get("actions").and_then(Value::as_object) {
        for (name, action) in actions {
            if let Some(kind @ ("navigate" | "submitForm" | "invoke")) =
                action.get("kind").and_then(Value::as_str)
                && written == Written::Agent
            {
                found.push(Problem {
                    code: VIEW_ACTION_INVALID.to_owned(),
                    pointer: child(&child("/actions", name), "kind"),
                    message: format!("Views only read: a {kind} action is not drawn"),
                });
            }
        }
    }
    if let Some(nodes) = definition.get("nodes") {
        walk_nodes(nodes, "/nodes", written, &mut found);
    }
    found
}

fn walk_nodes(nodes: &Value, at: &str, written: Written, found: &mut Vec<Problem>) {
    let Some(list) = nodes.as_array() else {
        return;
    };
    for (index, node) in list.iter().enumerate() {
        let here = child(at, &index.to_string());
        let kind = node.get("type").and_then(Value::as_str);
        let refused = match kind {
            Some("kn.data-table") => Some("a data table"),
            Some("kn.record-list") if written != Written::Saved => Some("a record list"),
            _ => None,
        };
        if let Some(block) = refused
            && node.pointer("/props/rowActions").is_some()
        {
            found.push(Problem {
                code: VIEW_ACTION_INVALID.to_owned(),
                pointer: child(&child(&here, "props"), "rowActions"),
                message: format!("Views only read: {block} has no row actions here"),
            });
        }
        if let Some(slots) = node.get("slots").and_then(Value::as_object) {
            for (slot, children) in slots {
                walk_nodes(
                    children,
                    &child(&child(&here, "slots"), slot),
                    written,
                    found,
                );
            }
        }
    }
}

/// Every error of `definition` for this caller (R3): the checker's, then R3's own.
pub fn check(catalog: &Catalog, definition: &Value) -> Vec<Problem> {
    check_with(ViewCatalog::of(catalog), definition, Written::Agent)
}

/// Kn-dev spec p8/10 R11: the check of an admin-written page: R3's, with `navigate` admitted to
/// a route of `routes` and `submitForm` and `invoke` admitted (they draw inert).
pub fn check_saved(
    catalog: &Catalog,
    definition: &Value,
    routes: BTreeSet<String>,
) -> Vec<Problem> {
    check_with(
        ViewCatalog::saved(catalog, routes),
        definition,
        Written::Saved,
    )
}

/// Kn-dev spec p8/17 R20: the check of a draft record page: R11's saved check, with a model's
/// record list refused its row actions, and the page must bind `$route.id`.
pub fn check_draft(
    catalog: &Catalog,
    definition: &Value,
    routes: BTreeSet<String>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    if !binds_route_id(definition) {
        problems.push(Problem {
            code: "INVALID_ARGUMENT".to_owned(),
            pointer: String::new(),
            message: "a record page binds $route.id".to_owned(),
        });
    }
    problems.extend(check_with(
        ViewCatalog::saved(catalog, routes),
        definition,
        Written::Draft,
    ));
    problems
}

/// Whether `value` holds the binding `{"$route": "id"}` anywhere.
fn binds_route_id(value: &Value) -> bool {
    match value {
        Value::Object(members) => {
            members.get("$route").and_then(Value::as_str) == Some("id")
                || members.values().any(binds_route_id)
        }
        Value::Array(items) => items.iter().any(binds_route_id),
        _ => false,
    }
}

/// Which check a definition gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// [`check`]: a model's view.
    Agent,
    /// [`check_saved`] with these routes.
    Saved(BTreeSet<String>),
    /// [`check_draft`] with these routes.
    Draft(BTreeSet<String>),
}

impl Check {
    /// Every error of `definition` for the caller of `catalog`.
    pub fn run(&self, catalog: &Catalog, definition: &Value) -> Vec<Problem> {
        match self {
            Self::Agent => check(catalog, definition),
            Self::Saved(routes) => check_saved(catalog, definition, routes.clone()),
            Self::Draft(routes) => check_draft(catalog, definition, routes.clone()),
        }
    }
}

/// Kn-dev spec p8/37 R3: the definitions a check still needs, a step at a time. A definition that
/// checks reads only the collections it names; one that does not is checked last against every
/// definition, so its refusal is the whole catalog's.
#[derive(Debug, Default)]
pub struct Checking {
    step: usize,
    known: BTreeSet<String>,
}

impl Checking {
    /// What to read before the next check: the names (`None`: every definition), or nothing left
    /// to try. `catalog` holds what was read so far.
    pub fn next(&mut self, catalog: &Catalog, definition: &Value) -> Option<Option<Vec<String>>> {
        let readable: BTreeSet<&str> = user_enum(catalog, LIST_RECORDS).into_iter().collect();
        loop {
            self.step += 1;
            let wanted: BTreeSet<String> = match self.step {
                1 => record_collections(definition),
                2 => self
                    .known
                    .iter()
                    .filter_map(|name| catalog.collection(name))
                    .flat_map(Collection::reference_targets)
                    .map(str::to_owned)
                    .collect(),
                // Nothing a check may use is left to read.
                3 if readable.iter().all(|name| self.known.contains(*name)) => return None,
                3 => return Some(None),
                _ => return None,
            };
            let names: Vec<String> = wanted
                .into_iter()
                .filter(|name| readable.contains(name.as_str()) && self.known.insert(name.clone()))
                .collect();
            if self.step == 1 || !names.is_empty() {
                return Some(Some(names));
            }
        }
    }
}

/// Every error of `definition`, reading through `definitions` only what the check needs (kn-dev
/// spec p8/37 R3).
///
/// # Errors
/// The platform's [`ApiError`] of a definitions read.
pub async fn checked(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    definition: &Value,
    check: &Check,
) -> Result<Vec<Problem>, ApiError> {
    let mut catalog = catalog.clone();
    let mut checking = Checking::default();
    let mut problems = Vec::new();
    while let Some(names) = checking.next(&catalog, definition) {
        if names.as_ref().is_none_or(|names| !names.is_empty()) {
            catalog.define(&definitions.schemas(names).await?);
        }
        problems = check.run(&catalog, definition);
        if problems.is_empty() {
            break;
        }
    }
    Ok(problems)
}

fn check_with(view_catalog: ViewCatalog, definition: &Value, written: Written) -> Vec<Problem> {
    let renderers = ["web".to_owned()];
    let report = core_views::validate(&Input {
        definition,
        published: true,
        area: Area::App,
        catalog: &view_catalog,
        limits: core_views::Limits::default(),
        required_renderers: &renderers,
        existing: false,
        report_layout: false,
    });
    let mut problems: Vec<Problem> = report
        .diagnostics
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| Problem {
            code: d.code.to_owned(),
            pointer: d.pointer,
            message: d.message,
        })
        .collect();
    // The checker skips a collection its catalog does not know; here the catalog is the whole
    // set a view may read, so any other collection is unresolved (R3).
    if let Some(sources) = definition.get("sources").and_then(Value::as_object) {
        for (name, source) in sources {
            if let Some(collection) = source.get("collection").and_then(Value::as_str)
                && view_catalog.collection_fields(collection).is_none()
            {
                problems.push(Problem {
                    code: "VIEW_SOURCE_UNRESOLVED".to_owned(),
                    pointer: child(&child("/sources", name), "collection"),
                    message: "A view reads only your own non-system collections".to_owned(),
                });
            }
        }
    }
    for problem in refusals(definition, written) {
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    }
    problems
}

/// The tool error of a definition's problems (R3): status `422`, code `VIEW_INVALID`, one error
/// per problem with its own code and `source.pointer` under `/definition`.
fn invalid_view(problems: &[Problem]) -> ToolResult {
    let errors: Vec<Value> = problems
        .iter()
        .map(|p| {
            json!({
                "status": "422",
                "code": p.code,
                "title": "The view does not check",
                "detail": p.message,
                "source": {"pointer": format!("/definition{}", p.pointer)},
            })
        })
        .collect();
    ToolResult {
        is_error: true,
        structured: json!({"status": 422, "code": VIEW_INVALID, "errors": describe::bounded(errors)}),
        outcome: ToolOutcome::ToolError,
        text: None,
        content: None,
    }
}

/// What a result over `max-result-bytes` asks for (R4).
const VIEW_HINT: &str = "Show a smaller definition.";
/// The same of a report (kn-dev spec p11/03 R6).
const REPORT_HINT: &str = "Show a report with a smaller definition or page.";

/// `show_view` (R2–R5): no platform request beyond the catalog's parts.
///
/// # Errors
/// The platform's [`ApiError`] of a definitions read.
async fn show(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    arguments: &Value,
    max_view_bytes: usize,
    max_result_bytes: usize,
    workspace: &Workspace,
) -> Result<ToolResult, ApiError> {
    let written = match written(arguments, max_view_bytes) {
        Ok(written) => written,
        Err(refused) => return Ok(refused),
    };
    let (title, definition, params) = written;
    let found = checked(catalog, definitions, definition, &Check::Agent).await?;
    if !found.is_empty() {
        return Ok(invalid_view(&found));
    }
    let link = workspace_link(workspace);
    let text = format!(
        "{title}\n\nThis view loads its data in the person's client, as them; this result holds no record data.{link}\n{}",
        keep_it(
            catalog.address(),
            "To keep it as a page, call plan_config",
            " with a ui-views item whose definition is this one."
        )
    );
    Ok(shown(
        catalog,
        workspace,
        max_result_bytes,
        Shown {
            title,
            definition,
            params,
            origin: ORIGIN_AGENT,
            view: None,
            routes: Vec::new(),
            text,
        },
    ))
}

/// The title, the definition and the params of a `show_view {definition}` call, by R2's argument
/// rules and `max-view-bytes`.
#[allow(clippy::result_large_err)]
fn written(
    arguments: &Value,
    max_view_bytes: usize,
) -> Result<(String, &Value, Map<String, Value>), ToolResult> {
    let invalid = |pointer: &str, detail: &str| Err(invalid(pointer, detail));
    let Some(members) = arguments.as_object() else {
        return invalid("", "The arguments are an object");
    };
    if let Some(unknown) = members
        .keys()
        .find(|k| !["definition", "title", "params"].contains(&k.as_str()))
    {
        return invalid(
            &child("", unknown),
            &format!(
                "{unknown} is not an argument of show_view with a definition: definition, title, params"
            ),
        );
    }
    let Some(definition) = members.get("definition").filter(|d| d.is_object()) else {
        return invalid("/definition", "definition is a view.v1 object");
    };
    let title = match members.get("title") {
        None => DEFAULT_TITLE.to_owned(),
        Some(Value::String(title)) if (1..=120).contains(&title.chars().count()) => title.clone(),
        Some(_) => return invalid("/title", "title is 1 to 120 characters"),
    };
    let params = match members.get("params") {
        None => Map::new(),
        Some(Value::Object(params)) if params.values().all(Value::is_string) => params.clone(),
        Some(_) => return invalid("/params", "params is an object of string values"),
    };
    let size = serde_json::to_vec(definition).map_or(usize::MAX, |bytes| bytes.len());
    if size > max_view_bytes {
        return invalid(
            "/definition",
            &format!("The definition is over {max_view_bytes} bytes (max-view-bytes)"),
        );
    }
    Ok((title, definition, params))
}

/// p8/08 R4's workspace link line, empty when the workspace is unknown.
fn workspace_link(workspace: &Workspace) -> String {
    if workspace.origin.is_empty() || workspace.slug.is_empty() {
        String::new()
    } else {
        format!(
            "\nThe workspace: {}/{}/app",
            workspace.origin, workspace.slug
        )
    }
}

/// What a View shows (kn-dev spec p8/10 R10).
struct Shown<'a> {
    title: String,
    definition: &'a Value,
    params: Map<String, Value>,
    origin: &'static str,
    view: Option<String>,
    routes: Vec<Value>,
    text: String,
}

/// The `kn-view` result of contract version 2 (kn-dev spec p8/10 R10), bounded by
/// `max-result-bytes` (p8/08 K4).
fn shown(
    catalog: &Catalog,
    workspace: &Workspace,
    max_result_bytes: usize,
    view: Shown<'_>,
) -> ToolResult {
    let structured = json!({
        "kind": "kn-view",
        "contractVersion": CONTRACT_VERSION,
        "title": view.title,
        "definition": view.definition,
        "params": view.params,
        "workspace": {"origin": workspace.origin, "slug": workspace.slug},
        "permissions": catalog.permissions(),
        "origin": view.origin,
        "view": view.view,
        "routes": view.routes,
        "readOnly": true,
        "limits": limits_of(workspace),
    });
    let mut result = ToolResult::ok(structured);
    result.text = Some(view.text);
    bounded(result, max_result_bytes, VIEW_HINT)
}

/// The View's own bounds: its relays, capped by the caller's (kn-dev spec p8/21 R9), and how long
/// it waits for `view_open` (kn-dev spec p8/37 R19b).
fn limits_of(workspace: &Workspace) -> Value {
    json!({
        "maxRelaysInFlight": workspace.max_relays_in_flight,
        "viewOpenWaitMs": workspace.view_open_wait_ms,
    })
}

/// `result` within `max_result_bytes`, its text counted, or the refusal that says `hint`.
fn bounded(result: ToolResult, max_result_bytes: usize, hint: &str) -> ToolResult {
    let size = serde_json::to_vec(&result.structured).map_or(usize::MAX, |bytes| bytes.len())
        + result.text.as_ref().map_or(0, String::len);
    if size > max_result_bytes {
        return Over::hint(hint).answer(None, Some(size), max_result_bytes);
    }
    result
}

/// The report a View shows (kn-dev spec p11/03 R6).
pub(crate) enum ReportOf<'a> {
    /// A saved one, by its id.
    Saved(&'a str),
    /// One the agent wrote, by its definition.
    Draft(&'a Value),
}

/// The `kn-view` result of contract version 4 (kn-dev spec p11/03 R6, R7): the report's page, its
/// title and its address, and none of its figures.
pub(crate) fn shown_report(
    catalog: &Catalog,
    workspace: &Workspace,
    max_result_bytes: usize,
    report: &ReportOf<'_>,
    mut page: Value,
    parameters: Value,
) -> ToolResult {
    // Kn-dev spec p11/03 R30: an assistant asks for no summary, so its View offers none.
    if let Some(page) = page.as_object_mut() {
        page.remove("summary");
    }
    let title: String = page
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Report")
        .chars()
        .take(120)
        .collect();
    let mut shown = json!({"page": page, "parameters": parameters});
    let (origin, routes, text) = match report {
        ReportOf::Saved(id) => {
            shown["id"] = json!(id);
            let (name, path) = REPORT_ROUTE;
            let address = if workspace.origin.is_empty() || workspace.slug.is_empty() {
                String::new()
            } else {
                format!(
                    "\nIts address: {}/{}{}",
                    workspace.origin,
                    workspace.slug,
                    path.replace(":id", id)
                )
            };
            (
                ORIGIN_REPORT,
                json!([{"name": name, "path": path}]),
                format!(
                    "{title}\n\nThe person's client draws this saved report and runs it as them. This result holds no figures: run_report returns them.{address}"
                ),
            )
        }
        ReportOf::Draft(definition) => {
            shown["definition"] = (*definition).clone();
            (
                ORIGIN_REPORT_DRAFT,
                json!([]),
                format!(
                    "{title}\n\nThe person's client draws this draft and runs it as them. It is not saved: create_record on reports saves it. This result holds no figures: preview_report returns them.{}",
                    workspace_link(workspace)
                ),
            )
        }
    };
    let mut result = ToolResult::ok(json!({
        "kind": "kn-view",
        "contractVersion": REPORT_CONTRACT_VERSION,
        "title": title,
        "report": shown,
        "workspace": {"origin": workspace.origin, "slug": workspace.slug},
        "permissions": catalog.permissions(),
        "origin": origin,
        "view": null,
        "routes": routes,
        "readOnly": true,
        "limits": limits_of(workspace),
    }));
    result.text = Some(text);
    bounded(result, max_result_bytes, REPORT_HINT)
}

/// `show_view` (R2–R5; kn-dev spec p8/10 R10): a definition, or a saved view's name.
///
/// # Errors
/// The platform's [`ApiError`] of a definitions read.
pub async fn show_view(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    api: &dyn Api,
    arguments: &Value,
    limits: (usize, usize),
    workspace: &Workspace,
    metrics: &Metrics,
) -> Result<ToolResult, ApiError> {
    let (max_view_bytes, max_result_bytes) = limits;
    let has = |key: &str| arguments.get(key).is_some();
    match (has("definition"), has("view")) {
        (true, true) => Ok(invalid(
            "",
            "Pass a definition or a saved view's name (view), not both",
        )),
        (false, false) => Ok(invalid(
            "",
            "Pass a definition, or a saved view's name as view",
        )),
        (true, false) => {
            show(
                catalog,
                definitions,
                arguments,
                max_view_bytes,
                max_result_bytes,
                workspace,
            )
            .await
        }
        (false, true) => {
            show_saved(
                catalog,
                definitions,
                api,
                arguments,
                max_result_bytes,
                workspace,
                metrics,
            )
            .await
        }
    }
}

/// The routes of an agent render (R18): `[{name, path}]`, as core answered them.
fn routes_of(attributes: &Value) -> (Vec<Value>, BTreeSet<String>) {
    let routes: Vec<Value> = attributes
        .get("routes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|route| {
            let name = route.get("name")?.as_str()?;
            let path = route.get("path")?.as_str()?;
            Some(json!({"name": name, "path": path}))
        })
        .collect();
    let names = routes
        .iter()
        .filter_map(|route| route["name"].as_str().map(str::to_owned))
        .collect();
    (routes, names)
}

/// R11's refusal: status `422`, code `VIEW_NOT_SHOWABLE`, one error per problem under
/// `/definition`.
fn not_showable(problems: &[Problem]) -> ToolResult {
    let errors: Vec<Value> = problems
        .iter()
        .map(|p| {
            json!({
                "status": "422",
                "code": p.code,
                "title": "This saved view uses something the view app cannot show here; an admin can change it",
                "detail": p.message,
                "source": {"pointer": format!("/definition{}", p.pointer)},
            })
        })
        .collect();
    ToolResult {
        is_error: true,
        structured: json!({"status": 422, "code": VIEW_NOT_SHOWABLE, "errors": errors}),
        outcome: ToolOutcome::ToolError,
        text: None,
        content: None,
    }
}

/// Kn-dev spec p8/10 R11: `show_view {view, params?}`. Core admits the view on the meet; kn-mcp
/// checks its definition with R3's checker and catalog, `navigate` to a listed route and
/// `submitForm` and `invoke` admitted, and no `max-view-bytes`.
async fn show_saved(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    api: &dyn Api,
    arguments: &Value,
    max_result_bytes: usize,
    workspace: &Workspace,
    metrics: &Metrics,
) -> Result<ToolResult, ApiError> {
    let Some(members) = arguments.as_object() else {
        return Ok(invalid("", "The arguments are an object"));
    };
    if let Some(unknown) = members
        .keys()
        .find(|k| !["view", "params"].contains(&k.as_str()))
    {
        return Ok(invalid(
            &child("", unknown),
            format!("{unknown} is not an argument of show_view with a view: view, params"),
        ));
    }
    let Some(name) = members
        .get("view")
        .and_then(Value::as_str)
        .filter(|name| name.len() <= 100 && is_view_key(name))
    else {
        return Ok(invalid("/view", "view is a saved view's name"));
    };
    let params = match members.get("params") {
        None => Map::new(),
        Some(Value::Object(params)) if params.values().all(Value::is_string) => params.clone(),
        Some(_) => return Ok(invalid("/params", "params is an object of string values")),
    };
    let document = match api
        .send(ApiCall::get(&["agent-views", name], Vec::new()))
        .await
    {
        Ok(document) => document,
        Err(ApiError::Api { status, .. }) if status == StatusCode::NOT_FOUND => {
            metrics.saved_view(SavedViewOutcome::NotFound);
            return Ok(ToolResult::local(
                StatusCode::NOT_FOUND,
                VIEW_NOT_FOUND,
                "No view with that name is offered to you; list the offered views in show_view's description".to_owned(),
                Map::new(),
            ));
        }
        Err(error) => {
            return Ok(platform_error(
                error,
                max_result_bytes,
                &Over::hint(VIEW_HINT),
            ));
        }
    };
    let attributes = document
        .pointer("/data/attributes")
        .cloned()
        .unwrap_or(Value::Null);
    let definition = attributes.get("definition").cloned().unwrap_or(Value::Null);
    let (routes, names) = routes_of(&attributes);
    let found = checked(catalog, definitions, &definition, &Check::Saved(names)).await?;
    if !found.is_empty() {
        metrics.saved_view(SavedViewOutcome::NotShowable);
        return Ok(not_showable(&found));
    }
    let bound: Vec<String> = attributes
        .get("params")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    if let Some(problem) = params_problem(&params, &bound) {
        return Ok(problem);
    }
    let title: String = attributes
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_TITLE)
        .chars()
        .take(120)
        .collect();
    let title = if title.is_empty() {
        DEFAULT_TITLE.to_owned()
    } else {
        title
    };
    let text = format!(
        "{title}\n\nYour saved view {name}, as you see it in Kelta. It loads its data in the person's client, as them; this result holds no record data.{}",
        workspace_link(workspace)
    );
    metrics.saved_view(SavedViewOutcome::Shown);
    Ok(shown(
        catalog,
        workspace,
        max_result_bytes,
        Shown {
            title,
            definition: &definition,
            params,
            origin: ORIGIN_SAVED,
            view: Some(name.to_owned()),
            routes,
            text,
        },
    ))
}

/// R11: every key of `params` is a bound key, and every bound key is passed.
fn params_problem(params: &Map<String, Value>, bound: &[String]) -> Option<ToolResult> {
    let named = if bound.is_empty() {
        "none".to_owned()
    } else {
        bound.join(", ")
    };
    if let Some(extra) = params.keys().find(|key| !bound.contains(key)) {
        return Some(invalid(
            &child("/params", extra),
            format!("The saved view does not bind {extra}; its params: {named}"),
        ));
    }
    bound
        .iter()
        .find(|key| !params.contains_key(*key))
        .map(|missing| {
            invalid(
                "/params",
                format!("The saved view needs {missing}; its params: {named}"),
            )
        })
}

/// A dotted natural key (`view.v1` `$defs/key`).
fn is_view_key(name: &str) -> bool {
    let mut parts = name.split('.');
    let part = |p: &str| {
        let mut chars = p.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    parts.next().is_some_and(part) && {
        let rest: Vec<&str> = parts.collect();
        !rest.is_empty() && rest.into_iter().all(part)
    }
}

/// Kn-dev spec p8/10 R12: `show_record {collection, id}`. Core resolves the caller's record page
/// of the collection; kn-mcp runs R11's check on it and reads no record.
///
/// # Errors
/// The platform's [`ApiError`] of a definitions read.
pub async fn show_record(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    api: &dyn Api,
    arguments: &Value,
    limits: (usize, usize),
    workspace: &Workspace,
    metrics: &Metrics,
) -> Result<ToolResult, ApiError> {
    let (max_view_bytes, max_result_bytes) = limits;
    let allowed = record_arguments(&json!(catalog.enum_of(SHOW_RECORD)));
    if let Some(refused) = refusal(problems(&allowed, arguments)) {
        return Ok(refused);
    }
    let (Some(collection), Some(id)) = (
        arguments.get("collection").and_then(Value::as_str),
        arguments.get("id").and_then(Value::as_str),
    ) else {
        return Ok(invalid("", "collection and id are strings"));
    };
    let draft = arguments.get("definition");
    if draft.is_none() && arguments.get("title").is_some() {
        return Ok(invalid(
            "/title",
            "title names a draft: pass it with definition",
        ));
    }
    // Kn-dev spec p8/17 R19 step 1: a draft is bounded as a written view is.
    if let Some(draft) = draft {
        let size = serde_json::to_vec(draft).map_or(usize::MAX, |bytes| bytes.len());
        if size > max_view_bytes {
            return Ok(invalid(
                "/definition",
                format!("The definition is over {max_view_bytes} bytes (max-view-bytes)"),
            ));
        }
    }
    let call = ApiCall::get(&["agent-record-pages", collection], Vec::new());
    let document = match api.send(call).await {
        Ok(document) => document,
        Err(error) => {
            return Ok(platform_error(
                error,
                max_result_bytes,
                &Over::hint(VIEW_HINT),
            ));
        }
    };
    let attributes = document
        .pointer("/data/attributes")
        .cloned()
        .unwrap_or(Value::Null);
    let (routes, names) = routes_of(&attributes);
    if let Some(draft) = draft {
        return show_draft(
            catalog,
            definitions,
            Draft {
                collection,
                id,
                definition: draft,
                title: arguments.get("title").and_then(Value::as_str),
                routes: names,
            },
            max_result_bytes,
            workspace,
            metrics,
        )
        .await;
    }
    let definition = attributes.get("definition").cloned().unwrap_or(Value::Null);
    let problems = checked(catalog, definitions, &definition, &Check::Saved(names)).await?;
    if !problems.is_empty() {
        metrics.saved_view(SavedViewOutcome::NotShowable);
        return Ok(not_showable(&problems));
    }
    let assigned = attributes.get("page").and_then(Value::as_str) == Some("assigned");
    metrics.saved_view(if assigned {
        SavedViewOutcome::AssignedPage
    } else {
        SavedViewOutcome::DefaultPage
    });
    let title: String = catalog
        .collection(collection)
        .and_then(|c| c.display_name.clone())
        .unwrap_or_else(|| collection.to_owned())
        .chars()
        .take(120)
        .collect();
    let mut params = Map::new();
    params.insert("collection".into(), json!(collection));
    params.insert("id".into(), json!(id));
    let text = format!(
        "{title}\n\nThe record's page, as the person's Kelta app draws it. It loads the record in the person's client, as them; this result holds no record data. If the record does not exist or you cannot read it, the page says so.{}",
        workspace_link(workspace)
    );
    Ok(shown(
        catalog,
        workspace,
        max_result_bytes,
        Shown {
            title,
            definition: &definition,
            params,
            origin: ORIGIN_RECORD,
            view: attributes
                .get("view")
                .and_then(Value::as_str)
                .map(str::to_owned),
            routes,
            text,
        },
    ))
}

/// A draft record page and the record it is drawn on (kn-dev spec p8/17 R19).
struct Draft<'a> {
    collection: &'a str,
    id: &'a str,
    definition: &'a Value,
    title: Option<&'a str>,
    /// The route names `getAgentRecordPage` answered.
    routes: BTreeSet<String>,
}

/// Kn-dev spec p8/17 R20, R21: a draft that checks is drawn inert and unlinked, `origin` `draft`.
async fn show_draft(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    draft: Draft<'_>,
    max_result_bytes: usize,
    workspace: &Workspace,
    metrics: &Metrics,
) -> Result<ToolResult, ApiError> {
    let found = checked(
        catalog,
        definitions,
        draft.definition,
        &Check::Draft(draft.routes),
    )
    .await?;
    if !found.is_empty() {
        metrics.saved_view(SavedViewOutcome::DraftInvalid);
        return Ok(invalid_view(&found));
    }
    let title = draft.title.map_or_else(
        || {
            catalog
                .collection(draft.collection)
                .and_then(|c| c.display_name.clone())
                .unwrap_or_else(|| draft.collection.to_owned())
                .chars()
                .take(120)
                .collect()
        },
        str::to_owned,
    );
    let mut params = Map::new();
    params.insert("collection".into(), json!(draft.collection));
    params.insert("id".into(), json!(draft.id));
    let text = format!(
        "{title}\n\nA draft record page, drawn on this record: it is not saved, and its buttons do nothing until it is. It loads the record in the person's client, as them; this result holds no record data. {}",
        keep_it(
            catalog.address(),
            "To save it, call plan_config",
            &format!(
                " with a ui-views item whose definition is this one and a ui-slot-assignments item for slot detail.page that assigns it to {}, then apply_config.",
                draft.collection
            ),
        )
    );
    metrics.saved_view(SavedViewOutcome::Draft);
    Ok(shown(
        catalog,
        workspace,
        max_result_bytes,
        Shown {
            title,
            definition: draft.definition,
            params,
            origin: ORIGIN_DRAFT,
            view: None,
            routes: Vec::new(),
            text,
        },
    ))
}

// ---------------------------------------------------------------------------------------------
// view_request (R13–R17)
// ---------------------------------------------------------------------------------------------

/// One segment of an operation's path template.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Literal(String),
    Template(String),
}

/// One `GET` operation of the tenant's `/api/**` (R14.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayOperation {
    /// The `operationId`.
    pub operation_id: String,
    /// The path template.
    pub path: String,
    /// The OpenAPI file.
    pub file: String,
    /// `agent.tier`, when the operation has one (a `never` has none).
    pub tier: Option<String>,
    segments: Vec<Segment>,
}

/// Every `GET` under the server `/{tenantSlug}` and `/api/` of `agent-operations.json` (R14.2).
pub static RELAY_OPERATIONS: LazyLock<Vec<RelayOperation>> = LazyLock::new(|| {
    let document = parsed(AGENT_OPERATIONS);
    document
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|op| {
            op.get("server").and_then(Value::as_str) == Some(operations::TENANT_SERVER)
                && op.get("method").and_then(Value::as_str) == Some("GET")
        })
        .filter_map(|op| {
            let path = op.get("path")?.as_str()?;
            let rest = path.strip_prefix("/api/")?;
            Some(RelayOperation {
                operation_id: op.get("operationId")?.as_str()?.to_owned(),
                path: path.to_owned(),
                file: op
                    .get("file")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                tier: op
                    .pointer("/agent/tier")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                segments: rest
                    .split('/')
                    .map(
                        |s| match s.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                            Some(name) => Segment::Template(name.to_owned()),
                            None => Segment::Literal(s.to_owned()),
                        },
                    )
                    .collect(),
            })
        })
        .collect()
});

/// Why the relay refuses a request (R14), with a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The reason, also the metric's outcome.
    pub reason: ViewRequestOutcome,
    /// A fixed sentence.
    pub detail: &'static str,
    /// Whether another catalog of this caller could admit the read (kn-dev spec p8/37 R10, R18): a
    /// collection made or granted since a kept part was read.
    pub rests_on_catalog: bool,
}

fn refuse(reason: ViewRequestOutcome, detail: &'static str) -> Refusal {
    Refusal {
        reason,
        detail,
        rests_on_catalog: false,
    }
}

/// An admitted request: the operation and the decoded segments after `api/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admitted {
    /// The operation's `operationId`.
    pub operation_id: String,
    /// The decoded segments after `api/`, which `request_answer` encodes once each.
    pub segments: Vec<String>,
    /// The document of a computation (kn-dev spec p11/03 R8), which is then a `POST`; `None` for
    /// every read.
    pub computes: Option<Value>,
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// One segment percent-decoded once; `None` for a malformed escape or a result that is not UTF-8.
fn decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// R14.1: the decoded segments after `/api/` of a canonical path.
///
/// # Errors
/// [`Refusal`] `path`.
pub fn canonical(path: &str) -> Result<Vec<String>, Refusal> {
    let refused = |detail| refuse(ViewRequestOutcome::Path, detail);
    let Some(rest) = path.strip_prefix("/api/") else {
        return Err(refused("A view reads only below /api/"));
    };
    if path.contains(['#', '?']) {
        return Err(refused(
            "A path has no query or fragment: send the query as pairs",
        ));
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || path.contains('\\') {
        return Err(refused("A path has no encoded slash"));
    }
    let mut segments = Vec::new();
    for raw in rest.split('/') {
        if raw.is_empty() {
            return Err(refused("A path has no empty segment"));
        }
        let Some(decoded) = decode(raw) else {
            return Err(refused("A segment is not percent-encoded UTF-8"));
        };
        if decoded.contains(['/', '\\']) {
            return Err(refused("A path has no encoded slash"));
        }
        if matches!(raw, "." | "..") || matches!(decoded.as_str(), "." | "..") {
            return Err(refused("A path has no dot segment"));
        }
        segments.push(decoded);
    }
    if segments.first().is_some_and(|first| first == "modules") {
        return Err(refused("A view reads no module route"));
    }
    Ok(segments)
}

/// R14.2: the one operation whose template matches `segments`, with its parameters; the most
/// literal segments win, compared from the left, as axum's router decides.
///
/// # Errors
/// [`Refusal`] `unknown-operation`: no match, or two that tie.
pub fn matched(
    segments: &[String],
) -> Result<(&'static RelayOperation, BTreeMap<String, String>), Refusal> {
    matched_in(&RELAY_OPERATIONS, segments)
}

fn matched_in<'o>(
    operations: &'o [RelayOperation],
    segments: &[String],
) -> Result<(&'o RelayOperation, BTreeMap<String, String>), Refusal> {
    let unknown = || {
        refuse(
            ViewRequestOutcome::UnknownOperation,
            "No platform read has this path",
        )
    };
    let mut best: Option<(Vec<bool>, &'o RelayOperation)> = None;
    let mut tied = false;
    for op in operations {
        if op.segments.len() != segments.len() {
            continue;
        }
        let fits = op
            .segments
            .iter()
            .zip(segments)
            .all(|(template, value)| match template {
                Segment::Literal(literal) => literal == value,
                Segment::Template(_) => !value.is_empty(),
            });
        if !fits {
            continue;
        }
        let shape: Vec<bool> = op
            .segments
            .iter()
            .map(|s| matches!(s, Segment::Literal(_)))
            .collect();
        match &best {
            Some((current, _)) if *current > shape => {}
            Some((current, _)) if *current == shape => tied = true,
            _ => {
                best = Some((shape, op));
                tied = false;
            }
        }
    }
    let Some((_, op)) = best else {
        return Err(unknown());
    };
    if tied {
        return Err(unknown());
    }
    let params = op
        .segments
        .iter()
        .zip(segments)
        .filter_map(|(template, value)| match template {
            Segment::Template(name) => Some((name.clone(), value.clone())),
            Segment::Literal(_) => None,
        })
        .collect();
    Ok((op, params))
}

/// R14.4: a `read` operation outside every security area, by its file, its concrete path and its
/// `{collection}`. The concrete path's first segment is checked as a collection too: a
/// collection's own literal operation (kn-dev spec p9/07's `/api/users`, served at a node) matches
/// before `/api/{collection}` and must not leave the collection's area.
///
/// # Errors
/// [`Refusal`] `write-tier`, `plan-tier` or `security-area`.
pub fn tier_and_area(
    op: &RelayOperation,
    segments: &[String],
    params: &BTreeMap<String, String>,
) -> Result<(), Refusal> {
    match op.tier.as_deref() {
        Some("write") => {
            return Err(refuse(ViewRequestOutcome::WriteTier, "Views only read"));
        }
        Some("plan") => {
            return Err(refuse(ViewRequestOutcome::PlanTier, "Views only read"));
        }
        _ => {}
    }
    let concrete = format!("/api/{}", segments.join("/"));
    let area = operations::security_area_of(&op.file, &op.path).is_some()
        || operations::path_in_security_area(&concrete)
        || segments
            .first()
            .is_some_and(|c| operations::collection_in_security_area(c))
        || params
            .get("collection")
            .is_some_and(|c| operations::collection_in_security_area(c));
    if area {
        return Err(refuse(
            ViewRequestOutcome::SecurityArea,
            "A view draws no security administration data",
        ));
    }
    Ok(())
}

/// The query names `list_records` sends (spec p5/14 C12): the list grammar's families.
fn record_list_query(name: &str) -> bool {
    let members = name.split('[').count() - 1;
    match name.split('[').next().unwrap_or_default() {
        "filter" => (1..=2).contains(&members),
        "fields" => members == 1,
        "page" => name == "page[number]" || name == "page[size]",
        "sort" | "include" => members == 0,
        _ => false,
    }
}

/// `get_record`'s query names: a sparse fieldset and include paths.
fn record_get_query(name: &str) -> bool {
    (name.starts_with("fields[") && name.matches('[').count() == 1) || name == "include"
}

/// `search`'s bound (spec p5/16): only `filter[text]` (1–500 characters) and `page[size]`
/// (1–100), each at most once, `filter[text]` present.
fn search_query(query: &[(String, String)]) -> bool {
    let mut text = 0;
    let mut size = 0;
    for (name, value) in query {
        match name.as_str() {
            "filter[text]" if (1..=500).contains(&value.chars().count()) => text += 1,
            "page[size]" if value.parse::<u32>().is_ok_and(|n| (1..=100).contains(&n)) => {
                size += 1;
            }
            _ => return false,
        }
    }
    text == 1 && size <= 1
}

/// R14.3: a tool of this caller's catalog serves the read, with its bound.
///
/// # Errors
/// [`Refusal`] `not-in-catalog`.
pub fn relayable(
    catalog: &Catalog,
    operations: &Operations,
    op: &RelayOperation,
    params: &BTreeMap<String, String>,
    query: &[(String, String)],
) -> Result<(), Refusal> {
    let in_enum = |tool: &str, value: Option<&String>| {
        value.is_some_and(|value| user_enum(catalog, tool).contains(&value.as_str()))
    };
    // The name of a system collection never becomes a user collection's.
    let system = |value: Option<&String>| {
        value.is_some_and(|value| catalog.collection(value).is_some_and(|c| c.system))
    };
    // Whether the catalog admits the read, and whether nothing else refuses it.
    let (ok, otherwise) = match op.operation_id.as_str() {
        "listRecords" => {
            let collection = params.get("collection");
            (
                in_enum(LIST_RECORDS, collection),
                !system(collection) && query.iter().all(|(name, _)| record_list_query(name)),
            )
        }
        "getRecord" => {
            let collection = params.get("collection");
            (
                in_enum(GET_RECORD, collection),
                !system(collection) && query.iter().all(|(name, _)| record_get_query(name)),
            )
        }
        "getCollectionDefinition" => {
            let name = params.get("name");
            (
                in_enum(DESCRIBE_COLLECTION, name),
                !system(name) && query.is_empty(),
            )
        }
        // Always listed (spec p5/16), within its tool's two parameters.
        "search" => (true, search_query(query)),
        claimed if operations::claimed(claimed) => (false, false),
        operation_id => match operations.listed_operation(operation_id) {
            // Without a generated tool no catalog lists it.
            None => (
                false,
                operations::GENERATED
                    .iter()
                    .any(|tool| tool.operation_id == operation_id),
            ),
            Some((tool, input)) => {
                let collection_ok = match &tool.gate.collection {
                    Some((GateCollection::PathParameter, _)) => {
                        let names = input
                            .pointer("/properties/collection/enum")
                            .and_then(Value::as_array);
                        params.get("collection").is_some_and(|c| {
                            names.is_some_and(|names| names.iter().any(|n| n == c.as_str()))
                        })
                    }
                    _ => true,
                };
                (
                    collection_ok,
                    query.iter().all(|(name, _)| tool.admits_query(name)),
                )
            }
        },
    };
    if ok && otherwise {
        return Ok(());
    }
    Err(Refusal {
        rests_on_catalog: otherwise,
        ..refuse(
            ViewRequestOutcome::NotInCatalog,
            "No tool of yours serves this read",
        )
    })
}

/// R14's admission, checks in the order 1, 2, 4, 3; the first that fails names the reason.
///
/// # Errors
/// The first [`Refusal`].
pub fn admit(
    catalog: &Catalog,
    operations: &Operations,
    path: &str,
    query: &[(String, String)],
) -> Result<Admitted, Refusal> {
    let segments = canonical(path)?;
    let (op, params) = matched(&segments)?;
    tier_and_area(op, &segments, &params)?;
    relayable(catalog, operations, op, &params, query)?;
    Ok(Admitted {
        operation_id: op.operation_id.clone(),
        segments,
        computes: None,
    })
}

/// The two computations a View may ask for (kn-dev spec p11/03 R8), by exact path: each changes no
/// data, is tier `read` and is in core's `COMPUTE_ONLY`. The app's `host.ts` and the shared core's
/// `read_only.rs` name the same two (`computations_agree`). A code constant: another path here is
/// a security review, never data.
pub const COMPUTATIONS: [(&str, &str); 2] = [
    ("previewReport", "/api/report-previews"),
    ("runReport", "/api/report-runs"),
];

/// The most bytes of a computation's document (kn-dev spec p11/03 R8): the most
/// `reports.max-definition-bytes` can be, and 16 KiB for the rest. A tenant's own value is
/// core's to hold, which refuses a longer definition.
pub const MAX_COMPUTE_BYTES: usize = 1_048_576 + 16_384;

/// The attributes a computation's document may hold (kn-dev spec p11/03 R8). `mode` only as
/// `live`; `definition` only for a preview. Never `summary` (R30).
const COMPUTE_ATTRIBUTES: [&str; 5] = ["definition", "parameters", "timeZone", "datasets", "mode"];

/// The document of computation `operation_id`, when it holds only what R8 names.
fn computation_body(operation_id: &str, body: &Value) -> Option<()> {
    let only = |value: &Value, members: &[&str]| -> Option<()> {
        value
            .as_object()?
            .keys()
            .all(|key| members.contains(&key.as_str()))
            .then_some(())
    };
    let run = operation_id == "runReport";
    only(body, &["data"])?;
    let data = body.get("data")?;
    only(data, &["type", "attributes", "relationships"])?;
    let kind = if run {
        "report-runs"
    } else {
        "report-previews"
    };
    (data.get("type")?.as_str()? == kind).then_some(())?;
    if let Some(attributes) = data.get("attributes") {
        only(attributes, &COMPUTE_ATTRIBUTES)?;
        let live = attributes.get("mode").is_none_or(|mode| mode == "live");
        (live && !(run && attributes.get("definition").is_some())).then_some(())?;
    }
    match data.get("relationships") {
        None => (!run).then_some(()),
        Some(relationships) => {
            only(relationships, &["report"])?;
            run.then_some(())
        }
    }
}

/// The admission of a `POST` (kn-dev spec p11/03 R8): the method and the exact path decide, then
/// the query, then this caller's own tool list, then the document.
///
/// # Errors
/// The first [`Refusal`]; any other path is a write, refused as one.
pub fn admit_computation(
    operations: &Operations,
    path: &str,
    query: &[(String, String)],
    body: Option<&Value>,
) -> Result<Admitted, Refusal> {
    let Some((operation_id, _)) = COMPUTATIONS.iter().find(|(_, exact)| *exact == path) else {
        return Err(refuse(ViewRequestOutcome::WriteTier, "Views only read"));
    };
    if !query.is_empty() {
        return Err(refuse(
            ViewRequestOutcome::Path,
            "A report's run takes no query",
        ));
    }
    let listed = operations
        .listed_operation(operation_id)
        .is_some_and(|(op, _)| op.tier == operations::Tier::Read && op.path == path);
    if !listed {
        return Err(Refusal {
            rests_on_catalog: true,
            ..refuse(
                ViewRequestOutcome::NotInCatalog,
                "No tool of yours runs this report",
            )
        });
    }
    let refused = |detail| refuse(ViewRequestOutcome::Body, detail);
    let Some(body) = body else {
        return Err(refused("A report's run needs its document"));
    };
    if computation_body(operation_id, body).is_none() {
        return Err(refused(
            "A view runs a report live, by its definition or its id, with parameters, timeZone and datasets only",
        ));
    }
    if serde_json::to_vec(body).map_or(usize::MAX, |bytes| bytes.len()) > MAX_COMPUTE_BYTES {
        return Err(refused("The report's definition is too large"));
    }
    Ok(Admitted {
        operation_id: (*operation_id).to_owned(),
        segments: canonical(path)?,
        computes: Some(body.clone()),
    })
}

const RELAY_HINT: &str = "Ask for a smaller page.";
/// What a run over `max-result-bytes` says (kn-dev spec p11/03 R8).
pub const REPORT_TOO_LARGE: &str = "This report is too large to show here. Open it in Kelta.";

/// `view_request` (R13–R17): `catalog` is the narrow read (R16a), `operations` its operation tools.
#[allow(clippy::too_many_arguments)]
pub async fn relay(
    catalog: &Catalog,
    operations: &Operations,
    api: &dyn Api,
    arguments: &Value,
    max_bytes: usize,
    deadline: Option<tokio::time::Instant>,
    metrics: &Metrics,
) -> ToolResult {
    let started = Instant::now();
    let result = relay_inner(
        catalog, operations, api, arguments, max_bytes, deadline, metrics,
    )
    .await;
    metrics.tool_call(VIEW_REQUEST, result.outcome, started.elapsed());
    result
}

async fn relay_inner(
    catalog: &Catalog,
    operations: &Operations,
    api: &dyn Api,
    arguments: &Value,
    max_bytes: usize,
    deadline: Option<tokio::time::Instant>,
    metrics: &Metrics,
) -> ToolResult {
    if let Some(refused) = refusal(problems(&RELAY_INPUT, arguments)) {
        return refused;
    }
    let path = arguments
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let query: Vec<(String, String)> = arguments
        .get("query")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|pair| {
            Some((
                pair.get(0)?.as_str()?.to_owned(),
                pair.get(1)?.as_str()?.to_owned(),
            ))
        })
        .collect();
    let body = arguments.get("body");
    let admitted = match arguments.get("method").and_then(Value::as_str) {
        Some("POST") => admit_computation(operations, path, &query, body),
        _ if body.is_some() => return invalid("/body", "A GET has no body"),
        _ => admit(catalog, operations, path, &query),
    };
    let admitted = match admitted {
        Ok(admitted) => admitted,
        Err(refusal) => {
            metrics.view_request(refusal.reason);
            return refused(&refusal);
        }
    };
    metrics.view_request(ViewRequestOutcome::Sent);
    let over = Over::hint(if admitted.computes.is_some() {
        REPORT_TOO_LARGE
    } else {
        RELAY_HINT
    });
    match sent(api, admitted, query, max_bytes, deadline).await {
        Ok(answer) => sized(ToolResult::ok(answer), max_bytes, &over),
        Err(error) => platform_error(error, max_bytes, &over),
    }
}

/// The relay's `403` (R15).
pub(crate) fn refused(refusal: &Refusal) -> ToolResult {
    let mut extra = Map::new();
    extra.insert("meta".into(), json!({"reason": refusal.reason.label()}));
    ToolResult::local(
        StatusCode::FORBIDDEN,
        VIEW_REQUEST_REFUSED,
        refusal.detail.to_owned(),
        extra,
    )
}

/// One admitted read or computation, answered as `{status, headers, body}` (R15), read up to `max_bytes`; the
/// wait ends at `deadline` less [`DEADLINE_MARGIN`].
pub(crate) async fn sent(
    api: &dyn Api,
    admitted: Admitted,
    query: Vec<(String, String)>,
    max_bytes: usize,
    deadline: Option<tokio::time::Instant>,
) -> Result<Value, ApiError> {
    let segments: Vec<&str> = admitted.segments.iter().map(String::as_str).collect();
    let method = if admitted.computes.is_some() {
        Method::POST
    } else {
        Method::GET
    };
    let call = ApiCall::new(method, &segments, query, admitted.computes);
    let sent = api.answer(call, max_bytes);
    let answer = match deadline {
        Some(deadline) => {
            let end = deadline.checked_sub(DEADLINE_MARGIN).unwrap_or(deadline);
            tokio::time::timeout_at(end, sent)
                .await
                .unwrap_or(Err(ApiError::Timeout))?
        }
        None => sent.await?,
    };
    let mut headers = Map::new();
    for (name, value) in [
        ("ETag", answer.etag),
        ("Location", answer.location),
        ("Content-Type", answer.content_type),
    ] {
        if let Some(value) = value {
            headers.insert(name.to_owned(), json!(value));
        }
    }
    Ok(json!({
        "status": answer.status.as_u16(),
        "headers": headers,
        "body": answer.body.unwrap_or(Value::Null),
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::catalog::tests::definition;
    use crate::tools::tests::Fake;
    use crate::transport::{Host, Rpc, Settings, answer};

    fn orders_schema() -> Value {
        json!({"type": "object", "required": ["name"], "properties": {
            "name": {"type": "string"},
            "amount": {"type": "number"},
            "status": {"type": "string", "enum": ["open", "won"]},
            "closedAt": {"type": ["string", "null"], "format": "date-time"},
            "dueOn": {"type": "string", "format": "date"},
            "createdAt": {"type": "string", "format": "date-time", "readOnly": true}
        }})
    }

    fn permissions(entries: &[(&str, bool)]) -> Value {
        let mut objects = Map::new();
        for (name, read) in entries {
            objects.insert(
                (*name).to_owned(),
                json!({"canCreate": false, "canRead": read, "canEdit": false, "canDelete": false}),
            );
        }
        json!({"systemPermissions": {}, "objectPermissions": objects, "fieldPermissions": {}})
    }

    /// A reader of `orders` (user) who may also read the system collections `users` and
    /// `flow-runs`.
    fn catalog() -> Catalog {
        Catalog::of(
            &[
                definition("orders", false, orders_schema()),
                definition(
                    "users",
                    true,
                    json!({"properties": {"email": {"type": "string"}}}),
                ),
                definition("flow-runs", true, json!({"properties": {}})),
            ],
            &permissions(&[("orders", true), ("users", true), ("flow-runs", true)]),
            500,
        )
    }

    fn view(nodes: Value, sources: Value, actions: Value) -> Value {
        json!({"schemaVersion": 1, "state": {}, "sources": sources, "actions": actions, "nodes": nodes})
    }

    fn table(source: &str) -> Value {
        json!({"kind": "component", "id": "t", "type": "kn.data-table", "componentVersion": "1.2.0",
            "props": {"source": source, "columns": [{"label": "Name", "path": ["attributes", "name"]}]},
            "slots": {}, "events": {}})
    }

    fn query(collection: &str, select: &[&str]) -> Value {
        json!({"kind": "query", "collection": collection, "select": select, "pageSize": 20})
    }

    fn codes(problems: &[Problem]) -> Vec<String> {
        problems
            .iter()
            .map(|p| format!("{} {}", p.code, p.pointer))
            .collect()
    }

    /// R2: `show_view`'s `definition` is kn-protocol's `view.v1`, its shared definitions once
    /// under `$defs` (kn-dev spec p8/41 R6): the root's members, and the other two arguments.
    #[test]
    fn input_schema_is_view_v1() {
        let input = show_view_input(None).whole();
        let definition = &input["properties"]["definition"];
        let view: Value = serde_json::from_str(VIEW_SCHEMA).unwrap();
        let members: Vec<&String> = view["properties"].as_object().unwrap().keys().collect();
        let published: Vec<&String> = definition["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(members, published);
        assert_eq!(definition["required"], view["required"]);
        assert!(definition.get("$defs").is_none() && definition.get("$id").is_none());
        assert!(input["$defs"].is_object());
        assert_eq!(input["additionalProperties"], json!(false));
        assert!(
            input.get("required").is_none(),
            "definition or view, checked at the call"
        );
        assert!(
            input["properties"].get("view").is_none(),
            "no saved list read"
        );
        let tool = show_view_tool(&catalog(), None).whole();
        assert_eq!(tool["_meta"], json!({"ui": {"resourceUri": VIEW_URI}}));
        assert_eq!(
            tool["annotations"],
            json!({"readOnlyHint": true, "openWorldHint": false})
        );
        let relay = view_request_tool().whole();
        assert_eq!(
            relay["_meta"],
            json!({"ui": {"resourceUri": VIEW_URI, "visibility": ["app"]}})
        );
        assert!(
            relay["description"]
                .as_str()
                .unwrap()
                .starts_with("Used by the Kelta view app only.")
        );
        assert_eq!(
            relay["inputSchema"]["properties"]["method"],
            json!({"enum": ["GET", "POST"], "description": "Views only read (R14.4). `POST` runs a report and nothing else."})
        );
    }

    /// R1, R13: both tools for a reader of a user collection, neither for a caller who reads
    /// only system collections.
    #[test]
    fn listed_only_for_a_reader_of_a_user_collection() {
        let names: Vec<String> = tools(&catalog(), None)
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        // `view_open` follows them, by its own setting (kn-dev spec p8/37 C5).
        assert_eq!(names, VIEW_TOOL_NAMES[..3]);
        let system_only = Catalog::of(
            &[definition("users", true, json!({}))],
            &permissions(&[("users", true)]),
            500,
        );
        assert!(tools(&system_only, None).is_empty());
    }

    /// R3: the checker runs as publishing would, against the view app's own catalog and the
    /// caller's non-system collections, and R3's own refusals are added at their pointers.
    #[test]
    fn checks_published_against_the_embedded_catalog() {
        let catalog = catalog();
        assert!(COMPONENTS.contains_key("kn.data-table"));
        // The catalog is the view app's: an excluded block is unknown.
        for excluded in ["kn.record-form", "kn.map", "kn.html-document"] {
            assert!(!COMPONENTS.contains_key(excluded), "{excluded}");
        }
        // Kn-dev spec p8/10 R16: the read-only session draws the record page.
        assert!(COMPONENTS.contains_key("kn.record-detail"));
        let ok = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name", "amount"])}),
            json!({}),
        );
        assert_eq!(codes(&check(&catalog, &ok)), Vec::<String>::new());
        // A system collection's source is unresolved (published: an error, not a warning).
        let system = view(
            json!([table("u")]),
            json!({"u": query("users", &["email"])}),
            json!({}),
        );
        assert_eq!(
            codes(&check(&catalog, &system)),
            ["VIEW_SOURCE_UNRESOLVED /sources/u/collection"]
        );
        // An unknown field of a readable collection.
        let unknown_field = view(
            json!([]),
            json!({"a": {"kind": "aggregate", "collection": "orders", "groupBy": ["nope"]}}),
            json!({}),
        );
        assert_eq!(
            codes(&check(&catalog, &unknown_field)),
            ["VIEW_SOURCE_UNRESOLVED /sources/a/groupBy/0"]
        );
        // An excluded block.
        let excluded = view(
            json!([{"kind": "component", "id": "f", "type": "kn.record-form", "componentVersion": "1.0.0", "props": {}, "slots": {}, "events": {}}]),
            json!({}),
            json!({}),
        );
        assert!(
            check(&catalog, &excluded)
                .iter()
                .any(|p| p.code == "VIEW_COMPONENT_UNKNOWN" && p.pointer == "/nodes/0/type"),
            "{:?}",
            check(&catalog, &excluded)
        );
        // R3's refusals: row actions, a submitForm action, a module-route source.
        let mut row_actions = table("open");
        row_actions["props"]["rowActions"] = json!([]);
        let refused = view(
            json!([{"kind": "component", "id": "s", "type": "kn.stack", "componentVersion": "1.2.0", "props": {}, "slots": {"children": [row_actions]}, "events": {}}]),
            json!({"open": query("orders", &["name"]), "m": {"kind": "module-route", "module": "kn-sample", "route": "items"}}),
            json!({"save": {"kind": "submitForm", "nodeId": "s"}}),
        );
        let found = codes(&check(&catalog, &refused));
        for expected in [
            "VIEW_ACTION_INVALID /nodes/0/slots/children/0/props/rowActions",
            "VIEW_ACTION_INVALID /actions/save/kind",
            "VIEW_SOURCE_INVALID /sources/m/kind",
        ] {
            assert!(
                found.iter().any(|f| f == expected),
                "{expected} in {found:?}"
            );
        }
    }

    /// Kn-dev spec p8/11: `show_view` gets core-views' three refusals of a definition that would
    /// draw nothing, with no kn-mcp code: a source path that misses the result's shape (or names
    /// a field the collection lacks), a record block outside `kn.record-detail`, and an unbounded
    /// `timeBucket`.
    #[test]
    fn the_view_check_refuses_what_would_draw_nothing() {
        let stat = |path: Value| {
            json!({"kind": "component", "id": "s", "type": "kn.stat", "componentVersion": "1.2.0",
                "props": {"label": "Open", "value": {"$source": "open", "path": path}}, "slots": {}, "events": {}})
        };
        let sources = json!({"open": query("orders", &["name"])});
        for (path, expected) in [
            (
                json!(["attributes", "name"]),
                "VIEW_SOURCE_PATH_INVALID /nodes/0/props/value/path/0",
            ),
            (
                json!(["data", "attributes", "name"]),
                "VIEW_SOURCE_PATH_INVALID /nodes/0/props/value/path/1",
            ),
            (
                json!(["data", 0, "attributes", "nope"]),
                "VIEW_SOURCE_UNRESOLVED /nodes/0/props/value/path/3",
            ),
        ] {
            assert_eq!(
                codes(&check(
                    &catalog(),
                    &view(json!([stat(path)]), sources.clone(), json!({}))
                )),
                [expected]
            );
        }
        assert_eq!(
            codes(&check(
                &catalog(),
                &view(
                    json!([stat(json!(["data", 0, "attributes", "name"]))]),
                    sources,
                    json!({})
                )
            )),
            Vec::<String>::new()
        );
        let field = json!({"kind": "component", "id": "f", "type": "kn.record-field", "componentVersion": "1.1.0",
            "props": {"field": "name"}, "slots": {}, "events": {}});
        assert_eq!(
            codes(&check(
                &catalog(),
                &view(json!([field]), json!({}), json!({}))
            )),
            ["VIEW_COMPONENT_PLACEMENT /nodes/0"]
        );
        let bucketed = json!({"m": {"kind": "aggregate", "collection": "orders", "groupBy": ["closedAt"],
            "timeBucket": "month", "sumOf": ["amount"], "filter": {"closedAt": {"gte": "2026-01-01T00:00:00Z"}}}});
        let problems = check(&catalog(), &view(json!([]), bucketed, json!({})));
        assert_eq!(codes(&problems), ["VIEW_SOURCE_INVALID /sources/m/filter"]);
        assert_eq!(
            problems[0].message,
            "timeBucket needs filter[closedAt][gte] and filter[closedAt][lt]"
        );
    }

    /// R18: each example definition of `kn://docs/view-app` checks against a collection like
    /// the one it names.
    #[test]
    fn the_docs_examples_check() {
        let doc = include_str!("../../../docs/agents/view-app.md");
        let examples: Vec<Value> = doc
            .split("```json")
            .skip(1)
            .map(|block| serde_json::from_str(block.split("```").next().unwrap()).unwrap())
            .collect();
        assert_eq!(examples.len(), 3);
        for example in &examples {
            assert_eq!(
                codes(&check(&catalog(), example)),
                Vec::<String>::new(),
                "{example}"
            );
        }
    }

    /// Definitions of a catalog that already holds every schema.
    struct Whole;

    impl Definitions for Whole {
        fn schemas<'a>(
            &'a self,
            _names: Option<Vec<String>>,
        ) -> futures::future::BoxFuture<'a, Result<crate::parts::Schemas, ApiError>> {
            Box::pin(async { Ok(crate::parts::Schemas::new()) })
        }
    }

    fn show(
        catalog: &Catalog,
        arguments: &Value,
        max_view_bytes: usize,
        max_result_bytes: usize,
        workspace: &Workspace,
    ) -> ToolResult {
        futures::executor::block_on(super::show(
            catalog,
            &Whole,
            arguments,
            max_view_bytes,
            max_result_bytes,
            workspace,
        ))
        .unwrap()
    }

    fn settings() -> Settings {
        Settings {
            workspace: Workspace {
                origin: "https://kelta.example".to_owned(),
                slug: "acme".to_owned(),
                ..Workspace::default()
            },
            ..Settings::default()
        }
    }

    fn rpc(name: &str, arguments: Value) -> Rpc {
        Rpc {
            id: json!(1),
            method: "tools/call".to_owned(),
            params: json!({"name": name, "arguments": arguments}),
            version: crate::transport::LATEST,
        }
    }

    fn platform() -> Vec<Result<Value, ApiError>> {
        vec![
            Ok(json!({"data": [definition("orders", false, orders_schema())]})),
            Ok(json!({"data": {"attributes": permissions(&[("orders", true)])}})),
        ]
    }

    /// Kn-dev spec p8/21 R9: the result carries the View's relay bound, the install's
    /// `max-view-relays-in-flight` capped by its `max-in-flight-per-caller`; 4 by default.
    #[tokio::test]
    async fn show_view_carries_max_relays_capped_by_the_caller_bound() {
        let of = |values: Value| Settings::of(values.as_object().unwrap());
        assert_eq!(of(json!({})).view_relays_in_flight(), 4);
        assert_eq!(
            of(json!({"max-view-relays-in-flight": 10, "max-in-flight-per-caller": 3}))
                .view_relays_in_flight(),
            3
        );
        assert_eq!(
            of(json!({"max-view-relays-in-flight": 6})).view_relays_in_flight(),
            6
        );
        // Out of range is the default.
        assert_eq!(
            of(json!({"max-view-relays-in-flight": 17, "max-in-flight-per-caller": 0}))
                .view_relays_in_flight(),
            4
        );
        let definition = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({}),
        );
        for (bound, expected) in [(None, 4), (Some(3), 3)] {
            let fake = Routed::new(vec![]);
            let mut settings = settings();
            if let Some(bound) = bound {
                settings.workspace.max_relays_in_flight = bound;
            }
            let response = answer(
                &rpc(SHOW_VIEW, json!({"definition": definition})),
                &fake,
                &settings,
                "1.7.0",
                &Metrics::global(),
                None,
                &Host::default(),
            )
            .await;
            assert_eq!(
                response["result"]["structuredContent"]["limits"],
                json!({"maxRelaysInFlight": expected, "viewOpenWaitMs": 1500}),
                "{response}"
            );
        }
    }

    /// R4, R5: `show_view` answers the checked definition, the workspace and the permissions,
    /// with no record data and no platform request beyond the catalog read.
    #[tokio::test]
    async fn show_view_makes_no_platform_request_beyond_the_catalog() {
        let fake = Routed::new(vec![]);
        let definition = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({}),
        );
        let response = answer(
            &rpc(
                SHOW_VIEW,
                json!({"definition": definition, "title": "Open orders"}),
            ),
            &fake,
            &settings(),
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let result = &response["result"];
        assert_eq!(result["isError"], json!(false), "{response}");
        let structured = &result["structuredContent"];
        assert_eq!(structured["kind"], "kn-view");
        assert_eq!(structured["contractVersion"], CONTRACT_VERSION);
        assert_eq!(structured["origin"], "agent");
        assert_eq!(structured["view"], Value::Null);
        assert_eq!(structured["routes"], json!([]));
        assert_eq!(structured["readOnly"], true);
        assert_eq!(structured["title"], "Open orders");
        assert_eq!(structured["definition"], definition);
        assert_eq!(
            structured["workspace"],
            json!({"origin": "https://kelta.example", "slug": "acme"})
        );
        assert_eq!(structured["permissions"], permissions(&[("orders", true)]));
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Open orders\n"), "{text}");
        assert!(text.contains("https://kelta.example/acme/app"), "{text}");
        assert!(text.contains("plan_config"), "{text}");
        let schema: Value = serde_json::from_str(RESULT_SCHEMA).unwrap();
        let errors = problems(&schema, structured);
        assert!(errors.is_empty(), "{errors:?}");
        // The index, the permissions and the named collection's definition (kn-dev spec p8/37 R2),
        // and nothing else: no record is read.
        assert_eq!(
            fake.paths(),
            [
                "collection-definitions",
                "me/permissions",
                "collection-definitions"
            ]
        );
    }

    /// R2, R3: a member outside the input, and a definition over `max-view-bytes`, are
    /// `INVALID_ARGUMENT` before any check; a definition that does not check is `422
    /// VIEW_INVALID` with pointers under `/definition`.
    #[test]
    fn show_view_refusals() {
        let workspace = Workspace::default();
        let unknown = show(
            &catalog(),
            &json!({"definition": {}, "extra": 1}),
            65_536,
            1 << 20,
            &workspace,
        );
        assert_eq!(unknown.structured["errors"][0]["code"], "INVALID_ARGUMENT");
        assert_eq!(
            unknown.structured["errors"][0]["source"]["pointer"],
            "/extra"
        );
        let big = view(
            json!([{"kind": "text", "id": "x", "value": "a".repeat(5_000)}]),
            json!({}),
            json!({}),
        );
        let over = show(
            &catalog(),
            &json!({"definition": big}),
            4_096,
            1 << 20,
            &workspace,
        );
        assert_eq!(over.structured["errors"][0]["code"], "INVALID_ARGUMENT");
        let bad = view(json!([table("missing")]), json!({}), json!({}));
        let refused = show(
            &catalog(),
            &json!({"definition": bad}),
            65_536,
            1 << 20,
            &workspace,
        );
        assert!(refused.is_error);
        assert_eq!(refused.structured["status"], 422);
        assert_eq!(refused.structured["code"], VIEW_INVALID);
        assert!(
            refused.structured["errors"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["source"]["pointer"]
                    .as_str()
                    .unwrap()
                    .starts_with("/definition/")),
            "{}",
            refused.structured
        );
        let ok = view(
            json!([table("o")]),
            json!({"o": query("orders", &["name"])}),
            json!({}),
        );
        let small = show(
            &catalog(),
            &json!({"definition": ok}),
            65_536,
            200,
            &workspace,
        );
        assert_eq!(small.structured["errors"][0]["code"], "RESULT_TOO_LARGE");
    }

    /// R6: the resource answers the HTML with the mcp-app type and empty CSP lists.
    #[test]
    fn the_resource_is_the_view_app() {
        let contents = &resource()["contents"][0];
        assert_eq!(contents["uri"], VIEW_URI);
        assert_eq!(contents["mimeType"], VIEW_MIME);
        assert_eq!(contents["text"].as_str().unwrap().len(), VIEW_HTML.len());
        assert!(
            VIEW_HTML
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("<!doctype html")
        );
        assert_eq!(
            contents["_meta"]["ui"]["csp"],
            json!({"connectDomains": [], "resourceDomains": [], "frameDomains": [], "baseUriDomains": []})
        );
    }

    fn segments(path: &str) -> Vec<String> {
        canonical(path).unwrap()
    }

    fn operation_of(path: &str) -> String {
        matched(&segments(path)).unwrap().0.operation_id.clone()
    }

    /// R14.2: the most literal segments win, from the left, for every pair of overlapping
    /// templates in `agent-operations.json`.
    #[test]
    fn relay_match_prefers_literal_segments() {
        assert_eq!(operation_of("/api/me/permissions"), "getMyPermissions");
        assert_eq!(operation_of("/api/orders/_aggregate"), "aggregateRecords");
        assert_eq!(operation_of("/api/flow-runs"), "listFlowRuns");
        assert_eq!(
            operation_of("/api/flow-runs/_aggregate"),
            "aggregateFlowRuns"
        );
        assert_eq!(operation_of("/api/orders"), "listRecords");
        assert_eq!(operation_of("/api/orders/abc"), "getRecord");
        assert_eq!(
            operation_of("/api/orders/_history"),
            "listCollectionVersions"
        );
        // Every overlapping pair: a concrete path built from one template's literals (and a
        // filler for each template segment) never ties, and the winner is the one with the most
        // literal segments from the left.
        let ops = &*RELAY_OPERATIONS;
        let mut pairs = 0;
        for a in ops {
            for b in ops {
                if a.operation_id >= b.operation_id || a.segments.len() != b.segments.len() {
                    continue;
                }
                let overlap = a
                    .segments
                    .iter()
                    .zip(&b.segments)
                    .all(|(x, y)| match (x, y) {
                        (Segment::Literal(x), Segment::Literal(y)) => x == y,
                        _ => true,
                    });
                if !overlap {
                    continue;
                }
                pairs += 1;
                let concrete: Vec<String> = a
                    .segments
                    .iter()
                    .zip(&b.segments)
                    .map(|(x, y)| match (x, y) {
                        (Segment::Literal(l), _) | (_, Segment::Literal(l)) => l.clone(),
                        _ => "x".to_owned(),
                    })
                    .collect();
                let (won, _) = matched(&concrete).unwrap_or_else(|_| panic!("{concrete:?} ties"));
                // The winner matches, and no matching template has more literal segments from
                // the left (a third template may beat both of the pair).
                let shape = |op: &RelayOperation| -> Vec<bool> {
                    op.segments
                        .iter()
                        .map(|s| matches!(s, Segment::Literal(_)))
                        .collect()
                };
                let fits = |op: &RelayOperation| {
                    op.segments.len() == concrete.len()
                        && op.segments.iter().zip(&concrete).all(|(s, c)| match s {
                            Segment::Literal(l) => l == c,
                            Segment::Template(_) => true,
                        })
                };
                assert!(fits(won), "{concrete:?}");
                for other in ops.iter().filter(|op| fits(op)) {
                    assert!(
                        shape(won) >= shape(other),
                        "{concrete:?}: {} over {}",
                        other.operation_id,
                        won.operation_id
                    );
                }
                assert!(shape(won) >= shape(a).max(shape(b)), "{concrete:?}");
            }
        }
        assert!(pairs >= 3, "{pairs}");
    }

    fn synthetic(operation_id: &str, path: &str, file: &str, tier: Option<&str>) -> RelayOperation {
        RelayOperation {
            operation_id: operation_id.to_owned(),
            path: path.to_owned(),
            file: file.to_owned(),
            tier: tier.map(str::to_owned),
            segments: path
                .strip_prefix("/api/")
                .unwrap()
                .split('/')
                .map(
                    |s| match s.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                        Some(name) => Segment::Template(name.to_owned()),
                        None => Segment::Literal(s.to_owned()),
                    },
                )
                .collect(),
        }
    }

    /// R14.2: two matches of the same shape tie: `unknown-operation`; so is no match.
    #[test]
    fn ties_are_unknown_operation() {
        let ops = [
            synthetic("a", "/api/{x}/one", "f", Some("read")),
            synthetic("b", "/api/{y}/one", "f", Some("read")),
            synthetic("c", "/api/two/{z}", "f", Some("read")),
        ];
        let tie = matched_in(&ops, &["k".to_owned(), "one".to_owned()]).unwrap_err();
        assert_eq!(tie.reason, ViewRequestOutcome::UnknownOperation);
        let (won, params) = matched_in(&ops, &["two".to_owned(), "v".to_owned()]).unwrap();
        assert_eq!(won.operation_id, "c");
        assert_eq!(params.get("z").map(String::as_str), Some("v"));
        assert_eq!(
            matched(&segments("/api/a/b/c/d/e/f")).unwrap_err().reason,
            ViewRequestOutcome::UnknownOperation
        );
    }

    fn reason(path: &str, query: &[(&str, &str)]) -> Result<String, ViewRequestOutcome> {
        let catalog = catalog();
        let operations = Operations::of(&catalog, &operations::Limits::default());
        let query: Vec<(String, String)> = query
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect();
        admit(&catalog, &operations, path, &query)
            .map(|admitted| admitted.operation_id)
            .map_err(|refusal| refusal.reason)
    }

    /// R1, R3, R14.3 against kn-dev spec p8/06 R6: a system collection the agent may read is in
    /// the read tools' enums, never in a view's catalog or the relay's record reads, and alone it
    /// lists no view tool.
    #[test]
    fn agent_readable_system_collections_stay_out_of_views() {
        let definitions = [
            definition("orders", false, orders_schema()),
            definition(
                "collections",
                true,
                json!({"properties": {"name": {"type": "string"}}}),
            ),
        ];
        let granted = permissions(&[("orders", true), ("collections", true)]);
        let catalog = Catalog::of(&definitions, &granted, 500);
        assert!(
            catalog.enum_of(LIST_RECORDS).contains(&"collections"),
            "the read tools name it (p8/06 R6)"
        );
        assert!(listed(&catalog));
        let system = view(
            json!([table("u")]),
            json!({"u": query("collections", &["name"])}),
            json!({}),
        );
        assert_eq!(
            codes(&check(&catalog, &system)),
            ["VIEW_SOURCE_UNRESOLVED /sources/u/collection"]
        );
        let operations = Operations::of(&catalog, &operations::Limits::default());
        for path in [
            "/api/collections",
            "/api/collections/abc",
            "/api/collection-definitions/collections",
        ] {
            let refused = admit(&catalog, &operations, path, &[]).unwrap_err();
            assert_eq!(refused.reason, ViewRequestOutcome::NotInCatalog, "{path}");
        }
        let alone = Catalog::of(
            &definitions[1..],
            &permissions(&[("collections", true)]),
            500,
        );
        assert!(!alone.enum_of(LIST_RECORDS).is_empty());
        assert!(!listed(&alone), "only system collections: no view tool");
    }

    /// R14.1: dot segments, encoded slashes, empty segments, fragments and module paths are
    /// `path`; each segment is decoded exactly once.
    #[test]
    fn canonical_paths() {
        use ViewRequestOutcome::Path;
        for path in [
            "/api/orders/../users",
            "/api/orders/%2e%2e/users",
            "/api/orders/a%2Fb",
            "/api/orders/a%5cb",
            "/api/orders//x",
            "/api/orders/",
            "/api/orders#x",
            "/api/orders?page[size]=1",
            "/api/modules/kn-mcp",
            "/api/orders/%zz",
        ] {
            assert_eq!(canonical(path).unwrap_err().reason, Path, "{path}");
        }
        assert_eq!(segments("/api/orders/a%20b%25c"), ["orders", "a b%c"]);
    }

    /// R14.3: only the closed list of claimed operations is relayed, each within its tool's
    /// bound; every other claimed operation is `not-in-catalog`.
    #[test]
    fn only_the_closed_claimed_list_is_relayed() {
        use ViewRequestOutcome::NotInCatalog;
        assert_eq!(
            reason(
                "/api/orders",
                &[
                    ("page[size]", "20"),
                    ("filter[status][eq]", "open"),
                    ("fields[orders]", "name"),
                    ("sort", "-amount")
                ]
            )
            .unwrap(),
            "listRecords"
        );
        assert_eq!(
            reason("/api/orders/abc", &[("include", "createdBy")]).unwrap(),
            "getRecord"
        );
        assert_eq!(
            reason("/api/collection-definitions/orders", &[]).unwrap(),
            "getCollectionDefinition"
        );
        assert_eq!(
            reason(
                "/api/_search",
                &[("filter[text]", "acme"), ("page[size]", "10")]
            )
            .unwrap(),
            "search"
        );
        // A system collection's list and definition.
        assert_eq!(reason("/api/flow-runs-x", &[]), Err(NotInCatalog));
        assert_eq!(
            reason("/api/collection-definitions/flow-runs", &[]),
            Err(NotInCatalog)
        );
        // listCollectionDefinitions answers system definitions in full: never relayed.
        assert_eq!(
            reason("/api/collection-definitions", &[]),
            Err(NotInCatalog)
        );
        // search outside its two parameters.
        assert_eq!(
            reason(
                "/api/_search",
                &[("filter[text]", "a"), ("filter[collection]", "orders")]
            ),
            Err(NotInCatalog)
        );
        assert_eq!(
            reason(
                "/api/_search",
                &[("filter[text]", "a"), ("page[size]", "500")]
            ),
            Err(NotInCatalog)
        );
        // A query member the list does not take.
        assert_eq!(reason("/api/orders", &[("meta", "x")]), Err(NotInCatalog));
        // listFlowRuns is claimed by list_flow_runs, which the relay cannot bound.
        assert_eq!(reason("/api/flow-runs", &[]), Err(NotInCatalog));
        // The module actions are claimed by the module-action tools.
        assert_eq!(reason("/api/module-actions", &[]), Err(NotInCatalog));
    }

    /// R14.3: an operation tool's `{collection}` enum and its declared query names apply.
    #[test]
    fn operation_tool_collection_enum_applies() {
        use ViewRequestOutcome::NotInCatalog;
        assert_eq!(
            reason("/api/orders/_aggregate", &[]).unwrap(),
            "aggregateRecords"
        );
        assert_eq!(
            reason("/api/orders/_history", &[]).unwrap(),
            "listCollectionVersions"
        );
        assert_eq!(reason("/api/flow-runs/_history", &[]), Err(NotInCatalog));
        assert_eq!(
            reason("/api/orders/_aggregate", &[("nope", "1")]),
            Err(NotInCatalog)
        );
        // A switched-off toolset.
        let catalog = catalog();
        let operations = Operations::of(
            &catalog,
            &operations::Limits {
                toolsets: Vec::new(),
                max_operation_tools: 100,
            },
        );
        assert_eq!(
            admit(&catalog, &operations, "/api/orders/_aggregate", &[])
                .unwrap_err()
                .reason,
            NotInCatalog
        );
    }

    /// R14.4: the matched operation's file, the concrete path and the `{collection}` value each
    /// put a read in a security area.
    #[test]
    fn security_area_checks_the_file_the_concrete_path_and_collection() {
        use ViewRequestOutcome::SecurityArea;
        // By collection: `users` is identity administration, whatever the catalog says.
        assert_eq!(reason("/api/users", &[]), Err(SecurityArea));
        // By path.
        assert_eq!(reason("/api/credentials", &[]), Err(SecurityArea));
        // By file.
        assert_eq!(reason("/api/tenant-modules", &[]), Err(SecurityArea));
        let op = synthetic("x", "/api/{collection}", "f", Some("read"));
        let params: BTreeMap<String, String> =
            [("collection".to_owned(), "profiles".to_owned())].into();
        assert_eq!(
            tier_and_area(&op, &["profiles".to_owned()], &params)
                .unwrap_err()
                .reason,
            SecurityArea
        );
    }

    /// R14: the checks run 1, 2, 4, 3; the first that fails names the reason.
    #[test]
    fn checks_run_in_order_and_the_first_names_the_reason() {
        use ViewRequestOutcome::{NotInCatalog, Path, SecurityArea, UnknownOperation};
        assert_eq!(reason("/api/users/../x", &[]), Err(Path));
        assert_eq!(reason("/api/a/b/c/d/e/f", &[]), Err(UnknownOperation));
        // `users` is readable in the catalog but in a security area: check 4 before check 3.
        assert_eq!(reason("/api/users/abc", &[]), Err(SecurityArea));
        assert_eq!(reason("/api/ui/manifest", &[]), Err(NotInCatalog));
    }

    /// R14.4: a write or plan tier and a security-area operation are refused.
    #[test]
    fn write_plan_and_security_area_are_refused() {
        let none = BTreeMap::new();
        let seg = ["x".to_owned()];
        let write = synthetic("w", "/api/x", "f", Some("write"));
        let plan = synthetic("p", "/api/x", "f", Some("plan"));
        let area = synthetic("a", "/api/x", "openapi/identity/admin.yaml", Some("read"));
        assert_eq!(
            tier_and_area(&write, &seg, &none).unwrap_err().reason,
            ViewRequestOutcome::WriteTier
        );
        assert_eq!(
            tier_and_area(&plan, &seg, &none).unwrap_err().reason,
            ViewRequestOutcome::PlanTier
        );
        assert_eq!(
            tier_and_area(&area, &seg, &none).unwrap_err().reason,
            ViewRequestOutcome::SecurityArea
        );
        assert!(tier_and_area(&synthetic("r", "/api/x", "f", Some("read")), &seg, &none).is_ok());
    }

    /// R15, R16a: the relay reads only the definitions and the permissions, then sends the one
    /// `GET` with the decoded segments, and answers `{status, headers, body}`; a refusal is a
    /// `403 VIEW_REQUEST_REFUSED` with its reason and sends nothing.
    #[tokio::test]
    async fn relay_reads_only_definitions_and_permissions() {
        let mut answers = platform();
        answers.push(Ok(json!({"data": []})));
        let fake = Fake::new(answers);
        let response = answer(
            &rpc(VIEW_REQUEST, json!({"method": "GET", "path": "/api/orders/a%20b", "query": [["fields[orders]", "name"]]})),
            &fake,
            &settings(),
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let result = &response["result"];
        assert_eq!(result["isError"], json!(false), "{response}");
        assert_eq!(
            result["structuredContent"],
            json!({"status": 200, "headers": {}, "body": {"data": []}})
        );
        {
            let requests = fake.requests.lock().unwrap();
            let paths: Vec<String> = requests
                .iter()
                .map(|call| call.segments.join("/"))
                .collect();
            assert_eq!(
                paths,
                ["collection-definitions", "me/permissions", "orders/a b"]
            );
            assert_eq!(
                requests[2].query,
                [("fields[orders]".to_owned(), "name".to_owned())]
            );
        }
        let schema: Value = serde_json::from_str(RESULT_SCHEMA).unwrap();
        let relay_result = schema["$defs"]["relayResult"].clone();
        assert!(problems(&relay_result, &result["structuredContent"]).is_empty());

        let fake = Fake::new(platform());
        let refused = answer(
            &rpc(VIEW_REQUEST, json!({"method": "GET", "path": "/api/users"})),
            &fake,
            &settings(),
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let structured = &refused["result"]["structuredContent"];
        assert_eq!(structured["status"], 403, "{refused}");
        assert_eq!(structured["errors"][0]["code"], VIEW_REQUEST_REFUSED);
        assert_eq!(structured["errors"][0]["meta"]["reason"], "security-area");
        assert_eq!(fake.requests.lock().unwrap().len(), 2);

        let fake = Fake::new(platform());
        let post = answer(
            &rpc(
                VIEW_REQUEST,
                json!({"method": "POST", "path": "/api/orders"}),
            ),
            &fake,
            &settings(),
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let error = &post["result"]["structuredContent"]["errors"][0];
        assert_eq!(error["code"], VIEW_REQUEST_REFUSED);
        assert_eq!(error["meta"]["reason"], "write-tier");
        assert_eq!(fake.requests.lock().unwrap().len(), 2, "nothing is sent");
    }

    /// R15: a platform 4xx is a successful tool result carrying that status.
    #[tokio::test]
    async fn a_platform_404_is_an_answer() {
        let mut answers = platform();
        answers.push(Err(ApiError::Api {
            status: StatusCode::NOT_FOUND,
            errors: vec![json!({"status": "404", "code": "NOT_FOUND"})],
        }));
        let fake = Fake::new(answers);
        let response = answer(
            &rpc(
                VIEW_REQUEST,
                json!({"method": "GET", "path": "/api/orders/x"}),
            ),
            &fake,
            &settings(),
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        assert_eq!(response["result"]["isError"], json!(false));
        assert_eq!(response["result"]["structuredContent"]["status"], 404);
    }

    /// A platform keyed by path: each request's segments joined with `/` pick their answer;
    /// every request is recorded with its query.
    /// One recorded request: its path and query.
    type Sent = (String, Vec<(String, String)>);

    struct Routed {
        answers: Vec<(&'static str, Result<Value, ApiError>)>,
        requests: std::sync::Mutex<Vec<Sent>>,
    }

    impl Routed {
        fn new(extra: Vec<(&'static str, Result<Value, ApiError>)>) -> Self {
            let mut answers = extra;
            answers.push((
                "collection-definitions",
                Ok(json!({"data": [definition("orders", false, orders_schema())]})),
            ));
            answers.push((
                "me/permissions",
                Ok(json!({"data": {"attributes": permissions(&[("orders", true)])}})),
            ));
            Self {
                answers,
                requests: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn paths(&self) -> Vec<String> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .map(|(p, _)| p.clone())
                .collect()
        }
    }

    impl Api for Routed {
        fn send<'a>(
            &'a self,
            call: ApiCall,
        ) -> futures::future::BoxFuture<'a, Result<Value, ApiError>> {
            let path = call.segments.join("/");
            self.requests
                .lock()
                .unwrap()
                .push((path.clone(), call.query.clone()));
            let answer = self
                .answers
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, a)| a.clone())
                .unwrap_or(Ok(json!({"data": []})));
            Box::pin(async move { answer })
        }
    }

    fn offered() -> Value {
        json!({"data": [
            {"type": "agent-views", "id": "tenant.pipeline", "attributes": {"displayName": "Pipeline", "description": "Deals by stage", "params": []}},
            {"type": "agent-views", "id": "tenant.account", "attributes": {"displayName": "Account", "description": null, "params": ["id"]}}
        ], "links": {"self": "/acme/api/agent-views", "next": null}})
    }

    fn agent_view(definition: Value, params: Value, routes: Value) -> Value {
        json!({"data": {"type": "agent-views", "id": "tenant.pipeline", "attributes": {
            "contractVersion": 1, "displayName": "Pipeline", "description": null, "area": "app",
            "viewVersion": 3, "contentHash": "0".repeat(64), "definition": definition,
            "params": params, "routes": routes}}})
    }

    fn list_rpc() -> Rpc {
        Rpc {
            id: json!(1),
            method: "tools/list".to_owned(),
            params: json!({}),
            version: crate::transport::LATEST,
        }
    }

    /// Kn-dev spec p8/10 R9: `tools/list` reads the offered views once, with the setting's page
    /// size, and puts the names in `view`'s enum and the description; no other tool reads the
    /// list, and `show_view {view}` reads only that view.
    #[tokio::test]
    async fn list_read_only_for_tools_list_and_show_view() {
        let platform = Routed::new(vec![("agent-views", Ok(offered()))]);
        let listed = answer(
            &list_rpc(),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let tools = listed["result"]["tools"].as_array().unwrap();
        let show = tools.iter().find(|t| t["name"] == SHOW_VIEW).unwrap();
        assert_eq!(
            show["inputSchema"]["properties"]["view"]["enum"],
            json!(["tenant.pipeline", "tenant.account"])
        );
        let description = show["description"].as_str().unwrap();
        assert!(
            description.contains("- tenant.pipeline: Pipeline — Deals by stage"),
            "{description}"
        );
        assert!(
            description.contains("- tenant.account: Account"),
            "{description}"
        );
        assert!(!description.contains("More views exist"), "{description}");
        assert!(tools.iter().any(|t| t["name"] == SHOW_RECORD));
        let reads: Vec<Sent> = platform
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == "agent-views")
            .cloned()
            .collect();
        assert_eq!(
            reads,
            [(
                "agent-views".to_owned(),
                vec![("page[size]".to_owned(), "50".to_owned())]
            )]
        );

        let platform = Routed::new(vec![("agent-views", Ok(offered()))]);
        answer(
            &rpc("list_records", json!({"collection": "orders"})),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        assert!(
            !platform
                .paths()
                .iter()
                .any(|p| p.starts_with("agent-views")),
            "{:?}",
            platform.paths()
        );

        let definition = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({}),
        );
        let platform = Routed::new(vec![(
            "agent-views/tenant.pipeline",
            Ok(agent_view(definition, json!([]), json!([]))),
        )]);
        let response = answer(
            &rpc(SHOW_VIEW, json!({"view": "tenant.pipeline"})),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        assert_eq!(response["result"]["isError"], json!(false), "{response}");
        let views: Vec<String> = platform
            .paths()
            .into_iter()
            .filter(|p| p.starts_with("agent-views"))
            .collect();
        assert_eq!(views, ["agent-views/tenant.pipeline"]);

        // 0 turns the input off; more than the cap makes it free-form and says so; a failed
        // read leaves `view` out and keeps tools/list.
        let off = Settings {
            max_listed_views: 0,
            ..settings()
        };
        let platform = Routed::new(vec![("agent-views", Ok(offered()))]);
        let listed = answer(
            &list_rpc(),
            &platform,
            &off,
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let show = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == SHOW_VIEW)
            .unwrap()
            .clone();
        assert!(show["inputSchema"]["properties"].get("view").is_none());
        assert!(!platform.paths().iter().any(|p| p == "agent-views"));
        let mut more = offered();
        more["links"]["next"] = json!("/acme/api/agent-views?page[after]=tenant.account");
        let platform = Routed::new(vec![("agent-views", Ok(more))]);
        let listed = answer(
            &list_rpc(),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let show = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == SHOW_VIEW)
            .unwrap()
            .clone();
        assert!(
            show["inputSchema"]["properties"]["view"]
                .get("enum")
                .is_none()
        );
        assert!(show["inputSchema"]["properties"]["view"]["pattern"].is_string());
        assert!(
            show["description"]
                .as_str()
                .unwrap()
                .contains("More views exist; ask the person for the view's name.")
        );
        let failed = Routed::new(vec![("agent-views", Err(ApiError::Unavailable))]);
        let listed = answer(
            &list_rpc(),
            &failed,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let show = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == SHOW_VIEW)
            .unwrap()
            .clone();
        assert!(
            show["inputSchema"]["properties"].get("view").is_none(),
            "{listed}"
        );
    }

    /// Kn-dev spec p8/10 R11: an admin-written page admits `navigate` to a listed route and
    /// `submitForm` and `invoke` (inert); a route it does not list, a module-route source, an
    /// excluded block and `rowActions` are still refused.
    #[test]
    fn saved_check_admits_navigate_and_inert_actions_only() {
        let catalog = catalog();
        let routes: BTreeSet<String> = ["core.app.record".to_owned()].into();
        let actions = json!({
            "open": {"kind": "navigate", "routeId": "core.app.record", "params": {"collection": "orders", "id": "x"}},
            "save": {"kind": "submitForm", "nodeId": "t"},
            "run": {"kind": "invoke", "adapter": "flow", "operation": "approve", "input": {}}
        });
        let ok = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            actions.clone(),
        );
        let saved = codes(&check_saved(&catalog, &ok, routes.clone()));
        assert!(
            saved
                .iter()
                .all(|c| !c.contains("/actions/open")
                    && !c.starts_with("VIEW_ACTION_INVALID /actions")),
            "{saved:?}"
        );
        let written = codes(&check(&catalog, &ok));
        assert!(
            written.contains(&"VIEW_ACTION_INVALID /actions/open/kind".to_owned()),
            "{written:?}"
        );
        let elsewhere = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({"go": {"kind": "navigate", "routeId": "core.app.records", "params": {}}}),
        );
        assert!(
            codes(&check_saved(&catalog, &elsewhere, routes.clone()))
                .contains(&"VIEW_ACTION_UNRESOLVED /actions/go/routeId".to_owned())
        );
        let module = view(
            json!([]),
            json!({"m": {"kind": "module-route", "module": "x", "route": "y"}}),
            json!({}),
        );
        assert!(
            codes(&check_saved(&catalog, &module, routes.clone()))
                .contains(&"VIEW_SOURCE_INVALID /sources/m/kind".to_owned())
        );
        let mut rows = table("open");
        rows["props"]["rowActions"] = json!([]);
        let row_actions = view(
            json!([rows]),
            json!({"open": query("orders", &["name"])}),
            json!({}),
        );
        assert!(
            codes(&check_saved(&catalog, &row_actions, routes.clone()))
                .contains(&"VIEW_ACTION_INVALID /nodes/0/props/rowActions".to_owned())
        );
        let form = view(
            json!([{"kind": "component", "id": "f", "type": "kn.record-form", "componentVersion": "1.0.0", "props": {}, "slots": {}, "events": {}}]),
            json!({}),
            json!({}),
        );
        assert!(
            !check_saved(&catalog, &form, routes).is_empty(),
            "an excluded block"
        );
    }

    /// Kn-dev spec p8/17 R20: a draft's check is the saved check, plus `$route.id` and a model's
    /// record list refused its row actions; `max-view-bytes` is `show_record`'s (R19).
    #[test]
    fn draft_check_is_saved_check_plus_size_and_route_id() {
        let catalog = catalog();
        let routes: BTreeSet<String> = ["core.app.record".to_owned()].into();
        let actions = json!({
            "open": {"kind": "navigate", "routeId": "core.app.record", "params": {"collection": "orders", "id": {"$route": "id"}}},
            "run": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch",
                "input": {"flow": "quote", "collection": "orders", "id": {"$route": "id"}}}
        });
        let ok = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            actions.clone(),
        );
        assert_eq!(
            codes(&check_draft(&catalog, &ok, routes.clone())),
            codes(&check_saved(&catalog, &ok, routes.clone()))
        );
        let unbound = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({}),
        );
        let found = check_draft(&catalog, &unbound, routes.clone());
        assert_eq!(found[0].code, "INVALID_ARGUMENT");
        assert_eq!(found[0].pointer, "");
        assert_eq!(found[0].message, "a record page binds $route.id");
        assert!(check_saved(&catalog, &unbound, routes.clone()).is_empty());
        let elsewhere = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({"go": {"kind": "navigate", "routeId": "core.app.nowhere", "params": {"id": {"$route": "id"}}}}),
        );
        assert!(
            codes(&check_draft(&catalog, &elsewhere, routes.clone()))
                .contains(&"VIEW_ACTION_UNRESOLVED /actions/go/routeId".to_owned())
        );
        let list = json!({"kind": "component", "id": "lines", "type": "kn.record-list", "componentVersion": "1.0.0",
            "props": {"collection": "orders", "rowActions": ["edit"], "fixedFilters": {"id": {"$route": "id"}}},
            "slots": {}, "events": {}});
        let lists = view(json!([list]), json!({}), json!({}));
        let pointer = "VIEW_ACTION_INVALID /nodes/0/props/rowActions".to_owned();
        assert!(codes(&check_draft(&catalog, &lists, routes.clone())).contains(&pointer));
        assert!(codes(&check(&catalog, &lists)).contains(&pointer));
        assert!(!codes(&check_saved(&catalog, &lists, routes)).contains(&pointer));
    }

    /// Kn-dev spec p8/10 R10, R11: `show_view {view}` answers contract version 2 with `origin`
    /// `saved`, the row's `displayName` and the routes; both arguments or a missing bound param
    /// is INVALID_ARGUMENT, a 404 is VIEW_NOT_FOUND, a refused block is VIEW_NOT_SHOWABLE.
    #[tokio::test]
    async fn show_view_by_name() {
        let definition = view(
            json!([table("open")]),
            json!({"open": query("orders", &["name"])}),
            json!({}),
        );
        let routes = json!([{"name": "core.app.record", "path": "/app/o/:collection/:id"}]);
        let platform = Routed::new(vec![(
            "agent-views/tenant.pipeline",
            Ok(agent_view(
                definition.clone(),
                json!(["id"]),
                routes.clone(),
            )),
        )]);
        let call = |arguments: Value| rpc(SHOW_VIEW, arguments);
        let response = answer(
            &call(json!({"view": "tenant.pipeline", "params": {"id": "a"}})),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let structured = &response["result"]["structuredContent"];
        assert_eq!(structured["origin"], "saved", "{response}");
        assert_eq!(structured["view"], "tenant.pipeline");
        assert_eq!(structured["title"], "Pipeline");
        assert_eq!(structured["routes"], routes);
        assert_eq!(structured["params"], json!({"id": "a"}));
        let schema: Value = serde_json::from_str(RESULT_SCHEMA).unwrap();
        assert!(problems(&schema, structured).is_empty());
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("Your saved view tenant.pipeline, as you see it in Kelta"),
            "{text}"
        );

        for arguments in [
            json!({"view": "tenant.pipeline"}),
            json!({"view": "tenant.pipeline", "params": {"id": "a", "other": "b"}}),
            json!({"view": "tenant.pipeline", "definition": definition}),
            json!({}),
        ] {
            let response = answer(
                &call(arguments.clone()),
                &platform,
                &settings(),
                "1.10.0",
                &Metrics::global(),
                None,
                &Host::default(),
            )
            .await;
            assert_eq!(
                response["result"]["structuredContent"]["errors"][0]["code"], "INVALID_ARGUMENT",
                "{arguments} {response}"
            );
        }
        let missing = Routed::new(vec![(
            "agent-views/tenant.gone",
            Err(ApiError::Api {
                status: StatusCode::NOT_FOUND,
                errors: vec![json!({"code": "VIEW_NOT_FOUND"})],
            }),
        )]);
        let response = answer(
            &call(json!({"view": "tenant.gone"})),
            &missing,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        assert_eq!(
            response["result"]["structuredContent"]["errors"][0]["code"], VIEW_NOT_FOUND,
            "{response}"
        );
        let system = view(
            json!([table("u")]),
            json!({"u": query("users", &["email"])}),
            json!({}),
        );
        let refused = Routed::new(vec![(
            "agent-views/tenant.pipeline",
            Ok(agent_view(system, json!([]), json!([]))),
        )]);
        let response = answer(
            &call(json!({"view": "tenant.pipeline"})),
            &refused,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let structured = &response["result"]["structuredContent"];
        assert_eq!(structured["code"], VIEW_NOT_SHOWABLE, "{response}");
        assert_eq!(
            structured["errors"][0]["source"]["pointer"],
            "/definition/sources/u/collection"
        );
    }

    /// Kn-dev spec p8/10 R12: `show_record` answers `origin` `record` with `{collection, id}` and
    /// reads no record; a collection outside the enum is INVALID_ARGUMENT before any read.
    #[tokio::test]
    async fn show_record_reads_no_record() {
        let page = json!({"data": {"type": "agent-record-pages", "id": "orders", "attributes": {
            "page": "default", "view": null, "params": ["id"],
            "definition": {"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{
                "kind": "component", "id": "page", "type": "kn.page", "componentVersion": "1.1.0", "props": {},
                "slots": {"children": [{"kind": "component", "id": "record", "type": "kn.record-detail",
                    "componentVersion": "1.5.0", "props": {"collection": "orders", "id": {"$route": "id"}}, "slots": {}, "events": {}}]},
                "events": {}}]},
            "routes": [{"name": "core.app.record", "path": "/app/o/:collection/:id"}]}}});
        let platform = Routed::new(vec![("agent-record-pages/orders", Ok(page))]);
        let response = answer(
            &rpc(SHOW_RECORD, json!({"collection": "orders", "id": "r1"})),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let structured = &response["result"]["structuredContent"];
        assert_eq!(response["result"]["isError"], json!(false), "{response}");
        assert_eq!(structured["origin"], "record");
        assert_eq!(
            structured["params"],
            json!({"collection": "orders", "id": "r1"})
        );
        assert!(
            !platform.paths().iter().any(|p| p.starts_with("orders")),
            "{:?}",
            platform.paths()
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("If the record does not exist or you cannot read it, the page says so")
        );
        let platform = Routed::new(vec![]);
        let response = answer(
            &rpc(SHOW_RECORD, json!({"collection": "users", "id": "r1"})),
            &platform,
            &settings(),
            "1.10.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        assert_eq!(
            response["result"]["structuredContent"]["errors"][0]["code"], "INVALID_ARGUMENT",
            "{response}"
        );
        assert!(
            !platform
                .paths()
                .iter()
                .any(|p| p.starts_with("agent-record-pages"))
        );
    }

    /// Kn-dev spec p8/17 K5, R22: a draft's View relays only what any View relays: neither the
    /// record page nor the component catalog is a relayable read.
    #[tokio::test]
    async fn agent_record_page_stays_not_relayable() {
        for path in [
            "/api/agent-record-pages/orders",
            "/api/admin/config/types/components/items",
        ] {
            let platform = Routed::new(vec![]);
            let response = answer(
                &rpc(VIEW_REQUEST, json!({"method": "GET", "path": path})),
                &platform,
                &settings(),
                "1.12.0",
                &Metrics::global(),
                None,
                &Host::default(),
            )
            .await;
            let structured = &response["result"]["structuredContent"];
            assert_eq!(
                structured["errors"][0]["code"], VIEW_REQUEST_REFUSED,
                "{path}: {response}"
            );
            assert!(
                platform.paths().is_empty()
                    || !platform
                        .paths()
                        .iter()
                        .any(|p| p.contains("agent-record-pages") || p.contains("components")),
                "{path}"
            );
        }
    }

    /// Kn-dev spec p8/17 K7: `describe_view_components` reads the tenant catalog as the caller on
    /// every call, and keeps nothing between calls.
    #[tokio::test]
    async fn describe_view_components_reads_as_the_caller() {
        let catalog = crate::catalog::tests::writer_catalog();
        let row = json!({"data": [{"type": "config-items", "id": "kn.page-header", "attributes": {
            "content": {"key": "kn.page-header", "version": "1.1.0", "displayName": "Page header",
                "description": "A title.", "propsSchema": {"type": "object", "properties": {}}}}}]});
        let platform = Fake::new(vec![Ok(row.clone()), Ok(row)]);
        for _ in 0..2 {
            let result =
                crate::components::call(&catalog, &platform, &json!({}), 65536, &Metrics::global())
                    .await;
            assert!(!result.is_error, "{:?}", result.structured);
            assert_eq!(result.structured["catalog"], "tenant");
            assert_eq!(result.structured["components"][0]["key"], "kn.page-header");
        }
        let requests = platform.requests.lock().unwrap();
        assert_eq!(requests.len(), 2, "one read per call, nothing kept");
        for request in requests.iter() {
            assert_eq!(
                request.segments,
                ["admin", "config", "types", "components", "items"]
            );
        }
    }

    /// Kn-dev spec p8/10 R20: the three agent-view operations are claimed by the hand-written
    /// tools and never relayable, so a View cannot open another page by itself.
    #[tokio::test]
    async fn agent_view_operations_are_not_relayable() {
        for operation in ["listAgentViews", "getAgentView", "getAgentRecordPage"] {
            assert!(operations::claimed(operation), "{operation}");
            assert!(
                RELAY_OPERATIONS
                    .iter()
                    .any(|op| op.operation_id == operation),
                "{operation} is a GET"
            );
        }
        for path in [
            "/api/agent-views",
            "/api/agent-views/tenant.pipeline",
            "/api/agent-record-pages/orders",
        ] {
            let platform = Routed::new(vec![]);
            let response = answer(
                &rpc(VIEW_REQUEST, json!({"method": "GET", "path": path})),
                &platform,
                &settings(),
                "1.10.0",
                &Metrics::global(),
                None,
                &Host::default(),
            )
            .await;
            let structured = &response["result"]["structuredContent"];
            assert_eq!(
                structured["errors"][0]["code"], VIEW_REQUEST_REFUSED,
                "{path}: {response}"
            );
            assert_eq!(
                structured["errors"][0]["meta"]["reason"], "not-in-catalog",
                "{path}"
            );
            assert!(
                !platform.paths().iter().any(|p| p.starts_with("agent-")),
                "{path}"
            );
        }
    }

    // ---------------------------------------------------------------------------------------
    // The definitions a check reads (kn-dev spec p8/37 R3)
    // ---------------------------------------------------------------------------------------

    use crate::fixture::{self, Tenant};
    use crate::parts::{Needs, Source};

    /// The definitions reads of `check` on `definition` as `tenant`'s caller, and its problems.
    async fn staged(
        tenant: &Tenant,
        definition: &Value,
        check: &Check,
    ) -> (Vec<String>, Vec<String>) {
        let metrics = Metrics::global();
        let bounds = crate::catalog::tests::bounds();
        let source = Source::new(tenant, bounds, crate::tree::Reach::ROOT, &metrics);
        let catalog = source.read(Needs::INDEX, None).await.unwrap().catalog;
        tenant.take();
        let found = checked(&catalog, &source, definition, check).await.unwrap();
        let read = tenant
            .take()
            .iter()
            .filter_map(|sent| sent.part())
            .collect();
        (read, codes(&found))
    }

    /// R3: one read of the collections the view names, those the caller may read.
    #[tokio::test]
    async fn a_view_reads_only_the_definitions_it_names() {
        let tenant = Tenant::new(fixture::rows());
        let orders = fixture::table_view("orders", &["title"]);
        let (read, found) = staged(&tenant, &orders, &Check::Agent).await;
        assert_eq!(
            (read, found),
            (vec!["definition:orders".to_owned()], vec![])
        );
        let mut two = orders.clone();
        two["sources"]["more"] = query("customers", &["name"]);
        let (read, found) = staged(&tenant, &two, &Check::Agent).await;
        assert_eq!(read, ["definition:customers,orders"]);
        assert!(found.is_empty(), "{found:?}");
        let none = view(
            json!([{"kind": "text", "id": "x", "value": "Hello"}]),
            json!({}),
            json!({}),
        );
        let (read, found) = staged(&tenant, &none, &Check::Agent).await;
        assert!(read.is_empty() && found.is_empty(), "{read:?} {found:?}");
        // A collection the caller may not read is never asked for by name.
        let hidden = fixture::table_view(fixture::HIDDEN, &["amount"]);
        let (read, found) = staged(&tenant, &hidden, &Check::Agent).await;
        assert!(!read.iter().any(|part| part.contains(fixture::HIDDEN)));
        assert!(!found.is_empty());
    }

    /// R3: a definition that does not check on the collections it names reads their reference
    /// targets once, then every definition.
    #[tokio::test]
    async fn a_related_target_is_read_once_more() {
        let tenant = Tenant::new(fixture::rows());
        let broken = |collection: &str| {
            let mut view = fixture::table_view(collection, &["title"]);
            view["nodes"][0]["props"]["source"] = json!("missing");
            view
        };
        let bad = broken("orders");
        let (read, found) = staged(&tenant, &bad, &Check::Agent).await;
        assert_eq!(
            read,
            ["definition:orders", "definition:customers", "definitions"]
        );
        assert!(!found.is_empty());
        // `customers` references nothing: nothing to read between.
        let bad = broken("customers");
        let (read, _) = staged(&tenant, &bad, &Check::Agent).await;
        assert_eq!(read, ["definition:customers", "definitions"]);
        // The steps end: a check that passes with the targets reads no more.
        let catalog = catalog();
        let mut checking = Checking::default();
        let orders = fixture::table_view("orders", &["title"]);
        let first = checking.next(&catalog, &orders);
        assert_eq!(first, Some(Some(vec!["orders".to_owned()])));
        assert_eq!(checking.next(&catalog, &orders), None, "all is known");
        assert_eq!(checking.next(&catalog, &orders), None);
    }

    /// R3: over the view corpus, each check finds the same problems, in the same order, as on the
    /// whole catalog.
    #[tokio::test]
    async fn a_refusal_equals_the_whole_catalogs() {
        let corpus: Value =
            serde_json::from_str(include_str!("../ui-schemas/view-corpus.v1.json")).unwrap();
        let cases = corpus["cases"].as_array().unwrap();
        let mut names: BTreeSet<String> = cases
            .iter()
            .flat_map(|case| record_collections(&case["definition"]))
            .collect();
        names.extend(["orders".to_owned(), "accounts".to_owned()]);
        let names: Vec<String> = names.into_iter().collect();
        let mut rows = fixture::rows();
        rows.definitions = names
            .iter()
            .enumerate()
            .map(|(n, name)| {
                let mut schema = orders_schema();
                let target = &names[(n + 1) % names.len()];
                schema["properties"]["account"] =
                    json!({"type": "string", "x-kn-ref": {"type": target, "by": "id"}});
                definition(name, false, schema)
            })
            .collect();
        let objects: Vec<(&str, [bool; 4])> = names
            .iter()
            .map(|name| (name.as_str(), [true; 4]))
            .collect();
        rows.permissions = fixture::permissions(&[], &objects);
        let whole = Catalog::of(&rows.definitions, &rows.permissions, 500);
        let tenant = Tenant::new(rows);
        let checks = [
            Check::Agent,
            Check::Saved(BTreeSet::from(["core.app.record".to_owned()])),
            Check::Draft(BTreeSet::new()),
        ];
        let mut passed = 0;
        for case in cases {
            for check in &checks {
                let definition = &case["definition"];
                let (_, found) = staged(&tenant, definition, check).await;
                let expected = codes(&check.run(&whole, definition));
                assert_eq!(found, expected, "{} {check:?}", case["name"]);
                passed += usize::from(expected.is_empty());
            }
        }
        assert!(passed > 0, "some of the corpus checks");
        assert!(passed < cases.len() * checks.len(), "and some does not");
    }

    /// Kn-dev spec p8/41 K6: what the View itself reads is bounded by `max-result-bytes` alone.
    #[tokio::test]
    async fn relays_keep_max_result_bytes() {
        let settings = settings();
        assert!(settings.max_model_result_bytes < settings.max_result_bytes);
        for tool in [VIEW_REQUEST, crate::open::VIEW_OPEN, SHOW_VIEW, SHOW_RECORD] {
            assert_eq!(
                settings.result_bytes(tool),
                settings.max_result_bytes,
                "{tool}"
            );
        }
        let mut answers = platform();
        let long = "x".repeat(settings.max_model_result_bytes * 2);
        answers.push(Ok(
            json!({"data": [{"type": "orders", "id": "a", "attributes": {"name": long}}]}),
        ));
        let fake = Fake::new(answers);
        let response = answer(
            &rpc(
                VIEW_REQUEST,
                json!({"method": "GET", "path": "/api/orders"}),
            ),
            &fake,
            &settings,
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let result = &response["result"];
        assert_ne!(
            result["isError"], true,
            "{}",
            result["structuredContent"]["errors"]
        );
        assert_eq!(result["structuredContent"]["status"], 200);
    }

    /// One preview's and one run's document, as the shared core writes them.
    fn preview_body() -> Value {
        json!({"data": {"type": "report-previews", "attributes": {
            "definition": {"schemaVersion": 1, "title": "Won"}, "timeZone": "UTC",
            "parameters": {"stage": "won"}, "datasets": ["deals"]}}})
    }

    fn run_body() -> Value {
        json!({"data": {"type": "report-runs", "attributes": {"timeZone": "UTC", "mode": "live"},
            "relationships": {"report": {"data": {"type": "reports", "id": "r-1"}}}}})
    }

    fn post(path: &str, body: &Value) -> Value {
        json!({"method": "POST", "path": path, "body": body})
    }

    /// `tool` called by a caller of `fixture::rows`: its result, and what else was sent.
    async fn called(
        tenant: &crate::fixture::Tenant,
        tool: &str,
        arguments: Value,
    ) -> (Value, Vec<String>) {
        let response = answer(
            &rpc(tool, arguments),
            tenant,
            &settings(),
            "1.7.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        (response["result"].clone(), tenant.take_parts().1)
    }

    fn reporter() -> crate::fixture::Tenant {
        crate::fixture::Tenant::new(crate::fixture::rows())
    }

    fn refused_for(result: &Value) -> &Value {
        &result["structuredContent"]["errors"][0]["meta"]["reason"]
    }

    /// Kn-dev spec p11/03 R8: the relay sends a report's preview and its run, by the exact path and
    /// with their document, for whoever has the tool; every other `POST` is refused and not sent.
    #[tokio::test]
    async fn two_computations_and_no_other_post() {
        let tenant = reporter();
        for (path, body) in [
            ("/api/report-previews", preview_body()),
            ("/api/report-runs", run_body()),
        ] {
            tenant.change(|rows| {
                rows.answers.insert(
                    path.trim_start_matches("/api/").to_owned(),
                    Ok(json!({"data": {"type": "x", "attributes": {"status": "ok"}}})),
                );
            });
            let arguments = post(path, &body);
            let response = answer(
                &rpc(VIEW_REQUEST, arguments),
                &tenant,
                &settings(),
                "1.7.0",
                &Metrics::global(),
                None,
                &Host::default(),
            )
            .await;
            let result = &response["result"];
            assert_eq!(result["isError"], false, "{result}");
            assert_eq!(
                result["structuredContent"]["body"]["data"]["attributes"]["status"],
                "ok"
            );
            let sent = tenant.take();
            let sent: Vec<_> = sent.iter().filter(|sent| sent.part().is_none()).collect();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].call.method, Method::POST);
            assert_eq!(format!("/api/{}", sent[0].path()), path);
            assert_eq!(sent[0].call.body.as_ref(), Some(&body));
        }
        for path in [
            "/api/report-drills",
            "/api/report-drivers",
            "/api/report-checks",
            "/api/report-registrations",
            "/api/reports",
            "/api/orders",
            "/api/report-runs/",
            "/api/report%2Druns",
            "/api/report-runs/r-1",
        ] {
            let (result, sent) = called(&tenant, VIEW_REQUEST, post(path, &run_body())).await;
            assert_eq!(result["structuredContent"]["status"], 403, "{path}");
            assert_eq!(refused_for(&result), "write-tier", "{path}");
            assert!(sent.is_empty(), "{path}: {sent:?}");
        }
        // A query, a `GET` of the same path, and a `GET` with a body.
        let mut with_query = post("/api/report-runs", &run_body());
        with_query["query"] = json!([["include", "report"]]);
        let (result, sent) = called(&tenant, VIEW_REQUEST, with_query).await;
        assert_eq!(refused_for(&result), "path");
        assert!(sent.is_empty());
        for arguments in [
            json!({"method": "GET", "path": "/api/report-previews"}),
            json!({"method": "GET", "path": "/api/orders", "body": run_body()}),
        ] {
            let (result, sent) = called(&tenant, VIEW_REQUEST, arguments).await;
            assert_eq!(result["isError"], true, "{result}");
            assert!(sent.is_empty(), "{sent:?}");
        }
        // Without `CREATE_REPORTS` there is no `preview_report`, so no relayed preview; a saved
        // report still runs.
        tenant.change(|rows| {
            rows.permissions["systemPermissions"]["CREATE_REPORTS"] = json!(false);
        });
        let (result, sent) = called(
            &tenant,
            VIEW_REQUEST,
            post("/api/report-previews", &preview_body()),
        )
        .await;
        assert_eq!(refused_for(&result), "not-in-catalog");
        assert!(sent.is_empty());
        let (result, sent) =
            called(&tenant, VIEW_REQUEST, post("/api/report-runs", &run_body())).await;
        assert_eq!(result["isError"], false);
        assert_eq!(sent, ["POST report-runs"]);
    }

    /// Kn-dev spec p11/03 R8, R30: a View runs live and asks for no summary, whatever its document
    /// says, and names nothing R8 does not.
    #[tokio::test]
    async fn background_and_summary_are_refused() {
        let tenant = reporter();
        let changed = |mut body: Value, pointer: &str, name: &str, value: Value| {
            body.pointer_mut(pointer).unwrap()[name] = value;
            body
        };
        let attributes = "/data/attributes";
        let related = "/data/relationships";
        for (path, body) in [
            (
                "/api/report-runs",
                changed(run_body(), attributes, "mode", json!("background")),
            ),
            (
                "/api/report-runs",
                changed(run_body(), attributes, "mode", Value::Null),
            ),
            (
                "/api/report-runs",
                changed(run_body(), attributes, "summary", json!(true)),
            ),
            (
                "/api/report-runs",
                changed(run_body(), attributes, "summary", json!(false)),
            ),
            (
                "/api/report-runs",
                changed(run_body(), attributes, "definition", json!({})),
            ),
            (
                "/api/report-runs",
                changed(run_body(), related, "owner", json!({})),
            ),
            (
                "/api/report-runs",
                changed(run_body(), "/data", "id", json!("x")),
            ),
            (
                "/api/report-runs",
                changed(run_body(), "", "included", json!([])),
            ),
            ("/api/report-runs", preview_body()),
            ("/api/report-previews", run_body()),
            (
                "/api/report-previews",
                changed(preview_body(), attributes, "summary", json!(true)),
            ),
            ("/api/report-previews", json!([])),
        ] {
            let (result, sent) = called(&tenant, VIEW_REQUEST, post(path, &body)).await;
            assert_eq!(result["isError"], true, "{body}");
            assert!(sent.is_empty(), "{body}: {sent:?}");
        }
        let (result, sent) = called(
            &tenant,
            VIEW_REQUEST,
            json!({"method": "POST", "path": "/api/report-runs"}),
        )
        .await;
        assert_eq!(refused_for(&result), "body");
        assert!(sent.is_empty());
    }

    /// Kn-dev spec p11/03 R8: the document's cap is the longest definition any tenant may allow and
    /// 16 KiB; a report over `max-result-bytes` says where to open it.
    #[tokio::test]
    async fn body_cap() {
        let settings_file: Value = serde_json::from_str(include_str!(
            "../../../../kn-core/metadata/system/platform/setting-definitions.json"
        ))
        .unwrap();
        let most = settings_file["records"]
            .as_array()
            .or(settings_file.as_array())
            .unwrap()
            .iter()
            .find_map(|row| {
                let row = row.get("attributes").unwrap_or(row);
                (row["key"] == "reports.max-definition-bytes")
                    .then(|| row["schema"]["maximum"].as_u64().unwrap())
            })
            .unwrap();
        assert_eq!(MAX_COMPUTE_BYTES as u64, most + 16 * 1024);

        let tenant = reporter();
        let mut body = preview_body();
        let around = body.to_string().len();
        for (length, admitted) in [
            (MAX_COMPUTE_BYTES - around - 12, true),
            (MAX_COMPUTE_BYTES, false),
        ] {
            body["data"]["attributes"]["definition"]["pad"] = json!("x".repeat(length));
            let (result, sent) =
                called(&tenant, VIEW_REQUEST, post("/api/report-previews", &body)).await;
            assert_eq!(result["isError"] == false, admitted);
            assert_eq!(sent.len(), usize::from(admitted));
        }

        tenant.change(|rows| {
            rows.answers.insert(
                "report-runs".to_owned(),
                Ok(json!({"data": {"attributes": {"text": "x".repeat(2_000_000)}}})),
            );
        });
        let (result, _) =
            called(&tenant, VIEW_REQUEST, post("/api/report-runs", &run_body())).await;
        assert_eq!(result["isError"], true);
        assert!(
            result["structuredContent"]
                .to_string()
                .contains(REPORT_TOO_LARGE),
            "{result}"
        );
    }

    /// Kn-dev spec p11/03 R8: this relay, the shared core's read-only session, the view app's host
    /// and core's `COMPUTE_ONLY` name the same two computations.
    #[test]
    fn computations_agree() {
        let own: BTreeSet<&str> = COMPUTATIONS.iter().map(|(_, path)| *path).collect();
        for (operation_id, path) in COMPUTATIONS {
            let op = operations::GENERATED
                .iter()
                .find(|op| op.operation_id == operation_id)
                .unwrap();
            assert_eq!(op.path, path);
            assert_eq!(op.tier, operations::Tier::Read);
            assert_eq!(op.method, Method::POST);
        }
        // The string literals of the list named `after` in each source.
        fn named<'a>(source: &'a str, after: &str) -> BTreeSet<&'a str> {
            let rest = source
                .split_once(after)
                .unwrap_or_else(|| panic!("no {after}"))
                .1;
            rest.split_once(']')
                .unwrap()
                .0
                .split(['"', '\''])
                .filter(|part| part.starts_with("/api/"))
                .collect()
        }
        let core = named(
            include_str!("../../../../kn-core/crates/core-authz/src/delegated.rs"),
            "pub const COMPUTE_ONLY: &[&str] = &[",
        );
        assert!(own.is_subset(&core), "{core:?}");
        let app = named(
            include_str!("../../../../kn-sdk-web/packages/mcp-view/src/host.ts"),
            "COMPUTATIONS: readonly string[] = [",
        );
        assert_eq!(app, own);
        let session = named(
            include_str!("../../../../kn-ui-core/crates/kn-ui-core/src/read_only.rs"),
            "const COMPUTATIONS: [&str; 2] = [",
        );
        assert_eq!(session, own);
    }

    /// Kn-dev spec p11/03 R6: the result has the page, the title and the address, says it holds no
    /// figures and which tools do; a definition that does not check answers its problems.
    #[tokio::test]
    async fn show_report_has_no_figures() {
        use crate::reports::SHOW_REPORT;
        let tenant = reporter();
        let id = "rpt_0000000000000000000001";
        let (result, sent) = called(&tenant, SHOW_REPORT, json!({"report": id})).await;
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(sent, [format!("GET reports/{id}")], "nothing is run");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Won deals\n"), "{text}");
        assert!(text.contains("no figures: run_report"), "{text}");
        assert!(
            text.contains(&format!("https://kelta.example/acme/app/reports/{id}")),
            "{text}"
        );

        let definition = json!({"schemaVersion": 1, "title": "Draft", "datasets": []});
        let checked = |attributes: Value| {
            tenant.change(|rows| {
                rows.answers.insert(
                    "report-checks".to_owned(),
                    Ok(json!({"data": {"type": "report-checks", "attributes": attributes}})),
                );
            });
        };
        let mut page = crate::fixture::report_page("Draft");
        page["summary"] = json!(true);
        checked(json!({"valid": true, "problems": [], "page": page}));
        let (result, sent) = called(&tenant, SHOW_REPORT, json!({"definition": definition})).await;
        assert_eq!(sent, ["POST report-checks"]);
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("no figures: preview_report"), "{text}");
        assert!(text.contains("not saved"), "{text}");
        assert!(!text.contains("/app/reports/"), "{text}");
        assert!(
            result["structuredContent"]["report"]["page"]
                .get("summary")
                .is_none(),
            "R30: a View offers no summary"
        );

        checked(json!({"valid": false, "problems": [
            {"pointer": "/datasets", "code": "reportDatasetsMissing", "severity": "error",
                "detail": "A report needs a dataset.", "hint": "Add one."},
            {"pointer": "", "code": "note", "severity": "notice", "detail": "Fine."}]}));
        let (result, _) = called(&tenant, SHOW_REPORT, json!({"definition": definition})).await;
        assert_eq!(result["isError"], true);
        let errors = result["structuredContent"]["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0]["code"], "reportDatasetsMissing");
        assert_eq!(errors[0]["source"]["pointer"], "/definition/datasets");
        assert_eq!(errors[0]["meta"]["hint"], "Add one.");

        // A name its user cannot use is a warning to a reader, and a failure here (R6).
        checked(json!({"valid": true, "page": page, "problems": [
            {"pointer": "/datasets/0/rows/0", "code": "REPORT_FIELD_UNAVAILABLE", "severity": "warning",
                "detail": "There is no such field."}]}));
        let (result, _) = called(&tenant, SHOW_REPORT, json!({"definition": definition})).await;
        assert_eq!(result["isError"], true);
        assert_eq!(
            result["structuredContent"]["errors"][0]["code"],
            "REPORT_FIELD_UNAVAILABLE"
        );

        for arguments in [
            json!({}),
            json!({"report": id, "definition": definition}),
            json!({"report": "../users"}),
            json!({"report": id, "summary": true}),
        ] {
            let (result, sent) = called(&tenant, SHOW_REPORT, arguments.clone()).await;
            assert_eq!(result["isError"], true, "{arguments}");
            assert!(sent.is_empty(), "{arguments}");
        }
    }

    /// Kn-dev spec p11/03 R7: both results are `view-result.v1` of contract version 4, `report` in
    /// place of `definition`; a view's stays version 3.
    #[tokio::test]
    async fn contract_four() {
        use crate::reports::SHOW_REPORT;
        let schema: Value = serde_json::from_str(RESULT_SCHEMA).unwrap();
        let tenant = reporter();
        tenant.change(|rows| {
            rows.answers.insert(
                "report-checks".to_owned(),
                Ok(
                    json!({"data": {"attributes": {"valid": true, "problems": [],
                    "page": crate::fixture::report_page("Draft")}}}),
                ),
            );
        });
        let id = "rpt_0000000000000000000001";
        for (arguments, origin, routes) in [
            (
                json!({"report": id, "parameters": {"stage": "won"}}),
                "report",
                json!([{"name": "core.app.report", "path": "/app/reports/:id"}]),
            ),
            (
                json!({"definition": {"schemaVersion": 1}}),
                "report-draft",
                json!([]),
            ),
        ] {
            let (result, _) = called(&tenant, SHOW_REPORT, arguments.clone()).await;
            let shown = &result["structuredContent"];
            assert!(problems(&schema, shown).is_empty(), "{shown}");
            assert_eq!(shown["contractVersion"], REPORT_CONTRACT_VERSION);
            assert_eq!(shown["origin"], origin);
            assert_eq!(shown["routes"], routes);
            assert_eq!(shown["readOnly"], true);
            assert!(shown.get("definition").is_none() && shown.get("params").is_none());
            let report = &shown["report"];
            assert_eq!(
                report["id"],
                arguments.get("report").cloned().unwrap_or(Value::Null)
            );
            assert_eq!(
                report["definition"],
                arguments.get("definition").cloned().unwrap_or(Value::Null)
            );
            assert_eq!(
                report["parameters"],
                arguments.get("parameters").cloned().unwrap_or(json!({}))
            );
        }
        let (view, _) = called(
            &tenant,
            SHOW_VIEW,
            json!({"definition": crate::fixture::table_view("orders", &["title"])}),
        )
        .await;
        assert_eq!(view["structuredContent"]["contractVersion"], 3);
        assert!(problems(&schema, &view["structuredContent"]).is_empty());
        // The report's blocks are its page's alone: a written view may not name them.
        assert!(!block_keys().contains("kn.report-page") && !block_keys().contains("kn.pivot"));
    }

    /// Kn-dev spec p8/41 R13: the saved views' lines take at most 2,000 bytes, in core's order; the
    /// enum still names them all.
    #[test]
    fn saved_views_take_2000_bytes() {
        let views = |count: usize, description: &str| SavedViews {
            views: (0..count)
                .map(|i| SavedView {
                    name: format!("team-overview-{i:02}"),
                    display_name: format!("Team overview {i:02}"),
                    description: Some(description.to_owned()),
                })
                .collect(),
            more: false,
        };
        let many = views(50, &"What the team works on. ".repeat(20));
        let lines = saved_lines(Some(&many));
        assert!(lines.len() <= MAX_SAVED_LINES_BYTES, "{}", lines.len());
        assert!(
            lines.contains("- team-overview-00: Team overview 00"),
            "{lines}"
        );
        assert!(lines.contains("- team-overview-01"), "{lines}");
        assert!(!lines.contains("- team-overview-49"), "{lines}");
        assert!(
            lines.ends_with("view names more, without a line here."),
            "{lines}"
        );
        let listed = show_view_tool(&catalog(), Some(&many)).whole();
        let names = &listed["inputSchema"]["properties"]["view"]["enum"];
        assert_eq!(names.as_array().unwrap().len(), 50);
        let few = saved_lines(Some(&views(3, "Short.")));
        assert_eq!(few.matches("\n- ").count(), 3);
        assert!(!few.contains("names more"), "{few}");
        assert_eq!(saved_lines(None), "");
    }
}
