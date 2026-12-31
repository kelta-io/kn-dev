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
//! No session is kept: each request carries the call's delegated token
//! ([`crate::platform::Platform`]) and the install's settings (the call's signed
//! `route.settings`), and any replica answers any request. A process keeps the catalog's parts it
//! read for a token ([`crate::cache`], kn-dev spec p8/37 R7–R15), so a call reads what it needs
//! only when no kept part answers it.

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
use crate::cache::{CatalogCache, Key, Shape};
use crate::catalog::{Catalog, Limits, TOOL_NAMES};
use crate::components::DESCRIBE_VIEW_COMPONENTS;
use crate::describe::{self, DESCRIBE_TOOL, Definition};
use crate::metrics::{
    Metrics, Phase, RequestOutcome, ToolOutcome, ViewRequestOutcome, method_label,
};
use crate::open::{Opening, Slots, VIEW_OPEN, ViewCores};
use crate::operations::{self, Operations};
use crate::parts::{self, Kept, Needs, Read, Source};
use crate::platform::{Api, ApiError, Observed, Platform};
use crate::reports::{self, DESCRIBE_REPORT_FORMAT, SHOW_REPORT};
use crate::resources::{self, ReadError};
use crate::results::{self, Over};
use crate::servers::Address;
use crate::tools::{self, ToolResult};
use crate::view::{self, SavedViews};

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

/// The packaged instructions (C17) of the user address, used when the install's `instructions` is
/// null.
pub const INSTRUCTIONS: &str = include_str!("../../../instructions.md");
/// The admin address's, which no setting replaces (kn-dev spec p8/41 R28).
pub const INSTRUCTIONS_ADMIN: &str = include_str!("../../../instructions-admin.md");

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
    /// `max-view-open-reads` (kn-dev spec p8/37 R19, C5): 0 turns `view_open` off.
    pub max_view_open_reads: usize,
    /// `view-open-wait-ms` (kn-dev spec p8/37 R19, C5).
    pub view_open_wait_ms: u64,
    /// `max-listed-collection-names` (kn-dev spec p8/37 R23, C5).
    pub max_listed_collection_names: usize,
    /// `max-listed-tool-bytes` (kn-dev spec p8/41 R1).
    pub max_listed_tool_bytes: usize,
    /// `max-model-result-bytes` (kn-dev spec p8/41 R18).
    pub max_model_result_bytes: usize,
    /// The address the call came to, from its route (kn-dev spec p8/41 R14), not a module setting.
    pub address: Address,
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
    /// `limits.viewOpenWaitMs` (kn-dev spec p8/37 R19b): `view-open-wait-ms`, 0 when `view_open`
    /// is off.
    pub view_open_wait_ms: u64,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            origin: String::new(),
            slug: String::new(),
            max_relays_in_flight: DEFAULT_VIEW_RELAYS_IN_FLIGHT,
            view_open_wait_ms: DEFAULT_VIEW_OPEN_WAIT_MS,
        }
    }
}

/// `max-in-flight-per-caller`'s default (kn-dev spec p8/21 R6, C4).
pub const DEFAULT_MAX_IN_FLIGHT_PER_CALLER: usize = 8;
/// `max-view-relays-in-flight`'s default, and the View's bound when a result names none (R9).
pub const DEFAULT_VIEW_RELAYS_IN_FLIGHT: usize = 4;
/// `max-view-open-reads`'s default (kn-dev spec p8/37 C5).
pub const DEFAULT_MAX_VIEW_OPEN_READS: usize = 40;
/// `view-open-wait-ms`'s default (kn-dev spec p8/37 C5).
pub const DEFAULT_VIEW_OPEN_WAIT_MS: u64 = 1_500;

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
            max_view_open_reads: DEFAULT_MAX_VIEW_OPEN_READS,
            view_open_wait_ms: DEFAULT_VIEW_OPEN_WAIT_MS,
            max_listed_collection_names: crate::catalog::DEFAULT_MAX_LISTED_COLLECTION_NAMES,
            max_listed_tool_bytes: describe::DEFAULT_MAX_LISTED_TOOL_BYTES,
            max_model_result_bytes: results::DEFAULT_MAX_MODEL_RESULT_BYTES,
            address: Address::User,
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
            max_view_open_reads: bounded("max-view-open-reads", 0, 100, d.max_view_open_reads),
            view_open_wait_ms: values
                .get("view-open-wait-ms")
                .and_then(Value::as_u64)
                .filter(|value| (100..=10_000).contains(value))
                .unwrap_or(d.view_open_wait_ms),
            max_listed_collection_names: bounded(
                "max-listed-collection-names",
                1,
                2_000,
                d.max_listed_collection_names,
            ),
            max_listed_tool_bytes: bounded(
                "max-listed-tool-bytes",
                2_048,
                65_536,
                d.max_listed_tool_bytes,
            ),
            max_model_result_bytes: bounded(
                "max-model-result-bytes",
                16_384,
                4_194_304,
                d.max_model_result_bytes,
            ),
            address: Address::User,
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
            max_listed_collection_names: self.max_listed_collection_names,
            address: self.address,
        }
    }

    /// The bounds the catalog's parts are read with.
    pub fn bounds(&self) -> parts::Bounds {
        parts::Bounds {
            catalog: self.limits(),
            automation: self.automation_limits(),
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

    /// The bytes a result of `tool` may be (kn-dev spec p8/41 R18, R19).
    pub fn result_bytes(&self, tool: &str) -> usize {
        results::bound(tool, self.max_model_result_bytes, self.max_result_bytes)
    }

    /// The instructions `initialize` and `server/discover` answer (kn-dev spec p8/41 R28: the
    /// install's own replace the user address's only); when the address's enabled toolsets hold
    /// more operation tools than `max-operation-tools`, they say a caller's list may be cut (spec
    /// p8/05 C7).
    pub fn instructions(&self) -> String {
        let mut text = match self.address {
            Address::User => self
                .instructions
                .as_deref()
                .unwrap_or_else(|| INSTRUCTIONS.trim()),
            Address::Admin => INSTRUCTIONS_ADMIN.trim(),
        }
        .to_owned();
        if self.operations.may_cut(self.address) {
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
    cache: Option<CatalogCache>,
    view_cores: ViewCores,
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
            cache: None,
            view_cores: ViewCores::default(),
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

    /// These handlers with the process's catalog cache (kn-dev spec p8/37 R7), which only
    /// [`crate::wiring`]'s followers drop entries of.
    #[must_use]
    pub fn with_cache(mut self, cache: CatalogCache) -> Self {
        self.cache = Some(cache);
        self
    }

    /// These handlers with the process's places for a view's core (kn-dev spec p8/37 R17a).
    #[must_use]
    pub fn with_view_cores(mut self, cores: ViewCores) -> Self {
        self.view_cores = cores;
        self
    }

    /// Registers the route of each [`Address`] (an `sse` route) on `builder`. They share the
    /// settings, the cache and the in-flight bounds: one person's calls count together.
    pub fn register(self, builder: kn_module::Builder) -> kn_module::Builder {
        let mut builder = builder.in_flight(self.in_flight.clone());
        for address in Address::ALL {
            let mcp = self.clone();
            builder = builder.sse(address.route(), move |call| {
                let mcp = mcp.clone();
                async move { mcp.serve(address, call).await }
            });
        }
        builder
    }

    /// One route call: a refusal or a `202` as a plain answer, a request as a one-event stream.
    ///
    /// # Errors
    /// The plain answer (boxed, as the SDK's `sse` handler takes it).
    pub async fn serve(
        &self,
        address: Address,
        call: RouteCall,
    ) -> Result<impl Stream<Item = SseEvent> + Send + use<>, Box<RouteAnswer>> {
        let headers = headers_of(&call);
        let mut settings = Settings::of(call.settings());
        settings.address = address;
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
            view_open_wait_ms: if settings.max_view_open_reads == 0 {
                0
            } else {
                settings.view_open_wait_ms
            },
        };
        let deadline = call.deadline().map(|deadline| {
            tokio::time::Instant::now()
                + deadline.saturating_duration_since(std::time::Instant::now())
        });
        let (version, metrics) = (self.version.clone(), self.metrics.clone());
        let (cache, cores) = (self.cache.clone(), self.view_cores.clone());
        let label = method_label(&rpc.method);
        let era = rpc.era().label();
        let span = tracing::info_span!(
            "mcp.request",
            mcp.address = address.name(),
            mcp.method = label,
            mcp.era = era,
            mcp.tool = tracing::field::Empty,
            mcp.operation = tracing::field::Empty
        );
        let events = futures::stream::once(
            async move {
                let platform = call.platform();
                let host = Host {
                    kept: platform
                        .as_ref()
                        .and_then(|client| kept_for(&call, client, &settings, cache?)),
                    cores,
                    slots: Some(Box::new(|| {
                        call.try_admit(Some(settings.max_in_flight_per_caller))
                    })),
                };
                let api: Box<dyn Api + '_> = match platform {
                    Some(client) => Box::new(Platform(client)),
                    None => Box::new(NoPlatform),
                };
                let started = std::time::Instant::now();
                let messages = answer_all(
                    &rpc,
                    api.as_ref(),
                    &settings,
                    &version,
                    &metrics,
                    deadline,
                    &host,
                )
                .await;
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
                drop(host);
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

/// The cache and `call`'s key in it (kn-dev spec p8/37 R9): the digest of the delegated token, the
/// tenant, the user and the settings that shape a part. A call without one of them has no entry.
fn kept_for(
    call: &RouteCall,
    client: &kn_module::PlatformClient<'_>,
    settings: &Settings,
    cache: CatalogCache,
) -> Option<Kept> {
    let user = uuid::Uuid::try_parse(&call.caller()?.sub).ok()?;
    Some(Kept {
        cache,
        key: Key {
            token: client.authority_digest(),
            tenant: call.context().tenant_id()?,
            user,
            shape: Shape {
                max_collections: settings.max_collections,
                max_flows: settings.max_flows,
                max_action_tools: settings.max_action_tools,
            },
        },
    })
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

/// What a call uses of the process that runs it, beside its own platform client.
#[derive(Default)]
pub struct Host<'c> {
    /// The catalog cache and the call's key (kn-dev spec p8/37 R9); `None` for a call whose
    /// authority is not wholly known, which then reads as if the cache were off.
    pub kept: Option<Kept>,
    /// The process's places for a view's core (kn-dev spec p8/37 R17a).
    pub cores: ViewCores,
    /// The in-flight slots of a `view_open`'s further reads (R19d); `None` in a process without
    /// a limiter.
    pub slots: Option<Slots<'c>>,
}

impl Host<'_> {
    /// The parts of `api`'s caller for one attempt of a call.
    fn source<'a>(
        &'a self,
        api: &'a dyn Api,
        settings: &Settings,
        metrics: &'a Metrics,
        deadline: Option<tokio::time::Instant>,
    ) -> Source<'a> {
        Source::new(api, settings.bounds(), settings.reach, metrics)
            .with_cache(self.kept.as_ref(), deadline)
    }
}

/// Every tool `settings.address` has for the caller of `catalog` and `automation`, in the list's
/// order: the one assembly `tools/list`, `describe_tool` and the byte budget's test share (kn-dev
/// spec p8/41 R10).
///
/// The record and config tools; then the view tools (kn-dev spec p8/08 C5), `view_open` beside
/// `view_request` unless its reads are 0 (p8/37 R16, C5), the blocks a view may place (p8/17 R4)
/// and `describe_tool` (p8/41 R3); then spec p5/16's and the action tools; then the operation
/// tools by toolset and name (spec p8/05 C7).
fn definitions(
    settings: &Settings,
    catalog: &Catalog,
    automation: &Automation,
    saved: Option<&SavedViews>,
) -> Vec<Definition> {
    let mut tools: Vec<Definition> = Vec::new();
    if !settings.reach.catalog_refused() {
        tools.extend(catalog.definitions());
    }
    tools.extend(view::definitions(catalog, saved));
    if view::listed(catalog) && settings.max_view_open_reads > 0 {
        tools.push(crate::open::definition());
    }
    tools.extend(crate::components::definition(catalog));
    tools.push(Definition::own(describe::tool()));
    tools.extend(automation.definitions());
    let operations = Operations::of(catalog, &settings.operations);
    tools.extend(operations.definitions());
    // Kn-dev spec p11/01 R47: the definition `preview_report` takes, beside it.
    if reports::listed(&operations) {
        tools.push(Definition::own(reports::tool()));
    }
    // Kn-dev spec p11/03 R6: a report drawn in the chat, for whoever runs reports.
    if reports::show_listed(catalog, &operations) {
        tools.push(Definition::own(reports::show_tool()));
    }
    // Kn-dev spec p9/06 R54, R67: below the root, only the tools whose operations are `reach` or
    // `self`, and none that needs a refused catalog read. Kn-dev spec p8/41 R16: only the
    // address's.
    tools.retain(|tool| {
        settings.reach.admits_tool(tool.name()) && settings.address.admits(tool.name())
    });
    tools
}

/// `definition` as `tools/list` shows it: a long enum of collections is described, not repeated
/// (kn-dev spec p8/37 R23), and the tool is within `max-listed-tool-bytes` (p8/41 R1).
fn listed(settings: &Settings, catalog: &Catalog, definition: &Definition) -> Value {
    definition.listed(settings.max_listed_tool_bytes, |tool| catalog.listed(tool))
}

/// The `tools/list` answer's tools.
fn assemble(
    settings: &Settings,
    catalog: &Catalog,
    automation: &Automation,
    saved: Option<&SavedViews>,
) -> Vec<Value> {
    definitions(settings, catalog, automation, saved)
        .iter()
        .map(|definition| listed(settings, catalog, definition))
        .collect()
}

/// What `show_view` offers of the saved views where they are not read: any name (kn-dev spec p8/41
/// R5).
fn unread_views(settings: &Settings) -> Option<SavedViews> {
    (settings.max_listed_views > 0).then(|| SavedViews {
        views: Vec::new(),
        more: true,
    })
}

/// `tools/list`'s tools for this caller. Its parts are always read, and kept for the calls that
/// follow (kn-dev spec p8/37 R8).
async fn list_tools(
    api: &dyn Api,
    settings: &Settings,
    source: &Source<'_>,
) -> Result<Vec<Value>, ApiError> {
    let Read {
        catalog,
        automation,
    } = source.read(Needs::list(settings.address), None).await?;
    // Kn-dev spec p8/10 R9: the offered views are read here, only for a caller who gets them.
    let saved = if view::listed(&catalog) {
        view::saved_views(api, settings.max_listed_views).await
    } else {
        None
    };
    Ok(assemble(settings, &catalog, &automation, saved.as_ref()))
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
    host: &Host<'_>,
) -> Vec<Value> {
    if rpc.era() == Era::Modern && rpc.method == "subscriptions/listen" {
        return listen(&rpc.id, settings.address, version);
    }
    vec![answer(rpc, api, settings, version, metrics, deadline, host).await]
}

/// Kn-dev spec p8/12 C12: kn-mcp honours no notification type, so `subscriptions/listen` is
/// acknowledged with an empty set, then completed; the stream then closes.
fn listen(id: &Value, address: Address, version: &str) -> Vec<Value> {
    let acknowledged = json!({
        "jsonrpc": "2.0",
        "method": "notifications/subscriptions/acknowledged",
        "params": {"_meta": {META_SUBSCRIPTION: id}, "notifications": {}},
    });
    let mut result = json!({"_meta": {META_SUBSCRIPTION: id}});
    complete(&mut result, address, version);
    vec![
        acknowledged,
        json!({"jsonrpc": "2.0", "id": id, "result": result}),
    ]
}

/// The server's identity (kn-dev spec p8/12 C6, C7): each address its own (p8/41 R28).
fn server_info(address: Address, version: &str) -> Value {
    json!({"name": address.server_name(), "title": address.server_title(), "version": version})
}

/// Kn-dev spec p8/12 C7: `resultType: "complete"` and `serverInfo` merged into the result's own
/// `_meta`, never replacing it.
fn complete(result: &mut Value, address: Address, version: &str) {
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
        meta.insert(META_SERVER_INFO.to_owned(), server_info(address, version));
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
    host: &Host<'_>,
) -> Value {
    let id = rpc.id.clone();
    let modern = rpc.era() == Era::Modern;
    let result = match rpc.method.as_str() {
        "initialize" if !modern => Ok(initialize(&rpc.params, settings, version)),
        "ping" if !modern => Ok(json!({})),
        "server/discover" if modern => Ok(discover(settings)),
        "tools/list" => {
            let source = host.source(api, settings, metrics, deadline).fresh();
            list_tools(api, settings, &source)
                .await
                .map(|tools| {
                    let answer = json!({"tools": tools});
                    metrics.tools_list_bytes(describe::size_of(&answer));
                    answer
                })
                .map_err(|error| platform(&error))
        }
        "tools/call" => tools_call(&rpc.params, api, settings, metrics, deadline, host).await,
        "resources/list" => Ok(json!({"resources": resources::list(settings.address)})),
        "resources/templates/list" => {
            Ok(json!({"resourceTemplates": resources::templates(settings.address)}))
        }
        "resources/read" => match rpc.params.get("uri").and_then(Value::as_str) {
            None => Err((
                INVALID_PARAMS,
                "Invalid params: uri is required".to_owned(),
                None,
            )),
            Some(uri) => match read_resource(uri, api, settings, metrics, deadline, host).await {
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
                complete(&mut result, settings.address, version);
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
        "serverInfo": server_info(settings.address, version),
        "instructions": settings.instructions(),
    })
}

/// `resources/read` of `uri`. A resource that is not found by a kept part is looked for again on a
/// fresh one (kn-dev spec p8/37 R10).
async fn read_resource(
    uri: &str,
    api: &dyn Api,
    settings: &Settings,
    metrics: &Metrics,
    deadline: Option<tokio::time::Instant>,
    host: &Host<'_>,
) -> Result<Value, ReadError> {
    let source = host.source(api, settings, metrics, deadline);
    match resources::read(uri, api, &source, metrics).await {
        Err(ReadError::NotFound) if source.held() => {
            resources::read(uri, api, &source.fresh(), metrics).await
        }
        read => read,
    }
}

/// The metrics' label of tool `name`, `None` when no tool has it. Spec p5/16 C19: a module-action
/// tool's is `module_action`, never its key; spec p8/05 C12: an operation tool's is
/// `operation:<toolset>`.
fn label_of(name: &str) -> Option<&'static str> {
    TOOL_NAMES
        .iter()
        .chain(crate::view::VIEW_TOOL_NAMES.iter())
        .chain(
            [
                DESCRIBE_VIEW_COMPONENTS,
                DESCRIBE_TOOL,
                DESCRIBE_REPORT_FORMAT,
            ]
            .iter(),
        )
        .chain(AUTOMATION_TOOL_NAMES.iter())
        .copied()
        .find(|t| *t == name)
        .or_else(|| automation::is_action_name(name).then_some(automation::MODULE_ACTION))
        .or_else(|| {
            operations::generated(name)
                .or_else(|| operations::draft(name))
                .map(|op| operations::label_of(op.toolset.as_deref().unwrap_or_default()))
        })
}

async fn tools_call(
    params: &Value,
    api: &dyn Api,
    settings: &Settings,
    metrics: &Metrics,
    deadline: Option<tokio::time::Instant>,
    host: &Host<'_>,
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
    let began = tokio::time::Instant::now();
    let unknown = || (INVALID_PARAMS, "Unknown tool".to_owned(), None);
    let (Some(label), Some(mut needs)) = (label_of(name), parts::needs(name)) else {
        return Err(unknown());
    };
    // Kn-dev spec p8/41 R16: the address is a limit, before any platform request.
    if !settings.address.admits(name) {
        return Err(
            match settings.address.elsewhere(name, &settings.workspace) {
                Some(message) => (INVALID_PARAMS, message, None),
                None => unknown(),
            },
        );
    }
    // Kn-dev spec p9/06 R54: a tool left out of this caller's list is unknown.
    if !settings.reach.admits_tool(name) {
        return Err(unknown());
    }
    tracing::Span::current().record("mcp.tool", label);
    let started = std::time::Instant::now();
    if name == DESCRIBE_TOOL {
        if let Some(refused) = describe_refused(&arguments, settings) {
            metrics.tool_call(DESCRIBE_TOOL, refused.outcome, started.elapsed());
            return Ok(refused.to_json());
        }
        needs = Needs::list(settings.address);
    }
    let api = Observed::new(api);
    let mut catalog_time = std::time::Duration::ZERO;
    let mut fresh = false;
    // Kn-dev spec p8/37 R10: a refusal that rests on a kept part is decided once more, on parts
    // read for it; never after the call wrote anything.
    let decided = loop {
        let mut source = host.source(api.inner(), settings, metrics, deadline);
        if fresh {
            source = source.fresh();
        }
        let attempt = metrics.attempt();
        let call = ToolCall {
            name,
            needs,
            arguments: &arguments,
            settings,
            deadline,
            began,
            host,
        };
        let decided = decide(&call, &api, &source, &attempt).await;
        catalog_time += source.spent();
        if !fresh && source.held() && !api.wrote() && refused_here(&decided) {
            fresh = true;
            continue;
        }
        attempt.commit();
        break decided;
    };
    let platform_time = api.spent();
    metrics.call_phase(Phase::Catalog, catalog_time);
    metrics.call_phase(Phase::Platform, platform_time);
    metrics.call_phase(
        Phase::Render,
        started
            .elapsed()
            .saturating_sub(catalog_time + platform_time),
    );
    decided
        .map_err(|error| platform(&error))?
        .map(|result| result.to_json())
        .ok_or_else(unknown)
}

/// `describe_tool`'s refusals that read nothing (kn-dev spec p8/41 R4, R16): its arguments, and a
/// tool that is not on this address.
fn describe_refused(arguments: &Value, settings: &Settings) -> Option<ToolResult> {
    let refused = describe::refusal(describe::problems(&describe::input(), arguments));
    if refused.is_some() {
        return refused;
    }
    let tool = arguments.get("tool").and_then(Value::as_str)?;
    if settings.address.admits(tool) {
        return None;
    }
    Some(
        match settings.address.elsewhere(tool, &settings.workspace) {
            Some(message) => tools::invalid("/tool", message),
            None => describe::not_listed(tool),
        },
    )
}

/// `describe_tool` (kn-dev spec p8/41 R3, R4), for a call [`describe_refused`] lets through.
fn describe_tool(
    settings: &Settings,
    catalog: &Catalog,
    automation: &Automation,
    arguments: &Value,
) -> ToolResult {
    let text = |key: &str| arguments.get(key).and_then(Value::as_str);
    let tool = text("tool").unwrap_or_default();
    let saved = unread_views(settings);
    let definitions = definitions(settings, catalog, automation, saved.as_ref());
    let Some(definition) = definitions.iter().find(|d| d.name() == tool) else {
        return describe::not_listed(tool);
    };
    match describe::answer(tool, definition.checked(), text("argument")) {
        Ok(answer) => tools::sized(
            ToolResult::ok(answer),
            settings.result_bytes(DESCRIBE_TOOL),
            &Over::of(DESCRIBE_TOOL, arguments),
        ),
        Err(refused) => refused,
    }
}

/// What this caller's list adds to a refusal of tool `name`: the `describe_tool` call that answers
/// a short argument's schema (kn-dev spec p8/41 R8), and where a change that needs an approval is
/// drafted (R31).
fn explain(
    result: &mut ToolResult,
    name: &str,
    settings: &Settings,
    catalog: &Catalog,
    automation: &Automation,
) {
    if !result.is_error {
        return;
    }
    if describe::refuses_an_argument(result) {
        let saved = unread_views(settings);
        let definitions = definitions(settings, catalog, automation, saved.as_ref());
        if let Some(definition) = definitions.iter().find(|d| d.name() == name) {
            let tool = listed(settings, catalog, definition);
            describe::point_at_describe_tool(result, &tool);
        }
        return;
    }
    if let Some(errors) = result
        .structured
        .get_mut("errors")
        .and_then(Value::as_array_mut)
        && operations::needs_approval(errors)
    {
        let operations = Operations::of(catalog, &settings.operations);
        let admin =
            (settings.address == Address::User).then(|| Address::Admin.url(&settings.workspace));
        operations::name_draft_tools(errors, &operations, admin.as_deref());
    }
}

/// Whether kn-mcp itself refused the call by what the catalog says: an unknown tool, an argument
/// outside its schema, a definition that does not check, a read no tool serves. The platform's own
/// refusals rest on its current state.
fn refused_here(decided: &Result<Option<ToolResult>, ApiError>) -> bool {
    match decided {
        Ok(None) => true,
        Ok(Some(result)) if result.outcome == ToolOutcome::ToolError => {
            let error = &result.structured["errors"][0];
            let code = result.structured.get("code").or_else(|| error.get("code"));
            match code.and_then(Value::as_str) {
                Some(tools::INVALID_ARGUMENT | view::VIEW_INVALID | view::VIEW_NOT_SHOWABLE) => {
                    true
                }
                Some(view::VIEW_REQUEST_REFUSED) => {
                    error["meta"]["reason"] == ViewRequestOutcome::NotInCatalog.label()
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// One `tools/call`, admitted by its name.
struct ToolCall<'a> {
    name: &'a str,
    needs: Needs,
    arguments: &'a Value,
    settings: &'a Settings,
    deadline: Option<tokio::time::Instant>,
    began: tokio::time::Instant,
    host: &'a Host<'a>,
}

/// Runs `call` on the parts `source` reads: `Ok(None)` for a tool this caller has not (spec p5/16
/// C10; kn-dev spec p8/37 C2).
async fn decide(
    call: &ToolCall<'_>,
    api: &dyn Api,
    source: &Source<'_>,
    metrics: &Metrics,
) -> Result<Option<ToolResult>, ApiError> {
    let collection = call.arguments.get("collection").and_then(Value::as_str);
    let read = source.read(call.needs, collection).await?;
    let mut decided = run(call, api, source, &read, metrics).await?;
    if let Some(result) = &mut decided {
        explain(
            result,
            call.name,
            call.settings,
            &read.catalog,
            &read.automation,
        );
    }
    Ok(decided)
}

/// [`decide`] on the parts it read.
async fn run(
    call: &ToolCall<'_>,
    api: &dyn Api,
    source: &Source<'_>,
    read: &Read,
    metrics: &Metrics,
) -> Result<Option<ToolResult>, ApiError> {
    let &ToolCall {
        name,
        arguments,
        settings,
        deadline,
        began,
        host,
        ..
    } = call;
    let Read {
        catalog,
        automation,
    } = read;
    let max_bytes = settings.result_bytes(name);
    let view_limits = (settings.max_view_bytes, settings.max_result_bytes);
    if view::VIEW_TOOL_NAMES.contains(&name) && !view::listed(catalog)
        || name == VIEW_OPEN && settings.max_view_open_reads == 0
    {
        return Ok(None);
    }
    let started = std::time::Instant::now();
    if name == DESCRIBE_TOOL {
        let result = describe_tool(settings, catalog, automation, arguments);
        metrics.tool_call(DESCRIBE_TOOL, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if name == view::VIEW_REQUEST {
        let operations = Operations::of(catalog, &settings.operations);
        return Ok(Some(
            view::relay(
                catalog,
                &operations,
                api,
                arguments,
                settings.max_result_bytes,
                deadline,
                metrics,
            )
            .await,
        ));
    }
    if name == VIEW_OPEN {
        let opening = Opening {
            settings,
            began,
            deadline,
            cores: &host.cores,
            slots: host.slots.as_ref(),
        };
        let held = || source.held();
        let result =
            crate::open::open(catalog, source, api, arguments, &opening, &held, metrics).await?;
        metrics.tool_call(VIEW_OPEN, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if name == view::SHOW_VIEW {
        let result = view::show_view(
            catalog,
            source,
            api,
            arguments,
            view_limits,
            &settings.workspace,
            metrics,
        )
        .await?;
        metrics.tool_call(view::SHOW_VIEW, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if name == view::SHOW_RECORD {
        let result = view::show_record(
            catalog,
            source,
            api,
            arguments,
            view_limits,
            &settings.workspace,
            metrics,
        )
        .await?;
        metrics.tool_call(view::SHOW_RECORD, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if name == DESCRIBE_VIEW_COMPONENTS {
        if !crate::components::listed(catalog) {
            return Ok(None);
        }
        let result = crate::components::call(catalog, api, arguments, max_bytes, metrics).await;
        metrics.tool_call(DESCRIBE_VIEW_COMPONENTS, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if name == DESCRIBE_REPORT_FORMAT {
        if !reports::listed(&Operations::of(catalog, &settings.operations)) {
            return Ok(None);
        }
        let result = reports::call(api, arguments).await;
        metrics.tool_call(DESCRIBE_REPORT_FORMAT, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if name == SHOW_REPORT {
        if !reports::show_listed(catalog, &Operations::of(catalog, &settings.operations)) {
            return Ok(None);
        }
        let result = reports::show(catalog, api, arguments, max_bytes, &settings.workspace).await;
        metrics.tool_call(SHOW_REPORT, result.outcome, started.elapsed());
        return Ok(Some(result));
    }
    if let Some(tool) = TOOL_NAMES.iter().copied().find(|t| *t == name) {
        return Ok(tools::call(catalog, api, tool, arguments, max_bytes, metrics).await);
    }
    if operations::generated(name).is_some() || operations::draft(name).is_some() {
        let operations = Operations::of(catalog, &settings.operations);
        return Ok(operations::call(&operations, api, name, arguments, max_bytes, metrics).await);
    }
    let bounds = automation_tools::Call {
        max_bytes,
        deadline,
    };
    Ok(automation_tools::call(automation, api, name, arguments, bounds, metrics).await)
}

/// The bytes of one `message` event (what the stream sends for `response`).
pub fn event_bytes(response: &Value) -> Bytes {
    Bytes::from(format!("event: message\ndata: {response}\n\n"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use crate::fixture::{self, Tenant};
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
            &Host::default(),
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
        // Kn-dev spec p8/41 R30: with every toolset kept, the default bound cuts neither address.
        assert_eq!(settings.instructions(), INSTRUCTIONS.trim());
        let own: Map<String, Value> =
            serde_json::from_value(json!({"instructions": "Be brief."})).unwrap();
        assert_eq!(Settings::of(&own).instructions(), "Be brief.");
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
        for (name, arguments) in [
            ("run_flow", json!({"flow": "alpha"})),
            ("acme.refund", json!({"parameters": {}})),
            ("no_such_tool", json!({})),
        ] {
            let mut rows = fixture::rows();
            rows.permissions = fixture::permissions(&[], &[]);
            (rows.flows, rows.actions) = (Vec::new(), Vec::new());
            let fake = Tenant::new(rows);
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
                &Host::default(),
            )
            .await;
            assert_eq!(
                response["error"]["code"], INVALID_PARAMS,
                "{name}: {response}"
            );
            let (_, others) = fake.take_parts();
            assert!(others.is_empty(), "{name}: {others:?}");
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

    /// Spec p5/14 C11, kn-dev spec p8/37 R2: a record read reads the index and the permissions,
    /// then sends its request: no schema.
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
            &Host::default(),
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
            sent[0].query.contains(&(
                "fields[collection-definitions]".to_owned(),
                parts::INDEX_FIELDS.to_owned()
            )),
            "{:?}",
            sent[0].query
        );
    }

    /// Spec p5/14 C11, kn-dev spec p8/37 R5: a collection the tool does not take (here: readable,
    /// not editable) is refused with the whole catalog's enum, from the parts every write reads,
    /// and nothing is written.
    #[tokio::test]
    async fn a_collection_the_tool_does_not_take_is_refused_with_the_whole_enum() {
        let tenant = Tenant::new(fixture::rows());
        let response = answer(
            &call_rpc(
                "update_record",
                json!({"collection": "notes", "id": "n-1", "attributes": {"body": "B"}}),
            ),
            &tenant,
            &Settings::default(),
            "1.1.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await;
        let (parts, others) = tenant.take_parts();
        assert_eq!(parts, ["definition:notes", "index", "permissions"]);
        assert!(others.is_empty(), "{others:?}");
        let text = response.to_string();
        assert!(
            text.contains("orders") && text.contains("customers"),
            "{text}"
        );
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
            &Host::default(),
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
            &Host::default(),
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
        complete(&mut result, Address::User, "1.11.0");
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

    // ---------------------------------------------------------------------------------------------
    // Kn-dev spec p8/37: narrow parts and the catalog cache
    // ---------------------------------------------------------------------------------------------

    use crate::cache::CatalogCache;
    use crate::settings::CacheLimits;

    fn hosted(cache: &CatalogCache) -> Host<'static> {
        Host {
            kept: Some(fixture::kept(cache)),
            ..Host::default()
        }
    }

    /// The answer at the address of the tool `rpc` calls ([`fixture::address_of`]).
    async fn ask(tenant: &Tenant, rpc: &Rpc, host: &Host<'_>) -> Value {
        let address = match rpc.method.as_str() {
            "tools/call" => fixture::address_of(rpc.params["name"].as_str().unwrap()),
            _ => Address::User,
        };
        ask_at(tenant, rpc, host, address).await
    }

    async fn ask_at(tenant: &Tenant, rpc: &Rpc, host: &Host<'_>, address: Address) -> Value {
        answer(
            rpc,
            tenant,
            &Settings {
                address,
                ..Settings::default()
            },
            "1.0.0",
            &Metrics::global(),
            None,
            host,
        )
        .await
    }

    fn list_of() -> Rpc {
        Rpc {
            id: json!(1),
            method: "tools/list".to_owned(),
            params: json!({}),
            version: LATEST,
        }
    }

    /// R5: for every tool, with arguments it takes, with none, and naming a collection the caller
    /// cannot use, the narrow parts give the answer and send the requests that the whole catalog
    /// does.
    #[tokio::test]
    async fn narrow_and_whole_catalogs_answer_alike() {
        let tenant = Tenant::new(fixture::rows());
        let settings = Settings::default();
        let metrics = Metrics::global();
        let mut compared = 0;
        for tool in fixture::every_tool() {
            let named = |collection: &str| {
                let mut arguments = fixture::arguments(&tool);
                arguments["collection"] = json!(collection);
                arguments
            };
            for arguments in [
                fixture::arguments(&tool),
                json!({}),
                named("notes"),
                named("users"),
                named("no-such-collection"),
                named(fixture::HIDDEN),
            ] {
                let mut seen = Vec::new();
                for needs in [parts::needs(&tool).unwrap(), Needs::WHOLE] {
                    let host = Host::default();
                    let source = host.source(&tenant, &settings, &metrics, None);
                    let call = ToolCall {
                        name: &tool,
                        needs,
                        arguments: &arguments,
                        settings: &settings,
                        deadline: None,
                        began: tokio::time::Instant::now(),
                        host: &host,
                    };
                    let decided = decide(&call, &tenant, &source, &metrics).await;
                    let result = decided.map(|r| r.map(|r| r.to_json()));
                    seen.push((result, tenant.take_parts().1));
                }
                assert_eq!(seen[0], seen[1], "{tool} {arguments}");
                compared += 1;
            }
        }
        assert!(compared > 300, "{compared}");
        // The listing is the one built from every definition too.
        let listed = ask(&tenant, &list_of(), &Host::default()).await;
        let whole = Source::new(
            &tenant,
            settings.bounds(),
            crate::tree::Reach::ROOT,
            &metrics,
        )
        .read(Needs::WHOLE, None)
        .await
        .unwrap()
        .catalog;
        for definition in whole
            .definitions()
            .filter(|d| Address::User.admits(d.name()))
        {
            let tool = super::listed(&settings, &whole, &definition);
            let name = tool["name"].clone();
            let shown = listed["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|one| one["name"] == name)
                .unwrap();
            assert_eq!(*shown, tool, "{name}");
        }
    }

    /// R8: every `tools/list` reads its parts, however fresh the kept ones are.
    #[tokio::test]
    async fn tools_list_never_answers_from_the_cache() {
        let tenant = Tenant::new(fixture::rows());
        let host = hosted(&fixture::cache_of(CacheLimits::default()));
        // Kn-dev spec p8/41 R15: each address reads what its own tools are built from.
        let user: &[&str] = &["actions", "flows", "index", "me", "permissions"];
        let admin: &[&str] = &["index", "permissions", "types"];
        for (address, every) in [(Address::User, user), (Address::Admin, admin)] {
            for _ in 0..2 {
                ask_at(&tenant, &list_of(), &host, address).await;
                assert_eq!(tenant.take_parts().0, every, "{address:?}");
            }
        }
        tenant.change(|rows| {
            rows.definitions.push(crate::catalog::tests::definition(
                "tickets",
                false,
                json!({}),
            ));
            rows.permissions["objectPermissions"]["tickets"] = json!({"canRead": true});
        });
        let listed = ask(&tenant, &list_of(), &host).await.to_string();
        assert!(listed.contains("tickets"), "no broadcast was needed");
    }

    /// R8: the calls after a listing read no catalog part: only their own request is sent.
    #[tokio::test]
    async fn a_call_after_tools_list_reads_no_catalog() {
        let tenant = Tenant::new(fixture::rows());
        let host = hosted(&fixture::cache_of(CacheLimits::default()));
        for address in Address::ALL {
            ask_at(&tenant, &list_of(), &host, address).await;
        }
        tenant.take();
        for tool in [
            "list_records",
            "delete_record",
            "submit_for_approval",
            "run_flow",
            "acme.refund",
            "list_approvals",
            "plan_config",
            "view_request",
            "describe_collection",
        ] {
            let called = call_rpc(tool, fixture::arguments(tool));
            let answer = ask(&tenant, &called, &host).await;
            assert!(answer.get("error").is_none(), "{tool}: {answer}");
            let (parts, _) = tenant.take_parts();
            assert!(parts.is_empty(), "{tool}: {parts:?}");
        }
        // A definition no listing reads is read once.
        let create = call_rpc("create_record", fixture::arguments("create_record"));
        ask(&tenant, &create, &host).await;
        assert_eq!(tenant.take_parts().0, ["definition:orders"]);
        ask(&tenant, &create, &host).await;
        assert!(tenant.take_parts().0.is_empty());
    }

    /// R10: each refusal kn-mcp makes itself is decided again on parts read for it when a kept one
    /// was used: what the caller may do now is done, and what it may not is refused with today's
    /// names. A refusal on fresh parts, or the platform's own, is not decided twice.
    #[tokio::test]
    async fn a_cached_refusal_reads_again_before_it_refuses() {
        let grant = |rows: &mut fixture::Rows| {
            let whole = fixture::rows();
            rows.permissions = whole.permissions;
            rows.definitions = whole.definitions;
            rows.flows = whole.flows;
            rows.actions = whole.actions;
            rows.types = whole.types;
        };
        let mut bare = fixture::rows();
        // A collection without an entry reads as every action, so each is named.
        bare.permissions = fixture::permissions(
            &["VIEW_SETUP"],
            &[
                ("notes", [false, true, false, false]),
                ("orders", [false; 4]),
                ("customers", [false; 4]),
                (fixture::HIDDEN, [false; 4]),
            ],
        );
        bare.flows.clear();
        bare.actions.clear();
        bare.types = crate::catalog::tests::types_document(&[("flows", true, false)]);
        for (kind, tool) in [
            ("a collection outside the enum", "list_records"),
            ("a write outside the enum", "create_record"),
            ("a flow outside the enum", "run_flow"),
            ("an action that is no tool yet", "acme.refund"),
            ("a tool the meet did not give", "plan_config"),
            ("a config type outside the enum", "describe_config_type"),
            ("an operation tool's gate", "list_flow_signals"),
            ("a view that did not check", "show_view"),
            ("a read no tool served", "view_request"),
        ] {
            let tenant = Tenant::new(bare.clone());
            let host = hosted(&fixture::cache_of(CacheLimits::default()));
            let called = call_rpc(tool, fixture::arguments(tool));
            // Decided on fresh parts: once.
            let refused = ask(&tenant, &called, &host).await;
            let failed = |answer: &Value| {
                answer.get("error").is_some() || answer["result"]["isError"] == true
            };
            assert!(failed(&refused), "{kind}: {refused}");
            let (parts, others) = tenant.take_parts();
            assert_eq!(
                parts.iter().filter(|part| *part == "permissions").count(),
                1,
                "{kind}: {parts:?}"
            );
            assert!(others.is_empty(), "{kind}: {others:?}");
            // Still so: read again, and refused in the same words.
            let again = ask(&tenant, &called, &host).await;
            assert_eq!(again, refused, "{kind}");
            let (parts, others) = tenant.take_parts();
            assert!(
                parts.contains(&"permissions".to_owned()),
                "{kind}: {parts:?}"
            );
            assert!(others.is_empty(), "{kind}: {others:?}");
            // Granted a moment ago, no broadcast yet: the call goes through.
            tenant.change(grant);
            let granted = ask(&tenant, &called, &host).await;
            assert!(granted.get("error").is_none(), "{kind}: {granted}");
            if tool != "plan_config" {
                assert!(!failed(&granted), "{kind}: {granted}");
            }
        }

        // The platform's refusal rests on its own state: sent once.
        let tenant = Tenant::new(fixture::rows());
        tenant.change(|rows| {
            let refused = Err(fixture::refused(StatusCode::FORBIDDEN));
            rows.answers.insert("orders".to_owned(), refused);
        });
        let host = hosted(&fixture::cache_of(CacheLimits::default()));
        for tool in ["list_records", "create_record"] {
            let called = call_rpc(tool, fixture::arguments(tool));
            ask(&tenant, &called, &host).await;
            tenant.take();
            let answer = ask(&tenant, &called, &host).await;
            assert_eq!(answer["result"]["isError"], true, "{answer}");
            assert_eq!(
                tenant.take().len(),
                1,
                "{tool}: its own request and no other"
            );
        }
    }

    /// R10 for resources: one a kept part does not name is looked for again.
    #[tokio::test]
    async fn a_cached_missing_resource_is_looked_for_again() {
        let tenant = Tenant::new(fixture::rows());
        let host = hosted(&fixture::cache_of(CacheLimits::default()));
        tenant.change(|rows| {
            rows.definitions.clear();
            rows.permissions = fixture::permissions(&[], &[]);
        });
        let read = Rpc {
            method: "resources/read".to_owned(),
            params: json!({"uri": "kn://components"}),
            ..list_of()
        };
        let missing = ask(&tenant, &read, &host).await;
        assert_eq!(missing["error"]["code"], RESOURCE_NOT_FOUND, "{missing}");
        tenant.change(|rows| *rows = fixture::rows());
        let found = ask(&tenant, &read, &host).await;
        assert!(found.get("error").is_none(), "{found}");
    }

    /// C1: two processes with their own caches answer one caller's calls in turn as one would.
    #[tokio::test]
    async fn two_processes_answer_alike() {
        let tenant = Tenant::new(fixture::rows());
        let hosts = [
            hosted(&fixture::cache_of(CacheLimits::default())),
            hosted(&fixture::cache_of(CacheLimits::default())),
        ];
        let calls: Vec<Rpc> = [
            "list_records",
            "create_record",
            "show_view",
            "run_flow",
            "search",
        ]
        .iter()
        .map(|tool| call_rpc(tool, fixture::arguments(tool)))
        .chain([list_of()])
        .collect();
        for round in 0..2 {
            for (n, call) in calls.iter().enumerate() {
                let turn = ask(&tenant, call, &hosts[(n + round) % 2]).await;
                let other = ask(&tenant, call, &hosts[(n + round + 1) % 2]).await;
                let alone = ask(&tenant, call, &Host::default()).await;
                assert_eq!(turn, other);
                assert_eq!(turn, alone);
            }
        }
    }

    // --- Kn-dev spec p8/41 -----------------------------------------------------------------------

    /// The list `settings.address` gives R10's fixture ([`budget_parts`]), by the server's own
    /// assembly.
    pub(crate) fn budget_list(settings: &Settings, without: &[&str], actions: usize) -> Vec<Value> {
        let (catalog, automation, saved) = budget_parts(settings, without, actions);
        assemble(settings, &catalog, &automation, Some(&saved))
    }

    /// The definitions [`budget_list`] is made of.
    pub(crate) fn budget_definitions(
        settings: &Settings,
        without: &[&str],
        actions: usize,
    ) -> Vec<Definition> {
        let (catalog, automation, saved) = budget_parts(settings, without, actions);
        definitions(settings, &catalog, &automation, Some(&saved))
    }

    /// R10's fixture: a caller with every gate less `without` (`*`: no system permission), 60
    /// collections, every config type of `system-collection-agents.json` readable and writable, 50
    /// saved views with full descriptions, one flow, and `actions` module actions.
    fn budget_parts(
        settings: &Settings,
        without: &[&str],
        actions: usize,
    ) -> (Catalog, Automation, SavedViews) {
        let agents: Value = serde_json::from_str(crate::catalog::SYSTEM_COLLECTION_AGENTS).unwrap();
        let system: Vec<&Value> = agents["collections"].as_array().unwrap().iter().collect();
        let mut definitions: Vec<Value> = (0..60)
            .map(|i| {
                crate::catalog::tests::definition(
                    &format!("project-collection-{i:02}"),
                    false,
                    json!({}),
                )
            })
            .collect();
        let mut objects = Map::new();
        for i in 0..60 {
            objects.insert(
                format!("project-collection-{i:02}"),
                json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true}),
            );
        }
        for row in &system {
            let name = row["name"].as_str().unwrap();
            definitions.push(crate::catalog::tests::definition(name, true, json!({})));
            objects.insert(name.to_owned(), json!({"canRead": true}));
        }
        let gates: std::collections::BTreeSet<String> = if without == ["*"] {
            std::collections::BTreeSet::new()
        } else {
            system
                .iter()
                .flat_map(|row| row["readPermission"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .chain(operations::gate_permissions())
                .chain(
                    ["VIEW_SETUP", "CUSTOMIZE_APPLICATION", "MANAGE_WORKFLOWS"].map(str::to_owned),
                )
                .filter(|gate| !without.contains(&gate.as_str()))
                .collect()
        };
        let gates: Vec<&str> = gates.iter().map(String::as_str).collect();
        let permissions = crate::automation::tests::permissions(&gates, Value::Object(objects));
        let types: Vec<(&str, bool, bool)> = system
            .iter()
            .filter(|row| row["kind"] == "config")
            .map(|row| (row["name"].as_str().unwrap(), true, true))
            .collect();
        // A caller without VIEW_SETUP gets none (`with_types`).
        let catalog = Catalog::of(&definitions, &permissions, settings.max_collections)
            .with_config_types(&crate::catalog::tests::types_document(&types))
            .with_bounds(settings.limits());
        let actions: Vec<Value> = (0..actions)
            .map(|i| crate::automation::tests::action(&format!("acme.do-{i:02}"), false))
            .collect();
        let automation = Automation::of(
            true,
            &[crate::automation::tests::flow("f-1", "alpha")],
            Some("u-1".into()),
            &catalog,
            &actions,
            settings.automation_limits(),
        );
        let saved = SavedViews {
            views: (0..50)
                .map(|i| crate::view::SavedView {
                    name: format!("team-overview-{i:02}"),
                    display_name: format!("Team overview {i:02}"),
                    description: Some("What the team works on. ".repeat(10)),
                })
                .collect(),
            more: false,
        };
        (catalog, automation, saved)
    }

    /// The largest ten of `tools`, for a failed budget.
    fn largest(tools: &[Value]) -> String {
        let mut sizes: Vec<(usize, &str)> = tools
            .iter()
            .map(|tool| (describe::size_of(tool), tool["name"].as_str().unwrap()))
            .collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        sizes
            .iter()
            .take(10)
            .map(|(size, name)| format!("{name} {size}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// R10: the lists a client gets fit their budgets, measured on the server's own assembly. Any
    /// slice that needs more raises the number in its spec.
    #[test]
    fn tools_list_fits_the_byte_budget() {
        let at = |address| Settings {
            address,
            ..Settings::default()
        };
        let mut over = Vec::new();
        for (what, address, without, budget) in [
            ("user", Address::User, &[][..], 130_000),
            ("member", Address::User, &["*"][..], 116_000),
            ("admin", Address::Admin, &[][..], 152_000),
        ] {
            let settings = at(address);
            let tools = budget_list(&settings, without, 0);
            for tool in &tools {
                let size = describe::size_of(tool);
                if size > 6_144 {
                    over.push(format!("{what}: {} is {size} bytes", tool["name"]));
                }
            }
            let size = describe::size_of(&json!({"tools": tools}));
            if size > budget {
                over.push(format!(
                    "the {what} list is {size} bytes of {budget}; the largest: {}",
                    largest(&tools)
                ));
            }
        }
        assert!(over.is_empty(), "{}", over.join("\n"));
    }

    /// Kn-dev spec p8/41 K4: the list is the same for the same caller, whatever they called before.
    #[tokio::test]
    async fn the_list_is_the_same_after_any_call() {
        let tenant = Tenant::new(fixture::rows());
        let host = hosted(&fixture::cache_of(CacheLimits::default()));
        for address in Address::ALL {
            let first = ask_at(&tenant, &list_of(), &host, address).await;
            for (tool, arguments) in [
                (
                    DESCRIBE_TOOL,
                    json!({"tool": "show_view", "argument": "/definition"}),
                ),
                (DESCRIBE_TOOL, json!({"tool": "no_such_tool"})),
                ("list_records", json!({"collection": "orders"})),
                ("create_record", json!({"nonsense": true})),
                ("apply_config", json!({})),
            ] {
                ask_at(&tenant, &call_rpc(tool, arguments), &host, address).await;
                let again = ask_at(&tenant, &list_of(), &host, address).await;
                assert_eq!(again, first, "{address:?} after {tool}");
            }
        }
    }

    /// R10: the budget is measured on the assembly the server answers with: for one caller, the
    /// answer is what [`assemble`] gives of that caller's parts.
    #[tokio::test]
    async fn the_server_and_the_test_assemble_one_list() {
        let tenant = Tenant::new(fixture::rows());
        for address in Address::ALL {
            let settings = Settings {
                address,
                ..Settings::default()
            };
            let answered = ask_at(&tenant, &list_of(), &Host::default(), address).await;
            let metrics = Metrics::global();
            let read = Source::new(
                &tenant,
                settings.bounds(),
                crate::tree::Reach::ROOT,
                &metrics,
            )
            .read(Needs::list(address), None)
            .await
            .unwrap();
            let saved = view::saved_views(&tenant, settings.max_listed_views).await;
            let assembled = assemble(&settings, &read.catalog, &read.automation, saved.as_ref());
            assert_eq!(answered["result"]["tools"], json!(assembled), "{address:?}");
        }
    }

    /// R28: each address says which it is, in both eras.
    #[tokio::test]
    async fn each_address_names_itself() {
        for (address, name, title) in [
            (Address::User, "kn-mcp", "Kelta MCP"),
            (Address::Admin, "kn-mcp-admin", "Kelta MCP: workspace setup"),
        ] {
            let settings = Settings {
                address,
                ..Settings::default()
            };
            let legacy = initialize(&json!({}), &settings, "1.0.0");
            assert_eq!(legacy["serverInfo"]["name"], name);
            assert_eq!(legacy["serverInfo"]["title"], title);
            assert_eq!(legacy["instructions"], address_text(address));
            let modern = answered_modern("server/discover", json!({}), &settings).await;
            let result = &modern[0]["result"];
            assert_eq!(result["_meta"][META_SERVER_INFO]["name"], name, "{result}");
            assert_eq!(result["_meta"][META_SERVER_INFO]["title"], title);
            assert_eq!(result["instructions"], address_text(address));
        }
        assert_ne!(address_text(Address::User), address_text(Address::Admin));
    }

    fn address_text(address: Address) -> &'static str {
        match address {
            Address::User => INSTRUCTIONS.trim(),
            Address::Admin => INSTRUCTIONS_ADMIN.trim(),
        }
    }

    /// R28: an install's own instructions are about its everyday work.
    #[test]
    fn the_instructions_setting_is_the_user_addresss() {
        let own: Map<String, Value> =
            serde_json::from_value(json!({"instructions": "Be brief."})).unwrap();
        let user = Settings::of(&own);
        assert_eq!(user.instructions(), "Be brief.");
        let admin = Settings {
            address: Address::Admin,
            ..user
        };
        assert_eq!(admin.instructions(), INSTRUCTIONS_ADMIN.trim());
    }

    /// R32: an install whose stored settings and package are older gets the split and its bounds
    /// from the binary.
    #[test]
    fn the_split_holds_without_new_settings() {
        let older: Map<String, Value> = serde_json::from_value(json!({
            "max-result-bytes": 1_048_576,
            "max-operation-tools": 100,
            "operation-toolsets": ["me", "records", "approvals", "flows", "documents", "checks",
                "metrics", "admin"],
        }))
        .unwrap();
        let settings = Settings::of(&older);
        assert_eq!(settings.address, Address::User);
        assert_eq!(
            settings.max_listed_tool_bytes,
            describe::DEFAULT_MAX_LISTED_TOOL_BYTES
        );
        assert_eq!(
            settings.max_model_result_bytes,
            results::DEFAULT_MAX_MODEL_RESULT_BYTES
        );
        let tools = budget_list(&settings, &[], 0);
        let named = |name: &str| tools.iter().any(|tool| tool["name"] == name);
        assert!(named("update_record") && named(DESCRIBE_TOOL));
        assert!(!named("plan_config") && !named("preview_document"));
        assert!(
            !tools
                .iter()
                .any(|t| t["name"].as_str().unwrap().starts_with("draft_"))
        );
    }
}
