//! The metric read routes (kn-dev spec p8/09 R7–R15, R21; kn-protocol `openapi/core/metrics.yaml`):
//!
//! - `GET /{slug}/api/metric-definitions`: the active metrics the caller may query (R7, R8),
//!   `filter[q]`, paged, sorted by `displayName`.
//! - `GET /{slug}/api/metric-definitions/{name}`: one, or `404 METRIC_NOT_FOUND`.
//! - `GET /{slug}/api/metric-definitions/{name}/results`: one metric over a range (R9–R14).
//! - `GET /{slug}/api/metric-definitions/{name}/drivers`: what moved it (R15).
//!
//! Every request runs in one `REPEATABLE READ READ ONLY` `TenantTx` (R12): the `metrics` rows are
//! read in it (no cache, so rule 3 has no registry to broadcast), the metric's collection gets one
//! access-stage decision, each referenced collection of a label its own, and every read is an
//! `_aggregate` prepared by [`core_api::aggregate_read`] and run by `Engine::aggregate`. The
//! query logic is `core_query::metrics`; this module is its transaction and its documents.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::error::{ApiError, Context};
use core_api::extension::Reader;
use core_api::records::{CallerReader, Gate, context, query_params};
use core_api::{ReadDecision, RecordsState, aggregate_read};
use core_metadata::store::{self, Tx};
use core_metadata::ui_messages::{self, Row, UI_MESSAGES};
use core_model::Collection;
use core_model::picklists::{OptionValue, Picklist};
use core_model::search::labelable_storage;
use core_query::aggregate::{self, WEEK_START};
use core_query::metrics::{
    self, Aggregated, Clock, DRIVERS_PARAMETERS, DRIVERS_TOP, EMPTY_KEY, FALSE_KEY, Limits, MAX_DRIVER_DIMENSIONS,
    Metric, RESULTS_PARAMETERS, Read, Reads, Refusal, TRUE_KEY,
};
use core_query::{Engine, EngineError, Page, PageLimits, ReadScope};
use core_settings::api::RequestHead;
use futures::future::BoxFuture;
use kn_db::{DbError, TenantTx};
use kn_jsonapi::{LinkBuilder, Policy, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The metric catalog.
pub const LIST_PATH: &str = "/{slug}/api/metric-definitions";
/// One metric.
pub const ONE_PATH: &str = "/{slug}/api/metric-definitions/{name}";
/// One metric's results (R9).
pub const RESULTS_PATH: &str = "/{slug}/api/metric-definitions/{name}/results";
/// One metric's drivers (R15).
pub const DRIVERS_PATH: &str = "/{slug}/api/metric-definitions/{name}/drivers";

/// The list: `filter[q]` and pages (R7).
pub const LIST: Policy = Policy::new().filter().page();
/// One metric: no parameter.
pub const ONE: Policy = Policy::NONE;
/// The results: R9's parameters and `filter[<dimension>]`.
pub const RESULTS: Policy = Policy::new().filter().params(&RESULTS_PARAMETERS);
/// The drivers: R15's parameters and `filter[<dimension>]`.
pub const DRIVERS: Policy = Policy::new().filter().params(&DRIVERS_PARAMETERS);

/// The `metrics` system collection (R1).
pub const METRICS: &str = "metrics";
/// The collection holding global picklists.
const GLOBAL_PICKLISTS: &str = "global-picklists";
/// The resource type of the catalog.
const DEFINITIONS: &str = "metric-definitions";

const REQUEST_TIMEOUT_SECONDS: &str = "api.request-timeout-seconds";
const PAGE_SIZE_DEFAULT: &str = "query.page-size.default";
const PAGE_SIZE_MAX_HTTP: &str = "query.page-size.max-http";
/// R7: `page[size]` at most 200 whatever the tenant's list maximum.
const MAX_PAGE_SIZE: u64 = 200;
/// The longest label text a reference's display value is cut to.
const LABEL_MAX: usize = 255;

/// The definition reads: the answer depends on the caller, never on the clock (R7).
const DEFINITION_CACHE: &str = "private, no-cache";
/// The query reads: the answer depends on the clock and the caller (R9, R15).
const QUERY_CACHE: &str = "private, no-store";

/// Adds the four routes for gate `G`.
pub fn add<S, G>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    G: Gate,
    RecordsState<G>: FromRef<S>,
{
    routes
        .get_api(LIST_PATH, &LIST, list::<G>)
        .get_api(ONE_PATH, &ONE, one::<G>)
        .get_api(RESULTS_PATH, &RESULTS, results::<G>)
        .get_api(DRIVERS_PATH, &DRIVERS, drivers::<G>)
}

fn db_error(error: DbError) -> ApiError {
    match error {
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout => {
            ApiError::busy(&error.to_string())
        }
        other => ApiError::internal(&other),
    }
}

fn not_found(name: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "METRIC_NOT_FOUND",
        format!("Metric not found: {name}"),
    )
}

/// A request's error: the record API's, which a metric refusal becomes (the orphan rule keeps
/// `From<Refusal>` off `ApiError` itself).
#[derive(Debug)]
pub struct Failure(pub ApiError);

impl From<ApiError> for Failure {
    fn from(error: ApiError) -> Self {
        Self(error)
    }
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        Self(error.into())
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self(match refusal {
            Refusal::NotFound(name) => not_found(&name),
            Refusal::Invalid { parameter, detail } => {
                let error = ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail);
                match parameter {
                    Some(parameter) => error.with_source(Source::Parameter(parameter)),
                    None => error,
                }
            }
            Refusal::TooLarge { limit, parameter } => EngineError::AggregateTooLarge { limit, parameter }.into(),
        })
    }
}

/// The work under `api.request-timeout-seconds`, then `Cache-Control: cache`.
async fn timed<F>(view: Option<&View>, ctx: &Context, cache: &'static str, work: F) -> Response
where
    F: std::future::Future<Output = Result<Response, ApiError>>,
{
    let seconds = view.map_or(25, |v| v.u64_or(REQUEST_TIMEOUT_SECONDS, 25));
    let mut response = match tokio::time::timeout(Duration::from_secs(seconds), work).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => ctx.error(error),
        Err(_) => ctx.error(ApiError::from(EngineError::Timeout)),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

/// One request's transaction and caller: [`Reads`] over it. The report routes run on it too
/// (kn-dev spec p11/01 R25), so a label is read one way.
pub(crate) struct Session<'s, G: Gate> {
    pub(crate) gate: &'s G,
    pub(crate) engine: &'s Engine,
    pub(crate) view: View,
    identity: G::Identity,
    pub(crate) user: Uuid,
    pub(crate) tx: TenantTx<'s>,
    pub(crate) caller: G::Caller,
    memo: Memo,
}

/// What the routes ask of a request before its work.
pub(crate) enum Opened<'s, G: Gate> {
    Ready(Box<Session<'s, G>>),
    Refused(ApiError),
}

/// The caller, then the tenant's view, then the request's read transaction and the caller in
/// it (as search's `run_search`). A request with no user is `401`: a guest has no metric read.
pub(crate) async fn open<'s, G: Gate>(state: &'s RecordsState<G>, head: &RequestHead) -> Opened<'s, G> {
    let gate = state.gate();
    let identity = match gate.identify(head).await {
        Ok(identity) => identity,
        Err(error) => return Opened::Refused(error),
    };
    let Some(user) = gate.subject(&identity) else {
        return Opened::Refused(ApiError::no_credential());
    };
    let scope = gate.scope(&identity);
    let view = match state.settings().tenant(scope.id()).await {
        Ok(view) => view,
        Err(error) => return Opened::Refused(ApiError::busy(&error.to_string())),
    };
    begin(state, identity, user, view).await
}

/// The request's read transaction, and the caller in it. Kn-dev spec p9/05 R1, R10, R11: it binds
/// the caller's node; each collection's decision carries its reach, and a target the binding does
/// not read keeps no label.
pub(crate) async fn begin<G: Gate>(
    state: &RecordsState<G>,
    identity: G::Identity,
    user: Uuid,
    view: View,
) -> Opened<'_, G> {
    let gate = state.gate();
    let scope = gate.scope(&identity);
    let mut tx = match state.db().begin_tenant_read(&scope, gate.binding(&identity)).await {
        Ok(tx) => tx,
        Err(error) => return Opened::Refused(db_error(error)),
    };
    let caller = match gate.caller(&identity, &mut tx).await {
        Ok(caller) => caller,
        Err(error) => return Opened::Refused(error),
    };
    Opened::Ready(Box::new(Session {
        gate,
        engine: state.engine(),
        view,
        identity,
        user,
        tx,
        caller,
        memo: Memo::default(),
    }))
}

impl<'s, G: Gate> Session<'s, G> {
    /// The metadata reads, as this caller.
    pub(crate) fn asks(&mut self) -> Asks<'_, 's, CallerReader<'_, G>> {
        Asks {
            reader: CallerReader::new(self.gate, self.engine, &self.caller),
            engine: self.engine,
            user: self.user,
            tx: &mut self.tx,
            memo: &mut self.memo,
        }
    }

    /// The `metrics` rows, every one or the one named.
    async fn metrics(&mut self, name: Option<&str>) -> Result<Vec<Metric>, ApiError> {
        self.asks().metrics(name).await
    }

    /// The access-stage decision for `collection`; `None` when the caller may not read it.
    async fn decision(&mut self, collection: &str) -> Result<Option<ReadDecision>, ApiError> {
        self.asks().decision(collection).await
    }

    async fn texts(&mut self, keys: &[String]) -> Result<BTreeMap<String, String>, ApiError> {
        self.asks().texts(keys).await
    }

    fn clock(&self) -> Clock {
        Clock {
            now: jiff::Timestamp::now(),
            week_start: i8::try_from(self.view.u64_or(WEEK_START, 1)).unwrap_or(1),
        }
    }

    fn limits(&self) -> Limits {
        let size = |key: &str, default: u64| usize::try_from(self.view.u64_or(key, default)).unwrap_or(usize::MAX);
        Limits {
            max_groups: self.view.u64_or(aggregate::MAX_GROUPS, 1000),
            avg_scale: u32::try_from(self.view.u64_or(aggregate::AVG_SCALE, 6)).unwrap_or(6),
            max_driver_dimensions: size(MAX_DRIVER_DIMENSIONS, 5),
            drivers_top: size(DRIVERS_TOP, 5),
        }
    }
}

/// The metadata a metric or a report asks for, as one reader (kn-dev spec p11/01 R20): a request's
/// own transaction, or the one a record's read or write runs in (kn-dev spec p11/02 R11, R25).
pub(crate) struct Asks<'a, 'db, R> {
    pub(crate) reader: R,
    pub(crate) engine: &'a Engine,
    pub(crate) user: Uuid,
    pub(crate) tx: &'a mut TenantTx<'db>,
    pub(crate) memo: &'a mut Memo,
}

/// The access stage's decisions, as [`Asks`] needs them.
pub(crate) trait Decides: Send + Sync {
    /// `None` when the reader may not read `collection`.
    fn decide<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReadDecision>, ApiError>>;
}

impl<G: Gate> Decides for CallerReader<'_, G> {
    fn decide<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReadDecision>, ApiError>> {
        self.decision(tx, collection)
    }
}

impl Decides for &dyn Reader {
    fn decide<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReadDecision>, ApiError>> {
        self.decision(tx, collection)
    }
}

/// What [`Asks`] read once.
#[derive(Debug, Default)]
pub(crate) struct Memo {
    /// The caller's own row.
    profile: Option<Map<String, Value>>,
    /// The decisions of [`Asks::decided`].
    decisions: BTreeMap<String, Option<Arc<ReadDecision>>>,
}

impl<R: Decides> Asks<'_, '_, R> {
    fn system(&self, name: &str) -> Result<Collection, ApiError> {
        self.engine
            .pipeline()
            .registry()
            .get(name)
            .cloned()
            .ok_or_else(|| ApiError::internal(&format!("the system collection {name} is not registered")))
    }

    /// The `metrics` rows, every one or the one named.
    pub(crate) async fn metrics(&mut self, name: Option<&str>) -> Result<Vec<Metric>, ApiError> {
        let collection = self.system(METRICS)?;
        let rows = match name {
            Some(name) => store::find_by(&mut Tx::Tenant(&mut *self.tx), &collection, "name", &json!(name)).await?,
            None => store::list(&mut Tx::Tenant(&mut *self.tx), &collection).await?,
        };
        Ok(rows.iter().filter_map(Metric::from_record).collect())
    }

    /// The access-stage decision for `collection`; `None` when the caller may not read it.
    async fn decision(&mut self, collection: &str) -> Result<Option<ReadDecision>, ApiError> {
        self.reader.decide(self.tx, collection).await
    }

    /// [`Self::decision`], asked once per collection and request.
    pub(crate) async fn decided(&mut self, collection: &str) -> Result<Option<Arc<ReadDecision>>, ApiError> {
        if let Some(decision) = self.memo.decisions.get(collection) {
            return Ok(decision.clone());
        }
        let decision = self.decision(collection).await?.map(Arc::new);
        self.memo.decisions.insert(collection.to_owned(), decision.clone());
        Ok(decision)
    }

    /// A text of the caller's own `users` row (`locale`, `timezone`).
    pub(crate) async fn own(&mut self, field: &str) -> Result<Option<String>, ApiError> {
        if self.memo.profile.is_none() {
            let users = self.system(core_model::kernel::USERS)?;
            let row = store::find(&mut Tx::Tenant(&mut *self.tx), &users, self.user, false).await?;
            self.memo.profile = Some(row.unwrap_or_default());
        }
        let text = self.memo.profile.as_ref().and_then(|row| row.get(field)?.as_str());
        Ok(text.map(str::to_owned))
    }

    /// The caller's locale chain: `users.locale`, its language, `en` (R14).
    async fn chain(&mut self) -> Result<Vec<String>, ApiError> {
        Ok(ui_messages::locale_chain(self.own("locale").await?.as_deref()))
    }

    pub(crate) async fn texts(&mut self, keys: &[String]) -> Result<BTreeMap<String, String>, ApiError> {
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let chain = self.chain().await?;
        let collection = self.system(UI_MESSAGES)?;
        let mut rows = Vec::new();
        for key in keys {
            for record in store::find_by(&mut Tx::Tenant(&mut *self.tx), &collection, "key", &json!(key)).await? {
                // Kn-dev spec p9/08 R11: a metric's labels are the base catalog's (messageSet null).
                if record.get("messageSet").is_some_and(|set| !set.is_null()) {
                    continue;
                }
                let text = |name: &str| record.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
                rows.push(Row {
                    key: text("key"),
                    locale: text("locale"),
                    area: text("area"),
                    text: record.get("text").cloned().unwrap_or(Value::Null),
                    set: false,
                });
            }
        }
        let catalog = ui_messages::catalog(rows, &chain, false);
        Ok(catalog
            .messages
            .iter()
            .filter_map(|(key, text)| Some((key.clone(), ui_messages::label_text(text)?.to_owned())))
            .collect())
    }

    /// The options of a picklist field: its own, or its global picklist's.
    async fn options(&mut self, picklist: &Value) -> Result<Vec<OptionValue>, ApiError> {
        let Ok(picklist) = serde_json::from_value::<Picklist>(picklist.clone()) else {
            return Ok(Vec::new());
        };
        if let Some(values) = picklist.values {
            return Ok(values);
        }
        let Some(global) = picklist.global else {
            return Ok(Vec::new());
        };
        let collection = self.system(GLOBAL_PICKLISTS)?;
        let rows = store::find_by(&mut Tx::Tenant(&mut *self.tx), &collection, "name", &json!(global)).await?;
        Ok(rows
            .first()
            .and_then(|row| row.get("values"))
            .and_then(|values| serde_json::from_value::<Vec<OptionValue>>(values.clone()).ok())
            .unwrap_or_default())
    }

    /// The display values of `ids` in `target`, under its own decision; an id the caller cannot
    /// read, or whose display field is hidden, keeps no label (R14).
    pub(crate) async fn display_values(
        &mut self,
        target: &str,
        ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, String>, ApiError> {
        let Some(decision) = self.decided(target).await? else {
            return Ok(BTreeMap::new());
        };
        let column = display_column(&decision.collection, &decision.scope);
        let Some(column) = column else {
            return Ok(BTreeMap::new());
        };
        let read = self
            .engine
            .labels(self.tx, &decision.collection, &decision.scope, ids, Some(&column))
            .await?;
        Ok(read
            .into_iter()
            .filter_map(|(id, json)| {
                let value = serde_json::from_str::<Value>(&json?).ok()?;
                Some((id, label_text(&value)?))
            })
            .collect())
    }

    /// The labels of `keys` as values of `field`, in the caller's language (R14).
    pub(crate) async fn key_labels(
        &mut self,
        decision: &ReadDecision,
        field: &str,
        keys: &[Value],
    ) -> Result<Vec<String>, ApiError> {
        let mut wanted: Vec<String> = Vec::new();
        for key in keys {
            match key {
                Value::Null => wanted.push(EMPTY_KEY.to_owned()),
                Value::Bool(true) => wanted.push(TRUE_KEY.to_owned()),
                Value::Bool(false) => wanted.push(FALSE_KEY.to_owned()),
                _ => {}
            }
        }
        wanted.sort();
        wanted.dedup();
        let texts = self.texts(&wanted).await?;
        let message = |key: &str| texts.get(key).cloned().unwrap_or_else(|| key.to_owned());
        let spec = decision
            .collection
            .field(field)
            .map(|f| (f.spec.picklist.clone(), f.target().map(str::to_owned)));
        let reference_id = |text: &str| {
            let (_, target) = spec.as_ref()?;
            decision
                .collection
                .prefixes
                .stored_or_bare(target.as_deref()?, text)
                .ok()
        };
        let mut options = Vec::new();
        let mut displays = BTreeMap::new();
        match &spec {
            Some((Some(picklist), _)) => options = self.options(picklist).await?,
            Some((None, Some(target))) => {
                let ids: Vec<Uuid> = keys.iter().filter_map(|key| reference_id(key.as_str()?)).collect();
                if !ids.is_empty() {
                    displays = self.display_values(target, &ids).await?;
                }
            }
            _ => {}
        }
        Ok(keys
            .iter()
            .map(|key| match key {
                Value::Null => message(EMPTY_KEY),
                Value::Bool(true) => message(TRUE_KEY),
                Value::Bool(false) => message(FALSE_KEY),
                Value::String(text) => {
                    if let Some(option) = options.iter().find(|o| o.value == *text) {
                        return option.label.clone().unwrap_or_else(|| option.value.clone());
                    }
                    reference_id(text)
                        .and_then(|id| displays.get(&id).cloned())
                        .unwrap_or_else(|| text.clone())
                }
                other => other.to_string(),
            })
            .collect())
    }
}

/// The display field's column of `collection` when `scope` lets the caller see it.
fn display_column(collection: &Collection, scope: &ReadScope) -> Option<String> {
    let name = collection.spec.display_field.as_deref()?;
    let field = collection.field(name)?;
    (labelable_storage(field) && scope.admits_field(name) && !scope.hides(collection, name))
        .then(|| field.column.clone())
}

/// A display value as label text: a string as is, any other scalar as its JSON text, cut to
/// [`LABEL_MAX`] characters; `None` for `null` or a blank text.
fn label_text(value: &Value) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let text: String = text.chars().take(LABEL_MAX).collect();
    (!text.trim().is_empty()).then_some(text)
}

impl<G: Gate> Reads for Session<'_, G> {
    type Decision = ReadDecision;
    type Error = Failure;

    fn decide<'a>(&'a mut self, collection: &'a str) -> BoxFuture<'a, Result<Option<ReadDecision>, Failure>> {
        Box::pin(async move { Ok(self.decision(collection).await?) })
    }

    fn subject<'d>(&self, decision: &'d ReadDecision) -> (&'d Collection, &'d ReadScope) {
        (&decision.collection, &decision.scope)
    }

    fn aggregate<'a>(
        &'a mut self,
        decision: &'a ReadDecision,
        read: &'a Read,
    ) -> BoxFuture<'a, Result<Aggregated, Failure>> {
        Box::pin(async move {
            let prepared = aggregate_read(
                self.gate,
                &self.identity,
                &self.view,
                &decision.collection,
                &decision.scope,
                &read.params,
                &read.narrowing,
            )?;
            let groups = self
                .engine
                .aggregate(
                    &mut self.tx,
                    &decision.collection,
                    &prepared.query,
                    &decision.scope,
                    prepared.max_groups,
                    prepared.avg_scale,
                )
                .await?;
            Ok(Aggregated {
                groups,
                unit: prepared.query.bucket.as_ref().map(|bucket| bucket.unit),
            })
        })
    }

    fn labels<'a>(
        &'a mut self,
        decision: &'a ReadDecision,
        field: &'a str,
        keys: &'a [Value],
    ) -> BoxFuture<'a, Result<Vec<String>, Failure>> {
        Box::pin(async move { Ok(self.asks().key_labels(decision, field, keys).await?) })
    }

    fn messages<'a>(&'a mut self, keys: &'a [String]) -> BoxFuture<'a, Result<BTreeMap<String, String>, Failure>> {
        Box::pin(async move { Ok(self.texts(keys).await?) })
    }
}

/// One `metric-definitions` resource.
fn definition(ctx: &Context, metric: &Metric, collection: &Collection, messages: &BTreeMap<String, String>) -> Value {
    json!({
        "type": DEFINITIONS,
        "id": metric.name,
        "attributes": metric.definition_attributes(collection, messages),
        "links": { "self": ctx.links.path(&[DEFINITIONS, metric.name.as_str()]) },
    })
}

/// `GET /{slug}/api/metric-definitions` (R7).
async fn list<G: Gate>(State(state): State<RecordsState<G>>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    match open(&state, &head).await {
        Opened::Refused(error) => timed(None, &ctx, DEFINITION_CACHE, async { Err(error) }).await,
        Opened::Ready(mut session) => {
            let view = session.view.clone();
            timed(Some(&view), &ctx, DEFINITION_CACHE, run_list(&mut session, &ctx, &head)).await
        }
    }
}

async fn run_list<G: Gate>(
    session: &mut Session<'_, G>,
    ctx: &Context,
    head: &RequestHead,
) -> Result<Response, ApiError> {
    let params = query_params(head);
    let mut q = String::new();
    let (mut number, mut size) = (None, None);
    for (key, value) in &params {
        match key.as_str() {
            "filter[q]" => q.clone_from(value),
            "page[number]" => number = Some(value.as_str()),
            "page[size]" => size = Some(value.as_str()),
            other => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_QUERY",
                    format!("{other} is not a parameter of this route"),
                )
                .with_source(Source::Parameter(other.to_owned())));
            }
        }
    }
    let limits = PageLimits {
        default_size: session.view.u64_or(PAGE_SIZE_DEFAULT, 20),
        max_size: session
            .view
            .u64_or(PAGE_SIZE_MAX_HTTP, MAX_PAGE_SIZE)
            .min(MAX_PAGE_SIZE),
    };
    let page = Page::parse(number, size, &limits);
    let mut metrics: Vec<Metric> = session
        .metrics(None)
        .await?
        .into_iter()
        .filter(|metric| metric.active && metric.matches(&q))
        .collect();
    metrics.sort_by(|a, b| a.display_name.cmp(&b.display_name).then_with(|| a.name.cmp(&b.name)));
    // One decision per collection (R7), kept for the request.
    let mut decisions: BTreeMap<String, Option<ReadDecision>> = BTreeMap::new();
    let mut visible = Vec::new();
    for metric in metrics {
        if !decisions.contains_key(&metric.collection) {
            let decision = session.decision(&metric.collection).await?;
            decisions.insert(metric.collection.clone(), decision);
        }
        if let Some(Some(decision)) = decisions.get(&metric.collection)
            && metric.visible(&decision.collection, &decision.scope)
        {
            visible.push(metric);
        }
    }
    let total = u64::try_from(visible.len()).unwrap_or(u64::MAX);
    let skip = usize::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(usize::MAX);
    let take = usize::try_from(page.size).unwrap_or(usize::MAX);
    let shown: Vec<Metric> = visible.into_iter().skip(skip).take(take).collect();
    let keys: Vec<String> = shown.iter().flat_map(Metric::message_keys).collect();
    let messages = session.texts(&keys).await?;
    let data: Vec<Value> = shown
        .iter()
        .filter_map(|metric| {
            let decision = decisions.get(&metric.collection)?.as_ref()?;
            Some(definition(ctx, metric, &decision.collection, &messages))
        })
        .collect();
    let path = ctx.links.path(&[DEFINITIONS]);
    let linked: Vec<(String, String)> = params.iter().filter(|(k, _)| k == "filter[q]").cloned().collect();
    let document = core_api::jsonapi::paged(&path, data, total, &page, &linked);
    Ok(ctx.document(StatusCode::OK, &document))
}

/// `GET /{slug}/api/metric-definitions/{name}` (R7).
async fn one<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, name)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    match open(&state, &head).await {
        Opened::Refused(error) => timed(None, &ctx, DEFINITION_CACHE, async { Err(error) }).await,
        Opened::Ready(mut session) => {
            let view = session.view.clone();
            timed(Some(&view), &ctx, DEFINITION_CACHE, run_one(&mut session, &ctx, &name)).await
        }
    }
}

async fn found<G: Gate>(session: &mut Session<'_, G>, name: &str) -> Result<Metric, ApiError> {
    session
        .metrics(Some(name))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(name))
}

async fn run_one<G: Gate>(session: &mut Session<'_, G>, ctx: &Context, name: &str) -> Result<Response, ApiError> {
    let metric = found(session, name).await?;
    let decision = metrics::decided(session, &metric)
        .await
        .map_err(|Failure(error)| error)?;
    let messages = session.texts(&metric.message_keys()).await?;
    let resource = definition(ctx, &metric, &decision.collection, &messages);
    let document = json!({ "data": resource, "links": { "self": ctx.links.path(&[DEFINITIONS, name]) } });
    Ok(ctx.document(StatusCode::OK, &document))
}

/// Which query a route runs.
#[derive(Clone, Copy)]
enum Query {
    Results,
    Drivers,
}

impl Query {
    fn segment(self) -> &'static str {
        match self {
            Self::Results => "results",
            Self::Drivers => "drivers",
        }
    }

    fn resource_type(self) -> &'static str {
        match self {
            Self::Results => "metric-results",
            Self::Drivers => "metric-drivers",
        }
    }
}

/// `GET /{slug}/api/metric-definitions/{name}/results` (R9–R14).
async fn results<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, name)): Path<(String, String)>,
) -> Response {
    query(state, request_id, head, name, Query::Results).await
}

/// `GET /{slug}/api/metric-definitions/{name}/drivers` (R15).
async fn drivers<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, name)): Path<(String, String)>,
) -> Response {
    query(state, request_id, head, name, Query::Drivers).await
}

async fn query<G: Gate>(
    state: RecordsState<G>,
    request_id: RequestId,
    head: RequestHead,
    name: String,
    kind: Query,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    match open(&state, &head).await {
        Opened::Refused(error) => timed(None, &ctx, QUERY_CACHE, async { Err(error) }).await,
        Opened::Ready(mut session) => {
            let view = session.view.clone();
            timed(
                Some(&view),
                &ctx,
                QUERY_CACHE,
                run_query(&mut session, &ctx, &head, &name, kind),
            )
            .await
        }
    }
}

async fn run_query<G: Gate>(
    session: &mut Session<'_, G>,
    ctx: &Context,
    head: &RequestHead,
    name: &str,
    kind: Query,
) -> Result<Response, ApiError> {
    let params = query_params(head);
    let metric = found(session, name).await?;
    let clock = session.clock();
    let limits = session.limits();
    let answer = match kind {
        Query::Results => metrics::results(session, &metric, &params, &clock, &limits).await,
        Query::Drivers => metrics::drivers(session, &metric, &params, &clock, &limits).await,
    };
    let (attributes, canonical) = answer.map_err(|Failure(error)| error)?;
    let path = ctx.links.path(&[DEFINITIONS, name, kind.segment()]);
    let self_link = LinkBuilder::with_query(&path, &canonical);
    let document = json!({
        "data": {
            "type": kind.resource_type(),
            "id": aggregate::id_of(&self_link),
            "attributes": Value::Object(attributes),
            "links": { "self": self_link },
        },
        "links": { "self": self_link },
    });
    Ok(ctx.document(StatusCode::OK, &document))
}
