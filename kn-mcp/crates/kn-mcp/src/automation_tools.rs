//! `tools/call` of the automation, approval, search and module-action tools (kn-dev spec p5/16
//! C11–C17). As the record tools (spec p5/14 C13): the arguments are checked against the tool's
//! `inputSchema` first, then each tool is one or a few requests of the platform's API as the
//! caller, and the platform's answer becomes the result. Nothing here holds a token.

use std::time::{Duration, Instant};

use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::automation::{
    Automation, DESCRIBE_FLOW, FINAL_RUN_STATUSES, GET_FLOW_RUN, LIST_APPROVALS, LIST_FLOW_RUNS,
    MODULE_ACTION, RUN_FLOW, SEARCH, SUBMIT_FOR_APPROVAL,
};
use crate::metrics::Metrics;
use crate::platform::{Api, ApiCall, ApiError};
use crate::tools::{
    PLATFORM_TIMEOUT, ToolResult, invalid, platform_error, problems, sized, too_large,
};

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

/// What an automation tool's result over `max-result-bytes` asks for.
const HINT: &str = "Ask for a smaller page.size or a narrower filter.";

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
    let schema = automation.input_schema(name)?;
    let label = label_of(automation, name)?;
    let started = Instant::now();
    let result = match problems(&schema, arguments).into_iter().next() {
        Some((pointer, detail)) => invalid(&pointer, detail),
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
    let answered = |sent: Result<Value, ApiError>| match sent {
        Ok(document) => sized(ToolResult::ok(document), max, HINT),
        Err(error) => platform_error(error, max, HINT),
    };
    match name {
        DESCRIBE_FLOW => match describe_flow(api, string(arguments, "flow")).await {
            Ok(Some(described)) => sized(ToolResult::ok(described), max, HINT),
            Ok(None) => not_found("/flow", "No such flow."),
            Err(error) => platform_error(error, max, HINT),
        },
        RUN_FLOW => run_flow(automation, api, arguments, context).await,
        GET_FLOW_RUN => get_flow_run(api, arguments, max).await,
        LIST_FLOW_RUNS => answered(api.send(list_flow_runs(automation, arguments)).await),
        SUBMIT_FOR_APPROVAL => answered(api.send(submit(arguments)).await),
        LIST_APPROVALS => match list_approvals(automation, arguments) {
            Some(request) => answered(api.send(request).await),
            None => platform_error(ApiError::Answer, max, HINT),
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

/// C11: the launch description of flow `name` as the caller reads it, `None` when the caller
/// reads no such flow. A flow without an `inputSchema` answers its trigger type's run input. It
/// is also the resource `kn://flows/{name}`.
///
/// # Errors
/// The platform's [`ApiError`] of the flow's read.
pub async fn describe_flow(api: &dyn Api, name: &str) -> Result<Option<Value>, ApiError> {
    let document = api
        .send(ApiCall::get(
            &["flows"],
            vec![
                ("filter[name][eq]".to_owned(), name.to_owned()),
                (
                    "fields[flows]".to_owned(),
                    "name,displayName,description,active,trigger,inputSchema".to_owned(),
                ),
            ],
        ))
        .await?;
    let Some(resource) = document.pointer("/data/0") else {
        return Ok(None);
    };
    let attribute = |key: &str| {
        resource
            .pointer(&format!("/attributes/{key}"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let trigger_type = resource
        .pointer("/attributes/trigger/type")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut input_schema = attribute("inputSchema");
    if input_schema.is_null()
        && let Some(kind) = trigger_type.as_deref()
    {
        // The trigger type's run input (spec p3/13); a failed read leaves it unknown.
        input_schema = api
            .send(ApiCall::get(
                &["trigger-types"],
                vec![
                    ("filter[key][eq]".to_owned(), kind.to_owned()),
                    ("fields[trigger-types]".to_owned(), "runState".to_owned()),
                ],
            ))
            .await
            .ok()
            .and_then(|types| {
                types
                    .pointer("/data/0/attributes/runState/properties/input")
                    .cloned()
            })
            .unwrap_or(Value::Null);
    }
    let version = resource
        .pointer("/meta/version")
        .or_else(|| resource.pointer("/attributes/version"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(Some(json!({
        "id": resource.get("id").cloned().unwrap_or(Value::Null),
        "name": attribute("name"),
        "displayName": attribute("displayName"),
        "description": attribute("description"),
        "active": attribute("active"),
        "trigger": {"type": trigger_type},
        "inputSchema": input_schema,
        "version": version,
    })))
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
    let Some(flow) = automation.flow(string(arguments, "flow")) else {
        return not_found("/flow", "No such flow.");
    };
    let created = match api.send(launch(&flow.id, arguments)).await {
        Ok(document) => document,
        Err(error) => return platform_error(error, max, HINT),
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
        return sized(ToolResult::ok(created), max, HINT);
    };
    let now = tokio::time::Instant::now();
    let mut limit = now + Duration::from_secs(wait);
    if let Some(deadline) = context.deadline {
        limit = limit.min(deadline.checked_sub(WAIT_MARGIN).unwrap_or(now));
    }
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
        match api.send(poll(&id)).await {
            Ok(read) => last = read,
            // A read that fails mid-wait answers the run as last read: the launch worked.
            Err(_) => break,
        }
        if tokio::time::Instant::now() >= limit {
            break;
        }
    }
    sized(ToolResult::ok(last), max, HINT)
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

/// C13: the run, with `steps: true` also every page of its steps, at most `max` bytes in all.
async fn get_flow_run(api: &dyn Api, arguments: &Value, max: usize) -> ToolResult {
    let id = string(arguments, "id");
    let run = match api.send(ApiCall::get(&["flow-runs", id], Vec::new())).await {
        Ok(run) => run,
        Err(error) => return platform_error(error, max, HINT),
    };
    if arguments.get("steps").and_then(Value::as_bool) != Some(true) {
        return sized(ToolResult::ok(run), max, HINT);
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
            Err(error) => return platform_error(error, max, HINT),
        };
        let Some(Value::Array(rows)) = page.get("data") else {
            return platform_error(ApiError::Answer, max, HINT);
        };
        used = used.saturating_add(serde_json::to_vec(rows).map_or(usize::MAX, |b| b.len()));
        if used > max {
            return too_large(max, HINT);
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
        HINT,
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
    use crate::automation::tests::{action, automation};
    use crate::automation::{Limits, MANAGE_WORKFLOWS};
    use crate::tools::INVALID_ARGUMENT;
    use crate::tools::tests::Fake;

    const ID: &str = "0190f5c4-1111-7000-8000-000000000001";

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
        json!({"data": {"type": "flow-runs", "id": ID, "attributes": {"status": status}}})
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
        assert_eq!(sent[1], poll(ID));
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
            json!({"flow": "alpha", "record": {"collection": "orders", "id": ID}}),
            context(None),
        )
        .await;
        let body = fake.requests.lock().unwrap()[0].body.clone().unwrap();
        assert_eq!(
            body["data"]["relationships"]["record"],
            json!({"data": {"type": "orders", "id": ID}})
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
        let big = run_tool(&fake, GET_FLOW_RUN, json!({"id": ID, "steps": true}), small).await;
        assert_eq!(big.structured["status"], 413);
        let fake = Fake::new(vec![Ok(run("SUCCEEDED")), Ok(json!({"data": [step(1)]}))]);
        let fits = run_tool(
            &fake,
            GET_FLOW_RUN,
            json!({"id": ID, "steps": true}),
            context(None),
        )
        .await;
        assert_eq!(fits.structured["run"]["data"]["id"], ID);
        assert_eq!(fits.structured["steps"]["data"][0]["id"], "1");
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[1].segments, ["flow-runs", ID, "steps"]);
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
            json!({"collection": "orders", "id": ID, "process": ID, "comment": "please"}),
            context(None),
        )
        .await;
        let body = fake.requests.lock().unwrap()[0].body.clone().unwrap();
        assert_eq!(
            body,
            json!({"data": {"type": "approval-requests", "attributes": {"comment": "please"},
            "relationships": {
                "record": {"data": {"type": "orders", "id": ID}},
                "process": {"data": {"type": "approval-processes", "id": ID}}
            }}})
        );
        let refused = run_tool(
            &Fake::new(Vec::new()),
            SUBMIT_FOR_APPROVAL,
            json!({"collection": "notes", "id": ID}),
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
        for half in [json!({"collection": "orders"}), json!({"id": ID})] {
            let fake = Fake::new(Vec::new());
            let refused = run_tool(&fake, LIST_APPROVALS, half.clone(), context(None)).await;
            assert_eq!(refused.structured["status"], 400, "{half}");
            assert!(fake.requests.lock().unwrap().is_empty());
        }
        let fake = Fake::new(vec![Ok(json!({"data": []}))]);
        run_tool(
            &fake,
            LIST_APPROVALS,
            json!({"collection": "orders", "id": ID}),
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
                .contains(&("filter[record][eq]".to_owned(), ID.to_owned()))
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
            json!({"parameters": {"n": 2}, "record": {"collection": "orders", "id": ID}}),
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
                "relationships": {"record": {"data": {"type": "orders", "id": ID}}}}})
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
        let answer = json!({"data": {"type": "module-action-calls", "id": ID, "attributes": {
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

    /// C11: the launch description, the trigger type's run input for a flow without a schema,
    /// and never the definition.
    #[tokio::test]
    async fn describe_flow_answers_the_launch_description() {
        let fake = Fake::new(vec![
            Ok(
                json!({"data": [{"type": "flows", "id": "f-1", "attributes": {
                "name": "alpha", "displayName": "Alpha", "description": "d", "active": true,
                "trigger": {"type": "manual", "config": {}}, "inputSchema": null}}]}),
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
        assert_eq!(result.structured["trigger"], json!({"type": "manual"}));
        assert_eq!(result.structured["inputSchema"], json!({"type": "object"}));
        assert!(result.structured.get("definition").is_none());
        let sent = fake.requests.lock().unwrap().clone();
        assert!(
            sent[0]
                .query
                .contains(&("filter[name][eq]".to_owned(), "alpha".to_owned()))
        );
        assert!(!sent[0].query.iter().any(|(_, v)| v.contains("definition")));
        assert_eq!(sent[1].segments, ["trigger-types"]);
    }

    /// C10: a tool the caller does not have is no tool (`-32602`).
    #[tokio::test]
    async fn a_member_has_no_flow_tool() {
        let member = automation(&[], &[], Limits::default());
        let fake = Fake::new(Vec::new());
        assert!(
            call(
                &member,
                &fake,
                RUN_FLOW,
                &json!({"flow": "alpha"}),
                context(None),
                &Metrics::global()
            )
            .await
            .is_none()
        );
        assert!(
            call(
                &member,
                &fake,
                "acme.refund",
                &json!({"parameters": {}}),
                context(None),
                &Metrics::global()
            )
            .await
            .is_none()
        );
    }
}
