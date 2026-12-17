//! Port calls through core's broker (kn-dev spec p4/07 C6–C13). **Security path** (CODEOWNERS;
//! kn-dev CLAUDE.md rule 10): module-host code.
//!
//! A module reaches another module only through a port, and a port only through core (C6): a
//! requirer never learns its provider's address, and a provider is called only with core's
//! assertion. [`call`] is the one function every caller's route ends in: it finds the provider
//! (C10, [`find`]), makes the call id (C11, [`call_id`]), signs and sends the call (C7) through the
//! provider's [`Transport`], and reads the answer (C12, [`answer`]). The public route
//! `POST /{slug}/api/port-calls` ([`add`]) runs C8's checks before it, in order.
//!
//! **Bodies are sensitive** (rule 5, C6): a call's `input`, the provider's `output` and its
//! `error.cause` are held in [`Sensitive`] from parse to send, never become a `serde_json::Value`,
//! and are never logged, put in a span or a metric, or echoed in an error. A refusal or a failure
//! logs the port, the op, the caller kind, the reason and the status only.
//!
//! **The transport seam.** [`Transport`] is how a provider is reached: [`Transport::Http`] is an
//! install of the tenant, called with spec p4/02's call client, admitted by spec p4/04 C27 and
//! counted by its breaker (C29); [`Transport::Native`] is a distribution module at its native
//! address ([`crate::native`], C15–C17): a native provider without an address in this process
//! answers `503 PORT_PROVIDER_UNAVAILABLE` `not-deployed`.
//!
//! Nothing is cached between calls: the provider and its manifest are read per call, so a disable
//! or an upgrade on one replica holds for the next call on every replica (rule 3 without a
//! registry). A port call writes no audit row: its effect is the provider's to record (D4).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::routes::NONE;
use core_authz::error::{ApiError, enveloped, meta};
use core_authz::package_apply;
use core_tenancy::registry::Tenant;
use http::Method;
use kn_egress::EgressError;
use kn_jose::call::Caller;
use kn_service::Routes;
use kn_service::assertion::Amr;
use kn_settings::View;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::admission::{self, InstallCall, Refusal};
use crate::api::ModulesState;
use crate::call::{self, Body, CallError, CallKind, ModuleRequest};
use crate::health::{self, Breaker, Monitor, Subject};
use crate::installs::store::{self, Budget};
use crate::status::Status;
use crate::store::{Origin, Version, platform};

/// The resource type of a port call.
pub const PORT_CALLS: &str = "port-calls";

/// The public route (C8).
pub const PATH: &str = "/{slug}/api/port-calls";

/// `modules.ports.max-calls-per-minute` (C13): an install's port calls per minute.
pub const MAX_CALLS_PER_MINUTE: &str = "modules.ports.max-calls-per-minute";

/// `modules.ports.max-payload-bytes` (C13): the most bytes of an `input` and of an answer, each.
pub const MAX_PAYLOAD_BYTES: &str = "modules.ports.max-payload-bytes";

/// The UUIDv5 namespace of a call id made from an idempotency key (C11; kn-protocol
/// `schemas/modules/port-call.v1`'s `x-kn-call-id-namespace`).
pub const CALL_ID_NAMESPACE: Uuid = Uuid::from_u128(0x5fe5_ef97_380a_4c88_8200_b3f1_1752_057a);

/// `403 PORT_NOT_DECLARED`.
pub const NOT_DECLARED: &str = "PORT_NOT_DECLARED";
/// `503 PORT_PROVIDER_UNAVAILABLE`.
pub const PROVIDER_UNAVAILABLE: &str = "PORT_PROVIDER_UNAVAILABLE";
/// `422 PORT_OPERATION_UNKNOWN`.
pub const OPERATION_UNKNOWN: &str = "PORT_OPERATION_UNKNOWN";
/// `504 PORT_TIMEOUT`.
pub const TIMEOUT: &str = "PORT_TIMEOUT";
/// `502 PORT_ANSWER_INVALID`.
pub const ANSWER_INVALID: &str = "PORT_ANSWER_INVALID";
/// `409 MODULE_NOT_ACTIVE`.
pub const NOT_ACTIVE: &str = "MODULE_NOT_ACTIVE";

/// An operation's deadline when its manifest entry names none (C1).
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;

/// The caller's `timeoutMs` range (C8).
const CALLER_TIMEOUT_MS: std::ops::RangeInclusive<u64> = 100..=30_000;

/// How long past the call's deadline the outer timer waits for the client's own (rule 8).
const GRACE: Duration = Duration::from_millis(250);

/// A body that must never be logged (rule 5, C6): no `Debug`, `Display` or `Serialize` of its own.
/// kn-sdk-rust's `kn-service` has no such wrapper yet, so core-modules keeps this one.
pub struct Sensitive<T>(T);

impl<T> Sensitive<T> {
    /// Wraps `value`.
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// The value, for the one place that sends it.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> Clone for Sensitive<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// Who asks core for a port call (C7): an install's principal (C8) or a system module (C9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requester {
    /// The `SERVICE` principal of an install of the tenant.
    Install {
        /// The install's id.
        id: Uuid,
        /// Its principal.
        principal: Uuid,
        /// Its module id.
        module_id: String,
        /// The binding the principal's request was bound to (kn-dev spec p9/06 R43): its root
        /// assignment, signed as `caller.nid` and `caller.aid`.
        binding: Option<(Uuid, Uuid)>,
    },
    /// A `system`-tier distribution module (C9).
    System {
        /// The module id.
        module_id: String,
    },
}

impl Requester {
    /// The caller as C11 names it: `tenant-module:<install id>` or `module:<module id>`.
    pub fn key(&self) -> String {
        match self {
            Self::Install { id, .. } => format!("tenant-module:{id}"),
            Self::System { module_id } => format!("module:{module_id}"),
        }
    }

    /// The metric's and the log's `caller_kind`: `install` or `system` (C13).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Install { .. } => INSTALL,
            Self::System { .. } => SYSTEM,
        }
    }

    /// The calling module's id.
    pub fn module_id(&self) -> &str {
        match self {
            Self::Install { module_id, .. } | Self::System { module_id } => module_id,
        }
    }

    /// The assertion's `caller` claim (C7).
    pub fn claim(&self) -> Caller {
        match self {
            Self::Install { principal, binding, .. } => Caller {
                sub: principal.to_string(),
                user_type: "SERVICE".to_owned(),
                source: Some(kn_jose::call::SOURCE_PORT.to_owned()),
                via: None,
                nid: None,
                aid: None,
            }
            .bound(*binding),
            Self::System { module_id } => Caller {
                sub: module_id.clone(),
                user_type: kn_jose::call::USER_TYPE_SYSTEM.to_owned(),
                source: Some(kn_jose::call::SOURCE_PORT.to_owned()),
                via: None,
                nid: None,
                aid: None,
            },
        }
    }

    /// The body's `caller` (C7): `{module, tier, tenantModule}`.
    pub fn body(&self) -> Value {
        match self {
            Self::Install { id, module_id, .. } => json!({"module": module_id, "tier": "tenant", "tenantModule": id}),
            Self::System { module_id } => json!({"module": module_id, "tier": "system", "tenantModule": null}),
        }
    }
}

/// The `caller_kind` of an install's principal.
pub const INSTALL: &str = "install";
/// The `caller_kind` of a system module.
pub const SYSTEM: &str = "system";

/// C11: the call's id. With `key`, the UUIDv5 in [`CALL_ID_NAMESPACE`] of the tenant, the caller
/// ([`Requester::key`]), the port, the op and the key, each followed by a newline, so a repeat
/// reaches the provider with the same `Idempotency-Key` and two callers' equal keys never meet;
/// without one, a new UUIDv7.
pub fn call_id(tenant: Uuid, caller: &str, port: &str, op: &str, key: Option<&str>) -> Uuid {
    match key {
        Some(key) => Uuid::new_v5(
            &CALL_ID_NAMESPACE,
            format!("{tenant}\n{caller}\n{port}\n{op}\n{key}\n").as_bytes(),
        ),
        None => Uuid::now_v7(),
    }
}

/// One port call as its caller asked for it, once the body passed C8 (3).
pub struct PortRequest {
    /// `port`.
    pub port: String,
    /// `op`.
    pub op: String,
    /// `input`, the bytes as the caller sent them: a JSON object.
    pub input: Sensitive<Bytes>,
    /// `idempotencyKey`.
    pub idempotency_key: Option<String>,
    /// `timeoutMs`.
    pub timeout_ms: Option<u64>,
}

type Members<'a> = BTreeMap<String, &'a RawValue>;

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn constraint(code: &str, detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, code, detail, pointer)
}

fn token(member: &str) -> String {
    member.replace('~', "~0").replace('/', "~1")
}

fn object<'a>(raw: &'a RawValue, pointer: &str, detail: &str) -> Result<Members<'a>, ApiError> {
    serde_json::from_str(raw.get()).map_err(|_| invalid(detail, pointer))
}

fn only(members: &Members<'_>, allowed: &[&str], pointer: &str, detail: &str) -> Result<(), ApiError> {
    match members.keys().find(|member| !allowed.contains(&member.as_str())) {
        Some(member) => Err(invalid(detail, &format!("{pointer}/{}", token(member)))),
        None => Ok(()),
    }
}

fn string(raw: &RawValue) -> Option<String> {
    serde_json::from_str(raw.get()).ok()
}

/// A port name (kn-protocol manifest v2 `$defs/port`, C1): at most 100 characters, two or more
/// dot-separated segments of `[a-z][a-z0-9-]*`.
pub fn is_port(name: &str) -> bool {
    name.len() <= 100 && name.split('.').count() >= 2 && name.split('.').all(segment)
}

fn segment(part: &str) -> bool {
    let mut chars = part.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// An operation name (`$defs/portOp`, C1): `^[a-z][a-z0-9-]{0,62}$`.
pub fn is_op(op: &str) -> bool {
    op.len() <= 63 && segment(op)
}

/// An idempotency key (C8): `^[A-Za-z0-9_.:-]{1,200}$`.
pub fn is_key(key: &str) -> bool {
    (1..=200).contains(&key.len())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// A provider's error name (kn-protocol `port-call.v1` `$defs/errorName`, C12): dotted
/// `[A-Z][A-Za-z0-9]*` segments, two or more, at most 100 characters, never the platform's
/// `States.`, `Flow.`, `Port.` or `Module.`.
pub fn is_error_name(name: &str) -> bool {
    let named = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_ascii_uppercase()) && chars.all(|c| c.is_ascii_alphanumeric())
    };
    (1..=100).contains(&name.len())
        && name.split('.').count() >= 2
        && name.split('.').all(named)
        && !["States", "Flow", "Port", "Module"].contains(&name.split('.').next().unwrap_or_default())
}

/// C8 (3): the public route's body, a JSON:API document of one `port-calls` resource. A missing,
/// ill-typed or unknown member is `400` at its pointer; an `input` over `max_bytes` is `400
/// maxBytes`.
///
/// # Errors
/// The first problem.
pub fn parse(bytes: &[u8], max_bytes: u64) -> Result<PortRequest, ApiError> {
    let not_a_document = || invalid("The body is not a JSON:API document", "");
    let text = std::str::from_utf8(bytes).map_err(|_| not_a_document())?;
    let top: Members<'_> = serde_json::from_str(text).map_err(|_| not_a_document())?;
    only(&top, &["data"], "", "A port call takes data only")?;
    let data = top
        .get("data")
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    let data = object(data, "/data", "data is a resource object")?;
    if data.get("type").and_then(|raw| string(raw)).as_deref() != Some(PORT_CALLS) {
        return Err(invalid(&format!("The type must be {PORT_CALLS}"), "/data/type"));
    }
    only(
        &data,
        &["type", "attributes"],
        "/data",
        "A port call takes a type and attributes only",
    )?;
    let attributes = data
        .get("attributes")
        .ok_or_else(|| invalid("A port call needs attributes", "/data/attributes"))?;
    let attributes = object(attributes, "/data/attributes", "attributes is an object")?;
    checked(&attributes, "/data/attributes", max_bytes)
}

/// C8 (3) and C9: the call's members at `pointer`, in order: `port`, `op`, `input`, then the
/// optional `idempotencyKey` and `timeoutMs`; any other member is refused (C9's `module` and
/// `tenantId` among them).
///
/// # Errors
/// The first problem.
pub fn checked(members: &Members<'_>, pointer: &str, max_bytes: u64) -> Result<PortRequest, ApiError> {
    only(
        members,
        &["port", "op", "input", "idempotencyKey", "timeoutMs"],
        pointer,
        "A port call takes port, op, input, idempotencyKey and timeoutMs only",
    )?;
    let at = |member: &str| format!("{pointer}/{member}");
    let port = members
        .get("port")
        .and_then(|raw| string(raw))
        .ok_or_else(|| invalid("port is a port's name", &at("port")))?;
    if !is_port(&port) {
        return Err(constraint("pattern", "port is a port's name", &at("port")));
    }
    let op = members
        .get("op")
        .and_then(|raw| string(raw))
        .ok_or_else(|| invalid("op is an operation's name", &at("op")))?;
    if !is_op(&op) {
        return Err(constraint("pattern", "op is an operation's name", &at("op")));
    }
    let input = members
        .get("input")
        .filter(|raw| raw.get().trim_start().starts_with('{'))
        .ok_or_else(|| invalid("input is an object", &at("input")))?;
    let size = u64::try_from(input.get().len()).unwrap_or(u64::MAX);
    if size > max_bytes {
        return Err(constraint("maxBytes", "The input is too large", &at("input"))
            .with_meta(meta(&[("maxBytes", json!(max_bytes))])));
    }
    let idempotency_key = match members.get("idempotencyKey") {
        None => None,
        Some(raw) => {
            let key = string(raw).ok_or_else(|| invalid("idempotencyKey is a string", &at("idempotencyKey")))?;
            if !is_key(&key) {
                return Err(constraint(
                    "pattern",
                    "idempotencyKey is 1 to 200 of A-Z, a-z, 0-9, _ . : -",
                    &at("idempotencyKey"),
                ));
            }
            Some(key)
        }
    };
    let timeout_ms = match members.get("timeoutMs") {
        None => None,
        Some(raw) => {
            let ms: u64 =
                serde_json::from_str(raw.get()).map_err(|_| invalid("timeoutMs is an integer", &at("timeoutMs")))?;
            if ms < *CALLER_TIMEOUT_MS.start() {
                return Err(constraint("minValue", "timeoutMs is at least 100", &at("timeoutMs")));
            }
            if ms > *CALLER_TIMEOUT_MS.end() {
                return Err(constraint("maxValue", "timeoutMs is at most 30000", &at("timeoutMs")));
            }
            Some(ms)
        }
    };
    Ok(PortRequest {
        port,
        op,
        input: Sensitive::new(Bytes::copy_from_slice(input.get().as_bytes())),
        idempotency_key,
        timeout_ms,
    })
}

/// C8 (4): the version the consent requires `port` at, or `None` when the caller did not consent
/// to the port. `requires` is the last apply's ([`store::Consent::requires`]), never the manifest.
pub fn declared(requires: &[(String, u64)], port: &str) -> Option<u64> {
    requires
        .iter()
        .find(|(listed, _)| listed == port)
        .map(|(_, version)| (*version).max(1))
}

/// Why a provider cannot serve a call (C10, C12, C17): `meta.reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// No provider, or one below the caller's version.
    NoProvider,
    /// The provider install is not `active`.
    NotActive,
    /// Its breaker is open; the seconds until its next probe.
    Degraded {
        /// `Retry-After`.
        retry_after: Option<u32>,
    },
    /// A native provider without an address in this process.
    NotDeployed,
    /// A connection or TLS failure, a blocked destination, `502`–`504` or no principal token.
    Unreachable,
}

impl Unavailable {
    /// `meta.reason`.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::NoProvider => "no-provider",
            Self::NotActive => "not-active",
            Self::Degraded { .. } => "degraded",
            Self::NotDeployed => "not-deployed",
            Self::Unreachable => "unreachable",
        }
    }
}

/// Why an answer is not the protocol's (C12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// A status other than `200`, `502`, `503` and `504`: `meta.status`.
    Status(u16),
    /// A `200` body of neither shape: `meta.reason` `shape`.
    Shape,
    /// Over `modules.ports.max-payload-bytes`: `meta.reason` `too-large`.
    TooLarge,
}

/// Why a port call has no outcome, once the caller's own checks passed.
#[derive(Debug)]
pub enum PortError {
    /// `503 PORT_PROVIDER_UNAVAILABLE`.
    Unavailable(Unavailable),
    /// `422 PORT_OPERATION_UNKNOWN`.
    UnknownOperation,
    /// `504 PORT_TIMEOUT`.
    Timeout,
    /// `502 PORT_ANSWER_INVALID`.
    AnswerInvalid(Invalid),
    /// Core's own read failed (the database).
    Core(ApiError),
}

impl PortError {
    /// The metric's `outcome`.
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Unavailable(why) => why.reason(),
            Self::UnknownOperation => "unknown-op",
            Self::Timeout => "timeout",
            Self::AnswerInvalid(_) => "answer-invalid",
            Self::Core(_) => "core-error",
        }
    }

    /// The error document of a call of `op` of `port`: the port, op, status and reason, never a
    /// body.
    pub fn api(self, port: &str, op: &str) -> ApiError {
        let mut pairs = vec![("port", json!(port))];
        let error = match self {
            Self::Unavailable(why) => {
                pairs.push(("reason", json!(why.reason())));
                let error = ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    PROVIDER_UNAVAILABLE,
                    format!("No provider can serve port '{port}'"),
                );
                match why {
                    Unavailable::Degraded {
                        retry_after: Some(seconds),
                    } => error.with_retry_after(seconds),
                    _ => error,
                }
            }
            Self::UnknownOperation => {
                pairs.push(("op", json!(op)));
                ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    OPERATION_UNKNOWN,
                    format!("Port '{port}' has no operation '{op}'"),
                )
            }
            Self::Timeout => ApiError::new(
                StatusCode::GATEWAY_TIMEOUT,
                TIMEOUT,
                format!("Port '{port}' did not answer in time"),
            ),
            Self::AnswerInvalid(why) => {
                match why {
                    Invalid::Status(status) => pairs.push(("status", json!(status))),
                    Invalid::Shape => pairs.push(("reason", json!("shape"))),
                    Invalid::TooLarge => pairs.push(("reason", json!("too-large"))),
                }
                ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    ANSWER_INVALID,
                    format!("Port '{port}' answered outside the protocol"),
                )
            }
            Self::Core(error) => return error,
        };
        error.with_meta(meta(&pairs))
    }
}

impl From<ApiError> for PortError {
    fn from(error: ApiError) -> Self {
        Self::Core(error)
    }
}

/// Where the provider of a port is found (C10; kn-dev spec p4/13 C8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A module the seed holds or ever held (any distribution version, withdrawn or not): only
    /// its non-withdrawn distribution version, never an install.
    Distribution,
    /// Any other module: only the tenant's install of it.
    Install,
}

impl Source {
    /// Where a module's ports are found: by where the module came from, never by its name
    /// (a registered tenant-installable module may carry a `kn-` id, spec p4/13 C8).
    pub fn of(seeded: bool) -> Self {
        if seeded { Self::Distribution } else { Self::Install }
    }
}

/// C4, C10: the module that provides `port` (its first segment).
pub fn provider_of(port: &str) -> &str {
    port.split('.').next().unwrap_or(port)
}

/// How an operation runs (C1, C14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    /// Over HTTPS to the install's base URL.
    Http,
    /// To a distribution module's native address.
    Native,
}

/// One operation of a provided port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    /// `op`.
    pub op: String,
    /// `runtime`, `http` by default.
    pub runtime: Runtime,
    /// `timeoutMs`, [`DEFAULT_TIMEOUT_MS`] by default.
    pub timeout_ms: u64,
}

/// C10: the operation `op` of `port` in a provider's manifest that serves `version`. A manifest
/// that does not provide the port, or provides it below `version`, has no provider; a port
/// without the operation is `422`.
///
/// # Errors
/// [`Unavailable::NoProvider`], [`PortError::UnknownOperation`].
pub fn operation(manifest: &Value, port: &str, version: u64, op: &str) -> Result<Operation, PortError> {
    let entry = manifest
        .get("provides")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| entry.get("port").and_then(Value::as_str) == Some(port))
        .filter(|entry| entry.get("version").and_then(Value::as_u64).unwrap_or(0) >= version)
        .ok_or(PortError::Unavailable(Unavailable::NoProvider))?;
    let found = entry
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|o| o.get("op").and_then(Value::as_str) == Some(op))
        .ok_or(PortError::UnknownOperation)?;
    Ok(Operation {
        op: op.to_owned(),
        runtime: match found.get("runtime").and_then(Value::as_str) {
            Some("native") => Runtime::Native,
            _ => Runtime::Http,
        },
        timeout_ms: found
            .get("timeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(1, 30_000),
    })
}

/// How a provider is reached: the seam a native transport joins (C15–C17).
pub enum Transport {
    /// An `http` provider: the tenant's install of the provider, admitted (spec p4/04 C27) and
    /// counted by its breaker (C29).
    Http(Box<InstallCall>),
    /// A `native` provider: a distribution module, called at its native address.
    Native {
        /// The module id.
        module_id: String,
    },
}

/// The provider of one call (C10).
pub struct Provider {
    /// The providing module's id: the port's first segment.
    pub module_id: String,
    /// The operation called.
    pub operation: Operation,
    /// How it is reached.
    pub transport: Transport,
}

fn retry_after(retry_at: Option<jiff::Timestamp>) -> Option<u32> {
    let at = retry_at?;
    let seconds = at.duration_since(jiff::Timestamp::now()).as_secs();
    Some(u32::try_from(seconds.clamp(1, 86_400)).unwrap_or(1))
}

/// C10's choice, given what the call read: for a module the seed holds or ever held (`seeded`)
/// only `distribution` is looked at (a non-withdrawn distribution version of that module), never
/// `install`, so a seed module whose versions are all withdrawn serves nothing; otherwise only
/// `install`, the tenant's install of that module, admitted by spec p4/04 C27 (spec p4/13 C8).
///
/// # Errors
/// The refusal.
pub fn choose(
    port: &str,
    version: u64,
    op: &str,
    seeded: bool,
    install: Option<InstallCall>,
    distribution: Option<&Version>,
) -> Result<Provider, PortError> {
    let module_id = provider_of(port);
    let source = Source::of(seeded);
    let none = PortError::Unavailable(Unavailable::NoProvider);
    match source {
        Source::Distribution => {
            let version_row = distribution
                .filter(|v| v.module_id == module_id && v.origin == Origin::Distribution && !v.withdrawn)
                .ok_or(none)?;
            let operation = operation(version_row.manifest.as_ref().unwrap_or(&Value::Null), port, version, op)?;
            // A distribution module has no install, so no principal token and no breaker: it is
            // reached only by the native transport (C15).
            if operation.runtime != Runtime::Native {
                return Err(PortError::Unavailable(Unavailable::NotDeployed));
            }
            Ok(Provider {
                module_id: module_id.to_owned(),
                operation,
                transport: Transport::Native {
                    module_id: module_id.to_owned(),
                },
            })
        }
        Source::Install => {
            let loaded = install.filter(|i| i.install.module_id == module_id).ok_or(none)?;
            let operation = operation(loaded.manifest(), port, version, op)?;
            if operation.runtime != Runtime::Http {
                // A tenant version never declares a native capability (spec p4/01 C7).
                return Err(PortError::Unavailable(Unavailable::NotDeployed));
            }
            admission::admit(&loaded).map_err(|refusal| {
                PortError::Unavailable(match refusal {
                    Refusal::NotActive => Unavailable::NotActive,
                    Refusal::Degraded { retry_at } => Unavailable::Degraded {
                        retry_after: retry_after(retry_at),
                    },
                    Refusal::NotConsented => Unavailable::Unreachable,
                })
            })?;
            Ok(Provider {
                module_id: module_id.to_owned(),
                operation,
                transport: Transport::Http(Box::new(loaded)),
            })
        }
    }
}

/// C10: the provider of `op` of `port` at `version` in `tenant`, read per call: the tenant's
/// install in one short `TenantTx`, or the distribution version in one labelled platform read.
/// A provider is never searched in another tenant.
///
/// # Errors
/// The refusal, or the read's.
pub async fn find(
    state: &ModulesState,
    tenant: &Tenant,
    port: &str,
    version: u64,
    op: &str,
) -> Result<Provider, PortError> {
    let module_id = provider_of(port);
    let mut ptx = state
        .db()
        .begin_platform_read(crate::store::REGISTRY_READ)
        .await
        .map_err(ApiError::from)?;
    let seeded = platform::seeded(&mut ptx, module_id).await.map_err(ApiError::from)?;
    let found = if seeded {
        platform::distribution_of(&mut ptx, module_id)
            .await
            .map_err(ApiError::from)?
    } else {
        None
    };
    ptx.commit().await.map_err(ApiError::from)?;
    match Source::of(seeded) {
        Source::Install => {
            let mut tx = state
                .db()
                .begin_tenant_read(&tenant.scope(), kn_db::NodeBinding::root("core-modules:ports"))
                .await
                .map_err(ApiError::from)?;
            let loaded = admission::load(state, &mut tx, module_id)
                .await
                .map_err(|e| crate::api::internal(&e))?;
            tx.commit().await.map_err(ApiError::from)?;
            choose(port, version, op, false, loaded, None)
        }
        Source::Distribution => choose(port, version, op, true, None, found.as_ref()),
    }
}

/// C12: the call's deadline: the least of the operation's `timeoutMs` and the caller's.
pub fn deadline(operation_ms: u64, caller_ms: Option<u64>) -> Duration {
    Duration::from_millis(caller_ms.map_or(operation_ms, |caller| caller.min(operation_ms)).max(1))
}

fn write(out: &mut Vec<u8>, value: &impl serde::Serialize) {
    // Strings, numbers and `Value`s of core's own: serializing them cannot fail.
    let _ = serde_json::to_writer(&mut *out, value);
}

/// C7: the provider's body (kn-protocol `port-call.v1`): `callId`, `port`, `version`, `op`,
/// `input` (the caller's bytes as sent), `caller` and `timeoutMs`.
pub fn body(
    call_id: Uuid,
    request: &PortRequest,
    version: u64,
    requester: &Requester,
    timeout: Duration,
) -> Sensitive<Bytes> {
    let input = request.input.expose();
    let mut out = Vec::with_capacity(input.len() + 256);
    out.extend_from_slice(b"{\"callId\":");
    write(&mut out, &call_id.to_string());
    out.extend_from_slice(b",\"port\":");
    write(&mut out, &request.port);
    out.extend_from_slice(b",\"version\":");
    write(&mut out, &version);
    out.extend_from_slice(b",\"op\":");
    write(&mut out, &request.op);
    out.extend_from_slice(b",\"input\":");
    out.extend_from_slice(input);
    out.extend_from_slice(b",\"caller\":");
    write(&mut out, &requester.body());
    out.extend_from_slice(b",\"timeoutMs\":");
    write(&mut out, &u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX).max(1));
    out.push(b'}');
    Sensitive::new(Bytes::from(out))
}

/// The module id of the ports core provides itself (kn-dev spec p10/19 R16): the first segment of
/// `kn-core.audit`.
pub const CORE_MODULE: &str = "kn-core";

/// A port core provides in process, with no native address (kn-dev spec p10/19 R16). It is called
/// after the caller's own checks (C8): the requester is verified, its consent names the port. A
/// refusal is the broker's error, never a body.
pub trait CorePort: Send + Sync {
    /// One call of `request` (its port's first segment is [`CORE_MODULE`]) by `requester` in
    /// `tenant`, at the `version` the caller's consent requires.
    fn call<'a>(
        &'a self,
        tenant: &'a Tenant,
        requester: &'a Requester,
        version: u64,
        request: &'a PortRequest,
    ) -> futures::future::BoxFuture<'a, Result<Answer, PortError>>;
}

/// The provider's `200` answer (C12).
pub enum Answer {
    /// `{"output": <object>}`: the object's bytes as the provider sent them.
    Output(Sensitive<Bytes>),
    /// `{"error": {name, cause?}}`.
    Error {
        /// The provider's error name.
        name: String,
        /// Its cause, at most 1000 characters.
        cause: Option<Sensitive<String>>,
    },
}

impl Answer {
    /// `outcome`: `output` or `error`.
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Output(_) => "output",
            Self::Error { .. } => "error",
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape<'a> {
    #[serde(borrow, default)]
    output: Option<&'a RawValue>,
    #[serde(default)]
    error: Option<Named>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
    #[serde(default)]
    cause: Option<String>,
}

/// C12: a `200` body: exactly `{"output": <object>}` or `{"error": {name, cause?}}`, at most
/// `max_bytes`.
///
/// # Errors
/// [`Invalid::TooLarge`] or [`Invalid::Shape`].
pub fn parse_answer(body: &[u8], max_bytes: usize) -> Result<Answer, PortError> {
    if body.len() > max_bytes {
        return Err(PortError::AnswerInvalid(Invalid::TooLarge));
    }
    let shape = || PortError::AnswerInvalid(Invalid::Shape);
    let text = std::str::from_utf8(body).map_err(|_| shape())?;
    let parsed: Shape<'_> = serde_json::from_str(text).map_err(|_| shape())?;
    match (parsed.output, parsed.error) {
        (Some(output), None) if output.get().trim_start().starts_with('{') => Ok(Answer::Output(Sensitive::new(
            Bytes::copy_from_slice(output.get().as_bytes()),
        ))),
        (None, Some(Named { name, cause })) => {
            if !is_error_name(&name) || cause.as_ref().is_some_and(|c| c.chars().count() > 1000) {
                return Err(shape());
            }
            Ok(Answer::Error {
                name,
                cause: cause.map(Sensitive::new),
            })
        }
        _ => Err(shape()),
    }
}

/// C12: what a sent call makes of the port call. The deadline is `504`; a connection or TLS
/// failure, a blocked destination, no principal token or signing key, and the provider's `502`,
/// `503` or `504` are `503` `unreachable`; any other status, an unreadable answer and one over the
/// cap are `502`.
///
/// # Errors
/// The failure.
pub fn answer(sent: &Result<kn_egress::Response, CallError>, max_bytes: usize) -> Result<Answer, PortError> {
    let response = match sent {
        Ok(response) => response,
        Err(CallError::Egress(EgressError::Timeout)) => return Err(PortError::Timeout),
        Err(CallError::Egress(EgressError::TooLarge)) => return Err(PortError::AnswerInvalid(Invalid::TooLarge)),
        Err(CallError::Egress(EgressError::Protocol)) => return Err(PortError::AnswerInvalid(Invalid::Shape)),
        Err(_) => return Err(PortError::Unavailable(Unavailable::Unreachable)),
    };
    match response.status.as_u16() {
        200 => parse_answer(&response.body, max_bytes),
        502..=504 => Err(PortError::Unavailable(Unavailable::Unreachable)),
        status => Err(PortError::AnswerInvalid(Invalid::Status(status))),
    }
}

/// One port call's outcome (C8's attributes).
pub struct Outcome {
    /// `callId`, the resource's `id`.
    pub call_id: Uuid,
    /// `port`.
    pub port: String,
    /// `op`.
    pub op: String,
    /// `version`, the caller's.
    pub version: u64,
    /// `provider`.
    pub provider: String,
    /// The provider's answer.
    pub answer: Answer,
    /// How long the provider took.
    pub duration: Duration,
}

impl Outcome {
    /// kn-protocol `port-calls.v1` `$defs/result`, as bytes: `output` and `error.cause` are written
    /// from their wrappers straight into the answer.
    pub fn result(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(b"{\"port\":");
        write(&mut out, &self.port);
        out.extend_from_slice(b",\"op\":");
        write(&mut out, &self.op);
        out.extend_from_slice(b",\"version\":");
        write(&mut out, &self.version);
        out.extend_from_slice(b",\"provider\":");
        write(&mut out, &self.provider);
        out.extend_from_slice(b",\"outcome\":");
        write(&mut out, &self.answer.outcome());
        match &self.answer {
            Answer::Output(output) => {
                out.extend_from_slice(b",\"output\":");
                out.extend_from_slice(output.expose());
                out.extend_from_slice(b",\"error\":null");
            }
            Answer::Error { name, cause } => {
                out.extend_from_slice(b",\"output\":null,\"error\":{\"name\":");
                write(&mut out, name);
                if let Some(cause) = cause {
                    out.extend_from_slice(b",\"cause\":");
                    write(&mut out, cause.expose());
                }
                out.push(b'}');
            }
        }
        out.extend_from_slice(b",\"durationMs\":");
        write(&mut out, &u64::try_from(self.duration.as_millis()).unwrap_or(u64::MAX));
        out.push(b'}');
        out
    }
}

/// The most bytes of an `input` and of an answer, within the setting's range (C13).
pub fn max_payload_bytes(platform: &View) -> u64 {
    platform.u64_or(MAX_PAYLOAD_BYTES, 262_144).clamp(1024, 4_194_304)
}

/// An install's calls per minute, within the setting's range (C13).
pub fn max_calls_per_minute(platform: &View) -> u64 {
    platform.u64_or(MAX_CALLS_PER_MINUTE, 600).clamp(1, 60_000)
}

/// C6–C12: one port call of `requester` in `tenant`, at the `version` the caller's consent
/// requires, once the caller's own checks passed: the provider (C10), the call id (C11), the
/// deadline (C12), the signed call through the provider's transport (C7), and its answer (C12).
/// Core never repeats a port call by itself.
///
/// # Errors
/// Why the call has no outcome.
pub async fn call(
    state: &ModulesState,
    tenant: &Tenant,
    requester: &Requester,
    version: u64,
    request: &PortRequest,
    traceparent: Option<&str>,
) -> Result<Outcome, PortError> {
    if provider_of(&request.port) == CORE_MODULE {
        return core_call(state, tenant, requester, version, request).await;
    }
    let provider = find(state, tenant, &request.port, version, &request.op).await?;
    let call_id = call_id(
        tenant.id.as_uuid(),
        &requester.key(),
        &request.port,
        &request.op,
        request.idempotency_key.as_deref(),
    );
    let timeout = deadline(provider.operation.timeout_ms, request.timeout_ms);
    let bytes = body(call_id, request, version, requester, timeout);
    let sent = Sent {
        tenant,
        requester,
        request,
        call_id,
        timeout,
        traceparent,
    };
    let started = Instant::now();
    let answered = dispatch(state, &provider, &sent, bytes).await;
    let duration = started.elapsed();
    let answer = answered?;
    Ok(Outcome {
        call_id,
        port: request.port.clone(),
        op: request.op.clone(),
        version,
        provider: provider.module_id,
        answer,
        duration,
    })
}

/// C6-C12 for a port core provides itself (kn-dev spec p10/19 R16): no provider lookup, no
/// transport; the handler answers in process within the same deadline.
async fn core_call(
    state: &ModulesState,
    tenant: &Tenant,
    requester: &Requester,
    version: u64,
    request: &PortRequest,
) -> Result<Outcome, PortError> {
    let Some(port) = state.core_port() else {
        crate::metrics::call("port", "not-deployed", Duration::ZERO);
        return Err(PortError::Unavailable(Unavailable::NotDeployed));
    };
    let call_id = call_id(
        tenant.id.as_uuid(),
        &requester.key(),
        &request.port,
        &request.op,
        request.idempotency_key.as_deref(),
    );
    let timeout = deadline(DEFAULT_TIMEOUT_MS, request.timeout_ms);
    let started = Instant::now();
    let answer = tokio::time::timeout(timeout, port.call(tenant, requester, version, request))
        .await
        .unwrap_or(Err(PortError::Timeout))?;
    Ok(Outcome {
        call_id,
        port: request.port.clone(),
        op: request.op.clone(),
        version,
        provider: CORE_MODULE.to_owned(),
        answer,
        duration: started.elapsed(),
    })
}

/// What a transport sends, beside the body.
struct Sent<'a> {
    tenant: &'a Tenant,
    requester: &'a Requester,
    request: &'a PortRequest,
    call_id: Uuid,
    timeout: Duration,
    traceparent: Option<&'a str>,
}

/// The transport seam: an `http` provider through spec p4/02's call client, a `native` one at
/// its native address (C15–C17).
async fn dispatch(
    state: &ModulesState,
    provider: &Provider,
    sent: &Sent<'_>,
    bytes: Sensitive<Bytes>,
) -> Result<Answer, PortError> {
    match &provider.transport {
        Transport::Http(loaded) => http(state, loaded, sent, bytes).await,
        Transport::Native { module_id } => native(state, module_id, sent, bytes).await,
    }
}

/// C7, C12, C15–C17 for a native provider: admitted when this process has the module's address
/// (the distribution version that provides the operation natively was found by [`choose`]),
/// then the native call: no `kn-egress`, no `Kn-Access-Token`, no breaker; the deadline as the
/// client's limits and an outer timer.
async fn native(
    state: &ModulesState,
    module_id: &str,
    sent: &Sent<'_>,
    bytes: Sensitive<Bytes>,
) -> Result<Answer, PortError> {
    let Some(client) = state
        .native()
        .filter(|client| client.addresses().get(module_id).is_some())
    else {
        crate::metrics::call("port", "not-deployed", Duration::ZERO);
        return Err(PortError::Unavailable(Unavailable::NotDeployed));
    };
    let platform = state.settings().platform();
    let max_bytes = usize::try_from(max_payload_bytes(&platform)).unwrap_or(262_144);
    let connect = Breaker::read(&platform).connect;
    let path = format!("/ports/{}/{}", sent.request.port, sent.request.op);
    let key = sent.call_id.to_string();
    let request = crate::native::NativeRequest {
        module_id,
        scope: crate::native::Scope::Tenant {
            id: sent.tenant.id.as_uuid(),
            slug: &sent.tenant.slug,
        },
        method: Method::POST,
        path: &path,
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: bytes.expose().clone(),
        }),
        idempotency_key: Some(&key),
        caller: Some(sent.requester.claim()),
        traceparent: sent.traceparent,
        route: None,
        headers: Vec::new(),
    };
    drop(bytes);
    let limits = kn_egress::Limits {
        connect: connect.min(sent.timeout),
        total: sent.timeout,
        max_body: max_bytes,
    };
    let started = Instant::now();
    let result = tokio::time::timeout(sent.timeout + GRACE, client.send(request, limits))
        .await
        .unwrap_or(Err(CallError::Egress(EgressError::Timeout)));
    let duration = started.elapsed();
    let answered = answer(&result, max_bytes);
    crate::metrics::call(
        "port",
        match &answered {
            Ok(answer) => answer.outcome(),
            Err(error) => error.outcome(),
        },
        duration,
    );
    answered
}

/// C7, C12 for an `http` provider: spec p4/02's call client with `CallKind::Provides` (the
/// provider install's own principal token, never the caller's), the deadline as `kn-egress`'s
/// limits and an outer timer, then the breaker's count (spec p4/04 C29).
async fn http(
    state: &ModulesState,
    loaded: &InstallCall,
    sent: &Sent<'_>,
    bytes: Sensitive<Bytes>,
) -> Result<Answer, PortError> {
    let unreachable = PortError::Unavailable(Unavailable::Unreachable);
    let (Some(invocation), Some(base_url)) = (state.invocation.as_deref(), loaded.install.base_url.as_deref()) else {
        return Err(unreachable);
    };
    let Some(calls) = invocation.calls.as_ref() else {
        return Err(unreachable);
    };
    let platform = state.settings().platform();
    let max_bytes = usize::try_from(max_payload_bytes(&platform)).unwrap_or(262_144);
    let policy = Breaker::read(&platform);
    let path = format!("/ports/{}/{}", sent.request.port, sent.request.op);
    let key = sent.call_id.to_string();
    let target = call::Install {
        id: loaded.install.id,
        principal: loaded.install.principal_id,
        tenant_id: sent.tenant.id.as_uuid(),
        tenant_slug: &sent.tenant.slug,
        base_url,
    };
    let request = ModuleRequest {
        kind: CallKind::Provides,
        method: Method::POST,
        path: &path,
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: bytes.expose().clone(),
        }),
        idempotency_key: Some(&key),
        caller: Some(sent.requester.claim()),
        traceparent: sent.traceparent,
    };
    drop(bytes);
    let limits = kn_egress::Limits {
        connect: policy.connect.min(sent.timeout),
        total: sent.timeout,
        max_body: max_bytes,
    };
    let started = Instant::now();
    let result = tokio::time::timeout(sent.timeout + GRACE, calls.send(&target, request, limits))
        .await
        .unwrap_or(Err(CallError::Egress(EgressError::Timeout)));
    let duration = started.elapsed();
    let monitor = Monitor::new(state.clone());
    if let Err(error) = monitor
        .record(
            &sent.tenant.scope(),
            Subject::of(&loaded.install),
            loaded.had_failures(),
            health::count(&result),
        )
        .await
    {
        tracing::warn!(install = %loaded.install.id, error = %error, "a port call's outcome was not recorded");
    }
    let answered = answer(&result, max_bytes);
    crate::metrics::call(
        "port",
        match &answered {
            Ok(answer) => answer.outcome(),
            Err(error) => error.outcome(),
        },
        duration,
    );
    answered
}

/// A W3C `traceparent` the caller sent, when it is one (`00-<32 hex>-<16 hex>-<2 hex>`).
pub fn traceparent(headers: &http::HeaderMap) -> Option<&str> {
    let value = headers.get("traceparent")?.to_str().ok()?;
    let parts: Vec<&str> = value.split('-').collect();
    let hex = |part: &str, len: usize| part.len() == len && part.bytes().all(|b| b.is_ascii_hexdigit());
    (parts.len() == 4 && hex(parts[0], 2) && hex(parts[1], 32) && hex(parts[2], 16) && hex(parts[3], 2))
        .then_some(value)
}

/// Counts and logs a port call that ended without an outcome (C8, C13): the caller kind, the
/// port and op when known, the reason and the status; never a body.
pub fn refused(
    kind: &'static str,
    port: Option<&str>,
    op: Option<&str>,
    reason: &'static str,
    error: ApiError,
) -> ApiError {
    crate::metrics::port_call(kind, reason);
    let status = error.status().as_u16();
    if status >= 500 {
        tracing::warn!(caller_kind = kind, port, op, reason, status, "a port call failed");
    } else {
        tracing::info!(caller_kind = kind, port, op, reason, status, "a port call was refused");
    }
    error
}

/// Adds the public route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes.post_api(PATH, &NONE, enveloped(port_call_route))
}

fn forbidden() -> ApiError {
    ApiError::forbidden("Only a module install's principal calls a port")
}

/// `POST /{slug}/api/port-calls` (C8): the checks in order, before any call.
async fn port_call_route(
    State(state): State<ModulesState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let platform = state.settings().platform();
    let max_bytes = max_payload_bytes(&platform);
    let max_calls = max_calls_per_minute(&platform);

    // (1) The caller is an install's service principal, on its principal token.
    if caller.amr != Some(Amr::Service) || caller.principal.user_type != core_identity_data::users::SERVICE {
        return Err(refused(INSTALL, None, None, "forbidden", forbidden()));
    }
    let mut tx = state
        .db()
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:ports"))
        .await?;
    let Some(install) = store::by_principal(&mut tx, caller.principal.user_id).await? else {
        return Err(refused(INSTALL, None, None, "forbidden", forbidden()));
    };

    // (2) The install is active.
    if install.status != Status::Active.as_str() {
        let error = ApiError::new(StatusCode::CONFLICT, NOT_ACTIVE, "The module install is not active");
        return Err(refused(INSTALL, None, None, "caller-not-active", error));
    }

    // (3) The body.
    let request = parse(&bytes, max_bytes).map_err(|error| refused(INSTALL, None, None, "invalid", error))?;
    let (port, op) = (request.port.as_str(), request.op.as_str());

    // (4) The port is in the consent of the install's last apply.
    let consent = match install.last_apply_id {
        Some(apply) => store::consent(&mut tx, install.id, apply).await?,
        None => None,
    }
    .unwrap_or_default();
    let Some(version) = declared(&consent.requires, port) else {
        let error = ApiError::new(
            StatusCode::FORBIDDEN,
            NOT_DECLARED,
            format!("The caller does not require port '{port}'"),
        )
        .with_meta(meta(&[("port", json!(port))]));
        return Err(refused(INSTALL, Some(port), Some(op), "not-declared", error));
    };

    // (5) The install's call rate. A spent rate keeps its count.
    if let Err(left) = store::take_budget(&mut tx, install.id, Budget::PortCall, max_calls).await? {
        tx.commit().await?;
        let error = ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMIT_EXCEEDED",
            "The install's port call rate is spent",
        )
        .with_retry_after(left);
        return Err(refused(INSTALL, Some(port), Some(op), "rate-limited", error));
    }
    tx.commit().await?;

    // (6) The provider, the call and its answer.
    let requester = Requester::Install {
        id: install.id,
        principal: install.principal_id,
        module_id: install.module_id.clone(),
        binding: Some((caller.binding.node, caller.binding.assignment)),
    };
    let outcome = call(
        &state,
        &caller.tenant,
        &requester,
        version,
        &request,
        traceparent(&head.headers),
    )
    .await
    .map_err(|error| {
        let reason = error.outcome();
        refused(INSTALL, Some(port), Some(op), reason, error.api(port, op))
    })?;
    crate::metrics::port_call(INSTALL, outcome.answer.outcome());
    Ok(created(&outcome))
}

/// C8's `201`: a `port-calls` resource whose `id` is the call id; not stored, so no `Location`,
/// and `Cache-Control: no-store`.
fn created(outcome: &Outcome) -> Response {
    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(b"{\"data\":{\"type\":");
    write(&mut out, &PORT_CALLS);
    out.extend_from_slice(b",\"id\":");
    write(&mut out, &outcome.call_id.to_string());
    out.extend_from_slice(b",\"attributes\":");
    out.extend_from_slice(&outcome.result());
    out.extend_from_slice(b"},\"jsonapi\":");
    write(&mut out, &json!({"version": kn_jsonapi::VERSION}));
    out.push(b'}');
    let mut response = Response::new(axum::body::Body::from(out));
    *response.status_mut() = StatusCode::CREATED;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kn_jsonapi::MEDIA_TYPE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests;
