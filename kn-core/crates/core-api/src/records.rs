//! The record routes (spec p1/08 → Request contract), generic over the [`Gate`] that verifies
//! the caller and runs the access stage. For every request, in order:
//!
//! 1. the request id (`kn-service`'s layer; C4);
//! 2. the identity and the URL's tenant ([`Gate::identify`]: `401`, `404 TENANT_NOT_FOUND`);
//! 3. the route (the router: `404`, `405`);
//! 4. the transaction (a read snapshot for reads, C30) and the caller read in it
//!    ([`Gate::caller`]: `401` for a missing or inactive user);
//! 5. the collection (`404`; C21: a name the registry does not know is read from the database);
//! 6. read-only on a write (`403 READ_ONLY_COLLECTION`);
//! 7. the access stage ([`Gate::access`]: `401`, `403`);
//! 8. the body or the query (`400`; the type and id checks of a write, `409`/`403`: spec p2/40
//!    rule 6). `406`, `415` and an unadmitted query parameter were answered before step 2 by
//!    kn-jsonapi's negotiation layer (spec p2/40 D3);
//! 10. the engine (lock, `If-Match`, the pipeline's stages), then the definition check (C21);
//! 11. the answer, after the commit.
//!
//! A definition that changed under the request (C21) starts again at step 4 in a new
//! transaction with the same request id, reading the definition from the database (`FOR SHARE`
//! on a write); a second change answers `503 DATABASE_BUSY`. The whole request runs under
//! `api.request-timeout-seconds`: past it, it answers `503 QUERY_TIMEOUT` and nothing commits.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_events::ConfigDispatcher;
use core_metadata::{Actor, Request};
use core_model::Collection;
use core_query::grammar;
use core_query::{
    DeleteOptions, DiffTarget, Engine, EngineError, Fresh, Page, PageLimits, QueryError, ReadScope, Resolved,
};
use core_settings::api::RequestHead;
use futures::future::BoxFuture;
use kn_db::{Db, DbError, TenantScope, TenantTx};
use kn_jsonapi::{Document, LinkBuilder};
use kn_service::RequestId;
use kn_service::assertion::Credential;
use kn_settings::{Settings, View};
use opentelemetry::metrics::Counter;
use serde_json::{Value, json};
use url::form_urlencoded;
use uuid::Uuid;

use crate::body::Target;
use crate::error::{ApiError, Context};
use crate::{body, etag, jsonapi};

/// `query.page-size.default`.
pub const PAGE_SIZE_DEFAULT: &str = "query.page-size.default";
/// `query.page-size.max-http`.
pub const PAGE_SIZE_MAX_HTTP: &str = "query.page-size.max-http";
/// `query.filter.in-max-values` (C18).
pub const IN_MAX_VALUES: &str = "query.filter.in-max-values";
/// `query.cascade.max-records` (C22).
pub const CASCADE_MAX_RECORDS: &str = "query.cascade.max-records";
/// `api.request-timeout-seconds` (finding 20).
pub const REQUEST_TIMEOUT_SECONDS: &str = "api.request-timeout-seconds";
/// `api.retry-after-seconds` (finding 16).
pub const RETRY_AFTER_SECONDS: &str = "api.retry-after-seconds";

/// What a record request does to its collection, for the access stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// A list or a `GET`.
    Read,
    /// A `POST`.
    Create,
    /// A `PATCH`.
    Update,
    /// A `DELETE`.
    Delete,
}

impl Operation {
    /// The action word of the permission hook's detail (`Insufficient permissions for <action>
    /// on <collection>`, today's gateway text).
    pub fn action(self) -> &'static str {
        match self {
            Operation::Read => "read",
            Operation::Create => "create",
            Operation::Update => "edit",
            Operation::Delete => "delete",
        }
    }

    fn is_write(self) -> bool {
        self != Operation::Read
    }
}

/// Steps 2, 4 and 7 of the request contract: who calls, and whether they may. core-authz
/// implements it (a security path, rule 10); this crate only calls it, in order.
pub trait Gate: Send + Sync + 'static {
    /// A verified identity and its tenant (step 2).
    type Identity: Send + Sync + 'static;
    /// The caller, read in the request's transaction (step 4).
    type Caller: Send + Sync + 'static;

    /// Step 2: verifies the request's identity and resolves the URL's tenant.
    fn identify<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Self::Identity, ApiError>>;

    /// The tenant the request's transaction binds.
    fn scope(&self, identity: &Self::Identity) -> TenantScope;

    /// Step 4: the caller, read in `tx`.
    fn caller<'a>(
        &'a self,
        identity: &'a Self::Identity,
        tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<Self::Caller, ApiError>>;

    /// Step 7: the access stage for `operation` on `collection`, reading in `tx`: allow (with
    /// the records a read may see: [`ReadScope::All`], or [`ReadScope::Rows`] when an access
    /// hook narrowed it), or refuse. A write's scope is ignored.
    fn access<'a>(
        &'a self,
        caller: &'a Self::Caller,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        operation: Operation,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>>;

    /// Whether the caller holds the system permission `permission` (the realtime socket's
    /// `API_ACCESS` re-check, spec p2/02 → Scope changes).
    fn holds(&self, caller: &Self::Caller, permission: &str) -> bool;

    /// The verified identity's user; `None` for an anonymous caller.
    fn subject(&self, identity: &Self::Identity) -> Option<Uuid>;

    /// The credential behind a `ws` handshake (the assertion's `cexp` and `cjti`, spec p2/02
    /// E10); `None` on every other request.
    fn credential(&self, identity: &Self::Identity) -> Option<Credential>;

    /// The actor the caller's writes stamp; `None` for a caller who may not write at all (an
    /// anonymous caller an access hook admitted for a read), which answers `401`.
    fn actor(&self, caller: &Self::Caller) -> Option<Actor>;
}

/// Counts of record-request attempts and stale-definition retries (C21).
#[derive(Clone, Debug)]
struct Metrics {
    attempts: Counter<u64>,
    retries: Counter<u64>,
}

/// The record routes' state.
pub struct RecordsState<G> {
    gate: Arc<G>,
    engine: Engine,
    db: Db,
    settings: Settings,
    dispatcher: ConfigDispatcher,
    metrics: Metrics,
}

impl<G> Clone for RecordsState<G> {
    fn clone(&self) -> Self {
        Self {
            gate: self.gate.clone(),
            engine: self.engine.clone(),
            db: self.db.clone(),
            settings: self.settings.clone(),
            dispatcher: self.dispatcher.clone(),
            metrics: self.metrics.clone(),
        }
    }
}

impl<G> std::fmt::Debug for RecordsState<G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordsState").finish_non_exhaustive()
    }
}

impl<G: Gate> RecordsState<G> {
    /// The state: `gate` admits callers, `engine` runs the requests in `db`'s transactions,
    /// `settings` holds the limits, `dispatcher` echoes a committed write's `ConfigChanged`.
    pub fn new(gate: G, engine: Engine, db: Db, settings: Settings, dispatcher: ConfigDispatcher) -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            gate: Arc::new(gate),
            engine,
            db,
            settings,
            dispatcher,
            metrics: Metrics {
                attempts: meter
                    .u64_counter("kn.records.attempts")
                    .with_description("Record request attempts, retries included (spec p1/08 C21).")
                    .build(),
                retries: meter
                    .u64_counter("kn.records.retries")
                    .with_description("Record requests retried on a changed definition (spec p1/08 C21).")
                    .build(),
            },
        }
    }

    /// The engine.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }
}

/// The tenant slug of a `/{slug}/api/…` path.
fn slug_of(path: &str) -> &str {
    path.trim_start_matches('/').split('/').next().unwrap_or("")
}

/// The path as core received it, without the tenant prefix or query string.
pub fn path_without_tenant(path: &str) -> String {
    let rest = path.trim_start_matches('/');
    match rest.split_once('/') {
        Some((_, tail)) if tail == "api" || tail.starts_with("api/") => format!("/{tail}"),
        _ => path.to_owned(),
    }
}

/// The context of a request's answers.
pub fn context(request_id: RequestId, head: &RequestHead, settings: &Settings) -> Context {
    Context {
        request_id,
        path: path_without_tenant(head.uri.path()),
        links: LinkBuilder::new(slug_of(head.uri.path())),
        retry_after_secs: settings.platform().u64_or(RETRY_AFTER_SECONDS, 1),
    }
}

/// The query parameters, decoded, in order, repeats kept.
fn params(head: &RequestHead) -> Vec<(String, String)> {
    head.uri
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

/// What one record request asks.
enum Op {
    List,
    Get(String),
    Create(Bytes),
    Update(String, Bytes),
    Delete(String),
    /// `_history` (spec p1/03 → History contract).
    History(String),
    /// `_history/{version}`, the version as sent.
    Version(String, String),
    /// `_diff`.
    Diff(String),
    /// `_revert`.
    Revert(String, Bytes),
}

impl Op {
    /// The access stage's operation: the history reads are reads of the record, a revert is
    /// an update (spec p1/08 → Routing contract, finding 9).
    fn operation(&self) -> Operation {
        match self {
            Op::List | Op::Get(_) | Op::History(_) | Op::Version(..) | Op::Diff(_) => Operation::Read,
            Op::Create(_) => Operation::Create,
            Op::Update(..) | Op::Revert(..) => Operation::Update,
            Op::Delete(_) => Operation::Delete,
        }
    }
}

/// A `_diff` version parameter (`fromVersion`, `toVersion`; spec p2/40 A13): an integer from
/// 1, or `current` where `current` is allowed (`400 INVALID_QUERY` naming the parameter
/// otherwise).
fn diff_version(params: &[(String, String)], name: &str, current: bool) -> Result<DiffTarget, ApiError> {
    let value = params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.trim());
    match value {
        Some("current") if current => Ok(DiffTarget::Current),
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n >= 1 => Ok(DiffTarget::Version(n)),
            _ => Err(QueryError::new(name, diff_detail(name, current)).into()),
        },
        None => Err(QueryError::new(name, diff_detail(name, current)).into()),
    }
}

fn diff_detail(name: &str, current: bool) -> String {
    if current {
        format!("{name} is required: a version number from 1, or current")
    } else {
        format!("{name} is required: a version number from 1")
    }
}

/// Why an attempt did not answer.
enum Failure {
    /// The definition changed under the attempt (C21).
    Stale,
    /// The answer.
    Api(ApiError),
}

impl Failure {
    /// See [`ApiError::at_relationships`].
    fn at_relationships(self, relationships: &std::collections::BTreeSet<String>) -> Self {
        match self {
            Failure::Api(error) => Failure::Api(error.at_relationships(relationships)),
            stale @ Failure::Stale => stale,
        }
    }
}

impl From<ApiError> for Failure {
    fn from(error: ApiError) -> Self {
        Failure::Api(error)
    }
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::StaleDefinition(_) => Failure::Stale,
            other => Failure::Api(other.into()),
        }
    }
}

/// A stored value that breaks a member rule (D7) is a server fault: `500`, the cause logged.
fn document_error(error: kn_jsonapi::DocumentError) -> ApiError {
    ApiError::internal(&error)
}

fn db_error(error: DbError) -> ApiError {
    match error {
        DbError::StatementTimeout => ApiError::timeout(),
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout => {
            ApiError::busy(&error.to_string())
        }
        other => ApiError::internal(&other),
    }
}

/// One request, as every attempt sees it.
struct Call<'a, G: Gate> {
    state: &'a RecordsState<G>,
    ctx: &'a Context,
    head: &'a RequestHead,
    identity: &'a G::Identity,
    view: &'a View,
    name: &'a str,
    op: &'a Op,
}

/// What step 10 produced, before the commit.
enum Done {
    /// A read's answer.
    Read(Response),
    /// A write, its events not yet committed.
    Write(core_metadata::Written),
}

/// What steps 4 to 7 admitted.
struct Admitted<C> {
    caller: C,
    resolved: Resolved,
    scope: ReadScope,
}

/// Steps 4 to 7 in `tx`: the caller, then [`admit_collection`]. The list path runs it inside its
/// request; [`read_decisions`] runs the same steps for the realtime subscribe.
async fn admit<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    identity: &G::Identity,
    name: &str,
    fresh: Fresh,
    operation: Operation,
) -> Result<Admitted<G::Caller>, Failure> {
    // 4.
    let caller = gate.caller(identity, tx).await?;
    let (resolved, scope) = admit_collection(gate, engine, tx, &caller, name, fresh, operation).await?;
    Ok(Admitted {
        caller,
        resolved,
        scope,
    })
}

/// Steps 5 to 7 in `tx` for `caller`: the collection, read-only on a write, the access stage.
async fn admit_collection<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    name: &str,
    fresh: Fresh,
    operation: Operation,
) -> Result<(Resolved, ReadScope), Failure> {
    // 5.
    let resolved = engine.resolve(tx, name, fresh).await?;
    let collection = &resolved.collection;
    // 6.
    if operation.is_write() && collection.spec.read_only {
        return Err(ApiError::from(core_metadata::WriteError::ReadOnly(collection.name().to_owned())).into());
    }
    // 7.
    let scope = gate.access(caller, tx, collection, operation).await?;
    Ok((resolved, scope))
}

/// A read decision: the collection a list of it reads, and the records the caller may see.
#[derive(Clone, Debug)]
pub struct ReadDecision {
    /// The collection, resolved.
    pub collection: core_model::Collection,
    /// What the caller may read of it.
    pub scope: ReadScope,
}

/// The read decisions of one caller (see [`read_decisions`]).
#[derive(Debug)]
pub struct ReadDecisions {
    /// Whether the caller holds the permission asked about.
    pub holds: bool,
    /// One answer per collection asked, in order: the decision, or the list path's error
    /// (`404 NOT_FOUND`, `403 FORBIDDEN`, …).
    pub collections: Vec<Result<ReadDecision, ApiError>>,
}

/// **The list path's read decision** for each of `names`, the same steps a
/// `GET /{slug}/api/{name}` runs before its query (4: the caller; 5: the collection; 7: the
/// access stage), in one read snapshot, with the C21 retry of a changed definition in a second
/// one. The caller is read once: a missing or inactive user is the whole answer's `401`. The
/// realtime subscribe and its scope recompute run it for a socket's identity (spec p2/02 → The
/// subscribe decision): one function for both paths. `holds` answers whether the caller holds
/// `permission` (the socket's `API_ACCESS` re-check).
pub async fn read_decisions<G: Gate>(
    gate: &G,
    engine: &Engine,
    db: &Db,
    identity: &G::Identity,
    names: &[String],
    permission: &str,
) -> Result<ReadDecisions, ApiError> {
    let scope = gate.scope(identity);
    let mut answers: Vec<Option<Result<ReadDecision, ApiError>>> = names.iter().map(|_| None).collect();
    let mut holds = false;
    for fresh in [Fresh::Registry, Fresh::Database { lock: false }] {
        let mut tx = db.begin_tenant_read(&scope).await.map_err(db_error)?;
        let caller = gate.caller(identity, &mut tx).await?;
        holds = gate.holds(&caller, permission);
        for (name, answer) in names.iter().zip(answers.iter_mut()) {
            if answer.is_some() {
                continue;
            }
            let admitted = match admit_collection(gate, engine, &mut tx, &caller, name, fresh, Operation::Read).await {
                Ok((resolved, scope)) => engine
                    .check_definition(&mut tx, &resolved)
                    .await
                    .map(|()| (resolved, scope))
                    .map_err(Failure::from),
                Err(failure) => Err(failure),
            };
            *answer = match admitted {
                Ok((resolved, scope)) => Some(Ok(ReadDecision {
                    collection: resolved.collection,
                    scope,
                })),
                Err(Failure::Api(error)) => Some(Err(error)),
                // C21: retried once from the database, in the next snapshot.
                Err(Failure::Stale) if fresh == Fresh::Registry => None,
                Err(Failure::Stale) => Some(Err(ApiError::busy(&format!("the definition of {name} changed twice")))),
            };
        }
        tx.commit().await.map_err(db_error)?;
        if answers.iter().all(Option::is_some) {
            break;
        }
    }
    Ok(ReadDecisions {
        holds,
        collections: answers
            .into_iter()
            .map(|a| a.unwrap_or_else(|| Err(ApiError::busy("the definition changed twice"))))
            .collect(),
    })
}

/// One attempt, steps 4 to 11.
async fn attempt<G: Gate>(call: &Call<'_, G>, fresh: Fresh) -> Result<Response, Failure> {
    let Call {
        state,
        ctx,
        identity,
        op,
        ..
    } = *call;
    let scope = state.gate.scope(identity);
    let operation = op.operation();
    // 4.
    let mut tx = if operation.is_write() {
        state.db.begin_tenant(&scope).await
    } else {
        state.db.begin_tenant_read(&scope).await
    }
    .map_err(db_error)?;
    let Admitted {
        caller,
        resolved,
        scope,
    } = admit(
        &*state.gate,
        &state.engine,
        &mut tx,
        identity,
        call.name,
        fresh,
        operation,
    )
    .await?;
    let collection = &resolved.collection;
    let actor = state.gate.actor(&caller);
    // 8 to 10.
    let done = match perform(call, &mut tx, collection, actor.as_ref(), &scope).await {
        Ok(done) => done,
        Err(failure) => return Err(explain(state, &mut tx, &resolved, failure).await),
    };
    state.engine.check_definition(&mut tx, &resolved).await?;
    // 11.
    let written = match done {
        Done::Read(response) => {
            tx.commit().await.map_err(db_error)?;
            return Ok(response);
        }
        Done::Write(written) => written,
    };
    let receipts = state
        .engine
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, written.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    for receipt in &receipts {
        if let Err(error) = state.dispatcher.echo(receipt).await {
            // The NATS delivery of the same event applies it shortly.
            tracing::warn!(%error, "local echo of a record write failed");
        }
    }
    if let Op::Delete(_) = op {
        return Ok(ctx.no_content());
    }
    let data = jsonapi::record(collection, &written.record, None, &ctx.links).map_err(document_error)?;
    let tag = etag::header_of(&written.record);
    if let Op::Revert(id, bytes) = op {
        // Spec p2/40 A14: the request created a `metadata-reverts` resource; the reverted record
        // is included, its ETag in `meta.etag`. It has no read URL, so no `Location` (A23).
        let new_version = written.version.unwrap_or_default();
        let mut included = data;
        if let (Some(tag), Value::Object(map)) = (&tag, &mut included) {
            map.insert(
                "meta".into(),
                json!({ "etag": String::from_utf8_lossy(tag.as_bytes()) }),
            );
        }
        let revert = kn_jsonapi::Resource::new("metadata-reverts", format!("{id}:{new_version}"))
            .attribute("version", body::revert_version(bytes)?)
            .attribute("newVersion", new_version)
            .relationship(
                "record",
                kn_jsonapi::Relationship::to_one(Some(kn_jsonapi::Identifier::new(collection.name(), id.clone()))),
            )
            .self_link(ctx.links.path(&[collection.name(), id, "_revert"]))
            .build()
            .map_err(document_error)?;
        let document = Document::resource(revert).include([included]);
        return Ok(ctx.document(StatusCode::CREATED, &document.to_value()));
    }
    let created = matches!(op, Op::Create(_));
    let status = if created { StatusCode::CREATED } else { StatusCode::OK };
    let location = data
        .pointer("/links/self")
        .and_then(Value::as_str)
        .and_then(|l| HeaderValue::from_str(l).ok());
    let mut response = ctx.document(status, &json!({ "data": data }));
    if let Some(tag) = tag {
        response.headers_mut().insert(header::ETAG, tag);
    }
    if created && let Some(location) = location {
        // Spec p2/40 A11: `Location` is the new resource's `links.self`.
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Steps 8 to 10 in `tx`: the content type, the body or the query, and the operation.
async fn perform<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    actor: Option<&Actor>,
    scope: &ReadScope,
) -> Result<Done, Failure> {
    let Call {
        state,
        ctx,
        head,
        view,
        op,
        ..
    } = *call;
    let params = params(head);
    // A write needs an actor; a read does not.
    let request = || {
        actor
            .map(|actor| Request {
                actor,
                correlation_id: Some(ctx.request_id.as_str()),
            })
            .ok_or_else(ApiError::unauthorized)
    };
    let written = match op {
        Op::List => {
            // 9.
            let in_max = usize::try_from(view.u64_or(IN_MAX_VALUES, 200)).unwrap_or(usize::MAX);
            let mut query = grammar::parse(&params, collection, in_max).map_err(ApiError::from)?;
            // The read decision's scope narrows the list (spec p2/02).
            query.filters.extend(scope.conditions().iter().cloned());
            let limits = PageLimits {
                default_size: view.u64_or(PAGE_SIZE_DEFAULT, 20),
                max_size: view.u64_or(PAGE_SIZE_MAX_HTTP, 200),
            };
            let page = Page::parse(query.page_number.as_deref(), query.page_size.as_deref(), &limits);
            // 10.
            let listed = state.engine.list(tx, collection, &query, &page).await?;
            let document = jsonapi::list(
                collection,
                &listed.records,
                listed.total,
                &page,
                query.fields.as_ref(),
                &ctx.links,
                &params,
            )
            .map_err(document_error)?;
            return Ok(Done::Read(ctx.document(StatusCode::OK, &document)));
        }
        Op::Get(id) => {
            let fields = grammar::get_params(&params, collection).map_err(ApiError::from)?;
            let record = state.engine.get(tx, collection, id, scope).await?;
            let data = jsonapi::record(collection, &record, fields.as_ref(), &ctx.links).map_err(document_error)?;
            let mut response = ctx.document(StatusCode::OK, &json!({ "data": data }));
            if let Some(tag) = etag::header_of(&record) {
                response.headers_mut().insert(header::ETAG, tag);
            }
            return Ok(Done::Read(response));
        }
        Op::History(id) => {
            let versions = state.engine.history(tx, collection, id).await?;
            let data = versions
                .iter()
                .map(|v| jsonapi::version(collection, id, v, &ctx.links))
                .collect::<Result<Vec<_>, _>>()
                .map_err(document_error)?;
            return Ok(Done::Read(ctx.document(StatusCode::OK, &json!({ "data": data }))));
        }
        Op::Version(id, raw) => {
            let version = match raw.parse::<i64>() {
                Ok(n) if n >= 1 => state.engine.version(tx, collection, id, n).await?,
                _ => {
                    return Err(EngineError::VersionNotFound {
                        collection: collection.name().to_owned(),
                        id: id.clone(),
                        version: raw.clone(),
                    }
                    .into());
                }
            };
            let data = jsonapi::version(collection, id, &version, &ctx.links).map_err(document_error)?;
            return Ok(Done::Read(ctx.document(StatusCode::OK, &json!({ "data": data }))));
        }
        Op::Diff(id) => {
            let from = match diff_version(&params, "fromVersion", false)? {
                DiffTarget::Version(n) => n,
                DiffTarget::Current => unreachable!("fromVersion never takes current"),
            };
            let to = diff_version(&params, "toVersion", true)?;
            let changes = state.engine.diff(tx, collection, id, from, to).await?;
            let data = jsonapi::diff(collection, id, from, to, &changes, &ctx.links).map_err(document_error)?;
            return Ok(Done::Read(ctx.document(StatusCode::OK, &json!({ "data": data }))));
        }
        Op::Create(bytes) => {
            // 8.
            let sent = body::sent(bytes, Target::Create(collection.name()), collection)?;
            let relationships = body::reference_fields(collection);
            state
                .engine
                .create(tx, &request()?, collection, sent.attributes)
                .await
                .map_err(|e| Failure::from(e).at_relationships(&relationships))?
        }
        Op::Update(id, bytes) => {
            let sent = body::sent(bytes, Target::Update(collection.name(), id), collection)?;
            let relationships = body::reference_fields(collection);
            let if_match = etag::if_match(&head.headers);
            state
                .engine
                .update(tx, &request()?, collection, id, sent.attributes, if_match.as_deref())
                .await
                .map_err(|e| Failure::from(e).at_relationships(&relationships))?
        }
        Op::Revert(id, bytes) => {
            let version = body::revert_version(bytes)?;
            state.engine.revert(tx, &request()?, collection, id, version).await?
        }
        Op::Delete(id) => {
            let if_match = etag::if_match(&head.headers);
            let options = DeleteOptions {
                if_match: if_match.as_deref(),
                confirmed: params.iter().any(|(k, v)| k == "confirmDestructive" && v == "true"),
                cascade_max: view.u64_or(CASCADE_MAX_RECORDS, 10_000),
            };
            state.engine.delete(tx, &request()?, collection, id, options).await?
        }
    };
    Ok(Done::Write(written))
}

/// A `400` on a user collection may come from a definition the registry has not caught up
/// with, such as a field added a moment ago on another pod: the stored definition decides
/// before the `400` is answered (C21). Any other failure stands, and so does the `400` when
/// the definition cannot be read.
async fn explain<G: Gate>(
    state: &RecordsState<G>,
    tx: &mut TenantTx<'_>,
    resolved: &Resolved,
    failure: Failure,
) -> Failure {
    match failure {
        Failure::Api(error) if error.status() == StatusCode::BAD_REQUEST && resolved.definition.is_some() => {
            match state.engine.check_definition(tx, resolved).await {
                Err(EngineError::StaleDefinition(_)) => Failure::Stale,
                _ => Failure::Api(error),
            }
        }
        other => other,
    }
}

/// Steps 2 to 11, with the C21 retry.
async fn serve<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    name: &str,
    op: &Op,
) -> Result<Response, ApiError> {
    // 2.
    let identity = state.gate.identify(head).await?;
    let tenant = state.gate.scope(&identity).id();
    let view = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let call = Call {
        state,
        ctx,
        head,
        identity: &identity,
        view: &view,
        name,
        op,
    };
    let mut fresh = Fresh::Registry;
    loop {
        state.metrics.attempts.add(1, &[]);
        match attempt(&call, fresh).await {
            Ok(response) => return Ok(response),
            Err(Failure::Api(error)) => return Err(error),
            Err(Failure::Stale) if fresh == Fresh::Registry => {
                state.metrics.retries.add(1, &[]);
                fresh = Fresh::Database {
                    lock: op.operation().is_write(),
                };
            }
            Err(Failure::Stale) => return Err(ApiError::busy(&format!("the definition of {name} changed twice"))),
        }
    }
}

/// The whole request under `api.request-timeout-seconds` (finding 20).
async fn handle<G: Gate>(
    state: &RecordsState<G>,
    request_id: RequestId,
    head: RequestHead,
    name: &str,
    op: Op,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let seconds = state.settings.platform().u64_or(REQUEST_TIMEOUT_SECONDS, 25);
    let mut response =
        match tokio::time::timeout(Duration::from_secs(seconds), serve(state, &ctx, &head, name, &op)).await {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => ctx.error(error),
            Err(_) => ctx.error(ApiError::timeout()),
        };
    if let Ok(id) = HeaderValue::from_str(ctx.request_id.as_str()) {
        response.headers_mut().insert(kn_service::REQUEST_ID_HEADER, id);
    }
    response
}

/// `GET /{slug}/api/{collection}`.
pub async fn list<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::List).await
}

/// `POST /{slug}/api/{collection}`.
pub async fn create<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Create(bytes)).await
}

/// `GET /{slug}/api/{collection}/{id}`.
pub async fn get<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Get(id)).await
}

/// `PATCH /{slug}/api/{collection}/{id}`.
pub async fn update<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
    bytes: Bytes,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Update(id, bytes)).await
}

/// `DELETE /{slug}/api/{collection}/{id}`.
pub async fn delete<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Delete(id)).await
}

/// `GET /{slug}/api/{collection}/{id}/_history` (spec p1/03 → History contract).
pub async fn history<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::History(id)).await
}

/// `GET /{slug}/api/{collection}/{id}/_history/{version}`.
pub async fn version<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id, version)): Path<(String, String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Version(id, version)).await
}

/// `GET /{slug}/api/{collection}/{id}/_diff?fromVersion=…&toVersion=…`.
pub async fn diff<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Diff(id)).await
}

/// `POST /{slug}/api/{collection}/{id}/_revert`.
pub async fn revert<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
    bytes: Bytes,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Revert(id, bytes)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R31: `meta.path` is the path without the tenant prefix.
    #[test]
    fn meta_path_has_no_slug() {
        assert_eq!(path_without_tenant("/acme/api/gadgets/1"), "/api/gadgets/1");
        assert_eq!(path_without_tenant("/acme/api"), "/api");
        assert_eq!(path_without_tenant("/internal/x"), "/internal/x");
    }
}
