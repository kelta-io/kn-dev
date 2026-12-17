//! `POST /{slug}/api/defined-value-revalidations` (kn-dev spec p10/11 R39, R40): moves the records
//! of one `DEFINED_VALUES` field to the set R11 resolves now. Publishing a set moves no record
//! (R14); this is how they move.
//!
//! One bounded run: up to `defined-fields.revalidate.batch` records per call, in `id` order,
//! each in its own savepoint of the call's transaction as the caller. A record whose pinned set is
//! the one it resolves now is left alone; a pass is written through the pipeline (the stage
//! re-resolves and re-pins when the request revalidates), a failure is rolled back and listed in
//! `meta.failures`. With `dryRun` (the default) the transaction is rolled back and only the counts
//! are served. `meta.next` is the cursor to send as `after` for the next call.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::error::ApiError;
use core_api::records::Operation;
use core_api::{Gate, RecordsState};
use core_metadata::defined;
use core_metadata::pipeline::Request;
use core_query::Fresh;
use core_settings::api::RequestHead;
use kn_service::RequestId;
use sea_query::{Alias, Expr, ExprTrait as _, Order, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder as _;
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
    Ok(Ask {
        collection: text("collection")?,
        field: text("field")?,
        dry_run: attributes.get("dryRun").and_then(Value::as_bool).unwrap_or(true),
        after,
        selector,
    })
}

/// The handler.
pub(crate) async fn create<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    body: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.settings());
    // A caller with no subject is refused before the body is parsed, like every record route.
    let gate = state.gate();
    let answer = match gate.identify(&head).await {
        Ok(identity) if gate.subject(&identity).is_none() => Err(ApiError::no_credential()),
        Ok(_) => match parse(&body) {
            Ok(ask) => run(&state, &head, ctx.request_id.as_str(), ask).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    match answer {
        Ok(body) => ctx.document(StatusCode::CREATED, &body),
        Err(error) => ctx.error(error),
    }
}

/// R40: after a publish, a field that revalidates `onPublish` runs one real, bounded run. A
/// failure is logged: the publish itself has committed.
pub(crate) async fn after_publish<G: Gate>(state: &RecordsState<G>, head: &RequestHead, request_id: &str, set: &str) {
    let result = async {
        let gate = state.gate();
        let identity = gate.identify(head).await?;
        let scope = gate.scope(&identity);
        let mut tx = state
            .db()
            .begin_tenant_read(&scope, gate.binding(&identity))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        // The route's path id: a wire id of `field-definition-sets` (kn-dev spec p10/09 R21).
        let (_, set) = kn_wire_id::decode(set).map_err(|e| ApiError::internal(&e))?;
        let row = sqlx::query_as::<_, (String, String)>(
            "SELECT c.name, f.name FROM field_definition_set s \
             JOIN field f ON f.tenant_id = s.tenant_id AND f.id = s.field_id \
             JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
             WHERE s.tenant_id = $1 AND s.id = $2 AND f.field_type_config ->> 'revalidate' = 'onPublish'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(set)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
        drop(tx);
        let Some((collection, field)) = row else {
            return Ok::<(), ApiError>(());
        };
        run(
            state,
            head,
            request_id,
            Ask {
                collection,
                field,
                dry_run: false,
                after: None,
                selector: BTreeMap::new(),
            },
        )
        .await
        .map(|_| ())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(code = error.code(), "revalidation after publish failed");
    }
}

/// R39: one row of `defined-value-revalidation-results` for a record the run could not move.
async fn store_failure(
    tx: &mut kn_db::TenantTx<'_>,
    run: &str,
    ask: &Ask,
    record: Uuid,
    node: Option<Uuid>,
    from_set: Option<&str>,
    error: &ApiError,
) -> Result<(), ApiError> {
    let Some(node) = node else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO defined_value_revalidation_result \
         (id, tenant_id, org_node_id, run, record_collection, record_id, field, from_set_id, errors) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(node)
    .bind(run)
    .bind(&ask.collection)
    .bind(record.to_string())
    .bind(&ask.field)
    .bind(from_set)
    .bind(Value::Array(error.errors()))
    .execute(tx.conn())
    .await
    .map_err(|e| ApiError::internal(&e))?;
    Ok(())
}

/// One bounded run.
async fn run<G: Gate>(
    state: &RecordsState<G>,
    head: &RequestHead,
    request_id: &str,
    ask: Ask,
) -> Result<Value, ApiError> {
    {
        let gate = state.gate();
        let identity = gate.identify(head).await?;
        if gate.subject(&identity).is_none() {
            return Err(ApiError::no_credential());
        }
        gate.ready(&identity).await?;
        let scope = gate.scope(&identity);
        let mut tx = state
            .db()
            .begin_tenant(&scope, gate.binding(&identity))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        gate.lock_caller(&identity, &mut tx).await?;
        let caller = gate.caller(&identity, &mut tx).await?;
        if !gate.holds(&caller, "CUSTOMIZE_APPLICATION") {
            return Err(ApiError::forbidden("create", REVALIDATIONS));
        }
        let resolved = state
            .engine()
            .resolve(&mut tx, &ask.collection, Fresh::Registry)
            .await?;
        let collection = resolved.collection;
        let field = collection
            .field(&ask.field)
            .filter(|f| f.entry.is_defined_values())
            .ok_or_else(|| invalid("/data/attributes/field", "no such defined-values field"))?;
        let read = gate.access(&caller, &mut tx, &collection, Operation::Update).await?;
        let config = defined::parse_config(field.spec.type_config.clone().map(Value::Object).as_ref())
            .map_err(|_| ApiError::internal(&"a DEFINED_VALUES field's config is malformed"))?;
        let mut selector = BTreeMap::new();
        for (key, value) in &ask.selector {
            let source = config.select.get(key).ok_or_else(|| {
                invalid(
                    "/data/attributes/selector",
                    "a selector key is not declared for this field",
                )
            })?;
            if !read.admits_field(source) {
                return Err(ApiError::forbidden("create", REVALIDATIONS));
            }
            selector.insert(source.as_str(), value.as_str());
        }
        let admissions = gate.admissions(&caller, &collection, Operation::Update)?;
        let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
        let evidence = gate.authorization(&identity, &caller);
        if evidence.is_none() && gate.authorization_converging(&caller) {
            return Err(ApiError::busy("authorization snapshot unavailable"));
        }
        let engine = state.engine().with_user_authorization(evidence);
        let session = core_metadata::extensions::WriteSession::new().with_dry_run(ask.dry_run);
        let record_id = |id: Uuid| collection.prefixes.wire(collection.name(), &id.to_string());
        let batch = state
            .settings()
            .tenant(scope.id())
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
            let Ok(before) = state
                .engine()
                .get(
                    &mut tx,
                    &collection,
                    &collection.prefixes.wire(collection.name(), &id.to_string()),
                    &read,
                )
                .await
            else {
                continue;
            };
            if !core_metadata::defined_write::matches_selector(&before, &selector) {
                continue;
            }
            let Some(stored) = before.get(field.name()).filter(|v| !v.is_null()) else {
                continue;
            };
            let Some((pinned, values)) = defined::split(stored) else {
                continue;
            };
            let pinned = pinned.map(str::to_owned);
            let mut body = core_metadata::store::Record::new();
            body.insert(field.name().to_owned(), json!({"values": values}));
            let request = Request::caller(&actor, &admissions, Some(request_id), None)
                .revalidating()
                .within(&session);
            let savepoint = tx.savepoint().await.map_err(|e| ApiError::internal(&e))?;
            match engine
                .update(
                    &mut tx,
                    &request,
                    &collection,
                    &collection.prefixes.wire(collection.name(), &id.to_string()),
                    body,
                    None,
                    read.conditions(),
                )
                .await
            {
                Ok(written) => {
                    let now = written
                        .record
                        .get(field.name())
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
                    fail += 1;
                    let api = ApiError::from(error);
                    if !ask.dry_run {
                        // R39: a real run stores each failure (a dry run writes nothing), after
                        // the savepoint rolled back, in the call's transaction at the record's node.
                        store_failure(&mut tx, request_id, &ask, id, node, pinned.as_deref(), &api).await?;
                    }
                    if failures.len() < FAILURES {
                        failures.push(json!({
                            "record": record_id(id),
                            "fromSet": pinned.as_ref().map(|id| collection.prefixes.wire(core_metadata::defined_sets::SETS, id)),
                            "status": api.status().as_u16(),
                            "code": api.code(),
                            "errors": api.errors(),
                        }));
                    }
                }
            }
        }
        if ask.dry_run {
            tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
        } else {
            gate.fence(&mut tx, admissions.stamp()).await?;
            tx.commit().await.map_err(|e| ApiError::internal(&e))?;
        }
        Ok(json!({
            "data": {
                "type": REVALIDATIONS,
                "id": request_id,
                "attributes": {
                    "collection": ask.collection,
                    "field": ask.field,
                    "dryRun": ask.dry_run,
                },
            },
            "meta": {
                "pass": pass,
                "unchanged": unchanged,
                "fail": fail,
                "failures": failures,
                "next": next.map(record_id),
            },
        }))
    }
}
