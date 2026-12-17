//! A module publishes its own event (kn-dev spec p4/05 C22, C23): `POST
//! /{slug}/api/module-events`, as its install's `SERVICE` principal on its principal token.
//!
//! The checks run in the spec's order, so a caller learns nothing a later check guards: (1) the
//! caller is an install's principal, else `403 FORBIDDEN`; (2) the install is `active`, else `409
//! MODULE_NOT_ACTIVE` (kn-protocol's contract; the spec's text said `403`); (3) `eventType` names an
//! entry of the tenant's `event-types` catalog that the install's module owns, else `403
//! EVENT_TYPE_NOT_OWNED`, the same answer for an unknown name; (4) the body ([`checked`]), then the
//! named run (C23); (5) the install's publish rate. Then one `TenantTx` enqueues the event on the
//! outbox for `kelta.event.<tenantId>.<eventType>` (rule 8) and commits: the answer is `201` once
//! the outbox row is committed, and nothing else is stored. No module reaches NATS.
//!
//! A repeat with the same `data.id` enqueues the same event id again: the stream's duplicate
//! window drops it, a flow starts once per `(flow, triggerEvent)` and each subscriber's delivery id
//! is the same, so a module may retry a lost answer.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::routes::NONE;
use core_authz::error::{ApiError, document, enveloped};
use core_authz::package_apply;
use jiff::{SignedDuration, Timestamp};
use kn_db::TenantTx;
use kn_nats::PlatformEvent;
use kn_outbox::{OutboxMessage, PartitionKey, Subject};
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::{self as versions, ModulesState};
use crate::installs::store::{self, Budget};
use crate::status::Status;

/// The resource type of a published event.
pub const EVENTS: &str = "module-events";

/// The route.
pub const PATH: &str = "/{slug}/api/module-events";

/// The largest serialized `payload`, in bytes.
pub const MAX_PAYLOAD_BYTES: &str = "modules.events.max-payload-bytes";

/// Every event's payload cap; `0` is the server's own (spec p1/05).
pub const EVENTS_MAX_PAYLOAD_BYTES: &str = "events.max-payload-bytes";

/// C25: a module event's payload cap, at most `events.max-payload-bytes` when that is set. The
/// cross-check is made here, at use, so a later change of either setting cannot let one through.
pub fn payload_limit(modules: u64, events: u64) -> u64 {
    if events == 0 { modules } else { modules.min(events) }
}

/// The install's publish rate.
pub const MAX_PER_MINUTE: &str = "modules.events.publish-max-per-minute";

/// How far ahead of now an `occurredAt` may be.
pub const AHEAD: SignedDuration = SignedDuration::from_mins(5);

/// `403 EVENT_TYPE_NOT_OWNED`.
pub const NOT_OWNED: &str = "EVENT_TYPE_NOT_OWNED";

/// `422 EVENT_PAYLOAD_INVALID`.
pub const PAYLOAD_INVALID: &str = "EVENT_PAYLOAD_INVALID";

/// `409 MODULE_NOT_ACTIVE`.
pub const NOT_ACTIVE: &str = "MODULE_NOT_ACTIVE";

/// The run relationship's resource type.
pub const RUNS: &str = "flow-runs";

/// The `orgNode` relationship's resource type (kn-dev spec p9/06 R48).
pub const NODES: &str = "org-nodes";

/// A pattern's backtracking budget, as the catalogs check their own schemas.
const BACKTRACK_LIMIT: usize = 1_000_000;

const ENTRY: &str = "SELECT owner, input_schema FROM event_type WHERE tenant_id = $1 AND name = $2";

const ROOT: &str = "SELECT COALESCE(root_run_id, id) FROM flow_run WHERE tenant_id = $1 AND id = $2";

const NODE: &str = "SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2)";

/// Adds the route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes.post_api(PATH, &NONE, enveloped(publish_route))
}

/// The body as given: only its shape is checked here; the values are [`checked`] at step (4).
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    /// `data.id`, as given.
    pub id: Option<Value>,
    /// `eventType`.
    pub event_type: String,
    /// `payload`.
    pub payload: Value,
    /// `occurredAt`, as given.
    pub occurred_at: Option<Value>,
    /// The `run` relationship's id, as given.
    pub run: Option<Value>,
    /// The `orgNode` relationship's id, as given (kn-dev spec p9/06 R48).
    pub org_node: Option<Value>,
}

/// The body once step (4) passed, without the run (read in the transaction).
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    /// The event id.
    pub id: Uuid,
    /// `timestamp`.
    pub occurred_at: Timestamp,
    /// The named run, not yet looked up.
    pub run: Option<Uuid>,
    /// The named node, not yet looked up (kn-dev spec p9/06 R48); `None` is the root.
    pub org_node: Option<Uuid>,
}

/// What the catalog says of `eventType`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// `owner`.
    pub owner: Option<String>,
    /// `inputSchema`.
    pub input_schema: Option<Value>,
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn constraint(code: &str, detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, code, detail, pointer)
}

fn unknown<'a>(object: &'a Map<String, Value>, allowed: &[&str]) -> Option<&'a str> {
    object
        .keys()
        .map(String::as_str)
        .find(|member| !allowed.contains(member))
}

fn token(member: &str) -> String {
    member.replace('~', "~0").replace('/', "~1")
}

/// The body's shape: a JSON:API document of one `module-events` resource with `eventType` (a
/// string) and `payload`. Anything else is `400 INVALID_PAYLOAD`.
///
/// # Errors
/// The malformed member's.
pub fn parse(bytes: &[u8]) -> Result<Raw, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let top = body
        .as_object()
        .ok_or_else(|| invalid("The body is not a JSON:API document", ""))?;
    if let Some(member) = unknown(top, &["data"]) {
        return Err(invalid(
            "A module event takes data only",
            &format!("/{}", token(member)),
        ));
    }
    let data = top
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(EVENTS) {
        return Err(invalid(&format!("The type must be {EVENTS}"), "/data/type"));
    }
    if let Some(member) = unknown(data, &["type", "id", "attributes", "relationships"]) {
        return Err(invalid(
            "A module event takes a type, an id, attributes and relationships only",
            &format!("/data/{}", token(member)),
        ));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A module event needs attributes", "/data/attributes"))?;
    if let Some(member) = unknown(attributes, &["eventType", "payload", "occurredAt"]) {
        return Err(invalid(
            "A module event takes eventType, payload and occurredAt only",
            &format!("/data/attributes/{}", token(member)),
        ));
    }
    let event_type = attributes
        .get("eventType")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("eventType is an event type's name", "/data/attributes/eventType"))?;
    let payload = attributes
        .get("payload")
        .ok_or_else(|| invalid("A module event needs a payload", "/data/attributes/payload"))?;
    let (run, org_node) = match data.get("relationships") {
        None => (None, None),
        Some(Value::Object(relationships)) => {
            if let Some(member) = unknown(relationships, &["run", "orgNode"]) {
                return Err(invalid(
                    "A module event takes the run and orgNode relationships only",
                    &format!("/data/relationships/{}", token(member)),
                ));
            }
            (
                linkage(relationships, "run", RUNS)?,
                linkage(relationships, "orgNode", NODES)?,
            )
        }
        Some(_) => return Err(invalid("relationships is an object", "/data/relationships")),
    };
    Ok(Raw {
        id: data.get("id").cloned(),
        event_type: event_type.to_owned(),
        payload: payload.clone(),
        occurred_at: attributes.get("occurredAt").cloned(),
        run,
        org_node,
    })
}

/// The id of the to-one relationship `name` of resource type `kind`, as given; absent is `None`.
fn linkage(relationships: &Map<String, Value>, name: &str, kind: &str) -> Result<Option<Value>, ApiError> {
    let Some(relationship) = relationships.get(name) else {
        return Ok(None);
    };
    let linkage = relationship
        .get("data")
        .and_then(Value::as_object)
        .filter(|d| d.get("type").and_then(Value::as_str) == Some(kind))
        .ok_or_else(|| {
            invalid(
                &format!("{name} is a {kind} resource identifier"),
                &format!("/data/relationships/{name}"),
            )
        })?;
    Ok(Some(linkage.get("id").cloned().unwrap_or(Value::Null)))
}

/// Step (3): whether the entry is the install's module's own. An unknown name and another
/// owner's answer alike.
///
/// # Errors
/// `403 EVENT_TYPE_NOT_OWNED`.
pub fn owned(entry: Option<&Entry>, module_id: &str) -> Result<(), ApiError> {
    let owner = format!("module:{module_id}");
    if entry.and_then(|e| e.owner.as_deref()) == Some(owner.as_str()) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        NOT_OWNED,
        "This module does not own the event type",
    ))
}

/// Step (4), in order: the id, `occurredAt`, the run reference's form, the payload's size, the
/// payload against the entry's `inputSchema`.
///
/// # Errors
/// The first failing check's.
pub fn checked(raw: &Raw, entry: &Entry, max_bytes: u64, now: Timestamp) -> Result<Checked, ApiError> {
    checked_with_prefixes(raw, entry, max_bytes, now, &core_model::Prefixes::default())
}

fn checked_with_prefixes(
    raw: &Raw,
    entry: &Entry,
    max_bytes: u64,
    now: Timestamp,
    prefixes: &core_model::Prefixes,
) -> Result<Checked, ApiError> {
    let id = match &raw.id {
        None => Uuid::now_v7(),
        Some(Value::String(text)) => {
            Uuid::try_parse(text).map_err(|_| constraint("format", "id is a UUID", "/data/id"))?
        }
        Some(_) => return Err(constraint("format", "id is a UUID", "/data/id")),
    };
    let occurred_at = match &raw.occurred_at {
        None => now,
        Some(value) => {
            let at = value
                .as_str()
                .and_then(|text| text.parse::<Timestamp>().ok())
                .ok_or_else(|| {
                    constraint(
                        "format",
                        "occurredAt is an RFC 3339 time",
                        "/data/attributes/occurredAt",
                    )
                })?;
            if at > now.saturating_add(AHEAD).unwrap_or(now) {
                return Err(constraint(
                    "maxValue",
                    "occurredAt is at most 5 minutes ahead",
                    "/data/attributes/occurredAt",
                ));
            }
            at
        }
    };
    let run = match &raw.run {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .and_then(|text| prefixes.stored(RUNS, text).ok().or_else(|| Uuid::try_parse(text).ok()))
                .ok_or_else(reference)?,
        ),
    };
    let org_node = match &raw.org_node {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .and_then(|text| prefixes.stored(NODES, text).ok().or_else(|| Uuid::try_parse(text).ok()))
                .ok_or_else(node_reference)?,
        ),
    };
    let size = serde_json::to_vec(&raw.payload).map_or(usize::MAX, |bytes| bytes.len());
    if u64::try_from(size).unwrap_or(u64::MAX) > max_bytes {
        return Err(
            constraint("maxBytes", "The payload is too large", "/data/attributes/payload")
                .with_meta(core_authz::error::meta(&[("maxBytes", json!(max_bytes))])),
        );
    }
    if let Some(schema) = &entry.input_schema
        && let Some(violation) = core_catalogs::json_schema::validate(schema, &raw.payload, BACKTRACK_LIMIT)
            .into_iter()
            .next()
    {
        return Err(ApiError::at(
            StatusCode::UNPROCESSABLE_ENTITY,
            PAYLOAD_INVALID,
            "The event payload does not match the event type's input schema",
            &format!("/data/attributes/payload{}", violation.path),
        )
        .with_meta(core_authz::error::meta(&[("constraint", json!(violation.code))])));
    }
    Ok(Checked {
        id,
        occurred_at,
        run,
        org_node,
    })
}

fn node_reference() -> ApiError {
    constraint(
        "reference",
        "orgNode is one of the tenant's org nodes",
        "/data/relationships/orgNode",
    )
}

fn reference() -> ApiError {
    constraint(
        "reference",
        "run is one of the tenant's flow runs",
        "/data/relationships/run",
    )
}

/// C23: the event's `correlationId`, the named run's root run id, else the request's id.
fn correlation(root: Option<Uuid>, request_id: &RequestId) -> String {
    root.map_or_else(|| request_id.as_str().to_owned(), |root| root.to_string())
}

/// The outbox message of `event` for `tenant`: on `kelta.event.<tenantId>.<eventType>`, its
/// `Nats-Msg-Id` the event id, its row's org node the envelope's (kn-dev spec p9/06 R37).
///
/// # Errors
/// A subject or an envelope the outbox refuses.
pub fn message(tenant: Uuid, event: &PlatformEvent<Value>) -> Result<OutboxMessage, String> {
    let subject = Subject::new(format!("kelta.event.{tenant}.{}", event.event_type)).map_err(|e| e.to_string())?;
    let bytes = event.to_bytes().map_err(|e| e.to_string())?;
    let key = PartitionKey::new([tenant.as_bytes().as_slice(), event.event_type.as_bytes()]);
    Ok(OutboxMessage::new(subject, bytes, key)
        .with_id(event.event_id)
        .with_org_node(event.org_node_id))
}

fn forbidden(detail: &str) -> ApiError {
    ApiError::forbidden(detail)
}

async fn entry_of(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Entry>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Option<String>, Option<Value>)> = sqlx::query_as(ENTRY)
        .bind(tenant)
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(|(owner, input_schema)| Entry { owner, input_schema }))
}

/// `POST /{slug}/api/module-events`.
async fn publish_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let raw = parse(&bytes)?;
    let platform = state.settings().platform();
    let max_bytes = payload_limit(
        platform.u64_or(MAX_PAYLOAD_BYTES, 65_536),
        platform.u64_or(EVENTS_MAX_PAYLOAD_BYTES, 0),
    );
    let max = platform.u64_or(MAX_PER_MINUTE, 600).clamp(1, 60_000);
    let principal = caller.principal.user_id;

    // (1) The caller is an install's service principal, on its principal token.
    if caller.amr != Some(Amr::Service) || caller.principal.user_type != core_identity_data::users::SERVICE {
        return Err(forbidden("Only a module install's principal publishes module events"));
    }
    let mut tx = state
        .db()
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:publish"))
        .await?;
    let Some(install) = store::by_principal(&mut tx, principal).await? else {
        return Err(forbidden("Only a module install's principal publishes module events"));
    };

    // (2) The install is active.
    if install.status != Status::Active.as_str() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            NOT_ACTIVE,
            "The module install is not active",
        ));
    }

    // (3) The module owns the entry.
    let entry = entry_of(&mut tx, &raw.event_type).await?;
    owned(entry.as_ref(), &install.module_id)?;
    let entry = entry.unwrap_or_default();

    // (4) The body, then the named run.
    let now = Timestamp::now();
    let prefixes = state.records.engine().pipeline().registry().prefixes();
    let body = checked_with_prefixes(&raw, &entry, max_bytes, now, prefixes)?;
    let tenant = tx.tenant().as_uuid();
    let root = match body.run {
        None => None,
        Some(run) => {
            let root: Option<Uuid> = sqlx::query_scalar(ROOT)
                .bind(tenant)
                .bind(run)
                .fetch_optional(tx.conn())
                .await
                .map_err(|e| versions::internal(&e))?;
            Some(root.ok_or_else(reference)?)
        }
    };
    // Kn-dev spec p9/06 R48: the node the event names, one of the tenant's, else the root. The
    // install's principal holds a root assignment, so any node passes.
    let node = match body.org_node {
        None => tenant,
        Some(node) => {
            let known: bool = sqlx::query_scalar(NODE)
                .bind(tenant)
                .bind(node)
                .fetch_one(tx.conn())
                .await
                .map_err(|e| versions::internal(&e))?;
            if !known {
                return Err(node_reference());
            }
            node
        }
    };

    // (5) The install's publish rate. A spent rate keeps its count.
    if let Err(left) = store::take_budget(&mut tx, install.id, Budget::EventPublish, max).await? {
        tx.commit().await?;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMIT_EXCEEDED",
            "The install's publish rate is spent",
        )
        .with_retry_after(left));
    }

    // Kn-dev spec p9/06 R36, R48: the envelope's `orgNodeId` is `node`, and so is the row's.
    let event = PlatformEvent {
        event_id: body.id,
        event_type: raw.event_type.clone(),
        tenant_id: Some(tenant),
        org_node_id: Some(node),
        correlation_id: Some(correlation(root, &request_id)),
        user_id: Some(principal),
        timestamp: body.occurred_at,
        payload: raw.payload,
    };
    let message = message(tenant, &event).map_err(|e| versions::internal(&e))?;
    let receipt = state
        .emitter
        .outbox()
        .enqueue(&mut tx, message)
        .await
        .map_err(|e| versions::internal(&e))?;
    versions::commit_tenant(&state, tx, vec![receipt]).await?;
    Ok(document(
        StatusCode::CREATED,
        json!({"data": {
            "type": EVENTS,
            "id": event.event_id,
            "attributes": {"eventType": event.event_type, "occurredAt": event.timestamp},
            "relationships": {"orgNode": {"data": {"type": NODES, "id": node}}},
        }}),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn raw(body: &Value) -> Raw {
        parse(&serde_json::to_vec(body).unwrap()).unwrap()
    }

    fn now() -> Timestamp {
        "2026-11-12T10:00:00Z".parse().unwrap()
    }

    fn schema() -> Entry {
        Entry {
            owner: Some("module:acc-billing".to_owned()),
            input_schema: Some(json!({
                "type": "object",
                "required": ["amount"],
                "properties": {"amount": {"type": "integer"}},
            })),
        }
    }

    /// C22 (3), (4): the owner check answers alike for an unknown name and another module's entry,
    /// and the body's checks run in order: the id, `occurredAt`, the run's form, the size, the
    /// schema. Each request below fails every later check too.
    #[test]
    fn checks_run_in_order() {
        let entry = schema();
        assert!(owned(Some(&entry), "acc-billing").is_ok());
        let other = owned(Some(&entry), "acc-ledger").unwrap_err();
        let unknown = owned(None, "acc-billing").unwrap_err();
        assert_eq!((other.status(), other.code()), (StatusCode::FORBIDDEN, NOT_OWNED));
        assert_eq!(other.errors(), unknown.errors());
        let unowned = owned(
            Some(&Entry {
                owner: None,
                input_schema: None,
            }),
            "acc-billing",
        );
        assert!(unowned.is_err(), "a distribution entry is no module's");

        let big = "x".repeat(64);
        let all_wrong = json!({"data": {
            "type": EVENTS, "id": "nope",
            "attributes": {"eventType": "acc-billing.paid", "payload": {"amount": big}, "occurredAt": "2026-11-12T11:00:00Z"},
            "relationships": {"run": {"data": {"type": RUNS, "id": "nope"}}},
        }});
        let pointer = |body: &Value| {
            let error = checked(&raw(body), &entry, 32, now()).unwrap_err();
            (
                error.status(),
                error.code().to_owned(),
                error.errors()[0]["source"]["pointer"].as_str().unwrap().to_owned(),
            )
        };
        assert_eq!(
            pointer(&all_wrong),
            (StatusCode::BAD_REQUEST, "format".to_owned(), "/data/id".to_owned())
        );
        let mut body = all_wrong.clone();
        body["data"].as_object_mut().unwrap().remove("id");
        assert_eq!(
            pointer(&body),
            (
                StatusCode::BAD_REQUEST,
                "maxValue".to_owned(),
                "/data/attributes/occurredAt".to_owned()
            )
        );
        body["data"]["attributes"]["occurredAt"] = json!("2026-11-12T10:04:59Z");
        assert_eq!(
            pointer(&body),
            (
                StatusCode::BAD_REQUEST,
                "reference".to_owned(),
                "/data/relationships/run".to_owned()
            )
        );
        body["data"]["relationships"]["run"]["data"]["id"] = json!(Uuid::now_v7());
        assert_eq!(
            pointer(&body),
            (
                StatusCode::BAD_REQUEST,
                "maxBytes".to_owned(),
                "/data/attributes/payload".to_owned()
            )
        );
        body["data"]["attributes"]["payload"] = json!({"amount": "7"});
        let error = checked(&raw(&body), &entry, 32, now()).unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (StatusCode::UNPROCESSABLE_ENTITY, PAYLOAD_INVALID)
        );
        assert_eq!(
            error.errors()[0]["source"]["pointer"],
            "/data/attributes/payload/amount"
        );
        assert_eq!(error.errors()[0]["meta"]["constraint"], "type");
        body["data"]["attributes"]["payload"] = json!({"amount": 7});
        let ok = checked(&raw(&body), &entry, 32, now()).unwrap();
        assert_eq!(ok.occurred_at, "2026-11-12T10:04:59Z".parse::<Timestamp>().unwrap());
    }

    /// C22: a given id is the event id, and the outbox row is on the entry's subject with that id
    /// as its `Nats-Msg-Id`, so a repeat is the same message.
    #[test]
    fn the_outbox_row_commits_with_the_answer() {
        let id = Uuid::now_v7();
        let tenant = Uuid::now_v7();
        let body = json!({"data": {"type": EVENTS, "id": id.to_string(), "attributes": {"eventType": "acc-billing.paid", "payload": {"amount": 1}}}});
        let ok = checked(&raw(&body), &schema(), 1024, now()).unwrap();
        assert_eq!((ok.id, ok.occurred_at, ok.run), (id, now(), None));
        let node = Uuid::now_v7();
        let event = PlatformEvent {
            event_id: ok.id,
            event_type: "acc-billing.paid".to_owned(),
            tenant_id: Some(tenant),
            org_node_id: Some(node),
            correlation_id: Some("req-1".to_owned()),
            user_id: Some(Uuid::now_v7()),
            timestamp: ok.occurred_at,
            payload: json!({"amount": 1}),
        };
        let one = message(tenant, &event).unwrap();
        let two = message(tenant, &event).unwrap();
        assert_eq!(one.subject.as_str(), format!("kelta.event.{tenant}.acc-billing.paid"));
        assert_eq!(one.id, id);
        assert_eq!(two.id, id, "a repeat is the same message");
        let envelope: Value = serde_json::from_slice(&one.payload).unwrap();
        assert_eq!(envelope["eventId"], id.to_string());
        assert_eq!(envelope["tenantId"], tenant.to_string());
        assert_eq!(envelope["orgNodeId"], node.to_string());
        assert_eq!(one.org_node, Some(node), "the row names the envelope's node");
        assert_eq!(envelope["timestamp"], "2026-11-12T10:00:00Z");
        let fresh = checked(
            &raw(&json!({"data": {"type": EVENTS, "attributes": {"eventType": "acc-billing.paid", "payload": {"amount": 1}}}})),
            &schema(),
            1024,
            now(),
        )
        .unwrap();
        assert_ne!(fresh.id, id, "no id: a new UUIDv7");
    }

    /// C25: the module cap never exceeds a set `events.max-payload-bytes`.
    #[test]
    fn the_payload_cap_is_the_lower_of_the_two() {
        assert_eq!(payload_limit(65_536, 0), 65_536);
        assert_eq!(payload_limit(65_536, 2_000), 2_000);
        assert_eq!(payload_limit(1_024, 2_000), 1_024);
    }

    /// C23: a named run's root is the `correlationId`; without one, the request's id.
    #[test]
    fn a_named_run_sets_the_correlation_id() {
        let request = RequestId::parse("req-7").unwrap();
        let root = Uuid::now_v7();
        assert_eq!(correlation(Some(root), &request), root.to_string());
        assert_eq!(correlation(None, &request), "req-7");
    }
}
