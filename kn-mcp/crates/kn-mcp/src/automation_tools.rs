//! `tools/call` of the automation, approval, search and module-action tools (kn-dev spec p5/16
//! C11–C17). As the record tools (spec p5/14 C13): the arguments are checked against the tool's
//! `inputSchema` first, then each tool is one or a few requests of the platform's API as the
//! caller, and the platform's answer becomes the result. Nothing here holds a token.

use std::time::{Duration, Instant};

use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::automation::{
    Automation, DESCRIBE_FLOW, FINAL_RUN_STATUSES, Flow, GET_FLOW_RUN, LIST_APPROVALS,
    LIST_FLOW_RUNS, MANAGE_WORKFLOWS, MODULE_ACTION, RUN_FLOW, SEARCH, SUBMIT_FOR_APPROVAL,
};
use crate::describe::{Checked, refusal};
use crate::metrics::Metrics;
use crate::platform::{Api, ApiCall, ApiError};
use crate::results::Over;
use crate::tools::{PLATFORM_TIMEOUT, ToolResult, platform_error, sized};

/// The first poll of `run_flow`'s wait (spec p5/21 C18's schedule).
pub const FIRST_POLL: Duration = Duration::from_secs(1);
/// The longest poll interval of `run_flow`'s wait.
pub const MAX_POLL: Duration = Duration::from_secs(5);
/// What `run_flow`'s wait leaves of the route's deadline for its answer.
pub const WAIT_MARGIN: Duration = Duration::from_secs(1);
/// What an action call leaves of the route's deadline (C17): core's deadline ends first.
pub const ACTION_MARGIN: Duration = Duration::from_secs(2);
/// The least and the most `timeoutMs` of a direct call (C4).
pub const ACTION_TIMEOUT_MS: (u64, u64) = (100, 120_000);
/// `list_approvals`' and `list_flow_runs`' default page size.
pub const DEFAULT_PAGE_SIZE: u64 = 20;
/// `search`'s default size (C16).
pub const DEFAULT_SEARCH_SIZE: u64 = 20;

/// What a tool call knows of its route call.
#[derive(Clone, Copy, Debug)]
pub struct Call {
    /// `max-result-bytes`.
    pub max_bytes: usize,
    /// The route call's deadline (spec p5/14 C18), when it has one.
    pub deadline: Option<tokio::time::Instant>,
}

/// One `tools/call` of a tool of this slice: `None` when `name` is no such tool of this caller's
/// catalog (JSON-RPC `-32602`), else the result.
pub async fn call(
    automation: &Automation,
    api: &dyn Api,
    name: &str,
    arguments: &Value,
    context: Call,
    metrics: &Metrics,
) -> Option<ToolResult> {
    let checked = Checked::own(automation.input_schema(name)?);
    let label = label_of(automation, name)?;
    let started = Instant::now();
    let result = match refusal(checked.problems(arguments)) {
        Some(refused) => refused,
        None => run(automation, api, name, arguments, context).await,
    };
    metrics.tool_call(label, result.outcome, started.elapsed());
    Some(result)
}

/// The metric label of `name` (C19): a built-in tool's own name, [`MODULE_ACTION`] for every
/// action.
fn label_of(automation: &Automation, name: &str) -> Option<&'static str> {
    if automation.action(name).is_some() {
        return Some(MODULE_ACTION);
    }
    crate::automation::AUTOMATION_TOOL_NAMES
        .iter()
        .copied()
        .find(|tool| *tool == name)
}

async fn run(
    automation: &Automation,
    api: &dyn Api,
    name: &str,
    arguments: &Value,
    context: Call,
) -> ToolResult {
    let max = context.max_bytes;
    let over = &Over::of(name, arguments);
    let answered = |sent: Result<Value, ApiError>| match sent {
        Ok(document) => sized(ToolResult::ok(document), max, over),
        Err(error) => platform_error(error, max, over),
    };
    match name {
        // Kn-dev spec p8/19 R22: from the catalog's launchable-flows read.
        DESCRIBE_FLOW => match automation.flow(string(arguments, "flow")) {
            Some(flow) => sized(
                ToolResult::ok(describe(api, flow, automation.workflows()).await),
                max,
                over,
            ),
            None => not_found("/flow", "No such flow."),
        },
        RUN_FLOW => run_flow(automation, api, arguments, context).await,
        GET_FLOW_RUN => get_flow_run(api, arguments, max).await,
        LIST_FLOW_RUNS => answered(api.send(list_flow_runs(automation, arguments)).await),
        SUBMIT_FOR_APPROVAL => answered(api.send(submit(arguments)).await),
        LIST_APPROVALS => match list_approvals(automation, arguments) {
            Some(request) => answered(api.send(request).await),
            None => platform_error(ApiError::Answer, max, over),
        },
        SEARCH => answered(api.send(search(arguments)).await),
        key => match action_call(key, arguments, context.deadline) {
            Ok(request) => answered(api.send(request).await),
            Err(result) => result,
        },
    }
}

fn not_found(pointer: &str, detail: &str) -> ToolResult {
    let mut extra = Map::new();
    extra.insert("source".into(), json!({"pointer": pointer}));
    ToolResult::local(StatusCode::NOT_FOUND, "NOT_FOUND", detail.to_owned(), extra)
}

fn string<'a>(arguments: &'a Value, key: &str) -> &'a str {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn page_pairs(arguments: &Value) -> Vec<(String, String)> {
    let page = arguments.get("page");
    let number = page.and_then(|p| p.get("number")).and_then(Value::as_u64);
    let size = page
        .and_then(|p| p.get("size"))
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PAGE_SIZE);
    let mut pairs = Vec::new();
    if let Some(number) = number {
        pairs.push(("page[number]".to_owned(), number.to_string()));
    }
    pairs.push(("page[size]".to_owned(), size.to_string()));
    pairs
}

/// C11 (amended by kn-dev spec p8/19 R22): the launch description of flow `name`, `None` when the
/// caller may not launch it: one `GET /api/launchable-flows?filter[name][eq]=<name>`. It is the
/// resource `kn://flows/{name}`.
///
/// # Errors
/// The platform's [`ApiError`] of the flow's read.
pub async fn describe_flow(api: &dyn Api, name: &str) -> Result<Option<Value>, ApiError> {
    let document = api
        .send(ApiCall::get(
            &["launchable-flows"],
            vec![("filter[name][eq]".to_owned(), name.to_owned())],
        ))
        .await?;
    let Some(flow) = document.pointer("/data/0").and_then(Flow::of) else {
        return Ok(None);
    };
    // Only a flow without an `inputSchema` needs to know whose launch it is.
    let workflows = flow.input_schema.is_none()
        && api
            .send(ApiCall::get(&["me", "permissions"], Vec::new()))
            .await
            .ok()
            .and_then(|permissions| {
                permissions
                    .pointer(&format!(
                        "/data/attributes/systemPermissions/{MANAGE_WORKFLOWS}"
                    ))
                    .and_then(Value::as_bool)
            })
            .unwrap_or(false);
    Ok(Some(describe(api, &flow, workflows).await))
}

/// R22: `name`, `displayName`, `description`, `collection` and `inputSchema`. A flow without an
/// `inputSchema` answers, for a `MANAGE_WORKFLOWS` caller, its trigger type's run input (spec
/// p3/13; a failed read leaves it unknown), and for any other caller the empty object, the only
/// input a launcher may send (R9).
pub async fn describe(api: &dyn Api, flow: &Flow, workflows: bool) -> Value {
    let input_schema = match &flow.input_schema {
        Some(schema) => schema.clone(),
        None if workflows => trigger_input(api, &flow.name).await.unwrap_or(Value::Null),
        None => json!({
            "type": "object",
            "maxProperties": 0,
            "description": "The flow declares no input: launch it with {} or no input."
        }),
    };
    json!({
        "name": flow.name,
        "displayName": flow.display_name,
        "description": flow.description,
        "collection": flow.collection,
        "inputSchema": input_schema,
    })
}

/// The run input of flow `name`'s trigger type (spec p3/13), read as a `MANAGE_WORKFLOWS` caller.
async fn trigger_input(api: &dyn Api, name: &str) -> Option<Value> {
    let flows = api
        .send(ApiCall::get(
            &["flows"],
            vec![
                ("filter[name][eq]".to_owned(), name.to_owned()),
                ("fields[flows]".to_owned(), "trigger".to_owned()),
            ],
        ))
        .await
        .ok()?;
    let kind = flows
        .pointer("/data/0/attributes/trigger/type")
        .and_then(Value::as_str)?;
    api.send(ApiCall::get(
        &["trigger-types"],
        vec![
            ("filter[key][eq]".to_owned(), kind.to_owned()),
            ("fields[trigger-types]".to_owned(), "runState".to_owned()),
        ],
    ))
    .await
    .ok()?
    .pointer("/data/0/attributes/runState/properties/input")
    .cloned()
}

/// C12: the launch request of `run_flow`.
pub fn launch(flow_id: &str, arguments: &Value) -> ApiCall {
    let mut relationships = Map::new();
    relationships.insert(
        "flow".into(),
        json!({"data": {"type": "flows", "id": flow_id}}),
    );
    if let Some(record) = arguments.get("record") {
        relationships.insert(
            "record".into(),
            json!({"data": {"type": string(record, "collection"), "id": string(record, "id")}}),
        );
    }
    let input = arguments.get("input").cloned().unwrap_or_else(|| json!({}));
    ApiCall::new(
        Method::POST,
        &["flow-runs"],
        Vec::new(),
        Some(json!({"data": {
            "type": "flow-runs",
            "attributes": {"input": input},
            "relationships": relationships
        }})),
    )
}

fn run_status(document: &Value) -> Option<&str> {
    document
        .pointer("/data/attributes/status")
        .and_then(Value::as_str)
}

/// C12: the poll interval after `previous`: 1 s, doubling to at most 5 s.
pub fn next_poll(previous: Option<Duration>) -> Duration {
    previous.map_or(FIRST_POLL, |previous| (previous * 2).min(MAX_POLL))
}

async fn run_flow(
    automation: &Automation,
    api: &dyn Api,
    arguments: &Value,
    context: Call,
) -> ToolResult {
    let max = context.max_bytes;
    let over = &Over::of(RUN_FLOW, arguments);
    let Some(flow) = automation.flow(string(arguments, "flow")) else {
        return not_found("/flow", "No such flow.");
    };
    let created = match api.send(launch(&flow.id, arguments)).await {
        Ok(document) => document,
        Err(error) => return platform_error(error, max, over),
    };
    let wait = arguments
        .get("waitSeconds")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(automation.max_wait_seconds());
    let Some(id) = created
        .pointer("/data/id")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return sized(ToolResult::ok(created), max, over);
    };
    let now = tokio::time::Instant::now();
    let mut limit = now + Duration::from_secs(wait);
    if let Some(deadline) = context.deadline {
        limit = limit.min(deadline.checked_sub(WAIT_MARGIN).unwrap_or(now));
    }
    // Kn-dev spec p8/19 R23: a member polls the projected read of their own run.
    let workflows = automation.workflows();
    let mut last = created;
    let mut delay = None;
    while !run_status(&last).is_some_and(|status| FINAL_RUN_STATUSES.contains(&status)) {
        let pause = next_poll(delay);
        delay = Some(pause);
        let now = tokio::time::Instant::now();
        if now >= limit {
            break;
        }
        tokio::time::sleep_until((now + pause).min(limit)).await;
        let read = if workflows {
            poll(&id)
        } else {
            poll_projected(&id)
        };
        match api.send(read).await {
            Ok(read) => last = read,
            // A read that fails mid-wait answers the run as last read: the launch worked.
            Err(_) => break,
        }
        if tokio::time::Instant::now() >= limit {
            break;
        }
    }
    sized(ToolResult::ok(last), max, over)
}

/// C12: one poll of the run.
pub fn poll(id: &str) -> ApiCall {
    ApiCall::get(
        &["flow-runs", id],
        vec![(
            "fields[flow-runs]".to_owned(),
            "status,output,error,waiting,finishedAt".to_owned(),
        )],
    )
}

/// Kn-dev spec p8/19 R19, R23: one poll of a member's own run, the projected read (`status`, no
/// output or error); it takes no fieldset.
pub fn poll_projected(id: &str) -> ApiCall {
    ApiCall::get(&["flow-runs", id], Vec::new())
}

/// C13: the run, with `steps: true` also every page of its steps, at most `max` bytes in all.
async fn get_flow_run(api: &dyn Api, arguments: &Value, max: usize) -> ToolResult {
    let id = string(arguments, "id");
    let over = &Over::of(GET_FLOW_RUN, arguments);
    let run = match api.send(ApiCall::get(&["flow-runs", id], Vec::new())).await {
        Ok(run) => run,
        Err(error) => return platform_error(error, max, over),
    };
    if arguments.get("steps").and_then(Value::as_bool) != Some(true) {
        return sized(ToolResult::ok(run), max, over);
    }
    let mut used = serde_json::to_vec(&run).map_or(usize::MAX, |bytes| bytes.len());
    let mut steps = Vec::new();
    let mut number = 1usize;
    loop {
        let page = match api
            .send(ApiCall::get(
                &["flow-runs", id, "steps"],
                vec![
                    ("page[size]".to_owned(), "200".to_owned()),
                    ("page[number]".to_owned(), number.to_string()),
                ],
            ))
            .await
        {
            Ok(page) => page,
            Err(error) => return platform_error(error, max, over),
        };
        let Some(Value::Array(rows)) = page.get("data") else {
            return platform_error(ApiError::Answer, max, over);
        };
        used = used.saturating_add(serde_json::to_vec(rows).map_or(usize::MAX, |b| b.len()));
        if used > max {
            return over.answer(None, None, max);
        }
        let last = rows.len() < 200 || page.pointer("/links/next").is_none();
        steps.extend(rows.iter().cloned());
        if last {
            break;
        }
        number += 1;
    }
    sized(
        ToolResult::ok(json!({"run": run, "steps": {"data": steps}})),
        max,
        over,
    )
}

/// C13: `list_flow_runs`' request.
pub fn list_flow_runs(automation: &Automation, arguments: &Value) -> ApiCall {
    let mut pairs = Vec::new();
    if let Some(flow) = arguments
        .get("flow")
        .and_then(Value::as_str)
        .and_then(|name| automation.flow(name))
    {
        pairs.push(("filter[flow]".to_owned(), flow.id.clone()));
    }
    if let Some(status) = arguments.get("status").and_then(Value::as_str) {
        pairs.push(("filter[status]".to_owned(), status.to_owned()));
    }
    if let Some(test) = arguments.get("test").and_then(Value::as_bool) {
        pairs.push(("filter[test]".to_owned(), test.to_string()));
    }
    pairs.push(("sort".to_owned(), "-queuedAt".to_owned()));
    pairs.extend(page_pairs(arguments));
    ApiCall::get(&["flow-runs"], pairs)
}

/// C14: `submit_for_approval`'s request.
pub fn submit(arguments: &Value) -> ApiCall {
    let mut relationships = Map::new();
    relationships.insert(
        "record".into(),
        json!({"data": {"type": string(arguments, "collection"), "id": string(arguments, "id")}}),
    );
    if let Some(process) = arguments.get("process").and_then(Value::as_str) {
        relationships.insert(
            "process".into(),
            json!({"data": {"type": "approval-processes", "id": process}}),
        );
    }
    let mut attributes = Map::new();
    if let Some(comment) = arguments.get("comment") {
        attributes.insert("comment".into(), comment.clone());
    }
    ApiCall::new(
        Method::POST,
        &["approval-requests"],
        Vec::new(),
        Some(json!({"data": {
            "type": "approval-requests",
            "attributes": attributes,
            "relationships": relationships
        }})),
    )
}

/// C15: `list_approvals`' request; `None` for `assignedToMe` when the caller's id is unknown.
pub fn list_approvals(automation: &Automation, arguments: &Value) -> Option<ApiCall> {
    let assigned = arguments.get("assignedToMe").and_then(Value::as_bool) == Some(true);
    let mut pairs = Vec::new();
    let status = arguments.get("status").and_then(Value::as_str);
    if assigned {
        pairs.push((
            "filter[approver][eq]".to_owned(),
            automation.caller()?.to_owned(),
        ));
        pairs.push((
            "filter[status][eq]".to_owned(),
            status.unwrap_or("PENDING").to_owned(),
        ));
    } else if let Some(status) = status {
        pairs.push(("filter[status][eq]".to_owned(), status.to_owned()));
    }
    if let (Some(collection), Some(id)) = (
        arguments.get("collection").and_then(Value::as_str),
        arguments.get("id").and_then(Value::as_str),
    ) {
        pairs.push(("filter[collection][eq]".to_owned(), collection.to_owned()));
        pairs.push(("filter[record][eq]".to_owned(), id.to_owned()));
    }
    let collection = if assigned {
        pairs.push(("include".to_owned(), "request".to_owned()));
        pairs.push(("sort".to_owned(), "-createdAt".to_owned()));
        "approval-assignments"
    } else {
        pairs.push(("sort".to_owned(), "-submittedAt".to_owned()));
        "approval-requests"
    };
    pairs.extend(page_pairs(arguments));
    Some(ApiCall::get(&[collection], pairs))
}

/// C16: `search`'s request.
pub fn search(arguments: &Value) -> ApiCall {
    let size = arguments
        .get("size")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_SEARCH_SIZE);
    ApiCall::get(
        &["_search"],
        vec![
            (
                "filter[text]".to_owned(),
                string(arguments, "text").to_owned(),
            ),
            ("page[size]".to_owned(), size.to_string()),
        ],
    )
}

/// C17: the direct call of action `key`. With a route deadline, `timeoutMs` is the time left to
/// it less [`ACTION_MARGIN`], so core's deadline ends before kn-mcp's; under the margin the call
/// is a [`PLATFORM_TIMEOUT`] tool error before any request.
///
/// # Errors
/// The tool error of a call with too little time left.
pub fn action_call(
    key: &str,
    arguments: &Value,
    deadline: Option<tokio::time::Instant>,
) -> Result<ApiCall, ToolResult> {
    let mut attributes = Map::new();
    attributes.insert("action".into(), json!(key));
    attributes.insert(
        "parameters".into(),
        arguments
            .get("parameters")
            .cloned()
            .unwrap_or_else(|| json!({})),
    );
    if let Some(idempotency_key) = arguments.get("idempotencyKey") {
        attributes.insert("idempotencyKey".into(), idempotency_key.clone());
    }
    if let Some(deadline) = deadline {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let Some(budget) = left
            .checked_sub(ACTION_MARGIN)
            .filter(|budget| budget.as_millis() >= u128::from(ACTION_TIMEOUT_MS.0))
        else {
            let mut result = ToolResult::local(
                StatusCode::GATEWAY_TIMEOUT,
                PLATFORM_TIMEOUT,
                "Too little of the call's deadline is left to call the action.".into(),
                Map::new(),
            );
            result.outcome = crate::metrics::ToolOutcome::PlatformError;
            return Err(result);
        };
        let millis = u64::try_from(budget.as_millis())
            .unwrap_or(u64::MAX)
            .clamp(ACTION_TIMEOUT_MS.0, ACTION_TIMEOUT_MS.1);
        attributes.insert("timeoutMs".into(), json!(millis));
    }
    let mut data = Map::new();
    data.insert("type".into(), json!("module-action-calls"));
    data.insert("attributes".into(), Value::Object(attributes));
    if let Some(record) = arguments.get("record") {
        data.insert(
            "relationships".into(),
            json!({"record": {"data": {"type": string(record, "collection"), "id": string(record, "id")}}}),
        );
    }
    Ok(ApiCall::new(
        Method::POST,
        &["module-action-calls"],
        Vec::new(),
        Some(json!({"data": data})),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::automation::tests::{action, automation, flow, record_catalog, record_flow};
    use crate::automation::{Limits, MANAGE_WORKFLOWS};
    use crate::tools::INVALID_ARGUMENT;
    use crate::tools::tests::Fake;

    const RUN_ID: &str = "frn_02y92jMBzpuyVNAm2mKVwk";
    const RECORD_ID: &str = "ord_02y92jMBzpuyVNAm2mKVwk";
    const PROCESS_ID: &str = "app_02y92jMBzpuyVNAm2mKVwk";
    const ACTION_CALL_ID: &str = "mac_02y92jMBzpuyVNAm2mKVwk";

    fn context(deadline: Option<tokio::time::Instant>) -> Call {
        Call {
            max_bytes: 1_048_576,
            deadline,
        }
    }

    async fn run_tool(fake: &Fake, name: &str, arguments: Value, context: Call) -> ToolResult {
        let catalog = automation(
            &[MANAGE_WORKFLOWS],
            &[action("acme.refund", false)],
            Limits::default(),
        );
        call(
            &catalog,
            fake,
            name,
            &arguments,
            context,
            &Metrics::global(),
        )
        .await
        .unwrap()
    }

    fn run(status: &str) -> Value {
        json!({"data": {"type": "flow-runs", "id": RUN_ID, "attributes": {"status": status}}})
    }

    /// C12: the wait polls at 1 s, 2 s, 4 s, 5 s, 5 s … until a final status.
    #[tokio::test(start_paused = true)]
    async fn run_flow_waits_with_backoff_until_final() {
        assert_eq!(next_poll(None), Duration::from_secs(1));
        assert_eq!(
            next_poll(Some(Duration::from_secs(4))),
            Duration::from_secs(5)
        );
        let fake = Fake::new(vec![
            Ok(run("QUEUED")),
            Ok(run("RUNNING")),
            Ok(run("RUNNING")),
            Ok(run("RUNNING")),
            Ok(run("SUCCEEDED")),
        ]);
        let started = tokio::time::Instant::now();
        let result = run_tool(
            &fake,
            RUN_FLOW,
            json!({"flow": "alpha", "waitSeconds": 30}),
            context(None),
        )
        .await;
        assert!(!result.is_error, "{:?}", result.structured);
        assert_eq!(
            result.structured["data"]["attributes"]["status"],
            "SUCCEEDED"
        );
        // 1 + 2 + 4 + 5 seconds of polls.
        assert_eq!(started.elapsed(), Duration::from_secs(12));
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[1], poll(RUN_ID));
    }

    /// C12: the wait ends at the route's deadline (less the margin), answering the last read run,
    /// never an error; without `waitSeconds` the created run is answered at once.
    #[tokio::test(start_paused = true)]
    async fn run_flow_wait_stops_at_the_route_deadline() {
        let fake = Fake::new(vec![
            Ok(run("QUEUED")),
            Ok(run("RUNNING")),
            Ok(run("RUNNING")),
        ]);
        let started = tokio::time::Instant::now();
        let deadline = started + Duration::from_secs(4);
        let result = run_tool(
            &fake,
            RUN_FLOW,
            json!({"flow": "alpha", "waitSeconds": 30}),
            context(Some(deadline)),
        )
        .await;
        assert!(!result.is_error);
        assert_eq!(result.structured["data"]["attributes"]["status"], "RUNNING");
        assert!(
            started.elapsed() <= Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        let at_once = Fake::new(vec![Ok(run("QUEUED"))]);
        let result = run_tool(&at_once, RUN_FLOW, json!({"flow": "alpha"}), context(None)).await;
        assert_eq!(result.structured["data"]["attributes"]["status"], "QUEUED");
        assert_eq!(at_once.requests.lock().unwrap().len(), 1);
    }

    /// C12: `input` is the run's input as given (spec p3/03 C2: no double wrapping), `{}` when
    /// absent, with the flow's id from the catalog; `test` is no argument.
    #[tokio::test]
    async fn run_flow_sends_input_once() {
        let fake = Fake::new(vec![Ok(run("QUEUED")), Ok(run("QUEUED"))]);
        run_tool(
            &fake,
            RUN_FLOW,
            json!({"flow": "alpha", "input": {"message": "hi"}}),
            context(None),
        )
        .await;
        run_tool(&fake, RUN_FLOW, json!({"flow": "beta"}), context(None)).await;
        let sent = fake.requests.lock().unwrap().clone();
        let body = sent[0].body.clone().unwrap();
        assert_eq!(
            body["data"]["attributes"],
            json!({"input": {"message": "hi"}})
        );
        assert_eq!(
            body["data"]["relationships"]["flow"],
            json!({"data": {"type": "flows", "id": "f-1"}})
        );
        assert_eq!(
            sent[1].body.clone().unwrap()["data"]["attributes"]["input"],
            json!({})
        );
        let refused = run_tool(
            &Fake::new(Vec::new()),
            RUN_FLOW,
            json!({"flow": "alpha", "test": true}),
            context(None),
        )
        .await;
        assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
    }

    /// C12: the record is the launch's relationship `record` (spec p3/07 C9).
    #[tokio::test]
    async fn run_flow_sends_the_record() {
        let fake = Fake::new(vec![Ok(run("QUEUED"))]);
        run_tool(
            &fake,
            RUN_FLOW,
            json!({"flow": "alpha", "record": {"collection": "orders", "id": RECORD_ID}}),
            context(None),
        )
        .await;
        let body = fake.requests.lock().unwrap()[0].body.clone().unwrap();
        assert_eq!(
            body["data"]["relationships"]["record"],
            json!({"data": {"type": "orders", "id": RECORD_ID}})
        );
    }

    /// C12: a platform refusal of the launch is a tool error; a failed run is a result.
    #[tokio::test]
    async fn run_flow_refusal_is_a_tool_error_and_a_failed_run_is_not() {
        let fake = Fake::new(vec![
            Err(ApiError::Api {
                status: StatusCode::CONFLICT,
                errors: vec![json!({"status": "409", "code": "FLOW_INACTIVE"})],
            }),
            Ok(run("FAILED")),
        ]);
        let refused = run_tool(&fake, RUN_FLOW, json!({"flow": "alpha"}), context(None)).await;
        assert!(refused.is_error);
        assert_eq!(refused.structured["errors"][0]["code"], "FLOW_INACTIVE");
        let failed = run_tool(
            &fake,
            RUN_FLOW,
            json!({"flow": "alpha", "waitSeconds": 5}),
            context(None),
        )
        .await;
        assert!(!failed.is_error);
    }

    /// C13: steps past `max-result-bytes` in all is `RESULT_TOO_LARGE`; within it the answer is
    /// `{run, steps}`.
    #[tokio::test]
    async fn steps_over_the_result_bound_is_too_large() {
        let step = |n: usize| json!({"type": "flow-run-steps", "id": n.to_string(), "attributes": {"output": "x".repeat(400)}});
        let fake = Fake::new(vec![
            Ok(run("SUCCEEDED")),
            Ok(json!({"data": (0..3).map(step).collect::<Vec<_>>()})),
        ]);
        let small = Call {
            max_bytes: 1000,
            deadline: None,
        };
        let big = run_tool(
            &fake,
            GET_FLOW_RUN,
            json!({"id": RUN_ID, "steps": true}),
            small,
        )
        .await;
        assert_eq!(big.structured["status"], 413);
        let fake = Fake::new(vec![Ok(run("SUCCEEDED")), Ok(json!({"data": [step(1)]}))]);
        let fits = run_tool(
            &fake,
            GET_FLOW_RUN,
            json!({"id": RUN_ID, "steps": true}),
            context(None),
        )
        .await;
        assert_eq!(fits.structured["run"]["data"]["id"], RUN_ID);
        assert_eq!(fits.structured["steps"]["data"][0]["id"], "1");
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[1].segments, ["flow-runs", RUN_ID, "steps"]);
    }

    /// C13: `list_flow_runs` filters by the flow's id, status and test, newest first.
    #[tokio::test]
    async fn list_flow_runs_query() {
        let fake = Fake::new(vec![Ok(json!({"data": []}))]);
        run_tool(
            &fake,
            LIST_FLOW_RUNS,
            json!({"flow": "beta", "status": "SUCCEEDED", "test": false, "page": {"size": 5}}),
            context(None),
        )
        .await;
        let sent = fake.requests.lock().unwrap()[0].clone();
        assert_eq!(
            sent.query,
            [
                ("filter[flow]".to_owned(), "f-2".to_owned()),
                ("filter[status]".to_owned(), "SUCCEEDED".to_owned()),
                ("filter[test]".to_owned(), "false".to_owned()),
                ("sort".to_owned(), "-queuedAt".to_owned()),
                ("page[size]".to_owned(), "5".to_owned()),
            ]
        );
    }

    /// C14: the record and process relationships and the comment.
    #[tokio::test]
    async fn submit_body() {
        let fake = Fake::new(vec![Ok(json!({"data": {}}))]);
        run_tool(
            &fake,
            SUBMIT_FOR_APPROVAL,
            json!({"collection": "orders", "id": RECORD_ID, "process": PROCESS_ID, "comment": "please"}),
            context(None),
        )
        .await;
        let body = fake.requests.lock().unwrap()[0].body.clone().unwrap();
        assert_eq!(
            body,
            json!({"data": {"type": "approval-requests", "attributes": {"comment": "please"},
            "relationships": {
                "record": {"data": {"type": "orders", "id": RECORD_ID}},
                "process": {"data": {"type": "approval-processes", "id": PROCESS_ID}}
            }}})
        );
        let refused = run_tool(
            &Fake::new(Vec::new()),
            SUBMIT_FOR_APPROVAL,
            json!({"collection": "notes", "id": RECORD_ID}),
            context(None),
        )
        .await;
        assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
    }

    /// C15: `assignedToMe` lists the caller's assignments, `PENDING` by default, with requests.
    #[tokio::test]
    async fn assigned_to_me_filters_the_caller() {
        let fake = Fake::new(vec![Ok(json!({"data": []})), Ok(json!({"data": []}))]);
        run_tool(
            &fake,
            LIST_APPROVALS,
            json!({"assignedToMe": true}),
            context(None),
        )
        .await;
        run_tool(
            &fake,
            LIST_APPROVALS,
            json!({"status": "RECALLED"}),
            context(None),
        )
        .await;
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["approval-assignments"]);
        assert_eq!(
            sent[0].query,
            [
                ("filter[approver][eq]".to_owned(), "u-1".to_owned()),
                ("filter[status][eq]".to_owned(), "PENDING".to_owned()),
                ("include".to_owned(), "request".to_owned()),
                ("sort".to_owned(), "-createdAt".to_owned()),
                ("page[size]".to_owned(), "20".to_owned()),
            ]
        );
        assert_eq!(sent[1].segments, ["approval-requests"]);
        assert!(
            sent[1]
                .query
                .contains(&("sort".to_owned(), "-submittedAt".to_owned()))
        );
        // An assignment has no RECALLED status.
        let refused = run_tool(
            &Fake::new(Vec::new()),
            LIST_APPROVALS,
            json!({"assignedToMe": true, "status": "RECALLED"}),
            context(None),
        )
        .await;
        assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
    }

    /// C15: `collection` and `id` come together and send the record path.
    #[tokio::test]
    async fn collection_and_id_are_paired() {
        for half in [json!({"collection": "orders"}), json!({"id": RECORD_ID})] {
            let fake = Fake::new(Vec::new());
            let refused = run_tool(&fake, LIST_APPROVALS, half.clone(), context(None)).await;
            assert_eq!(refused.structured["status"], 400, "{half}");
            assert!(fake.requests.lock().unwrap().is_empty());
        }
        let fake = Fake::new(vec![Ok(json!({"data": []}))]);
        run_tool(
            &fake,
            LIST_APPROVALS,
            json!({"collection": "orders", "id": RECORD_ID}),
            context(None),
        )
        .await;
        let sent = fake.requests.lock().unwrap()[0].clone();
        assert!(
            sent.query
                .contains(&("filter[collection][eq]".to_owned(), "orders".to_owned()))
        );
        assert!(
            sent.query
                .contains(&("filter[record][eq]".to_owned(), RECORD_ID.to_owned()))
        );
    }

    /// C16: a `503` of the search is a tool error, never an empty result.
    #[tokio::test]
    async fn search_503_is_a_tool_error() {
        let fake = Fake::new(vec![Err(ApiError::Api {
            status: StatusCode::SERVICE_UNAVAILABLE,
            errors: vec![json!({"status": "503", "code": "SEARCH_UNAVAILABLE"})],
        })]);
        let result = run_tool(&fake, SEARCH, json!({"text": "invoice"}), context(None)).await;
        assert!(result.is_error);
        assert_eq!(result.structured["status"], 503);
    }

    /// C16: `text` is 1–500 characters and `size` 1–100, default 20.
    #[tokio::test]
    async fn search_bounds_text_and_size() {
        for arguments in [
            json!({"text": ""}),
            json!({"text": "x".repeat(501)}),
            json!({"text": "ok", "size": 0}),
            json!({"text": "ok", "size": 101}),
            json!({"text": "ok", "q": "old"}),
        ] {
            let result = run_tool(
                &Fake::new(Vec::new()),
                SEARCH,
                arguments.clone(),
                context(None),
            )
            .await;
            assert_eq!(
                result.structured["errors"][0]["code"], INVALID_ARGUMENT,
                "{arguments}"
            );
        }
        let fake = Fake::new(vec![Ok(json!({"data": []}))]);
        run_tool(&fake, SEARCH, json!({"text": "invoice"}), context(None)).await;
        let sent = fake.requests.lock().unwrap()[0].clone();
        assert_eq!(sent.segments, ["_search"]);
        assert_eq!(
            sent.query,
            [
                ("filter[text]".to_owned(), "invoice".to_owned()),
                ("page[size]".to_owned(), "20".to_owned()),
            ]
        );
    }

    /// C17: one `POST /api/module-action-calls` with the action, its parameters and the record.
    #[tokio::test]
    async fn action_call_body() {
        let fake = Fake::new(vec![Ok(json!({"data": {"type": "module-action-calls"}}))]);
        run_tool(
            &fake,
            "acme.refund",
            json!({"parameters": {"n": 2}, "record": {"collection": "orders", "id": RECORD_ID}}),
            context(None),
        )
        .await;
        let sent = fake.requests.lock().unwrap()[0].clone();
        assert_eq!(sent.method, Method::POST);
        assert_eq!(sent.segments, ["module-action-calls"]);
        assert_eq!(
            sent.body.unwrap(),
            json!({"data": {"type": "module-action-calls",
                "attributes": {"action": "acme.refund", "parameters": {"n": 2}},
                "relationships": {"record": {"data": {"type": "orders", "id": RECORD_ID}}}}})
        );
        // The action's own schema is checked first.
        let fake = Fake::new(Vec::new());
        let refused = run_tool(
            &fake,
            "acme.refund",
            json!({"parameters": {}}),
            context(None),
        )
        .await;
        assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
        assert!(fake.requests.lock().unwrap().is_empty());
    }

    /// C17: `outcome: error` is the action's answer, not a tool failure.
    #[tokio::test]
    async fn action_error_outcome_is_not_a_tool_error() {
        let answer = json!({"data": {"type": "module-action-calls", "id": ACTION_CALL_ID, "attributes": {
            "action": "acme.refund", "module": "acme", "outcome": "error",
            "output": null, "error": {"name": "Acme.Declined"}, "durationMs": 3}}});
        let fake = Fake::new(vec![Ok(answer.clone())]);
        let result = run_tool(
            &fake,
            "acme.refund",
            json!({"parameters": {"n": 1}}),
            context(None),
        )
        .await;
        assert!(!result.is_error);
        assert_eq!(result.structured, answer);
    }

    /// C17: an `idempotencyKey` is sent only when the agent gives one; kn-mcp never derives one.
    #[tokio::test]
    async fn idempotency_key_only_when_given() {
        let fake = Fake::new(vec![Ok(json!({"data": {}})), Ok(json!({"data": {}}))]);
        run_tool(
            &fake,
            "acme.refund",
            json!({"parameters": {"n": 1}}),
            context(None),
        )
        .await;
        run_tool(
            &fake,
            "acme.refund",
            json!({"parameters": {"n": 1}, "idempotencyKey": "order-7:refund"}),
            context(None),
        )
        .await;
        let sent = fake.requests.lock().unwrap().clone();
        let attributes = |n: usize| sent[n].body.clone().unwrap()["data"]["attributes"].clone();
        assert!(attributes(0).get("idempotencyKey").is_none());
        assert_eq!(attributes(1)["idempotencyKey"], "order-7:refund");
        let bad = run_tool(
            &Fake::new(Vec::new()),
            "acme.refund",
            json!({"parameters": {"n": 1}, "idempotencyKey": "has space"}),
            context(None),
        )
        .await;
        assert_eq!(bad.structured["errors"][0]["code"], INVALID_ARGUMENT);
    }

    /// C17: `timeoutMs` is the time left to the route deadline less 2 s; under 2 s left is a
    /// `PLATFORM_TIMEOUT` tool error before any request.
    #[tokio::test(start_paused = true)]
    async fn action_call_deadline_fits_the_route_deadline() {
        let now = tokio::time::Instant::now();
        let fake = Fake::new(vec![Ok(json!({"data": {}}))]);
        run_tool(
            &fake,
            "acme.refund",
            json!({"parameters": {"n": 1}}),
            context(Some(now + Duration::from_secs(30))),
        )
        .await;
        let sent = fake.requests.lock().unwrap()[0].clone();
        assert_eq!(
            sent.body.unwrap()["data"]["attributes"]["timeoutMs"],
            28_000
        );
        let late = Fake::new(Vec::new());
        let result = run_tool(
            &late,
            "acme.refund",
            json!({"parameters": {"n": 1}}),
            context(Some(now + Duration::from_millis(1900))),
        )
        .await;
        assert_eq!(result.structured["errors"][0]["code"], PLATFORM_TIMEOUT);
        assert!(late.requests.lock().unwrap().is_empty());
        let far = action_call(
            "acme.refund",
            &json!({"parameters": {}}),
            Some(now + Duration::from_secs(600)),
        )
        .unwrap();
        assert_eq!(
            far.body.unwrap()["data"]["attributes"]["timeoutMs"],
            120_000
        );
    }

    /// A member (no `MANAGE_WORKFLOWS`) who may launch `quote` (on `quotes`) and `ping`.
    fn member() -> Automation {
        let mut quote = record_flow("f-1", "quote", "quotes");
        quote["attributes"]["inputSchema"] =
            json!({"type": "object", "properties": {"note": {"type": "string"}}});
        Automation::of(
            false,
            &[quote, flow("f-2", "ping")],
            Some("u-1".to_owned()),
            &record_catalog(&[]),
            &[],
            Limits::default(),
        )
    }

    async fn call_as(
        automation: &Automation,
        fake: &Fake,
        name: &str,
        arguments: Value,
    ) -> Option<ToolResult> {
        call(
            automation,
            fake,
            name,
            &arguments,
            context(None),
            &Metrics::global(),
        )
        .await
    }

    /// Kn-dev spec p8/19 R22 (amends C11): the launch description from the launchable read:
    /// `name`, `displayName`, `description`, `collection`, `inputSchema`, and nothing else (no
    /// `active`, trigger or version). An admin's flow without a schema answers its trigger type's
    /// run input; a member's answers the empty object (R9); a flow with a schema reads nothing.
    #[tokio::test]
    async fn describe_flow_answers_the_launch_description() {
        let fake = Fake::new(vec![
            Ok(
                json!({"data": [{"type": "flows", "id": "f-1", "attributes": {"trigger": {"type": "manual"}}}]}),
            ),
            Ok(
                json!({"data": [{"type": "trigger-types", "id": "t", "attributes": {
                "runState": {"properties": {"input": {"type": "object"}}}}}]}),
            ),
        ]);
        let result = run_tool(
            &fake,
            DESCRIBE_FLOW,
            json!({"flow": "alpha"}),
            context(None),
        )
        .await;
        assert!(!result.is_error, "{:?}", result.structured);
        assert_eq!(
            result.structured,
            json!({"name": "alpha", "displayName": "alpha", "description": null,
                "collection": null, "inputSchema": {"type": "object"}})
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["flows"]);
        assert_eq!(
            sent[0].query,
            [
                ("filter[name][eq]".to_owned(), "alpha".to_owned()),
                ("fields[flows]".to_owned(), "trigger".to_owned())
            ]
        );
        assert_eq!(sent[1].segments, ["trigger-types"]);

        let member = member();
        let fake = Fake::new(Vec::new());
        let quote = call_as(&member, &fake, DESCRIBE_FLOW, json!({"flow": "quote"}))
            .await
            .unwrap();
        assert_eq!(quote.structured["collection"], "quotes");
        assert_eq!(
            quote.structured["inputSchema"]["properties"]["note"]["type"],
            "string"
        );
        let ping = call_as(&member, &fake, DESCRIBE_FLOW, json!({"flow": "ping"}))
            .await
            .unwrap();
        assert_eq!(ping.structured["inputSchema"]["maxProperties"], 0);
        assert!(fake.requests.lock().unwrap().is_empty());
    }

    /// Kn-dev spec p8/19 R10, R23: a member's `run_flow` of a flow with a collection is refused
    /// without a record of it, before any request; with one, the launch names it. A flow without a
    /// collection, and an admin's launch, need none.
    #[tokio::test]
    async fn run_flow_needs_record_for_a_member() {
        let member = member();
        let fake = Fake::new(Vec::new());
        let missing = call_as(&member, &fake, RUN_FLOW, json!({"flow": "quote"}))
            .await
            .unwrap();
        assert!(missing.is_error);
        assert_eq!(missing.structured["errors"][0]["code"], INVALID_ARGUMENT);
        let other = call_as(
            &member,
            &fake,
            RUN_FLOW,
            json!({"flow": "quote", "record": {"collection": "orders", "id": RECORD_ID}}),
        )
        .await
        .unwrap();
        assert_eq!(other.structured["errors"][0]["code"], INVALID_ARGUMENT);
        assert!(fake.requests.lock().unwrap().is_empty());

        let fake = Fake::new(vec![Ok(run("QUEUED")), Ok(run("QUEUED"))]);
        let launched = call_as(
            &member,
            &fake,
            RUN_FLOW,
            json!({"flow": "quote", "record": {"collection": "quotes", "id": RECORD_ID}}),
        )
        .await
        .unwrap();
        assert!(!launched.is_error, "{:?}", launched.structured);
        let ping = call_as(&member, &fake, RUN_FLOW, json!({"flow": "ping"}))
            .await
            .unwrap();
        assert!(!ping.is_error, "{:?}", ping.structured);
        let sent = fake.requests.lock().unwrap().clone();
        let body = sent[0].body.clone().unwrap();
        assert_eq!(
            body["data"]["relationships"]["flow"],
            json!({"data": {"type": "flows", "id": "f-1"}})
        );
        assert_eq!(
            body["data"]["relationships"]["record"],
            json!({"data": {"type": "quotes", "id": RECORD_ID}})
        );

        // An admin's launch of the same flow is unchanged: no record needed.
        let catalog = record_catalog(&[MANAGE_WORKFLOWS]);
        let admin = Automation::of(
            true,
            &[record_flow("f-1", "quote", "quotes")],
            None,
            &catalog,
            &[],
            Limits::default(),
        );
        let fake = Fake::new(vec![Ok(run("QUEUED"))]);
        let result = call_as(&admin, &fake, RUN_FLOW, json!({"flow": "quote"}))
            .await
            .unwrap();
        assert!(!result.is_error, "{:?}", result.structured);
    }

    /// Kn-dev spec p8/19 R19, R23: a member's wait polls `GET /api/flow-runs/{id}` with no
    /// fieldset (the projected read) and answers the projection: the status, never an output.
    #[tokio::test(start_paused = true)]
    async fn wait_polls_the_projected_read() {
        let projected = |status: &str| {
            json!({"data": {"type": "flow-runs", "id": RUN_ID, "attributes": {
                "status": status, "flowName": "ping", "flowDisplayName": "Ping",
                "trigger": {"type": "manual"}, "queuedAt": "2026-12-05T10:00:00Z"}}})
        };
        let fake = Fake::new(vec![
            Ok(projected("QUEUED")),
            Ok(projected("RUNNING")),
            Ok(projected("SUCCEEDED")),
        ]);
        let result = call_as(
            &member(),
            &fake,
            RUN_FLOW,
            json!({"flow": "ping", "waitSeconds": 30}),
        )
        .await
        .unwrap();
        assert!(!result.is_error, "{:?}", result.structured);
        assert_eq!(
            result.structured["data"]["attributes"]["status"],
            "SUCCEEDED"
        );
        assert!(
            result.structured["data"]["attributes"]
                .get("output")
                .is_none()
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        for poll in &sent[1..] {
            assert_eq!(*poll, poll_projected(RUN_ID));
            assert_eq!(poll.segments, ["flow-runs", RUN_ID]);
            assert!(poll.query.is_empty(), "{poll:?}");
        }
        // An admin's wait keeps its fieldset (C12, unchanged).
        assert_ne!(poll(RUN_ID), poll_projected(RUN_ID));
    }

    /// C10, p8/19 R21: a tool the caller does not have is no tool (`-32602`): a member never has
    /// the run tools, and with nothing launchable no launch tool.
    #[tokio::test]
    async fn a_member_has_no_flow_tool() {
        let member = member();
        let fake = Fake::new(Vec::new());
        assert!(
            call_as(&member, &fake, GET_FLOW_RUN, json!({"id": RUN_ID}))
                .await
                .is_none()
        );
        assert!(
            call_as(&member, &fake, LIST_FLOW_RUNS, json!({}))
                .await
                .is_none()
        );
        let nothing = Automation::of(
            false,
            &[],
            None,
            &record_catalog(&[]),
            &[],
            Limits::default(),
        );
        assert!(
            call_as(&nothing, &fake, RUN_FLOW, json!({"flow": "alpha"}))
                .await
                .is_none()
        );
        assert!(
            call_as(&nothing, &fake, "acme.refund", json!({"parameters": {}}))
                .await
                .is_none()
        );
        assert!(fake.requests.lock().unwrap().is_empty());
    }
}
