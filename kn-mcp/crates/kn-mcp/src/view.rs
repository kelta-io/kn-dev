//! The view app (kn-dev spec p8/08, MCP Apps): the view tool `show_view`, the app-only relay tool
//! `view_request` and the UI resource `ui://kn-mcp/view`.
//!
//! `show_view` checks an agent's `view.v1` definition with `core-views`' checker against the view
//! app's own catalog (kn-protocol `ui/mcp-view/catalog.json`) and the caller's non-system readable
//! collections, refuses what a View cannot do (writes, routes, module routes), and answers the
//! checked definition with the caller's permissions: never record data (R1–R5). The View reads its
//! own data, each read one `view_request` call, which kn-mcp admits only when a tool of the
//! caller's own catalog already serves that read (R13–R17): the relay adds a way to call the
//! tools, not a power. Nothing is kept between requests (K2).

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use core_formula::ValueType;
use core_views::{
    Area, Catalog as ViewCatalogTrait, CollectionField, Descriptor, Input, Metric, ModuleRoute,
    Severity,
};
use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, DESCRIBE_COLLECTION, GET_RECORD, LIST_RECORDS};
use crate::metrics::{Metrics, ToolOutcome, ViewRequestOutcome};
use crate::operations::{self, GateCollection, Operations};
use crate::platform::{Api, ApiCall};
use crate::schema_deref;
use crate::tools::{ToolResult, escape, invalid, platform_error, problems, sized, too_large};
use crate::transport::Workspace;

/// The view tool (R1).
pub const SHOW_VIEW: &str = "show_view";
/// The view app's relay tool (R13).
pub const VIEW_REQUEST: &str = "view_request";
/// The two view tools, in listing order (C5: hand-written meta tools, listed after the record
/// tools).
pub const VIEW_TOOL_NAMES: [&str; 2] = [SHOW_VIEW, VIEW_REQUEST];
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

/// `view.v1` dereferenced once per process (R2): no `$ref`, a recursive node list opened to `{}`.
pub static DEFINITION_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    let Some(root) = VIEW_DOCUMENTS.first().map(|(_, doc)| doc) else {
        return Value::Null;
    };
    let mut top = root.clone();
    if let Some(members) = top.as_object_mut() {
        members.remove("$defs");
    }
    schema_deref::inline(
        &top,
        VIEW_FILE,
        &schema_deref::Files(&*VIEW_DOCUMENTS),
        schema_deref::Options {
            open_cycles: true,
            drop_identifiers: true,
        },
    )
    .unwrap_or(Value::Null)
});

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
    !catalog.enum_of(LIST_RECORDS).is_empty()
}

/// `tools/list`'s view tools for this caller: both or neither.
pub fn tools(catalog: &Catalog) -> Vec<Value> {
    if !listed(catalog) {
        return Vec::new();
    }
    vec![show_view_tool(), view_request_tool()]
}

/// `show_view`'s input schema (R2).
pub fn show_view_input() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["definition"],
        "properties": {
            "definition": DEFINITION_SCHEMA.clone(),
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": 120,
                "description": "The View's title (default: Kelta view)."
            },
            "params": {
                "type": "object",
                "additionalProperties": {"type": "string"},
                "description": "The $route values the definition binds."
            }
        }
    })
}

fn block_keys() -> String {
    COMPONENTS.keys().cloned().collect::<Vec<_>>().join(", ")
}

fn show_view_tool() -> Value {
    json!({
        "name": SHOW_VIEW,
        "title": "Show a view",
        "description": format!(
            "Shows the person a Kelta view: a view.v1 definition (state, sources, actions, nodes) drawn in their client, which loads its data as them. Use it for a series, a breakdown, a list longer than about ten rows or a KPI, instead of a wall of text. Views only read: no navigate, submitForm or invoke action, no module-route source, no data-table rowActions. The blocks it draws: {}. Read kn://docs/view-app first; a definition that does not check is VIEW_INVALID with one error per problem at its pointer.",
            block_keys()
        ),
        "inputSchema": show_view_input(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": VIEW_URI}},
    })
}

fn view_request_tool() -> Value {
    json!({
        "name": VIEW_REQUEST,
        "title": "View request",
        "description": "Used by the Kelta view app only. One GET of a read a tool of yours already serves, as you. Call the named tools instead.",
        "inputSchema": RELAY_INPUT.clone(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": VIEW_URI, "visibility": ["app"]}},
    })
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

/// The catalog `core-views` checks a definition against (R3): the view app's blocks, the caller's
/// non-system readable collections with their fields and types, and nothing else (no routes,
/// adapters, flows or module routes).
pub struct ViewCatalog {
    collections: BTreeMap<String, Fields>,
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
        for name in catalog.enum_of(LIST_RECORDS) {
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
                    list.push(CollectionField {
                        name: field.clone(),
                        must_supply: required.contains(&field.as_str())
                            && property.get("default").is_none()
                            && property.get("readOnly").and_then(Value::as_bool) != Some(true),
                        references: collection.relationship_type(field).map(str::to_owned),
                    });
                    types.insert(field.clone(), value_type(property));
                }
            }
            if !types.contains_key("id") {
                list.push(CollectionField {
                    name: "id".to_owned(),
                    must_supply: false,
                    references: None,
                });
                types.insert("id".to_owned(), ValueType::Text);
            }
            collections.insert(name.to_owned(), Fields { list, types });
        }
        Self { collections }
    }
}

impl ViewCatalogTrait for ViewCatalog {
    fn component(&self, key: &str) -> Option<&Descriptor> {
        COMPONENTS.get(key)
    }
    fn route(&self, _name: &str) -> bool {
        false
    }
    fn adapter(&self, _adapter: &str, _operation: &str) -> bool {
        false
    }
    fn flow(&self, _name: &str) -> bool {
        false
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
/// `invoke` action, a `kn.data-table` with `rowActions`, at their pointers.
pub fn read_only_problems(definition: &Value) -> Vec<Problem> {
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
        walk_nodes(nodes, "/nodes", &mut found);
    }
    found
}

fn walk_nodes(nodes: &Value, at: &str, found: &mut Vec<Problem>) {
    let Some(list) = nodes.as_array() else {
        return;
    };
    for (index, node) in list.iter().enumerate() {
        let here = child(at, &index.to_string());
        if node.get("type").and_then(Value::as_str) == Some("kn.data-table")
            && node.pointer("/props/rowActions").is_some()
        {
            found.push(Problem {
                code: VIEW_ACTION_INVALID.to_owned(),
                pointer: child(&child(&here, "props"), "rowActions"),
                message: "Views only read: a data table has no row actions here".to_owned(),
            });
        }
        if let Some(slots) = node.get("slots").and_then(Value::as_object) {
            for (slot, children) in slots {
                walk_nodes(children, &child(&child(&here, "slots"), slot), found);
            }
        }
    }
}

/// Every error of `definition` for this caller (R3): the checker's, then R3's own.
pub fn check(catalog: &Catalog, definition: &Value) -> Vec<Problem> {
    let view_catalog = ViewCatalog::of(catalog);
    let renderers = ["web".to_owned()];
    let report = core_views::validate(&Input {
        definition,
        published: true,
        area: Area::App,
        catalog: &view_catalog,
        limits: core_views::Limits::default(),
        required_renderers: &renderers,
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
    for problem in read_only_problems(definition) {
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
        structured: json!({"status": 422, "code": VIEW_INVALID, "errors": errors}),
        outcome: ToolOutcome::ToolError,
        text: None,
    }
}

/// What a result over `max-result-bytes` asks for (R4).
const VIEW_HINT: &str = "Show a smaller definition.";

/// `show_view` (R2–R5): no platform request beyond the catalog read the call already made.
pub fn show(
    catalog: &Catalog,
    arguments: &Value,
    max_view_bytes: usize,
    max_result_bytes: usize,
    workspace: &Workspace,
) -> ToolResult {
    let Some(members) = arguments.as_object() else {
        return invalid("", "The arguments are an object");
    };
    if let Some(unknown) = members
        .keys()
        .find(|k| !["definition", "title", "params"].contains(&k.as_str()))
    {
        return invalid(
            &child("", unknown),
            format!("{unknown} is not an argument of show_view: definition, title, params"),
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
            format!("The definition is over {max_view_bytes} bytes (max-view-bytes)"),
        );
    }
    let found = check(catalog, definition);
    if !found.is_empty() {
        return invalid_view(&found);
    }
    let structured = json!({
        "kind": "kn-view",
        "contractVersion": 1,
        "title": title,
        "definition": definition,
        "params": params,
        "workspace": {"origin": workspace.origin, "slug": workspace.slug},
        "permissions": catalog.permissions(),
    });
    let link = if workspace.origin.is_empty() || workspace.slug.is_empty() {
        String::new()
    } else {
        format!(
            "\nThe workspace: {}/{}/app",
            workspace.origin, workspace.slug
        )
    };
    let text = format!(
        "{title}\n\nThis view loads its data in the person's client, as them; this result holds no record data.{link}\nTo keep it as a page, call plan_config with a ui-views item whose definition is this one."
    );
    let size = serde_json::to_vec(&structured).map_or(usize::MAX, |bytes| bytes.len()) + text.len();
    if size > max_result_bytes {
        return too_large(max_result_bytes, VIEW_HINT);
    }
    let mut result = ToolResult::ok(structured);
    result.text = Some(text);
    result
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
}

fn refuse(reason: ViewRequestOutcome, detail: &'static str) -> Refusal {
    Refusal { reason, detail }
}

/// An admitted request: the operation and the decoded segments after `api/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admitted {
    /// The operation's `operationId`.
    pub operation_id: String,
    /// The decoded segments after `api/`, which `request_answer` encodes once each.
    pub segments: Vec<String>,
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
/// `{collection}`.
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
    let refused = || {
        refuse(
            ViewRequestOutcome::NotInCatalog,
            "No tool of yours serves this read",
        )
    };
    let in_enum = |tool: &str, value: Option<&String>| {
        value.is_some_and(|value| catalog.enum_of(tool).contains(&value.as_str()))
    };
    let ok = match op.operation_id.as_str() {
        "listRecords" => {
            in_enum(LIST_RECORDS, params.get("collection"))
                && query.iter().all(|(name, _)| record_list_query(name))
        }
        "getRecord" => {
            in_enum(GET_RECORD, params.get("collection"))
                && query.iter().all(|(name, _)| record_get_query(name))
        }
        "getCollectionDefinition" => {
            in_enum(DESCRIBE_COLLECTION, params.get("name")) && query.is_empty()
        }
        // Always listed (spec p5/16), within its tool's two parameters.
        "search" => search_query(query),
        claimed if operations::claimed(claimed) => false,
        operation_id => match operations.listed_operation(operation_id) {
            None => false,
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
                collection_ok && query.iter().all(|(name, _)| tool.admits_query(name))
            }
        },
    };
    if ok { Ok(()) } else { Err(refused()) }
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
    })
}

const RELAY_HINT: &str = "Ask for a smaller page.";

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
    if let Some((pointer, detail)) = problems(&RELAY_INPUT, arguments).into_iter().next() {
        return invalid(&pointer, detail);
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
    let admitted = match admit(catalog, operations, path, &query) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            metrics.view_request(refusal.reason);
            let mut extra = Map::new();
            extra.insert("meta".into(), json!({"reason": refusal.reason.label()}));
            return ToolResult::local(
                StatusCode::FORBIDDEN,
                VIEW_REQUEST_REFUSED,
                refusal.detail.to_owned(),
                extra,
            );
        }
    };
    metrics.view_request(ViewRequestOutcome::Sent);
    let segments: Vec<&str> = admitted.segments.iter().map(String::as_str).collect();
    let call = ApiCall::new(Method::GET, &segments, query, None);
    let sent = api.answer(call);
    let answered = match deadline {
        Some(deadline) => {
            let end = deadline.checked_sub(DEADLINE_MARGIN).unwrap_or(deadline);
            match tokio::time::timeout_at(end, sent).await {
                Ok(answered) => answered,
                Err(_) => Err(crate::platform::ApiError::Timeout),
            }
        }
        None => sent.await,
    };
    let answer = match answered {
        Ok(answer) => answer,
        Err(error) => return platform_error(error, max_bytes, RELAY_HINT),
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
    sized(
        ToolResult::ok(json!({
            "status": answer.status.as_u16(),
            "headers": headers,
            "body": answer.body.unwrap_or(Value::Null),
        })),
        max_bytes,
        RELAY_HINT,
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::catalog::tests::definition;
    use crate::tools::tests::Fake;
    use crate::transport::{Rpc, Settings, answer};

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

    /// R2: `show_view`'s `definition` is kn-protocol's `view.v1`, dereferenced once: no `$ref`,
    /// the root's members, and the other two arguments.
    #[test]
    fn input_schema_is_view_v1_dereferenced() {
        let input = show_view_input();
        assert!(!schema_deref::has_ref(&input), "a $ref is left");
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
        assert_eq!(input["additionalProperties"], json!(false));
        assert_eq!(input["required"], json!(["definition"]));
        let tool = show_view_tool();
        assert_eq!(tool["_meta"], json!({"ui": {"resourceUri": VIEW_URI}}));
        assert_eq!(
            tool["annotations"],
            json!({"readOnlyHint": true, "openWorldHint": false})
        );
        let relay = view_request_tool();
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
            json!({"const": "GET", "description": "Views only read (R14.4)."})
        );
    }

    /// R1, R13: both tools for a reader of a user collection, neither for a caller who reads
    /// only system collections.
    #[test]
    fn listed_only_for_a_reader_of_a_user_collection() {
        let names: Vec<String> = tools(&catalog())
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, VIEW_TOOL_NAMES);
        let system_only = Catalog::of(
            &[definition("users", true, json!({}))],
            &permissions(&[("users", true)]),
            500,
        );
        assert!(tools(&system_only).is_empty());
    }

    /// R3: the checker runs as publishing would, against the view app's own catalog and the
    /// caller's non-system collections, and R3's own refusals are added at their pointers.
    #[test]
    fn checks_published_against_the_embedded_catalog() {
        let catalog = catalog();
        assert!(COMPONENTS.contains_key("kn.data-table"));
        // The catalog is the view app's: an excluded block is unknown.
        for excluded in [
            "kn.record-form",
            "kn.map",
            "kn.html-document",
            "kn.record-detail",
        ] {
            assert!(!COMPONENTS.contains_key(excluded), "{excluded}");
        }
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

    fn settings() -> Settings {
        Settings {
            workspace: Workspace {
                origin: "https://kelta.example".to_owned(),
                slug: "acme".to_owned(),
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

    fn platform() -> Vec<Result<Value, crate::platform::ApiError>> {
        vec![
            Ok(json!({"data": [definition("orders", false, orders_schema())]})),
            Ok(json!({"data": {"attributes": permissions(&[("orders", true)])}})),
        ]
    }

    /// R4, R5: `show_view` answers the checked definition, the workspace and the permissions,
    /// with no record data and no platform request beyond the catalog read.
    #[tokio::test]
    async fn show_view_makes_no_platform_request_beyond_the_catalog() {
        let fake = Fake::new(platform());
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
        )
        .await;
        let result = &response["result"];
        assert_eq!(result["isError"], json!(false), "{response}");
        let structured = &result["structuredContent"];
        assert_eq!(structured["kind"], "kn-view");
        assert_eq!(structured["contractVersion"], 1);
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
        let paths: Vec<String> = fake
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|call| call.segments.join("/"))
            .collect();
        // The catalog read every tools/call makes (spec p5/16: definitions, permissions, /api/me)
        // and nothing else: no record is read.
        assert!(paths.iter().all(|p| !p.starts_with("orders")), "{paths:?}");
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
        )
        .await;
        assert_eq!(
            post["result"]["structuredContent"]["errors"][0]["code"],
            "INVALID_ARGUMENT"
        );
    }

    /// R15: a platform 4xx is a successful tool result carrying that status.
    #[tokio::test]
    async fn a_platform_404_is_an_answer() {
        let mut answers = platform();
        answers.push(Err(crate::platform::ApiError::Api {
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
        )
        .await;
        assert_eq!(response["result"]["isError"], json!(false));
        assert_eq!(response["result"]["structuredContent"]["status"], 404);
    }
}
