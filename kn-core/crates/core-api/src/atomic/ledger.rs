//! A ledger's posting routes (kn-dev spec p10/04 R10-R19): `POST /api/{ledger}/_postings` and
//! `POST /api/{ledger}/_reversals`. Each builds one atomic request (spec p10/02) of `add`
//! operations that share a posting key and runs it through the same engine as `POST
//! /api/operations`: every entry is an ordinary record create, in one transaction, then the group
//! checks, then the outbox commit.
//!
//! The posting key makes a posting unique per ledger and node (R14): the key's rows are read in the
//! transaction first; the same content replays (`200`, nothing written), another content is
//! `409 LEDGER_KEY_CONFLICT`. Two concurrent first posts of one key meet at the unique index
//! `(postingKey, line)`: the loser's transaction rolls back and the route runs once more, finding
//! the winner.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_model::ledger as names;
use core_query::engine::Fresh;
use core_settings::api::RequestHead;
use kn_jsonapi::{ErrorObject, Source};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use sqlx::QueryBuilder;
use uuid::Uuid;

use super::{Finished, Kind, Operation, RouteRunner, Style, failure, posting_stamps, refusal, run};
use crate::error::{ApiError, Context};
use crate::records::{self, AtomicCall, Gate, RecordsState, ToolOperation, context, db_error};

/// `/{slug}/api/{collection}/_postings`.
pub const POSTINGS: &str = "/{slug}/api/{collection}/_postings";
/// `/{slug}/api/{collection}/_reversals`.
pub const REVERSALS: &str = "/{slug}/api/{collection}/_reversals";

/// `409`: the same posting key with other content (R14).
pub const KEY_CONFLICT: &str = "LEDGER_KEY_CONFLICT";
/// `409`: the group was reversed already (R17).
pub const ALREADY_REVERSED: &str = "LEDGER_ALREADY_REVERSED";

/// One entry to post.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The entry's attributes.
    pub attributes: Value,
    /// Its to-one relationships, by field name.
    pub relationships: Option<Map<String, Value>>,
    /// The entry it reverses (R16), for a contra entry.
    pub reverses: Option<Uuid>,
}

/// What a route answers: the resource type and the reversed group of a reversal.
struct Kind2<'a> {
    resource: &'static str,
    reversed: Option<&'a str>,
}

fn payload(detail: &str, pointer: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.to_owned()))
}

fn required(code: &str, detail: &str, pointer: &str) -> ApiError {
    ApiError::of(
        ErrorObject::new(StatusCode::BAD_REQUEST, code, detail)
            .with_title(crate::error::VALIDATION_TITLE)
            .with_source(Source::Pointer(pointer.to_owned())),
    )
}

/// The `data.attributes` of a request document of `resource` type.
fn attributes_of(bytes: &Bytes, resource: &str) -> Result<Map<String, Value>, ApiError> {
    let document: Value = serde_json::from_slice(bytes)
        .map_err(|_| ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_json", &[]))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| payload("The request has a data object", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(resource) {
        return Err(ApiError::worded(
            StatusCode::CONFLICT,
            "TYPE_CONFLICT",
            &[
                ("sent", data.get("type").and_then(Value::as_str).unwrap_or_default()),
                ("expected", resource),
            ],
        )
        .with_source(Source::Pointer("/data/type".to_owned())));
    }
    data.get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| payload("The request has data.attributes", "/data/attributes"))
}

/// The `postingKey` attribute of a posting or reversal (R10).
///
/// # Errors
/// `400` when it is missing or not 1 to 100 characters.
pub fn posting_key(attributes: &Map<String, Value>) -> Result<String, ApiError> {
    match attributes.get("postingKey") {
        None | Some(Value::Null) => Err(required(
            "required",
            "A posting has a postingKey",
            "/data/attributes/postingKey",
        )),
        Some(Value::String(key)) if (1..=100).contains(&key.chars().count()) => Ok(key.clone()),
        Some(_) => Err(required(
            "pattern",
            "postingKey is a string of 1 to 100 characters",
            "/data/attributes/postingKey",
        )),
    }
}

/// `entry`'s pointers, which an atomic request places under `/atomic:operations/<i>`, as the
/// posting's own: `/data/attributes/entries/<i>/...` (R10).
fn entry_pointers(error: ApiError, operations: usize) -> ApiError {
    let status = error.status();
    let objects = error
        .error_objects()
        .iter()
        .cloned()
        .map(|mut object| {
            if let Some(Source::Pointer(pointer)) = object.source().cloned() {
                let mapped = pointer
                    .strip_prefix("/atomic:operations/")
                    .and_then(|rest| {
                        let (index, rest) = rest.split_once('/').unwrap_or((rest, ""));
                        let index: usize = index.parse().ok().filter(|i| *i < operations)?;
                        Some(match rest.strip_prefix("data/") {
                            Some(rest) => format!("/data/attributes/entries/{index}/{rest}"),
                            None if rest.is_empty() => format!("/data/attributes/entries/{index}"),
                            None => format!("/data/attributes/entries/{index}/{rest}"),
                        })
                    })
                    .unwrap_or(pointer);
                *object.source_mut() = Some(Source::Pointer(mapped));
            }
            object
        })
        .collect();
    ApiError::from_objects(status, objects)
}

/// `error`'s pointers, which a flow tool's group places under `/operations/<i>`, as the tool's own
/// input's: `/entries/<i>/...` (R10).
#[must_use]
pub fn tool_entry_pointers(error: ApiError, entries: usize) -> ApiError {
    let status = error.status();
    let objects = error
        .error_objects()
        .iter()
        .cloned()
        .map(|mut object| {
            if let Some(Source::Pointer(pointer)) = object.source().cloned() {
                let mapped = pointer
                    .strip_prefix("/operations/")
                    .and_then(|rest| {
                        let (index, rest) = rest.split_once('/').unwrap_or((rest, ""));
                        let index: usize = index.parse().ok().filter(|i| *i < entries)?;
                        let rest = rest.strip_prefix("data/").unwrap_or(rest);
                        Some(if rest.is_empty() {
                            format!("/entries/{index}")
                        } else {
                            format!("/entries/{index}/{rest}")
                        })
                    })
                    .unwrap_or(pointer);
                *object.source_mut() = Some(Source::Pointer(mapped));
            }
            object
        })
        .collect();
    ApiError::from_objects(status, objects)
}

/// The entry ids as the wire ids of the ledger collection (kn-dev spec p10/09 R14).
fn wired(collection: &core_model::Collection, ids: &[String]) -> Vec<String> {
    ids.iter()
        .map(|id| collection.prefixes.wire(collection.name(), id))
        .collect()
}

/// The route's resource, `id` the group, as `POST` serves it.
fn resource(kind: &Kind2<'_>, group: &str, key: &str, ids: &[String]) -> Value {
    let mut attributes = Map::from_iter([
        ("postingKey".to_owned(), json!(key)),
        ("entryIds".to_owned(), json!(ids)),
    ]);
    if let Some(reversed) = kind.reversed {
        attributes.insert("group".to_owned(), json!(reversed));
    }
    json!({ "type": kind.resource, "id": group, "attributes": attributes })
}

/// The group at the caller's node under `key`, if any: its id, hash and entry ids in line order.
async fn existing(
    tx: &mut kn_db::TenantTx<'_>,
    collection: &core_model::Collection,
    key: &str,
) -> Result<Option<(String, String, Vec<String>)>, ApiError> {
    let column = |name: &str| {
        collection
            .field(name)
            .map(|f| f.column.clone())
            .ok_or_else(|| ApiError::internal(&format!("ledger field {name} is missing")))
    };
    let (group, hash, line, posting) = (
        column(names::ENTRY_GROUP)?,
        column(names::ENTRY_GROUP_HASH)?,
        column(names::LINE)?,
        column(names::POSTING_KEY)?,
    );
    let table = tx
        .user_table(collection.name())
        .map_err(|e| ApiError::internal(&e))?
        .quoted();
    let mut qb = QueryBuilder::new(format!(
        "SELECT id::text, \"{group}\", \"{hash}\" FROM {table} WHERE \"tenant_id\" = "
    ));
    qb.push_bind(tx.tenant().as_uuid());
    qb.push(" AND org_node_id = ");
    qb.push_bind(tx.node());
    qb.push(" AND ");
    qb.push(format!("\"{posting}\" = "));
    qb.push_bind(key.to_owned());
    qb.push(format!(" ORDER BY \"{line}\""));
    let rows: Vec<(String, Option<String>, Option<String>)> = qb
        .build_query_as()
        .fetch_all(tx.conn())
        .await
        .map_err(|e| db_error(kn_db::DbError::from(e)))?;
    let Some((_, group, hash)) = rows.first().cloned() else {
        return Ok(None);
    };
    Ok(Some((
        group.unwrap_or_default(),
        hash.unwrap_or_default(),
        rows.into_iter().map(|(id, ..)| id).collect(),
    )))
}

fn key_conflict(key: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        KEY_CONFLICT,
        "The posting key was used for a posting with other content",
    )
    .with_source(Source::Pointer("/data/attributes/postingKey".to_owned()))
    .with_meta(Map::from_iter([("group".to_owned(), json!(key))]))
}

/// A posting's operations, ready to run: one `add` per entry, and the stamps that make them a group.
#[derive(Debug)]
pub struct Prepared {
    /// One `add` per entry, in line order, each carrying the posting key.
    pub operations: Vec<Operation>,
    /// The ledger stamp of each operation, by index (R10).
    pub stamps: BTreeMap<usize, core_metadata::EntryStamp>,
    /// The posting's content hash (R14).
    pub hash: String,
    /// The new group's id.
    pub group: String,
}

/// The atomic request for `entries` of `collection` under `key` (R10): the operations, the new
/// group's stamps and the content hash a replay compares.
#[must_use]
pub fn prepare(
    collection: &str,
    key: &str,
    entries: &[Entry],
    session: &core_metadata::extensions::WriteSession,
) -> Prepared {
    let operations: Vec<Operation> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| Operation {
            index,
            kind: Kind::Add,
            collection: collection.to_owned(),
            target: None,
            by_ref: false,
            declares: None,
            attributes: Some(entry.attributes.clone()),
            relationships: entry.relationships.clone(),
            if_match: None,
            posting_key: Some(key.to_owned()),
            reverses: entry.reverses,
            uses: Vec::new(),
        })
        .collect();
    let stamps = posting_stamps(&operations, session);
    let hash = stamps.get(&0).map(|s| s.hash.clone()).unwrap_or_default();
    let group = stamps.get(&0).map(|s| s.group.to_string()).unwrap_or_default();
    Prepared {
        operations,
        stamps,
        hash,
        group,
    }
}

/// A group as stored: its id and its entries' ids in line order.
#[derive(Debug)]
pub struct Posted {
    /// The `entryGroup`.
    pub group: String,
    /// The entry ids, in line order.
    pub ids: Vec<String>,
}

/// The group already posted under `key` at the caller's node, when it holds `hash` (R14: a replay
/// answers it and emits nothing).
///
/// # Errors
/// `409 LEDGER_KEY_CONFLICT` when the key holds a group with other content.
pub async fn replay(
    tx: &mut kn_db::TenantTx<'_>,
    collection: &core_model::Collection,
    key: &str,
    hash: &str,
) -> Result<Option<Posted>, ApiError> {
    let Some((group, stored, ids)) = existing(tx, collection, key).await? else {
        return Ok(None);
    };
    if stored != hash {
        return Err(key_conflict(key));
    }
    Ok(Some(Posted { group, ids }))
}

/// Posts `entries` of `collection` as one group under `key` (R10, R14); `kind` names the resource.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)] // the request's steps in order, as the atomic route's
async fn post<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    slug: &str,
    collection: &str,
    key: &str,
    entries: &[Entry],
    kind: &Kind2<'_>,
) -> Result<Response, ApiError> {
    let identity = state.gate.identify(head).await?;
    if state.gate.is_guest(&identity) {
        return Err(ApiError::no_credential());
    }
    let scope = state.gate.scope(&identity);
    let view = state
        .settings
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let limits = super::Limits::of(&view);
    if entries.len() > limits.operations {
        return Err(required(
            "maxItems",
            &format!("A posting holds at most {} entries", limits.operations),
            "/data/attributes/entries",
        ));
    }
    let ready = records::tool_ready(state, &identity).await?;
    let session = core_metadata::extensions::WriteSession::new();
    let Prepared {
        operations,
        stamps,
        hash,
        ..
    } = prepare(collection, key, entries, &session);
    let mut tx = state
        .db
        .begin_tenant(&scope, state.gate.binding(&identity))
        .await
        .map_err(db_error)?;
    let resolved = state
        .engine
        .resolve(&mut tx, collection, Fresh::Registry)
        .await
        .map_err(ApiError::from)?;
    if resolved.collection.ledger.is_none() {
        tx.rollback().await.ok();
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            format!("Collection '{collection}' is not a ledger"),
        ));
    }
    // R14: the key's rows at the caller's node.
    if let Some(posted) = replay(&mut tx, &resolved.collection, key, &hash).await? {
        tx.rollback().await.ok();
        let document = json!({ "data": resource(kind, &posted.group, key, &wired(&resolved.collection, &posted.ids)) });
        return Ok(ctx.document(StatusCode::OK, &document));
    }
    let mut runner = RouteRunner {
        state,
        identity: &identity,
        ready: &ready,
        tx: &mut tx,
        slug,
        request_id: &ctx.request_id,
        user_agent: head.headers.get(header::USER_AGENT),
        session: &session,
        pending: Vec::new(),
        stamps: &stamps,
    };
    let finished = match run(&operations, limits, &mut runner).await {
        Ok(finished) => finished,
        Err(super::Aborted::Fault { index, error }) => {
            drop(runner);
            tx.rollback().await.ok();
            let located = operations
                .iter()
                .find(|o| o.index == index)
                .map_or(error.clone(), |o| super::locate(o, error, Style::Document));
            return Err(entry_pointers(located, operations.len()));
        }
        Err(super::Aborted::TooLarge { limit }) => {
            drop(runner);
            tx.rollback().await.ok();
            return Err(super::too_large(limit));
        }
    };
    let pending = std::mem::take(&mut runner.pending);
    drop(runner);
    let Finished {
        ids, failed, touched, ..
    } = finished;
    if let Some(error) = failure(&operations, failed, Style::Document) {
        tx.rollback().await.ok();
        return Err(entry_pointers(error, operations.len()));
    }
    if let Err(refused) = records::run_group_checks(state, &mut tx, &touched).await {
        tx.rollback().await.ok();
        return Err(entry_pointers(
            refusal(refused, &operations, Style::Document),
            operations.len(),
        ));
    }
    let group = stamps.get(&0).map(|s| s.group.to_string()).unwrap_or_default();
    let ids: Vec<String> = ids.into_iter().flatten().collect();
    let receipts = state
        .engine
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    for receipt in &receipts {
        if let Err(error) = state.dispatcher.echo(receipt).await {
            tracing::warn!(%error, "local echo of a ledger posting failed");
        }
    }
    let document = json!({ "data": resource(kind, &group, key, &wired(&resolved.collection, &ids)) });
    let mut response = ctx.document(StatusCode::CREATED, &document);
    if let Ok(location) = HeaderValue::from_str(&format!("/{slug}/api/{collection}?filter[entryGroup]={group}")) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Whether `error` is a race on the key's unique index: the route runs once more.
fn raced(error: &ApiError) -> bool {
    error.error_objects().iter().any(|object| {
        matches!(object.code(), "UNIQUE_VIOLATION" | "unique")
            && matches!(object.source(), Some(Source::Pointer(p)) if p.ends_with("/postingKey") || p.ends_with("/line"))
    })
}

fn finish(ctx: &Context, mut response: Response) -> Response {
    if let Ok(id) = HeaderValue::from_str(ctx.request_id.as_str()) {
        response.headers_mut().insert(kn_service::REQUEST_ID_HEADER, id);
    }
    response
}

/// The entries of a posting's `entries` attribute (R10): each an object of attributes, or a
/// resource-shaped `{attributes, relationships}`.
///
/// # Errors
/// `400` for a missing, empty or malformed list.
pub fn entries_of(attributes: &Map<String, Value>) -> Result<Vec<Entry>, ApiError> {
    let entries = attributes
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| required("required", "A posting has entries", "/data/attributes/entries"))?
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let object = entry
                .as_object()
                .ok_or_else(|| payload("An entry is an object", &format!("/data/attributes/entries/{i}")))?;
            // An entry is its attributes, or a resource-shaped {attributes, relationships}.
            let resourced = object.get("attributes").is_some_and(Value::is_object)
                && object
                    .keys()
                    .all(|k| matches!(k.as_str(), "attributes" | "relationships"));
            Ok(if resourced {
                Entry {
                    attributes: object.get("attributes").cloned().unwrap_or(Value::Null),
                    relationships: object.get("relationships").and_then(Value::as_object).cloned(),
                    reverses: None,
                }
            } else {
                Entry {
                    attributes: entry.clone(),
                    relationships: None,
                    reverses: None,
                }
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    if entries.is_empty() {
        return Err(required(
            "minItems",
            "A posting has entries",
            "/data/attributes/entries",
        ));
    }
    Ok(entries)
}

/// `POST /{slug}/api/{collection}/_postings` (R10).
pub async fn postings<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, collection)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let outcome = async {
        let caller = state.gate.identify(&head).await?;
        if state.gate.subject(&caller).is_none() {
            return Err(ApiError::no_credential());
        }
        let attributes = attributes_of(&bytes, "ledger-postings")?;
        let key = posting_key(&attributes)?;
        let entries = entries_of(&attributes)?;
        let kind = Kind2 {
            resource: "ledger-postings",
            reversed: None,
        };
        let mut result = post(&state, &ctx, &head, &slug, &collection, &key, &entries, &kind).await;
        if result.as_ref().err().is_some_and(raced) {
            result = post(&state, &ctx, &head, &slug, &collection, &key, &entries, &kind).await;
        }
        result
    }
    .await;
    finish(
        &ctx,
        match outcome {
            Ok(response) => response,
            Err(error) => ctx.error(error),
        },
    )
}

/// `-<amount>` or `<amount>` without its sign (R16).
fn negated(amount: &str) -> String {
    amount
        .strip_prefix('-')
        .map_or_else(|| format!("-{amount}"), str::to_owned)
}

/// The contra entry of one served entry resource (R16): the same non-system fields, the amount
/// negated, `reverses` the entry.
fn contra(
    collection: &core_model::Collection,
    resource: &Value,
    date: Option<&str>,
    reason: Option<&str>,
) -> Option<Entry> {
    let ledger = collection.ledger.as_ref()?;
    let served = resource.get("attributes")?.as_object()?;
    let mut attributes = Map::new();
    for (name, value) in served {
        let Some(field) = collection.field(name) else { continue };
        if field.audit
            || field.spec.system_maintained
            || field.spec.formula.is_some()
            || field.spec.rollup.is_some()
            || field.spec.auto_number.is_some()
            || value.is_null()
        {
            continue;
        }
        attributes.insert(name.clone(), value.clone());
    }
    let amount = attributes.get_mut(&ledger.amount)?;
    match amount {
        Value::String(text) => *text = negated(text),
        Value::Object(map) => {
            let text = map.get("amount")?.as_str()?.to_owned();
            map.insert("amount".to_owned(), json!(negated(&text)));
        }
        _ => return None,
    }
    if let Some(date) = date {
        attributes.insert(ledger.effective_date.clone(), json!(date));
    }
    if let Some(reason) = reason
        && collection.field("reason").is_some()
    {
        attributes.insert("reason".to_owned(), json!(reason));
    }
    let relationships: Map<String, Value> = resource
        .get("relationships")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, relationship)| {
            name.as_str() != names::REVERSES
                && collection.field(name).is_some_and(|f| f.relationship().is_some())
                && relationship.get("data").is_some_and(|d| !d.is_null())
        })
        .map(|(name, relationship)| (name.clone(), json!({ "data": relationship["data"] })))
        .collect();
    Some(Entry {
        attributes: Value::Object(attributes),
        relationships: (!relationships.is_empty()).then_some(relationships),
        reverses: resource
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| collection.prefixes.stored(collection.name(), id).ok()),
    })
}

/// The `409 LEDGER_ALREADY_REVERSED` for a group whose first entry `found` (a contra entry as
/// served) already reverses (R17); `meta.group` names the reversing group.
#[must_use]
pub fn already_reversed(found: &Value) -> ApiError {
    let by = found
        .pointer(&format!("/attributes/{}", names::ENTRY_GROUP))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    ApiError::new(StatusCode::CONFLICT, ALREADY_REVERSED, "The group was reversed already")
        .with_meta(Map::from_iter([("group".to_owned(), json!(by))]))
}

/// The contra entries of the served entries `originals` of one group, in order (R16).
///
/// # Errors
/// `500` when an entry cannot be negated (a ledger without an amount).
pub fn contra_entries(
    collection: &core_model::Collection,
    originals: &[Value],
    date: Option<&str>,
    reason: Option<&str>,
) -> Result<Vec<Entry>, ApiError> {
    originals
        .iter()
        .map(|o| contra(collection, o, date, reason))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| ApiError::internal(&"a ledger entry could not be reversed"))
}

/// `POST /{slug}/api/{collection}/_reversals` (R16-R18): the whole group, once, as contra entries.
pub async fn reversals<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, collection)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let outcome = async {
        let caller = state.gate.identify(&head).await?;
        if state.gate.subject(&caller).is_none() {
            return Err(ApiError::no_credential());
        }
        let attributes = attributes_of(&bytes, "ledger-reversals")?;
        let key = posting_key(&attributes)?;
        let group = attributes
            .get("group")
            .and_then(Value::as_str)
            .filter(|g| Uuid::parse_str(g).is_ok())
            .ok_or_else(|| {
                required(
                    "required",
                    "A reversal names the group to reverse",
                    "/data/attributes/group",
                )
            })?
            .to_owned();
        let date = attributes
            .get("effectiveDate")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let reason = attributes.get("reason").and_then(Value::as_str).map(str::to_owned);
        // The group, read as the caller (profile, field security, reach): a group the caller
        // cannot read is missing.
        let identity = state.gate.identify(&head).await?;
        if state.gate.is_guest(&identity) {
            return Err(ApiError::no_credential());
        }
        let scope = state.gate.scope(&identity);
        let ready = records::tool_ready(&state, &identity).await?;
        let session = core_metadata::extensions::WriteSession::new();
        let mut tx = state
            .db
            .begin_tenant(&scope, state.gate.binding(&identity))
            .await
            .map_err(db_error)?;
        let resolved = state
            .engine
            .resolve(&mut tx, &collection, Fresh::Registry)
            .await
            .map_err(ApiError::from)?;
        if resolved.collection.ledger.is_none() {
            tx.rollback().await.ok();
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                format!("Collection '{collection}' is not a ledger"),
            ));
        }
        let read = |params: Vec<(String, String)>| ToolOperation::List(params);
        let call = |operation: ToolOperation| AtomicCall {
            slug: &slug,
            collection: &collection,
            operation,
            if_match: None,
            request_id: ctx.request_id.clone(),
            user_agent: head.headers.get(header::USER_AGENT),
            session: &session,
        };
        let page = records::read_call(
            &state,
            &identity,
            &ready,
            &mut tx,
            &call(read(vec![
                (format!("filter[{}]", names::ENTRY_GROUP), group.clone()),
                ("sort".to_owned(), names::LINE.to_owned()),
                ("page[size]".to_owned(), "200".to_owned()),
            ])),
        )
        .await;
        let page = match page {
            Ok(answer) => answer.document.unwrap_or(Value::Null),
            Err(error) => {
                tx.rollback().await.ok();
                return Err(error);
            }
        };
        let originals = page.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        if originals.is_empty() {
            tx.rollback().await.ok();
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                format!("Group '{group}' not found in collection '{collection}'"),
            ));
        }
        // R17: once. The first entry's reversal stands for the group's.
        if let Some(first) = originals.first().and_then(|o| o.get("id")).and_then(Value::as_str) {
            let already = records::read_call(
                &state,
                &identity,
                &ready,
                &mut tx,
                &call(read(vec![
                    (format!("filter[{}]", names::REVERSES), first.to_owned()),
                    ("page[size]".to_owned(), "1".to_owned()),
                ])),
            )
            .await;
            let found = already
                .map(|a| {
                    a.document
                        .and_then(|d| d.get("data").and_then(Value::as_array).and_then(|d| d.first().cloned()))
                })
                .unwrap_or(None);
            if let Some(found) = found {
                tx.rollback().await.ok();
                return Err(already_reversed(&found));
            }
        }
        tx.rollback().await.ok();
        let entries = contra_entries(&resolved.collection, &originals, date.as_deref(), reason.as_deref())?;
        let kind = Kind2 {
            resource: "ledger-reversals",
            reversed: Some(&group),
        };
        let mut result = post(&state, &ctx, &head, &slug, &collection, &key, &entries, &kind).await;
        let reversed_race = |e: &ApiError| {
            e.error_objects().iter().any(|o| {
                matches!(o.code(), "UNIQUE_VIOLATION" | "unique")
                    && matches!(o.source(), Some(Source::Pointer(p)) if p.ends_with("/reverses"))
            })
        };
        if result.as_ref().err().is_some_and(reversed_race) {
            return Err(
                ApiError::new(StatusCode::CONFLICT, ALREADY_REVERSED, "The group was reversed already")
                    .with_meta(Map::from_iter([("group".to_owned(), json!(group))])),
            );
        }
        if result.as_ref().err().is_some_and(raced) {
            result = post(&state, &ctx, &head, &slug, &collection, &key, &entries, &kind).await;
        }
        result
    }
    .await;
    finish(
        &ctx,
        match outcome {
            Ok(response) => response,
            Err(error) => ctx.error(error),
        },
    )
}

/// The entries of one group by id, for a caller that has a map from entry id to line (tests).
#[allow(dead_code)]
fn by_line(entries: &[Value]) -> BTreeMap<String, usize> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| Some((e.get("id")?.as_str()?.to_owned(), i)))
        .collect()
}
