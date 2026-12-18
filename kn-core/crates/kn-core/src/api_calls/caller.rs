//! The flow engine's `api-operation` caller (kn-dev spec p6/10 C4–C13): `core_flow_runs`'
//! [`ApiTool`].
//!
//! [`Caller::prepare`] reads the `apis` item, its operation, the approved host and the names the
//! credential fills in the step's `TenantTx` (C7: never from a cache), and computes the timeout
//! (C8). [`Prepared::call`] then runs outside any transaction, in C5's order: the URL, the query,
//! the headers and the body are built and checked before anything is opened; then the tenant's
//! call budget (C13) in its own short `TenantTx`; then `flows.api-operation` opens the credential
//! (C6) and its values are added to the request as secret headers or query pairs; `kn-egress`
//! sends it with the platform policy and only `apis.call.private-hosts` listed (C2, C7); the
//! answer becomes `{status, headers, body}` (C10) with every injected value redacted (C12).
//!
//! No URL, query, header value or answer text reaches an error, a log line, a metric or a span:
//! errors carry a status code or one of [`super::Reason`]'s fixed reasons, the span `api.call`
//! carries the API, the operation, the method, the status and the host only.

use std::sync::Arc;
use std::time::{Duration, Instant};

use core_flow_runs::tools::{ApiAnswer, ApiCall, ApiEntry, ApiTool, ToolCall};
use core_flows::errors::{self, FlowError};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http::{HeaderName, HeaderValue, Method};
use kn_config::Secret;
use kn_db::{Db, TenantScope, TenantTx};
use kn_egress::{Egress, EgressError, Limits, Policy, Request};
use kn_settings::{Settings, View};
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use serde_json::{Map, Value, json};
use tracing::Instrument as _;

use super::redact::Injected;
use super::request::{self, CredentialNames, Invalid};
use super::response::{self, AcceptStatus};
use super::{ApiError, Failure, Reason};
use crate::vault::api_operation::{self, Material, Opened, Reader};
use crate::vault::credential_test::{ALLOWED_PORTS, DENIED_CIDRS};

/// `apis.call.default-timeout-seconds` (C8).
pub const DEFAULT_TIMEOUT: &str = "apis.call.default-timeout-seconds";
/// `apis.call.connect-timeout-ms` (C8).
pub const CONNECT_TIMEOUT: &str = "apis.call.connect-timeout-ms";
/// `apis.call.max-request-bytes` (C5).
pub const MAX_REQUEST_BYTES: &str = "apis.call.max-request-bytes";
/// `apis.call.max-response-bytes` (C10).
pub const MAX_RESPONSE_BYTES: &str = "apis.call.max-response-bytes";
/// `apis.call.private-hosts` (C2): the only allowed hosts of an API call's policy.
pub const PRIVATE_HOSTS: &str = "apis.call.private-hosts";
/// `apis.call.max-per-minute` (C13).
pub const MAX_PER_MINUTE: &str = "apis.call.max-per-minute";
/// `apis.call.max-deferrals` (C13).
pub const MAX_DEFERRALS: &str = "apis.call.max-deferrals";

/// The budget's window (C13).
const WINDOW_SECONDS: f64 = 60.0;

/// The `api.call` instruments (C12): no tenant, API or URL label.
#[derive(Clone)]
struct Metrics {
    calls: Counter<u64>,
    duration: Histogram<f64>,
}

impl Metrics {
    fn global() -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            calls: meter
                .u64_counter("kn.api.calls")
                .with_description("Flow API calls, by outcome: ok or the error name (kn-dev spec p6/10 C12).")
                .build(),
            duration: meter
                .f64_histogram("kn.api.call.duration")
                .with_unit("s")
                .with_description("How long a flow API call took (kn-dev spec p6/10 C12).")
                .build(),
        }
    }

    fn record(&self, outcome: &str, started: Instant) {
        let labels = [KeyValue::new("outcome", outcome.to_owned())];
        self.calls.add(1, &labels);
        self.duration.record(started.elapsed().as_secs_f64(), &labels);
    }
}

/// kn-core's API caller: one per process, set into the engine's `ApiSlot` by `service()`.
#[derive(Clone)]
pub struct Caller {
    db: Db,
    settings: Settings,
    egress: Arc<Egress>,
    reader: Reader,
    metrics: Metrics,
}

impl std::fmt::Debug for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Caller").finish_non_exhaustive()
    }
}

impl Caller {
    /// The caller over `egress` (the process's guarded client) and `reader` (the capability).
    pub fn new(db: Db, settings: Settings, egress: Arc<Egress>, reader: Reader) -> Self {
        Self {
            db,
            settings,
            egress,
            reader,
            metrics: Metrics::global(),
        }
    }
}

/// An `apis` item as a call reads it.
#[derive(Debug, Clone)]
struct Api {
    base_url: String,
    credential: Option<String>,
    timeout_seconds: Option<u64>,
    operations: Value,
}

async fn read_api(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Api>, sqlx::Error> {
    let row: Option<(String, Option<String>, Option<i32>, Value)> = sqlx::query_as(
        "SELECT base_url, credential, timeout_seconds, operations FROM api WHERE tenant_id = $1 AND name = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(base_url, credential, timeout, operations)| Api {
        base_url,
        credential,
        timeout_seconds: timeout.and_then(|t| u64::try_from(t).ok()),
        operations,
    }))
}

pub(crate) async fn approved(tx: &mut TenantTx<'_>, host: &str, port: u16) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM egress_host WHERE tenant_id = $1 AND host = $2 AND port = $3)")
        .bind(tx.tenant().as_uuid())
        .bind(host)
        .bind(i32::from(port))
        .fetch_one(tx.conn())
        .await
}

/// The outcome of a budget take (C13).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Budget {
    /// The call may go.
    Taken,
    /// Spent: the window ends after this long.
    Spent(Duration),
}

/// Takes one call of `max` from the tenant's budget row, under its lock, in `tx`.
async fn take_budget(tx: &mut TenantTx<'_>, max: u64) -> Result<Budget, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO api_call_budget (tenant_id, calls, window_started_at) VALUES ($1, 0, clock_timestamp()) \
         ON CONFLICT (tenant_id) DO NOTHING",
    )
    .bind(tenant)
    .execute(tx.conn())
    .await?;
    let (calls, elapsed): (i32, f64) = sqlx::query_as(
        "SELECT calls, EXTRACT(EPOCH FROM clock_timestamp() - window_started_at)::float8 \
         FROM api_call_budget WHERE tenant_id = $1 FOR UPDATE",
    )
    .bind(tenant)
    .fetch_one(tx.conn())
    .await?;
    if elapsed >= WINDOW_SECONDS || elapsed < 0.0 {
        sqlx::query("UPDATE api_call_budget SET calls = 1, window_started_at = clock_timestamp() WHERE tenant_id = $1")
            .bind(tenant)
            .execute(tx.conn())
            .await?;
        return Ok(Budget::Taken);
    }
    if u64::try_from(calls).unwrap_or(u64::MAX) < max {
        sqlx::query("UPDATE api_call_budget SET calls = calls + 1 WHERE tenant_id = $1")
            .bind(tenant)
            .execute(tx.conn())
            .await?;
        return Ok(Budget::Taken);
    }
    Ok(Budget::Spent(Duration::from_secs_f64(
        (WINDOW_SECONDS - elapsed).max(1.0),
    )))
}

fn failed(failure: Failure) -> FlowError {
    let cause = match failure.cause {
        super::Cause::Status(status) => status.to_string(),
        super::Cause::Reason(reason) => reason.as_str().to_owned(),
    };
    let error = FlowError::new(failure.error.name(), cause);
    if failure.error.is_definite_answer() {
        error.definite()
    } else {
        error
    }
}

fn invalid(Invalid(reason): Invalid) -> FlowError {
    FlowError::new(errors::PARAMETERS_INVALID, reason)
}

fn internal(error: impl std::fmt::Display) -> FlowError {
    tracing::warn!(error = %error, "an api call could not read its state");
    FlowError::new(errors::TASK_FAILED, "the call could not read its state")
}

fn reason_of(cause: &str) -> Reason {
    match cause {
        "missing" => Reason::Missing,
        "inactive" => Reason::Inactive,
        "no-secret" => Reason::NoSecret,
        "wrong-type" => Reason::WrongType,
        "binding-mismatch" => Reason::BindingMismatch,
        _ => Reason::CannotOpen,
    }
}

fn credential_unavailable(cause: &str) -> FlowError {
    failed(Failure::reason(ApiError::CredentialUnavailable, reason_of(cause)))
}

/// The `kn-egress` failure of a call as its error (C7, C11). A limit is the engine's deadline.
pub(crate) fn egress_failed(error: EgressError) -> FlowError {
    match error {
        EgressError::Blocked(_) => failed(Failure::reason(ApiError::DestinationBlocked, Reason::Blocked)),
        EgressError::Unreachable | EgressError::Protocol => {
            failed(Failure::reason(ApiError::Unreachable, Reason::Connect))
        }
        EgressError::Tls => failed(Failure::reason(ApiError::Unreachable, Reason::Tls)),
        EgressError::Timeout => FlowError::new(errors::TIMEOUT, "the call passed its timeout"),
        EgressError::TooLarge => failed(Failure::reason(ApiError::ResponseTooLarge, Reason::TooLarge)),
        EgressError::Request => FlowError::new(errors::PARAMETERS_INVALID, "header value"),
    }
}

/// The names of the members of `schema`'s `properties`, in their order.
fn declared(schema: Option<&Value>) -> Vec<String> {
    schema
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default()
}

fn object(value: Option<&Value>) -> Result<Map<String, Value>, Invalid> {
    match value {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(_) => Err(Invalid("parameters member not an object")),
    }
}

/// The policy of an API call (C2, C7): the platform's ports and denied ranges, and only
/// `apis.call.private-hosts` as allowed hosts, never `net.egress.allowed-hosts`.
pub(crate) fn policy(platform: &View) -> Option<Policy> {
    let ports: Vec<u16> = platform.get(ALLOWED_PORTS).ok()?;
    let hosts: Vec<String> = platform.get(PRIVATE_HOSTS).unwrap_or_default();
    let cidrs: Vec<String> = platform.get(DENIED_CIDRS).ok()?;
    Policy::new(&ports, &hosts, &cidrs).ok()
}

/// A prepared call: what the step's transaction read. `pub(crate)` for the connector sender
/// (kn-dev spec p10/16 R3): one request builder for a flow's `api.*` call and a connector call.
pub(crate) struct Prepared {
    db: Db,
    settings: Settings,
    egress: Arc<Egress>,
    reader: Reader,
    metrics: Metrics,
    entry: ApiEntry,
    api: Api,
    operation: Map<String, Value>,
    host: String,
    names: CredentialNames,
    timeout_seconds: u64,
    /// A connector call's own idempotency key (spec p10/16 R12), sent as `Idempotency-Key`.
    pub(crate) key_override: Option<String>,
    /// An OAuth 2.0 access token minted for this call (spec p10/16 R6), sent as a bearer token in
    /// place of opening the API's credential.
    pub(crate) bearer: Option<Secret<String>>,
}

impl Prepared {
    /// The name of the credential the `apis` item names.
    pub(crate) fn credential_name(&self) -> Option<&str> {
        self.api.credential.as_deref()
    }

    /// The API's stored base URL (the credential's binding).
    pub(crate) fn base_url(&self) -> &str {
        &self.api.base_url
    }
}

impl Caller {
    /// [`ApiTool::prepare`], with the concrete type: what the connector sender uses.
    pub(crate) async fn prepare_entry(&self, tx: &mut TenantTx<'_>, entry: &ApiEntry) -> Result<Prepared, FlowError> {
        let tx = &mut *tx;
        {
            let api = read_api(tx, &entry.api).await.map_err(internal)?.ok_or_else(|| {
                FlowError::new(errors::TASK_FAILED, format!("the API {} no longer exists", entry.api))
            })?;
            let operation = api
                .operations
                .as_array()
                .and_then(|ops| {
                    ops.iter()
                        .find(|op| op.get("key").and_then(Value::as_str) == Some(entry.operation.as_str()))
                })
                .and_then(Value::as_object)
                .cloned()
                .ok_or_else(|| {
                    FlowError::new(
                        errors::TASK_FAILED,
                        format!("the operation {} no longer exists", entry.key),
                    )
                })?;
            let Some((host, port)) = core_metadata::apis::host_port(&api.base_url) else {
                return Err(failed(Failure::reason(
                    ApiError::DestinationBlocked,
                    Reason::NotApproved,
                )));
            };
            if !approved(tx, &host, port).await.map_err(internal)? {
                return Err(failed(Failure::reason(
                    ApiError::DestinationBlocked,
                    Reason::NotApproved,
                )));
            }
            let names = match &api.credential {
                Some(name) => match crate::vault::store::api_credential(tx, name).await.map_err(internal)? {
                    Some(row) if row.credential_type == "api-key" => {
                        let (header, query) = api_operation::filled_names(&row.properties);
                        CredentialNames { header, query }
                    }
                    _ => CredentialNames::default(),
                },
                None => CredentialNames::default(),
            };
            let view = self
                .settings
                .tenant(tx.tenant())
                .await
                .unwrap_or_else(|_| self.settings.platform());
            let timeout_seconds = super::timeout_seconds(
                entry.timeout_seconds,
                operation.get("timeoutSeconds").and_then(Value::as_u64),
                api.timeout_seconds,
                view.u64_or(DEFAULT_TIMEOUT, 30),
                view.u64_or(
                    core_metadata::apis::MAX_TIMEOUT,
                    core_metadata::apis::DEFAULT_MAX_TIMEOUT,
                ),
            );
            Ok(Prepared {
                db: self.db.clone(),
                settings: self.settings.clone(),
                egress: self.egress.clone(),
                reader: self.reader.clone(),
                metrics: self.metrics.clone(),
                entry: entry.clone(),
                api,
                operation,
                host,
                names,
                timeout_seconds,
                key_override: None,
                bearer: None,
            })
        }
    }
}

impl ApiTool for Caller {
    fn prepare<'t, 'db>(
        &'t self,
        tx: &'t mut TenantTx<'db>,
        entry: &'t ApiEntry,
    ) -> BoxFuture<'t, Result<Box<dyn ApiCall>, FlowError>> {
        async move {
            // Kn-dev spec p10/16 R28: an `apis` item a connector uses is the connector's; its
            // `api.*` tools refuse, so one controlled path (the connector's) reaches the vendor.
            let managed: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM connector WHERE tenant_id = $1 AND kind = 'api' AND api = $2)",
            )
            .bind(tx.tenant().as_uuid())
            .bind(&entry.api)
            .fetch_one(tx.conn())
            .await
            .map_err(|_| FlowError::new("States.TaskFailed", "the connector registry could not be read"))?;
            if managed {
                return Err(FlowError::new(
                    "Api.Managed",
                    "the API belongs to a connector; call the connector's tool",
                )
                .definite());
            }
            let prepared: Box<dyn ApiCall> = Box::new(self.prepare_entry(tx, entry).await?);
            Ok(prepared)
        }
        .boxed()
    }
}

/// A built request before its credential: everything C5 checks.
struct Built {
    method: Method,
    url: url::Url,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

impl Prepared {
    /// C5 steps 1–4, from the task's resolved `parameters`.
    fn build(&self, parameters: &Value, max_request_bytes: usize) -> Result<Built, Invalid> {
        let op = &self.operation;
        let method_text = op.get("method").and_then(Value::as_str).unwrap_or("GET");
        let method = Method::from_bytes(method_text.as_bytes()).map_err(|_| Invalid("method"))?;
        let declared_params = op.get("parameters");
        let body_schema = op.get("body").filter(|b| !b.is_null());
        let input = request::input_schema(declared_params, body_schema);
        let parameters = match parameters {
            Value::Object(map) => map.clone(),
            Value::Null => Map::new(),
            _ => return Err(Invalid("parameters not an object")),
        };
        request::undeclared_members(&input, &parameters)?;
        let path = object(parameters.get("path"))?;
        let path_template = op.get("path").and_then(Value::as_str).unwrap_or("/");
        let mut url = request::build_url(&self.api.base_url, path_template, &path)?;
        let query = object(parameters.get("query"))?;
        let query_names = declared(declared_params.and_then(|p| p.get("query")));
        request::append_query(&mut url, &query_names, &query, &self.names)?;
        let headers = object(parameters.get("headers"))?;
        let header_names = declared(declared_params.and_then(|p| p.get("headers")));
        let headers = request::headers(&header_names, &headers, &self.names)?;
        let body = request::body(
            method_text,
            body_schema.is_some(),
            parameters.get("body"),
            max_request_bytes,
        )?;
        Ok(Built {
            method,
            url,
            headers,
            body,
        })
    }

    pub(crate) fn sends_key(&self) -> bool {
        let method = self.operation.get("method").and_then(Value::as_str).unwrap_or("GET");
        let key = self
            .operation
            .get("idempotencyKey")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        super::sends_key(method, key)
    }

    async fn budget(&self, tenant: &TenantScope, max: u64) -> Result<Budget, FlowError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:api_calls/caller"))
            .await
            .map_err(internal)?;
        let taken = take_budget(&mut tx, max).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(taken)
    }

    pub(crate) async fn run(mut self: Box<Self>, call: ToolCall<'_>) -> Result<ApiAnswer, FlowError> {
        let platform = self.settings.platform();
        let view = self
            .settings
            .tenant(call.tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform());
        let max_request = usize::try_from(view.u64_or(MAX_REQUEST_BYTES, 262_144)).unwrap_or(262_144);
        let built = self.build(call.parameters, max_request).map_err(invalid)?;
        // C13: the budget, after every check and before the credential.
        let max_deferrals = view.u64_or(MAX_DEFERRALS, 10);
        match self.budget(call.tenant, view.u64_or(MAX_PER_MINUTE, 3000)).await? {
            Budget::Taken => {}
            Budget::Spent(after) => {
                if u64::from(self.entry.deferrals) >= max_deferrals {
                    return Err(failed(Failure::reason(ApiError::BudgetExceeded, Reason::Budget)));
                }
                return Ok(ApiAnswer::Deferred(after));
            }
        }
        let Some(policy) = policy(&platform) else {
            return Err(failed(Failure::reason(ApiError::DestinationBlocked, Reason::Blocked)));
        };
        let mut request = Request::new(built.method, built.url);
        for (name, value) in &built.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid(Invalid("header name")))?;
            let value = HeaderValue::from_str(value).map_err(|_| invalid(Invalid("header value")))?;
            request = request.header(name, value);
        }
        if let Some(body) = built.body {
            request = request
                .header(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .body(body);
        }
        if self.sends_key() {
            let key = match &self.key_override {
                Some(key) => key.clone(),
                None => super::idempotency_key(call.call_id, self.entry.key_attempt).to_string(),
            };
            let value = HeaderValue::from_str(&key).map_err(|_| invalid(Invalid("idempotency key")))?;
            request = request.header(HeaderName::from_static("idempotency-key"), value);
        }
        // C6: the credential, opened for this call only.
        let mut injected = Injected::default();
        if let Some(token) = self.bearer.take() {
            // An OAuth 2.0 token the connector minted (spec p10/16 R6).
            injected = Injected::bearer(&token);
            let value = Secret::new(format!("Bearer {}", token.expose()));
            request = request
                .secret_header(http::header::AUTHORIZATION, &value)
                .map_err(egress_failed)?;
        } else if let Some(name) = &self.api.credential {
            match self
                .reader
                .open(call.tenant, name, &self.api.base_url)
                .await
                .map_err(internal)?
            {
                Opened::Refused(cause) => return Err(credential_unavailable(cause)),
                Opened::Material { material, properties } => {
                    let (header, query) = if material_is_api_key(&material) {
                        api_operation::filled_names(&properties)
                    } else {
                        (None, None)
                    };
                    if header != self.names.header || query != self.names.query {
                        // The credential's names changed after the request was checked.
                        return Err(credential_unavailable("binding-mismatch"));
                    }
                    let (with, values) = inject(request, material).map_err(egress_failed)?;
                    request = with;
                    injected = values;
                }
            }
        }
        let limits = Limits {
            connect: Duration::from_millis(view.u64_or(CONNECT_TIMEOUT, 5000).clamp(100, 30_000)),
            total: Duration::from_secs(self.timeout_seconds),
            max_body: usize::try_from(view.u64_or(MAX_RESPONSE_BYTES, 1_048_576)).unwrap_or(1_048_576),
        };
        let answer = self
            .egress
            .send(&policy, request, limits)
            .await
            .map_err(egress_failed)?;
        tracing::Span::current().record("http.response.status_code", i64::from(answer.status.as_u16()));
        let retry_after = retry_after_of(&answer);
        interpret(&self.operation, answer, &injected)
            .map(ApiAnswer::Output)
            .map_err(|failure| {
                let mut error = failed(failure);
                error.retry_after = retry_after;
                error
            })
    }
}

/// The vendor's `Retry-After` in seconds (spec p10/16 R33), from a delay or an HTTP date.
fn retry_after_of(answer: &kn_egress::Response) -> Option<Duration> {
    let value = answer.headers.get(http::header::RETRY_AFTER)?.to_str().ok()?;
    core_connectors::limits::retry_after_seconds(value.trim(), jiff::Timestamp::now().as_second())
        .map(Duration::from_secs)
}

fn material_is_api_key(material: &Material) -> bool {
    matches!(material, Material::ApiKey { .. })
}

/// Adds `material` to `request` (C6): secret headers and query pairs only; the values it added,
/// in every form, for the redaction.
pub(crate) fn inject(request: Request, material: Material) -> Result<(Request, Injected), EgressError> {
    let authorization = http::header::AUTHORIZATION;
    match material {
        Material::ApiKey {
            header,
            name,
            prefix,
            value,
        } => {
            let injected = Injected::api_key(&value, prefix.as_deref());
            let sent = Secret::new(format!("{}{}", prefix.unwrap_or_default(), value.expose()));
            let request = if header {
                let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| EgressError::Request)?;
                request.secret_header(name, &sent)?
            } else {
                request.query_pair_secret(&name, sent)
            };
            Ok((request, injected))
        }
        Material::Bearer(token) => {
            let injected = Injected::bearer(&token);
            let value = Secret::new(format!("Bearer {}", token.expose()));
            Ok((request.secret_header(authorization, &value)?, injected))
        }
        Material::Basic { username, password } => {
            let injected = Injected::basic(username.expose(), &password);
            let value = Injected::basic_header(username.expose(), &password);
            Ok((request.secret_header(authorization, &value)?, injected))
        }
    }
}

/// The answer as the task's result (C10), redacted (C12).
fn interpret(
    operation: &Map<String, Value>,
    answer: kn_egress::Response,
    injected: &Injected,
) -> Result<Value, Failure> {
    response::check_encoding(&answer.headers)?;
    let accept: Vec<AcceptStatus> =
        response::accept_statuses(operation.get("acceptStatuses")).unwrap_or_else(|| vec![AcceptStatus::Class(2)]);
    let status = answer.status.as_u16();
    super::check_status(status, &accept)?;
    let listed: Vec<String> = operation
        .get("response")
        .and_then(|r| r.get("headers"))
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    let headers = injected.redact_headers(response::kept_headers(&listed, &answer.headers)?);
    let body = injected.redact_value(response::body(&answer.headers, &answer.body)?);
    Ok(json!({"status": status, "headers": headers, "body": body}))
}

impl ApiCall for Prepared {
    fn timeout_seconds(&self) -> u64 {
        self.timeout_seconds
    }

    fn call<'a>(self: Box<Self>, call: ToolCall<'a>) -> BoxFuture<'a, Result<ApiAnswer, FlowError>> {
        let method = self
            .operation
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_owned();
        let span = tracing::info_span!(
            "api.call",
            kn.api = %self.entry.api,
            kn.api.operation = %self.entry.operation,
            http.request.method = %method,
            http.response.status_code = tracing::field::Empty,
            server.address = %self.host,
        );
        let metrics = self.metrics.clone();
        async move {
            let started = Instant::now();
            let result = self.run(call).await;
            let outcome = match &result {
                Ok(ApiAnswer::Output(_)) => "ok",
                Ok(ApiAnswer::Deferred(_)) => "deferred",
                Err(error) => error.name.as_str(),
            };
            metrics.record(outcome, started);
            result
        }
        .instrument(span)
        .boxed()
    }
}
