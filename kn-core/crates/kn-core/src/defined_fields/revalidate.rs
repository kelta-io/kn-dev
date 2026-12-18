//! `POST /{slug}/api/defined-value-revalidations` (kn-dev spec p10/11 R39, R40): moves the records
//! of one `DEFINED_VALUES` field to the set R11 resolves now. Publishing a set moves no record
//! (R14); this is how they move.
//!
//! Each leased job runs one bounded page. Every record commits at its own org node with a
//! receipt so a retry can finish the page without repeating committed work.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::error::ApiError;
use core_api::records::Operation;
use core_api::{Gate, RecordsState};
use core_authz::RecordGate;
use core_metadata::defined;
use core_metadata::hooks::{EffectHook, HookContext};
use core_metadata::pipeline::Request;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, WriteError};
use core_query::Fresh;
use core_settings::api::RequestHead;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, NewJob, NodeContext, Outcome};
use kn_outbox::PendingReceipt;
use kn_service::RequestId;
use sea_query::{Alias, Expr, ExprTrait as _, LockType, Order, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder as _;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{Postgres, QueryBuilder, Row as _};
use uuid::Uuid;

/// The resource type of a run's answer.
pub(crate) const REVALIDATIONS: &str = "defined-value-revalidations";
/// The most failures an answer lists.
const FAILURES: usize = 50;

fn invalid(pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_BODY", detail.to_owned())
        .with_meta(Map::from_iter([("pointer".to_owned(), json!(pointer))]))
}

/// What a run asks, from the request body.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Ask {
    collection: String,
    field: String,
    dry_run: bool,
    after: Option<String>,
    selector: BTreeMap<String, String>,
}

fn parse(bytes: &[u8]) -> Result<Ask, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| invalid("", "the body is not JSON"))?;
    let attributes = document
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("/data/attributes", "attributes are required"))?;
    let text = |name: &str| {
        attributes
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| invalid(&format!("/data/attributes/{name}"), "a string is required"))
    };
    let after = match attributes.get("after") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("/data/attributes/after", "a record id is required"))?,
        ),
    };
    let selector = attributes.get("selector").map_or_else(
        || Ok(BTreeMap::new()),
        |value| {
            serde_json::from_value(value.clone()).map_err(|_| {
                invalid(
                    "/data/attributes/selector",
                    "selector must be an object of string values",
                )
            })
        },
    )?;
    let dry_run = match attributes.get("dryRun") {
        None => true,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid("/data/attributes/dryRun", "a boolean is required"))?,
    };
    Ok(Ask {
        collection: text("collection")?,
        field: text("field")?,
        dry_run,
        after,
        selector,
    })
}

pub(crate) const KIND: &str = "core.defined-values.revalidate";
const POLICY: JobPolicy = JobPolicy {
    max_attempts: 6,
    backoff: Duration::from_secs(1),
    timeout: Duration::from_secs(120),
};

type Records = RecordsState<RecordGate>;

fn wire_run(id: Uuid) -> String {
    core_model::prefixes::register_wire(REVALIDATIONS, id)
}

fn document(id: Uuid, ask: &Ask, state: &str, error: Option<&str>, progress: Value) -> Value {
    json!({
        "data": {"type": REVALIDATIONS, "id": wire_run(id), "attributes": {
            "collection": ask.collection, "field": ask.field, "dryRun": ask.dry_run,
            "status": state, "errorCode": error,
        }},
        "meta": progress,
    })
}

async fn schedule(tx: &mut TenantTx<'_>, owner: Uuid, ask: &Ask) -> Result<Uuid, ApiError> {
    let id = Uuid::now_v7();
    let assignment = match tx.assignment() {
        Some(assignment) => Some(assignment),
        None => core_org_tree::hop::assignment_at(tx, owner)
            .await
            .map_err(|error| ApiError::internal(&error))?,
    };
    let bound = NodeContext::bound(tx, assignment, Some(owner), &core_org_tree::hop::HopCheck)
        .await
        .map_err(|_| ApiError::forbidden("create", REVALIDATIONS))?;
    sqlx::query("INSERT INTO defined_value_revalidation_job (id, tenant_id, org_node_id, owner_id, request) VALUES ($1,$2,$3,$4,$5)")
        .bind(id)
        .bind(tx.tenant().as_uuid())
        .bind(tx.node())
        .bind(owner)
        .bind(sqlx::types::Json(ask))
        .execute(tx.conn())
        .await.map_err(|error| ApiError::internal(&error))?;
    let job = core_jobs::engine::queue()
        .enqueue(tx, &bound, NewJob::new(KIND, json!({"run": id})).with_policy(POLICY))
        .await
        .map_err(|error| ApiError::internal(&error))?;
    sqlx::query("UPDATE defined_value_revalidation_job SET page_job_id = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(job)
        .execute(tx.conn())
        .await
        .map_err(|error| ApiError::internal(&error))?;
    Ok(id)
}

pub(crate) async fn create(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    body: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.settings());
    let answer = async {
        let gate = state.gate();
        let identity = gate.identify(&head).await?;
        gate.subject(&identity).ok_or_else(ApiError::no_credential)?;
        let ask = parse(&body)?;
        gate.ready(&identity).await?;
        let mut tx = state
            .db()
            .begin_tenant(&gate.scope(&identity), gate.binding(&identity))
            .await
            .map_err(|error| ApiError::internal(&error))?;
        gate.lock_caller(&identity, &mut tx).await?;
        let caller = gate.caller(&identity, &mut tx).await?;
        let (_, _, admissions) = admit(&state, &mut tx, &caller, &ask).await?;
        let Some(actor) = gate.actor(&caller) else {
            return Err(ApiError::forbidden("create", REVALIDATIONS));
        };
        let user_id = job_owner(&actor).ok_or_else(|| ApiError::forbidden("create", REVALIDATIONS))?;
        let id = schedule(&mut tx, user_id, &ask).await?;
        gate.fence(&mut tx, admissions.stamp()).await?;
        tx.commit().await.map_err(|error| ApiError::internal(&error))?;
        core_jobs::engine::queue().wake();
        Ok::<_, ApiError>((id, document(id, &ask, "QUEUED", None, json!({}))))
    }
    .await;
    match answer {
        Ok((id, body)) => {
            let mut response = ctx.document(StatusCode::ACCEPTED, &body);
            if let Ok(location) =
                axum::http::HeaderValue::from_str(&format!("/{slug}/api/{REVALIDATIONS}/{}", wire_run(id)))
            {
                response.headers_mut().insert(axum::http::header::LOCATION, location);
            }
            response
        }
        Err(error) => ctx.error(error),
    }
}

pub(crate) async fn show(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.settings());
    let answer = async {
        let not_found = || ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "No such revalidation");
        let id = core_model::prefixes::register().stored(REVALIDATIONS, &id).map_err(|_| not_found())?;
        let gate = state.gate();
        let identity = gate.identify(&head).await?;
        let mut tx = state.db().begin_tenant_read(&gate.scope(&identity), gate.binding(&identity)).await.map_err(|error| ApiError::internal(&error))?;
        let caller = gate.caller(&identity, &mut tx).await?;
        let Some(Actor::User { user_id, .. }) = gate.actor(&caller) else {
            return Err(ApiError::no_credential());
        };
        let (ask, progress, status, error): (sqlx::types::Json<Ask>, Value, String, Option<String>) =
            sqlx::query_as("SELECT request, progress, state, error FROM defined_value_revalidation_job WHERE tenant_id = $1 AND id = $2 AND owner_id = $3")
                .bind(tx.tenant().as_uuid()).bind(id).bind(user_id).fetch_optional(tx.conn()).await.map_err(|error| ApiError::internal(&error))?.ok_or_else(not_found)?;
        // Recheck the field grant before serving previously recorded failures.
        admit(&state, &mut tx, &caller, &ask).await?;
        Ok::<_, ApiError>(document(id, &ask, &status, error.as_deref(), progress))
    }.await;
    match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    }
}

fn job_owner(actor: &Actor) -> Option<Uuid> {
    // A job reconstructs the user's identity from the bound assignment. A delegated,
    // impersonated, app or service assertion has a narrower authority that cannot be replayed
    // as that user, and a job never stores an assertion.
    match actor {
        Actor::User {
            user_id,
            via: None,
            credential: None | Some(core_metadata::Amr::Oidc | core_metadata::Amr::Pat),
            ..
        } => Some(*user_id),
        _ => None,
    }
}

/// Queue revalidation in the transaction that publishes a set. This also covers seed installs
/// and ordinary status writes, which use the same effect as the publish action.
pub(crate) struct OnPublish;

impl EffectHook for OnPublish {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let (Tx::Tenant(tx), Some(user_id)) = (tx, job_owner(context.actor)) else {
                return Ok(Vec::new());
            };
            let status = |row: &Record| row.get("status") == Some(&json!("published"));
            if !status(stored) || previous.is_none_or(status) {
                return Ok(Vec::new());
            }
            let Some(field_id) = stored
                .get("field")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
            else {
                return Ok(Vec::new());
            };
            let row = sqlx::query_as::<_, (String, String)>(
                "SELECT c.name, f.name FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id                  WHERE f.tenant_id = $1 AND f.id = $2 AND f.field_type_config ->> 'revalidate' = 'onPublish'",
            ).bind(tx.tenant().as_uuid()).bind(field_id).fetch_optional(tx.conn()).await?;
            if let Some((collection, field)) = row {
                let ask = Ask {
                    collection,
                    field,
                    dry_run: false,
                    after: None,
                    selector: BTreeMap::new(),
                };
                schedule(tx, user_id, &ask)
                    .await
                    .map_err(|error| WriteError::Internal(error.code().to_owned()))?;
            }
            Ok(Vec::new())
        })
    }
}

/// R39: one row of `defined-value-revalidation-results` for a record the run could not move.
async fn store_failure(
    tx: &mut kn_db::TenantTx<'_>,
    run: &str,
    ask: &Ask,
    record: Uuid,
    sets: (Option<&str>, Option<Uuid>),
    error: &ApiError,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO defined_value_revalidation_result \
         (id, tenant_id, org_node_id, run, record_collection, record_id, field, from_set_id, to_set_id, errors) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(tx.node())
    .bind(run)
    .bind(&ask.collection)
    .bind(record.to_string())
    .bind(&ask.field)
    .bind(sets.0)
    .bind(sets.1.map(|id| id.to_string()))
    .bind(Value::Array(error.errors()))
    .execute(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    Ok(())
}

/// Resolve the field and recheck the caller's grants at submission and at each page.
async fn admit(
    state: &Records,
    tx: &mut TenantTx<'_>,
    caller: &core_authz::records::RecordCaller,
    ask: &Ask,
) -> Result<
    (
        core_model::Collection,
        core_query::ReadScope,
        core_metadata::admission::Admissions,
    ),
    ApiError,
> {
    let gate = state.gate();
    if !gate.holds(caller, "CUSTOMIZE_APPLICATION") {
        return Err(ApiError::forbidden("create", REVALIDATIONS));
    }
    let collection = state
        .engine()
        .resolve(tx, &ask.collection, Fresh::Registry)
        .await?
        .collection;
    let field = collection
        .field(&ask.field)
        .filter(|field| field.entry.is_defined_values())
        .ok_or_else(|| invalid("/data/attributes/field", "no such defined-values field"))?;
    let read = gate.access(caller, tx, &collection, Operation::Update).await?;
    let admissions = gate.admissions(caller, &collection, Operation::Update)?;
    if !read.admits_field(field.name())
        || admissions
            .entry(collection.name())
            .is_none_or(|entry| entry.restricts(field.name()))
    {
        return Err(ApiError::forbidden("create", REVALIDATIONS));
    }
    let config = defined::parse_config(field.spec.type_config.clone().map(Value::Object).as_ref())
        .map_err(|_| ApiError::internal(&"a DEFINED_VALUES field's config is malformed"))?;
    for key in ask.selector.keys() {
        let source = config.select.get(key).ok_or_else(|| {
            invalid(
                "/data/attributes/selector",
                "a selector key is not declared for this field",
            )
        })?;
        if !read.admits_field(source) {
            return Err(ApiError::forbidden("create", REVALIDATIONS));
        }
    }
    if let Some(after) = &ask.after {
        collection
            .prefixes
            .stored(collection.name(), after)
            .map_err(|_| invalid("/data/attributes/after", "a record id of this collection is required"))?;
    }
    Ok((collection, read, admissions))
}

async fn select_page(
    state: &Records,
    tx: &mut TenantTx<'_>,
    collection: &core_model::Collection,
    column: &str,
    ask: &Ask,
) -> Result<(Vec<(Uuid, Uuid)>, Option<String>), ApiError> {
    let batch = state
        .settings()
        .tenant(tx.tenant())
        .await
        .map_err(|e| ApiError::internal(&e))?
        .u64_or(core_metadata::defined_write::REVALIDATE_BATCH, 500)
        .clamp(1, 5_000);
    // The records, in id order: those the field holds a value for.
    let table = tx.user_table(collection.name()).map_err(|e| ApiError::internal(&e))?;
    let tenant = tx.tenant().as_uuid();
    let mut select = Query::select();
    let node = tx.node();
    // The binding may be able to read ancestor or extra nodes. A revalidation only
    // descends from the node that submitted it.
    select
        .column(Alias::new("id"))
        .column(Alias::new("org_node_id"))
        .from_as(table.table_ref(), Alias::new("candidate"))
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant))
        .and_where(Expr::cust(format!("(\"{}\") IS NOT NULL", column.replace('"', ""))))
        .order_by(Alias::new("id"), Order::Asc)
        .limit(batch + 1);
    if !tx.is_root() {
        select.and_where(Expr::cust_with_values(
            "EXISTS (SELECT 1 FROM org_node_closure c WHERE c.tenant_id = $1 AND c.ancestor_id = $2 AND c.descendant_id = candidate.org_node_id)",
            [tenant, node],
        ));
    }
    if let Some(after) = &ask.after {
        let after = collection
            .prefixes
            .stored(collection.name(), after)
            .map_err(|_| invalid("/data/attributes/after", "a record id of this collection is required"))?;
        select.and_where(Expr::col(Alias::new("id")).gt(after));
    }
    let (text, values) = select.build_sqlx(PostgresQueryBuilder);
    let rows = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build()
        .fetch_all(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let mut records = rows
        .iter()
        .map(|row| Ok((row.try_get::<Uuid, _>(0)?, row.try_get::<Uuid, _>(1)?)))
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(|e| ApiError::internal(&e))?;
    let next = (records.len() as u64 > batch).then(|| {
        collection
            .prefixes
            .wire(collection.name(), &records[batch as usize - 1].0.to_string())
    });
    records.truncate(batch as usize);
    Ok((records, next))
}

#[derive(Deserialize, Serialize)]
enum RecordOutcome {
    Skipped,
    Passed,
    Unchanged,
    Failed(Value),
}

async fn revalidate_record(
    state: &Records,
    tx: &mut TenantTx<'_>,
    identity: &core_authz::records::Identity,
    run_id: Uuid,
    ask: &Ask,
    id: Uuid,
) -> Result<RecordOutcome, ApiError> {
    let request_id = run_id.to_string();
    let gate = state.gate();
    gate.lock_caller(identity, tx).await?;
    let caller = gate.caller(identity, tx).await?;
    let (collection, read, admissions) = admit(state, tx, &caller, ask).await?;
    let field = collection
        .field(&ask.field)
        .ok_or_else(|| invalid("/data/attributes/field", "no such defined-values field"))?;
    let config = defined::parse_config(field.spec.type_config.clone().map(Value::Object).as_ref())
        .map_err(|_| ApiError::internal(&"a DEFINED_VALUES field's config is malformed"))?;
    let selector = ask
        .selector
        .iter()
        .filter_map(|(key, value)| Some((config.select.get(key)?.as_str(), value.as_str())))
        .collect();
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let evidence = gate.authorization(identity, &caller);
    if evidence.is_none() && gate.authorization_converging(&caller) {
        return Err(ApiError::busy("authorization snapshot unavailable"));
    }
    let engine = state.engine().with_user_authorization(evidence);
    let session = core_metadata::extensions::WriteSession::new().with_dry_run(ask.dry_run);
    let wire = collection.prefixes.wire(collection.name(), &id.to_string());
    let (before, sealed) = match engine.get_sealed(tx, &collection, &wire, &read).await {
        Ok(row) => row,
        Err(core_query::EngineError::RecordNotFound { .. }) => return Ok(RecordOutcome::Skipped),
        Err(error) => return Err(ApiError::from(error)),
    };
    if !core_metadata::defined_write::matches_selector(&before, &selector) {
        return Ok(RecordOutcome::Skipped);
    }
    let tenant = tx.tenant().as_uuid();
    let node = tx.node();
    let table = tx.user_table(collection.name()).map_err(|e| ApiError::internal(&e))?;
    // The binding can read descendants too. Lock the exact placement so a concurrent
    // move cannot turn this into a write from the old node.
    let (sql, values) = Query::select()
        .column(Alias::new("id"))
        .from(table.table_ref())
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant))
        .and_where(Expr::col(Alias::new("id")).eq(id))
        .and_where(Expr::col(Alias::new("org_node_id")).eq(node))
        .lock(LockType::Update)
        .build_sqlx(PostgresQueryBuilder);
    let at_node = QueryBuilder::<Postgres>::with_arguments(sql, values)
        .build_query_scalar::<Uuid>()
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    if at_node.is_none() {
        return Ok(RecordOutcome::Skipped);
    }
    let open_value = |sealed: &core_metadata::protection::Sealed| -> Result<Option<Value>, ApiError> {
        let Some(Some(envelope)) = sealed.get(field.name()) else {
            return Ok(None);
        };
        let slot = core_metadata::protection::slot(tenant, &collection, id, field)
            .ok_or_else(|| ApiError::internal(&"no revalidation field slot"))?;
        let keys = engine
            .field_keys()
            .ok_or_else(|| ApiError::internal(&"no revalidation field keys"))?;
        let value = keys.open(&slot, envelope).map_err(|error| ApiError::internal(&error))?;
        let mut value = field.storage().normalize(&field.config(), value.expose());
        read.omit_denied_value(field.name(), &mut value);
        Ok(Some(value))
    };
    let opened = open_value(&sealed)?;
    let Some(stored) = opened
        .as_ref()
        .or_else(|| before.get(field.name()))
        .filter(|v| !v.is_null())
    else {
        return Ok(RecordOutcome::Skipped);
    };
    let Some((pinned, values)) = defined::split(stored) else {
        return Ok(RecordOutcome::Skipped);
    };
    let pinned = pinned.map(str::to_owned);
    let mut body = core_metadata::store::Record::new();
    body.insert(field.name().to_owned(), json!({"values": values}));
    let observation = core_metadata::defined_write::Revalidation::new(collection.name(), field.name(), id);
    let request = Request::caller(&actor, &admissions, Some(&request_id), None)
        .revalidating(&observation)
        .within(&session);
    let savepoint = tx.savepoint().await.map_err(|e| ApiError::internal(&e))?;
    let written = engine
        .update(
            tx,
            &request,
            &collection,
            &wire,
            body,
            core_query::engine::etag(&before).as_deref(),
            read.conditions(),
        )
        .await;
    let outcome = match written {
        Ok(written) => {
            let opened = if field.spec.encrypted {
                let (_, sealed_after) = engine.get_sealed(tx, &collection, &wire, &read).await?;
                open_value(&sealed_after)?
            } else {
                None
            };
            let now = opened
                .as_ref()
                .or_else(|| written.record.get(field.name()))
                .and_then(defined::split)
                .and_then(|(s, _)| s.map(str::to_owned));
            if now == pinned {
                RecordOutcome::Unchanged
            } else {
                RecordOutcome::Passed
            }
        }
        Err(error) => {
            let api = ApiError::from(error);
            if api.code() == "STALE_WRITE" || api.status().is_server_error() {
                return Err(ApiError::busy("a revalidation candidate changed; retry the page"));
            }
            let candidate = observation.candidate();
            tx.rollback_to_savepoint(savepoint)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            if !ask.dry_run {
                store_failure(tx, &wire_run(run_id), ask, id, (pinned.as_deref(), candidate), &api).await?;
            }
            gate.fence(tx, admissions.stamp()).await?;
            return Ok(RecordOutcome::Failed(json!({
                "record": wire,
                "fromSet": pinned.as_ref().map(|id| collection.prefixes.wire(core_metadata::defined_sets::SETS, id)),
                "toSet": candidate.map(|id| collection.prefixes.wire(core_metadata::defined_sets::SETS, &id.to_string())),
                "status": api.status().as_u16(),
                "code": api.code(),
                "errors": api.errors(),
            })));
        }
    };
    if ask.dry_run || matches!(outcome, RecordOutcome::Unchanged) {
        tx.rollback_to_savepoint(savepoint)
            .await
            .map_err(|e| ApiError::internal(&e))?;
    } else {
        tx.release_savepoint(savepoint)
            .await
            .map_err(|e| ApiError::internal(&e))?;
    }
    gate.fence(tx, admissions.stamp()).await?;
    Ok(outcome)
}

#[derive(Clone)]
pub(crate) struct Revalidate(pub(crate) Records);

fn run_id(job: &Job) -> Option<Uuid> {
    job.payload.get("run")?.as_str()?.parse().ok()
}

struct Page {
    owner: Uuid,
    ask: Ask,
    records: Vec<(Uuid, NodeContext)>,
}

impl Revalidate {
    async fn prepare(&self, job: &Job, run: Uuid) -> Result<Option<Page>, ApiError> {
        let mut tx = self
            .0
            .db()
            .begin_tenant(&job.tenant, job.binding())
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let tenant = tx.tenant().as_uuid();
        // NULL also admits an already queued job from before page receipts were introduced.
        let row: Option<(Uuid, sqlx::types::Json<Ask>, bool)> = sqlx::query_as(
            "SELECT owner_id, request, page_prepared FROM defined_value_revalidation_job
             WHERE tenant_id = $1 AND id = $2 AND (page_job_id IS NULL OR page_job_id = $3)
               AND state IN ('QUEUED','RUNNING') FOR UPDATE",
        )
        .bind(tenant)
        .bind(run)
        .bind(job.id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
        let Some((owner, sqlx::types::Json(ask), prepared)) = row else {
            return Ok(None);
        };
        let acting = match crate::calculations::acting::acting(&self.0, job, owner).await {
            Ok(acting) => acting,
            Err(crate::calculations::acting::Unavailable::Gone) => {
                return Err(ApiError::forbidden("create", REVALIDATIONS));
            }
            Err(crate::calculations::acting::Unavailable::Busy(_)) => {
                return Err(ApiError::busy("authorization is converging"));
            }
        };
        let gate = self.0.gate();
        gate.lock_caller(&acting.identity, &mut tx).await?;
        let caller = gate.caller(&acting.identity, &mut tx).await?;
        let (collection, _, admissions) = admit(&self.0, &mut tx, &caller, &ask).await?;
        if !prepared {
            let field = collection
                .field(&ask.field)
                .ok_or_else(|| invalid("/data/attributes/field", "no such defined-values field"))?;
            let (records, next) = select_page(&self.0, &mut tx, &collection, &field.spec.column_name(), &ask).await?;
            let (ids, nodes): (Vec<_>, Vec<_>) = records.into_iter().unzip();
            sqlx::query(
                "INSERT INTO defined_value_revalidation_page_record (tenant_id, job_id, record_id, org_node_id)
                 SELECT $1, $2, record_id, org_node_id FROM unnest($3::uuid[], $4::uuid[]) AS r(record_id, org_node_id)",
            )
            .bind(tenant).bind(job.id).bind(ids).bind(nodes).execute(tx.conn()).await.map_err(|e| ApiError::internal(&e))?;
            sqlx::query(
                "UPDATE defined_value_revalidation_job SET state = 'RUNNING', page_job_id = $3, page_next = $4,
                 page_prepared = true WHERE tenant_id = $1 AND id = $2",
            )
            .bind(tenant)
            .bind(run)
            .bind(job.id)
            .bind(next)
            .execute(tx.conn())
            .await
            .map_err(|e| ApiError::internal(&e))?;
        }
        let pending: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT record_id, org_node_id FROM defined_value_revalidation_page_record
             WHERE tenant_id = $1 AND job_id = $2 AND outcome IS NULL ORDER BY record_id",
        )
        .bind(tenant)
        .bind(job.id)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
        let mut records = Vec::with_capacity(pending.len());
        let mut contexts = BTreeMap::new();
        for (record, node) in pending {
            let context = match contexts.entry(node) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let narrowed =
                        NodeContext::narrowed(&mut tx, node, job.context().assignment(), job.context().bound_at())
                            .await;
                    *entry.insert(match narrowed {
                        Ok(context) => Some(context),
                        Err(kn_jobs::ContextError::OutOfReach | kn_jobs::ContextError::Ended(_)) => None,
                        Err(kn_jobs::ContextError::Db(error)) => return Err(ApiError::internal(&error)),
                    })
                }
            };
            if let Some(context) = context {
                records.push((record, context));
            } else {
                receipt(&mut tx, job.id, record, RecordOutcome::Skipped).await?;
            }
        }
        gate.fence(&mut tx, admissions.stamp()).await?;
        tx.commit().await.map_err(|e| ApiError::internal(&e))?;
        Ok(Some(Page { owner, ask, records }))
    }

    async fn record(
        &self,
        job: &Job,
        run: Uuid,
        owner: Uuid,
        ask: &Ask,
        record: Uuid,
        context: &NodeContext,
    ) -> Result<(), ApiError> {
        let gate = self.0.gate();
        let identity = match context.assignment() {
            Some(assignment) => gate.bound_run_identity(
                job.tenant.id(),
                owner,
                None,
                kn_service::assertion::Binding {
                    node: context.node(),
                    assignment,
                },
            ),
            None => gate.run_identity(job.tenant.id(), owner, None),
        }
        .ok_or_else(|| ApiError::forbidden("create", REVALIDATIONS))?;
        let mut tx = self
            .0
            .db()
            .begin_tenant(&job.tenant, gate.binding(&identity))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let tenant = tx.tenant().as_uuid();
        let pending: Option<Uuid> = sqlx::query_scalar(
            "SELECT record_id FROM defined_value_revalidation_page_record
             WHERE tenant_id = $1 AND job_id = $2 AND record_id = $3 AND outcome IS NULL FOR UPDATE",
        )
        .bind(tenant)
        .bind(job.id)
        .bind(record)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
        if pending.is_none() {
            return Ok(());
        }
        // A node could have moved since the scan. The submitting node's reach can be
        // narrower than its assignment's reach, so check both from the record's transaction.
        let ended = core_org_tree::hop::check(&mut tx, context, Some(owner))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let within_run: Option<Uuid> = sqlx::query_scalar(
            "SELECT ancestor_id FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3 FOR KEY SHARE",
        )
        .bind(tenant).bind(job.context().node()).bind(context.node()).fetch_optional(tx.conn()).await.map_err(|e| ApiError::internal(&e))?;
        let outcome = if within_run.is_some() && ended.is_none() {
            revalidate_record(&self.0, &mut tx, &identity, run, ask, record).await?
        } else {
            RecordOutcome::Skipped
        };
        receipt(&mut tx, job.id, record, outcome).await?;
        tx.commit().await.map_err(|e| ApiError::internal(&e))?;
        Ok(())
    }

    async fn finish(&self, job: &Job, run: Uuid, error: Option<&str>) -> Result<(), ApiError> {
        let mut tx = self
            .0
            .db()
            .begin_tenant(&job.tenant, job.binding())
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let tenant = tx.tenant().as_uuid();
        let row: Option<(sqlx::types::Json<Ask>, Value, Option<String>)> = sqlx::query_as(
            "SELECT request, progress, page_next FROM defined_value_revalidation_job
             WHERE tenant_id = $1 AND id = $2 AND (page_job_id IS NULL OR page_job_id = $3)
               AND state IN ('QUEUED','RUNNING') FOR UPDATE",
        )
        .bind(tenant)
        .bind(run)
        .bind(job.id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
        if let Some((sqlx::types::Json(mut ask), progress, next)) = row {
            if let Some(code) = error {
                fail(&mut tx, job.id, run, code)
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
            } else {
                let progress = collect_progress(&mut tx, job.id, progress, true)
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
                let (status, next_job) = if next.is_some() {
                    let next_job = core_jobs::engine::queue()
                        .enqueue(
                            &mut tx,
                            job.context(),
                            NewJob::new(KIND, job.payload.clone()).with_policy(POLICY),
                        )
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                    ("RUNNING", Some(next_job))
                } else {
                    ("SUCCEEDED", None)
                };
                ask.after = next;
                sqlx::query(
                    "UPDATE defined_value_revalidation_job SET state = $3, request = $4, progress = $5,
                     page_job_id = $6, page_next = NULL, page_prepared = false WHERE tenant_id = $1 AND id = $2",
                )
                .bind(tenant)
                .bind(run)
                .bind(status)
                .bind(sqlx::types::Json(ask))
                .bind(progress)
                .bind(next_job)
                .execute(tx.conn())
                .await
                .map_err(|e| ApiError::internal(&e))?;
            }
        }
        job.complete(&mut tx).await.map_err(|e| ApiError::internal(&e))?;
        tx.commit().await.map_err(|e| ApiError::internal(&e))?;
        Ok(())
    }

    async fn attempt(&self, job: &Job, run: Uuid) -> Result<(), ApiError> {
        let result = async {
            if let Some(page) = self.prepare(job, run).await? {
                for (record, context) in page.records {
                    self.record(job, run, page.owner, &page.ask, record, &context).await?;
                }
            }
            Ok::<_, ApiError>(())
        }
        .await;
        match result {
            Ok(()) => self.finish(job, run, None).await,
            Err(error) if error.status().is_server_error() => Err(error),
            Err(error) => self.finish(job, run, Some(error.code())).await,
        }
    }
}

async fn receipt(tx: &mut TenantTx<'_>, job: Uuid, record: Uuid, outcome: RecordOutcome) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE defined_value_revalidation_page_record SET outcome = $4
         WHERE tenant_id = $1 AND job_id = $2 AND record_id = $3 AND outcome IS NULL",
    )
    .bind(tx.tenant().as_uuid())
    .bind(job)
    .bind(record)
    .bind(sqlx::types::Json(outcome))
    .execute(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    Ok(())
}

async fn collect_progress(
    tx: &mut TenantTx<'_>,
    job: Uuid,
    mut progress: Value,
    complete: bool,
) -> Result<Value, sqlx::Error> {
    // Removing the receipts locks out stale attempts. If the page is finishing normally,
    // every record must have a receipt or the entire coordinator transaction rolls back.
    let outcomes: Vec<Option<sqlx::types::Json<RecordOutcome>>> = sqlx::query_scalar(
        "WITH removed AS (DELETE FROM defined_value_revalidation_page_record
         WHERE tenant_id = $1 AND job_id = $2 RETURNING record_id, outcome)
         SELECT outcome FROM removed ORDER BY record_id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(job)
    .fetch_all(tx.conn())
    .await?;
    for outcome in outcomes {
        let key = match outcome {
            None if complete => {
                return Err(sqlx::Error::Protocol(
                    "revalidation page has unfinished records".to_owned(),
                ));
            }
            None | Some(sqlx::types::Json(RecordOutcome::Skipped)) => continue,
            Some(sqlx::types::Json(RecordOutcome::Passed)) => "pass",
            Some(sqlx::types::Json(RecordOutcome::Unchanged)) => "unchanged",
            Some(sqlx::types::Json(RecordOutcome::Failed(failure))) => {
                if let Some(failures) = progress["failures"].as_array_mut()
                    && failures.len() < FAILURES
                {
                    failures.push(failure);
                }
                "fail"
            }
        };
        progress[key] = json!(progress[key].as_u64().unwrap_or(0) + 1);
    }
    Ok(progress)
}

async fn fail(tx: &mut TenantTx<'_>, job: Uuid, run: Uuid, code: &str) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let progress: Option<Value> = sqlx::query_scalar(
        "SELECT progress FROM defined_value_revalidation_job WHERE tenant_id = $1 AND id = $2
         AND (page_job_id IS NULL OR page_job_id = $3) AND state IN ('QUEUED','RUNNING') FOR UPDATE",
    )
    .bind(tenant)
    .bind(run)
    .bind(job)
    .fetch_optional(tx.conn())
    .await?;
    if let Some(progress) = progress {
        let progress = collect_progress(tx, job, progress, false).await?;
        sqlx::query(
            "UPDATE defined_value_revalidation_job SET state = 'FAILED', error = $3, progress = $4,
             page_job_id = NULL, page_next = NULL, page_prepared = false WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant)
        .bind(run)
        .bind(code)
        .bind(progress)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

impl Handler for Revalidate {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let Some(run) = run_id(job) else {
                return Outcome::Retry("revalidation job has no run id".to_owned());
            };
            match self.attempt(job, run).await {
                Ok(()) => Outcome::Done,
                Err(error) => Outcome::Retry(error.code().to_owned()),
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            if let Some(run) = run_id(job) {
                let code = match why {
                    GiveUp::TimedOut => "TIMEOUT",
                    GiveUp::Exhausted(_) => "EXHAUSTED",
                    GiveUp::Abandoned => "ABANDONED",
                    GiveUp::ContextEnded(_) => "ORG_CONTEXT_ENDED",
                };
                fail(tx, job.id, run, code).await?;
            }
            Ok(())
        })
    }
}
