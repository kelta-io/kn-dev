//! The telemetry query port (kn-dev spec p5/17 C12, C15, C17). **Security path** (rule 10).
//!
//! Every method takes a [`TenantScope`]; the filters are typed values the routes parsed, never
//! query text. The Tempo ([`tempo`]) and Loki ([`loki`]) adapters render their queries with
//! [`render`], check every answer row against the scope again, and reach the backends through
//! [`Http`]: a whole-call deadline, an answer cap, no redirects, `X-Scope-OrgID` and the
//! credential's `Authorization` (C18) sent only to the configured backend.
pub mod loki;
pub mod render;
pub mod tempo;

use crate::backends::credential::CredentialReader;
use crate::scope::TenantScope;
use crate::settings::{ObservabilitySettings, Values};
use base64::Engine as _;
use bytes::{Bytes, BytesMut};
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Digest as _;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// Which backend a failure came from (`meta.backend`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The trace store (Tempo).
    Traces,
    /// The log store (Loki).
    Logs,
}

impl Backend {
    /// `traces` or `logs`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Traces => "traces",
            Self::Logs => "logs",
        }
    }
}

/// Why a query has no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    /// `424 TELEMETRY_UNAVAILABLE`: not configured, unreachable, timed out or `5xx`.
    #[error("the {} backend is unavailable", .0.as_str())]
    Unavailable(Backend),
    /// `424 TELEMETRY_QUERY_FAILED`: a `3xx` or `4xx` to a query the port built.
    #[error("the {} backend refused the query", .0.as_str())]
    Failed(Backend),
    /// `424 TELEMETRY_ANSWER_TOO_LARGE`.
    #[error("the {} backend's answer is over the cap", .0.as_str())]
    TooLarge(Backend),
    /// `404 REQUEST_NOT_FOUND`: no entry span of the scope's tenant in the trace.
    #[error("the request is not in the tenant's telemetry")]
    NotFound,
    /// `400 INVALID_FILTER` at `parameter`: a filter whose rendered literal is too long.
    #[error("{parameter} is too long once quoted")]
    InvalidFilter {
        /// The query parameter.
        parameter: &'static str,
    },
}

/// A filter's time range, both ends as the caller gave them or defaulted (C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    /// `filter[from]`, inclusive.
    pub from: Timestamp,
    /// `filter[to]`, exclusive.
    pub to: Timestamp,
}

/// `filter[status]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusFilter {
    /// `1xx`–`5xx`: the hundreds digit.
    Class(u16),
    /// One status, 100–599.
    Exact(u16),
}

/// The request list's filters (C13), each value already checked.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestFilter {
    /// The range.
    pub range: Range,
    /// `filter[method]`.
    pub method: Option<String>,
    /// `filter[status]`.
    pub status: Option<StatusFilter>,
    /// `filter[path]`: a literal substring of `url.path`.
    pub path: Option<String>,
    /// `filter[route]`: an exact route id.
    pub route: Option<String>,
    /// `filter[user]`.
    pub user: Option<uuid::Uuid>,
    /// `filter[requestId]`.
    pub request_id: Option<String>,
    /// `filter[minDurationMs]`, in microseconds.
    pub min_duration_us: Option<u64>,
}

/// A log level, meaning that level and above in a filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// `trace`.
    Trace,
    /// `debug`.
    Debug,
    /// `info`.
    Info,
    /// `warn`.
    Warn,
    /// `error`.
    Error,
}

impl Level {
    /// Every level, lowest first.
    pub const ALL: [Self; 5] = [
        Self::Trace,
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
    ];

    /// The level's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// The level named `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == name)
    }

    /// The lowest OTLP `severity_number` of the level.
    pub fn severity_number(self) -> u8 {
        match self {
            Self::Trace => 1,
            Self::Debug => 5,
            Self::Info => 9,
            Self::Warn => 13,
            Self::Error => 17,
        }
    }

    /// The level of an OTLP `severity_number`.
    pub fn of_severity(number: u64) -> Option<Self> {
        match number {
            1..=4 => Some(Self::Trace),
            5..=8 => Some(Self::Debug),
            9..=12 => Some(Self::Info),
            13..=16 => Some(Self::Warn),
            17..=24 => Some(Self::Error),
            _ => None,
        }
    }
}

/// A trace id: 32 lower-case hexadecimal digits, not all zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceId(String);

impl TraceId {
    /// `text` in either case, or `None`.
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == 32
            && text.bytes().all(|b| b.is_ascii_hexdigit())
            && text.bytes().any(|b| b != b'0'))
        .then(|| Self(text.to_ascii_lowercase()))
    }

    /// The lower-case digits.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The log list's filters (C13).
#[derive(Clone, Debug, PartialEq)]
pub struct LogFilter {
    /// The range.
    pub range: Range,
    /// `filter[level]`: that level and above.
    pub level: Option<Level>,
    /// `filter[service]`.
    pub service: Option<String>,
    /// `filter[traceId]`.
    pub trace_id: Option<TraceId>,
    /// `filter[q]`: a literal substring of the message.
    pub q: Option<String>,
}

/// Where a page starts: after the row `(t, id)` of the previous page, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// The last row's time, in nanoseconds since the epoch.
    pub t: i128,
    /// The last row's id.
    pub id: String,
}

/// One page request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// `page[size]`.
    pub size: usize,
    /// `page[cursor]`, decoded and checked against the filters.
    pub cursor: Option<Cursor>,
}

impl Page {
    /// Whether the row `(t, id)` comes after the cursor in newest-first order.
    pub fn admits(&self, t: i128, id: &str) -> bool {
        self.cursor
            .as_ref()
            .is_none_or(|cursor| t < cursor.t || (t == cursor.t && id < cursor.id.as_str()))
    }
}

#[derive(Serialize, Deserialize)]
struct CursorWire {
    v: u8,
    t: String,
    id: String,
    h: String,
}

/// The cursor format version.
const CURSOR_VERSION: u8 = 1;

/// A hash of a list's filters and range, which a cursor carries (C17).
pub fn filter_hash(fingerprint: &str) -> String {
    sha2::Sha256::digest(fingerprint.as_bytes())
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The opaque cursor of `cursor` for the filters whose fingerprint is `fingerprint`.
pub fn encode_cursor(cursor: &Cursor, fingerprint: &str) -> String {
    let wire = CursorWire {
        v: CURSOR_VERSION,
        t: cursor.t.to_string(),
        id: cursor.id.clone(),
        h: filter_hash(fingerprint),
    };
    let json = serde_json::to_vec(&wire).unwrap_or_default();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
}

/// The cursor in `text`, or `None` when it does not parse, is of another version, or was made
/// for other filters (`400 INVALID_FILTER` at `page[cursor]`).
pub fn decode_cursor(text: &str, fingerprint: &str) -> Option<Cursor> {
    if text.len() > 512 {
        return None;
    }
    let json = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .ok()?;
    let wire: CursorWire = serde_json::from_slice(&json).ok()?;
    let id_ok = (1..=64).contains(&wire.id.len())
        && wire
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (wire.v == CURSOR_VERSION && wire.h == filter_hash(fingerprint) && id_ok)
        .then_some(())
        .and_then(|()| wire.t.parse::<i128>().ok())
        .map(|t| Cursor { t, id: wire.id })
}

/// One row of the request list: an entry span.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestRow {
    /// The entry span's id (the resource id).
    pub span_id: String,
    /// The trace id.
    pub trace_id: String,
    /// `kn.request.id`.
    pub request_id: Option<String>,
    /// The span's start, ns since the epoch.
    pub started_at: i128,
    /// The span's duration, ns.
    pub duration_ns: u64,
    /// `http.request.method`.
    pub method: Option<String>,
    /// `url.path`.
    pub path: Option<String>,
    /// `kn.route`.
    pub route: Option<String>,
    /// `http.response.status_code`.
    pub status: Option<i64>,
    /// `kn.user.id`.
    pub user: Option<String>,
}

/// One span of a trace's detail.
#[derive(Clone, Debug, PartialEq)]
pub struct SpanRow {
    /// The span id.
    pub span_id: String,
    /// Its parent among the listed spans, else `None`.
    pub parent_span_id: Option<String>,
    /// The span name.
    pub name: String,
    /// The resource's `service.name`.
    pub service: Option<String>,
    /// `server`, `client`, `internal`, `producer`, `consumer` or `unspecified`.
    pub kind: &'static str,
    /// Start, ns since the epoch.
    pub started_at: i128,
    /// Duration, ns.
    pub duration_ns: u64,
    /// `ok`, `error` or `unset`.
    pub status: &'static str,
    /// The exposed attributes only.
    pub attributes: Map<String, Value>,
}

/// One trace's detail (C13).
#[derive(Clone, Debug, PartialEq)]
pub struct TraceDetail {
    /// The trace id, lower case.
    pub trace_id: String,
    /// The trace's entry spans of the scope's tenant, oldest first.
    pub entries: Vec<RequestRow>,
    /// The trace's spans of the scope's tenant, oldest first.
    pub spans: Vec<SpanRow>,
}

/// One log record.
#[derive(Clone, Debug, PartialEq)]
pub struct LogRow {
    /// The stable id: the timestamp and a hash.
    pub id: String,
    /// ns since the epoch.
    pub timestamp: i128,
    /// The level.
    pub level: Option<Level>,
    /// `service_name`.
    pub service: Option<String>,
    /// The log line.
    pub message: String,
    /// The emitting target.
    pub target: Option<String>,
    /// `trace_id`.
    pub trace_id: Option<String>,
    /// `span_id`.
    pub span_id: Option<String>,
    /// The exposed attributes only.
    pub attributes: Map<String, Value>,
}

/// One page of rows: `next` is the cursor of the last row when more rows may exist.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed<T> {
    /// The rows, newest first.
    pub rows: Vec<T>,
    /// The cursor after the last row, when more may exist.
    pub next: Option<Cursor>,
}

/// The port (C12): every method takes the scope.
pub trait TelemetryQuery: Send + Sync {
    /// The tenant's entry spans matching `filter`, newest first.
    fn requests<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a RequestFilter,
        page: &'a Page,
    ) -> BoxFuture<'a, Result<Listed<RequestRow>, QueryError>>;

    /// One trace, scoped before it is fetched (C15).
    fn request<'a>(
        &'a self,
        scope: &'a TenantScope,
        trace: &'a TraceId,
    ) -> BoxFuture<'a, Result<TraceDetail, QueryError>>;

    /// The tenant's visible log records matching `filter`, newest first.
    fn logs<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a LogFilter,
        page: &'a Page,
    ) -> BoxFuture<'a, Result<Listed<LogRow>, QueryError>>;
}

/// One backend call's target and limits, from the settings at the time of the call.
pub struct Target {
    /// Which backend.
    pub backend: Backend,
    /// The configured base URL.
    pub base: Url,
    /// The whole-call deadline.
    pub timeout: Duration,
    /// The answer cap.
    pub cap: usize,
    /// `X-Scope-OrgID`.
    pub org_id: Option<String>,
    /// `Authorization`, sent only to `base`'s origin.
    pub authorization: Option<Secret<String>>,
}

impl Target {
    /// `base` joined with `path` (absolute, below the base's own path).
    pub fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        let joined = format!("{}{path}", self.base.path().trim_end_matches('/'));
        url.set_path(&joined);
        url
    }
}

/// The backends' HTTP client: no redirects, rustls, nothing else shared with other callers.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    /// A client that follows no redirect.
    ///
    /// # Errors
    /// The TLS stack cannot be built.
    pub fn new() -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }

    /// `GET url?query` within `target`'s deadline and cap (C17). The credential and the org id
    /// are sent only when `url` is on `target.base`'s origin (C18).
    ///
    /// # Errors
    /// [`QueryError::Unavailable`], [`QueryError::Failed`] or [`QueryError::TooLarge`].
    pub async fn get(
        &self,
        target: &Target,
        url: Url,
        query: &[(&str, String)],
    ) -> Result<Bytes, QueryError> {
        let backend = target.backend;
        let mut request = self
            .client
            .get(url.clone())
            .query(query)
            .header(http::header::ACCEPT, "application/json");
        if url.origin() == target.base.origin() {
            if let Some(org) = &target.org_id {
                request = request.header("X-Scope-OrgID", org);
            }
            if let Some(authorization) = &target.authorization {
                let mut value = http::HeaderValue::from_str(authorization.expose())
                    .map_err(|_| QueryError::Unavailable(backend))?;
                value.set_sensitive(true);
                request = request.header(http::header::AUTHORIZATION, value);
            }
        }
        let call = async {
            let mut response = request
                .send()
                .await
                .map_err(|_| QueryError::Unavailable(backend))?;
            let status = response.status();
            if status.is_server_error() {
                tracing::warn!(
                    backend = backend.as_str(),
                    status = status.as_u16(),
                    "telemetry backend answered 5xx"
                );
                return Err(QueryError::Unavailable(backend));
            }
            if !status.is_success() {
                // C17: the status only, never the query or the answer.
                tracing::error!(
                    backend = backend.as_str(),
                    status = status.as_u16(),
                    "telemetry backend refused a query"
                );
                return Err(QueryError::Failed(backend));
            }
            if response
                .content_length()
                .is_some_and(|length| length > target.cap as u64)
            {
                return Err(QueryError::TooLarge(backend));
            }
            let mut body = BytesMut::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| QueryError::Unavailable(backend))?
            {
                if body.len() + chunk.len() > target.cap {
                    return Err(QueryError::TooLarge(backend));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body.freeze())
        };
        tokio::time::timeout(target.timeout, call)
            .await
            .unwrap_or(Err(QueryError::Unavailable(backend)))
    }
}

/// The port over the configured backends: reads the settings at every call.
pub struct Backends {
    http: Http,
    settings: ObservabilitySettings,
    credentials: Arc<CredentialReader>,
}

impl Backends {
    /// The backends the settings name, with the credential `credentials` reads.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(
        settings: ObservabilitySettings,
        credentials: Arc<CredentialReader>,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: Http::new()?,
            settings,
            credentials,
        })
    }

    /// The current settings.
    pub fn values(&self) -> Values {
        self.settings.platform()
    }

    async fn target(&self, backend: Backend, values: &Values) -> Result<Target, QueryError> {
        let base = match backend {
            Backend::Traces => values.traces_url(),
            Backend::Logs => values.logs_url(),
        }
        .ok_or(QueryError::Unavailable(backend))?;
        let authorization = self
            .credentials
            .authorization(values.credential().as_deref())
            .await
            .map_err(|error| {
                tracing::warn!(backend = backend.as_str(), %error, "the backend credential is unavailable");
                QueryError::Unavailable(backend)
            })?;
        Ok(Target {
            backend,
            base,
            timeout: values.timeout(),
            cap: values.max_response_bytes(),
            org_id: values.org_id(),
            authorization,
        })
    }
}

impl TelemetryQuery for Backends {
    fn requests<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a RequestFilter,
        page: &'a Page,
    ) -> BoxFuture<'a, Result<Listed<RequestRow>, QueryError>> {
        Box::pin(async move {
            let values = self.values();
            let target = self.target(Backend::Traces, &values).await?;
            tempo::requests(&self.http, &target, scope, filter, page).await
        })
    }

    fn request<'a>(
        &'a self,
        scope: &'a TenantScope,
        trace: &'a TraceId,
    ) -> BoxFuture<'a, Result<TraceDetail, QueryError>> {
        Box::pin(async move {
            let values = self.values();
            let target = self.target(Backend::Traces, &values).await?;
            let search = Range {
                to: Timestamp::now(),
                from: Timestamp::now()
                    .checked_sub(jiff::SignedDuration::from_hours(
                        i64::try_from(values.max_range_hours()).unwrap_or(168),
                    ))
                    .unwrap_or(Timestamp::UNIX_EPOCH),
            };
            tempo::request(
                &self.http,
                &target,
                scope,
                trace,
                search,
                &values.traces_exposed(),
            )
            .await
        })
    }

    fn logs<'a>(
        &'a self,
        scope: &'a TenantScope,
        filter: &'a LogFilter,
        page: &'a Page,
    ) -> BoxFuture<'a, Result<Listed<LogRow>, QueryError>> {
        Box::pin(async move {
            let values = self.values();
            let target = self.target(Backend::Logs, &values).await?;
            loki::logs(
                &self.http,
                &target,
                scope,
                filter,
                page,
                &values.stream_selector(),
                &values.logs_exposed(),
            )
            .await
        })
    }
}

/// `ns` as RFC 3339 UTC with `digits` fractional digits (3 for spans, 9 for log records).
pub fn rfc3339(ns: i128, digits: usize) -> String {
    let Ok(timestamp) = Timestamp::from_nanosecond(ns) else {
        return String::new();
    };
    let seconds = timestamp.strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let fraction = format!("{:09}", ns.rem_euclid(1_000_000_000));
    format!("{seconds}.{}Z", &fraction[..digits.min(9)])
}

/// `ns` as milliseconds with three decimals.
pub fn millis(ns: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let micros = (ns / 1_000) as f64;
    micros / 1_000.0
}

/// The rows dropped because they lacked the scope's tenant (C15).
pub mod dropped {
    use super::Backend;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TRACES: AtomicU64 = AtomicU64::new(0);
    static LOGS: AtomicU64 = AtomicU64::new(0);

    fn counter() -> &'static opentelemetry::metrics::Counter<u64> {
        static COUNTER: OnceLock<opentelemetry::metrics::Counter<u64>> = OnceLock::new();
        COUNTER.get_or_init(|| {
            opentelemetry::global::meter("kn-observability")
                .u64_counter("kn_observability_rows_dropped_total")
                .with_description(
                    "Backend rows dropped because they did not carry the caller's tenant",
                )
                .build()
        })
    }

    /// Counts `n` dropped rows of `backend`; never logs their content.
    pub fn count(backend: Backend, n: u64) {
        if n == 0 {
            return;
        }
        match backend {
            Backend::Traces => TRACES.fetch_add(n, Ordering::Relaxed),
            Backend::Logs => LOGS.fetch_add(n, Ordering::Relaxed),
        };
        counter().add(
            n,
            &[opentelemetry::KeyValue::new("backend", backend.as_str())],
        );
    }

    /// The rows of `backend` dropped so far in this process.
    pub fn total(backend: Backend) -> u64 {
        match backend {
            Backend::Traces => TRACES.load(Ordering::Relaxed),
            Backend::Logs => LOGS.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
