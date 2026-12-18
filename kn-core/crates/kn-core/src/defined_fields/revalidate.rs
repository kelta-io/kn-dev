//! `POST /{slug}/api/defined-value-revalidations` (kn-dev spec p10/11 R39, R40): moves the records
//! of one `DEFINED_VALUES` field to the set R11 resolves now. Publishing a set moves no record
//! (R14); this is how they move.
//!
//! Each leased job runs one bounded page. Record changes, progress and the next page's job
//! commit together. A dry page rolls back its record changes before committing its counts.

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
use sea_query::{Alias, Expr, ExprTrait as _, Order, PostgresQueryBuilder, Query};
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
    let assignment = tx.assignment();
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
    core_jobs::engine::queue()
        .enqueue(tx, &bound, NewJob::new(KIND, json!({"run": id})).with_policy(POLICY))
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
    node: Option<Uuid>,
    sets: (Option<&str>, Option<Uuid>),
    error: &ApiError,
) -> Result<(), ApiError> {
    let Some(node) = node else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO defined_value_revalidation_result \
         (id, tenant_id, org_node_id, run, record_collection, record_id, field, from_set_id, to_set_id, errors) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(node)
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

async fn page(
    state: &Records,
    tx: &mut TenantTx<'_>,
    identity: &core_authz::records::Identity,
    run_id: Uuid,
    ask: &Ask,
) -> Result<Value, ApiError> {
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
    let record_id = |id: Uuid| collection.prefixes.wire(collection.name(), &id.to_string());
    let batch = state
        .settings()
        .tenant(tx.tenant())
        .await
        .map_err(|e| ApiError::internal(&e))?
        .u64_or(core_metadata::defined_write::REVALIDATE_BATCH, 500)
        .clamp(1, 5_000);
    let column = field.spec.column_name();
    // The records, in id order: those the field holds a value for.
    let table = tx.user_table(collection.name()).map_err(|e| ApiError::internal(&e))?;
    let tenant = tx.tenant().as_uuid();
    let mut select = Query::select();
    select
        .column(Alias::new("id"))
        .column(Alias::new("org_node_id"))
        .from(table.table_ref())
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant))
        .and_where(Expr::cust(format!("(\"{}\") IS NOT NULL", column.replace('"', ""))))
        .order_by(Alias::new("id"), Order::Asc)
        .limit(batch + 1);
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
    let mut ids: Vec<(Uuid, Option<Uuid>)> = rows
        .iter()
        .filter_map(|r| Some((r.try_get::<Uuid, _>(0).ok()?, r.try_get::<Uuid, _>(1).ok())))
        .collect();
    let next = (ids.len() as u64 > batch).then(|| ids[batch as usize - 1].0);
    ids.truncate(batch as usize);
    let (mut pass, mut unchanged, mut fail) = (0_u64, 0_u64, 0_u64);
    let mut failures: Vec<Value> = Vec::new();
    for (id, node) in ids {
        let wire = record_id(id);
        let (before, sealed) = match engine.get_sealed(tx, &collection, &wire, &read).await {
            Ok(row) => row,
            Err(core_query::EngineError::RecordNotFound { .. }) => continue,
            Err(error) => return Err(ApiError::from(error)),
        };
        if !core_metadata::defined_write::matches_selector(&before, &selector) {
            continue;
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
            continue;
        };
        let Some((pinned, values)) = defined::split(stored) else {
            continue;
        };
        let pinned = pinned.map(str::to_owned);
        let mut body = core_metadata::store::Record::new();
        body.insert(field.name().to_owned(), json!({"values": values}));
        let observation = core_metadata::defined_write::Revalidation::new(collection.name(), field.name(), id);
        let request = Request::caller(&actor, &admissions, Some(&request_id), None)
            .revalidating(&observation)
            .within(&session);
        let savepoint = tx.savepoint().await.map_err(|e| ApiError::internal(&e))?;
        match engine
            .update(
                tx,
                &request,
                &collection,
                &wire,
                body,
                core_query::engine::etag(&before).as_deref(),
                read.conditions(),
            )
            .await
        {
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
                    unchanged += 1;
                    tx.rollback_to_savepoint(savepoint)
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                } else {
                    pass += 1;
                    tx.release_savepoint(savepoint)
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                }
            }
            Err(error) => {
                tx.rollback_to_savepoint(savepoint)
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
                let api = ApiError::from(error);
                if api.code() == "STALE_WRITE" || api.status().is_server_error() {
                    return Err(ApiError::busy("a revalidation candidate changed; retry the page"));
                }
                fail += 1;
                let candidate = observation.candidate();
                if !ask.dry_run {
                    // R39: a real run stores each failure (a dry run writes nothing), after
                    // the savepoint rolled back, in the call's transaction at the record's node.
                    store_failure(
                        tx,
                        &wire_run(run_id),
                        ask,
                        id,
                        node,
                        (pinned.as_deref(), candidate),
                        &api,
                    )
                    .await?;
                }
                if failures.len() < FAILURES {
                    failures.push(json!({
                            "record": record_id(id),
                            "fromSet": pinned.as_ref().map(|id| collection.prefixes.wire(core_metadata::defined_sets::SETS, id)),
                            "toSet": candidate.map(|id| collection.prefixes.wire(core_metadata::defined_sets::SETS, &id.to_string())),
                            "status": api.status().as_u16(),
                            "code": api.code(),
                            "errors": api.errors(),
                        }));
                }
            }
        }
    }
    gate.fence(tx, admissions.stamp()).await?;
    Ok(json!({"pass": pass, "unchanged": unchanged, "fail": fail, "failures": failures, "next": next.map(record_id)}))
}

#[derive(Clone)]
pub(crate) struct Revalidate(pub(crate) Records);

fn run_id(job: &Job) -> Option<Uuid> {
    job.payload.get("run")?.as_str()?.parse().ok()
}

impl Revalidate {
    async fn attempt(&self, job: &Job) -> Result<(), String> {
        let result = async {
            let mut tx = self.0.db().begin_tenant(&job.tenant, job.binding()).await.map_err(|error| ApiError::internal(&error))?;
            let Some(run) = run_id(job) else {
                return Err(ApiError::internal(&"revalidation job has no run id"));
            };
            let row: Option<(Uuid, sqlx::types::Json<Ask>, Value)> =
                sqlx::query_as("SELECT owner_id, request, progress FROM defined_value_revalidation_job WHERE tenant_id = $1 AND id = $2 AND state IN ('QUEUED','RUNNING') FOR UPDATE")
                    .bind(tx.tenant().as_uuid()).bind(run).fetch_optional(tx.conn()).await.map_err(|error| ApiError::internal(&error))?;
            if let Some((owner, ask, mut progress)) = row {
                let outcome = crate::calculations::acting::acting(&self.0, job, owner).await;
                let outcome = match outcome {
                    Ok(acting) => {
                        let savepoint = tx.savepoint().await.map_err(|error| ApiError::internal(&error))?;
                        let page = page(&self.0, &mut tx, &acting.identity, run, &ask).await;
                        if ask.dry_run || page.is_err() {
                            tx.rollback_to_savepoint(savepoint).await.map_err(|error| ApiError::internal(&error))?;
                        } else {
                            tx.release_savepoint(savepoint).await.map_err(|error| ApiError::internal(&error))?;
                        }
                        page
                    }
                    Err(crate::calculations::acting::Unavailable::Gone) => Err(ApiError::forbidden("create", REVALIDATIONS)),
                    Err(crate::calculations::acting::Unavailable::Busy(_)) => return Err(ApiError::busy("authorization is converging")),
                };
                match outcome {
                    Ok(page) => {
                        for key in ["pass", "unchanged", "fail"] {
                            progress[key] = json!(progress[key].as_u64().unwrap_or(0) + page[key].as_u64().unwrap_or(0));
                        }
                        if let Some(failures) = progress["failures"].as_array_mut() {
                            let limit = FAILURES.saturating_sub(failures.len());
                            failures.extend(page["failures"].as_array().into_iter().flatten().take(limit).cloned());
                        }
                        let next = page["next"].as_str().map(str::to_owned);
                        let mut ask = ask.0;
                        ask.after = next;
                        let status = if ask.after.is_some() {
                            core_jobs::engine::queue().enqueue(&mut tx, job.context(), NewJob::new(KIND, job.payload.clone()).with_policy(POLICY)).await
                                .map_err(|error| ApiError::internal(&error))?;
                            "RUNNING"
                        } else {
                            "SUCCEEDED"
                        };
                        sqlx::query("UPDATE defined_value_revalidation_job SET state = $3, request = $4, progress = $5 WHERE tenant_id = $1 AND id = $2")
                            .bind(tx.tenant().as_uuid()).bind(run).bind(status).bind(sqlx::types::Json(ask)).bind(progress)
                            .execute(tx.conn()).await.map_err(|error| ApiError::internal(&error))?;
                    }
                    Err(error) if error.status().is_server_error() => return Err(error),
                    Err(error) => fail(&mut tx, run, error.code()).await.map_err(|error| ApiError::internal(&error))?,
                }
            }
            job.complete(&mut tx).await.map_err(|error| ApiError::internal(&error))?;
            tx.commit().await.map_err(|error| ApiError::internal(&error))?;
            Ok::<_, ApiError>(())
        }.await;
        result.map_err(|error| error.code().to_owned())
    }
}

async fn fail(tx: &mut TenantTx<'_>, id: Uuid, code: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE defined_value_revalidation_job SET state = 'FAILED', error = $3 WHERE tenant_id = $1 AND id = $2 AND state IN ('QUEUED','RUNNING')")
        .bind(tx.tenant().as_uuid()).bind(id).bind(code).execute(tx.conn()).await?;
    Ok(())
}

impl Handler for Revalidate {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => Outcome::Retry(error),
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
                fail(tx, run, code).await?;
            }
            Ok(())
        })
    }
}
