//! The report routes (kn-dev spec p11/01; kn-protocol `openapi/core/reports.yaml`; `docs/query.md`
//! → Reports). **Security path.**
//!
//! - `POST /{slug}/api/report-checks`: is this definition sound, for this caller (R19–R23)? It
//!   reads metadata and no record.
//! - `POST /{slug}/api/report-previews`: checks it and runs it as this caller (R24–R41).
//!
//! Neither stores anything. Both need `CREATE_REPORTS`. What a report is, what a caller may see of
//! it and how its table is made are `core_reporting`'s; the SQL is `core_query::report`'s. This
//! module is the host: the caller's one `REPEATABLE READ READ ONLY` transaction (R25), one
//! access-stage decision per collection, the metadata a check asks for ([`facts`]), the run's time
//! and the runs at once ([`concurrency`]).

pub mod concurrency;
mod facts;

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::{FromRef, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::RecordsState;
use core_api::body::{self, Target};
use core_api::error::{ApiError, Context};
use core_api::records::{Gate, context};
use core_query::EngineError;
use core_reporting::problem::{Problem, Severity};
use core_reporting::{Checked, ParameterProblem, RunError};
use core_settings::api::RequestHead;
use jiff::tz::TimeZone;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::metric_definitions::{Opened, Session, begin};
use concurrency::Runs;

/// The check.
pub const CHECKS_PATH: &str = "/{slug}/api/report-checks";
/// The run.
pub const PREVIEWS_PATH: &str = "/{slug}/api/report-previews";
/// What both routes need (R45).
pub const CREATE_REPORTS: &str = "CREATE_REPORTS";

const CHECKS: &str = "report-checks";
const PREVIEWS: &str = "report-previews";
const REQUEST_TIMEOUT_SECONDS: &str = "api.request-timeout-seconds";
const MAX_LIVE_SECONDS: &str = "reports.max-live-seconds";
/// The span of one run (R49).
pub const RUN_SPAN: &str = "kn.report.run";

/// R49: no tenant, user or collection label.
struct Metrics {
    runs: Counter<u64>,
    duration: Histogram<f64>,
}

static METRICS: LazyLock<Metrics> = LazyLock::new(|| {
    let meter = opentelemetry::global::meter("kn-core");
    Metrics {
        runs: meter
            .u64_counter("kn.report.runs")
            .with_description("Report runs, by how each ended.")
            .build(),
        duration: meter
            .f64_histogram("kn.report.duration")
            .with_unit("s")
            .with_description("How long a report run took.")
            .build(),
    }
});

/// Adds the two routes for gate `G`; `runs` counts the runs of this process.
pub fn add<S, G>(routes: Routes<S>, runs: Arc<Runs>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    G: Gate,
    RecordsState<G>: FromRef<S>,
{
    routes.post_api(CHECKS_PATH, &Policy::NONE, checks::<G>).post_api(
        PREVIEWS_PATH,
        &Policy::NONE,
        move |state: State<RecordsState<G>>, id: RequestId, head: RequestHead, bytes: Bytes| {
            let runs = runs.clone();
            async move { previews(state, id, head, bytes, &runs).await }
        },
    )
}

/// `POST /{slug}/api/report-checks` (R19).
async fn checks<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, check(&state, &ctx, &head, &bytes)).await
}

/// `POST /{slug}/api/report-previews` (R24).
async fn previews<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
    runs: &Runs,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, preview(&state, &ctx, &head, &bytes, runs)).await
}

/// The work under `api.request-timeout-seconds`; the answer is never stored (R24).
async fn answered<G, F>(state: &RecordsState<G>, ctx: &Context, work: F) -> Response
where
    G: Gate,
    F: Future<Output = Result<Response, ApiError>>,
{
    let seconds = state.settings().platform().u64_or(REQUEST_TIMEOUT_SECONDS, 25);
    let mut response = match tokio::time::timeout(Duration::from_secs(seconds), work).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => ctx.error(error),
        Err(_) => ctx.error(ApiError::from(EngineError::Timeout)),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A verified member and the tenant's settings. A guest is `401`: a report has a reader.
async fn member<G: Gate>(state: &RecordsState<G>, head: &RequestHead) -> Result<(G::Identity, Uuid, View), ApiError> {
    let gate = state.gate();
    let identity = gate.identify(head).await?;
    let user = gate.subject(&identity).ok_or_else(ApiError::no_credential)?;
    let view = state
        .settings()
        .tenant(gate.scope(&identity).id())
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    Ok((identity, user, view))
}

/// The caller's snapshot, once they may write reports (R25, R45).
async fn session<'s, G: Gate>(
    state: &'s RecordsState<G>,
    identity: G::Identity,
    user: Uuid,
    view: View,
    resource: &str,
) -> Result<Session<'s, G>, ApiError> {
    let session = match begin(state, identity, user, view).await {
        Opened::Ready(session) => *session,
        Opened::Refused(error) => return Err(error),
    };
    if !state.gate().permission_result(&session.caller, CREATE_REPORTS)? {
        return Err(ApiError::forbidden("create", resource));
    }
    Ok(session)
}

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.to_owned()))
}

/// The attributes of a `kind` resource, of which `allowed` may stand; the definition apart.
fn attributes(bytes: &[u8], kind: &str, allowed: &[&str]) -> Result<(Value, Map<String, Value>), ApiError> {
    let mut data = body::resource_object(bytes, Target::Create(kind))?;
    let attributes = data.remove("attributes");
    if let Some(name) = data.keys().find(|name| *name != "type") {
        return Err(malformed(
            &format!("/data/{name}"),
            "This member is not part of the resource.",
        ));
    }
    let Some(Value::Object(mut attributes)) = attributes else {
        return Err(malformed("/data/attributes", "The resource needs attributes."));
    };
    let definition = attributes
        .remove("definition")
        .filter(Value::is_object)
        .ok_or_else(|| malformed("/data/attributes/definition", "A definition is an object."))?;
    if let Some(name) = attributes.keys().find(|name| !allowed.contains(&name.as_str())) {
        let name = name.replace('~', "~0").replace('/', "~1");
        return Err(malformed(
            &format!("/data/attributes/{name}"),
            "This member is not part of the resource.",
        ));
    }
    Ok((definition, attributes))
}

fn created(ctx: &Context, kind: &str, attributes: &Value) -> Response {
    let document = json!({"data": {"type": kind, "id": Uuid::now_v7().to_string(), "attributes": attributes}});
    ctx.document(StatusCode::CREATED, &document)
}

async fn check<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let mut session = session(state, identity, user, view, CHECKS).await?;
    let (definition, _) = attributes(bytes, CHECKS, &[])?;
    let zone = own_zone(&mut session).await?;
    let (checked, _) = facts::check(&mut session, &definition, zone).await?;
    let problems: Vec<Value> = checked.problems.iter().map(Problem::json).collect();
    let answer = json!({"valid": checked.valid(), "problems": problems, "datasets": checked.datasets});
    Ok(created(ctx, CHECKS, &answer))
}

/// The caller's own zone, else `UTC` (R24).
async fn own_zone<G: Gate>(session: &mut Session<'_, G>) -> Result<(String, TimeZone), ApiError> {
    let own = session.own("timezone").await?;
    Ok(own
        .and_then(|name| zone_of(&name).map(|zone| (name, zone)))
        .unwrap_or_else(|| ("UTC".to_owned(), TimeZone::UTC)))
}

fn zone_of(name: &str) -> Option<TimeZone> {
    if name == "UTC" {
        return Some(TimeZone::UTC);
    }
    TimeZone::get(name).ok()
}

/// What a preview's body asks for beside the definition.
struct Asked {
    parameters: Map<String, Value>,
    zone: Option<(String, TimeZone)>,
    datasets: Option<Vec<String>>,
}

impl Asked {
    fn read(mut attributes: Map<String, Value>) -> Result<Asked, ApiError> {
        let parameters = match attributes.remove("parameters") {
            None => Map::new(),
            Some(Value::Object(parameters)) => parameters,
            Some(_) => {
                return Err(malformed(
                    "/data/attributes/parameters",
                    "The parameters are an object, by key.",
                ));
            }
        };
        let zone = match attributes.remove("timeZone") {
            None => None,
            Some(name) => {
                let zone = name.as_str().and_then(|name| Some((name.to_owned(), zone_of(name)?)));
                Some(zone.ok_or_else(|| malformed("/data/attributes/timeZone", "This is not a known time zone."))?)
            }
        };
        let datasets = match attributes.remove("datasets") {
            None => None,
            Some(keys) => {
                let keys: Option<Vec<String>> = keys
                    .as_array()
                    .filter(|keys| !keys.is_empty())
                    .and_then(|keys| keys.iter().map(|key| key.as_str().map(str::to_owned)).collect());
                Some(keys.ok_or_else(|| {
                    malformed(
                        "/data/attributes/datasets",
                        "The datasets are a list of at least one key.",
                    )
                })?)
            }
        };
        Ok(Asked {
            parameters,
            zone,
            datasets,
        })
    }
}

/// `422 REPORT_INVALID`: one error object per error of the check (R24).
fn invalid(checked: &Checked) -> ApiError {
    let errors = checked
        .problems
        .iter()
        .filter(|problem| problem.severity == Severity::Error)
        .map(|problem| {
            let mut meta = Map::from_iter([("problem".to_owned(), json!(problem.code))]);
            if let Some(hint) = &problem.hint {
                meta.insert("hint".to_owned(), json!(hint));
            }
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "REPORT_INVALID",
                problem.detail.clone(),
            )
            .with_source(Source::Pointer(format!(
                "/data/attributes/definition{}",
                problem.pointer
            )))
            .with_meta(meta)
        })
        .collect();
    ApiError::all(errors).unwrap_or_else(|| ApiError::internal(&"a definition that is not sound names no error"))
}

fn parameters(problems: Vec<ParameterProblem>) -> ApiError {
    let errors = problems
        .into_iter()
        .map(|problem| {
            let (code, key, detail) = match problem {
                ParameterProblem::Required(key) => {
                    ("REPORT_PARAMETER_REQUIRED", key, "This report needs a value here.")
                }
                ParameterProblem::Invalid(key) => ("INVALID_PAYLOAD", key, "This value does not fit the parameter."),
                ParameterProblem::Unknown(key) => ("INVALID_PAYLOAD", key, "The report has no such parameter."),
            };
            let key = key.replace('~', "~0").replace('/', "~1");
            ApiError::new(StatusCode::BAD_REQUEST, code, detail)
                .with_source(Source::Pointer(format!("/data/attributes/parameters/{key}")))
        })
        .collect();
    ApiError::all(errors).unwrap_or_else(|| ApiError::internal(&"parameters refused for no reason"))
}

async fn preview<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
    runs: &Runs,
) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let tenant = state.gate().scope(&identity).id();
    let span = tracing::info_span!(RUN_SPAN);
    kn_telemetry::tenant::record(&span, tenant.as_uuid());
    let started = Instant::now();
    let work = async {
        // Before the transaction: a run that waits holds no connection. Dropped with the request,
        // so a cancelled one frees its place (R41).
        let _place = runs.enter(tenant, user, &concurrency::Limits::of(&view)).await?;
        let seconds = view.u64_or(MAX_LIVE_SECONDS, 20);
        let ends = tokio::time::Instant::now() + Duration::from_secs(seconds);
        let mut session = session(state, identity, user, view, PREVIEWS).await?;
        let (definition, rest) = attributes(bytes, PREVIEWS, &["parameters", "timeZone", "datasets"])?;
        let asked = Asked::read(rest)?;
        let zone = match asked.zone {
            Some(zone) => zone,
            None => own_zone(&mut session).await?,
        };
        let (checked, facts) = facts::check(&mut session, &definition, zone).await?;
        let Some(sound) = &checked.sound else {
            return Err(invalid(&checked));
        };
        // R40: from here each statement ends when the run does.
        session
            .tx
            .bound_statements(Some(ends))
            .await
            .map_err(|error| ApiError::busy(&error.to_string()))?;
        core_reporting::run(
            sound,
            &asked.parameters,
            asked.datasets.as_deref(),
            &facts,
            &mut session,
        )
        .await
        .map_err(|error| match error {
            RunError::Parameters(problems) => parameters(problems),
            RunError::UnknownDataset(place) => malformed(
                &format!("/data/attributes/datasets/{place}"),
                "The report has no dataset with this key.",
            ),
            RunError::Failed(error) => error,
        })
    };
    let ran = tracing::Instrument::instrument(work, span).await;
    let outcome = match &ran {
        Ok(ran) if ran.timed_out => "timed_out",
        Ok(_) => "ok",
        Err(error) if error.status() == StatusCode::TOO_MANY_REQUESTS => "busy",
        Err(error) if error.status().is_client_error() => "refused",
        Err(_) => "error",
    };
    let labels = [KeyValue::new("outcome", outcome)];
    METRICS.runs.add(1, &labels);
    METRICS.duration.record(started.elapsed().as_secs_f64(), &labels);
    Ok(created(ctx, PREVIEWS, &ran?.result))
}
