//! Streamable HTTP, stateless (kn-dev spec p5/14 C8, C9; MCP 2025-11-25 → Transports), in two
//! protocol eras on one endpoint (kn-dev spec p8/12): a request that declares `2026-07-28` is
//! served by that revision's rules (no handshake, `server/discover`, the routing headers,
//! `resultType`, the cache hints), every other request as the 2025 revisions serve it.
//!
//! The route `mcp` is an `sse` route. A `POST` carries one JSON-RPC message: a request is answered
//! `200 text/event-stream` with one event `message` (two for `subscriptions/listen`: its
//! acknowledgement, then its result), after which the stream ends (the SDK writes `: keep-alive`
//! comments while the answer is computed); a notification or a response is `202` with an empty
//! body. `GET` is `405`: there is no server-initiated stream, no session and no resumption. Every
//! HTTP-level refusal carries a JSON-RPC error body.
//!
//! Nothing is kept between requests: each request reads the caller's catalog again with the call's
//! delegated token ([`crate::platform::Platform`]) and the install's settings from the call's
//! signed `route.settings`.

use std::sync::Arc;

use bytes::Bytes;
use futures::{Stream, StreamExt as _};
use http::{Method, StatusCode};
use kn_module::routes::{RouteAnswer, RouteCall, RouteHeaders, SseEvent};
use kn_module::{Busy, InFlight};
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

/// Every protocol version served, newest first (kn-dev spec p8/12 C1).
pub const VERSIONS: [&str; 4] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"];
/// The 2025 versions, which `initialize` negotiates over (kn-dev spec p8/12 C1, R1).
pub const LEGACY_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// The one version of the 2026 era: no handshake, declared on every request.
pub const MODERN: &str = VERSIONS[0];
/// The newest legacy version: `initialize`'s answer to a version it does not serve. Never
/// [`MODERN`], which has no handshake.
pub const LATEST: &str = LEGACY_VERSIONS[0];
/// The version assumed when a 2025-era request carries no `MCP-Protocol-Version` (MCP → Transports →
/// Protocol version header).
pub const ASSUMED: &str = "2025-03-26";
/// The request header of the version, forwarded by core as a declared `requestHeaders` entry (C4).
pub const VERSION_HEADER: &str = "mcp-protocol-version";
/// The 2026 routing header of the method (kn-dev spec p8/12 C3, C4).
pub const METHOD_HEADER: &str = "mcp-method";
/// The 2026 routing header of a tool's name or a resource's URI (kn-dev spec p8/12 C3, C4).
pub const NAME_HEADER: &str = "mcp-name";
/// The `_meta` key of a 2026 request's protocol version.
pub const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
/// The `_meta` key of a 2026 request's client capabilities.
pub const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
/// The `_meta` key of a 2026 result's server identity.
pub const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
/// The `_meta` key that ties a subscription's messages to its `subscriptions/listen`.
pub const META_SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";
/// The setting whose presence in `route.settings` says the install's version serves the 2026 era
/// (kn-dev spec p8/12 C11).
pub const LIST_TTL_KEY: &str = "list-ttl-ms";
/// `list-ttl-ms`'s default (kn-dev spec p8/12 C7, Q3).
pub const DEFAULT_LIST_TTL_MS: u64 = 60_000;

/// The methods of the 2026 era (kn-dev spec p8/12 C5); any other request is `404` `-32601`.
pub const MODERN_METHODS: [&str; 7] = [
    "server/discover",
    "tools/list",
    "tools/call",
    "resources/list",
    "resources/templates/list",
    "resources/read",
    "subscriptions/listen",
];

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
/// MCP 2025: a resource that is not found (the 2026 era answers [`INVALID_PARAMS`], p8/12 C8).
pub const RESOURCE_NOT_FOUND: i64 = -32002;
/// MCP 2026: a routing header or the `_meta` version that differs from the body (p8/12 C1, C3).
pub const HEADER_MISMATCH: i64 = -32020;
/// MCP 2026: a protocol version this install does not serve, in both eras (p8/12 C2).
pub const UNSUPPORTED_VERSION: i64 = -32022;

/// The era a request is served in (kn-dev spec p8/12 C1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Era {
    /// `initialize`, and every request that does not declare `2026-07-28`.
    Legacy,
    /// A request that declares `2026-07-28` in its header and its `_meta`.
    Modern,
}

impl Era {
    /// The `era` label (kn-dev spec p8/12 C10).
    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy => "2025",
            Self::Modern => "2026",
        }
    }
}

/// The `era` label of a message refused before its era is known.
pub const UNKNOWN_ERA: &str = "unknown";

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
    /// `list-ttl-ms` (kn-dev spec p8/12 C7); `None` when `route.settings` has no such key: the
    /// install's version predates the 2026 era and is served the 2025 versions only (C11).
    pub list_ttl_ms: Option<u64>,
    /// `max-in-flight-per-caller` (kn-dev spec p8/21 R6, C4).
    pub max_in_flight_per_caller: usize,
    /// `max-view-relays-in-flight` (kn-dev spec p8/21 R3, C4).
    pub max_view_relays_in_flight: usize,
    /// The caller's workspace, from the route call (kn-dev spec p8/08 R4), not a module setting.
    pub workspace: Workspace,
    /// Where the caller is bound, from the route call's `caller.nid` (kn-dev spec p9/06 R54), not
    /// a module setting.
    pub reach: crate::tree::Reach,
}

/// Where the caller's workspace is (kn-dev spec p8/08 R4): `platform.public-base-url` without a
/// trailing slash, and the call's tenant slug, empty when unknown; and the View's own bound
/// (kn-dev spec p8/21 R9), which `show_view` and `show_record` hand the View with them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    /// `platform.public-base-url`.
    pub origin: String,
    /// The tenant's slug.
    pub slug: String,
    /// `limits.maxRelaysInFlight`: [`Settings::view_relays_in_flight`].
    pub max_relays_in_flight: usize,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            origin: String::new(),
            slug: String::new(),
            max_relays_in_flight: DEFAULT_VIEW_RELAYS_IN_FLIGHT,
        }
    }
}

/// `max-in-flight-per-caller`'s default (kn-dev spec p8/21 R6, C4).
pub const DEFAULT_MAX_IN_FLIGHT_PER_CALLER: usize = 8;
/// `max-view-relays-in-flight`'s default, and the View's bound when a result names none (R9).
pub const DEFAULT_VIEW_RELAYS_IN_FLIGHT: usize = 4;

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
            list_ttl_ms: Some(DEFAULT_LIST_TTL_MS),
            max_in_flight_per_caller: DEFAULT_MAX_IN_FLIGHT_PER_CALLER,
            max_view_relays_in_flight: DEFAULT_VIEW_RELAYS_IN_FLIGHT,
            workspace: Workspace::default(),
            reach: crate::tree::Reach::ROOT,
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
            max_in_flight_per_caller: bounded(
                "max-in-flight-per-caller",
                1,
                64,
                d.max_in_flight_per_caller,
            ),
            max_view_relays_in_flight: bounded(
                "max-view-relays-in-flight",
                1,
                16,
                d.max_view_relays_in_flight,
            ),
            list_ttl_ms: values.get(LIST_TTL_KEY).map(|value| {
                value
                    .as_u64()
                    .filter(|value| *value <= 3_600_000)
                    .unwrap_or(DEFAULT_LIST_TTL_MS)
            }),
            workspace: Workspace::default(),
            reach: crate::tree::Reach::ROOT,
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

    /// The View's relay bound (kn-dev spec p8/21 R9): `max-view-relays-in-flight`, never above
    /// `max-in-flight-per-caller`, so a View never sheds itself.
    pub fn view_relays_in_flight(&self) -> usize {
        self.max_view_relays_in_flight
            .min(self.max_in_flight_per_caller)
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

    /// The versions this install serves (kn-dev spec p8/12 C11): [`VERSIONS`], or only
    /// [`LEGACY_VERSIONS`] when its version declares no `list-ttl-ms`.
    pub fn served(&self) -> &'static [&'static str] {
        if self.list_ttl_ms.is_some() {
            &VERSIONS
        } else {
            &LEGACY_VERSIONS
        }
    }

    /// The instructions `initialize` and `server/discover` answer; when the enabled toolsets hold more operation tools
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
    /// `Mcp-Method` (kn-dev spec p8/12 C3).
    pub mcp_method: Option<&'a str>,
    /// `Mcp-Name` (kn-dev spec p8/12 C3).
    pub mcp_name: Option<&'a str>,
    /// The versions the install serves ([`Settings::served`], kn-dev spec p8/12 C11).
    pub served: &'a [&'static str],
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
    /// The protocol version of the request: [`MODERN`] in the 2026 era, else the header's 2025
    /// version, else [`ASSUMED`].
    pub version: &'static str,
}

impl Rpc {
    /// The era the request is served in (kn-dev spec p8/12 C1).
    pub fn era(&self) -> Era {
        if self.version == MODERN {
            Era::Modern
        } else {
            Era::Legacy
        }
    }
}

/// What a request becomes before any platform call.
#[derive(Clone, Debug, PartialEq)]
pub enum Parsed {
    /// An HTTP refusal: the status, its JSON-RPC error body and the era, when it was known.
    Refused(StatusCode, Value, Option<Era>),
    /// A notification or a response: `202`, empty.
    Accepted(String, Option<Era>),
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
    Parsed::Refused(status, rpc_error(Value::Null, code, message, None), None)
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

/// A `MCP-Protocol-Version` this install does not serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedVersion;

/// The version a request names: `Ok(None)` without the header, `Err` for one `served` does not
/// hold.
///
/// # Errors
/// [`UnsupportedVersion`].
pub fn version_of(
    header: Option<&str>,
    served: &[&'static str],
) -> Result<Option<&'static str>, UnsupportedVersion> {
    match header.map(str::trim) {
        None => Ok(None),
        Some(value) => served
            .iter()
            .find(|v| **v == value)
            .copied()
            .map(Some)
            .ok_or(UnsupportedVersion),
    }
}

/// At most `max` bytes of `text`, cut at a character boundary.
fn truncated(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// C2 of kn-dev spec p8/12: `400` `-32022` with the install's served list and the header's value
/// (at most 64 bytes).
fn unsupported(id: Value, requested: &str, served: &[&'static str]) -> Parsed {
    Parsed::Refused(
        StatusCode::BAD_REQUEST,
        rpc_error(
            id,
            UNSUPPORTED_VERSION,
            "Unsupported protocol version",
            Some(json!({"supported": served, "requested": truncated(requested, 64)})),
        ),
        None,
    )
}

/// `400` with a JSON-RPC error of `code` whose `data` names what failed, never its value.
fn envelope(id: &Value, code: i64, message: &str, data: Value, era: Option<Era>) -> Parsed {
    Parsed::Refused(
        StatusCode::BAD_REQUEST,
        rpc_error(id.clone(), code, message, Some(data)),
        era,
    )
}

/// The value of a 2026 routing header: the decoded text of the revision's base64 sentinel form
/// (`=?base64?…?=`: RFC 4648 standard alphabet with padding, strict, valid UTF-8), else the value
/// as sent. `None` for a sentinel that does not decode (kn-dev spec p8/12 C3).
pub fn header_text(value: &str) -> Option<std::borrow::Cow<'_, str>> {
    use base64::Engine as _;
    match value
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="))
    {
        None => Some(std::borrow::Cow::Borrowed(value)),
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(std::borrow::Cow::Owned),
    }
}

/// C8, C9 of p5/14 and C1–C5 of p8/12, in this order: `405`, `406`, `415`; the body (`-32600`
/// empty, `-32700`, a batch or an invalid message `-32600`); the version (`-32022`) and the era
/// (`-32020`); a 2026 request's envelope (`-32020`, `-32602`); then a 2026 method this server does
/// not serve (`404` `-32601`).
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
    match classify(&message) {
        Message::Invalid => refused(StatusCode::BAD_REQUEST, INVALID_REQUEST, "Invalid request"),
        Message::Other(method) => match version_of(request.protocol_version, request.served) {
            Err(UnsupportedVersion) => unsupported(
                Value::Null,
                request.protocol_version.unwrap_or_default().trim(),
                request.served,
            ),
            Ok(version) => Parsed::Accepted(
                method,
                Some(if version == Some(MODERN) {
                    Era::Modern
                } else {
                    Era::Legacy
                }),
            ),
        },
        Message::Request { id, method, params } => era_of(&request, id, method, params),
    }
}

/// What a JSON-RPC 2.0 message is.
enum Message {
    /// Not a request, a notification or a response.
    Invalid,
    /// A notification (its method) or a response (`response`).
    Other(String),
    /// A request.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

/// A request, a notification or a response of JSON-RPC 2.0, else invalid.
fn classify(message: &Map<String, Value>) -> Message {
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Message::Invalid;
    }
    let id = message.get("id");
    let id_ok = |id: &Value| id.is_string() || id.is_i64() || id.is_u64();
    match message.get("method") {
        Some(Value::String(method)) => {
            let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
            if !params.is_object() {
                return Message::Invalid;
            }
            match id {
                None => Message::Other(method.clone()),
                Some(id) if id_ok(id) => Message::Request {
                    id: id.clone(),
                    method: method.clone(),
                    params,
                },
                Some(_) => Message::Invalid,
            }
        }
        Some(_) => Message::Invalid,
        None => {
            let response = message.contains_key("result") ^ message.contains_key("error");
            if response && id.is_some_and(|id| id_ok(id) || id.is_null()) {
                Message::Other("response".to_owned())
            } else {
                Message::Invalid
            }
        }
    }
}

/// Kn-dev spec p8/12 C1: the era of a request, in order: `initialize` is 2025's; a header this
/// install does not serve is `-32022`; a `_meta` version the header does not match is `-32020`; a
/// `2026-07-28` header is 2026's (then C3's checks and C5's methods); anything else is 2025's.
fn era_of(request: &Request<'_>, id: Value, method: String, params: Value) -> Parsed {
    let header = request.protocol_version.map(str::trim);
    let legacy = |id: Value, method: String, params: Value| {
        let version = header
            .and_then(|h| LEGACY_VERSIONS.iter().find(|v| **v == h))
            .copied()
            .unwrap_or(ASSUMED);
        Parsed::Call(Rpc {
            id,
            method,
            params,
            version,
        })
    };
    if method == "initialize" {
        return legacy(id, method, params);
    }
    if let Some(header) = header
        && !request.served.contains(&header)
    {
        return unsupported(id, header, request.served);
    }
    let meta = params.get("_meta");
    let meta_version = meta
        .and_then(|meta| meta.get(META_VERSION))
        .and_then(Value::as_str);
    if let Some(declared) = meta_version
        && header != Some(declared)
    {
        return envelope(
            &id,
            HEADER_MISMATCH,
            "Header mismatch",
            json!({"header": "MCP-Protocol-Version"}),
            None,
        );
    }
    if header != Some(MODERN) {
        return legacy(id, method, params);
    }
    let modern = Some(Era::Modern);
    // C3.1: the `_meta` version, equal to the header (checked above) and present.
    if meta_version.is_none() {
        return envelope(
            &id,
            INVALID_PARAMS,
            "Invalid params: _meta must name the protocol version",
            json!({"meta": META_VERSION}),
            modern,
        );
    }
    // C3.2: the client's capabilities, an object; kn-mcp reads nothing from it (C9).
    if !meta
        .and_then(|meta| meta.get(META_CAPABILITIES))
        .is_some_and(Value::is_object)
    {
        return envelope(
            &id,
            INVALID_PARAMS,
            "Invalid params: _meta must name the client capabilities",
            json!({"meta": META_CAPABILITIES}),
            modern,
        );
    }
    // C3.3: `Mcp-Method` names the body's method.
    if request.mcp_method != Some(method.as_str()) {
        return envelope(
            &id,
            HEADER_MISMATCH,
            "Header mismatch",
            json!({"header": "Mcp-Method"}),
            modern,
        );
    }
    // C3.4: `Mcp-Name` names the tool or the resource, before any argument check.
    let named = match method.as_str() {
        "tools/call" => Some("name"),
        "resources/read" => Some("uri"),
        _ => None,
    };
    if let Some(member) = named {
        let body = params.get(member).and_then(Value::as_str);
        let sent = request.mcp_name.and_then(header_text);
        if body.is_none() || sent.as_deref() != body {
            return envelope(
                &id,
                HEADER_MISMATCH,
                "Header mismatch",
                json!({"header": "Mcp-Name"}),
                modern,
            );
        }
    }
    // C5: a method the 2026 era does not serve is `404` with a JSON-RPC body.
    if !MODERN_METHODS.contains(&method.as_str()) {
        return Parsed::Refused(
            StatusCode::NOT_FOUND,
            rpc_error(id, METHOD_NOT_FOUND, "Method not found", None),
            modern,
        );
    }
    Parsed::Call(Rpc {
        id,
        method,
        params,
        version: MODERN,
    })
}

/// The MCP endpoint's handlers.
#[derive(Clone)]
pub struct Mcp {
    version: Arc<str>,
    metrics: Metrics,
    origin: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    in_flight: InFlight,
    shed: Arc<ShedLog>,
}

impl Default for Mcp {
    fn default() -> Self {
        Self::new(env!("CARGO_PKG_VERSION"))
    }
}

impl Mcp {
    /// The handlers of this build (`version`: the module version, `serverInfo.version`).
    pub fn new(version: &str) -> Self {
        let (_fixed, limits) =
            tokio::sync::watch::channel(crate::settings::default_in_flight_limits());
        Self {
            version: Arc::from(version),
            metrics: Metrics::global(),
            origin: Arc::new(|| None),
            in_flight: InFlight::new(limits),
            shed: Arc::new(ShedLog::default()),
        }
    }

    /// These handlers with `limiter` (kn-dev spec p8/21 R7, R11): [`crate::settings::McpSettings::in_flight`],
    /// whose bounds follow the `ConfigChanged` handler. Without it, the process bounds are the
    /// defaults.
    #[must_use]
    pub fn with_in_flight(mut self, limiter: InFlight) -> Self {
        self.in_flight = limiter;
        self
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
        builder
            .in_flight(self.in_flight.clone())
            .sse(ROUTE, move |call| {
                let mcp = self.clone();
                async move { mcp.serve(call).await }
            })
    }

    /// One route call: a refusal or a `202` as a plain answer, a request as a one-event stream.
    ///
    /// # Errors
    /// The plain answer (boxed, as the SDK's `sse` handler takes it).
    pub async fn serve(
        &self,
        call: RouteCall,
    ) -> Result<impl Stream<Item = SseEvent> + Send + use<>, Box<RouteAnswer>> {
        let headers = headers_of(&call);
        let mut settings = Settings::of(call.settings());
        let parsed = parse(Request {
            method: call.method(),
            content_type: headers.content_type.as_deref(),
            accept: headers.accept.as_deref(),
            protocol_version: headers.protocol_version.as_deref(),
            mcp_method: headers.mcp_method.as_deref(),
            mcp_name: headers.mcp_name.as_deref(),
            served: settings.served(),
            body: call.body(),
        });
        let rpc = match parsed {
            Parsed::Refused(status, body, era) => {
                let era = era.map_or(UNKNOWN_ERA, Era::label);
                self.metrics
                    .request("refused", era, RequestOutcome::Refused);
                let log = RefusalLog::of(&body, headers.protocol_version.as_deref());
                tracing::info!(
                    status = status.as_u16(),
                    reason = log.reason,
                    code = log.code,
                    era,
                    requested = log.requested,
                    "mcp request refused"
                );
                return Err(Box::new(RouteAnswer::json(status, &body)));
            }
            Parsed::Accepted(method, era) => {
                let era = era.map_or(UNKNOWN_ERA, Era::label);
                self.metrics.request(&method, era, RequestOutcome::Accepted);
                tracing::info!(
                    mcp.method = method_label(&method),
                    era,
                    "mcp message accepted"
                );
                let mut answer = RouteAnswer::empty(StatusCode::ACCEPTED);
                answer.content_type = Some(EVENT_STREAM.to_owned());
                return Err(Box::new(answer));
            }
            Parsed::Call(rpc) => rpc,
        };
        // Kn-dev spec p8/21 R6–R8: a parsed request takes a slot before any platform read, and
        // keeps it until its event stream ends. A notification and a parse refusal took none.
        let mut busy = None;
        let slot = match call
            .admit(Some(settings.max_in_flight_per_caller), |reason| {
                busy = Some(reason);
                busy_body(&rpc.id, reason)
            })
            .await
        {
            Ok(slot) => slot,
            Err(answer) => {
                let outcome = match busy {
                    Some(Busy::Process) => RequestOutcome::Busy,
                    _ => RequestOutcome::BusyCaller,
                };
                self.metrics
                    .request(&rpc.method, rpc.era().label(), outcome);
                let tenant = call.context().tenant_id();
                let user = call.caller().map(|caller| caller.sub);
                if self.shed.admit(tenant, user, std::time::Instant::now()) {
                    tracing::warn!(
                        reason = outcome.label(),
                        tenant = tenant.map(|id| id.to_string()),
                        in_flight = self.in_flight.in_flight(),
                        "mcp request shed"
                    );
                }
                return Err(answer);
            }
        };
        self.metrics.in_flight(self.in_flight.in_flight());
        let gauge = InFlightGauge {
            metrics: self.metrics.clone(),
            limiter: self.in_flight.clone(),
        };
        // Kn-dev spec p9/06 R54: below the root, the tools the caller's binding cannot run are
        // left out.
        settings.reach = crate::tree::Reach::of(
            call.context().tenant_id(),
            call.caller().and_then(|caller| caller.node()),
        );
        settings.workspace = Workspace {
            origin: (self.origin)()
                .map(|origin| origin.trim_end_matches('/').to_owned())
                .unwrap_or_default(),
            slug: call.tenant_slug().unwrap_or_default().to_owned(),
            max_relays_in_flight: settings.view_relays_in_flight(),
        };
        let deadline = call.deadline().map(|deadline| {
            tokio::time::Instant::now()
                + deadline.saturating_duration_since(std::time::Instant::now())
        });
        let (version, metrics) = (self.version.clone(), self.metrics.clone());
        let label = method_label(&rpc.method);
        let era = rpc.era().label();
        let span = tracing::info_span!(
            "mcp.request",
            mcp.method = label,
            mcp.era = era,
            mcp.tool = tracing::field::Empty,
            mcp.operation = tracing::field::Empty
        );
        let events = futures::stream::once(
            async move {
                let api: Box<dyn Api + '_> = match call.platform() {
                    Some(client) => Box::new(Platform(client)),
                    None => Box::new(NoPlatform),
                };
                let started = std::time::Instant::now();
                let messages =
                    answer_all(&rpc, api.as_ref(), &settings, &version, &metrics, deadline).await;
                drop(api);
                let response = messages.last().cloned().unwrap_or(Value::Null);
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
                metrics.request(&rpc.method, era, outcome);
                drop(call);
                futures::stream::iter(messages.into_iter().map(|message| SseEvent {
                    event: Some("message".to_owned()),
                    data: message.to_string(),
                    ..SseEvent::default()
                }))
            }
            .instrument(span),
        )
        .flatten();
        // The slot is released when the stream ends or is dropped (the client went away), then
        // the gauge reads the count without it.
        let mut gauge = Some(gauge);
        Ok(slot.hold(events).chain(futures::stream::poll_fn(
            move |_| -> std::task::Poll<Option<SseEvent>> {
                drop(gauge.take());
                std::task::Poll::Ready(None)
            },
        )))
    }
}

/// Records `kn.mcp.in_flight` when dropped: after the slot it follows was released.
struct InFlightGauge {
    metrics: Metrics,
    limiter: InFlight,
}

impl Drop for InFlightGauge {
    fn drop(&mut self) {
        self.metrics.in_flight(self.limiter.in_flight());
    }
}

/// `MCP_BUSY_CALLER` (kn-dev spec p8/21 R6) and `MCP_BUSY` (R7): the `data.code` of a refused
/// request's JSON-RPC error.
pub const BUSY_CALLER: &str = "MCP_BUSY_CALLER";
/// See [`BUSY_CALLER`].
pub const BUSY: &str = "MCP_BUSY";
/// The JSON-RPC code of a shed request (an implementation-defined server error).
pub const SERVER_BUSY: i64 = -32000;

/// The JSON-RPC error body of a request refused for `reason`, with its `id`.
pub fn busy_body(id: &Value, reason: Busy) -> Value {
    let code = match reason {
        Busy::Caller => BUSY_CALLER,
        Busy::Process => BUSY,
    };
    rpc_error(
        id.clone(),
        SERVER_BUSY,
        "Too many concurrent requests",
        Some(json!({"code": code})),
    )
}

/// The `mcp request shed` log's rate limit (kn-dev spec p8/21 R12): at most one line per caller
/// per second. It holds a caller only for that second, so it never grows with the callers.
#[derive(Default)]
pub struct ShedLog {
    last: std::sync::Mutex<std::collections::HashMap<ShedCaller, std::time::Instant>>,
}

/// A caller of [`ShedLog`]: the tenant id and the user id, either of which may be missing.
type ShedCaller = (Option<uuid::Uuid>, Option<String>);

/// The interval of [`ShedLog`].
pub const SHED_LOG_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

impl ShedLog {
    /// Whether a refusal of `tenant`'s `user` at `now` is logged.
    pub fn admit(
        &self,
        tenant: Option<uuid::Uuid>,
        user: Option<String>,
        now: std::time::Instant,
    ) -> bool {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        last.retain(|_, at| now.saturating_duration_since(*at) < SHED_LOG_INTERVAL);
        match last.entry((tenant, user)) {
            std::collections::hash_map::Entry::Occupied(_) => false,
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(now);
                true
            }
        }
    }
}

/// The fields of `mcp request refused` (p5/14 C19; kn-dev spec p8/12 C10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusalLog<'a> {
    /// One of `parse`'s fixed messages, never the caller's input.
    pub reason: Option<&'a str>,
    /// The JSON-RPC code.
    pub code: Option<i64>,
    /// For `-32022` only: the requested version when it has a version's shape, else `other`.
    pub requested: Option<&'a str>,
}

impl<'a> RefusalLog<'a> {
    /// The log fields of the refusal `body`, whose request sent `header` as its version.
    pub fn of(body: &'a Value, header: Option<&'a str>) -> Self {
        let code = body.pointer("/error/code").and_then(Value::as_i64);
        Self {
            reason: body.pointer("/error/message").and_then(Value::as_str),
            code,
            requested: (code == Some(UNSUPPORTED_VERSION)).then(|| version_shape(header)),
        }
    }
}

/// What the refusal log says of an unsupported version (kn-dev spec p8/12 C10): the value when it
/// has a version's shape (`YYYY-MM-DD`), which is not the caller's data, else `other`.
pub fn version_shape(header: Option<&str>) -> &str {
    let value = header.map(str::trim).unwrap_or_default();
    let shaped = value.len() == 10
        && value.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if shaped { value } else { "other" }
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

/// The headers the transport reads of a call.
#[derive(Debug, Default)]
struct Headers {
    content_type: Option<String>,
    accept: Option<String>,
    protocol_version: Option<String>,
    mcp_method: Option<String>,
    mcp_name: Option<String>,
}

/// `Content-Type`, `Accept`, and the declared `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name`
/// of a call. A `required` route's headers are the ones core forwards (spec p4/06 C14) plus the
/// route's declared `requestHeaders` (C4; kn-dev spec p8/12 C4).
fn headers_of(call: &RouteCall) -> Headers {
    match call.headers() {
        RouteHeaders::Allowed(allowed) => {
            let declared = |name: &str| allowed.declared(name).map(str::to_owned);
            Headers {
                content_type: allowed.content_type.clone(),
                accept: allowed.accept.clone(),
                protocol_version: declared(VERSION_HEADER),
                mcp_method: declared(METHOD_HEADER),
                mcp_name: declared(NAME_HEADER),
            }
        }
        RouteHeaders::Untrusted(headers) => {
            let text = |name: &str| {
                headers
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            Headers {
                content_type: text("content-type"),
                accept: text("accept"),
                protocol_version: text(VERSION_HEADER),
                mcp_method: text(METHOD_HEADER),
                mcp_name: text(NAME_HEADER),
            }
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
    // Kn-dev spec p9/06 R54: below the root, a refused definitions read is not asked; the
    // permissions alone build the catalog, and a refused automation read leaves its tools out.
    let catalog = if settings.reach.catalog_refused() {
        Catalog::read_permissions(api, settings.limits(), metrics).await?
    } else {
        Catalog::read(api, settings.limits(), metrics).await?
    };
    let automation = match Automation::read(api, &catalog, settings.automation_limits()).await {
        Ok(automation) => automation,
        Err(ApiError::Api { status, .. })
            if settings.reach.is_below_root() && status == StatusCode::FORBIDDEN =>
        {
            Automation::of(
                false,
                &[],
                None,
                &catalog,
                &[],
                settings.automation_limits(),
            )
        }
        Err(error) => return Err(error),
    };
    let operations = Operations::of(&catalog, &settings.operations);
    // Every `tools/list` and `tools/call` pays for these reads: their time is the floor of each.
    tracing::info!(
        duration_ms = started.elapsed().as_secs_f64() * 1000.0,
        collections = catalog.collections().len(),
        "mcp catalog read"
    );
    Ok((catalog, automation, operations))
}

/// Every message of `rpc`'s event stream: the JSON-RPC response, preceded for a 2026
/// `subscriptions/listen` by its acknowledgement (kn-dev spec p8/12 C12).
pub async fn answer_all(
    rpc: &Rpc,
    api: &dyn Api,
    settings: &Settings,
    version: &str,
    metrics: &Metrics,
    deadline: Option<tokio::time::Instant>,
) -> Vec<Value> {
    if rpc.era() == Era::Modern && rpc.method == "subscriptions/listen" {
        return listen(&rpc.id, version);
    }
    vec![answer(rpc, api, settings, version, metrics, deadline).await]
}

/// Kn-dev spec p8/12 C12: kn-mcp honours no notification type, so `subscriptions/listen` is
/// acknowledged with an empty set, then completed; the stream then closes.
fn listen(id: &Value, version: &str) -> Vec<Value> {
    let acknowledged = json!({
        "jsonrpc": "2.0",
        "method": "notifications/subscriptions/acknowledged",
        "params": {"_meta": {META_SUBSCRIPTION: id}, "notifications": {}},
    });
    let mut result = json!({"_meta": {META_SUBSCRIPTION: id}});
    complete(&mut result, version);
    vec![
        acknowledged,
        json!({"jsonrpc": "2.0", "id": id, "result": result}),
    ]
}

/// The server's identity in a 2026 result's `_meta` (kn-dev spec p8/12 C6, C7).
fn server_info(version: &str) -> Value {
    json!({"name": "kn-mcp", "title": "Kelta MCP", "version": version})
}

/// Kn-dev spec p8/12 C7: `resultType: "complete"` and `serverInfo` merged into the result's own
/// `_meta`, never replacing it.
fn complete(result: &mut Value, version: &str) {
    let Some(members) = result.as_object_mut() else {
        return;
    };
    members.insert("resultType".to_owned(), json!("complete"));
    let meta = members
        .entry("_meta")
        .or_insert_with(|| Value::Object(Map::new()));
    if !meta.is_object() {
        *meta = Value::Object(Map::new());
    }
    if let Some(meta) = meta.as_object_mut() {
        meta.insert(META_SERVER_INFO.to_owned(), server_info(version));
    }
}

/// The 2026 results a client may cache (kn-dev spec p8/12 C7): each is the caller's own view.
const CACHEABLE: [&str; 5] = [
    "server/discover",
    "tools/list",
    "resources/list",
    "resources/templates/list",
    "resources/read",
];

/// Kn-dev spec p8/12 C6: what the install serves, from its settings only; no platform read.
fn discover(settings: &Settings) -> Value {
    json!({
        "supportedVersions": settings.served(),
        "capabilities": {
            "tools": {},
            "resources": {},
            "extensions": {"io.modelcontextprotocol/ui": {}},
        },
        "instructions": settings.instructions(),
    })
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
    let modern = rpc.era() == Era::Modern;
    let result = match rpc.method.as_str() {
        "initialize" if !modern => Ok(initialize(&rpc.params, settings, version)),
        "ping" if !modern => Ok(json!({})),
        "server/discover" if modern => Ok(discover(settings)),
        "tools/list" => match catalogs(api, settings, metrics).await {
            // The hand-written tools, then the action tools, then the operation tools by toolset
            // and name (spec p8/05 C7).
            Ok((catalog, automation, operations)) => {
                let mut tools = if settings.reach.catalog_refused() {
                    Vec::new()
                } else {
                    catalog.tools()
                };
                // Kn-dev spec p8/08 C5: the view tools follow the record and config tools. Kn-dev
                // spec p8/10 R9: the offered views are read here, only for a caller who gets them.
                let saved = if crate::view::listed(&catalog) {
                    crate::view::saved_views(api, settings.max_listed_views).await
                } else {
                    None
                };
                tools.extend(crate::view::tools(&catalog, saved.as_ref()));
                // Kn-dev spec p8/17 R4: the blocks a view may place, after the view tools.
                tools.extend(crate::components::tools(&catalog));
                tools.extend(automation.tools());
                tools.extend(operations.tools());
                // Kn-dev spec p9/06 R54, R67: below the root, only the tools whose operations
                // are `reach` or `self`, and none that needs a refused catalog read.
                tools.retain(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| settings.reach.admits_tool(name))
                });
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
                // Kn-dev spec p8/12 C8: the 2026 era MUST NOT emit `-32002`.
                Err(ReadError::NotFound) => Err((
                    if modern {
                        INVALID_PARAMS
                    } else {
                        RESOURCE_NOT_FOUND
                    },
                    "Resource not found".to_owned(),
                    Some(json!({"uri": uri})),
                )),
                Err(ReadError::Platform(error)) => Err(platform(&error)),
            },
        },
        _ => Err((METHOD_NOT_FOUND, "Method not found".to_owned(), None)),
    };
    match result {
        Ok(mut result) => {
            if modern {
                complete(&mut result, version);
                if CACHEABLE.contains(&rpc.method.as_str())
                    && let Some(members) = result.as_object_mut()
                {
                    let ttl = settings.list_ttl_ms.unwrap_or(DEFAULT_LIST_TTL_MS);
                    members.insert("ttlMs".to_owned(), json!(ttl));
                    members.insert("cacheScope".to_owned(), json!("private"));
                }
            }
            json!({"jsonrpc": "2.0", "id": id, "result": result})
        }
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

/// `initialize` (C9; kn-dev spec p8/12 R1): the requested version when it is a 2025 one, else
/// [`LATEST`]; never [`MODERN`], which has no handshake.
fn initialize(params: &Value, settings: &Settings, version: &str) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let negotiated = requested
        .and_then(|requested| LEGACY_VERSIONS.iter().find(|v| **v == requested))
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
        .chain([crate::components::DESCRIBE_VIEW_COMPONENTS].iter())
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
    // Kn-dev spec p9/06 R54: a tool left out of this caller's list is unknown.
    if !settings.reach.admits_tool(name) {
        return Err(unknown());
    }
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
    if name == crate::components::DESCRIBE_VIEW_COMPONENTS {
        if !crate::components::listed(&catalog) {
            return Err(unknown());
        }
        let started = std::time::Instant::now();
        let result = crate::components::call(
            &catalog,
            api,
            &arguments,
            settings.max_result_bytes,
            metrics,
        )
        .await;
        metrics.tool_call(
            crate::components::DESCRIBE_VIEW_COMPONENTS,
            result.outcome,
            started.elapsed(),
        );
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
            (settings.max_view_bytes, settings.max_result_bytes),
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
            mcp_method: None,
            mcp_name: None,
            served: &VERSIONS,
            body,
        }
    }

    fn status_and_code(parsed: &Parsed) -> (StatusCode, i64) {
        match parsed {
            Parsed::Refused(status, body, _) => (*status, body["error"]["code"].as_i64().unwrap()),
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
        for version in LEGACY_VERSIONS {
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

    /// C9, as kn-dev spec p8/12 C2 amends it: an unsupported header is `400 -32022` with the
    /// supported list and the requested value; a notification and a response are `202`; an
    /// unknown method is `-32601`; `ping` is `{}`.
    #[tokio::test]
    async fn header_rules() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let parsed = parse(post(body, Some("1999-01-01")));
        assert_eq!(
            status_and_code(&parsed),
            (StatusCode::BAD_REQUEST, UNSUPPORTED_VERSION)
        );
        let Parsed::Refused(_, refusal, _) = parsed else {
            unreachable!()
        };
        assert_eq!(refusal["id"], 1);
        assert_eq!(
            refusal["error"]["data"],
            json!({"supported": VERSIONS, "requested": "1999-01-01"})
        );
        let long = "9".repeat(100);
        let Parsed::Refused(_, refusal, _) = parse(post(body, Some(&long))) else {
            panic!("refused")
        };
        assert_eq!(refusal["error"]["data"]["requested"], "9".repeat(64));
        assert_eq!(
            status_and_code(&parse(post(
                br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                Some("1999-01-01")
            ))),
            (StatusCode::BAD_REQUEST, UNSUPPORTED_VERSION)
        );
        assert_eq!(
            parse(post(
                br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                Some(LATEST)
            )),
            Parsed::Accepted("notifications/initialized".to_owned(), Some(Era::Legacy))
        );
        assert_eq!(
            parse(post(
                br#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
                Some(LATEST)
            )),
            Parsed::Accepted("response".to_owned(), Some(Era::Legacy))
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
            Parsed::Refused(_, body, _) => assert_eq!(body["id"], Value::Null),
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

    // ---------------------------------------------------------------------------------------------
    // Kn-dev spec p8/21: load bounds
    // ---------------------------------------------------------------------------------------------

    /// Milliseconds since the epoch, `ahead` from now (a `route.deadline`).
    fn epoch_ms(ahead: i64) -> i64 {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
            + ahead
    }

    /// Waits (real time, at most 5 s) until `check` holds.
    async fn until(mut check: impl FnMut() -> bool) {
        let started = std::time::Instant::now();
        while !check() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "timed out"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    fn per_caller(bound: u64) -> Map<String, Value> {
        json!({"max-in-flight-per-caller": bound})
            .as_object()
            .unwrap()
            .clone()
    }

    const LIST: fn(i64) -> Value = |id| json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"});

    /// R6: one caller past `max-in-flight-per-caller` is `429`, `Retry-After: 1`, a JSON-RPC
    /// error with its `id` and `MCP_BUSY_CALLER`, before any platform read; another caller and a
    /// notification are not refused.
    #[tokio::test]
    async fn over_the_caller_bound_is_429_before_any_read() {
        use crate::route_harness::{Harness, message_of};
        let harness = std::sync::Arc::new(
            Harness::start(60_000, std::time::Duration::from_millis(1_500)).await,
        );
        let first = tokio::spawn({
            let harness = harness.clone();
            async move {
                harness
                    .post_as(&LIST(1), "user-a", per_caller(1), None)
                    .await
            }
        });
        until(|| harness.api_requests() >= 1).await;
        let reads = harness.api_requests();
        let refused = harness
            .post_as(&LIST(2), "user-a", per_caller(1), None)
            .await;
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(refused.headers[http::header::RETRY_AFTER], "1");
        let body: Value = serde_json::from_slice(&refused.body).unwrap();
        assert_eq!(
            body,
            json!({"jsonrpc": "2.0", "id": 2, "error": {
                "code": SERVER_BUSY, "message": "Too many concurrent requests",
                "data": {"code": BUSY_CALLER}}})
        );
        assert_eq!(
            harness.api_requests(),
            reads,
            "no read for the refused call"
        );
        // A notification takes no slot.
        let note = harness
            .post_as(
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                "user-a",
                per_caller(1),
                None,
            )
            .await;
        assert_eq!(note.status, StatusCode::ACCEPTED);
        // Another caller is served.
        let other = harness
            .post_as(&LIST(3), "user-b", per_caller(1), None)
            .await;
        assert_eq!(other.status, StatusCode::OK);
        assert!(message_of(&other).get("result").is_some());
        assert_eq!(first.await.unwrap().status, StatusCode::OK);
        assert_eq!(harness.in_flight.in_flight(), 0);
    }

    /// R7: past `mcp.max-in-flight` a request waits for a slot, holding no catalog (no platform
    /// read) while it waits; one freed in time serves it, else it is `503` `MCP_BUSY`.
    #[tokio::test]
    async fn over_the_process_bound_waits_then_503() {
        use crate::route_harness::Harness;
        let harness = std::sync::Arc::new(
            Harness::start_limited(
                60_000,
                std::time::Duration::from_millis(1_000),
                crate::settings::in_flight_limits(1, 300),
            )
            .await,
        );
        let first = tokio::spawn({
            let harness = harness.clone();
            async move {
                harness
                    .post_as(&LIST(1), "user-a", per_caller(8), None)
                    .await
            }
        });
        until(|| harness.api_requests() >= 1).await;
        let reads = harness.api_requests();
        let started = std::time::Instant::now();
        let refused = harness
            .post_as(&LIST(2), "user-b", per_caller(8), None)
            .await;
        assert!(started.elapsed() >= std::time::Duration::from_millis(300));
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.headers[http::header::RETRY_AFTER], "1");
        let body: Value = serde_json::from_slice(&refused.body).unwrap();
        assert_eq!(body["id"], 2);
        assert_eq!(body["error"]["data"]["code"], BUSY);
        assert_eq!(harness.api_requests(), reads);
        assert_eq!(first.await.unwrap().status, StatusCode::OK);
        assert_eq!(harness.in_flight.in_flight(), 0);
    }

    /// R7: a request waiting for a slot holds no catalog, and is served once one frees.
    #[tokio::test]
    async fn a_waiting_request_holds_no_catalog() {
        use crate::route_harness::{Harness, message_of};
        let harness = std::sync::Arc::new(
            Harness::start_limited(
                60_000,
                std::time::Duration::from_millis(600),
                crate::settings::in_flight_limits(1, 10_000),
            )
            .await,
        );
        let first = tokio::spawn({
            let harness = harness.clone();
            async move {
                harness
                    .post_as(&LIST(1), "user-a", per_caller(8), None)
                    .await
            }
        });
        until(|| harness.api_requests() >= 1).await;
        let second = tokio::spawn({
            let harness = harness.clone();
            async move {
                harness
                    .post_as(&LIST(2), "user-b", per_caller(8), None)
                    .await
            }
        });
        let first = first.await.unwrap();
        let reads = harness.api_requests();
        let second = second.await.unwrap();
        assert_eq!(second.status, StatusCode::OK);
        assert!(message_of(&second).get("result").is_some());
        // The second's reads all came after the first was answered: it read nothing while it
        // waited.
        assert!(harness.api_requests() > reads);
        assert_eq!(first.status, StatusCode::OK);
    }

    /// R8: a client that goes away frees its slot at once.
    #[tokio::test]
    async fn a_dropped_stream_frees_its_slot() {
        use crate::route_harness::Harness;
        let harness =
            std::sync::Arc::new(Harness::start(60_000, std::time::Duration::from_secs(30)).await);
        let call = tokio::spawn({
            let harness = harness.clone();
            async move {
                harness
                    .post_as(&LIST(1), "user-a", per_caller(1), None)
                    .await
            }
        });
        until(|| harness.api_requests() >= 1).await;
        assert_eq!(harness.in_flight.in_flight(), 1);
        call.abort();
        until(|| harness.in_flight.in_flight() == 0).await;
        let again = harness
            .post_as(
                &json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
                "user-a",
                per_caller(1),
                None,
            )
            .await;
        assert_eq!(again.status, StatusCode::OK);
    }

    /// R8: a call that runs into the route deadline frees its slot when its answer ends.
    #[tokio::test]
    async fn a_timed_out_call_frees_its_slot() {
        use crate::route_harness::{Harness, message_of};
        let harness = Harness::start(60_000, std::time::Duration::from_secs(30)).await;
        let answer = harness
            .post_as(&LIST(1), "user-a", per_caller(1), Some(epoch_ms(400)))
            .await;
        assert!(
            message_of(&answer).get("error").is_some(),
            "{:?}",
            answer.body
        );
        assert_eq!(harness.in_flight.in_flight(), 0);
        let again = harness
            .post_as(
                &json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
                "user-a",
                per_caller(1),
                None,
            )
            .await;
        assert_eq!(again.status, StatusCode::OK);
    }

    /// R12: one `mcp request shed` line per caller per second; another caller is logged at once.
    #[test]
    fn shed_log_is_rate_limited_per_caller() {
        let log = ShedLog::default();
        let tenant = Some(uuid::Uuid::from_u128(7));
        let now = std::time::Instant::now();
        let a = || Some("user-a".to_owned());
        assert!(log.admit(tenant, a(), now));
        assert!(!log.admit(tenant, a(), now + std::time::Duration::from_millis(999)));
        assert!(log.admit(tenant, Some("user-b".to_owned()), now));
        assert!(log.admit(tenant, a(), now + SHED_LOG_INTERVAL));
        // Entries older than the interval are dropped: the map holds only the last second.
        assert!(log.admit(None, None, now + SHED_LOG_INTERVAL * 3));
        assert_eq!(log.last.lock().unwrap().len(), 1);
    }

    // ---------------------------------------------------------------------------------------------
    // Kn-dev spec p8/12: the 2026-07-28 era
    // ---------------------------------------------------------------------------------------------

    /// A 2026 request body of `method` with `params` and a full `_meta`.
    fn modern_body(method: &str, mut params: Value) -> Vec<u8> {
        params["_meta"] = json!({
            META_VERSION: MODERN,
            META_CAPABILITIES: {},
            "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
        });
        json!({"jsonrpc": "2.0", "id": 9, "method": method, "params": params})
            .to_string()
            .into_bytes()
    }

    fn modern<'a>(body: &'a [u8], method: Option<&'a str>, name: Option<&'a str>) -> Request<'a> {
        Request {
            mcp_method: method,
            mcp_name: name,
            ..post(body, Some(MODERN))
        }
    }

    fn data_of(parsed: &Parsed) -> Value {
        match parsed {
            Parsed::Refused(_, body, _) => body["error"]["data"].clone(),
            other => panic!("not refused: {other:?}"),
        }
    }

    fn modern_rpc(method: &str, params: Value) -> Rpc {
        Rpc {
            id: json!(9),
            method: method.to_owned(),
            params,
            version: MODERN,
        }
    }

    async fn answered_modern(method: &str, params: Value, settings: &Settings) -> Vec<Value> {
        answer_all(
            &modern_rpc(method, params),
            &Fake::new(Vec::new()),
            settings,
            "1.11.0",
            &Metrics::global(),
            None,
        )
        .await
    }

    /// What the era decision made of a request.
    #[derive(Debug, PartialEq, Eq)]
    enum Decision {
        Legacy(&'static str),
        Modern,
        Code(i64),
    }

    fn decision(parsed: &Parsed) -> Decision {
        match parsed {
            Parsed::Call(rpc) if rpc.era() == Era::Modern => Decision::Modern,
            Parsed::Call(rpc) => Decision::Legacy(rpc.version),
            Parsed::Refused(_, body, _) => Decision::Code(body["error"]["code"].as_i64().unwrap()),
            Parsed::Accepted(..) => panic!("a request is never accepted"),
        }
    }

    /// C1: the whole table of the header `H`, the `_meta` version `M` and `initialize`, every
    /// other envelope member present and right.
    #[test]
    fn era_of_each_header_and_meta_pair() {
        use Decision::{Code, Legacy, Modern};
        let headers = [None, Some("2025-11-25"), Some(MODERN), Some("1999-01-01")];
        let metas = [None, Some("2025-11-25"), Some(MODERN)];
        for method in ["initialize", "tools/list"] {
            for header in headers {
                for meta in metas {
                    let mut message = json!({
                        "jsonrpc": "2.0", "id": 1, "method": method,
                        "params": {"_meta": {META_CAPABILITIES: {}}},
                    });
                    if let Some(meta) = meta {
                        message["params"]["_meta"][META_VERSION] = json!(meta);
                    }
                    let body = message.to_string();
                    let request = Request {
                        mcp_method: Some(method),
                        ..post(body.as_bytes(), header)
                    };
                    let expected = match (method, header, meta) {
                        ("initialize", Some("2025-11-25"), _) => Legacy("2025-11-25"),
                        ("initialize", _, _) => Legacy(ASSUMED),
                        (_, Some("1999-01-01"), _) => Code(UNSUPPORTED_VERSION),
                        (_, header, Some(meta)) if header != Some(meta) => Code(HEADER_MISMATCH),
                        (_, Some(MODERN), Some(_)) => Modern,
                        (_, Some(MODERN), None) => Code(INVALID_PARAMS),
                        (_, Some(version), _) => Legacy(if version == "2025-11-25" {
                            "2025-11-25"
                        } else {
                            ASSUMED
                        }),
                        (_, None, _) => Legacy(ASSUMED),
                    };
                    assert_eq!(
                        decision(&parse(request)),
                        expected,
                        "{method} H={header:?} M={meta:?}"
                    );
                }
            }
        }
        // A `_meta` version that is not a string is absent: a 2025 request stays 2025's.
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":7}}}"#;
        assert_eq!(decision(&parse(post(body, None))), Legacy(ASSUMED));
    }

    /// C1, R1: `initialize` negotiates over the 2025 versions only: `2026-07-28` requested (in
    /// the body or the header) answers the newest 2025 version.
    #[tokio::test]
    async fn initialize_negotiates_legacy_versions_only() {
        assert_eq!(LATEST, "2025-11-25");
        assert!(!LEGACY_VERSIONS.contains(&MODERN));
        let response = answered("initialize", json!({"protocolVersion": MODERN})).await;
        assert_eq!(response["result"]["protocolVersion"], LATEST);
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28"}}"#;
        match parse(post(body, Some(MODERN))) {
            Parsed::Call(rpc) => assert_eq!(rpc.era(), Era::Legacy),
            other => panic!("{other:?}"),
        }
    }

    /// C3: the envelope checks of a 2026 request, in order; each names what failed, never its
    /// value.
    #[test]
    fn envelope_checks_in_order() {
        let call = |meta: Value| {
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "list_records", "arguments": {}, "_meta": meta}})
            .to_string()
        };
        // 1. the `_meta` version absent (everything else wrong too) is -32602.
        let body = call(json!({}));
        let parsed = parse(modern(body.as_bytes(), Some("ping"), Some("other")));
        assert_eq!(
            status_and_code(&parsed),
            (StatusCode::BAD_REQUEST, INVALID_PARAMS)
        );
        assert_eq!(data_of(&parsed), json!({"meta": META_VERSION}));
        // 2. the client capabilities absent or not an object.
        for capabilities in [None, Some(json!([])), Some(json!("all"))] {
            let mut meta = json!({META_VERSION: MODERN});
            if let Some(capabilities) = capabilities {
                meta[META_CAPABILITIES] = capabilities;
            }
            let body = call(meta);
            let parsed = parse(modern(body.as_bytes(), Some("ping"), Some("other")));
            assert_eq!(status_and_code(&parsed).1, INVALID_PARAMS);
            assert_eq!(data_of(&parsed), json!({"meta": META_CAPABILITIES}));
        }
        // 3. `Mcp-Method` absent or not the body's.
        let body = call(json!({META_VERSION: MODERN, META_CAPABILITIES: {}}));
        for method in [None, Some("tools/list"), Some("TOOLS/CALL")] {
            let parsed = parse(modern(body.as_bytes(), method, Some("other")));
            assert_eq!(status_and_code(&parsed).1, HEADER_MISMATCH, "{method:?}");
            assert_eq!(data_of(&parsed), json!({"header": "Mcp-Method"}));
        }
        // 4. `Mcp-Name` absent or not the body's name.
        for name in [None, Some("other"), Some("list_records ")] {
            let parsed = parse(modern(body.as_bytes(), Some("tools/call"), name));
            assert_eq!(status_and_code(&parsed).1, HEADER_MISMATCH, "{name:?}");
            assert_eq!(data_of(&parsed), json!({"header": "Mcp-Name"}));
            assert!(!data_of(&parsed).to_string().contains("other"));
        }
        assert!(matches!(
            parse(modern(
                body.as_bytes(),
                Some("tools/call"),
                Some("list_records")
            )),
            Parsed::Call(_)
        ));
        // `resources/read` names its URI; a non-string name or URI is a mismatch, before any
        // argument check; a method without a name reads no `Mcp-Name`.
        let read = modern_body("resources/read", json!({"uri": "kn://collections"}));
        assert!(matches!(
            parse(modern(
                &read,
                Some("resources/read"),
                Some("kn://collections")
            )),
            Parsed::Call(_)
        ));
        let read = modern_body("resources/read", json!({"uri": 7}));
        assert_eq!(
            status_and_code(&parse(modern(&read, Some("resources/read"), Some("7")))).1,
            HEADER_MISMATCH
        );
        let unnamed = modern_body("tools/call", json!({"arguments": {}}));
        assert_eq!(
            status_and_code(&parse(modern(&unnamed, Some("tools/call"), None))).1,
            HEADER_MISMATCH
        );
        let list = modern_body("tools/list", json!({}));
        assert!(matches!(
            parse(modern(&list, Some("tools/list"), Some("anything"))),
            Parsed::Call(_)
        ));
    }

    /// C3: the whole order of a `POST`: the transport checks, the JSON parse and the batch, the
    /// era and version, the envelope, then the method.
    #[test]
    fn post_checks_in_order() {
        let bad_version = Some("1999-01-01");
        // 415 before anything in the body.
        let request = Request {
            content_type: Some("text/plain"),
            ..post(b"{", bad_version)
        };
        assert_eq!(
            status_and_code(&parse(request)).0,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        // The parse and the batch before the version: the version check needs the body.
        assert_eq!(
            status_and_code(&parse(post(b"{", bad_version))).1,
            PARSE_ERROR
        );
        assert_eq!(
            status_and_code(&parse(post(b"[]", bad_version))).1,
            INVALID_REQUEST
        );
        // The version before the envelope: no `_meta`, an unsupported header.
        let bare = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        assert_eq!(
            status_and_code(&parse(post(bare, bad_version))).1,
            UNSUPPORTED_VERSION
        );
        // The envelope before the method: a missing `_meta` on an unknown method is -32602.
        let unknown = br#"{"jsonrpc":"2.0","id":1,"method":"prompts/list"}"#;
        assert_eq!(
            status_and_code(&parse(modern(unknown, Some("prompts/list"), None))),
            (StatusCode::BAD_REQUEST, INVALID_PARAMS)
        );
        // Then the method: C5's `404` with a JSON-RPC `-32601` naming the request's id.
        for method in [
            "ping",
            "prompts/list",
            "logging/setLevel",
            "resources/subscribe",
        ] {
            let body = modern_body(method, json!({}));
            let parsed = parse(modern(&body, Some(method), None));
            assert_eq!(
                status_and_code(&parsed),
                (StatusCode::NOT_FOUND, METHOD_NOT_FOUND),
                "{method}"
            );
            let Parsed::Refused(_, body, era) = parsed else {
                unreachable!()
            };
            assert_eq!(body["id"], 9);
            assert_eq!(era, Some(Era::Modern));
        }
        for method in MODERN_METHODS {
            let params = match method {
                "tools/call" => json!({"name": "x"}),
                "resources/read" => json!({"uri": "x"}),
                _ => json!({}),
            };
            let body = modern_body(method, params);
            assert!(
                matches!(
                    parse(modern(&body, Some(method), Some("x"))),
                    Parsed::Call(_)
                ),
                "{method}"
            );
        }
    }

    /// C3: a name in the revision's base64 form is decoded (standard alphabet, padded, strict,
    /// UTF-8) before the comparison; one that does not decode is a mismatch.
    #[test]
    fn base64_sentinel_names_decode() {
        assert_eq!(header_text("plain").as_deref(), Some("plain"));
        assert_eq!(
            header_text("=?base64?SGVsbG8sIOS4lueVjA==?=").as_deref(),
            Some("Hello, 世界")
        );
        for bad in [
            "=?base64?SGVsbG8sIOS4lueVjA?=", // no padding
            "=?base64?SGVs bG8=?=",          // whitespace
            "=?base64?SGVsbG8-_w==?=",       // URL-safe alphabet
            "=?base64?SGVsbG9=?=",           // trailing bits
            "=?base64?/w==?=",               // not UTF-8
            "=?BASE64?SGVsbG8=?=",           // not the sentinel: compared as is
        ] {
            let decoded = header_text(bad);
            assert!(
                decoded.is_none() || decoded.as_deref() == Some(bad),
                "{bad}: {decoded:?}"
            );
        }
        let body = modern_body("tools/call", json!({"name": "Hello, 世界"}));
        assert!(matches!(
            parse(modern(
                &body,
                Some("tools/call"),
                Some("=?base64?SGVsbG8sIOS4lueVjA==?=")
            )),
            Parsed::Call(_)
        ));
        assert_eq!(
            status_and_code(&parse(modern(
                &body,
                Some("tools/call"),
                Some("=?base64?SGVsbG8sIOS4lueVjA?=")
            )))
            .1,
            HEADER_MISMATCH
        );
        // A name that looks like the sentinel is sent encoded; sent as is it does not decode.
        let looks = modern_body("tools/call", json!({"name": "=?base64?x?="}));
        assert_eq!(
            status_and_code(&parse(modern(
                &looks,
                Some("tools/call"),
                Some("=?base64?x?=")
            )))
            .1,
            HEADER_MISMATCH
        );
    }

    /// C3: a 2025-era request reads no routing header and needs no `_meta`.
    #[test]
    fn a_2025_request_skips_the_envelope_checks() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"x"}}"#;
        for version in [
            None,
            Some("2025-11-25"),
            Some("2025-06-18"),
            Some("2025-03-26"),
        ] {
            let request = Request {
                mcp_method: Some("ping"),
                mcp_name: Some("other"),
                ..post(body, version)
            };
            assert_eq!(
                decision(&parse(request)),
                Decision::Legacy(version.unwrap_or(ASSUMED))
            );
        }
    }

    /// C3, C5: a 2026 notification gets no envelope check and is `202`.
    #[test]
    fn a_2026_notification_skips_the_envelope_checks() {
        let body = br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#;
        assert_eq!(
            parse(modern(body, None, None)),
            Parsed::Accepted("notifications/cancelled".to_owned(), Some(Era::Modern))
        );
    }

    /// C6: `server/discover` reads nothing from the platform: the install's settings only.
    #[tokio::test]
    async fn discover_reads_nothing() {
        let fake = Fake::new(Vec::new());
        let own: Map<String, Value> =
            serde_json::from_value(json!({"instructions": "Be brief.", LIST_TTL_KEY: 5000}))
                .unwrap();
        let response = answer(
            &modern_rpc("server/discover", json!({})),
            &fake,
            &Settings::of(&own),
            "1.11.0",
            &Metrics::global(),
            None,
        )
        .await;
        assert!(fake.requests.lock().unwrap().is_empty());
        let result = &response["result"];
        assert_eq!(result["resultType"], "complete");
        assert_eq!(result["supportedVersions"], json!(VERSIONS));
        assert!(
            result["instructions"]
                .as_str()
                .unwrap()
                .starts_with("Be brief.")
        );
        assert_eq!(result["ttlMs"], 5000);
        assert_eq!(result["cacheScope"], "private");
        assert_eq!(
            result["_meta"][META_SERVER_INFO],
            json!({"name": "kn-mcp", "title": "Kelta MCP", "version": "1.11.0"})
        );
    }

    /// C6: the 2026 capabilities carry no `listChanged` or `subscribe` flag, and name MCP Apps.
    #[tokio::test]
    async fn discover_omits_list_changed_and_subscribe() {
        let response =
            &answered_modern("server/discover", json!({}), &Settings::default()).await[0];
        let capabilities = &response["result"]["capabilities"];
        assert_eq!(
            capabilities,
            &json!({"tools": {}, "resources": {}, "extensions": {"io.modelcontextprotocol/ui": {}}})
        );
        assert!(!capabilities.to_string().contains("listChanged"));
        assert!(!capabilities.to_string().contains("subscribe"));
    }

    /// C7: `serverInfo` and `resultType` join a result's own `_meta` (a view's `ui`), never
    /// replace it.
    #[test]
    fn server_info_merges_into_a_view_results_meta() {
        let mut result = json!({
            "content": [{"type": "text", "text": "a view"}],
            "_meta": {"ui": {"resourceUri": "ui://kn-mcp/view"}},
        });
        complete(&mut result, "1.11.0");
        assert_eq!(result["resultType"], "complete");
        assert_eq!(
            result["_meta"]["ui"],
            json!({"resourceUri": "ui://kn-mcp/view"})
        );
        assert_eq!(result["_meta"][META_SERVER_INFO]["name"], "kn-mcp");
        assert_eq!(result["content"][0]["text"], "a view");
    }

    /// C7: every 2026 result is complete with the server's identity; the lists and the reads carry
    /// the install's `ttlMs` and a private scope; a tool result does not.
    #[tokio::test]
    async fn modern_results_carry_the_envelope() {
        let settings = Settings::default();
        for method in ["tools/list", "resources/list", "resources/templates/list"] {
            let response = &answered_modern(method, json!({}), &settings).await[0];
            let result = &response["result"];
            assert_eq!(result["resultType"], "complete", "{method}");
            assert_eq!(result["ttlMs"], DEFAULT_LIST_TTL_MS, "{method}");
            assert_eq!(result["cacheScope"], "private", "{method}");
            assert!(result["_meta"][META_SERVER_INFO].is_object(), "{method}");
        }
        let doc =
            &answered_modern("resources/read", json!({"uri": "kn://docs/api"}), &settings).await[0];
        assert_eq!(doc["result"]["ttlMs"], DEFAULT_LIST_TTL_MS);
        let call = &answered_modern(
            "tools/call",
            json!({"name": "no_such_tool", "arguments": {}}),
            &settings,
        )
        .await[0];
        assert_eq!(call["error"]["code"], INVALID_PARAMS);
        // The 2025 era is unchanged: no envelope member.
        let legacy = answered("resources/list", json!({})).await;
        assert!(legacy["result"].get("resultType").is_none());
        assert!(legacy["result"].get("ttlMs").is_none());
        assert!(legacy["result"].get("_meta").is_none());
    }

    /// C8: resource not found is `-32602` in the 2026 era and `-32002` in 2025's.
    #[tokio::test]
    async fn resource_not_found_per_era() {
        let read = json!({"uri": "kn://docs/none"});
        let modern =
            &answered_modern("resources/read", read.clone(), &Settings::default()).await[0];
        assert_eq!(modern["error"]["code"], INVALID_PARAMS);
        assert_eq!(
            answered("resources/read", read).await["error"]["code"],
            RESOURCE_NOT_FOUND
        );
    }

    /// C9: no 2026 result asks the client for input, and kn-mcp never sends it a request.
    #[tokio::test]
    async fn no_result_asks_for_input() {
        let settings = Settings::default();
        for (method, params) in [
            ("server/discover", json!({})),
            ("tools/list", json!({})),
            ("resources/list", json!({})),
            ("resources/read", json!({"uri": "kn://docs/api"})),
            (
                "subscriptions/listen",
                json!({"notifications": {"toolsListChanged": true}}),
            ),
        ] {
            for message in answered_modern(method, params, &settings).await {
                if let Some(result) = message.get("result") {
                    assert_eq!(result["resultType"], "complete", "{method}");
                }
                assert!(
                    message.get("method").is_none_or(|m| m
                        .as_str()
                        .is_some_and(|m| m.starts_with("notifications/")))
                );
            }
        }
        let source = include_str!("transport.rs");
        assert!(!source.contains(concat!("\"input", "_required\"")));
        assert!(!source.contains(concat!("inputRe", "quests")));
    }

    /// C9: a `logLevel` in `_meta` sends no `notifications/message`: one answer only.
    #[tokio::test]
    async fn a_log_level_sends_no_message() {
        let params = json!({"_meta": {"io.modelcontextprotocol/logLevel": "debug"}});
        let messages = answered_modern("tools/list", params, &Settings::default()).await;
        assert_eq!(messages.len(), 1);
        assert!(messages[0].get("result").is_some());
    }

    /// C12: `subscriptions/listen` is acknowledged with an empty set, then completed.
    #[tokio::test]
    async fn listen_acknowledges_an_empty_set() {
        let params = json!({"notifications": {"toolsListChanged": true, "resourceSubscriptions": ["kn://collections"]}});
        let messages = answered_modern("subscriptions/listen", params, &Settings::default()).await;
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0],
            json!({"jsonrpc": "2.0", "method": "notifications/subscriptions/acknowledged",
                "params": {"_meta": {META_SUBSCRIPTION: 9}, "notifications": {}}})
        );
        assert_eq!(messages[1]["id"], 9);
        assert_eq!(messages[1]["result"]["resultType"], "complete");
        assert_eq!(messages[1]["result"]["_meta"][META_SUBSCRIPTION], 9);
    }

    /// C10: an unsupported version is logged only when it has a version's shape.
    #[test]
    fn refused_version_logs_only_a_version_shape() {
        assert_eq!(version_shape(Some("2027-01-01")), "2027-01-01");
        assert_eq!(version_shape(Some(" 2027-01-01 ")), "2027-01-01");
        for other in [
            None,
            Some(""),
            Some("acme-tenant-secret"),
            Some("2027-1-01"),
            Some("2027-01-011"),
            Some("2027/01/01"),
            Some("v2027-01-1"),
        ] {
            assert_eq!(version_shape(other), "other", "{other:?}");
        }
    }

    /// C10: the refusal log names the JSON-RPC code and, for `-32022` only, the version's shape.
    #[test]
    fn refusal_logs_its_code() {
        let ping = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let refusal = |parsed: Parsed| match parsed {
            Parsed::Refused(_, body, _) => body,
            other => panic!("{other:?}"),
        };
        let body = refusal(parse(post(ping, Some("1999-01-01"))));
        assert_eq!(
            RefusalLog::of(&body, Some("1999-01-01")),
            RefusalLog {
                reason: Some("Unsupported protocol version"),
                code: Some(UNSUPPORTED_VERSION),
                requested: Some("1999-01-01"),
            }
        );
        let body = refusal(parse(post(ping, Some("secret-value"))));
        assert_eq!(
            RefusalLog::of(&body, Some("secret-value")).requested,
            Some("other")
        );
        let body = refusal(parse(post(b"{", None)));
        assert_eq!(
            RefusalLog::of(&body, None),
            RefusalLog {
                reason: Some("Parse error"),
                code: Some(PARSE_ERROR),
                requested: None
            }
        );
    }

    /// C11: an install whose `route.settings` has no `list-ttl-ms` serves the 2025 versions only:
    /// a 2026 header is `-32022` naming them, and `initialize` still works.
    #[test]
    fn an_install_without_list_ttl_serves_2025_only() {
        let held = Settings::of(&Map::new());
        assert_eq!(held.list_ttl_ms, None);
        assert_eq!(held.served(), LEGACY_VERSIONS);
        let current: Map<String, Value> =
            serde_json::from_value(json!({LIST_TTL_KEY: 60000})).unwrap();
        assert_eq!(Settings::of(&current).served(), VERSIONS);
        let out_of_range: Map<String, Value> =
            serde_json::from_value(json!({LIST_TTL_KEY: 3_600_001})).unwrap();
        assert_eq!(
            Settings::of(&out_of_range).list_ttl_ms,
            Some(DEFAULT_LIST_TTL_MS)
        );
        let body = modern_body("tools/list", json!({}));
        let request = Request {
            served: held.served(),
            ..modern(&body, Some("tools/list"), None)
        };
        let parsed = parse(request);
        assert_eq!(
            status_and_code(&parsed),
            (StatusCode::BAD_REQUEST, UNSUPPORTED_VERSION)
        );
        assert_eq!(
            data_of(&parsed),
            json!({"supported": LEGACY_VERSIONS, "requested": MODERN})
        );
        let initialize = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let request = Request {
            served: held.served(),
            ..post(initialize, None)
        };
        assert!(matches!(parse(request), Parsed::Call(_)));
    }

    /// C12 through the route: a 2026 `subscriptions/listen` is two events on one stream, the
    /// acknowledgement then the result; a 2026 `tools/list` needs no `initialize`.
    #[tokio::test]
    async fn a_2026_call_through_the_route() {
        use crate::route_harness::{Harness, messages_of};
        let harness = Harness::start(60_000, std::time::Duration::ZERO).await;
        let settings: Map<String, Value> =
            serde_json::from_value(json!({LIST_TTL_KEY: 60000})).unwrap();
        let listen: Value =
            serde_json::from_slice(&modern_body("subscriptions/listen", json!({}))).unwrap();
        let answer = harness
            .post_with(
                &listen,
                &[
                    ("mcp-protocol-version", MODERN),
                    ("mcp-method", "subscriptions/listen"),
                ],
                settings.clone(),
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK);
        let messages = messages_of(&answer);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(
            messages[0]["method"],
            "notifications/subscriptions/acknowledged"
        );
        assert_eq!(messages[1]["result"]["resultType"], "complete");
        let list: Value = serde_json::from_slice(&modern_body("tools/list", json!({}))).unwrap();
        let answer = harness
            .post_with(
                &list,
                &[
                    ("mcp-protocol-version", MODERN),
                    ("mcp-method", "tools/list"),
                ],
                settings,
            )
            .await;
        let messages = messages_of(&answer);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["result"]["cacheScope"], "private");
        // Without `list-ttl-ms` in the claim, the same request is refused: a 2025-only install.
        let held = harness
            .post_with(
                &list,
                &[
                    ("mcp-protocol-version", MODERN),
                    ("mcp-method", "tools/list"),
                ],
                Map::new(),
            )
            .await;
        assert_eq!(held.status, StatusCode::BAD_REQUEST);
    }
}
