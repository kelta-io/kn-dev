//! The metrics store adapter (kn-dev spec p5/18 C3–C7, C22): a Prometheus HTTP API (Mimir in
//! production, the LGTM image's Prometheus in the test stacks). **Security path** (rule 10).
//!
//! - Every query is rendered by [`promql`]: the tenant and entry matchers first in every
//!   selector, `sum by (<tenant label>, …)` in every aggregation. There is no query language.
//! - Every answer series is checked again: a series without the scope's tenant, or with a route,
//!   method or status outside its syntax, is dropped and counted (C5), never logged.
//! - Load (C3): at most `observability.metrics.max-concurrent-queries` queries per tenant at a
//!   time on this replica, ranges aligned, answers cached 15 s per tenant and rendered query.
//! - Before a route's queries, the calls counter and the latency histogram must be known to the
//!   store (C22), so a misnamed metric or a generator writing elsewhere is `424`, never zeros.
pub mod analytics;

use super::render::promql::{self, Filters, Function, Label, Quantile, Status};
use super::{
    Backend, Counts, EndpointFilter, EndpointRow, EndpointsAnswer, Http, LatencyMs, METHODS,
    MetricFilter, MetricSeries, MetricSummary, Point, QueryError, Range, SeriesAnswer,
    SeriesFilter, SeriesMetric, Target, dropped, route_id_ok,
};
use crate::scope::TenantScope;
use crate::settings::Values;
use futures::future::try_join_all;
use jiff::Timestamp;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// How long an answer is reused for the same tenant and rendered query (C3).
pub const ANSWER_TTL: Duration = Duration::from_secs(15);
/// How long a metric found in the store is trusted (C22).
pub const KNOWN_TTL: Duration = Duration::from_secs(60);
/// The most answers kept; past it, expired ones go, then all.
const CACHE_MAX: usize = 4096;
/// The summary's and the endpoints' alignment (C3).
const MINUTE: i64 = 60;

/// How a query is evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    /// `/api/v1/query` at `time` (s): a vector.
    Instant {
        /// The evaluation time.
        time: i64,
    },
    /// `/api/v1/query_range`: a matrix.
    Range {
        /// The first point (s).
        start: i64,
        /// The last point (s).
        end: i64,
        /// The step (s).
        step: u64,
    },
}

/// One checked answer series: its labels and its values.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// `kn_route`, checked against the route id syntax.
    pub route: Option<String>,
    /// `http_request_method`, one of [`METHODS`].
    pub method: Option<String>,
    /// `http_response_status_code`, 100–599.
    pub status: Option<u16>,
    /// `(time in s, value)`; a non-finite value (`NaN`, no data) is `None`.
    pub values: Vec<(i64, Option<f64>)>,
}

impl Sample {
    fn first(&self) -> Option<f64> {
        self.values.first().and_then(|(_, value)| *value)
    }
}

/// A cached answer and when it was read.
type Cached = (Instant, Arc<Vec<Sample>>);

/// The adapter's per-replica state: the per-tenant query slots, the answer cache and the metrics
/// known to the store.
#[derive(Default)]
pub struct Metrics {
    slots: Mutex<HashMap<String, (usize, Arc<Semaphore>)>>,
    cache: Mutex<HashMap<String, Cached>>,
    known: Mutex<HashMap<String, Instant>>,
    pub(super) dashboard: analytics::Dashboard,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `range` aligned down to `unit` seconds at both ends; at least one `unit` long.
pub fn align(range: Range, unit: i64) -> Range {
    let floor = |t: Timestamp| t.as_second().div_euclid(unit) * unit;
    let to = floor(range.to);
    let from = floor(range.from).min(to - unit);
    Range {
        from: Timestamp::from_second(from).unwrap_or(range.from),
        to: Timestamp::from_second(to).unwrap_or(range.to),
    }
}

/// `range` aligned down to the step at both ends (a series' points, C3, C8).
pub fn align_to_step(range: Range, step: u64) -> Range {
    let step = i64::try_from(step).unwrap_or(MINUTE).max(1);
    let floor = |t: Timestamp| t.as_second().div_euclid(step) * step;
    let (from, to) = (floor(range.from), floor(range.to));
    Range {
        from: Timestamp::from_second(from).unwrap_or(range.from),
        to: Timestamp::from_second(to.max(from)).unwrap_or(range.to),
    }
}

fn window(range: Range) -> u64 {
    u64::try_from(range.to.as_second() - range.from.as_second())
        .unwrap_or(0)
        .max(1)
}

fn count(value: Option<f64>) -> u64 {
    value.filter(|v| v.is_finite() && *v > 0.0).map_or(0, |v| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = v.round() as u64;
        n
    })
}

fn ms(seconds: Option<f64>) -> Option<f64> {
    seconds
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| (s * 1_000_000.0).round() / 1_000.0)
}

fn avg_ms(sum: Option<f64>, count: Option<f64>) -> Option<f64> {
    match (sum, count) {
        (Some(sum), Some(count)) if count > 0.0 => ms(Some(sum / count)),
        _ => None,
    }
}

/// A Prometheus error type, as C6 maps it.
fn error_type(backend: Backend, kind: Option<&str>) -> QueryError {
    tracing::error!(
        backend = backend.as_str(),
        error_type = kind.unwrap_or("unknown"),
        "the metrics store refused a query"
    );
    match kind {
        Some("timeout" | "unavailable") => QueryError::Unavailable(backend),
        Some("execution") => QueryError::TooLarge(backend),
        _ => QueryError::Failed(backend),
    }
}

/// The `data` of a Prometheus answer, or the error C6 maps its status, body and warnings to.
///
/// # Errors
/// [`QueryError::Unavailable`], [`QueryError::TooLarge`] or [`QueryError::Failed`].
pub fn answer_data(status: http::StatusCode, body: &[u8]) -> Result<Value, QueryError> {
    let backend = Backend::Metrics;
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let kind = parsed
        .as_ref()
        .and_then(|v| v.get("errorType"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let kind = kind.as_deref();
    if status.is_server_error() || status == http::StatusCode::TOO_MANY_REQUESTS {
        tracing::warn!(
            backend = backend.as_str(),
            status = status.as_u16(),
            "the metrics store is unavailable"
        );
        return Err(QueryError::Unavailable(backend));
    }
    if status == http::StatusCode::UNPROCESSABLE_ENTITY {
        return Err(QueryError::TooLarge(backend));
    }
    if !status.is_success() {
        return Err(error_type(
            backend,
            if status.is_client_error() { kind } else { None },
        ));
    }
    let Some(parsed) = parsed else {
        return Err(error_type(backend, None));
    };
    if parsed.get("status").and_then(Value::as_str) != Some("success") {
        return Err(error_type(backend, kind));
    }
    // C6: a warning of partial or truncated data is a backend that cannot answer in full.
    let partial = parsed
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|warning| {
            let warning = warning.to_ascii_lowercase();
            warning.contains("partial") || warning.contains("truncat")
        });
    if partial {
        tracing::warn!(
            backend = backend.as_str(),
            "the metrics store answered partial data"
        );
        return Err(QueryError::Unavailable(backend));
    }
    Ok(parsed.get("data").cloned().unwrap_or(Value::Null))
}

fn number(value: &Value) -> Option<f64> {
    let parsed = match value {
        Value::String(text) => text.parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    parsed.is_finite().then_some(parsed)
}

fn point(pair: &Value) -> Option<(i64, Option<f64>)> {
    let pair = pair.as_array()?;
    #[allow(clippy::cast_possible_truncation)]
    let time = pair.first()?.as_f64()?.round() as i64;
    Some((time, pair.get(1).and_then(number)))
}

/// The labels a query's answer must carry, besides the tenant.
#[derive(Clone, Copy, Debug, Default)]
pub struct Required {
    /// The method.
    pub method: bool,
    /// The status.
    pub status: bool,
}

/// The answer series of `data` that carry `tenant` and valid labels (C5); the others are
/// dropped and counted. `None`: `data` is not of the result type `shape` asks for.
pub fn checked(
    data: &Value,
    shape: Shape,
    tenant: &str,
    required: Required,
) -> Option<Vec<Sample>> {
    let expected = match shape {
        Shape::Instant { .. } => "vector",
        Shape::Range { .. } => "matrix",
    };
    if data.get("resultType").and_then(Value::as_str) != Some(expected) {
        return None;
    }
    let results = data.get("result")?.as_array()?;
    let mut kept = Vec::with_capacity(results.len());
    let mut dropped_series = 0_u64;
    for series in results {
        match sample(series, shape, tenant, required) {
            Some(sample) => kept.push(sample),
            None => dropped_series += 1,
        }
    }
    dropped::count(Backend::Metrics, dropped_series);
    Some(kept)
}

fn sample(series: &Value, shape: Shape, tenant: &str, required: Required) -> Option<Sample> {
    let labels = series.get("metric")?.as_object()?;
    let label = |name: &str| labels.get(name).and_then(Value::as_str);
    if label(promql::TENANT) != Some(tenant) {
        return None;
    }
    let route = match label(promql::ROUTE) {
        Some(route) if route_id_ok(route) => Some(route.to_owned()),
        Some(_) => return None,
        None => None,
    };
    let method = match label(promql::METHOD) {
        Some(method) if METHODS.contains(&method) => Some(method.to_owned()),
        Some(_) => return None,
        None if required.method => return None,
        None => None,
    };
    let status = match label(promql::STATUS) {
        Some(text) => Some(
            text.parse::<u16>()
                .ok()
                .filter(|s| (100..=599).contains(s) && text.len() == 3)?,
        ),
        None if required.status => return None,
        None => None,
    };
    let values = match shape {
        Shape::Instant { .. } => vec![point(series.get("value")?)?],
        Shape::Range { .. } => series
            .get("values")?
            .as_array()?
            .iter()
            .map(point)
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Sample {
        route,
        method,
        status,
        values,
    })
}

/// One query of a route: its rendered text, its shape and the labels its series need.
struct Query {
    promql: String,
    shape: Shape,
    required: Required,
}

struct Names {
    calls: String,
    bucket: String,
    sum: String,
    count: String,
}

impl Names {
    fn of(values: &Values) -> Self {
        let latency = values.latency_metric();
        Self {
            calls: values.calls_metric(),
            bucket: format!("{latency}_bucket"),
            sum: format!("{latency}_sum"),
            count: format!("{latency}_count"),
        }
    }
}

fn filters(filter: &MetricFilter, status: Option<Status>) -> Filters<'_> {
    Filters {
        route: filter.route.as_deref(),
        method: filter.method.as_deref(),
        status,
    }
}

impl Metrics {
    fn slot(&self, tenant: &str, size: usize) -> Arc<Semaphore> {
        let mut slots = lock(&self.slots);
        let entry = slots
            .entry(tenant.to_owned())
            .or_insert_with(|| (size, Arc::new(Semaphore::new(size))));
        if entry.0 != size {
            *entry = (size, Arc::new(Semaphore::new(size)));
        }
        entry.1.clone()
    }

    /// One call to the metrics store under the tenant's slot (C3), mapped as C6 says.
    async fn call(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Value, QueryError> {
        let slot = self.slot(&scope.tenant_text(), values.max_concurrent_queries());
        let _permit = tokio::time::timeout(values.timeout(), slot.acquire_owned())
            .await
            .map_err(|_| QueryError::Unavailable(Backend::Metrics))?
            .map_err(|_| QueryError::Unavailable(Backend::Metrics))?;
        let (status, body) = http.fetch(target, target.url(path), params).await?;
        answer_data(status, &body)
    }

    /// C22: both span metrics are known to the store, else [`QueryError::MetricMissing`].
    async fn probe(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        names: &Names,
    ) -> Result<(), QueryError> {
        let base = format!(
            "{}|{}|",
            target.base,
            target.org_id.as_deref().unwrap_or_default()
        );
        let wanted = [names.calls.as_str(), names.bucket.as_str()];
        let fresh = {
            let known = lock(&self.known);
            wanted.iter().all(|name| {
                known
                    .get(&format!("{base}{name}"))
                    .is_some_and(|at| at.elapsed() < KNOWN_TTL)
            })
        };
        if fresh {
            return Ok(());
        }
        let now = Timestamp::now();
        let hours = i64::try_from(values.metrics_max_range_hours()).unwrap_or(720);
        let start = now.as_second() - hours * 3600;
        let mut params: Vec<(&str, String)> = wanted
            .iter()
            .map(|name| ("match[]", (*name).to_owned()))
            .collect();
        params.push(("start", start.to_string()));
        params.push(("end", now.as_second().to_string()));
        let data = self
            .call(
                http,
                target,
                values,
                scope,
                "/api/v1/label/__name__/values",
                &params,
            )
            .await?;
        let found: Vec<&str> = data
            .as_array()
            .ok_or(QueryError::Failed(Backend::Metrics))?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        if !wanted.iter().all(|name| found.contains(name)) {
            tracing::warn!(
                backend = Backend::Metrics.as_str(),
                "a span metric is not in the metrics store"
            );
            return Err(QueryError::MetricMissing);
        }
        let mut known = lock(&self.known);
        for name in wanted {
            known.insert(format!("{base}{name}"), Instant::now());
        }
        Ok(())
    }

    /// One query: from the cache, else from the store, its series checked (C3, C5).
    async fn run(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        query: &Query,
    ) -> Result<Arc<Vec<Sample>>, QueryError> {
        let tenant = scope.tenant_text();
        let key = format!(
            "{tenant}\n{}\n{}\n{:?}\n{}",
            target.base,
            target.org_id.as_deref().unwrap_or_default(),
            query.shape,
            query.promql
        );
        if let Some((at, samples)) = lock(&self.cache).get(&key)
            && at.elapsed() < ANSWER_TTL
        {
            return Ok(samples.clone());
        }
        let (path, params) = match query.shape {
            Shape::Instant { time } => (
                "/api/v1/query",
                vec![("query", query.promql.clone()), ("time", time.to_string())],
            ),
            Shape::Range { start, end, step } => (
                "/api/v1/query_range",
                vec![
                    ("query", query.promql.clone()),
                    ("start", start.to_string()),
                    ("end", end.to_string()),
                    ("step", step.to_string()),
                ],
            ),
        };
        let data = self
            .call(http, target, values, scope, path, &params)
            .await?;
        let samples = Arc::new(
            checked(&data, query.shape, &tenant, query.required).ok_or_else(|| {
                tracing::error!(
                    backend = Backend::Metrics.as_str(),
                    "the metrics store answered another result type"
                );
                QueryError::Failed(Backend::Metrics)
            })?,
        );
        let mut cache = lock(&self.cache);
        if cache.len() >= CACHE_MAX {
            cache.retain(|_, (at, _)| at.elapsed() < ANSWER_TTL);
            if cache.len() >= CACHE_MAX {
                cache.clear();
            }
        }
        cache.insert(key, (Instant::now(), samples.clone()));
        Ok(samples)
    }

    /// Runs `queries` concurrently: one failing fails all (C6).
    async fn run_all(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        queries: &[Query],
    ) -> Result<Vec<Arc<Vec<Sample>>>, QueryError> {
        try_join_all(
            queries
                .iter()
                .map(|query| self.run(http, target, values, scope, query)),
        )
        .await
    }

    /// The six queries of a summary or an endpoint table: the counts by status, the latency's
    /// `_sum` and `_count`, and the three quantiles, each by the tenant and `labels` (C4). The
    /// latency queries leave out upgraded connections, which the counts keep.
    fn six(
        scope: &TenantScope,
        names: &Names,
        filter: &MetricFilter,
        range: Range,
        labels: &[Label],
    ) -> Result<Vec<Query>, QueryError> {
        let window = window(range);
        let shape = Shape::Instant {
            time: range.to.as_second(),
        };
        let grouped = !labels.is_empty();
        let mut by_status = labels.to_vec();
        by_status.push(Label::Status);
        let latency = |metric: &str| {
            promql::selector(scope, metric, filters(filter, Some(Status::NotUpgraded)))
        };
        let mut queries = vec![
            Query {
                promql: promql::sum(
                    Function::Increase,
                    &promql::selector(scope, &names.calls, filters(filter, None))?,
                    window,
                    &by_status,
                ),
                shape,
                required: Required {
                    method: grouped,
                    status: true,
                },
            },
            Query {
                promql: promql::sum(Function::Increase, &latency(&names.sum)?, window, labels),
                shape,
                required: Required {
                    method: grouped,
                    status: false,
                },
            },
            Query {
                promql: promql::sum(Function::Increase, &latency(&names.count)?, window, labels),
                shape,
                required: Required {
                    method: grouped,
                    status: false,
                },
            },
        ];
        let bucket = latency(&names.bucket)?;
        for quantile in Quantile::ALL {
            queries.push(Query {
                promql: promql::quantile(quantile, &bucket, window, labels),
                shape,
                required: Required {
                    method: grouped,
                    status: false,
                },
            });
        }
        Ok(queries)
    }

    /// `GET /metrics/summary` (C8): six queries over the range aligned to the minute.
    ///
    /// # Errors
    /// C6's `424`s, [`QueryError::MetricMissing`] (C22).
    pub async fn summary(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        filter: &MetricFilter,
    ) -> Result<MetricSummary, QueryError> {
        let names = Names::of(values);
        let range = align(filter.range, MINUTE);
        let queries = Self::six(scope, &names, filter, range, &[])?;
        self.probe(http, target, values, scope, &names).await?;
        let answers = self.run_all(http, target, values, scope, &queries).await?;
        let mut counts = Counts::default();
        for sample in answers[0].iter() {
            if let Some(status) = sample.status {
                counts.add(status, count(sample.first()));
            }
        }
        let first = |i: usize| answers[i].first().and_then(Sample::first);
        let mut latency = LatencyMs {
            avg: avg_ms(first(1), first(2)),
            ..LatencyMs::default()
        };
        for (i, quantile) in Quantile::ALL.into_iter().enumerate() {
            latency.set(quantile, ms(first(3 + i)));
        }
        if counts.requests == 0 {
            latency = LatencyMs::default();
        }
        Ok(MetricSummary {
            range,
            counts,
            latency,
        })
    }

    /// `GET /metrics/endpoints` (C8): the six queries by route and method.
    ///
    /// # Errors
    /// C6's `424`s, [`QueryError::MetricMissing`] (C22).
    pub async fn endpoints(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        filter: &EndpointFilter,
    ) -> Result<EndpointsAnswer, QueryError> {
        let names = Names::of(values);
        let range = align(filter.base.range, MINUTE);
        let queries = Self::six(
            scope,
            &names,
            &filter.base,
            range,
            &[Label::Route, Label::Method],
        )?;
        self.probe(http, target, values, scope, &names).await?;
        let answers = self.run_all(http, target, values, scope, &queries).await?;
        type Key = (Option<String>, String);
        let key = |sample: &Sample| -> Option<Key> {
            Some((sample.route.clone(), sample.method.clone()?))
        };
        let mut rows: HashMap<Key, (Counts, LatencyMs, Option<f64>, Option<f64>)> = HashMap::new();
        for sample in answers[0].iter() {
            if let (Some(key), Some(status)) = (key(sample), sample.status) {
                rows.entry(key)
                    .or_default()
                    .0
                    .add(status, count(sample.first()));
            }
        }
        for sample in answers[1].iter() {
            if let Some(row) = key(sample).and_then(|key| rows.get_mut(&key)) {
                row.2 = sample.first();
            }
        }
        for sample in answers[2].iter() {
            if let Some(row) = key(sample).and_then(|key| rows.get_mut(&key)) {
                row.3 = sample.first();
            }
        }
        for (i, quantile) in Quantile::ALL.into_iter().enumerate() {
            for sample in answers[3 + i].iter() {
                if let Some(row) = key(sample).and_then(|key| rows.get_mut(&key)) {
                    row.1.set(quantile, ms(sample.first()));
                }
            }
        }
        let rows = rows
            .into_iter()
            .filter(|(_, (counts, ..))| counts.requests > 0)
            .map(|((route, method), (counts, mut latency, sum, n))| {
                latency.avg = avg_ms(sum, n);
                EndpointRow {
                    route,
                    method,
                    counts,
                    latency,
                }
            })
            .collect();
        Ok(EndpointsAnswer { range, rows })
    }

    /// `GET /metrics/series` (C8): one range query, or one per quantile, over the range aligned
    /// to the step; the window of `rate`/`increase` is the step.
    ///
    /// # Errors
    /// C6's `424`s, [`QueryError::MetricMissing`] (C22).
    pub async fn series(
        &self,
        http: &Http,
        target: &Target,
        values: &Values,
        scope: &TenantScope,
        filter: &SeriesFilter,
    ) -> Result<SeriesAnswer, QueryError> {
        let names = Names::of(values);
        let step = filter.step_seconds.max(1);
        let range = align_to_step(filter.base.range, step);
        let shape = Shape::Range {
            start: range.from.as_second(),
            end: range.to.as_second(),
            step,
        };
        let required = Required::default();
        let status = match filter.metric {
            SeriesMetric::ClientErrors => Some(Status::Client),
            SeriesMetric::ServerErrors => Some(Status::Server),
            SeriesMetric::AuthFailures => Some(Status::Auth),
            SeriesMetric::RateLimited => Some(Status::RateLimited),
            SeriesMetric::Latency => Some(Status::NotUpgraded),
            SeriesMetric::Requests => None,
        };
        let mut queries = Vec::new();
        let mut quantiles = Vec::new();
        if filter.metric == SeriesMetric::Latency {
            let bucket = promql::selector(scope, &names.bucket, filters(&filter.base, status))?;
            for quantile in &filter.quantiles {
                quantiles.push(Some(*quantile));
                queries.push(Query {
                    promql: promql::quantile(*quantile, &bucket, step, &[]),
                    shape,
                    required,
                });
            }
        } else {
            let selector = promql::selector(scope, &names.calls, filters(&filter.base, status))?;
            let function = if filter.metric == SeriesMetric::Requests {
                Function::Rate
            } else {
                Function::Increase
            };
            quantiles.push(None);
            queries.push(Query {
                promql: promql::sum(function, &selector, step, &[]),
                shape,
                required,
            });
        }
        self.probe(http, target, values, scope, &names).await?;
        let answers = self.run_all(http, target, values, scope, &queries).await?;
        let times: Vec<i64> = (range.from.as_second()..=range.to.as_second())
            .step_by(usize::try_from(step).unwrap_or(60))
            .collect();
        let series = answers
            .iter()
            .zip(quantiles)
            .map(|(samples, quantile)| {
                let mut at: HashMap<i64, f64> = HashMap::new();
                for sample in samples.iter() {
                    for (time, value) in &sample.values {
                        if let Some(value) = value {
                            *at.entry(*time).or_default() += value;
                        }
                    }
                }
                let points = times
                    .iter()
                    .map(|time| {
                        let raw = at.get(time).copied();
                        let value = match filter.metric {
                            SeriesMetric::Latency => ms(raw),
                            SeriesMetric::Requests => {
                                Some((raw.unwrap_or(0.0) * 10_000.0).round() / 10_000.0)
                            }
                            _ => {
                                #[allow(clippy::cast_precision_loss)]
                                let n = count(raw) as f64;
                                Some(n)
                            }
                        };
                        Point {
                            at: Timestamp::from_second(*time).unwrap_or(range.from),
                            value,
                        }
                    })
                    .collect();
                MetricSeries {
                    metric: filter.metric,
                    quantile,
                    step_seconds: step,
                    points,
                }
            })
            .collect();
        Ok(SeriesAnswer { range, series })
    }
}

#[cfg(test)]
mod tests;
