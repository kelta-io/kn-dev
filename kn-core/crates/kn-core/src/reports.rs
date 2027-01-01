//! The report routes (kn-dev spec p11/01; kn-protocol `openapi/core/reports.yaml`; `docs/query.md`
//! → Reports). **Security path.**
//!
//! - `POST /{slug}/api/report-checks`: is this definition sound, for this caller (R19–R23)? It
//!   reads metadata and no record.
//! - `POST /{slug}/api/report-previews`: checks it and runs it as this caller (R24–R41).
//!
//! Neither stores anything. Both need `CREATE_REPORTS`. The saved reports' routes are kn-dev spec
//! p11/02's: [`runs`] (a saved report run now or in the background, and a kept result), [`drills`]
//! (the records behind a figure), [`transfers`] (who owns one), [`grantees`] (whom one may be shared
//! with), [`registrations`] and [`usage`] (an administrator's lists). What a report is, what a caller may see of
//! it and how its table is made are `core_reporting`'s; the SQL is `core_query::report`'s. This
//! module is the host: the caller's one `REPEATABLE READ READ ONLY` transaction (R25), one
//! access-stage decision per collection, the metadata a check asks for ([`facts`]), the run's time
//! and the runs at once ([`concurrency`]).

pub(crate) mod ai;
pub(crate) mod background;
pub mod concurrency;
mod contents;
pub(crate) mod drafting;
mod drafts;
mod drills;
mod drivers;
pub(crate) mod extension;
mod facts;
mod files;
pub(crate) mod filing;
mod grantees;
mod home;
pub(crate) mod mailing;
pub(crate) mod packaged;
mod paper;
mod registrations;
pub mod report_tools;
pub(crate) mod retention;
mod reuse;
pub(crate) mod rules;
pub(crate) mod runs;
pub(crate) mod schedules;
mod sources;
mod summaries;
pub(crate) mod summarizing;
mod transfers;
mod usage;
mod versions;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::{FromRef, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::RecordsState;
use core_api::body::{self, Target};
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, Gate, context};
use core_query::EngineError;
use core_reporting::problem::{Problem, Severity};
use core_reporting::{Checked, Facts, ParameterProblem, RunError};
use core_settings::api::RequestHead;
use jiff::tz::TimeZone;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::metric_definitions::{Asks, Decides, Opened, Session, begin};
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
const CELL: &str = "The report has no figure here. Name a dataset of figures, and a row, a column and a value as its \
                    result has them.";
/// The workspace's own currency.
const DEFAULT_CURRENCY: &str = "formats.currency.default";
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

/// The records state of the saved reports' routes: their writes and their background runs need the
/// real gate.
pub(super) type Records = RecordsState<core_authz::RecordGate>;

/// Adds the routes of the saved reports (kn-dev spec p11/02 → Routes); `runs` as in [`add`].
pub fn add_saved<S>(routes: Routes<S>, runs: Arc<Runs>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
    crate::documents::Documents: FromRef<S>,
    crate::internal::InternalCalls: FromRef<S>,
{
    let routes = runs::add(routes, runs.clone());
    let routes = paper::add(routes, runs.clone());
    let routes = files::add(routes);
    let routes = schedules::add(routes);
    let routes = drills::add(routes, runs.clone());
    let routes = drivers::add(routes, runs);
    let routes = sources::add(routes);
    let routes = ai::add(routes);
    let routes = drafts::add(routes);
    let routes = summaries::add(routes);
    let routes = transfers::add(routes);
    let routes = versions::add(routes);
    let routes = grantees::add(routes);
    let routes = registrations::add(routes);
    usage::add(routes)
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

/// What a body without a definition says: its attributes, and the ids its relationships name.
struct Sent {
    attributes: Map<String, Value>,
    named: BTreeMap<&'static str, String>,
}

/// The body for `target`, of which the attributes `allowed` and the to-one relationships `related`
/// (`(name, type)`) may stand.
fn sent(
    bytes: &[u8],
    target: Target<'_>,
    allowed: &[&str],
    related: &[(&'static str, &str)],
) -> Result<Sent, ApiError> {
    let unknown = |parent: &str, name: &str| {
        let name = name.replace('~', "~0").replace('/', "~1");
        malformed(&format!("{parent}/{name}"), "This member is not part of the resource.")
    };
    let object = |value: Option<Value>, pointer: &str| match value {
        None => Ok(Map::new()),
        Some(Value::Object(object)) => Ok(object),
        Some(_) => Err(malformed(pointer, "This is an object.")),
    };
    let mut data = body::resource_object(bytes, target)?;
    let attributes = object(data.remove("attributes"), "/data/attributes")?;
    let relationships = object(data.remove("relationships"), "/data/relationships")?;
    if let Some(name) = data.keys().find(|name| !matches!(name.as_str(), "type" | "id")) {
        return Err(unknown("/data", name));
    }
    if let Some(name) = attributes.keys().find(|name| !allowed.contains(&name.as_str())) {
        return Err(unknown("/data/attributes", name));
    }
    let mut named = BTreeMap::new();
    for (name, relationship) in &relationships {
        let Some((known, kind)) = related.iter().find(|(known, _)| known == name) else {
            return Err(unknown("/data/relationships", name));
        };
        let id = relationship
            .pointer("/data/id")
            .and_then(Value::as_str)
            .filter(|_| relationship.pointer("/data/type").and_then(Value::as_str) == Some(*kind))
            .ok_or_else(|| {
                malformed(
                    &format!("/data/relationships/{name}/data"),
                    &format!("This names one resource of type {kind}."),
                )
            })?;
        named.insert(*known, id.to_owned());
    }
    Ok(Sent { attributes, named })
}

/// A saved report the caller cannot open reads like one that does not exist (kn-dev spec p11/02 R9).
fn no_report() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "There is no report with this id.")
}

fn internal(error: &sqlx::Error) -> ApiError {
    ApiError::internal(error)
}

/// A definition ready to run as the caller of `session`.
struct Ready<'s, G: Gate> {
    session: Session<'s, G>,
    checked: Checked,
    facts: Facts,
    definition: Value,
    /// SHA-256 of the definition, in lower-case hex.
    hash: String,
}

/// Which definition a request means.
enum Definition {
    /// A saved report, which the caller may open.
    Saved(Uuid),
    /// A report of the workspace by its name, which the caller may open (kn-dev spec p11/07 R15).
    Named(String),
    /// One in the request, which needs `CREATE_REPORTS` (R45).
    Given(Value),
}

/// The caller's snapshot with the definition they mean, checked as them (kn-dev spec p11/02 R26,
/// R30). A saved one needs nothing beyond opening it.
async fn ready<'s, G: Gate>(
    state: &'s RecordsState<G>,
    identity: G::Identity,
    user: Uuid,
    view: &View,
    definition: Definition,
    zone: Option<(String, TimeZone)>,
    resource: &str,
) -> Result<Ready<'s, G>, ApiError> {
    let mut session = match begin(state, identity, user, view.clone()).await {
        Opened::Ready(session) => *session,
        Opened::Refused(error) => return Err(error),
    };
    let holds = |permission: &str| state.gate().permission_result(&session.caller, permission);
    let may = holds(API_ACCESS)? && (!matches!(definition, Definition::Given(_)) || holds(CREATE_REPORTS)?);
    if !may {
        return Err(ApiError::forbidden("create", resource));
    }
    let definition = match definition {
        Definition::Given(definition) => definition,
        Definition::Saved(id) => saved(&mut session, id).await?,
        Definition::Named(name) => {
            let id = report_tools::workspace_report(&mut session.tx, &name).await;
            let id = id.map_err(|error| internal(&error))?.ok_or_else(no_report)?;
            saved(&mut session, id).await?
        }
    };
    let zone = match zone {
        Some(zone) => zone,
        None => own_zone(&mut session.asks()).await?,
    };
    let (checked, facts) = facts::check(&mut session.asks(), view, &definition, zone).await?;
    Ok(Ready {
        session,
        checked,
        facts,
        hash: core_calculations::hash::of(&definition),
        definition,
    })
}

/// The definition of the saved report `id`, for a caller who may open it.
async fn saved<G: Gate>(session: &mut Session<'_, G>, id: Uuid) -> Result<Value, ApiError> {
    let decision = session.asks().decided(rules::REPORTS).await?.ok_or_else(no_report)?;
    let opens = session
        .engine
        .readable(&mut session.tx, &decision.collection, &decision.scope, id)
        .await?;
    if !opens {
        return Err(no_report());
    }
    sqlx::query_scalar("SELECT definition FROM report WHERE tenant_id = $1 AND id = $2")
        .bind(session.tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(session.tx.conn())
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(no_report)
}

/// `422 REPORT_INVALID` for a saved report. Its reader may not see its definition, so this names
/// nothing of it (kn-dev spec p11/02 R25).
fn broken() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REPORT_INVALID",
        "This report no longer works. Whoever keeps it can open it to see why.",
    )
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
    let mut session = session(state, identity, user, view.clone(), CHECKS).await?;
    let (definition, asked) = attributes(bytes, CHECKS, &["forBuilder"])?;
    let for_builder = match asked.get("forBuilder") {
        None => false,
        Some(Value::Bool(asked)) => *asked,
        Some(_) => return Err(malformed("/data/attributes/forBuilder", "This is true or false.")),
    };
    let zone = own_zone(&mut session.asks()).await?;
    let (paged, checked, mut known) = facts::page(&mut session.asks(), &view, &definition, zone).await?;
    let mut answer = json!({"valid": checked.valid(), "datasets": checked.datasets});
    if for_builder {
        // Kn-dev spec p11/04 R12, R19, R21: what the builder shows beside the page.
        let currency = view.get_or(DEFAULT_CURRENCY, None::<String>);
        let builder = core_reporting::fixes::builder(&definition, &checked, currency.as_deref());
        answer["problems"] = Value::Array(builder.problems);
        answer["stops"] = Value::Array(builder.stops);
        answer["blocks"] = Value::Object(builder.blocks);
        answer["reading"] = Value::Array(facts::reading(&mut session.asks(), &definition, &mut known).await?);
    } else {
        answer["problems"] = checked.problems.iter().map(Problem::json).collect();
    }
    if checked.valid() {
        // A definition has no title of its own: the one who shows it gives one (kn-dev spec p11/03 R7).
        answer["page"] = paged.json("", None, &[]);
    }
    Ok(created(ctx, CHECKS, &answer))
}

/// The caller's own zone, else `UTC` (R24).
async fn own_zone<R: Decides>(asks: &mut Asks<'_, '_, R>) -> Result<(String, TimeZone), ApiError> {
    let own = asks.own("timezone").await?;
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

/// What a run or a drill refuses, as the caller reads it.
fn refused(error: RunError<ApiError>) -> ApiError {
    match error {
        RunError::Parameters(problems) => parameters(problems),
        RunError::UnknownDataset(place) => malformed(
            &format!("/data/attributes/datasets/{place}"),
            "The report has no dataset with this key.",
        ),
        RunError::Cell(member) => ApiError::new(StatusCode::BAD_REQUEST, "reportCell", CELL)
            .with_source(Source::Pointer(format!("/data/attributes/{member}"))),
        RunError::Failed(error) => error,
    }
}

/// `work` in a span, counted by how it ended (R49); it says whether its time ended first.
async fn measured<T, F>(tenant: kn_db::TenantId, work: F) -> Result<T, ApiError>
where
    F: Future<Output = Result<(T, bool), ApiError>>,
{
    let span = tracing::info_span!(RUN_SPAN);
    kn_telemetry::tenant::record(&span, tenant.as_uuid());
    let started = Instant::now();
    let done = tracing::Instrument::instrument(work, span).await;
    let outcome = match &done {
        Ok((_, true)) => "timed_out",
        Ok(_) => "ok",
        Err(error) if error.status() == StatusCode::TOO_MANY_REQUESTS => "busy",
        Err(error) if error.status().is_client_error() => "refused",
        Err(_) => "error",
    };
    let labels = [KeyValue::new("outcome", outcome)];
    METRICS.runs.add(1, &labels);
    METRICS.duration.record(started.elapsed().as_secs_f64(), &labels);
    done.map(|(done, _)| done)
}

/// When a live run ends (R40).
fn live_until(view: &View) -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(view.u64_or(MAX_LIVE_SECONDS, 20))
}

/// R40: from here each statement ends when the run does.
async fn bound<G: Gate>(session: &mut Session<'_, G>, ends: tokio::time::Instant) -> Result<(), ApiError> {
    session
        .tx
        .bound_statements(Some(ends))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))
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
    let result = measured(tenant, async {
        // Before the transaction: a run that waits holds no connection. Dropped with the request,
        // so a cancelled one frees its place (R41).
        let _place = runs.enter(tenant, user, &concurrency::Limits::of(&view)).await?;
        let ends = live_until(&view);
        let mut session = session(state, identity, user, view.clone(), PREVIEWS).await?;
        let (definition, rest) = attributes(bytes, PREVIEWS, &["parameters", "timeZone", "datasets"])?;
        let asked = Asked::read(rest)?;
        let zone = match asked.zone {
            Some(zone) => zone,
            None => own_zone(&mut session.asks()).await?,
        };
        let (checked, facts) = facts::check(&mut session.asks(), &view, &definition, zone).await?;
        let Some(sound) = &checked.sound else {
            return Err(invalid(&checked));
        };
        bound(&mut session, ends).await?;
        let ran = core_reporting::run(
            sound,
            &asked.parameters,
            asked.datasets.as_deref(),
            &facts,
            &mut session,
        )
        .await
        .map_err(refused)?;
        Ok((ran.result, ran.timed_out))
    })
    .await?;
    Ok(created(ctx, PREVIEWS, &result))
}
