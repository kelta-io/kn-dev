//! Streamable HTTP, stateless (kn-dev spec p5/14 C8, C9; MCP 2025-11-25 → Transports).
//!
//! The route `mcp` is an `sse` route. A `POST` carries one JSON-RPC message: a request is answered
//! `200 text/event-stream` with exactly one event `message`, after which the stream ends (the SDK
//! writes `: keep-alive` comments while the answer is computed); a notification or a response is
//! `202` with an empty body. `GET` is `405`: there is no server-initiated stream, no session and
//! no resumption. Every HTTP-level refusal carries a JSON-RPC error body with `id: null`.
//!
//! Nothing is kept between requests: each request reads the caller's catalog again with the call's
//! delegated token ([`crate::platform::Platform`]) and the install's settings from the call's
//! signed `route.settings`.

use std::sync::Arc;

use bytes::Bytes;
use futures::Stream;
use http::{Method, StatusCode};
use kn_module::routes::{RouteAnswer, RouteCall, RouteHeaders, SseEvent};
use serde_json::{Map, Value, json};
use tracing::Instrument as _;

use crate::automation::{self, AUTOMATION_TOOL_NAMES, Automation};
use crate::automation_tools;
use crate::catalog::{Catalog, Limits, TOOL_NAMES};
use crate::metrics::{Metrics, RequestOutcome, method_label};
use crate::operations::{self, Operations};
use crate::platform::{Api, ApiError, Platform};
use crate::resources::{self, ReadError};
use crate::tools;

/// The route key of `module-routes.json`.
pub const ROUTE: &str = "mcp";

/// The protocol versions served, newest first (C9).
pub const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// The newest: `initialize`'s answer to a version it does not serve.
pub const LATEST: &str = VERSIONS[0];
/// The version assumed when a request carries no `MCP-Protocol-Version` (MCP → Transports →
/// Protocol version header).
pub const ASSUMED: &str = "2025-03-26";
/// The request header of the negotiated version, forwarded by core as a declared
/// `requestHeaders` entry (C4).
pub const VERSION_HEADER: &str = "mcp-protocol-version";

/// JSON-RPC: invalid JSON.
pub const PARSE_ERROR: i64 = -32700;
/// JSON-RPC: not a valid request object.
pub const INVALID_REQUEST: i64 = -32600;
/// JSON-RPC: no such method.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC: invalid parameters (an unknown tool included).
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC: an internal error (the platform could not answer).
pub const INTERNAL_ERROR: i64 = -32603;
/// MCP: a resource that is not found.
pub const RESOURCE_NOT_FOUND: i64 = -32002;

const EVENT_STREAM: &str = "text/event-stream";

/// The packaged instructions (C17), used when the install's `instructions` is null.
pub const INSTRUCTIONS: &str = include_str!("../../../instructions.md");

/// What the instructions add when the operation tools may be cut (spec p8/05 C7).
pub const CUT_NOTE: &str = "\n\nThis install lists at most max-operation-tools operation tools: the list of tools named after API operations may be cut, in toolset order, then by name.";

/// The install's settings (C17), from the call's signed `route.settings`; a missing or
/// out-of-range value is its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `max-result-bytes`.
    pub max_result_bytes: usize,
    /// `max-collections`.
    pub max_collections: usize,
    /// `max-seed-records` (spec p5/15 C13).
    pub max_seed_records: usize,
    /// `instructions`.
    pub instructions: Option<String>,
    /// `max-flows` (spec p5/16 C9).
    pub max_flows: usize,
    /// `max-action-tools` (spec p5/16 C9).
    pub max_action_tools: usize,
    /// `max-wait-seconds` (spec p5/16 C9).
    pub max_wait_seconds: u64,
    /// `operation-toolsets` and `max-operation-tools` (spec p8/05 C7).
    pub operations: operations::Limits,
    /// `max-view-bytes` (kn-dev spec p8/08 R3, R19).
    pub max_view_bytes: usize,
    /// `max-listed-views` (kn-dev spec p8/10 R9): 0 turns `show_view`'s `view` off.
    pub max_listed_views: usize,
    /// The caller's workspace, from the route call (kn-dev spec p8/08 R4), not a module setting.
    pub workspace: Workspace,
}

/// Where the caller's workspace is (kn-dev spec p8/08 R4): `platform.public-base-url` without a
/// trailing slash, and the call's tenant slug. Empty when unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workspace {
    /// `platform.public-base-url`.
    pub origin: String,
    /// The tenant's slug.
    pub slug: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_result_bytes: 1_048_576,
            max_collections: 500,
            max_seed_records: crate::catalog::DEFAULT_MAX_SEED_RECORDS,
            instructions: None,
            max_flows: 500,
            max_action_tools: 50,
            max_wait_seconds: 30,
            operations: operations::Limits::default(),
            max_view_bytes: crate::view::DEFAULT_MAX_VIEW_BYTES,
            max_listed_views: crate::view::DEFAULT_MAX_LISTED_VIEWS,
            workspace: Workspace::default(),
        }
    }
}

impl Settings {
    /// The settings of `values` (the resolved object of `route.settings`).
    pub fn of(values: &Map<String, Value>) -> Self {
        let d = Self::default();
        let bounded = |key: &str, low: u64, high: u64, default: usize| {
            values
                .get(key)
                .and_then(Value::as_u64)
                .filter(|value| (low..=high).contains(value))
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(default)
        };
        Self {
            max_result_bytes: bounded("max-result-bytes", 65_536, 4_194_304, d.max_result_bytes),
            max_collections: bounded("max-collections", 1, 2_000, d.max_collections),
            max_seed_records: bounded("max-seed-records", 1, 1_000, d.max_seed_records),
            max_flows: bounded("max-flows", 1, 2_000, d.max_flows),
            max_action_tools: bounded("max-action-tools", 0, 200, d.max_action_tools),
            max_view_bytes: bounded("max-view-bytes", 4_096, 262_144, d.max_view_bytes),
            max_listed_views: bounded("max-listed-views", 0, 200, d.max_listed_views),
            workspace: Workspace::default(),
            max_wait_seconds: values
                .get("max-wait-seconds")
                .and_then(Value::as_u64)
                .filter(|value| *value <= 60)
                .unwrap_or(d.max_wait_seconds),
            operations: operations::Limits {
                toolsets: values
                    .get("operation-toolsets")
                    .and_then(Value::as_array)
                    .and_then(|names| {
                        names
                            .iter()
                            .map(|name| {
                                name.as_str()
                                    .filter(|name| {
                                        operations::TOOLSET_NAMES.iter().any(|t| t == name)
                                    })
                                    .map(str::to_owned)
                            })
                            .collect::<Option<Vec<String>>>()
                    })
                    .unwrap_or(d.operations.toolsets),
                max_operation_tools: bounded(
                    "max-operation-tools",
                    0,
                    200,
                    d.operations.max_operation_tools,
                ),
            },
            instructions: values
                .get("instructions")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty() && text.chars().count() <= 4_000)
                .map(str::to_owned),
        }
    }

    /// The catalog bounds.
    pub fn limits(&self) -> Limits {
        Limits {
            max_collections: self.max_collections,
            max_seed_records: self.max_seed_records,
        }
    }

    /// The bounds of spec p5/16's catalog.
    pub fn automation_limits(&self) -> automation::Limits {
        automation::Limits {
            max_flows: self.max_flows,
            max_action_tools: self.max_action_tools,
            max_wait_seconds: self.max_wait_seconds,
        }
    }

    /// The instructions `initialize` answers; when the enabled toolsets hold more operation tools
    /// than `max-operation-tools`, they say a caller's list may be cut (spec p8/05 C7).
    pub fn instructions(&self) -> String {
        let mut text = self
            .instructions
            .as_deref()
            .unwrap_or_else(|| INSTRUCTIONS.trim())
            .to_owned();
        if self.operations.may_cut() {
            text.push_str(CUT_NOTE);
        }
        text
    }
}

/// What the transport reads of a request.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The method.
    pub method: &'a Method,
    /// `Content-Type`.
    pub content_type: Option<&'a str>,
    /// `Accept`.
    pub accept: Option<&'a str>,
    /// `MCP-Protocol-Version`.
    pub protocol_version: Option<&'a str>,
    /// The body.
    pub body: &'a [u8],
}

/// One JSON-RPC request to answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Rpc {
    /// Its `id`.
    pub id: Value,
    /// Its `method`.
    pub method: String,
    /// Its `params` (an empty object when absent).
    pub params: Value,
    /// The protocol version of the request: the header's, else [`ASSUMED`].
    pub version: &'static str,
}

/// What a request becomes before any platform call.
#[derive(Clone, Debug, PartialEq)]
pub enum Parsed {
    /// An HTTP refusal: the status and its JSON-RPC error body.
    Refused(StatusCode, Value),
    /// A notification or a response: `202`, empty.
    Accepted(String),
    /// A request to answer on the event stream.
    Call(Rpc),
}

/// A JSON-RPC error response.
pub fn rpc_error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({"code": code, "message": message});
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn refused(status: StatusCode, code: i64, message: &str) -> Parsed {
    Parsed::Refused(status, rpc_error(Value::Null, code, message, None))
}

/// A media type's essence: type and subtype, lower case.
fn essence(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// Whether `accept` lists the event stream (or a range that covers it).
pub fn accepts_event_stream(accept: Option<&str>) -> bool {
    accept.is_some_and(|accept| {
        accept.split(',').any(|range| {
            let mut parts = range.split(';');
            let media = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
            let refused = parts.any(|p| {
                let p = p.trim().to_ascii_lowercase();
                p == "q=0" || p == "q=0.0" || p == "q=0.00" || p == "q=0.000"
            });
            !refused && matches!(media.as_str(), EVENT_STREAM | "text/*" | "*/*")
        })
    })
}

/// A `MCP-Protocol-Version` this server does not serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedVersion;

/// The version a request names: `Ok(None)` without the header, `Err` for one this server does
/// not serve.
///
/// # Errors
/// [`UnsupportedVersion`].
pub fn version_of(header: Option<&str>) -> Result<Option<&'static str>, UnsupportedVersion> {
    match header.map(str::trim) {
        None => Ok(None),
        Some(value) => VERSIONS
            .iter()
            .find(|v| **v == value)
            .copied()
            .map(Some)
            .ok_or(UnsupportedVersion),
    }
}

/// C8, C9: the HTTP rules, then the message, in that order: `405`, `406`, `415`, the version
/// header, then the body (`-32700`, `-32600`).
pub fn parse(request: Request<'_>) -> Parsed {
    if request.method != Method::POST {
        return refused(
            StatusCode::METHOD_NOT_ALLOWED,
            INVALID_REQUEST,
            "Method not allowed: this server opens no stream; POST one JSON-RPC message",
        );
    }
    if !accepts_event_stream(request.accept) {
        return refused(
            StatusCode::NOT_ACCEPTABLE,
            INVALID_REQUEST,
            "Not acceptable: Accept must list text/event-stream",
        );
    }
    if !request.body.is_empty() || request.content_type.is_some() {
        let json = request
            .content_type
            .map(essence)
            .is_some_and(|essence| essence == "application/json");
        if !json {
            return refused(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                INVALID_REQUEST,
                "Unsupported media type: the body is application/json",
            );
        }
    }
    let Ok(version) = version_of(request.protocol_version) else {
        return refused(
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
            "Unsupported MCP-Protocol-Version",
        );
    };
    if request.body.iter().all(u8::is_ascii_whitespace) {
        return refused(
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
            "Invalid request: the body is empty",
        );
    }
    let Ok(message) = serde_json::from_slice::<Value>(request.body) else {
        return refused(StatusCode::BAD_REQUEST, PARSE_ERROR, "Parse error");
    };
    let Value::Object(message) = message else {
        return refused(
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
            "Invalid request: one JSON-RPC message, never a batch",
        );
    };
    classify(&message, version.unwrap_or(ASSUMED))
}

/// A request, a notification or a response of JSON-RPC 2.0, else `-32600`.
fn classify(message: &Map<String, Value>, version: &'static str) -> Parsed {
    let invalid = || refused(StatusCode::BAD_REQUEST, INVALID_REQUEST, "Invalid request");
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid();
    }
    let id = message.get("id");
    let id_ok = |id: &Value| id.is_string() || id.is_i64() || id.is_u64();
    match message.get("method") {
        Some(Value::String(method)) => {
            let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
            if !params.is_object() {
                return invalid();
            }
            match id {
                None => Parsed::Accepted(method.clone()),
                Some(id) if id_ok(id) => Parsed::Call(Rpc {
                    id: id.clone(),
                    method: method.clone(),
                    params,
                    version,
                }),
                Some(_) => invalid(),
            }
        }
        Some(_) => invalid(),
        None => {
            let response = message.contains_key("result") ^ message.contains_key("error");
            if response && id.is_some_and(|id| id_ok(id) || id.is_null()) {
                Parsed::Accepted("response".to_owned())
            } else {
                invalid()
            }
        }
    }
}

/// The MCP endpoint's handlers.
#[derive(Clone)]
pub struct Mcp {
    version: Arc<str>,
    metrics: Metrics,
    origin: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

impl Default for Mcp {
    fn default() -> Self {
        Self::new(env!("CARGO_PKG_VERSION"))
    }
}

impl Mcp {
    /// The handlers of this build (`version`: the module version, `serverInfo.version`).
    pub fn new(version: &str) -> Self {
        Self {
            version: Arc::from(version),
            metrics: Metrics::global(),
            origin: Arc::new(|| None),
        }
    }

    /// These handlers with `origin`, read at each call: `platform.public-base-url`, the
    /// workspace link of a view (kn-dev spec p8/08 R4).
    #[must_use]
    pub fn with_origin(
        mut self,
        origin: impl Fn() -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.origin = Arc::new(origin);
        self
    }

    /// Registers the route [`ROUTE`] (an `sse` route) on `builder`.
    pub fn register(self, builder: kn_module::Builder) -> kn_module::Builder {
        builder.sse(ROUTE, move |call| {
            let mcp = self.clone();
            async move { mcp.serve(call) }
        })
    }

    /// One route call: a refusal or a `202` as a plain answer, a request as a one-event stream.
    ///
    /// # Errors
    /// The plain answer (boxed, as the SDK's `sse` handler takes it).
    pub fn serve(
        &self,
        call: RouteCall,
    ) -> Result<impl Stream<Item = SseEvent> + Send + use<>, Box<RouteAnswer>> {
        let (content_type, accept, protocol_version) = headers_of(&call);
        let parsed = parse(Request {
            method: call.method(),
            content_type: content_type.as_deref(),
            accept: accept.as_deref(),
            protocol_version: protocol_version.as_deref(),
            body: call.body(),
        });
        let rpc = match parsed {
            Parsed::Refused(status, body) => {
                self.metrics.request("refused", RequestOutcome::Refused);
                // The reason is one of `parse`'s fixed messages, never the caller's input.
                let reason = body.pointer("/error/message").and_then(|m| m.as_str());
                tracing::info!(status = status.as_u16(), reason, "mcp request refused");
                return Err(Box::new(RouteAnswer::json(status, &body)));
            }
            Parsed::Accepted(method) => {
                self.metrics.request(&method, RequestOutcome::Accepted);
                tracing::info!(mcp.method = method_label(&method), "mcp message accepted");
                let mut answer = RouteAnswer::empty(StatusCode::ACCEPTED);
                answer.content_type = Some(EVENT_STREAM.to_owned());
                return Err(Box::new(answer));
            }
            Parsed::Call(rpc) => rpc,
        };
        let mut settings = Settings::of(call.settings());
        settings.workspace = Workspace {
            origin: (self.origin)()
                .map(|origin| origin.trim_end_matches('/').to_owned())
                .unwrap_or_default(),
            slug: call.tenant_slug().unwrap_or_default().to_owned(),
        };
        let deadline = call.deadline().map(|deadline| {
            tokio::time::Instant::now()
                + deadline.saturating_duration_since(std::time::Instant::now())
        });
        let (version, metrics) = (self.version.clone(), self.metrics.clone());
        let label = method_label(&rpc.method);
        let span = tracing::info_span!(
            "mcp.request",
            mcp.method = label,
            mcp.tool = tracing::field::Empty,
            mcp.operation = tracing::field::Empty
        );
        Ok(futures::stream::once(
            async move {
                let api: Box<dyn Api + '_> = match call.platform() {
                    Some(client) => Box::new(Platform(client)),
                    None => Box::new(NoPlatform),
                };
                let started = std::time::Instant::now();
                let response =
                    answer(&rpc, api.as_ref(), &settings, &version, &metrics, deadline).await;
                drop(api);
                let error_code = response.pointer("/error/code").and_then(Value::as_i64);
                let outcome = if error_code.is_some() {
                    RequestOutcome::RpcError
                } else {
                    RequestOutcome::Ok
                };
                // The route's own log line ends when the stream opens; this one ends with the
                // answer, inside the span that names the method and the tool. The error's code
                // only: its message may carry the platform's detail.
                tracing::info!(
                    duration_ms = started.elapsed().as_secs_f64() * 1000.0,
                    outcome = outcome.label(),
                    error_code,
                    "mcp request answered"
                );
                metrics.request(&rpc.method, outcome);
                drop(call);
                SseEvent {
                    event: Some("message".to_owned()),
                    data: response.to_string(),
                    ..SseEvent::default()
                }
            }
            .instrument(span),
        ))
    }
}

/// A call without a platform client (no token: never on an acting `sse` call): every platform
/// request is unavailable.
struct NoPlatform;

impl Api for NoPlatform {
    fn send<'a>(
        &'a self,
        _call: crate::platform::ApiCall,
    ) -> futures::future::BoxFuture<'a, Result<Value, ApiError>> {
        Box::pin(async { Err(ApiError::Unavailable) })
    }
}

/// `Content-Type`, `Accept` and `MCP-Protocol-Version` of a call. A `required` route's headers
/// are the ones core forwards (spec p4/06 C14) plus the route's declared `requestHeaders` (C4).
fn headers_of(call: &RouteCall) -> (Option<String>, Option<String>, Option<String>) {
    match call.headers() {
        RouteHeaders::Allowed(allowed) => (
            allowed.content_type.clone(),
            allowed.accept.clone(),
            allowed.declared(VERSION_HEADER).map(str::to_owned),
        ),
        RouteHeaders::Untrusted(headers) => {
            let text = |name: &str| {
                headers
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            (text("content-type"), text("accept"), text(VERSION_HEADER))
        }
    }
}

/// The caller's whole catalog: the record tools', spec p5/16's and spec p8/05's operation tools
/// (which need no read of their own: the gates read the permissions the record catalog read).
async fn catalogs(
    api: &dyn Api,
    settings: &Settings,
    metrics: &Metrics,
) -> Result<(Catalog, Automation, Operations), ApiError> {
    let started = std::time::Instant::now();
    let catalog = Catalog::read(api, settings.limits(), metrics).await?;
    let automation = Automation::read(api, &catalog, settings.automation_limits()).await?;
    let operations = Operations::of(&catalog, &settings.operations);
    // Every `tools/list` and `tools/call` pays for these reads: their time is the floor of each.
    tracing::info!(
        duration_ms = started.elapsed().as_secs_f64() * 1000.0,
        collections = catalog.collections().len(),
        "mcp catalog read"
    );
    Ok((catalog, automation, operations))
}

/// The JSON-RPC response of `rpc`, as the caller. `deadline` is the route call's (spec p5/14
/// C18), when it has one.
pub async fn answer(
    rpc: &Rpc,
    api: &dyn Api,
    settings: &Settings,
    version: &str,
    metrics: &Metrics,
    deadline: Option<tokio::time::Instant>,
) -> Value {
    let id = rpc.id.clone();
    let result = match rpc.method.as_str() {
        "initialize" => Ok(initialize(&rpc.params, settings, version)),
        "ping" => Ok(json!({})),
        "tools/list" => match catalogs(api, settings, metrics).await {
            // The hand-written tools, then the action tools, then the operation tools by toolset
            // and name (spec p8/05 C7).
            Ok((catalog, automation, operations)) => {
                let mut tools = catalog.tools();
                // Kn-dev spec p8/08 C5: the view tools follow the record and config tools. Kn-dev
                // spec p8/10 R9: the offered views are read here, only for a caller who gets them.
                let saved = if crate::view::listed(&catalog) {
                    crate::view::saved_views(api, settings.max_listed_views).await
                } else {
                    None
                };
                tools.extend(crate::view::tools(&catalog, saved.as_ref()));
                tools.extend(automation.tools());
                tools.extend(operations.tools());
                Ok(json!({"tools": tools}))
            }
            Err(error) => Err(platform(&error)),
        },
        "tools/call" => tools_call(&rpc.params, api, settings, metrics, deadline).await,
        "resources/list" => Ok(json!({"resources": resources::list()})),
        "resources/templates/list" => Ok(json!({"resourceTemplates": resources::templates()})),
        "resources/read" => match rpc.params.get("uri").and_then(Value::as_str) {
            None => Err((
                INVALID_PARAMS,
                "Invalid params: uri is required".to_owned(),
                None,
            )),
            Some(uri) => match resources::read(uri, api, settings.limits(), metrics).await {
                Ok(contents) => Ok(contents),
                Err(ReadError::NotFound) => Err((
                    RESOURCE_NOT_FOUND,
                    "Resource not found".to_owned(),
                    Some(json!({"uri": uri})),
                )),
                Err(ReadError::Platform(error)) => Err(platform(&error)),
            },
        },
        _ => Err((METHOD_NOT_FOUND, "Method not found".to_owned(), None)),
    };
    match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message, data)) => rpc_error(id, code, &message, data),
    }
}

type RpcFailure = (i64, String, Option<Value>);

/// The JSON-RPC error of a request the platform could not answer: its status, never its body.
fn platform(error: &ApiError) -> RpcFailure {
    let status = match error {
        ApiError::Api { status, .. } => status.as_u16(),
        ApiError::Timeout => 504,
        ApiError::TooLarge => 413,
        ApiError::Unavailable | ApiError::Answer => 502,
    };
    (
        INTERNAL_ERROR,
        "The platform could not answer".to_owned(),
        Some(json!({"status": status})),
    )
}

/// `initialize` (C9): the requested version when served, else [`LATEST`].
fn initialize(params: &Value, settings: &Settings, version: &str) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let negotiated = requested
        .and_then(|requested| VERSIONS.iter().find(|v| **v == requested))
        .copied()
        .unwrap_or(LATEST);
    json!({
        "protocolVersion": negotiated,
        "capabilities": {
            "tools": {"listChanged": false},
            "resources": {"subscribe": false, "listChanged": false}
        },
        "serverInfo": {"name": "kn-mcp", "title": "Kelta MCP", "version": version},
        "instructions": settings.instructions(),
    })
}

async fn tools_call(
    params: &Value,
    api: &dyn Api,
    settings: &Settings,
    metrics: &Metrics,
    deadline: Option<tokio::time::Instant>,
) -> Result<Value, RpcFailure> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((
            INVALID_PARAMS,
            "Invalid params: name is required".to_owned(),
            None,
        ));
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err((
            INVALID_PARAMS,
            "Invalid params: arguments is an object".to_owned(),
            None,
        ));
    }
    let unknown = || (INVALID_PARAMS, "Unknown tool".to_owned(), None);
    // Spec p5/16 C19: a module-action tool's span and metrics name `module_action`, never its key.
    let label = TOOL_NAMES
        .iter()
        .chain(crate::view::VIEW_TOOL_NAMES.iter())
        .chain(AUTOMATION_TOOL_NAMES.iter())
        .copied()
        .find(|t| *t == name)
        .or_else(|| automation::is_action_name(name).then_some(automation::MODULE_ACTION))
        // Spec p8/05 C12: an operation tool labels with its toolset, `operation:<toolset>`.
        .or_else(|| {
            operations::generated(name)
                .or_else(|| operations::draft(name))
                .map(|op| operations::label_of(op.toolset.as_deref().unwrap_or_default()))
        });
    let Some(label) = label else {
        return Err(unknown());
    };
    tracing::Span::current().record("mcp.tool", label);
    // Kn-dev spec p8/08 R16a: the relay reads only the definitions and the permissions.
    if name == crate::view::VIEW_REQUEST {
        let catalog = Catalog::read_records(api, settings.limits(), metrics)
            .await
            .map_err(|error| platform(&error))?;
        if !crate::view::listed(&catalog) {
            return Err(unknown());
        }
        let operations = Operations::of(&catalog, &settings.operations);
        let result = crate::view::relay(
            &catalog,
            &operations,
            api,
            &arguments,
            settings.max_result_bytes,
            deadline,
            metrics,
        )
        .await;
        return Ok(result.to_json());
    }
    // Spec p5/14 C11: a record tool that names a collection reads that collection's definition
    // and the permissions only. A collection the tool's enum does not then hold falls through to
    // the whole catalog, so a refusal names the same enum as before.
    if let Some(collection) = narrow_collection(name, &arguments) {
        let catalog = Catalog::read_one(api, settings.limits(), metrics, collection)
            .await
            .map_err(|error| platform(&error))?;
        if catalog.enum_of(name).contains(&collection) {
            return tools::call(
                &catalog,
                api,
                name,
                &arguments,
                settings.max_result_bytes,
                metrics,
            )
            .await
            .map(|result| result.to_json())
            .ok_or_else(unknown);
        }
    }
    // Spec p5/16 C10: the catalog is rebuilt first, so a lost tool is unknown.
    let (catalog, automation, operations) = catalogs(api, settings, metrics)
        .await
        .map_err(|error| platform(&error))?;
    if name == crate::view::SHOW_VIEW {
        if !crate::view::listed(&catalog) {
            return Err(unknown());
        }
        let started = std::time::Instant::now();
        let result = crate::view::show_view(
            &catalog,
            api,
            &arguments,
            (settings.max_view_bytes, settings.max_result_bytes),
            &settings.workspace,
            metrics,
        )
        .await;
        metrics.tool_call(crate::view::SHOW_VIEW, result.outcome, started.elapsed());
        return Ok(result.to_json());
    }
    if name == crate::view::SHOW_RECORD {
        if !crate::view::listed(&catalog) {
            return Err(unknown());
        }
        let started = std::time::Instant::now();
        let result = crate::view::show_record(
            &catalog,
            api,
            &arguments,
            settings.max_result_bytes,
            &settings.workspace,
            metrics,
        )
        .await;
        metrics.tool_call(crate::view::SHOW_RECORD, result.outcome, started.elapsed());
        return Ok(result.to_json());
    }
    let result = if let Some(tool) = TOOL_NAMES.iter().copied().find(|t| *t == name) {
        tools::call(
            &catalog,
            api,
            tool,
            &arguments,
            settings.max_result_bytes,
            metrics,
        )
        .await
    } else if operations::generated(name).is_some() || operations::draft(name).is_some() {
        operations::call(
            &operations,
            api,
            name,
            &arguments,
            settings.max_result_bytes,
            metrics,
        )
        .await
    } else {
        automation_tools::call(
            &automation,
            api,
            name,
            &arguments,
            automation_tools::Call {
                max_bytes: settings.max_result_bytes,
                deadline,
            },
            metrics,
        )
        .await
    };
    result.map(|result| result.to_json()).ok_or_else(unknown)
}

/// The record tools whose call needs the definition of the one collection it names (spec p5/14
/// C11): every other tool reads the whole catalog.
const NARROW_TOOLS: [&str; 6] = [
    crate::catalog::DESCRIBE_COLLECTION,
    crate::catalog::LIST_RECORDS,
    crate::catalog::GET_RECORD,
    crate::catalog::CREATE_RECORD,
    crate::catalog::UPDATE_RECORD,
    crate::catalog::DELETE_RECORD,
];

/// The collection a narrow call reads: the `collection` argument of a [`NARROW_TOOLS`] call.
fn narrow_collection<'a>(tool: &str, arguments: &'a Value) -> Option<&'a str> {
    NARROW_TOOLS
        .contains(&tool)
        .then(|| arguments.get("collection").and_then(Value::as_str))
        .flatten()
        .filter(|collection| !collection.is_empty())
}

/// The bytes of one `message` event (what the stream sends for `response`).
pub fn event_bytes(response: &Value) -> Bytes {
    Bytes::from(format!("event: message\ndata: {response}\n\n"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::tools::tests::Fake;

    const ACCEPT: &str = "application/json, text/event-stream";

    fn post<'a>(body: &'a [u8], version: Option<&'a str>) -> Request<'a> {
        Request {
            method: &Method::POST,
            content_type: Some("application/json"),
            accept: Some(ACCEPT),
            protocol_version: version,
            body,
        }
    }

    fn status_and_code(parsed: &Parsed) -> (StatusCode, i64) {
        match parsed {
            Parsed::Refused(status, body) => (*status, body["error"]["code"].as_i64().unwrap()),
            other => panic!("not refused: {other:?}"),
        }
    }

    async fn answered(method: &str, params: Value) -> Value {
        let rpc = Rpc {
            id: json!(7),
            method: method.to_owned(),
            params,
            version: LATEST,
        };
        answer(
            &rpc,
            &Fake::new(Vec::new()),
            &Settings::default(),
            "1.1.0",
            &Metrics::global(),
            None,
        )
        .await
    }

    /// Spec p5/14 C9, kept by kn-dev spec p8/07 C19 and C20: the catalog never announces a change
    /// (`listChanged` false and no list-changed notification: kn-mcp keeps no stream), and
    /// `prompts` is not a capability.
    #[test]
    fn capabilities_list_changed_false() {
        let answer = initialize(&json!({}), &Settings::default(), "0.0.0");
        let capabilities = &answer["capabilities"];
        assert_eq!(capabilities["tools"]["listChanged"], false);
        assert_eq!(capabilities["resources"]["listChanged"], false);
        assert!(capabilities.get("prompts").is_none());
        assert!(
            !include_str!("transport.rs").contains(concat!("notifications/tools/", "list_changed"))
        );
    }

    /// C9: `initialize` answers the requested version when served, else the newest.
    #[tokio::test]
    async fn version_negotiation() {
        for version in VERSIONS {
            let response = answered("initialize", json!({"protocolVersion": version})).await;
            assert_eq!(response["result"]["protocolVersion"], version);
        }
        let response = answered("initialize", json!({"protocolVersion": "1999-01-01"})).await;
        assert_eq!(response["result"]["protocolVersion"], LATEST);
        assert_eq!(
            response["result"]["capabilities"],
            json!({"tools": {"listChanged": false}, "resources": {"subscribe": false, "listChanged": false}})
        );
        assert_eq!(response["result"]["serverInfo"]["name"], "kn-mcp");
        assert_eq!(response["result"]["serverInfo"]["version"], "1.1.0");
        assert_eq!(response["id"], 7);
        assert!(
            !response["result"]["instructions"]
                .as_str()
                .unwrap()
                .is_empty()
        );
    }

    /// C9: without the header a request is `2025-03-26`'s.
    #[test]
    fn absent_header_assumes_2025_03_26() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        match parse(post(body, None)) {
            Parsed::Call(rpc) => assert_eq!(rpc.version, ASSUMED),
            other => panic!("{other:?}"),
        }
        match parse(post(body, Some("2025-06-18"))) {
            Parsed::Call(rpc) => assert_eq!(rpc.version, "2025-06-18"),
            other => panic!("{other:?}"),
        }
    }

    /// C9: an unsupported header is `400 -32600`; a notification and a response are `202`; an
    /// unknown method is `-32601`; `ping` is `{}`.
    #[tokio::test]
    async fn header_rules() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        assert_eq!(
            status_and_code(&parse(post(body, Some("1999-01-01")))),
            (StatusCode::BAD_REQUEST, INVALID_REQUEST)
        );
        assert_eq!(
            parse(post(
                br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                Some(LATEST)
            )),
            Parsed::Accepted("notifications/initialized".to_owned())
        );
        assert_eq!(
            parse(post(
                br#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
                Some(LATEST)
            )),
            Parsed::Accepted("response".to_owned())
        );
        assert_eq!(answered("ping", json!({})).await["result"], json!({}));
        assert_eq!(
            answered("prompts/list", json!({})).await["error"]["code"],
            METHOD_NOT_FOUND
        );
        let unknown = answered(
            "tools/call",
            json!({"name": "no_such_tool", "arguments": {}}),
        )
        .await;
        assert_eq!(unknown["error"]["code"], INVALID_PARAMS);
    }

    /// C9: a batch is refused in every version.
    #[test]
    fn batch_refused() {
        for version in VERSIONS {
            let parsed = parse(post(
                br#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
                Some(version),
            ));
            assert_eq!(
                status_and_code(&parsed),
                (StatusCode::BAD_REQUEST, INVALID_REQUEST)
            );
        }
    }

    /// C8, C9: `405`, `406`, malformed JSON, an empty body, a non-message; every refusal's body is
    /// a JSON-RPC error with `id: null`.
    #[test]
    fn http_refusals() {
        let ping = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let get = Request {
            method: &Method::GET,
            ..post(b"", None)
        };
        assert_eq!(
            status_and_code(&parse(get)).0,
            StatusCode::METHOD_NOT_ALLOWED
        );
        for accept in [
            None,
            Some("application/json"),
            Some("text/event-stream;q=0"),
        ] {
            let request = Request {
                accept,
                ..post(ping, None)
            };
            assert_eq!(
                status_and_code(&parse(request)).0,
                StatusCode::NOT_ACCEPTABLE,
                "{accept:?}"
            );
        }
        for accept in [
            "*/*",
            "text/event-stream",
            "text/*",
            "application/json, text/event-stream",
        ] {
            let request = Request {
                accept: Some(accept),
                ..post(ping, None)
            };
            assert!(matches!(parse(request), Parsed::Call(_)), "{accept}");
        }
        assert_eq!(
            status_and_code(&parse(post(br#"{"jsonrpc": "2.0", "id": 1,"#, None))),
            (StatusCode::BAD_REQUEST, PARSE_ERROR)
        );
        assert_eq!(
            status_and_code(&parse(post(b"", None))),
            (StatusCode::BAD_REQUEST, INVALID_REQUEST)
        );
        for body in [
            &br#""ping""#[..],
            br#"{"id":1,"method":"ping"}"#,
            br#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            br#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
            br#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#,
            br#"{"jsonrpc":"2.0","id":1}"#,
        ] {
            assert_eq!(
                status_and_code(&parse(post(body, None))),
                (StatusCode::BAD_REQUEST, INVALID_REQUEST),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
        match parse(post(b"[]", None)) {
            Parsed::Refused(_, body) => assert_eq!(body["id"], Value::Null),
            other => panic!("{other:?}"),
        }
    }

    /// C9: a body that is not `application/json` is `415`.
    #[test]
    fn content_type_not_json_is_415() {
        let ping = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        for content_type in [
            Some("text/plain"),
            None,
            Some("application/x-www-form-urlencoded"),
        ] {
            let request = Request {
                content_type,
                ..post(ping, None)
            };
            assert_eq!(
                status_and_code(&parse(request)),
                (StatusCode::UNSUPPORTED_MEDIA_TYPE, INVALID_REQUEST),
                "{content_type:?}"
            );
        }
        let charset = Request {
            content_type: Some("application/json; charset=utf-8"),
            ..post(ping, None)
        };
        assert!(matches!(parse(charset), Parsed::Call(_)));
    }

    /// C17: settings outside their range are their defaults, and null instructions are the
    /// packaged ones.
    #[test]
    fn settings_read_from_the_route_claim() {
        let values: Map<String, Value> = serde_json::from_value(json!({
            "max-result-bytes": 65536,
            "max-collections": 0,
            "instructions": null
        }))
        .unwrap();
        let settings = Settings::of(&values);
        assert_eq!(settings.max_result_bytes, 65_536);
        assert_eq!(settings.max_collections, 500);
        // Spec p8/06 R17: with every toolset kept, the default bound may cut, and says so.
        assert_eq!(
            settings.instructions(),
            format!("{}{CUT_NOTE}", INSTRUCTIONS.trim())
        );
        let own: Map<String, Value> =
            serde_json::from_value(json!({"instructions": "Be brief."})).unwrap();
        assert_eq!(
            Settings::of(&own).instructions(),
            format!("Be brief.{CUT_NOTE}")
        );
        // Spec p8/05 C7: the toolsets and the bound; an unknown toolset keeps the default; a cut
        // list is said in the instructions.
        let tight: Map<String, Value> =
            serde_json::from_value(json!({"operation-toolsets": ["me"], "max-operation-tools": 2}))
                .unwrap();
        let tight = Settings::of(&tight);
        assert_eq!(tight.operations.toolsets, ["me"]);
        assert_eq!(tight.operations.max_operation_tools, 2);
        assert!(tight.instructions().ends_with(CUT_NOTE));
        let unknown: Map<String, Value> =
            serde_json::from_value(json!({"operation-toolsets": ["me", "nope"]})).unwrap();
        assert_eq!(
            Settings::of(&unknown).operations,
            operations::Limits::default()
        );
    }

    #[tokio::test]
    async fn resources_and_tools_answer_through_the_platform() {
        let listed = answered("resources/list", json!({})).await;
        assert!(listed["result"]["resources"].as_array().unwrap().len() >= 4);
        let templates = answered("resources/templates/list", json!({})).await;
        assert_eq!(
            templates["result"]["resourceTemplates"][0]["uriTemplate"],
            "kn://collections/{name}"
        );
        let missing = answered("resources/read", json!({"uri": "kn://docs/none"})).await;
        assert_eq!(missing["error"]["code"], RESOURCE_NOT_FOUND);
        let tools = answered("tools/list", json!({})).await;
        assert_eq!(tools["result"]["tools"][0]["name"], "list_collections");
        assert_eq!(
            event_bytes(&json!({"a": 1})),
            Bytes::from_static(b"event: message\ndata: {\"a\":1}\n\n")
        );
    }

    /// Spec p5/16 C10: each `tools/call` rebuilds the catalog first, so a tool the caller has
    /// lost (a revoked `MANAGE_WORKFLOWS`, a removed action) is `-32602`, as an unknown tool is,
    /// and nothing is sent for it.
    #[tokio::test]
    async fn a_lost_tool_is_32602() {
        let reads = || {
            vec![
                Ok(json!({"data": []})),
                Ok(
                    json!({"data": {"attributes": {"systemPermissions": {}, "objectPermissions": {}}}}),
                ),
                Ok(json!({"data": {"type": "users", "id": "u-1"}})),
                Ok(json!({"data": []})),
            ]
        };
        for (name, arguments) in [
            ("run_flow", json!({"flow": "alpha"})),
            ("acme.refund", json!({"parameters": {}})),
            ("no_such_tool", json!({})),
        ] {
            let fake = Fake::new(reads());
            let rpc = Rpc {
                id: json!(1),
                method: "tools/call".to_owned(),
                params: json!({"name": name, "arguments": arguments}),
                version: LATEST,
            };
            let response = answer(
                &rpc,
                &fake,
                &Settings::default(),
                "1.1.0",
                &Metrics::global(),
                None,
            )
            .await;
            assert_eq!(
                response["error"]["code"], INVALID_PARAMS,
                "{name}: {response}"
            );
            let sent = fake.requests.lock().unwrap().clone();
            assert!(
                sent.iter().all(|call| call.method == Method::GET),
                "{name}: {sent:?}"
            );
        }
    }

    fn call_rpc(name: &str, arguments: Value) -> Rpc {
        Rpc {
            id: json!(1),
            method: "tools/call".to_owned(),
            params: json!({"name": name, "arguments": arguments}),
            version: LATEST,
        }
    }

    fn orders_definition() -> Value {
        crate::catalog::tests::definition(
            "orders",
            false,
            json!({"properties": {"title": {"type": "string"}}}),
        )
    }

    fn orders_permissions(edit: bool) -> Value {
        json!({"data": {"attributes": {"systemPermissions": {}, "objectPermissions": {
            "orders": {"canRead": true, "canCreate": false, "canEdit": edit, "canDelete": false},
            "notes": {"canRead": true, "canCreate": true, "canEdit": true, "canDelete": true}
        }}}})
    }

    /// Spec p5/14 C11: a record tool that names a collection reads that one definition
    /// (`filter[name]`) and the permissions, then sends its request: no other catalog read.
    #[tokio::test]
    async fn a_record_call_reads_only_its_collection() {
        let fake = Fake::new(vec![
            Ok(json!({"data": [orders_definition()]})),
            Ok(orders_permissions(false)),
            Ok(json!({"data": {"type": "orders", "id": "o-1", "attributes": {"title": "A"}}})),
        ]);
        let response = answer(
            &call_rpc("get_record", json!({"collection": "orders", "id": "o-1"})),
            &fake,
            &Settings::default(),
            "1.1.0",
            &Metrics::global(),
            None,
        )
        .await;
        assert!(response.get("error").is_none(), "{response}");
        let sent = fake.requests.lock().unwrap().clone();
        let paths: Vec<String> = sent.iter().map(|call| call.segments.join("/")).collect();
        assert_eq!(
            paths,
            ["collection-definitions", "me/permissions", "orders/o-1"]
        );
        assert!(
            sent[0]
                .query
                .contains(&("filter[name]".to_owned(), "orders".to_owned())),
            "{:?}",
            sent[0].query
        );
    }

    /// Spec p5/14 C11: when the tool's enum does not hold the named collection after the narrow
    /// read (here: readable, not editable), the call reads the whole catalog, so its refusal is
    /// the one a whole catalog gives, and nothing is written.
    #[tokio::test]
    async fn a_collection_the_tool_does_not_take_reads_the_whole_catalog() {
        let notes = crate::catalog::tests::definition(
            "notes",
            false,
            json!({"properties": {"body": {"type": "string"}}}),
        );
        let fake = Fake::new(vec![
            Ok(json!({"data": [orders_definition()]})),
            Ok(orders_permissions(false)),
            Ok(json!({"data": [notes, orders_definition()]})),
            Ok(orders_permissions(false)),
        ]);
        let response = answer(
            &call_rpc(
                "update_record",
                json!({"collection": "orders", "id": "o-1", "attributes": {"title": "B"}}),
            ),
            &fake,
            &Settings::default(),
            "1.1.0",
            &Metrics::global(),
            None,
        )
        .await;
        let sent = fake.requests.lock().unwrap().clone();
        assert!(
            sent.iter().all(|call| call.method == Method::GET),
            "{sent:?}"
        );
        let whole = &sent[2];
        assert_eq!(whole.segments, ["collection-definitions"]);
        assert!(
            !whole.query.iter().any(|(key, _)| key == "filter[name]"),
            "{:?}",
            whole.query
        );
        let text = response.to_string();
        assert!(text.contains("notes"), "the whole catalog's enum: {text}");
    }

    /// C8: while a request waits on the platform, the SDK writes `: keep-alive` comments every
    /// `KN_MODULE_SSE_KEEPALIVE_MS` before the one `message` event: kn-mcp returns its stream at
    /// once and keeps no keep-alive of its own.
    #[tokio::test]
    async fn keepalive_uses_the_sdk_setting() {
        use crate::route_harness::{Harness, message_of};
        let harness = Harness::start(1000, std::time::Duration::from_millis(1300)).await;
        let answer = harness
            .post(
                &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
                None,
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK);
        let text = std::str::from_utf8(&answer.body).unwrap();
        let (before, after) = text
            .split_once("event: message")
            .expect("one message event");
        assert!(before.contains(": keep-alive"), "{text:?}");
        assert!(!after.contains("event: message"), "{text:?}");
        assert_eq!(message_of(&answer)["id"], 1);
        assert!(harness.api_requests() >= 1);
    }
}
