//! Record triggers (kn-dev spec p3/07): the `record` trigger's save checks (C2), the flow record
//! consumer (C3–C7) driven message by message as the work runtime would, the runs' record (C8)
//! and a launch against a record (C9). Each message is a real write's record event with an
//! `eventId` of its own, so the process's own consumer never starts the runs these tests read.

use core_flow_runs::events::{CHAIN_DEPTH_EXCEEDED, RUN_AS_INACTIVE};
use core_flow_runs::records::{RUN_AS_REQUIRED, RecordRuns};
use kn_nats::headers::TENANT_ID;
use kn_nats::streams::KELTA_RECORDS;
use kn_nats::work::{DeadLetter, WorkFailure, WorkHandler as _, WorkMessage};

use super::run_identity::state;
use super::*;
use crate::flow_records::{CONSUMER, FlowRecords, Outcome};

const WRITER: &str = "Invoice Writer";
const WRITER_EMAIL: &str = "writer@tenant-b.example.com";

fn done() -> Value {
    json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}})
}

fn pointer(body: &Value) -> &str {
    body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default()
}

/// `invoices` of `b`: `title`, `status`, `amount`, `code`, the encrypted `note` and the formula
/// `doubled`.
async fn invoices(h: &Harness) {
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "status", "type": "STRING"},
        {"name": "amount", "type": "INTEGER"},
        {"name": "code", "type": "STRING"},
        {"name": "note", "type": "STRING", "encrypted": true},
        {"name": "doubled", "type": "FORMULA", "formula": {"expression": "amount * 2", "returnType": "NUMBER"}},
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("invoices", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A record flow of `b` on `invoices`: its id.
async fn record_flow(h: &Harness, name: &str, config: Value, run_as: Option<&str>, active: bool) -> String {
    let attributes = json!({"name": name, "displayName": name, "trigger": {"type": "record", "config": config},
        "runAs": run_as, "active": active, "definition": done()});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

fn on(changes: &[&str]) -> Value {
    json!({"collection": "invoices", "changeTypes": changes})
}

/// The consumer over the harness's database, on a queue of its own, its states projected through
/// the record routes' state.
async fn consumer(h: &Harness) -> FlowRecords {
    let (records, _) = state(h).await;
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let settings = crate::settings::over(&h.db, &tenants);
    settings.load().await.unwrap();
    FlowRecords::new(
        h.db.clone(),
        tenants,
        settings,
        records,
        RecordRuns::new(core_jobs::engine::queue()),
    )
}

/// The newest record event of `b`'s `invoices`, as the relay publishes it, under an `eventId` of
/// its own: the outbox row, or, once the running relay has published it (it deletes the row only
/// after the publish), the stream's last message on the subject.
async fn last_event(h: &Harness) -> (Uuid, Value) {
    let subject = format!("kelta.record.changed.{}.invoices", h.b.uuid());
    let mut admin = h.tdb.admin().await;
    let queued: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM outbox WHERE tenant_id = $1 AND kind = $2 ORDER BY seq DESC LIMIT 1")
            .bind(h.b.uuid())
            .bind(&subject)
            .fetch_optional(&mut admin)
            .await
            .unwrap();
    let body = match queued {
        Some(body) => body,
        None => {
            let stream = h.nats.jetstream().get_stream(KELTA_RECORDS.name).await.unwrap();
            stream
                .get_last_raw_message_by_subject(&subject)
                .await
                .unwrap()
                .payload
                .to_vec()
        }
    };
    let mut envelope: Value = serde_json::from_slice(&body).unwrap();
    let id = Uuid::now_v7();
    envelope["eventId"] = json!(id);
    (id, envelope)
}

fn message(h: &Harness, envelope: &Value) -> WorkMessage {
    WorkMessage {
        subject: format!("kelta.record.changed.{}.invoices", h.b.uuid()),
        headers: vec![(TENANT_ID.to_owned(), h.b.uuid().to_string())],
        payload: serde_json::to_vec(envelope).unwrap().into(),
        message_id: None,
        stream_seq: 1,
        deliveries: 1,
    }
}

/// One run an event started.
#[derive(Debug, sqlx::FromRow)]
struct Run {
    id: Uuid,
    flow_id: Option<Uuid>,
    status: String,
    error: Option<String>,
    actor_id: Option<Uuid>,
    actor_source: String,
    trigger: Value,
    input: Value,
    record_collection: Option<String>,
    record_id: Option<Uuid>,
    record_state: Option<Value>,
    chain_depth: i32,
    /// `now()` of the transaction that created the run.
    queued_at: String,
}

async fn runs_of(h: &Harness, event: Uuid) -> Vec<Run> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT id, flow_id, status, error ->> 'name' AS error, actor_id, actor_source, trigger, input, \
                record_collection, record_id, record_state, chain_depth, queued_at::text AS queued_at \
         FROM flow_run WHERE trigger_event = $1 ORDER BY flow_name",
    )
    .bind(event.to_string())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

async fn invoice(h: &Harness, user: Uuid, attributes: Value) -> String {
    let (status, body) = h.post(&h.b, user, "invoices", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// A profile of `b` that may create, read and edit `invoices` and launch flows, with `code`
/// hidden, and its user.
async fn writer(h: &Harness) -> Uuid {
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": WRITER})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    for (collection, crud) in [
        ("invoices", json!({"canCreate": true, "canRead": true, "canEdit": true})),
        ("users", json!({"canRead": true})),
    ] {
        let mut object = crud;
        object["profileId"] = json!(profile);
        object["collectionId"] = json!(h.collection_id(&h.b, collection).await);
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let mut sql = h.tdb.admin().await;
    let code: Uuid = sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = 'invoices' AND f.name = 'code'",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut sql)
    .await
    .unwrap();
    let grant = json!({"profileId": profile, "fieldId": code, "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.b, admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = h.user(&h.b, WRITER_EMAIL, WRITER).await;
    let path = format!("/{}/api/me/permissions", h.b.slug);
    for _ in 0..200 {
        let (status, body) = h.get(&path, &h.b, user).await;
        let attributes = &body["data"]["attributes"];
        if status == StatusCode::OK
            && attributes["objectPermissions"]["invoices"]["canCreate"] == true
            && attributes["fieldPermissions"]["invoices"]["code"] == "HIDDEN"
        {
            return user;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the writer's permissions never converged");
}

/// C2: a record flow names a collection flows may read and its fields, lists fields only for
/// updates, and has a BOOLEAN condition that reads no protected value and no input schema; each
/// refusal is a `400` at its member.
#[sqlx::test(migrations = false)]
async fn a_record_trigger_is_checked_at_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let at = "/data/attributes/trigger/config";
    let cases = [
        (
            json!({"collection": "nope", "changeTypes": ["CREATED"]}),
            "reference",
            format!("{at}/collection"),
        ),
        (
            json!({"collection": "flows", "changeTypes": ["CREATED"]}),
            "noFlowAccess",
            format!("{at}/collection"),
        ),
        (
            json!({"collection": "invoices", "changeTypes": ["UPDATED"], "fields": ["title", "nope"]}),
            "reference",
            format!("{at}/fields/1"),
        ),
        (
            json!({"collection": "invoices", "changeTypes": ["CREATED"], "fields": ["title"]}),
            "fieldsNeedUpdate",
            format!("{at}/fields"),
        ),
        (
            json!({"collection": "invoices", "changeTypes": ["CREATED"], "condition": "amount >"}),
            "FORMULA_INVALID",
            format!("{at}/condition"),
        ),
        (
            json!({"collection": "invoices", "changeTypes": ["CREATED"], "condition": "amount + 1"}),
            "FORMULA_INVALID",
            format!("{at}/condition"),
        ),
    ];
    for (config, expected, at) in cases {
        let attributes = json!({"name": "checked", "displayName": "Checked",
            "trigger": {"type": "record", "config": config}, "definition": done()});
        let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(code(&body), expected, "{body}");
        assert_eq!(pointer(&body), at, "{body}");
    }
    let mut schema = json!({"name": "schema", "displayName": "Schema", "trigger": {"type": "record", "config": on(&["CREATED"])},
        "definition": done()});
    schema["inputSchema"] = json!({"type": "object"});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", schema).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "inputSchemaNotAllowed", "{body}");
    record_flow(
        &h,
        "fine",
        json!({"collection": "invoices", "changeTypes": ["UPDATED"], "fields": ["status"],
        "condition": "amount > 1"}),
        None,
        true,
    )
    .await;
}

/// C2, spec p2/21 R7: a condition that reads an encrypted field, directly or through a formula,
/// is `FORMULA_INVALID` with the diagnostic `PROTECTED_FIELD`.
#[sqlx::test(migrations = false)]
async fn a_condition_reading_an_encrypted_field_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let config = json!({"collection": "invoices", "changeTypes": ["CREATED"], "condition": "note = \"x\""});
    let attributes = json!({"name": "protected", "displayName": "Protected",
        "trigger": {"type": "record", "config": config}, "definition": done()});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "FORMULA_INVALID", "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["diagnostics"][0]["code"], "PROTECTED_FIELD",
        "{body}"
    );
}

/// C2, spec p2/08: a field a record trigger lists, and its collection, are in use.
#[sqlx::test(migrations = false)]
async fn deleting_a_listed_field_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let config = json!({"collection": "invoices", "changeTypes": ["UPDATED"], "fields": ["status"]});
    record_flow(&h, "listed", config, None, false).await;
    let mut sql = h.tdb.admin().await;
    let (status_field, collection): (Uuid, Uuid) = sqlx::query_as(
        "SELECT f.id, c.id FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = 'invoices' AND f.name = 'status'",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut sql)
    .await
    .unwrap();
    let (status, body) = h.delete(&h.b, h.b.admin, "fields", &status_field.to_string()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "IN_USE", "{body}");
    let path = api_path(&h.b, &format!("collections/{collection}?confirmDestructive=true"));
    let (status, body) = h.call(Method::DELETE, &path, &h.b, Some(h.b.admin), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "IN_USE", "{body}");
}

/// C3, C5, C6, C8: one event starts every active flow on the collection whose change types
/// match, in one transaction, as the writer, each run naming its record with the record in its
/// state; an inactive flow and one on other changes start nothing.
#[sqlx::test(migrations = false)]
async fn one_transaction_starts_every_flow_of_the_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let first = record_flow(&h, "a-created", on(&["CREATED"]), None, true).await;
    let second = record_flow(&h, "b-any", on(&["CREATED", "UPDATED", "DELETED"]), None, true).await;
    record_flow(&h, "c-inactive", on(&["CREATED"]), None, false).await;
    record_flow(&h, "d-deleted", on(&["DELETED"]), None, true).await;
    let records = consumer(&h).await;
    let id = invoice(&h, h.b.admin, json!({"title": "first", "amount": 2})).await;
    let (event, envelope) = last_event(&h).await;
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(2)
    );
    let runs = runs_of(&h, event).await;
    let flows: Vec<String> = runs.iter().map(|run| run.flow_id.unwrap().to_string()).collect();
    assert_eq!(flows, [first, second]);
    // The job workers may have run them already, so their status is the load's: what C3 needs is
    // that one transaction (one `now()`) wrote both, and that neither was refused.
    assert!(
        runs.iter().all(|run| run.queued_at == runs[0].queued_at),
        "one transaction: {runs:?}"
    );
    for run in &runs {
        assert!(
            ["QUEUED", "RUNNING", "SUCCEEDED"].contains(&run.status.as_str()),
            "{run:?}"
        );
        assert_eq!(run.error, None, "{run:?}");
        assert_eq!((run.actor_id, run.actor_source.as_str()), (Some(h.b.admin), "WRITER"));
        assert_eq!(run.record_collection.as_deref(), Some("invoices"));
        assert_eq!(run.record_id.map(|id| id.to_string()), Some(id.clone()));
        assert_eq!(run.input, json!({}));
        assert_eq!(run.trigger["type"], "record");
        assert_eq!(run.trigger["change"], "CREATED");
        assert!(
            run.trigger.get("previous").is_none(),
            "the attribute leaves previous out: {run:?}"
        );
        let state = run.record_state.as_ref().unwrap();
        assert_eq!(state["record"]["type"], "invoices");
        assert_eq!(state["record"]["attributes"]["title"], "first");
        assert_eq!(state["trigger"]["previous"], Value::Null);
    }
    // The runs list by their record (C8).
    let path = format!(
        "/{}/api/flow-runs?filter[collection]=invoices&filter[record]={id}",
        h.b.slug
    );
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|run| {
            runs.iter()
                .any(|r| r.id.to_string() == run["id"].as_str().unwrap_or_default())
        })
        .map(|run| {
            run["relationships"]["record"]["data"]["type"]
                .as_str()
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(listed, ["invoices", "invoices"], "{body}");
    let alone = format!("/{}/api/flow-runs?filter[collection]=invoices", h.b.slug);
    let (status, body) = h.get(&alone, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "required", "{body}");
    assert_eq!(body["errors"][0]["source"]["parameter"], "filter[record]", "{body}");
}

/// C3: a redelivered event starts no second run.
#[sqlx::test(migrations = false)]
async fn a_redelivered_event_starts_no_second_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    record_flow(&h, "created", on(&["CREATED"]), None, true).await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "once"})).await;
    let (event, envelope) = last_event(&h).await;
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(1)
    );
    assert_eq!(records.start(&message(&h, &envelope)).await.unwrap(), Outcome::NoMatch);
    assert_eq!(runs_of(&h, event).await.len(), 1);
}

/// C3: an event no active flow names, one of another tenant's subject, and one no flow matches
/// are acked, each counted by its outcome.
#[sqlx::test(migrations = false)]
async fn an_event_no_flow_names_is_acked_and_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "nobody"})).await;
    let (_, envelope) = last_event(&h).await;
    assert_eq!(records.start(&message(&h, &envelope)).await.unwrap(), Outcome::NoFlow);
    records.handle(&message(&h, &envelope)).await.unwrap();
    let mut foreign = message(&h, &envelope);
    foreign.headers = vec![(TENANT_ID.to_owned(), h.a.uuid().to_string())];
    assert_eq!(records.start(&foreign).await.unwrap(), Outcome::NoFlow);
    record_flow(&h, "deleted", on(&["DELETED"]), None, true).await;
    assert_eq!(records.start(&message(&h, &envelope)).await.unwrap(), Outcome::NoMatch);
}

/// C3: a start that fails is not acked, and its dead letter is filed under the event's tenant for
/// `kn events dead`.
#[sqlx::test(migrations = false)]
async fn a_failed_start_is_retried_then_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    record_flow(&h, "created", on(&["CREATED"]), None, true).await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "fails"})).await;
    let (_, envelope) = last_event(&h).await;
    h.tdb
        .run_as_platform("ALTER TABLE flow_run RENAME COLUMN record_state TO record_state_gone")
        .await;
    let message = message(&h, &envelope);
    assert!(matches!(records.handle(&message).await, Err(WorkFailure::Transient(_))));
    let letter = DeadLetter {
        consumer: CONSUMER.to_owned(),
        stream: "KELTA_RECORDS",
        message: message.clone(),
        last_error: "failed".to_owned(),
    };
    records.dead_letter(&letter).await.unwrap();
    let mut admin = h.tdb.admin().await;
    let (tenant, consumer): (Uuid, String) = sqlx::query_as("SELECT tenant_id, consumer FROM event_dead_letter")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!((tenant, consumer.as_str()), (h.b.uuid(), CONSUMER));
}

/// C4: `fields` apply to updates (a written encrypted field counts), and the condition is `true`
/// over the stored values; a `null` result is no match.
#[sqlx::test(migrations = false)]
async fn fields_and_the_condition_decide_the_match(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let status = record_flow(
        &h,
        "a-status",
        json!({"collection": "invoices", "changeTypes": ["UPDATED"], "fields": ["status", "note"]}),
        None,
        true,
    )
    .await;
    let large = record_flow(
        &h,
        "b-large",
        json!({"collection": "invoices", "changeTypes": ["CREATED", "UPDATED"], "condition": "amount > 10"}),
        None,
        true,
    )
    .await;
    let records = consumer(&h).await;
    let started = |envelope: Value| {
        let records = &records;
        let h = &h;
        async move {
            let event = crate::testing::parse_any(envelope["eventId"].as_str().unwrap()).unwrap();
            records.start(&message(h, &envelope)).await.unwrap();
            runs_of(h, event)
                .await
                .iter()
                .map(|run| run.flow_id.unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    // No amount: the condition is null, no match.
    let id = invoice(&h, h.b.admin, json!({"title": "t"})).await;
    assert!(started(last_event(&h).await.1).await.is_empty());
    // A listed field changed: the fields match; the condition still does not.
    let (code, body) = h
        .patch(&h.b, h.b.admin, "invoices", &id, json!({"status": "open"}))
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(started(last_event(&h).await.1).await, std::slice::from_ref(&status));
    // An unlisted field changed, and the condition holds.
    let (code, body) = h.patch(&h.b, h.b.admin, "invoices", &id, json!({"amount": 11})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(started(last_event(&h).await.1).await, std::slice::from_ref(&large));
    // A written encrypted field counts, whatever its value.
    let (code, body) = h
        .patch(&h.b, h.b.admin, "invoices", &id, json!({"note": "secret"}))
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(started(last_event(&h).await.1).await, [status, large]);
}

/// C4, C6: a slim event is matched on the record read again, and its runs say `payloadOmitted`;
/// a record gone by then is every field `null`.
#[sqlx::test(migrations = false)]
async fn a_slim_event_is_matched_on_the_re_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    record_flow(
        &h,
        "renamed",
        json!({"collection": "invoices", "changeTypes": ["CREATED"], "condition": "title = \"renamed\""}),
        None,
        true,
    )
    .await;
    let records = consumer(&h).await;
    let id = invoice(&h, h.b.admin, json!({"title": "original"})).await;
    let (event, mut envelope) = last_event(&h).await;
    let payload = envelope["payload"].as_object_mut().unwrap();
    payload.remove("data");
    payload.remove("previousData");
    payload.insert("payloadOmitted".into(), json!(true));
    let (code, body) = h
        .patch(&h.b, h.b.admin, "invoices", &id, json!({"title": "renamed"}))
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(1)
    );
    let runs = runs_of(&h, event).await;
    assert_eq!(runs[0].trigger["payloadOmitted"], true);
    let state = runs[0].record_state.as_ref().unwrap();
    assert_eq!(state["record"]["attributes"]["title"], "renamed");
    assert_eq!(state["trigger"]["previous"], Value::Null);
    // Gone: every field null, so the condition does not hold.
    let (code, body) = h.delete(&h.b, h.b.admin, "invoices", &id).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
    envelope["eventId"] = json!(Uuid::now_v7());
    assert_eq!(records.start(&message(&h, &envelope)).await.unwrap(), Outcome::NoMatch);
}

/// C5, D4: an approval's change and a change no active user made act as the flow's `runAs`; a
/// flow tool's write acts as its writer, the writing run's actor.
#[sqlx::test(migrations = false)]
async fn an_approval_or_unattributed_change_runs_as_run_as(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let runner = h.user(&h.b, "runner@tenant-b.example.com", "Standard User").await;
    record_flow(
        &h,
        "created",
        on(&["CREATED"]),
        Some("runner@tenant-b.example.com"),
        true,
    )
    .await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "approved"})).await;
    let (_, envelope) = last_event(&h).await;
    let cases = [
        ("approval", {
            let mut approved = envelope.clone();
            approved["payload"]["approvalRequest"] = json!(Uuid::now_v7());
            approved
        }),
        ("unattributed", {
            let mut unattributed = envelope.clone();
            unattributed.as_object_mut().unwrap().remove("userId");
            unattributed
        }),
        ("inactive writer", {
            let mut stranger = envelope.clone();
            stranger["userId"] = json!(Uuid::now_v7());
            stranger
        }),
    ];
    for (case, mut envelope) in cases {
        let event = Uuid::now_v7();
        envelope["eventId"] = json!(event);
        assert_eq!(
            records.start(&message(&h, &envelope)).await.unwrap(),
            Outcome::Started(1),
            "{case}"
        );
        let run = &runs_of(&h, event).await[0];
        assert_eq!(
            (run.actor_id, run.actor_source.as_str()),
            (Some(runner), "RUN_AS"),
            "{case}"
        );
        assert!(run.record_state.is_some(), "{case}");
    }
    // A flow tool's write carries the writing run's actor as `userId`: that user writes.
    let mut tool = envelope.clone();
    let event = Uuid::now_v7();
    tool["eventId"] = json!(event);
    tool["userId"] = json!(runner);
    tool["correlationId"] = json!(Uuid::now_v7());
    records.start(&message(&h, &tool)).await.unwrap();
    let run = &runs_of(&h, event).await[0];
    assert_eq!((run.actor_id, run.actor_source.as_str()), (Some(runner), "WRITER"));
}

/// C5: a run that needs `runAs` and has none, or whose `runAs` is inactive, is created `FAILED`
/// with its record and no run state.
#[sqlx::test(migrations = false)]
async fn a_missing_or_inactive_run_as_fails_the_run_without_its_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let runner = h.user(&h.b, "runner@tenant-b.example.com", "Standard User").await;
    record_flow(&h, "a-missing", on(&["CREATED"]), None, true).await;
    record_flow(
        &h,
        "b-inactive",
        on(&["CREATED"]),
        Some("runner@tenant-b.example.com"),
        true,
    )
    .await;
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2",
        h.b.uuid(),
        runner,
    )
    .await;
    let records = consumer(&h).await;
    let id = invoice(&h, h.b.admin, json!({"title": "nobody"})).await;
    let (event, mut envelope) = last_event(&h).await;
    envelope.as_object_mut().unwrap().remove("userId");
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(2)
    );
    let runs = runs_of(&h, event).await;
    let errors: Vec<Option<&str>> = runs.iter().map(|run| run.error.as_deref()).collect();
    assert_eq!(errors, [Some(RUN_AS_REQUIRED), Some(RUN_AS_INACTIVE)]);
    for run in &runs {
        assert_eq!(run.status, "FAILED");
        assert_eq!(run.actor_id, None);
        assert_eq!(run.record_state, None);
        assert_eq!(run.input, json!({}));
        assert_eq!(run.record_id.map(|id| id.to_string()), Some(id.clone()));
        assert_eq!(run.trigger["changedFields"], json!([]));
    }
}

/// C6, D3: `$.record` and `$.trigger` hold only what the actor reads: a hidden field, an
/// encrypted value and a formula are absent, and `changedFields` names only readable fields; the
/// condition is evaluated over the whole record.
#[sqlx::test(migrations = false)]
async fn the_state_holds_only_what_the_actor_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let writer = writer(&h).await;
    record_flow(
        &h,
        "coded",
        json!({"collection": "invoices", "changeTypes": ["UPDATED"], "condition": "code = \"hidden-code\""}),
        None,
        true,
    )
    .await;
    let records = consumer(&h).await;
    let id = invoice(
        &h,
        h.b.admin,
        json!({"title": "t", "amount": 2, "code": "hidden-code", "note": "secret"}),
    )
    .await;
    let body = json!({"title": "u", "status": "open", "note": "secret-2"});
    let (code, answer) = h.patch(&h.b, writer, "invoices", &id, body).await;
    assert_eq!(code, StatusCode::OK, "{answer}");
    let (event, envelope) = last_event(&h).await;
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(1)
    );
    let run = &runs_of(&h, event).await[0];
    assert_eq!((run.actor_id, run.actor_source.as_str()), (Some(writer), "WRITER"));
    let state = run.record_state.as_ref().unwrap();
    let attributes = state["record"]["attributes"].as_object().unwrap();
    assert_eq!(attributes["title"], "u");
    for absent in ["code", "note", "doubled"] {
        assert!(!attributes.contains_key(absent), "{absent}: {state}");
        assert!(
            !state["trigger"]["previous"]["attributes"]
                .as_object()
                .unwrap()
                .contains_key(absent)
        );
    }
    assert_eq!(state["trigger"]["previous"]["attributes"]["title"], "t");
    let mut changed: Vec<&str> = state["trigger"]["changedFields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    changed.sort_unstable();
    assert_eq!(
        changed,
        ["note", "status", "title", "updatedBy"],
        "the writer reads note, though not its value; the update changed its author"
    );
    assert!(!state.to_string().contains("hidden-code") && !state.to_string().contains("secret"));
}

/// C7: a record event whose correlation id names a run starts runs one deeper; past
/// `flows.trigger.max-chain-depth` the run is created `FAILED` with no state, so the chain stops.
#[sqlx::test(migrations = false)]
async fn a_record_chain_past_the_limit_fails_once_and_stops(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("flows.trigger.max-chain-depth", "1")]).await;
    invoices(&h).await;
    record_flow(&h, "loop", on(&["CREATED"]), None, true).await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "loop"})).await;
    let (_, envelope) = last_event(&h).await;
    let mut cause: Option<Uuid> = None;
    let mut chain = Vec::new();
    for _ in 0..3 {
        let mut next = envelope.clone();
        let event = Uuid::now_v7();
        next["eventId"] = json!(event);
        next["correlationId"] = json!(cause.map(|id| id.to_string()));
        records.start(&message(&h, &next)).await.unwrap();
        let run = runs_of(&h, event).await.remove(0);
        cause = Some(run.id);
        chain.push((run.chain_depth, run.error, run.record_state.is_some()));
    }
    assert_eq!(
        chain,
        [
            (0, None, true),
            (1, None, true),
            (2, Some(CHAIN_DEPTH_EXCEEDED.to_owned()), false)
        ]
    );
}

/// C9, C8: a launch of a record flow names a record of its collection, read as the caller; the
/// run's `$.record` is that record and `$.trigger` the launch's. A retry keeps both. Another
/// collection's record is `400 reference`, an unknown one `404`, and a flow without a collection
/// `400 recordNotAllowed`.
#[sqlx::test(migrations = false)]
async fn a_launch_runs_against_a_named_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let mut attributes = json!({"name": "tested", "displayName": "Tested",
        "trigger": {"type": "record", "config": on(&["CREATED"])},
        "definition": {"startAt": "Boom", "states": {"Boom": {"type": "fail", "error": "Test.Boom"}}}, "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = resource_id(&body);
    attributes["name"] = json!("manual");
    attributes["trigger"] = json!({"type": "manual", "config": {}});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let manual = resource_id(&body);
    let record = invoice(&h, h.b.admin, json!({"title": "tested", "amount": 2})).await;
    let launch = |flow: &str, kind: &str, id: &str| {
        json!({"data": {"type": "flow-runs", "attributes": {"input": {"why": "test"}},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}},
                "record": {"data": {"type": kind, "id": id}}}}})
    };
    let path = api_path(&h.b, "flow-runs");
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(launch(&flow, "invoices", &record)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["record"]["data"]["id"],
        json!(record),
        "{body}"
    );
    assert!(body["data"]["attributes"].get("recordState").is_none(), "{body}");
    let run = crate::testing::parse_any(&resource_id(&body)).unwrap();
    let mut admin = h.tdb.admin().await;
    let kept: Value = sqlx::query_scalar("SELECT record_state FROM flow_run WHERE id = $1")
        .bind(run)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(kept["record"]["attributes"]["title"], "tested", "{kept}");
    assert!(
        kept["record"]["attributes"].get("doubled").is_some(),
        "the caller's read: {kept}"
    );
    assert!(kept.get("trigger").is_none(), "{kept}");

    // The run fails at once; a full retry keeps its record and record state.
    for _ in 0..150 {
        let status: String = sqlx::query_scalar("SELECT status FROM flow_run WHERE id = $1")
            .bind(run)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        if status == "FAILED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(retry)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["record"]["data"]["id"],
        json!(record),
        "{body}"
    );
    let retried = crate::testing::parse_any(&resource_id(&body)).unwrap();
    let again: Value = sqlx::query_scalar("SELECT record_state FROM flow_run WHERE id = $1")
        .bind(retried)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(again, kept);
    let named = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}},
            "record": {"data": {"type": "invoices", "id": record}}}}});
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(named)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "recordNotAllowed", "{body}");

    let prefix = crate::testing::test_prefix("invoices");
    let prefixes = core_model::Prefixes::of([("invoices", prefix.as_str())]);
    let unknown = prefixes.wire("invoices", &Uuid::now_v7().to_string());
    let cases = [
        (launch(&flow, "invoices", &unknown), StatusCode::NOT_FOUND, "NOT_FOUND"),
        (
            launch(&flow, "users", &h.b.admin.to_string()),
            StatusCode::BAD_REQUEST,
            "reference",
        ),
        (
            launch(&manual, "invoices", &record),
            StatusCode::BAD_REQUEST,
            "recordNotAllowed",
        ),
    ];
    for (body, expected, error) in cases {
        let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(body)).await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(code(&body), error, "{body}");
        if expected == StatusCode::BAD_REQUEST {
            assert_eq!(pointer(&body), "/data/relationships/record", "{body}");
        }
    }
    // The type is written with the relationship only.
    let typed = json!({"data": {"type": "flow-runs", "attributes": {"input": {}, "collection": "invoices"},
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(typed)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointer(&body), "/data/attributes/collection", "{body}");
}

/// A run's node context: `(org_node_id, org_assignment_id, bound_at in µs)`.
async fn context_of(h: &Harness, run: Uuid) -> (Uuid, Option<Uuid>, i64) {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT org_node_id, org_assignment_id, (extract(epoch FROM bound_at) * 1000000)::bigint \
         FROM flow_run WHERE id = $1",
    )
    .bind(run)
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// `user`'s assignment at `b`'s root.
async fn root_assignment(h: &Harness, user: Uuid) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1")
        .bind(h.b.uuid())
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Kn-dev spec p9/06 R11, R36: an update that moves a record names its new node, and the old one
/// as `previousOrgNodeId`; the run it starts binds the new node.
#[sqlx::test(migrations = false)]
async fn moved_record_triggers_at_its_new_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    record_flow(&h, "updated", on(&["UPDATED"]), None, true).await;
    let records = consumer(&h).await;
    let x = h.region_node(&h.b, "X").await;
    let id = invoice(&h, h.b.admin, json!({"title": "moving"})).await;
    let moved = json!({"data": {"type": "invoices", "id": id,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": x}}}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("invoices/{id}")),
            &h.b,
            Some(h.b.admin),
            Some(moved),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (event, envelope) = last_event(&h).await;
    assert_eq!(envelope["eventType"], "record.updated");
    assert_eq!(envelope["orgNodeId"], json!(x));
    assert_eq!(envelope["payload"]["previousOrgNodeId"], json!(h.b.uuid()));
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(1)
    );
    let run = &runs_of(&h, event).await[0];
    assert_eq!((run.actor_id, run.actor_source.as_str()), (Some(h.b.admin), "WRITER"));
    let (node, assignment, _) = context_of(&h, run.id).await;
    assert_eq!(node, x, "the run binds the record's new node");
    assert_eq!(assignment, Some(root_assignment(&h, h.b.admin).await));
}

/// Kn-dev spec p9/06 R11: the event carries the writer's bound assignment and the instant its
/// write saw it alive, and the run the writer acts in keeps both.
#[sqlx::test(migrations = false)]
async fn writer_assignment_and_bound_at_are_carried(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    record_flow(&h, "created", on(&["CREATED"]), None, true).await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "bound"})).await;
    let (event, envelope) = last_event(&h).await;
    let assignment = root_assignment(&h, h.b.admin).await;
    assert_eq!(envelope["orgNodeId"], json!(h.b.uuid()), "an invoice at the root");
    assert_eq!(envelope["payload"]["actorOrgAssignment"], json!(assignment));
    let bound: jiff::Timestamp = envelope["payload"]["actorBoundAt"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(1)
    );
    let run = &runs_of(&h, event).await[0];
    assert_eq!((run.actor_id, run.actor_source.as_str()), (Some(h.b.admin), "WRITER"));
    let (node, stored, bound_us) = context_of(&h, run.id).await;
    assert_eq!((node, stored), (h.b.uuid(), Some(assignment)));
    assert_eq!(bound_us, bound.as_microsecond(), "the write's boundAt, not the start's");
}

/// Kn-dev spec p9/06 R11: an event whose `actorOrgAssignment` is null (a system writer, or no live
/// assignment at the write's node) runs as `runAs`, even with an active writer named.
#[sqlx::test(migrations = false)]
async fn null_assignment_routes_to_run_as(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let runner = h.user(&h.b, "runner@tenant-b.example.com", "Standard User").await;
    record_flow(
        &h,
        "created",
        on(&["CREATED"]),
        Some("runner@tenant-b.example.com"),
        true,
    )
    .await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "unbound"})).await;
    let (_, mut envelope) = last_event(&h).await;
    let event = Uuid::now_v7();
    envelope["eventId"] = json!(event);
    envelope["payload"]["actorOrgAssignment"] = Value::Null;
    envelope["payload"]["actorBoundAt"] = Value::Null;
    assert_eq!(
        envelope["userId"],
        json!(h.b.admin.to_string()),
        "an active writer is named"
    );
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::Started(1)
    );
    let run = &runs_of(&h, event).await[0];
    assert_eq!((run.actor_id, run.actor_source.as_str()), (Some(runner), "RUN_AS"));
    let (_, assignment, _) = context_of(&h, run.id).await;
    assert_eq!(
        assignment,
        Some(root_assignment(&h, runner).await),
        "runAs's own assignment"
    );
}

/// Kn-dev spec p9/06 R39: an event about a node deleted since the write starts no run and is
/// acked, counted `node-deleted`; one whose `X-Org-Node-Id` disagrees with its envelope is
/// refused like any malformed event.
#[sqlx::test(migrations = false)]
async fn deleted_node_is_acked_and_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    record_flow(&h, "created", on(&["CREATED"]), None, true).await;
    let records = consumer(&h).await;
    invoice(&h, h.b.admin, json!({"title": "orphan"})).await;
    let (event, mut envelope) = last_event(&h).await;
    envelope["orgNodeId"] = json!(Uuid::now_v7());
    assert_eq!(
        records.start(&message(&h, &envelope)).await.unwrap(),
        Outcome::NodeDeleted
    );
    assert_eq!(Outcome::NodeDeleted.label(), "node-deleted");
    records.handle(&message(&h, &envelope)).await.unwrap();
    assert!(runs_of(&h, event).await.is_empty(), "no run");

    let (event, envelope) = last_event(&h).await;
    let mut mismatched = message(&h, &envelope);
    mismatched
        .headers
        .push((kn_nats::headers::ORG_NODE_ID.to_owned(), Uuid::now_v7().to_string()));
    assert_eq!(records.start(&mismatched).await.unwrap(), Outcome::NoFlow);
    assert!(runs_of(&h, event).await.is_empty());
    let mut agreeing = message(&h, &envelope);
    agreeing
        .headers
        .push((kn_nats::headers::ORG_NODE_ID.to_owned(), h.b.uuid().to_string()));
    assert_eq!(records.start(&agreeing).await.unwrap(), Outcome::Started(1));
}
