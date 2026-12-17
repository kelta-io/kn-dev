//! The search routes (spec p2/32 §9.4, §9.7; kn-protocol `openapi/core/search.yaml`):
//!
//! - `GET /{slug}/api/_search`: one request over every active user collection, answering only
//!   hits the caller could read through the record API, each a record's own resource identity
//!   with a live label.
//! - `GET /{slug}/api/admin/search-indexes`, `POST /{slug}/api/admin/search-reindexes`,
//!   `GET /{slug}/api/admin/search-reindexes/{id}`: index status and durable reindex jobs, for
//!   holders of `CUSTOMIZE_APPLICATION`.
//!
//! Every request runs in one `TenantTx`. The query text never reaches a log or a span (C22): it
//! is bound as a parameter, and nothing here records it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::body::{self, Target};
use core_api::error::{ApiError, Context};
use core_api::read_decision_in;
use core_api::records::{Gate, context};
use core_model::search::labelable_storage;
use core_query::Engine;
use core_settings::api::RequestHead;
use core_storage::definition::{self, UserCollection};
use core_storage::search::indexable_fields;
use kn_db::{Db, DbError, TableTenancy, TenantTx};
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use sqlx::Row as _;
use url::form_urlencoded;
use uuid::Uuid;

use crate::backend::{Branch, SearchPlan};
use crate::indexer::{Indexer, parse_timestamp};
use crate::settings::{IndexSettings, QuerySettings};
use crate::tokenize;

/// `GET /api/_search`: `filter[text]` and `page[size]` only (§9.4 step 1).
pub const SEARCH: Policy = Policy::new().filter().page();
/// The admin routes: no parameter.
pub const NONE: Policy = Policy::NONE;

/// The permission of the admin routes.
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";

const REQUEST_TIMEOUT_SECONDS: &str = "api.request-timeout-seconds";

/// The search routes' state.
pub struct SearchState<G> {
    gate: Arc<G>,
    engine: Engine,
    db: Db,
    settings: Settings,
    indexer: Indexer,
}

impl<G> Clone for SearchState<G> {
    fn clone(&self) -> Self {
        Self {
            gate: self.gate.clone(),
            engine: self.engine.clone(),
            db: self.db.clone(),
            settings: self.settings.clone(),
            indexer: self.indexer.clone(),
        }
    }
}

impl<G> std::fmt::Debug for SearchState<G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchState").finish_non_exhaustive()
    }
}

impl<G: Gate> SearchState<G> {
    /// The state: the record gate, the query engine (for definitions and the label reads), the
    /// pool, settings and the indexer (its backend, catalog and metrics).
    pub fn new(gate: G, engine: Engine, db: Db, settings: Settings, indexer: Indexer) -> Self {
        Self {
            gate: Arc::new(gate),
            engine,
            db,
            settings,
            indexer,
        }
    }
}

/// Adds the search routes for gate `G`.
pub fn add<S, G>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    G: Gate,
    SearchState<G>: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/_search", &SEARCH, search::<G>)
        .get_api("/{slug}/api/admin/search-indexes", &NONE, indexes::<G>)
        .post_api("/{slug}/api/admin/search-reindexes", &NONE, start::<G>)
        .get_api("/{slug}/api/admin/search-reindexes/{id}", &NONE, job::<G>)
}

fn invalid(parameter: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// Every failure of the index or of the database is `503`, never an empty result (C13).
fn unavailable(error: impl std::fmt::Display) -> ApiError {
    tracing::warn!(%error, "search: the index could not answer");
    ApiError::busy("the search index is unavailable")
}

fn db_error(error: DbError) -> ApiError {
    match error {
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout => {
            ApiError::busy(&error.to_string())
        }
        other => ApiError::internal(&other),
    }
}

/// The decoded query parameters, in order, repeats kept.
fn params(head: &RequestHead) -> Vec<(String, String)> {
    head.uri
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

/// What `GET /api/_search` asks: the text and the page size, if given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// `filter[text]`, untrimmed.
    pub text: String,
    /// `page[size]`, as sent.
    pub size: Option<String>,
}

/// §9.4 step 1: `filter[text]` once, `page[size]` at most once, nothing else.
pub fn asked(params: &[(String, String)]) -> Result<Asked, ApiError> {
    let mut text = None;
    let mut size = None;
    for (name, value) in params {
        match name.as_str() {
            "filter[text]" if text.is_none() => text = Some(value.clone()),
            "filter[text]" => return Err(invalid(name, "filter[text] is given more than once")),
            "page[size]" if size.is_none() => size = Some(value.clone()),
            "page[number]" => return Err(invalid(name, "search answers the top page only")),
            _ => return Err(invalid(name, "search takes filter[text] and page[size] only")),
        }
    }
    let text = text.ok_or_else(|| invalid("filter[text]", "filter[text] is required"))?;
    Ok(Asked { text, size })
}

/// The page size: default, clamped to 1 – max; unparsable is the default (R4).
pub fn page_size(size: Option<&str>, settings: &QuerySettings) -> u64 {
    size.and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(settings.default_size)
        .clamp(1, settings.max_size)
}

/// A label's text: a string as is, any other scalar as JSON text, cut at `max` characters (R18).
/// `None` when it is null or empty.
pub fn label_text(value: &Value, max: usize) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let text: String = text.chars().take(max).collect();
    (!text.trim().is_empty()).then_some(text)
}

async fn timed<F>(settings: &Settings, ctx: &Context, work: F) -> Response
where
    F: std::future::Future<Output = Result<Response, ApiError>>,
{
    let seconds = settings.platform().u64_or(REQUEST_TIMEOUT_SECONDS, 25);
    let mut response = match tokio::time::timeout(Duration::from_secs(seconds), work).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => ctx.error(error),
        Err(_) => ctx.error(ApiError::from(core_query::EngineError::Timeout)),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /{slug}/api/_search`.
pub async fn search<G: Gate>(
    State(state): State<SearchState<G>>,
    request_id: RequestId,
    head: RequestHead,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    timed(&state.settings, &ctx, run_search(&state, &ctx, &head)).await
}

/// One collection the caller may read, with what search may consult of it.
struct Admitted {
    user: UserCollection,
    decision: core_api::ReadDecision,
}

async fn admitted<G: Gate>(
    state: &SearchState<G>,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
) -> Result<Vec<Admitted>, ApiError> {
    let mut out = Vec::new();
    for user in definition::load_all(tx).await.map_err(db_error)? {
        if !user.active {
            continue;
        }
        match read_decision_in(&*state.gate, &state.engine, tx, caller, &user.name).await {
            Ok(decision) => out.push(Admitted { user, decision }),
            // Denied drops the collection silently (§9.4 step 3); anything the caller cannot fix
            // by asking less (no credential, no authorization snapshot, a fault) fails the
            // request: dropping it would fabricate a narrower result.
            Err(error) if matches!(error.status(), StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(out)
}

async fn run_search<G: Gate>(state: &SearchState<G>, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    // The caller first: a request without a subject answers 401 whatever its parameters.
    let identity = state.gate.identify(head).await?;
    if state.gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let params = params(head);
    let asked = asked(&params)?;
    let scope = state.gate.scope(&identity);
    let view = state.settings.tenant(scope.id()).await.map_err(unavailable)?;
    let settings = QuerySettings::of(&view);
    let text = asked.text.trim();
    let length = text.chars().count();
    let size = page_size(asked.size.as_deref(), &settings);
    let empty = |ctx: &Context| {
        ctx.document(
            StatusCode::OK,
            &json!({ "data": [], "links": { "self": ctx.links.path(&["_search"]) } }),
        )
    };
    if length > settings.max_length {
        return Err(invalid("filter[text]", "filter[text] is too long"));
    }
    // R3: below the minimum, an empty answer and no database work.
    if length < settings.min_length {
        return Ok(empty(ctx));
    }
    let Some(query) = tokenize::query(text, settings.max_terms, settings.min_prefix) else {
        return Ok(empty(ctx));
    };
    let started = Instant::now();
    // Kn-dev spec p9/05 R1, R5: the caller's binding; each collection's scope carries its reach
    // (p9/03 R20), and the live tables' reach policies apply under the bound node.
    let mut tx = state
        .db
        .begin_tenant_read(&scope, state.gate.binding(&identity))
        .await
        .map_err(db_error)?;
    let caller = state.gate.caller(&identity, &mut tx).await?;
    let admitted = admitted(state, &mut tx, &caller).await?;
    let catalog = state.indexer.catalog();
    let branches: Vec<Branch> = admitted
        .iter()
        .map(|a| {
            let fields = indexable_fields(&a.user, &a.user.catalog(catalog))
                .into_iter()
                .filter(|(field, _)| a.decision.scope.admits_field(&field.name))
                .map(|(field, _)| field.id)
                .collect();
            Branch {
                collection: a.decision.collection.clone(),
                id: a.user.id,
                fields,
                scope: a.decision.scope.clone(),
            }
        })
        .collect();
    let plan = SearchPlan::new(branches, settings.text_config.clone(), query);
    if plan.is_empty() {
        tx.rollback().await.map_err(db_error)?;
        return Ok(empty(ctx));
    }
    let candidates = state
        .indexer
        .backend()
        .query(&mut tx, &plan, size.saturating_mul(settings.overfetch))
        .await
        .map_err(unavailable)?;
    // Step 6: labels, and the second check of every hit.
    let mut by_collection: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for candidate in &candidates {
        by_collection
            .entry(candidate.collection)
            .or_default()
            .push(candidate.record);
    }
    let mut labels: BTreeMap<(Uuid, Uuid), (Option<String>, Option<Value>)> = BTreeMap::new();
    let mut names: BTreeMap<Uuid, &Admitted> = BTreeMap::new();
    for (collection_id, ids) in &by_collection {
        let Some(a) = admitted.iter().find(|a| a.user.id == *collection_id) else {
            continue;
        };
        names.insert(*collection_id, a);
        let display = a.user.display_field.as_deref().and_then(|name| {
            let field = a.decision.collection.field(name)?;
            (labelable_storage(field) && a.decision.scope.admits_field(name)).then(|| (name, field.column.clone()))
        });
        let read = state
            .engine
            .labels(
                &mut tx,
                &a.decision.collection,
                &a.decision.scope,
                ids,
                display.as_ref().map(|(_, column)| column.as_str()),
            )
            .await
            .map_err(unavailable)?;
        for (id, json) in read {
            let value = json.and_then(|text| serde_json::from_str::<Value>(&text).ok());
            labels.insert(
                (*collection_id, id),
                (display.as_ref().map(|(name, _)| (*name).to_owned()), value),
            );
        }
    }
    tx.rollback().await.map_err(db_error)?;
    let max = usize::try_from(size).unwrap_or(usize::MAX);
    let data: Vec<Value> = candidates
        .iter()
        .filter_map(|candidate| {
            let (display, value) = labels.get(&(candidate.collection, candidate.record))?;
            let a = names.get(&candidate.collection)?;
            // Kn-dev spec p10/09 R19: a hit's id is the wire id of its collection.
            let id = a
                .decision
                .collection
                .prefixes
                .wire(a.decision.collection.name(), &candidate.record.to_string());
            let label = value
                .as_ref()
                .and_then(|v| label_text(v, settings.label_max))
                .unwrap_or_else(|| id.clone());
            let mut hit = Map::new();
            hit.insert("type".to_owned(), json!(a.user.name));
            hit.insert("id".to_owned(), json!(id));
            if let (Some(name), Some(value)) = (display, value) {
                hit.insert("attributes".to_owned(), json!({ name: value }));
            }
            hit.insert(
                "links".to_owned(),
                json!({ "self": ctx.links.path(&[a.user.name.as_str(), id.as_str()]) }),
            );
            hit.insert("meta".to_owned(), json!({ "label": label }));
            Some(Value::Object(hit))
        })
        .take(max)
        .collect();
    state
        .indexer
        .metrics()
        .query_seconds
        .record(started.elapsed().as_secs_f64(), &[]);
    Ok(ctx.document(
        StatusCode::OK,
        &json!({ "data": data, "links": { "self": ctx.links.path(&["_search"]) } }),
    ))
}

// --- admin ----------------------------------------------------------------------------------

/// The admin routes' preamble: the caller, `CUSTOMIZE_APPLICATION`, and the setup snapshot.
async fn admin<'db, G: Gate>(
    state: &'db SearchState<G>,
    head: &RequestHead,
    write: bool,
) -> Result<(TenantTx<'db>, Option<Uuid>), ApiError> {
    let identity = state.gate.identify(head).await?;
    let Some(subject) = state.gate.subject(&identity) else {
        return Err(ApiError::no_credential());
    };
    if !state.gate.at_root(&identity) {
        return Err(ApiError::org_node_not_enforced());
    }
    let scope = state.gate.scope(&identity);
    let mut tx = if write {
        state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-search:api"))
            .await
            .map_err(db_error)?
    } else {
        state
            .db
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-search:api"))
            .await
            .map_err(db_error)?
    };
    let caller = state.gate.caller(&identity, &mut tx).await?;
    if !state.gate.permission_result(&caller, CUSTOMIZE_APPLICATION)? {
        return Err(ApiError::forbidden(CUSTOMIZE_APPLICATION, "search indexes"));
    }
    let evidence = state.gate.authorization(&identity, &caller);
    state.engine.verify_setup_snapshot(&mut tx, evidence.as_deref()).await?;
    Ok((tx, Some(subject)))
}

const COVERAGE: &str = "SELECT collection_id, indexable, indexed, missing, stale, orphan, checked_at::text \
     FROM search_coverage WHERE tenant_id = $1";

const FAILED: &str = "SELECT collection_id, count(*) FROM search_retry WHERE tenant_id = $1 AND attempts >= $2 \
     GROUP BY collection_id";

const ACTIVE_JOBS: &str = "SELECT collection_id, id FROM search_reindex WHERE tenant_id = $1 \
     AND state IN ('PENDING', 'RUNNING') AND collection_id IS NOT NULL";

const JOB: &str = "SELECT j.id, c.name, j.state, j.indexed, j.error_class, j.created_at::text, j.updated_at::text, \
     j.finished_at::text FROM search_reindex j \
     LEFT JOIN collection c ON c.tenant_id = j.tenant_id AND c.id = j.collection_id \
     WHERE j.tenant_id = $1 AND j.id = $2";

fn timestamp(text: Option<String>) -> Value {
    text.and_then(|t| parse_timestamp(&t).ok())
        .map_or(Value::Null, |t| Value::String(t.to_string()))
}

fn tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant_predicate(TableTenancy::Tenant).value()
}

/// `GET /{slug}/api/admin/search-indexes`.
pub async fn indexes<G: Gate>(
    State(state): State<SearchState<G>>,
    request_id: RequestId,
    head: RequestHead,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    timed(&state.settings, &ctx, run_indexes(&state, &ctx, &head)).await
}

async fn run_indexes<G: Gate>(state: &SearchState<G>, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let (mut tx, _) = admin(state, head, false).await?;
    let limits = IndexSettings::of(&state.settings.platform());
    let tenant = tenant(&tx);
    let mut collections: Vec<UserCollection> = definition::load_all(&mut tx)
        .await
        .map_err(db_error)?
        .into_iter()
        .filter(|c| c.active)
        .collect();
    collections.sort_by(|a, b| a.name.cmp(&b.name));
    let mut coverage = BTreeMap::new();
    for row in sqlx::query(COVERAGE)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| db_error(e.into()))?
    {
        let id: Uuid = row.try_get(0).map_err(|e| db_error(e.into()))?;
        coverage.insert(id, row);
    }
    let failed: BTreeMap<Uuid, i64> = sqlx::query_as::<_, (Uuid, i64)>(FAILED)
        .bind(tenant)
        .bind(limits.retry_max_attempts)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| db_error(e.into()))?
        .into_iter()
        .collect();
    let jobs: BTreeMap<Uuid, Uuid> = sqlx::query_as::<_, (Uuid, Uuid)>(ACTIVE_JOBS)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| db_error(e.into()))?
        .into_iter()
        .collect();
    tx.rollback().await.map_err(db_error)?;
    let count = |row: Option<&sqlx::postgres::PgRow>, i: usize| -> i64 {
        row.and_then(|r| r.try_get::<Option<i64>, _>(i).ok().flatten())
            .unwrap_or(0)
    };
    let mut total = 0;
    let data: Vec<Value> = collections
        .iter()
        .map(|c| {
            let row = coverage.get(&c.id);
            let indexed = count(row, 2);
            total += indexed;
            let checked = row.and_then(|r| r.try_get::<Option<String>, _>(6).ok().flatten());
            let reindex = jobs.get(&c.id).map_or(
                Value::Null,
                |id| json!({ "type": "search-reindexes", "id": core_model::prefixes::register_wire("search-reindexes", id) }),
            );
            json!({
                "type": "search-indexes",
                "id": core_model::prefixes::register_wire("search-indexes", c.id),
                "attributes": {
                    "collection": c.name,
                    "indexableRecords": count(row, 1),
                    "indexedRecords": indexed,
                    "missingRecords": count(row, 3),
                    "staleRecords": count(row, 4),
                    "orphanRecords": count(row, 5),
                    "failedRecords": failed.get(&c.id).copied().unwrap_or(0),
                    "checkedAt": timestamp(checked),
                },
                "relationships": { "reindex": { "data": reindex } },
                "links": { "self": ctx.links.path(&["admin", "search-indexes"]) },
            })
        })
        .collect();
    Ok(ctx.document(
        StatusCode::OK,
        &json!({
            "data": data,
            "links": { "self": ctx.links.path(&["admin", "search-indexes"]) },
            "meta": { "totalIndexed": total },
        }),
    ))
}

async fn job_resource(tx: &mut TenantTx<'_>, ctx: &Context, id: Uuid) -> Result<Option<Value>, ApiError> {
    let tenant = tenant(tx);
    let row = sqlx::query(JOB)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| db_error(e.into()))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let get = |i: usize| row.try_get::<Option<String>, _>(i).ok().flatten();
    let indexed: i64 = row.try_get(3).map_err(|e| db_error(e.into()))?;
    let id = core_model::prefixes::register_wire("search-reindexes", id);
    Ok(Some(json!({
        "type": "search-reindexes",
        "id": id,
        "attributes": {
            "collection": get(1),
            "state": get(2),
            "indexed": indexed,
            "errorClass": get(4),
            "createdAt": timestamp(get(5)),
            "updatedAt": timestamp(get(6)),
            "finishedAt": timestamp(get(7)),
        },
        "links": { "self": ctx.links.path(&["admin", "search-reindexes", id.as_str()]) },
    })))
}

/// `POST /{slug}/api/admin/search-reindexes`.
pub async fn start<G: Gate>(
    State(state): State<SearchState<G>>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    timed(&state.settings, &ctx, run_start(&state, &ctx, &head, &bytes)).await
}

fn malformed(pointer: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "Malformed search-reindexes document",
    )
    .with_source(Source::Pointer(pointer.to_owned()))
}

/// The `POST` body's collection: `None` for every user collection.
pub fn requested_collection(bytes: &[u8]) -> Result<Option<String>, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let data = body::resource_object_value(document, Target::Create("search-reindexes"))?;
    if data.contains_key("relationships") {
        return Err(malformed("/data/relationships"));
    }
    let Some(attributes) = data.get("attributes") else {
        return Ok(None);
    };
    let attributes = attributes.as_object().ok_or_else(|| malformed("/data/attributes"))?;
    if attributes.keys().any(|key| key != "collection") {
        return Err(malformed("/data/attributes"));
    }
    match attributes.get("collection") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if !name.is_empty() => Ok(Some(name.clone())),
        Some(_) => Err(malformed("/data/attributes/collection")),
    }
}

async fn run_start<G: Gate>(
    state: &SearchState<G>,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let (mut tx, subject) = admin(state, head, true).await?;
    let collection = match requested_collection(bytes)? {
        None => None,
        Some(name) => {
            let found = definition::load_by_name(&mut tx, &name, false)
                .await
                .map_err(db_error)?;
            let Some(found) = found.filter(|c| c.active) else {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "VALIDATION_FAILED",
                    "No active user collection has that name",
                )
                .with_source(Source::Pointer("/data/attributes/collection".to_owned())));
            };
            Some(found.id)
        }
    };
    let id = core_storage::search::enqueue(&mut tx, collection, subject)
        .await
        .map_err(db_error)?;
    let resource = job_resource(&mut tx, ctx, id)
        .await?
        .ok_or_else(|| ApiError::internal(&"the job just enqueued is missing"))?;
    tx.commit().await.map_err(db_error)?;
    let location = ctx
        .links
        .path(&["api", "admin", "search-reindexes", id.to_string().as_str()]);
    let mut response = ctx.document(StatusCode::ACCEPTED, &json!({ "data": resource }));
    if let Ok(value) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::CONTENT_LOCATION, value);
    }
    Ok(response)
}

/// `GET /{slug}/api/admin/search-reindexes/{id}`.
pub async fn job<G: Gate>(
    State(state): State<SearchState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    timed(&state.settings, &ctx, run_job(&state, &ctx, &head, &id)).await
}

fn no_job() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "No reindex job has that id")
}

async fn run_job<G: Gate>(
    state: &SearchState<G>,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
) -> Result<Response, ApiError> {
    let (mut tx, _) = admin(state, head, false).await?;
    let id = kn_wire_id::Prefix::parse("sri")
        .and_then(|prefix| kn_wire_id::decode_as(prefix, id).ok())
        .ok_or_else(no_job)?;
    let resource = job_resource(&mut tx, ctx, id).await?.ok_or_else(no_job)?;
    tx.rollback().await.map_err(db_error)?;
    Ok(ctx.document(StatusCode::OK, &json!({ "data": resource })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
    }

    #[test]
    fn only_the_text_filter_and_page_size_are_taken() {
        assert_eq!(
            asked(&pairs(&[("filter[text]", "acme"), ("page[size]", "5")])).unwrap(),
            Asked {
                text: "acme".to_owned(),
                size: Some("5".to_owned())
            }
        );
        for refused in [
            pairs(&[("filter[text]", "a"), ("filter[text]", "b")]),
            pairs(&[("filter[text]", "a"), ("page[number]", "2")]),
            pairs(&[("filter[text]", "a"), ("filter[name]", "b")]),
            pairs(&[("q", "a")]),
            pairs(&[("filter[text]", "a"), ("limit", "5")]),
            pairs(&[("page[size]", "5")]),
        ] {
            let error = asked(&refused).unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST);
            assert_eq!(error.code(), "INVALID_QUERY");
        }
    }

    #[test]
    fn page_size_defaults_and_clamps() {
        let settings = QuerySettings {
            text_config: "english".to_owned(),
            min_length: 3,
            min_prefix: 3,
            default_size: 20,
            max_size: 100,
            label_max: 500,
            overfetch: 2,
            max_length: 256,
            max_terms: 16,
        };
        assert_eq!(page_size(None, &settings), 20);
        assert_eq!(page_size(Some("x"), &settings), 20);
        assert_eq!(page_size(Some("0"), &settings), 1);
        assert_eq!(page_size(Some("500"), &settings), 100);
        assert_eq!(page_size(Some("7"), &settings), 7);
    }

    #[test]
    fn a_reindex_body_names_one_collection_or_none() {
        let body = |v: Value| serde_json::to_vec(&v).unwrap();
        assert_eq!(
            requested_collection(&body(json!({"data": {"type": "search-reindexes"}}))).unwrap(),
            None
        );
        assert_eq!(
            requested_collection(&body(
                json!({"data": {"type": "search-reindexes", "attributes": {"collection": "tickets"}}})
            ))
            .unwrap(),
            Some("tickets".to_owned())
        );
        assert!(
            requested_collection(&body(
                json!({"data": {"type": "search-reindexes", "attributes": {"other": 1}}})
            ))
            .is_err()
        );
        assert!(requested_collection(&body(json!({"data": {"type": "fields"}}))).is_err());
    }
}
