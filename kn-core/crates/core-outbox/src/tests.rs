#![allow(clippy::unwrap_used, clippy::expect_used)]

use kn_db::TenantScope;
use kn_outbox::testing::TestOutbox;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;

const TENANT: &str = "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a00";
const USER: &str = "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b00";
const RECORD: &str = "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101";

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

fn uuid(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn tenant() -> TenantId {
    TenantId::parse(TENANT).unwrap()
}

fn context() -> EventContext {
    EventContext {
        correlation_id: Some("019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0c01".into()),
        user_id: Some(uuid(USER)),
        org_node: None,
    }
}

fn write<'a>(change: RecordChange<'a>, withheld: &'a [String]) -> RecordWrite<'a> {
    RecordWrite {
        via: None,
        collection: "orders",
        record_id: uuid(RECORD),
        change,
        withheld,
        written_protected: &[],
        contains_masked_fields: false,
        owner_scoped: false,
        flow_run: None,
        approval_request: None,
        bulk_job: None,
        org_node: None,
        previous_org_node: None,
    }
}

fn json_of<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

/// R3, R4: the created event serializes exactly as kn-protocol's golden
/// `schemas/events/examples/record-changed.created.json`.
#[test]
fn envelope_golden() {
    let created = record(json!({"id": RECORD, "status": "open"}));
    // Kn-dev spec p9/06 R11: the writer's binding, as the golden names it.
    let writer = WriterBinding {
        assignment: uuid("019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0d00"),
        bound_at: "2026-11-01T12:00:01.4Z".parse().unwrap(),
    };
    let mut event = write(RecordChange::Created { record: &created }, &[]).event(tenant(), &context(), Some(writer));
    event.event_id = uuid("019a3d6e-5f00-7c3a-9b1e-4d2f8a6c1001");
    event.timestamp = "2026-11-01T12:00:00.123456Z".parse().unwrap();
    insta::assert_snapshot!(String::from_utf8(event.to_bytes().unwrap()).unwrap());
}

/// R4: `payloadOmitted` appears only when it is `true`, and then `data` and `previousData` are
/// absent.
#[test]
fn payload_omitted_only_when_true() {
    let (before, after) = (record(json!({"a": 1})), record(json!({"a": 2})));
    let written = ["a".to_owned()];
    let full = write(
        RecordChange::Updated {
            before: &before,
            after: &after,
            written: &written,
        },
        &[],
    )
    .payload();
    let keys = |v: Value| -> Vec<String> { v.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(
        serde_json::to_string(&full).unwrap(),
        r#"{"collectionName":"orders","recordId":"019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101","changeType":"UPDATED","data":{"a":2},"previousData":{"a":1},"changedFields":["a"],"containsMaskedFields":false,"ownerScoped":false,"actorOrgAssignment":null,"actorBoundAt":null}"#
    );
    let slim = json_of(&full.slim());
    assert_eq!(slim["payloadOmitted"], json!(true));
    let mut slim_keys = keys(slim);
    slim_keys.sort();
    assert_eq!(
        slim_keys,
        [
            "actorBoundAt",
            "actorOrgAssignment",
            "changeType",
            "changedFields",
            "collectionName",
            "containsMaskedFields",
            "ownerScoped",
            "payloadOmitted",
            "recordId"
        ]
    );
}

/// R5, R7: `data` leaves out server-only fields; `previousData` is `null` and `changedFields`
/// empty on a create and a delete.
#[test]
fn created_payload_without_server_only_fields() {
    let row = record(json!({"id": RECORD, "name": "a", "apiSecret": "s3cr3t"}));
    let server_only = ["apiSecret".to_owned()];
    for (change, change_type) in [
        (RecordChange::Created { record: &row }, "CREATED"),
        (RecordChange::Deleted { before: &row }, "DELETED"),
    ] {
        let payload = json_of(&write(change, &server_only).payload());
        assert_eq!(payload["changeType"], json!(change_type));
        assert_eq!(payload["data"], json!({"id": RECORD, "name": "a"}));
        assert_eq!(payload["previousData"], Value::Null);
        assert_eq!(payload["changedFields"], json!([]));
    }
}

/// R6: `changedFields` lists the written fields whose value changed, never `updatedAt`; both
/// images leave out server-only fields.
#[test]
fn changed_fields_skip_updated_at() {
    let before = record(
        json!({"id": RECORD, "status": "open", "notes": "x", "token": "t1", "updatedAt": "2026-11-01T12:00:00Z"}),
    );
    let after = record(
        json!({"id": RECORD, "status": "shipped", "notes": "x", "token": "t2", "updatedAt": "2026-11-01T12:00:01Z"}),
    );
    let written: Vec<String> = ["notes", "status", "updatedAt", "token"].map(String::from).into();
    let server_only = ["token".to_owned()];
    let payload = write(
        RecordChange::Updated {
            before: &before,
            after: &after,
            written: &written,
        },
        &server_only,
    )
    .payload();
    assert_eq!(payload.change_type, ChangeType::Updated);
    assert_eq!(payload.changed_fields, ["status", "token"]);
    assert!(!payload.data.as_ref().unwrap().contains_key("token"));
    assert_eq!(
        payload.previous_data.unwrap().unwrap().get("status"),
        Some(&json!("open"))
    );
}

/// Spec p2/21 R7, C6: a withheld field leaves `data` and `previousData` on every change type, a
/// supplied protected field is in `changedFields` whatever its value, and on `CREATED` and
/// `DELETED` that list stays empty.
#[test]
fn withheld_fields_leave_every_image() {
    let before = record(json!({"id": RECORD, "status": "open", "note": "same"}));
    let after = record(json!({"id": RECORD, "status": "open", "note": "same"}));
    let written: Vec<String> = ["status"].map(String::from).into();
    let withheld = ["note".to_owned()];
    let protected = ["note".to_owned()];
    let mut updated = write(
        RecordChange::Updated {
            before: &before,
            after: &after,
            written: &written,
        },
        &withheld,
    );
    updated.written_protected = &protected;
    let payload = json_of(&updated.payload());
    assert_eq!(payload["data"], json!({"id": RECORD, "status": "open"}));
    assert_eq!(payload["previousData"], json!({"id": RECORD, "status": "open"}));
    assert_eq!(payload["changedFields"], json!(["note"]));
    for change in [
        RecordChange::Created { record: &after },
        RecordChange::Deleted { before: &before },
    ] {
        let mut write = write(change, &withheld);
        write.written_protected = &protected;
        let payload = json_of(&write.payload());
        assert_eq!(payload["data"], json!({"id": RECORD, "status": "open"}));
        assert_eq!(payload["changedFields"], json!([]));
    }
}

/// R9: the two flags are the collection's, as the write pipeline passes them.
#[test]
fn masked_and_owner_scoped_flags() {
    let row = record(json!({"id": RECORD}));
    for (masked, owner) in [(false, false), (true, false), (false, true), (true, true)] {
        let payload = json_of(
            &RecordWrite {
                contains_masked_fields: masked,
                owner_scoped: owner,
                ..write(RecordChange::Created { record: &row }, &[])
            }
            .payload(),
        );
        assert_eq!(payload["containsMaskedFields"], json!(masked));
        assert_eq!(payload["ownerScoped"], json!(owner));
    }
}

/// Kn-dev spec p3/06 C11: a record tool's write names its run after `ownerScoped`, also in the slim
/// form, and its envelope carries the actor and the root run's id as `correlationId`; no other
/// write has the member.
#[test]
fn record_event_names_the_flow_run_and_root_correlation() {
    let row = record(json!({"id": RECORD}));
    let run = Uuid::now_v7();
    let root = Uuid::now_v7();
    let actor = Uuid::now_v7();
    let written = RecordWrite {
        flow_run: Some(run),
        ..write(RecordChange::Created { record: &row }, &[])
    };
    let context = EventContext {
        correlation_id: Some(root.to_string()),
        user_id: Some(actor),
        org_node: None,
    };
    let event = json_of(&written.event(tenant(), &context, None));
    assert_eq!(event["payload"]["flowRun"], json!(run.to_string()));
    assert_eq!(event["correlationId"], json!(root.to_string()));
    assert_eq!(event["userId"], json!(actor.to_string()));
    let text = serde_json::to_string(&written.payload()).unwrap();
    assert!(
        text.contains(&format!(r#""ownerScoped":false,"flowRun":"{run}""#)),
        "{text}"
    );
    let slim = json_of(&written.payload().slim());
    assert_eq!(slim["flowRun"], json!(run.to_string()));
    assert_eq!(slim["payloadOmitted"], json!(true));
    let api = json_of(&write(RecordChange::Created { record: &row }, &[]).payload());
    assert!(api.get("flowRun").is_none());
}

/// Kn-dev spec p5/01 C17: a delegated write names the install's service principal as `via` after
/// `approvalRequest`, also in the slim form, while the envelope's `userId` stays the caller; no
/// other write has the member.
#[test]
fn record_event_carries_via() {
    let row = record(json!({"id": RECORD}));
    let principal = Uuid::now_v7();
    let written = RecordWrite {
        via: Some(principal),
        ..write(RecordChange::Created { record: &row }, &[])
    };
    let event = json_of(&written.event(tenant(), &context(), None));
    assert_eq!(event["payload"]["via"], json!(principal.to_string()));
    assert_eq!(event["userId"], json!(USER));
    let text = serde_json::to_string(&written.payload()).unwrap();
    assert!(
        text.contains(&format!(r#""ownerScoped":false,"via":"{principal}""#)),
        "{text}"
    );
    let slim = json_of(&written.payload().slim());
    assert_eq!(slim["via"], json!(principal.to_string()));
    assert_eq!(slim["payloadOmitted"], json!(true));
    let plain = json_of(&write(RecordChange::Created { record: &row }, &[]).payload());
    assert!(plain.get("via").is_none());
}

/// C7: `userId` is the acting principal from the context, whoever created the record.
#[test]
fn user_id_is_actor() {
    let actor = Uuid::now_v7();
    let row = record(json!({"id": RECORD, "createdBy": USER, "updatedBy": USER}));
    let context = EventContext {
        user_id: Some(actor),
        ..context()
    };
    let event = write(RecordChange::Deleted { before: &row }, &[]).event(tenant(), &context, None);
    assert_eq!(json_of(&event)["userId"], json!(actor.to_string()));
}

/// C7: no principal → `userId` `null`, never `"system"`.
#[test]
fn user_id_null_without_principal() {
    let row = record(json!({"id": RECORD}));
    let event = write(RecordChange::Created { record: &row }, &[]).event(tenant(), &EventContext::default(), None);
    let body = json_of(&event);
    assert_eq!(body["userId"], Value::Null);
    assert!(body.as_object().unwrap().contains_key("userId"));
}

/// C8: `correlationId` is the writing request's id.
#[test]
fn correlation_id_is_request_id() {
    let row = record(json!({"id": RECORD}));
    let context = EventContext {
        correlation_id: Some("req-0001".into()),
        user_id: None,
        org_node: None,
    };
    let event = write(RecordChange::Created { record: &row }, &[]).event(tenant(), &context, None);
    assert_eq!(json_of(&event)["correlationId"], json!("req-0001"));
}

/// R10, Q23: `0` means the server's `max_payload` minus 64 KiB, 983 040 before the first
/// connect; any other value is the limit.
#[test]
fn limit_default_from_server_info() {
    let before_connect = Emitter::new(Outbox::new(), || None);
    assert_eq!(before_connect.limit(), 983_040);
    let connected = Emitter::new(Outbox::new(), || Some(8 * 1024 * 1024));
    assert_eq!(connected.limit(), 8 * 1024 * 1024 - 65_536);
    assert_eq!(connected.with_max_payload_setting(4096).limit(), 4096);
}

/// R11: with an active trace, the stored headers carry its W3C trace context; without one, none.
#[test]
fn trace_context_headers_from_active_span() {
    use opentelemetry::trace::TracerProvider as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    assert!(trace_headers().unwrap().is_empty(), "no subscriber, no trace");
    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
    let subscriber =
        tracing_subscriber::registry().with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));
    tracing::subscriber::with_default(subscriber, || {
        let span = tracing::info_span!("request");
        let _entered = span.enter();
        let headers = trace_headers().unwrap();
        let traceparent = headers
            .iter()
            .find(|(name, _)| *name == TRACEPARENT)
            .map(|(_, value)| value.to_owned())
            .unwrap();
        let parts: Vec<&str> = traceparent.split('-').collect();
        assert_eq!(parts.len(), 4, "{traceparent}");
        assert_eq!(
            (parts[0], parts[1].len(), parts[2].len(), parts[3]),
            ("00", 32, 16, "01")
        );
    });
}

async fn stored(t: &TestOutbox) -> Vec<(String, Value)> {
    let mut tx = t.db.begin_platform("test: read outbox").await.unwrap();
    let rows: Vec<(String, Vec<u8>)> = sqlx::query_as("SELECT kind, payload FROM outbox ORDER BY seq")
        .fetch_all(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    rows.into_iter()
        .map(|(subject, body)| (subject, serde_json::from_slice(&body).unwrap()))
        .collect()
}

async fn emit_created(emitter: &Emitter, t: &TestOutbox, scope: &TenantScope, row: &Record) -> Result<(), EmitError> {
    let mut tx =
        t.db.begin_tenant(scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let pending = emitter
        .emit_record_changed(&mut tx, &context(), write(RecordChange::Created { record: row }, &[]))
        .await;
    match pending {
        Ok(pending) => {
            t.outbox.commit(tx, vec![pending]).await.unwrap();
            Ok(())
        }
        Err(e) => {
            tx.rollback().await.unwrap();
            Err(e)
        }
    }
}

/// C6, R27: the event's tenant, subject token and receipt tenant are the transaction's.
#[sqlx::test(migrations = false)]
async fn tenant_comes_from_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let (a, b) = (t.tenant("a").await, t.tenant("b").await);
    let emitter = Emitter::new(t.outbox.clone(), || None);
    let row = record(json!({"id": RECORD, "tenantId": b.id().to_string()}));
    let mut tx = t.db.begin_tenant(&a, kn_db::NodeBinding::root("test")).await.unwrap();
    let pending = emitter
        .emit_record_changed(&mut tx, &context(), write(RecordChange::Created { record: &row }, &[]))
        .await
        .unwrap();
    let receipts = t.outbox.commit(tx, vec![pending]).await.unwrap();
    assert_eq!(receipts[0].tenant(), Some(a.id()));
    let [(subject, body)] = stored(&t).await.try_into().unwrap();
    assert_eq!(subject, format!("kelta.record.changed.{}.orders", a.id()));
    assert_eq!(body["tenantId"], json!(a.id().to_string()));
    assert_eq!(body["eventId"], json!(receipts[0].id().to_string()));
}

/// R10, C10: over the limit, the record event is stored slim with the same id.
#[sqlx::test(migrations = false)]
async fn slim_over_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let scope = t.tenant("a").await;
    let emitter = Emitter::new(t.outbox.clone(), || None).with_max_payload_setting(2048);
    let small = record(json!({"id": RECORD, "notes": "short"}));
    let large = record(json!({"id": RECORD, "notes": "x".repeat(4096)}));
    emit_created(&emitter, &t, &scope, &small).await.unwrap();
    emit_created(&emitter, &t, &scope, &large).await.unwrap();
    let rows = stored(&t).await;
    assert_eq!(rows[0].1["payload"]["data"]["notes"], json!("short"));
    assert!(rows[0].1["payload"].get("payloadOmitted").is_none());
    let slim = &rows[1].1["payload"];
    assert_eq!(slim["payloadOmitted"], json!(true));
    assert!(slim.get("data").is_none() && slim.get("previousData").is_none());
    assert_eq!(slim["recordId"], json!(RECORD));
}

/// C10: a slim record event still over the limit fails the write; nothing is stored.
#[sqlx::test(migrations = false)]
async fn slim_still_over_limit_fails_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let scope = t.tenant("a").await;
    let emitter = Emitter::new(t.outbox.clone(), || None).with_max_payload_setting(64);
    let row = record(json!({"id": RECORD}));
    let error = emit_created(&emitter, &t, &scope, &row).await.unwrap_err();
    assert!(
        matches!(&error, EmitError::TooLarge { event_type, limit: 64, .. } if event_type == "record.created"),
        "{error}"
    );
    assert_eq!(t.depth().await, (0, 0));
}

/// C10: any other event over the limit fails the write; nothing is stored.
#[sqlx::test(migrations = false)]
async fn non_record_event_over_limit_fails_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let t = TestOutbox::provision(pool, connect).await;
    let scope = t.tenant("a").await;
    let emitter = Emitter::new(t.outbox.clone(), || None).with_max_payload_setting(1024);
    let mut tx =
        t.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let event = |text: String| Event {
        subject: Subject::new(format!("kn.inval.test.{}", scope.id())).unwrap(),
        key: PartitionKey::new(["test"]),
        event_type: event_types::CACHE_INVALIDATED,
        org_node: None,
        payload: json!({"cache": "test", "key": text}),
    };
    let fits = emitter.emit(&mut tx, &context(), event("k".into())).await.unwrap();
    let error = emitter
        .emit(&mut tx, &context(), event("k".repeat(2048)))
        .await
        .unwrap_err();
    assert!(matches!(error, EmitError::TooLarge { .. }), "{error}");
    // The write fails: the caller rolls back, and the event that fitted goes with it.
    drop(fits);
    tx.rollback().await.unwrap();
    assert_eq!(t.depth().await, (0, 0));
}

/// Kn-dev spec p3/11 C10: an approval outcome's write names its request after `flowRun`, also in the
/// slim form, and its envelope carries the acting user; no other write has the member.
#[test]
fn record_event_names_the_approval_request() {
    let row = record(json!({"id": RECORD}));
    let request = Uuid::now_v7();
    let approver = Uuid::now_v7();
    let written = RecordWrite {
        approval_request: Some(request),
        bulk_job: None,
        ..write(RecordChange::Created { record: &row }, &[])
    };
    let context = EventContext {
        correlation_id: None,
        user_id: Some(approver),
        org_node: None,
    };
    let event = json_of(&written.event(tenant(), &context, None));
    assert_eq!(event["payload"]["approvalRequest"], json!(request.to_string()));
    assert_eq!(event["userId"], json!(approver.to_string()));
    let text = serde_json::to_string(&written.payload()).unwrap();
    assert!(
        text.contains(&format!(r#""ownerScoped":false,"approvalRequest":"{request}""#)),
        "{text}"
    );
    let slim = json_of(&written.payload().slim());
    assert_eq!(slim["approvalRequest"], json!(request.to_string()));
    let api = json_of(&write(RecordChange::Created { record: &row }, &[]).payload());
    assert!(api.get("approvalRequest").is_none());
}

/// Kn-dev spec p9/06 R36: a record event names the record's node; a move adds the node it had,
/// an update that did not move it adds nothing, and a record the tree does not place names the
/// root.
#[test]
fn record_event_names_its_node_and_a_move_the_previous() {
    let node = uuid("019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e01");
    let (before, after) = (record(json!({"a": 1})), record(json!({"a": 2})));
    let written = ["a".to_owned()];
    let change = RecordChange::Updated {
        before: &before,
        after: &after,
        written: &written,
    };
    let moved = RecordWrite {
        org_node: Some(node),
        previous_org_node: Some(uuid(TENANT)),
        ..write(change, &[])
    };
    let event = json_of(&moved.event(tenant(), &context(), None));
    assert_eq!(event["orgNodeId"], json!(node));
    assert_eq!(event["payload"]["previousOrgNodeId"], json!(TENANT));

    let stayed = RecordWrite {
        org_node: Some(node),
        previous_org_node: Some(node),
        ..write(change, &[])
    };
    let event = json_of(&stayed.event(tenant(), &context(), None));
    assert_eq!(event["orgNodeId"], json!(node));
    assert!(event["payload"].get("previousOrgNodeId").is_none());

    let unplaced = json_of(&write(change, &[]).event(tenant(), &context(), None));
    assert_eq!(unplaced["orgNodeId"], json!(TENANT));
}
