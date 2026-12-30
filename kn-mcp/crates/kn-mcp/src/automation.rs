//! The automation, approval, search and module-action tools' catalog (kn-dev spec p5/16 C10–C17):
//! built per request beside the record tools' [`Catalog`], from the parts [`crate::parts`] reads
//! for the call (kn-dev spec p8/37 R1, R2): `GET /api/me` (the caller's id), the flows the caller may
//! launch (`GET /api/launchable-flows`, up to `max-flows`, for every caller: kn-dev spec p8/19
//! R21), and, unless `max-action-tools` is `0`, the direct actions the caller may call
//! (`GET /api/module-actions`, up to that bound).

use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, UPDATE_RECORD};
use crate::describe::Definition;
use crate::platform::{Api, ApiCall, ApiError};

/// `describe_flow`.
pub const DESCRIBE_FLOW: &str = "describe_flow";
/// `run_flow`.
pub const RUN_FLOW: &str = "run_flow";
/// `get_flow_run`.
pub const GET_FLOW_RUN: &str = "get_flow_run";
/// `list_flow_runs`.
pub const LIST_FLOW_RUNS: &str = "list_flow_runs";
/// `submit_for_approval`.
pub const SUBMIT_FOR_APPROVAL: &str = "submit_for_approval";
/// `list_approvals`.
pub const LIST_APPROVALS: &str = "list_approvals";
/// `search`.
pub const SEARCH: &str = "search";

/// The built-in tools of this slice, in the order `tools/list` answers them (after the record
/// tools, before the module-action tools).
pub const AUTOMATION_TOOL_NAMES: [&str; 7] = [
    DESCRIBE_FLOW,
    RUN_FLOW,
    GET_FLOW_RUN,
    LIST_FLOW_RUNS,
    SUBMIT_FOR_APPROVAL,
    LIST_APPROVALS,
    SEARCH,
];

/// The flow tools.
pub const FLOW_TOOL_NAMES: [&str; 4] = [DESCRIBE_FLOW, RUN_FLOW, GET_FLOW_RUN, LIST_FLOW_RUNS];
/// The launch tools: listed when the caller may launch a flow (kn-dev spec p8/19 R21).
pub const LAUNCH_TOOL_NAMES: [&str; 2] = [DESCRIBE_FLOW, RUN_FLOW];
/// The run tools: listed only with `MANAGE_WORKFLOWS` (C10, p8/19 R21).
pub const RUN_TOOL_NAMES: [&str; 2] = [GET_FLOW_RUN, LIST_FLOW_RUNS];

/// The metric label of every module-action tool (C19): no action key becomes a label.
pub const MODULE_ACTION: &str = "module_action";

/// The system permission of the flow tools (spec p3/03 C15).
pub const MANAGE_WORKFLOWS: &str = "MANAGE_WORKFLOWS";

/// The statuses of a flow run (spec p3/03 C5).
pub const RUN_STATUSES: [&str; 6] = [
    "QUEUED",
    "RUNNING",
    "WAITING",
    "SUCCEEDED",
    "FAILED",
    "CANCELLED",
];
/// The final statuses of a flow run: `run_flow`'s wait ends at one.
pub const FINAL_RUN_STATUSES: [&str; 3] = ["SUCCEEDED", "FAILED", "CANCELLED"];
/// The statuses of an approval request (spec p3/11).
pub const REQUEST_STATUSES: [&str; 5] =
    ["PENDING", "APPROVED", "REJECTED", "RECALLED", "CANCELLED"];
/// The statuses of an approval assignment (spec p3/11).
pub const ASSIGNMENT_STATUSES: [&str; 4] = ["PENDING", "APPROVED", "REJECTED", "CANCELLED"];

/// The page size of the launchable-flows and module-actions reads (C10).
pub const PAGE_SIZE: usize = 200;
/// The most characters of an action tool's `title` (C17).
pub const MAX_TITLE_CHARS: usize = 200;
/// The most characters of the module's own description in an action tool's `description` (C17).
pub const MAX_DESCRIPTION_CHARS: usize = 2000;
/// The pattern of an `idempotencyKey` (C4, C17).
pub const IDEMPOTENCY_KEY_PATTERN: &str = "^[A-Za-z0-9_.:-]{1,200}$";
/// A wire id, as the record API's ids (kn-dev spec p10/09 R1, R39): three lowercase letters, an
/// underscore and 22 base 62 characters. The prefix is the collection's.
pub const WIRE_ID_PATTERN: &str = "^[a-z]{3}_[0-9A-Za-z]{22}$";

/// The install's bounds of this slice's catalog (module settings, C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `max-flows`.
    pub max_flows: usize,
    /// `max-action-tools`.
    pub max_action_tools: usize,
    /// `max-wait-seconds`.
    pub max_wait_seconds: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_flows: 500,
            max_action_tools: 50,
            max_wait_seconds: 30,
        }
    }
}

/// One flow the caller may launch: a `launchable-flows` resource (kn-dev spec p8/19 R14, R21).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    /// Its resource id: the launch's `flow`.
    pub id: String,
    /// Its name: the enum value.
    pub name: String,
    /// `displayName` (the flow's, else its name).
    pub display_name: String,
    /// `description`, `null` when it has none.
    pub description: Value,
    /// The trigger's `collection`: a member's launch names a record of it (R10).
    pub collection: Option<String>,
    /// The flow's `inputSchema`, when it has one.
    pub input_schema: Option<Value>,
}

impl Flow {
    /// The flow of a `launchable-flows` resource, `None` without an id or a name.
    pub fn of(resource: &Value) -> Option<Self> {
        let id = resource.get("id").and_then(Value::as_str)?.to_owned();
        let attributes = resource.get("attributes")?;
        let name = attributes.get("name").and_then(Value::as_str)?.to_owned();
        Some(Self {
            id,
            display_name: attributes
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .unwrap_or(&name)
                .to_owned(),
            description: attributes
                .get("description")
                .filter(|text| text.is_string())
                .cloned()
                .unwrap_or(Value::Null),
            collection: attributes
                .get("collection")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            input_schema: attributes
                .get("inputSchema")
                .filter(|schema| schema.is_object())
                .cloned(),
            name,
        })
    }
}

/// One direct action the caller may call (C3, C17).
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    /// `<moduleId>.<key>`: the tool's name.
    pub key: String,
    /// The module id.
    pub module: String,
    /// `displayName`.
    pub display_name: String,
    /// `description`.
    pub description: String,
    /// The action's `inputSchema`.
    pub input_schema: Value,
    /// `idempotent`.
    pub idempotent: bool,
}

impl Action {
    /// The actions of `resources` (`module-actions`), the first `max` by key kept.
    pub fn list(resources: &[Value], max: usize) -> Vec<Self> {
        let mut actions: Vec<Self> = resources.iter().filter_map(Self::of).collect();
        actions.sort_by(|a, b| a.key.cmp(&b.key));
        actions.dedup_by(|a, b| a.key == b.key);
        actions.truncate(max);
        actions
    }

    fn of(resource: &Value) -> Option<Self> {
        let key = resource.get("id").and_then(Value::as_str)?.to_owned();
        let attributes = resource.get("attributes")?;
        let text = |name: &str| {
            attributes
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let module = Some(text("module"))
            .filter(|module| !module.is_empty())
            .or_else(|| key.split_once('.').map(|(module, _)| module.to_owned()))?;
        // A key without a `.` would collide with a built-in tool's name: never listed.
        if !is_action_name(&key) {
            return None;
        }
        let input_schema = match attributes.get("inputSchema") {
            Some(schema @ Value::Object(_)) => schema.clone(),
            _ => json!({"type": "object"}),
        };
        Some(Self {
            display_name: Some(text("displayName"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| key.clone()),
            description: text("description"),
            idempotent: attributes
                .get("idempotent")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            input_schema,
            module,
            key,
        })
    }
}

/// Whether `name` is shaped as a module-action tool's (`<moduleId>.<key>`): no built-in tool has a
/// `.` (C17).
pub fn is_action_name(name: &str) -> bool {
    name.split_once('.')
        .is_some_and(|(module, key)| !module.is_empty() && !key.is_empty())
}

/// The first `max` characters of `text`.
fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The flows the caller may launch, by name, at most `max-flows`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flows {
    /// The flows.
    pub list: Vec<Flow>,
    /// The caller may launch more.
    pub truncated: bool,
}

impl Flows {
    /// The flows of `resources` (`launchable-flows`), the first `max` by name kept.
    pub fn of(resources: &[Value], max: usize) -> Self {
        let mut list: Vec<Flow> = resources.iter().filter_map(Flow::of).collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list.dedup_by(|a, b| a.name == b.name);
        let truncated = list.len() > max;
        list.truncate(max);
        Self { list, truncated }
    }
}

/// This slice's part of the caller's catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Automation {
    /// The meet holds `MANAGE_WORKFLOWS`.
    workflows: bool,
    flows: Arc<Flows>,
    /// The caller's user id (`GET /api/me`).
    caller: Option<Arc<str>>,
    /// The user collections the caller may edit (`submit_for_approval`'s enum).
    edit_collections: Vec<String>,
    actions: Arc<Vec<Action>>,
    max_wait_seconds: u64,
}

impl Automation {
    /// The catalog of the parts a call read (kn-dev spec p8/37 R1): the caller's id, the flows
    /// they may launch and the direct actions they may call, beside the record catalog (the meet's
    /// `MANAGE_WORKFLOWS` and the edit collections). A part the call did not need is empty.
    pub fn from_parts(
        catalog: &Catalog,
        caller: Option<Arc<str>>,
        flows: Arc<Flows>,
        actions: Arc<Vec<Action>>,
        limits: Limits,
    ) -> Self {
        Self {
            workflows: catalog.holds_system(MANAGE_WORKFLOWS),
            flows,
            caller,
            edit_collections: catalog
                .enum_of(UPDATE_RECORD)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            actions,
            max_wait_seconds: limits.max_wait_seconds,
        }
    }

    /// The catalog of a caller below the root whose automation reads are refused (kn-dev spec
    /// p9/06 R54): no flow, no action and no run tool.
    pub fn refused(catalog: &Catalog, limits: Limits) -> Self {
        Self {
            workflows: false,
            ..Self::from_parts(catalog, None, Arc::default(), Arc::default(), limits)
        }
    }

    /// The catalog of the platform's answers: `workflows` (the meet holds `MANAGE_WORKFLOWS`),
    /// the `launchable-flows` and `module-actions` resources, bounded by `limits`.
    pub fn of(
        workflows: bool,
        flows: &[Value],
        caller: Option<String>,
        catalog: &Catalog,
        actions: &[Value],
        limits: Limits,
    ) -> Self {
        Self {
            workflows,
            ..Self::from_parts(
                catalog,
                caller.map(Arc::from),
                Arc::new(Flows::of(flows, limits.max_flows)),
                Arc::new(Action::list(actions, limits.max_action_tools)),
                limits,
            )
        }
    }

    /// The caller's user id.
    pub fn caller(&self) -> Option<&str> {
        self.caller.as_deref()
    }

    /// The launchable flow `name`.
    pub fn flow(&self, name: &str) -> Option<&Flow> {
        self.flows.list.iter().find(|flow| flow.name == name)
    }

    /// Whether the meet holds `MANAGE_WORKFLOWS`: the run tools, and a launch answered whole.
    pub fn workflows(&self) -> bool {
        self.workflows
    }

    /// The direct action `key`.
    pub fn action(&self, key: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.key == key)
    }

    /// The install's `max-wait-seconds`.
    pub fn max_wait_seconds(&self) -> u64 {
        self.max_wait_seconds
    }

    /// Every tool with the whole schema it is checked against.
    #[cfg(test)]
    pub(crate) fn tools(&self) -> Vec<Value> {
        self.definitions().map(|d| d.whole()).collect()
    }

    /// `tools/list`'s tools of this slice: the built-in ones this caller may use, then one per
    /// direct action, by key.
    pub fn definitions(&self) -> impl Iterator<Item = Definition> + '_ {
        AUTOMATION_TOOL_NAMES
            .iter()
            .filter_map(|name| self.tool(name))
            .chain(self.actions.iter().map(action_tool))
            .map(Definition::own)
    }

    /// The definition of tool `name` for this caller, `None` when it is not listed.
    pub fn tool(&self, name: &str) -> Option<Value> {
        if let Some(action) = self.action(name) {
            return Some(action_tool(action));
        }
        let (title, description, annotations) = self.describe(name)?;
        let schema = self.input_schema(name)?;
        Some(json!({
            "name": name,
            "title": title,
            "description": description,
            "inputSchema": schema,
            "annotations": annotations,
        }))
    }

    /// The `inputSchema` of tool `name` (JSON Schema 2020-12, `additionalProperties: false`),
    /// `None` when this caller has no such tool.
    pub fn input_schema(&self, name: &str) -> Option<Value> {
        if let Some(action) = self.action(name) {
            return Some(action_schema(action));
        }
        if RUN_TOOL_NAMES.contains(&name) && !self.workflows {
            return None;
        }
        let flows: Vec<&str> = self
            .flows
            .list
            .iter()
            .map(|flow| flow.name.as_str())
            .collect();
        let flow = json!({"type": "string", "enum": flows, "description": "The flow's name."});
        let page = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "number": {"type": "integer", "minimum": 1},
                "size": {"type": "integer", "minimum": 1, "maximum": 200}
            }
        });
        let wire = |description: &str| json!({"type": "string", "pattern": WIRE_ID_PATTERN, "description": description});
        let schema = match name {
            DESCRIBE_FLOW => {
                if flows.is_empty() {
                    return None;
                }
                json!({"properties": {"flow": flow}, "required": ["flow"]})
            }
            RUN_FLOW => {
                if flows.is_empty() {
                    return None;
                }
                let mut schema = json!({
                    "properties": {
                        "flow": flow,
                        "input": {"type": "object", "description": "The flow's input, as its inputSchema (describe_flow) names it; the run reads it at $.input."},
                        "record": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "collection": {"type": "string", "minLength": 1},
                                "id": wire("The record's id.")
                            },
                            "required": ["collection", "id"],
                            "description": "The record the run is about, for a flow whose manual trigger names its collection."
                        },
                        "waitSeconds": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": self.max_wait_seconds,
                            "description": "How long to wait for the run to end before answering; 0 answers the queued run at once."
                        }
                    },
                    "required": ["flow"]
                });
                // Kn-dev spec p8/19 R10, R23: a member's launch of a flow with a collection names a
                // record of it; a `MANAGE_WORKFLOWS` caller's launch is unchanged.
                if !self.workflows {
                    let rules = self.record_rules();
                    if !rules.is_empty() {
                        schema["allOf"] = Value::Array(rules);
                    }
                }
                schema
            }
            GET_FLOW_RUN => json!({
                "properties": {
                    "id": wire("The run's id: frn_ and 22 characters."),
                    "steps": {"type": "boolean", "description": "Also read the run's step log."}
                },
                "required": ["id"]
            }),
            LIST_FLOW_RUNS => {
                let mut properties = Map::new();
                if !flows.is_empty() {
                    properties.insert("flow".into(), flow);
                }
                properties.insert(
                    "status".into(),
                    json!({"type": "string", "enum": RUN_STATUSES}),
                );
                properties.insert(
                    "test".into(),
                    json!({"type": "boolean", "description": "List test runs instead of real ones."}),
                );
                properties.insert("page".into(), page);
                json!({"properties": properties})
            }
            SUBMIT_FOR_APPROVAL => {
                if self.edit_collections.is_empty() {
                    return None;
                }
                json!({
                    "properties": {
                        "collection": {"type": "string", "enum": self.edit_collections, "description": "The record's collection."},
                        "id": wire("The record's id."),
                        "process": wire("The approval process's id; without it the platform picks the collection's matching process."),
                        "comment": {"type": "string", "maxLength": 4000}
                    },
                    "required": ["collection", "id"]
                })
            }
            LIST_APPROVALS => json!({
                "properties": {
                    "assignedToMe": {"type": "boolean", "description": "List the assignments that wait on you (or that you decided) instead of the requests you read."},
                    "status": {"type": "string", "enum": REQUEST_STATUSES},
                    "collection": {"type": "string", "minLength": 1, "description": "With id: only the approvals of that record."},
                    "id": wire("With collection: the record's id."),
                    "page": page
                },
                "dependentRequired": {"collection": ["id"], "id": ["collection"]},
                "if": {"properties": {"assignedToMe": {"const": true}}, "required": ["assignedToMe"]},
                "then": {"properties": {"status": {"enum": ASSIGNMENT_STATUSES}}}
            }),
            SEARCH => json!({
                "properties": {
                    "text": {"type": "string", "minLength": 1, "maxLength": 500, "description": "The words to find; a query under 3 characters finds nothing."},
                    "size": {"type": "integer", "minimum": 1, "maximum": 100, "description": "The most hits (default 20)."}
                },
                "required": ["text"]
            }),
            _ => return None,
        };
        let mut schema = schema;
        schema["type"] = json!("object");
        schema["additionalProperties"] = json!(false);
        Some(schema)
    }

    /// One `if`/`then` per collection: a flow of it needs `record` of that collection.
    fn record_rules(&self) -> Vec<Value> {
        let mut by_collection: std::collections::BTreeMap<&str, Vec<&str>> =
            std::collections::BTreeMap::new();
        for flow in &self.flows.list {
            if let Some(collection) = flow.collection.as_deref() {
                by_collection
                    .entry(collection)
                    .or_default()
                    .push(flow.name.as_str());
            }
        }
        by_collection
            .into_iter()
            .map(|(collection, names)| {
                json!({
                    "if": {"properties": {"flow": {"enum": names}}, "required": ["flow"]},
                    "then": {
                        "properties": {"record": {"properties": {"collection": {"const": collection}}}},
                        "required": ["record"]
                    }
                })
            })
            .collect()
    }

    fn describe(&self, name: &str) -> Option<(&'static str, String, Value)> {
        let read_only =
            json!({"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false});
        let write = json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false});
        let cut_note = if self.flows.truncated {
            " The list of flows is cut: only the first by name are named."
        } else {
            ""
        };
        Some(match name {
            DESCRIBE_FLOW => (
                "Describe a flow",
                format!(
                    "Answers the launch description of a flow you may run: name, label, description, the collection whose record a launch names, and the JSON Schema of its input. Read it before run_flow.{cut_note}"
                ),
                read_only,
            ),
            RUN_FLOW if self.workflows => (
                "Run a flow",
                format!(
                    "Launches a flow as you with its input and answers the run. With waitSeconds it waits for the run to end; a run still QUEUED, RUNNING or WAITING when the wait is over is answered as it is: read it later with get_flow_run. A run that fails is answered with status FAILED and its error.{cut_note}"
                ),
                write,
            ),
            RUN_FLOW => (
                "Run a flow",
                format!(
                    "Launches a flow as you with its input and answers the run's status, never its output or error. A flow with a collection (describe_flow) needs the record the run is about. With waitSeconds it waits for the run to end; a run still QUEUED, RUNNING or WAITING when the wait is over is answered as it is.{cut_note}"
                ),
                write,
            ),
            GET_FLOW_RUN => (
                "Get a flow run",
                "Reads a flow run: its status, output or error; with steps, also its step log.".to_owned(),
                read_only,
            ),
            LIST_FLOW_RUNS => (
                "List flow runs",
                "Lists flow runs, newest first, by flow, status and test runs, in pages.".to_owned(),
                read_only,
            ),
            SUBMIT_FOR_APPROVAL => (
                "Submit for approval",
                "Submits a record for approval as you and answers the request. A record with a pending request cannot be submitted again (APPROVAL_PENDING).".to_owned(),
                write,
            ),
            LIST_APPROVALS => (
                "List approvals",
                "Lists the approval requests you read (submitted or assigned to you), by status or by record, newest first; with assignedToMe, the assignments that wait on you (status PENDING by default).".to_owned(),
                read_only,
            ),
            SEARCH => (
                "Search",
                "Searches the text of every collection you read and answers the hits, each its collection (type), its record id and a label. A query under 3 characters finds nothing. Read a hit with get_record.".to_owned(),
                read_only,
            ),
            _ => return None,
        })
    }
}

/// A module-action tool's definition (C17).
fn action_tool(action: &Action) -> Value {
    let mut description = format!("Module-provided ({}): ", action.module);
    description.push_str(&cut(&action.description, MAX_DESCRIPTION_CHARS));
    if !description.ends_with(' ') {
        description.push(' ');
    }
    description.push_str("Runs with the module's own access; the module may change data.");
    json!({
        "name": action.key,
        "title": cut(&action.display_name, MAX_TITLE_CHARS),
        "description": description,
        "inputSchema": action_schema(action),
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": action.idempotent,
            "openWorldHint": true
        },
    })
}

/// A module-action tool's `inputSchema` (C17): the action's own schema under `parameters`.
fn action_schema(action: &Action) -> Value {
    json!({
        "type": "object",
        "properties": {
            "parameters": action.input_schema,
            "record": {
                "type": "object",
                "properties": {
                    "collection": {"type": "string"},
                    "id": {"type": "string", "pattern": WIRE_ID_PATTERN, "description": "The record's wire id: its collection's prefix, an underscore and 22 characters."}
                },
                "required": ["collection", "id"],
                "additionalProperties": false
            },
            "idempotencyKey": {"type": "string", "pattern": IDEMPOTENCY_KEY_PATTERN}
        },
        "required": ["parameters"],
        "additionalProperties": false
    })
}

/// Kn-dev spec p8/19 R21: `GET /api/launchable-flows?sort=name&page[size]=200`, following
/// `links.next` (`page[after]`, the last id of the page) until there are more than `max` (one
/// more than the bound tells a full list from a cut one) or the last page.
pub(crate) async fn launchable_flows(api: &dyn Api, max: usize) -> Result<Vec<Value>, ApiError> {
    let mut out: Vec<Value> = Vec::new();
    let mut after: Option<String> = None;
    while out.len() <= max {
        let mut pairs = vec![
            ("sort".to_owned(), "name".to_owned()),
            ("page[size]".to_owned(), PAGE_SIZE.to_string()),
        ];
        if let Some(after) = after.take() {
            pairs.push(("page[after]".to_owned(), after));
        }
        let document = api.send(ApiCall::get(&["launchable-flows"], pairs)).await?;
        let Some(Value::Array(page)) = document.get("data") else {
            return Err(ApiError::Answer);
        };
        let more = document
            .pointer("/links/next")
            .is_some_and(Value::is_string);
        after = page
            .last()
            .and_then(|last| last.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        out.extend(page.iter().cloned());
        if !more || after.is_none() {
            break;
        }
    }
    Ok(out)
}

/// Every resource of `segments` with `query`, `page[size]=200`, page by page until there are more
/// than `max` (one more than the bound tells a full list from a cut one) or the last page.
pub(crate) async fn pages(
    api: &dyn Api,
    segments: &[&str],
    query: Vec<(String, String)>,
    max: usize,
) -> Result<Vec<Value>, ApiError> {
    let page_size = PAGE_SIZE;
    let mut out = Vec::new();
    let mut number = 1usize;
    while out.len() <= max {
        let mut pairs = query.clone();
        pairs.push(("page[size]".to_owned(), page_size.to_string()));
        pairs.push(("page[number]".to_owned(), number.to_string()));
        let document = api.send(ApiCall::get(segments, pairs)).await?;
        let page = match document.get("data") {
            Some(Value::Array(page)) => page.clone(),
            _ => return Err(ApiError::Answer),
        };
        let last = page.len() < page_size || document.pointer("/links/next").is_none();
        out.extend(page);
        if last {
            break;
        }
        number += 1;
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use crate::catalog::tests::definition;
    use crate::metrics::Metrics;
    use crate::parts::{Bounds, Needs, Source};
    use crate::tools::tests::Fake;

    pub(crate) fn permissions(system: &[&str], objects: Value) -> Value {
        let system: Map<String, Value> = system
            .iter()
            .map(|p| ((*p).to_owned(), json!(true)))
            .collect();
        json!({"systemPermissions": system, "objectPermissions": objects, "fieldPermissions": {}})
    }

    pub(crate) fn record_catalog(system: &[&str]) -> Catalog {
        Catalog::of(
            &[
                definition("orders", false, json!({})),
                definition("notes", false, json!({})),
            ],
            &permissions(
                system,
                json!({
                    "orders": {"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true},
                    "notes": {"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false}
                }),
            ),
            500,
        )
    }

    /// A `launchable-flows` resource (kn-dev spec p8/19 R14).
    pub(crate) fn flow(id: &str, name: &str) -> Value {
        json!({"type": "launchable-flows", "id": id, "attributes": {"name": name, "displayName": name},
            "links": {"self": format!("/acme/api/launchable-flows/{id}")}})
    }

    /// A launchable flow whose trigger names `collection`.
    pub(crate) fn record_flow(id: &str, name: &str, collection: &str) -> Value {
        let mut flow = flow(id, name);
        flow["attributes"]["collection"] = json!(collection);
        flow
    }

    pub(crate) fn action(key: &str, idempotent: bool) -> Value {
        json!({"type": "module-actions", "id": key, "attributes": {
            "module": key.split('.').next().unwrap(),
            "key": key.split('.').nth(1).unwrap(),
            "displayName": format!("Do {key}"),
            "description": "Does the thing.",
            "inputSchema": {"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["n"], "additionalProperties": false},
            "outputSchema": {"type": "object"},
            "idempotent": idempotent,
            "timeoutMs": 5000,
            "permission": "ACME__DO"
        }})
    }

    pub(crate) fn automation(system: &[&str], actions: &[Value], limits: Limits) -> Automation {
        let catalog = record_catalog(system);
        Automation::of(
            catalog.holds_system(MANAGE_WORKFLOWS),
            &[flow("f-2", "beta"), flow("f-1", "alpha")],
            Some("u-1".to_owned()),
            &catalog,
            actions,
            limits,
        )
    }

    /// The automation catalog `fake`'s caller gets from the parts of `needs`, read after an index
    /// and permissions of `catalog`'s caller.
    async fn read(fake: &Fake, system: &[&str], limits: Limits) -> Automation {
        let bounds = Bounds {
            catalog: crate::catalog::Limits::default(),
            automation: limits,
        };
        let needs = Needs {
            me: true,
            flows: true,
            actions: true,
            ..Needs::INDEX
        };
        fake.answer_at("collection-definitions", Ok(json!({"data": []})));
        fake.answer_at(
            "me/permissions",
            Ok(json!({"data": {"attributes": permissions(system, json!({}))}})),
        );
        let metrics = Metrics::global();
        let source = Source::new(fake, bounds, crate::tree::Reach::ROOT, &metrics);
        let read = source.read(needs, None).await.unwrap().automation;
        fake.requests.lock().unwrap().retain(|call| {
            call.segments[0] != "collection-definitions" && call.segments != ["me", "permissions"]
        });
        // The reads are sent together: in the order of their names here.
        fake.requests.lock().unwrap().sort_by_key(|call| {
            ["me", "launchable-flows", "module-actions"]
                .iter()
                .position(|p| *p == call.segments[0])
        });
        read
    }

    fn names(automation: &Automation) -> Vec<String> {
        automation
            .tools()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Kn-dev spec p8/19 R21 (amends C10): `describe_flow` and `run_flow` follow the caller's
    /// launchable flows, a member's included, with their names as the enum; `get_flow_run` and
    /// `list_flow_runs` need `MANAGE_WORKFLOWS`; the read is every caller's, by name, by cursor.
    #[tokio::test]
    async fn flow_tools_follow_launchable_flows() {
        let admin = automation(&[MANAGE_WORKFLOWS], &[], Limits::default());
        assert_eq!(names(&admin), AUTOMATION_TOOL_NAMES);
        let enum_of =
            admin.tool(RUN_FLOW).unwrap()["inputSchema"]["properties"]["flow"]["enum"].clone();
        assert_eq!(enum_of, json!(["alpha", "beta"]));
        assert_eq!(admin.flow("alpha").unwrap().id, "f-1");

        // A member who may launch: the two launch tools, never the run tools.
        let member = automation(&[], &[], Limits::default());
        let listed = names(&member);
        for tool in LAUNCH_TOOL_NAMES {
            assert!(listed.contains(&tool.to_owned()), "{tool}");
        }
        for tool in RUN_TOOL_NAMES {
            assert!(!listed.contains(&tool.to_owned()), "{tool}");
            assert!(member.input_schema(tool).is_none());
        }
        assert_eq!(
            member.tool(DESCRIBE_FLOW).unwrap()["inputSchema"]["properties"]["flow"]["enum"],
            json!(["alpha", "beta"])
        );
        assert!(listed.contains(&LIST_APPROVALS.to_owned()));
        assert!(listed.contains(&SEARCH.to_owned()));

        // Nothing launchable: no launch tool for anyone; the admin keeps the run tools.
        let catalog = record_catalog(&[]);
        let none = Automation::of(false, &[], None, &catalog, &[], Limits::default());
        for tool in FLOW_TOOL_NAMES {
            assert!(none.tool(tool).is_none(), "{tool}");
        }
        let catalog = record_catalog(&[MANAGE_WORKFLOWS]);
        let admin_none = Automation::of(true, &[], None, &catalog, &[], Limits::default());
        for tool in LAUNCH_TOOL_NAMES {
            assert!(admin_none.tool(tool).is_none(), "{tool}");
        }
        for tool in RUN_TOOL_NAMES {
            assert!(admin_none.tool(tool).is_some(), "{tool}");
        }

        // The read: a member's too, sorted by name, 200 a page, following `links.next` with the
        // last id as `page[after]`, never `/api/flows`.
        let page = |ids: &[(&str, &str)], next: bool| {
            Ok(json!({
                "data": ids.iter().map(|(id, name)| flow(id, name)).collect::<Vec<_>>(),
                "links": {"self": "/acme/api/launchable-flows", "next": if next { json!("/acme/api/launchable-flows?page[after]=x") } else { Value::Null }}
            }))
        };
        let fake = Fake::new(vec![
            Ok(json!({"data": {"type": "users", "id": "u-1"}})),
            page(&[("f-1", "alpha")], true),
            page(&[("f-2", "beta")], false),
            Ok(json!({"data": []})),
        ]);
        let read = read(&fake, &[], Limits::default()).await;
        assert!(!read.workflows());
        assert_eq!(read.flow("beta").unwrap().id, "f-2");
        assert!(read.tool(RUN_FLOW).is_some());
        assert!(read.tool(GET_FLOW_RUN).is_none());
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[1].segments, ["launchable-flows"]);
        assert_eq!(
            sent[1].query,
            [
                ("sort".to_owned(), "name".to_owned()),
                ("page[size]".to_owned(), "200".to_owned())
            ]
        );
        assert_eq!(sent[2].segments, ["launchable-flows"]);
        assert!(
            sent[2]
                .query
                .contains(&("page[after]".to_owned(), "f-1".to_owned()))
        );
        assert_eq!(sent[3].segments, ["module-actions"]);
        assert!(!sent.iter().any(|call| call.segments == ["flows"]));

        // Past `max-flows` the read stops: one more than the bound, then cut.
        let fake = Fake::new(vec![
            Ok(json!({"data": {"type": "users", "id": "u-1"}})),
            page(&[("f-1", "alpha"), ("f-2", "beta")], true),
            Ok(json!({"data": []})),
        ]);
        let cut = super::tests::read(
            &fake,
            &[],
            Limits {
                max_flows: 1,
                ..Limits::default()
            },
        )
        .await;
        assert!(cut.flow("alpha").is_some());
        assert!(cut.flow("beta").is_none());
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 3, "{sent:?}");
    }

    /// Kn-dev spec p8/19 R10, R23: a member's `run_flow` of a flow with a collection requires a
    /// record of it; an admin's schema is unchanged.
    #[test]
    fn member_run_flow_schema_names_the_record() {
        let flows = [record_flow("f-1", "quote", "quotes"), flow("f-2", "ping")];
        let catalog = record_catalog(&[]);
        let member = Automation::of(false, &flows, None, &catalog, &[], Limits::default());
        let schema = member.input_schema(RUN_FLOW).unwrap();
        assert_eq!(
            schema["allOf"],
            json!([{
                "if": {"properties": {"flow": {"enum": ["quote"]}}, "required": ["flow"]},
                "then": {
                    "properties": {"record": {"properties": {"collection": {"const": "quotes"}}}},
                    "required": ["record"]
                }
            }])
        );
        let catalog = record_catalog(&[MANAGE_WORKFLOWS]);
        let admin = Automation::of(true, &flows, None, &catalog, &[], Limits::default());
        assert!(admin.input_schema(RUN_FLOW).unwrap().get("allOf").is_none());
    }

    /// C10, C14: `submit_for_approval` is listed only when a user collection grants `edit`.
    #[test]
    fn submit_needs_an_edit_collection() {
        let catalog = Catalog::of(
            &[definition("notes", false, json!({}))],
            &permissions(
                &[],
                json!({"notes": {"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false}}),
            ),
            500,
        );
        let none = Automation::of(false, &[], None, &catalog, &[], Limits::default());
        assert!(none.tool(SUBMIT_FOR_APPROVAL).is_none());
        assert!(none.tool(LIST_APPROVALS).is_some());
    }

    /// C14: the enum is the user collections the caller may edit.
    #[test]
    fn submit_enum_is_the_edit_collections() {
        let admin = automation(&[], &[], Limits::default());
        let schema = admin.input_schema(SUBMIT_FOR_APPROVAL).unwrap();
        assert_eq!(
            schema["properties"]["collection"]["enum"],
            json!(["orders"])
        );
    }

    /// C10: past `max-flows` the enum keeps the first by name and the descriptions say so.
    #[test]
    fn max_flows_truncates() {
        let limits = Limits {
            max_flows: 1,
            ..Limits::default()
        };
        let cut = automation(&[MANAGE_WORKFLOWS], &[], limits);
        let tool = cut.tool(RUN_FLOW).unwrap();
        assert_eq!(
            tool["inputSchema"]["properties"]["flow"]["enum"],
            json!(["alpha"])
        );
        assert!(tool["description"].as_str().unwrap().contains("cut"));
        let whole = automation(&[MANAGE_WORKFLOWS], &[], Limits::default());
        assert!(
            !whole.tool(RUN_FLOW).unwrap()["description"]
                .as_str()
                .unwrap()
                .contains("cut")
        );
    }

    /// C9, C10: `max-action-tools` bounds the action tools by key; `0` reads and lists none.
    #[tokio::test]
    async fn max_action_tools_bounds_and_zero_disables() {
        let actions = [
            action("zz.last", false),
            action("acme.first", true),
            action("mm.mid", false),
        ];
        let two = automation(
            &[],
            &actions,
            Limits {
                max_action_tools: 2,
                ..Limits::default()
            },
        );
        let listed: Vec<String> = names(&two)
            .into_iter()
            .filter(|name| name.contains('.'))
            .collect();
        assert_eq!(listed, ["acme.first", "mm.mid"]);
        let fake = Fake::new(vec![Ok(json!({"data": {"type": "users", "id": "u-1"}}))]);
        let off = read(
            &fake,
            &[],
            Limits {
                max_action_tools: 0,
                ..Limits::default()
            },
        )
        .await;
        assert!(names(&off).iter().all(|name| !name.contains('.')));
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!(sent[0].segments, ["me"]);
        assert_eq!(sent[1].segments, ["launchable-flows"]);
    }

    /// C10: the reads of a caller with `MANAGE_WORKFLOWS`: `/api/me`, the launchable flows (kn-dev
    /// spec p8/19 R21) and the module actions; a failed module-actions read keeps the rest.
    #[tokio::test]
    async fn reads_me_flows_and_actions() {
        let fake = Fake::new(vec![
            Ok(json!({"data": {"type": "users", "id": "u-9"}})),
            Ok(json!({"data": [flow("f-1", "alpha")], "links": {"self": "x", "next": null}})),
            Err(ApiError::Api {
                status: http::StatusCode::NOT_FOUND,
                errors: Vec::new(),
            }),
        ]);
        let read = read(&fake, &[MANAGE_WORKFLOWS], Limits::default()).await;
        assert_eq!(read.caller(), Some("u-9"));
        assert!(read.flow("alpha").is_some());
        assert!(read.tool(RUN_FLOW).is_some());
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[1].segments, ["launchable-flows"]);
        assert!(
            sent[1]
                .query
                .contains(&("sort".to_owned(), "name".to_owned()))
        );
        assert_eq!(sent[2].segments, ["module-actions"]);
        assert!(
            sent[2]
                .query
                .contains(&("page[size]".to_owned(), "200".to_owned()))
        );
    }

    /// C17: the action's schema under `parameters`, an optional `record` and `idempotencyKey`.
    #[test]
    fn action_tool_schema_wraps_parameters() {
        let with = automation(&[], &[action("acme.refund", false)], Limits::default());
        let schema = with.input_schema("acme.refund").unwrap();
        assert_eq!(schema["required"], json!(["parameters"]));
        assert_eq!(schema["additionalProperties"], json!(false));
        assert_eq!(schema["properties"]["parameters"]["required"], json!(["n"]));
        assert_eq!(
            schema["properties"]["record"]["required"],
            json!(["collection", "id"])
        );
        assert_eq!(
            schema["properties"]["idempotencyKey"]["pattern"],
            IDEMPOTENCY_KEY_PATTERN
        );
    }

    /// C17: an action tool is not read-only, destructive, idempotent as its row says, open world.
    #[test]
    fn action_annotations() {
        let with = automation(
            &[],
            &[action("acme.refund", false), action("acme.quote", true)],
            Limits::default(),
        );
        let refund = with.tool("acme.refund").unwrap();
        assert_eq!(
            refund["annotations"],
            json!({"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": true})
        );
        assert_eq!(
            with.tool("acme.quote").unwrap()["annotations"]["idempotentHint"],
            json!(true)
        );
    }

    /// C17: the module's title and description are cut and marked as the module's.
    #[test]
    fn module_text_is_bounded_and_marked() {
        let mut long = action("acme.long", false);
        long["attributes"]["displayName"] = json!("t".repeat(500));
        long["attributes"]["description"] = json!("d".repeat(5000));
        let with = automation(&[], &[long], Limits::default());
        let tool = with.tool("acme.long").unwrap();
        assert_eq!(
            tool["title"].as_str().unwrap().chars().count(),
            MAX_TITLE_CHARS
        );
        let description = tool["description"].as_str().unwrap();
        assert!(description.starts_with("Module-provided (acme): "));
        assert!(
            description.ends_with("Runs with the module's own access; the module may change data.")
        );
        assert!(description.contains(&"d".repeat(MAX_DESCRIPTION_CHARS)));
        assert!(!description.contains(&"d".repeat(MAX_DESCRIPTION_CHARS + 1)));
        // A key without a `.` is never a tool: it could shadow a built-in one.
        let mut bare = action("acme.x", false);
        bare["id"] = json!("search");
        let shadow = automation(&[], &[bare], Limits::default());
        assert_eq!(names(&shadow).iter().filter(|n| *n == SEARCH).count(), 1);
    }

    /// R7, C11–C16: the annotations of the built-in tools of this slice.
    #[test]
    fn annotations() {
        let admin = automation(&[MANAGE_WORKFLOWS], &[], Limits::default());
        for tool in admin.tools() {
            assert_eq!(
                tool["inputSchema"]["additionalProperties"],
                json!(false),
                "{tool}"
            );
            assert_eq!(tool["annotations"]["openWorldHint"], json!(false), "{tool}");
        }
        let by = |name: &str| admin.tool(name).unwrap()["annotations"].clone();
        for read in [
            DESCRIBE_FLOW,
            GET_FLOW_RUN,
            LIST_FLOW_RUNS,
            LIST_APPROVALS,
            SEARCH,
        ] {
            assert_eq!(by(read)["readOnlyHint"], json!(true), "{read}");
            assert_eq!(by(read)["idempotentHint"], json!(true), "{read}");
        }
        for write in [RUN_FLOW, SUBMIT_FOR_APPROVAL] {
            assert_eq!(by(write)["readOnlyHint"], json!(false), "{write}");
            assert_eq!(by(write)["destructiveHint"], json!(false), "{write}");
            assert_eq!(by(write)["idempotentHint"], json!(false), "{write}");
        }
    }

    #[test]
    fn action_names_have_a_dot() {
        assert!(is_action_name("acme.refund"));
        assert!(!is_action_name("search"));
        assert!(!is_action_name(".x"));
        assert!(!is_action_name("x."));
    }
}
