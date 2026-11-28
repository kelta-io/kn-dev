//! Query parameters to typed filters (kn-dev spec p5/17 C13, p5/18 C8, C10): every value's
//! syntax is checked before any backend sees it.
use crate::query::{
    EndpointFilter, Level, LogFilter, METHODS, MetricFilter, Page, Quantile, Range, RequestFilter,
    SeriesFilter, SeriesMetric, StatusFilter, TraceId, decode_cursor, route_id_ok,
};
use jiff::{SignedDuration, Timestamp};
use serde_json::Value;

/// A refused query (`400`).
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    /// `INVALID_FILTER`, `INVALID_RANGE`, `RANGE_TOO_LONG` or `INVALID_QUERY`.
    pub code: &'static str,
    /// The error's title.
    pub title: &'static str,
    /// The detail.
    pub detail: String,
    /// `source.parameter`.
    pub parameter: String,
    /// `meta` members.
    pub meta: Vec<(String, Value)>,
}

impl Refusal {
    /// `400 INVALID_FILTER` at `parameter`.
    pub fn filter(parameter: &str, detail: &str) -> Self {
        Self {
            code: "INVALID_FILTER",
            title: "Bad Request",
            detail: detail.to_owned(),
            parameter: parameter.to_owned(),
            meta: Vec::new(),
        }
    }

    /// `400 INVALID_QUERY` at `parameter`: the JSON:API negotiation code of every API (spec p2/40).
    pub fn parameter(parameter: &str) -> Self {
        Self {
            code: "INVALID_QUERY",
            title: "Bad Request",
            detail: "This parameter is not supported here.".to_owned(),
            parameter: parameter.to_owned(),
            meta: Vec::new(),
        }
    }
}

/// A parsed list call: the filter, the page, and the parameters `links.next` repeats (the
/// explicit range first, then every filter as sent, then `page[size]`).
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed<F> {
    /// The filter.
    pub filter: F,
    /// The page.
    pub page: Page,
    /// The next page's parameters, without `page[cursor]`.
    pub next: Vec<(String, String)>,
}

const REQUEST_PARAMETERS: &[&str] = &[
    "filter[from]",
    "filter[to]",
    "filter[method]",
    "filter[status]",
    "filter[path]",
    "filter[route]",
    "filter[user]",
    "filter[requestId]",
    "filter[minDurationMs]",
    "page[size]",
    "page[cursor]",
    "sort",
];

const LOG_PARAMETERS: &[&str] = &[
    "filter[from]",
    "filter[to]",
    "filter[level]",
    "filter[service]",
    "filter[traceId]",
    "filter[q]",
    "page[size]",
    "page[cursor]",
    "sort",
];

const SUMMARY_PARAMETERS: &[&str] = &[
    "filter[from]",
    "filter[to]",
    "filter[route]",
    "filter[method]",
];

const SERIES_PARAMETERS: &[&str] = &[
    "filter[from]",
    "filter[to]",
    "filter[route]",
    "filter[method]",
    "filter[metric]",
    "filter[quantile]",
    "filter[step]",
];

const ENDPOINT_PARAMETERS: &[&str] = &[
    "filter[from]",
    "filter[to]",
    "filter[route]",
    "filter[method]",
    "filter[hasErrors]",
    "sort",
    "page[size]",
];

const METHOD_DETAIL: &str = "One of GET HEAD POST PUT PATCH DELETE OPTIONS _OTHER is expected.";

struct Query<'a> {
    pairs: &'a [(String, String)],
}

impl<'a> Query<'a> {
    fn check(pairs: &'a [(String, String)], allowed: &[&str]) -> Result<Self, Refusal> {
        for (i, (name, _)) in pairs.iter().enumerate() {
            if !allowed.contains(&name.as_str()) || pairs[..i].iter().any(|(seen, _)| seen == name)
            {
                return Err(Refusal::parameter(name));
            }
        }
        Ok(Self { pairs })
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        self.pairs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }
}

fn chars_between(value: &str, low: usize, high: usize) -> bool {
    (low..=high).contains(&value.chars().count())
}

fn route_id(value: &str) -> bool {
    route_id_ok(value)
}

fn method(query: &Query<'_>) -> Result<Option<String>, Refusal> {
    query
        .get("filter[method]")
        .map(|value| {
            METHODS
                .contains(&value)
                .then(|| value.to_owned())
                .ok_or_else(|| Refusal::filter("filter[method]", METHOD_DETAIL))
        })
        .transpose()
}

fn route(query: &Query<'_>) -> Result<Option<String>, Refusal> {
    query
        .get("filter[route]")
        .map(|value| {
            route_id(value)
                .then(|| value.to_owned())
                .ok_or_else(|| Refusal::filter("filter[route]", "A route id is expected."))
        })
        .transpose()
}

fn request_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn service(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=64).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn range(query: &Query<'_>, now: Timestamp, max_hours: u64) -> Result<Range, Refusal> {
    range_or(query, now, max_hours, 1)
}

/// The explicit range, else the `default_hours` before `filter[to]` (or now).
fn range_or(
    query: &Query<'_>,
    now: Timestamp,
    max_hours: u64,
    default_hours: u64,
) -> Result<Range, Refusal> {
    let time = |name: &str| -> Result<Option<Timestamp>, Refusal> {
        query
            .get(name)
            .map(|value| {
                value
                    .parse::<Timestamp>()
                    .map_err(|_| Refusal::filter(name, "An RFC 3339 timestamp is expected."))
            })
            .transpose()
    };
    let to = time("filter[to]")?.unwrap_or(now);
    let from = match time("filter[from]")? {
        Some(from) => from,
        None => to
            .checked_sub(SignedDuration::from_hours(
                i64::try_from(default_hours).unwrap_or(1),
            ))
            .map_err(|_| Refusal::filter("filter[to]", "The range is out of bounds."))?,
    };
    if from >= to {
        return Err(Refusal {
            code: "INVALID_RANGE",
            title: "Bad Request",
            detail: "filter[from] must be before filter[to].".to_owned(),
            parameter: "filter[from]".to_owned(),
            meta: Vec::new(),
        });
    }
    let max = SignedDuration::from_hours(i64::try_from(max_hours).unwrap_or(i64::MAX / 3600));
    if to.duration_since(from) > max {
        return Err(Refusal {
            code: "RANGE_TOO_LONG",
            title: "Bad Request",
            detail: format!("The range is at most {max_hours} hours."),
            parameter: "filter[from]".to_owned(),
            meta: vec![("maxHours".to_owned(), Value::from(max_hours))],
        });
    }
    Ok(Range { from, to })
}

fn page_size(query: &Query<'_>, max: usize, default: usize) -> Result<usize, Refusal> {
    match query.get("page[size]") {
        None => Ok(default),
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|size| (1..=max).contains(size))
            .ok_or_else(|| {
                Refusal::filter(
                    "page[size]",
                    &format!("An integer from 1 to {max} is expected."),
                )
            }),
    }
}

fn sort(query: &Query<'_>, only: &str) -> Result<(), Refusal> {
    match query.get("sort") {
        Some(value) if value != only => Err(Refusal {
            detail: format!("The only order is {only}."),
            ..Refusal::parameter("sort")
        }),
        _ => Ok(()),
    }
}

/// The parameters `links.next` repeats: the explicit range, every sent filter but the range,
/// `page[size]` and `sort`.
fn next_parameters(query: &Query<'_>, range: Range) -> Vec<(String, String)> {
    let mut out = vec![
        ("filter[from]".to_owned(), range.from.to_string()),
        ("filter[to]".to_owned(), range.to.to_string()),
    ];
    out.extend(
        query
            .pairs
            .iter()
            .filter(|(name, _)| {
                !matches!(
                    name.as_str(),
                    "filter[from]" | "filter[to]" | "page[cursor]"
                )
            })
            .cloned(),
    );
    out
}

fn cursor(query: &Query<'_>, fingerprint: &str) -> Result<Option<crate::query::Cursor>, Refusal> {
    query
        .get("page[cursor]")
        .map(|text| {
            decode_cursor(text, fingerprint).ok_or_else(|| {
                Refusal::filter(
                    "page[cursor]",
                    "The cursor is not one this list's links gave for these filters and range.",
                )
            })
        })
        .transpose()
}

/// What a request list's cursor is bound to.
pub fn request_fingerprint(filter: &RequestFilter) -> String {
    format!("requests:{filter:?}")
}

/// What a log list's cursor is bound to.
pub fn log_fingerprint(filter: &LogFilter) -> String {
    format!("logs:{filter:?}")
}

/// `GET /requests`'s parameters.
///
/// # Errors
/// The first refused parameter.
pub fn requests(
    pairs: &[(String, String)],
    now: Timestamp,
    max_hours: u64,
) -> Result<Parsed<RequestFilter>, Refusal> {
    let query = Query::check(pairs, REQUEST_PARAMETERS)?;
    sort(&query, "-startedAt")?;
    let range = range(&query, now, max_hours)?;
    let method = method(&query)?;
    let status = query
        .get("filter[status]")
        .map(|value| {
            let bytes = value.as_bytes();
            if bytes.len() == 3 && (b'1'..=b'5').contains(&bytes[0]) && &value[1..] == "xx" {
                Ok(StatusFilter::Class(u16::from(bytes[0] - b'0')))
            } else {
                value
                    .parse::<u16>()
                    .ok()
                    .filter(|status| (100..=599).contains(status) && !value.starts_with('+'))
                    .map(StatusFilter::Exact)
                    .ok_or_else(|| {
                        Refusal::filter(
                            "filter[status]",
                            "A class 1xx-5xx or a status 100-599 is expected.",
                        )
                    })
            }
        })
        .transpose()?;
    let path = query
        .get("filter[path]")
        .map(|value| {
            chars_between(value, 1, 200)
                .then(|| value.to_owned())
                .ok_or_else(|| Refusal::filter("filter[path]", "1 to 200 characters are expected."))
        })
        .transpose()?;
    let route = route(&query)?;
    let user = query
        .get("filter[user]")
        .map(|value| {
            uuid::Uuid::try_parse(value)
                .ok()
                .filter(|_| value.len() == 36)
                .ok_or_else(|| Refusal::filter("filter[user]", "A user id (UUID) is expected."))
        })
        .transpose()?;
    let request_id = query
        .get("filter[requestId]")
        .map(|value| {
            request_id(value).then(|| value.to_owned()).ok_or_else(|| {
                Refusal::filter(
                    "filter[requestId]",
                    "A request id is 1 to 64 of A-Z a-z 0-9 . _ -.",
                )
            })
        })
        .transpose()?;
    let min_duration_us = query
        .get("filter[minDurationMs]")
        .map(|value| {
            value
                .parse::<f64>()
                .ok()
                .filter(|ms| ms.is_finite() && (0.0..=3_600_000.0).contains(ms))
                .map(|ms| {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let us = (ms * 1_000.0).round() as u64;
                    us
                })
                .ok_or_else(|| {
                    Refusal::filter(
                        "filter[minDurationMs]",
                        "A number from 0 to 3600000 is expected.",
                    )
                })
        })
        .transpose()?;
    let size = page_size(&query, 100, 50)?;
    let filter = RequestFilter {
        range,
        method,
        status,
        path,
        route,
        user,
        request_id,
        min_duration_us,
    };
    let cursor = cursor(&query, &request_fingerprint(&filter))?;
    let next = next_parameters(&query, range);
    Ok(Parsed {
        filter,
        page: crate::query::Page { size, cursor },
        next,
    })
}

/// `GET /logs`'s parameters.
///
/// # Errors
/// The first refused parameter.
pub fn logs(
    pairs: &[(String, String)],
    now: Timestamp,
    max_hours: u64,
) -> Result<Parsed<LogFilter>, Refusal> {
    let query = Query::check(pairs, LOG_PARAMETERS)?;
    sort(&query, "-timestamp")?;
    // A trace's lines without a range: the whole allowed window, so a request page finds an older
    // trace's logs (kn-dev spec p4/16 C10; the request view sends only `filter[traceId]`).
    let default_hours = if query.get("filter[traceId]").is_some() {
        max_hours
    } else {
        1
    };
    let range = range_or(&query, now, max_hours, default_hours)?;
    let level = query
        .get("filter[level]")
        .map(|value| {
            Level::parse(value).ok_or_else(|| {
                Refusal::filter(
                    "filter[level]",
                    "One of trace debug info warn error is expected.",
                )
            })
        })
        .transpose()?;
    let service = query
        .get("filter[service]")
        .map(|value| {
            service(value).then(|| value.to_owned()).ok_or_else(|| {
                Refusal::filter("filter[service]", "A service name is 1 to 64 of a-z 0-9 -.")
            })
        })
        .transpose()?;
    let trace_id = query
        .get("filter[traceId]")
        .map(|value| {
            TraceId::parse(value).ok_or_else(|| {
                Refusal::filter(
                    "filter[traceId]",
                    "A trace id is 32 hexadecimal digits, not all zeros.",
                )
            })
        })
        .transpose()?;
    let q = query
        .get("filter[q]")
        .map(|value| {
            chars_between(value, 1, 200)
                .then(|| value.to_owned())
                .ok_or_else(|| Refusal::filter("filter[q]", "1 to 200 characters are expected."))
        })
        .transpose()?;
    let size = page_size(&query, 500, 100)?;
    let filter = LogFilter {
        range,
        level,
        service,
        trace_id,
        q,
    };
    let cursor = cursor(&query, &log_fingerprint(&filter))?;
    let next = next_parameters(&query, range);
    Ok(Parsed {
        filter,
        page: crate::query::Page { size, cursor },
        next,
    })
}

/// The default step: the smallest of R3's ladder, at least `min_step`, that gives at most 360
/// points (spec p5/18 C8).
pub const STEP_LADDER: [u64; 6] = [60, 300, 1800, 7200, 21_600, 86_400];
/// The most points a series answers (C8).
pub const MAX_POINTS: u64 = 1000;
/// The largest step (C8).
pub const MAX_STEP: u64 = 86_400;

fn range_seconds(range: Range) -> u64 {
    u64::try_from(range.to.as_second() - range.from.as_second()).unwrap_or(0)
}

/// R3's ladder: the smallest step of [`STEP_LADDER`] at least `min_step` with at most 360 points.
pub fn default_step(range: Range, min_step: u64) -> u64 {
    let seconds = range_seconds(range);
    STEP_LADDER
        .into_iter()
        .filter(|step| *step >= min_step)
        .find(|step| seconds.div_ceil(*step) <= 360)
        .unwrap_or(MAX_STEP)
}

fn metric_base(query: &Query<'_>, now: Timestamp, max_hours: u64) -> Result<MetricFilter, Refusal> {
    Ok(MetricFilter {
        range: range(query, now, max_hours)?,
        route: route(query)?,
        method: method(query)?,
    })
}

/// `GET /metrics/summary`'s parameters (C8).
///
/// # Errors
/// The first refused parameter.
pub fn metric_summary(
    pairs: &[(String, String)],
    now: Timestamp,
    max_hours: u64,
) -> Result<MetricFilter, Refusal> {
    let query = Query::check(pairs, SUMMARY_PARAMETERS)?;
    metric_base(&query, now, max_hours)
}

/// `GET /metrics/series`'s parameters (C8): the step defaults to R3's ladder; a given step is
/// bounded by `min_step` and [`MAX_POINTS`] (`400 STEP_TOO_SMALL`) and by [`MAX_STEP`].
///
/// # Errors
/// The first refused parameter.
pub fn metric_series(
    pairs: &[(String, String)],
    now: Timestamp,
    max_hours: u64,
    min_step: u64,
) -> Result<SeriesFilter, Refusal> {
    let query = Query::check(pairs, SERIES_PARAMETERS)?;
    let base = metric_base(&query, now, max_hours)?;
    let metric = query
        .get("filter[metric]")
        .and_then(SeriesMetric::parse)
        .ok_or_else(|| {
            Refusal::filter(
                "filter[metric]",
                "One of requests client-errors server-errors auth-failures rate-limited latency is expected.",
            )
        })?;
    let quantiles = match query.get("filter[quantile]") {
        None if metric == SeriesMetric::Latency => Quantile::ALL.to_vec(),
        None => Vec::new(),
        Some(_) if metric != SeriesMetric::Latency => {
            return Err(Refusal::filter(
                "filter[quantile]",
                "A quantile applies to the latency only.",
            ));
        }
        Some(value) => {
            let mut quantiles = value
                .split(',')
                .map(Quantile::parse)
                .collect::<Option<Vec<_>>>()
                .filter(|list| !list.is_empty())
                .ok_or_else(|| {
                    Refusal::filter(
                        "filter[quantile]",
                        "A comma list of p50 p95 p99 is expected.",
                    )
                })?;
            quantiles.sort();
            quantiles.dedup();
            quantiles
        }
    };
    let seconds = range_seconds(base.range);
    let step = match query.get("filter[step]") {
        None => default_step(base.range, min_step),
        Some(value) => {
            let step = value
                .parse::<u64>()
                .ok()
                .filter(|step| value.bytes().all(|b| b.is_ascii_digit()) && *step <= MAX_STEP)
                .ok_or_else(|| {
                    Refusal::filter(
                        "filter[step]",
                        &format!("An integer number of seconds up to {MAX_STEP} is expected."),
                    )
                })?;
            let smallest = min_step.max(seconds.div_ceil(MAX_POINTS));
            if step < smallest {
                return Err(Refusal {
                    code: "STEP_TOO_SMALL",
                    title: "Bad Request",
                    detail: format!(
                        "The smallest step for this range is {smallest} seconds (at most {MAX_POINTS} points)."
                    ),
                    parameter: "filter[step]".to_owned(),
                    meta: vec![("minStepSeconds".to_owned(), Value::from(smallest))],
                });
            }
            step
        }
    };
    Ok(SeriesFilter {
        base,
        metric,
        quantiles,
        step_seconds: step,
    })
}

/// A column `GET /metrics/endpoints` sorts by (C8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    /// `requests`.
    Requests,
    /// `errors`: client and server errors.
    Errors,
    /// `errorRate`.
    ErrorRate,
    /// `p50`.
    P50,
    /// `p95`.
    P95,
    /// `p99`.
    P99,
    /// `avg`.
    Avg,
    /// `route`.
    Route,
}

impl SortKey {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "requests" => Self::Requests,
            "errors" => Self::Errors,
            "errorRate" => Self::ErrorRate,
            "p50" => Self::P50,
            "p95" => Self::P95,
            "p99" => Self::P99,
            "avg" => Self::Avg,
            "route" => Self::Route,
            _ => return None,
        })
    }
}

/// `sort`: a key and its direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    /// The column.
    pub key: SortKey,
    /// `-` before it.
    pub descending: bool,
}

/// `GET /metrics/endpoints`'s parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointQuery {
    /// The port's filter.
    pub filter: EndpointFilter,
    /// `filter[hasErrors]`.
    pub has_errors: bool,
    /// `sort`, default `-requests`.
    pub sort: Sort,
    /// `page[size]`, default 20.
    pub size: usize,
}

/// `GET /metrics/endpoints`'s parameters (C8).
///
/// # Errors
/// The first refused parameter.
pub fn metric_endpoints(
    pairs: &[(String, String)],
    now: Timestamp,
    max_hours: u64,
) -> Result<EndpointQuery, Refusal> {
    let query = Query::check(pairs, ENDPOINT_PARAMETERS)?;
    let sort = match query.get("sort") {
        None => Sort {
            key: SortKey::Requests,
            descending: true,
        },
        Some(value) => {
            let (descending, name) = value
                .strip_prefix('-')
                .map_or((false, value), |name| (true, name));
            let key = SortKey::parse(name).ok_or_else(|| Refusal {
                detail: "One of requests errors errorRate p50 p95 p99 avg route, - for descending, is expected.".to_owned(),
                ..Refusal::parameter("sort")
            })?;
            Sort { key, descending }
        }
    };
    let base = metric_base(&query, now, max_hours)?;
    let has_errors = match query.get("filter[hasErrors]") {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            return Err(Refusal::filter(
                "filter[hasErrors]",
                "true or false is expected.",
            ));
        }
    };
    let size = page_size(&query, 100, 20)?;
    Ok(EndpointQuery {
        filter: EndpointFilter { base },
        has_errors,
        sort,
        size,
    })
}
