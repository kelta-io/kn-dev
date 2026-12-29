//! Event triggers (kn-dev spec p3/09): the `event` trigger's save checks (C3), the writer's read
//! permission (C3, D3, core-authz `trigger_permission`), and the flow events consumer (C6, C8,
//! C10) driven message by message, as the work runtime would.

use core_flow_runs::events::{CHAIN_DEPTH_EXCEEDED, EventRuns, RUN_AS_INACTIVE, Started};
use kn_nats::headers::TENANT_ID;
use kn_nats::work::{DeadLetter, WorkFailure, WorkHandler as _, WorkMessage};

use super::*;
use crate::flow_events::{CONSUMER, FlowEvents, ignored};

const EVENT: &str = "pat.created";

fn done() -> Value {
    json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}})
}

fn event_flow(name: &str, event: &str, run_as: Option<&str>, active: bool) -> Value {
    json!({"name": name, "displayName": name, "trigger": {"type": "event", "config": {"event": event}},
        "runAs": run_as, "active": active, "definition": done()})
}

fn admin_email(tenant: &T) -> String {
    format!("admin@{}.example.com", tenant.slug)
}

fn pointer(body: &Value) -> &str {
    body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default()
}

/// A profile that writes flows and reads users, without `MANAGE_USERS`.
async fn flow_author(h: &Harness) -> Uuid {
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": "Flow Author"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS", "VIEW_SETUP"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let users = h.collection_id(&h.a, "users").await;
    let object = json!({"profileId": profile, "collectionId": users, "canRead": true});
    let (status, body) = h.post(&h.a, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.user(&h.a, "author@tenant-a.example.com", "Flow Author").await
}

/// The consumer over the harness's database, on a queue of its own.
async fn consumer(h: &Harness) -> FlowEvents {
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let settings = crate::settings::over(&h.db, &tenants);
    settings.load().await.unwrap();
    FlowEvents::new(
        h.db.clone(),
        tenants,
        settings,
        EventRuns::new(core_jobs::engine::queue()),
    )
}

/// The message the relay publishes for `event_type` in `tenant`.
fn message(tenant: Uuid, event_type: &str, id: Uuid, correlation: Option<Uuid>) -> WorkMessage {
    let payload = json!({"target": {"type": "pat", "id": id.to_string()}, "details": {}});
    message_of(tenant, event_type, id, correlation, &payload)
}

fn message_of(tenant: Uuid, event_type: &str, id: Uuid, correlation: Option<Uuid>, payload: &Value) -> WorkMessage {
    let body = json!({
        "eventId": id,
        "eventType": event_type,
        "tenantId": tenant,
        "timestamp": "2026-11-09T10:00:00Z",
        "correlationId": correlation,
        "payload": payload,
    });
    WorkMessage {
        subject: format!("kelta.event.{tenant}.{event_type}"),
        headers: vec![(TENANT_ID.to_owned(), tenant.to_string())],
        payload: serde_json::to_vec(&body).unwrap().into(),
        message_id: Some(id),
        stream_seq: 1,
        deliveries: 1,
    }
}

fn wire(prefix: &str, id: Uuid) -> String {
    kn_wire_id::encode(kn_wire_id::Prefix::parse(prefix).unwrap(), id)
}

/// `(status, error name, input, chain depth)` of the run `event` started for `flow`.
async fn run_of(h: &Harness, flow: &str, event: Uuid) -> (String, Option<String>, Value, i32) {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT status, error ->> 'name', input, chain_depth FROM flow_run \
         WHERE flow_id = $1::uuid AND trigger_event = $2",
    )
    .bind(flow)
    .bind(event.to_string())
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

async fn active_flow(h: &Harness, name: &str, run_as: &str) -> String {
    let (status, body) = h
        .post(&h.a, h.a.admin, "flows", event_flow(name, EVENT, Some(run_as), true))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// C3: an event flow names a triggerable entry, takes no input schema and needs a run-as user to
/// be active; each refusal is a `400` at its field.
#[sqlx::test(migrations = false)]
async fn an_event_trigger_is_checked_at_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let email = admin_email(&h.a);
    let cases = [
        (
            event_flow("unknown", "no.such-event", Some(&email), false),
            "reference",
            "/data/attributes/trigger/config/event",
        ),
        (
            event_flow("platform", "tenant.created", Some(&email), false),
            "eventNotTriggerable",
            "/data/attributes/trigger/config/event",
        ),
        (
            event_flow("inactive-run-as", EVENT, None, true),
            "required",
            "/data/attributes/runAs",
        ),
    ];
    for (attributes, expected, at) in cases {
        let (status, body) = h.post(&h.a, admin, "flows", attributes).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(code(&body), expected, "{body}");
        assert_eq!(pointer(&body), at, "{body}");
    }
    let mut schema = event_flow("schema", EVENT, Some(&email), false);
    schema["inputSchema"] = json!({"type": "object"});
    let (status, body) = h.post(&h.a, admin, "flows", schema).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "inputSchemaNotAllowed", "{body}");
    assert_eq!(pointer(&body), "/data/attributes/inputSchema", "{body}");
    let (status, body) = h
        .post(&h.a, admin, "flows", event_flow("fine", EVENT, Some(&email), true))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C3, D3: a writer whose profile lacks the entry's `readPermission` cannot save a flow on it; the
/// permission granted, the same write passes.
#[sqlx::test(migrations = false)]
async fn an_event_trigger_needs_the_entrys_read_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let author = flow_author(&h).await;
    let attributes = event_flow("on-pats", EVENT, Some("author@tenant-a.example.com"), false);
    let (status, body) = h.post(&h.a, author, "flows", attributes.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "eventNotPermitted", "{body}");
    assert_eq!(pointer(&body), "/data/attributes/trigger/config/event", "{body}");
    let profile = h.profile(&h.a, "Flow Author").await;
    let grant = json!({"profileId": profile, "permissionName": "MANAGE_USERS"});
    let (status, body) = h.post(&h.a, h.a.admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut passed = None;
    for _ in 0..50 {
        let (status, body) = h.post(&h.a, author, "flows", attributes.clone()).await;
        if status == StatusCode::CREATED {
            passed = Some(body);
            break;
        }
        // The compiled bundle converges after the grant.
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(passed.is_some(), "the write never passed after the grant");
}

/// C6, C7: an event starts each active flow on its type once, as the run-as user, with the payload
/// as input and the event as the trigger; a redelivery starts nothing more.
#[sqlx::test(migrations = false)]
async fn a_redelivered_event_starts_no_second_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let flow = active_flow(&h, "on-pats", &admin_email(&h.a)).await;
    let events = consumer(&h).await;
    let id = Uuid::now_v7();
    let message = message(h.a.uuid(), EVENT, id, None);
    assert_eq!(events.start(&message).await.unwrap(), Started::Runs(1));
    assert_eq!(events.start(&message).await.unwrap(), Started::Runs(0));
    let (_, error, input, depth) = run_of(&h, &flow, id).await;
    assert_eq!(error, None);
    assert_eq!(input["target"]["id"], json!(wire("pat", id)));
    assert_eq!(depth, 0);
    let mut admin = h.tdb.admin().await;
    let (count, trigger, source): (i64, Value, String) =
        sqlx::query_as("SELECT count(*) OVER (), trigger, actor_source FROM flow_run WHERE trigger_event = $1")
            .bind(id.to_string())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(source, "RUN_AS");
    assert_eq!(
        trigger,
        json!({"type": "event", "event": EVENT, "eventId": wire("evt", id), "occurredAt": "2026-11-09T10:00:00Z"})
    );
}

/// C6: an event that starts nothing is acked with its reason: no flow, an unknown or
/// non-triggerable type, an unknown tenant, a message whose tenant does not agree.
#[sqlx::test(migrations = false)]
async fn an_event_no_flow_names_is_acked_and_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let events = consumer(&h).await;
    let tenant = h.a.uuid();
    let id = Uuid::now_v7;
    let cases = [
        (message(tenant, EVENT, id(), None), "no-flow"),
        (message(tenant, "no.such-event", id(), None), "unknown-type"),
        (message(tenant, "sign-in.succeeded", id(), None), "not-triggerable"),
        (message(Uuid::now_v7(), EVENT, id(), None), ignored::UNKNOWN_TENANT),
    ];
    for (message, reason) in cases {
        assert_eq!(events.start(&message).await.unwrap(), Started::Ignored(reason));
        events.handle(&message).await.unwrap();
    }
    let mut foreign = message(tenant, EVENT, id(), None);
    foreign.headers = vec![(TENANT_ID.to_owned(), h.b.uuid().to_string())];
    assert_eq!(
        events.start(&foreign).await.unwrap(),
        Started::Ignored(ignored::NO_TENANT)
    );
}

/// C6: a start that fails is not acked, and its dead letter is filed under the event's tenant for
/// `kn events dead`.
#[sqlx::test(migrations = false)]
async fn a_failed_start_is_retried_then_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    active_flow(&h, "on-pats", &admin_email(&h.a)).await;
    let events = consumer(&h).await;
    let message = message(h.a.uuid(), EVENT, Uuid::now_v7(), None);
    h.tdb
        .run_as_platform("ALTER TABLE flow_run RENAME COLUMN trigger_event TO trigger_event_gone")
        .await;
    assert!(matches!(events.handle(&message).await, Err(WorkFailure::Transient(_))));
    let letter = DeadLetter {
        consumer: CONSUMER.to_owned(),
        stream: "KELTA_EVENTS",
        message: message.clone(),
        last_error: "failed".to_owned(),
    };
    events.dead_letter(&letter).await.unwrap();
    let mut admin = h.tdb.admin().await;
    let (tenant, consumer): (Uuid, String) = sqlx::query_as("SELECT tenant_id, consumer FROM event_dead_letter")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!((tenant, consumer.as_str()), (h.a.uuid(), CONSUMER));
}

/// C8, D6: when the run-as user is not active at the event, the run is created `FAILED` with no
/// input.
#[sqlx::test(migrations = false)]
async fn an_inactive_run_as_fails_the_run_without_its_input(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let runner = h.user(&h.a, "runner@tenant-a.example.com", "Standard User").await;
    let flow = active_flow(&h, "on-pats", "runner@tenant-a.example.com").await;
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2",
        h.a.uuid(),
        runner,
    )
    .await;
    let events = consumer(&h).await;
    let id = Uuid::now_v7();
    assert_eq!(
        events.start(&message(h.a.uuid(), EVENT, id, None)).await.unwrap(),
        Started::Runs(1)
    );
    let (status, error, input, _) = run_of(&h, &flow, id).await;
    assert_eq!(status, "FAILED");
    assert_eq!(error.as_deref(), Some(RUN_AS_INACTIVE));
    assert_eq!(input, json!({}));
}

/// C10: an event whose correlation id names a run starts runs one deeper; past
/// `flows.trigger.max-chain-depth` the run is created `FAILED` and nothing runs, so the chain stops.
#[sqlx::test(migrations = false)]
async fn a_chain_past_the_limit_fails_once_and_stops(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("flows.trigger.max-chain-depth", "1")]).await;
    let flow = active_flow(&h, "on-pats", &admin_email(&h.a)).await;
    let events = consumer(&h).await;
    let mut cause = None;
    let mut depths = Vec::new();
    for _ in 0..3 {
        let id = Uuid::now_v7();
        let correlation = cause.take();
        events
            .start(&message(h.a.uuid(), EVENT, id, correlation))
            .await
            .unwrap();
        let mut admin = h.tdb.admin().await;
        let run: Uuid = sqlx::query_scalar("SELECT id FROM flow_run WHERE trigger_event = $1")
            .bind(id.to_string())
            .fetch_one(&mut admin)
            .await
            .unwrap();
        depths.push(run_of(&h, &flow, id).await);
        cause = Some(run);
    }
    let summary: Vec<(i32, Option<&str>)> = depths
        .iter()
        .map(|(_, error, _, depth)| (*depth, error.as_deref()))
        .collect();
    assert_eq!(summary[0], (0, None));
    assert_eq!(summary[1], (1, None));
    assert_eq!(summary[2], (2, Some(CHAIN_DEPTH_EXCEEDED)));
    assert_eq!(depths[2].0, "FAILED");
    assert_eq!(depths[2].2, json!({}));
}

async fn ended(h: &Harness, run: Uuid) -> String {
    for _ in 0..150 {
        let mut admin = h.tdb.admin().await;
        let status: String = sqlx::query_scalar("SELECT status FROM flow_run WHERE id = $1")
            .bind(run)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status.as_str()) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the run {run} did not end");
}

/// C10: a run's children and its retries keep its chain depth.
#[sqlx::test(migrations = false)]
async fn retries_and_children_keep_the_depth(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut attributes = event_flow("fans", EVENT, Some(&admin_email(&h.a)), true);
    attributes["definition"] = json!({"startAt": "Fan", "states": {
        "Fan": {"type": "parallel", "next": "Boom", "branches": [
            {"startAt": "Ok", "states": {"Ok": {"type": "succeed"}}},
        ]},
        "Boom": {"type": "fail", "error": "Test.Boom"},
    }});
    let (status, body) = h.post(&h.a, h.a.admin, "flows", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let events = consumer(&h).await;
    let run_of_event = |event: Uuid| {
        let h = &h;
        async move {
            let mut admin = h.tdb.admin().await;
            let run: Uuid = sqlx::query_scalar("SELECT id FROM flow_run WHERE trigger_event = $1")
                .bind(event.to_string())
                .fetch_one(&mut admin)
                .await
                .unwrap();
            run
        }
    };
    let first = Uuid::now_v7();
    events.start(&message(h.a.uuid(), EVENT, first, None)).await.unwrap();
    let cause = run_of_event(first).await;
    let second = Uuid::now_v7();
    events
        .start(&message(h.a.uuid(), EVENT, second, Some(cause)))
        .await
        .unwrap();
    let run = run_of_event(second).await;
    assert_eq!(ended(&h, run).await, "FAILED");
    let mut admin = h.tdb.admin().await;
    let depths: Vec<(Option<Uuid>, i32)> = sqlx::query_as(
        "SELECT parent_run_id, chain_depth FROM flow_run WHERE root_run_id = $1 ORDER BY parent_run_id NULLS FIRST",
    )
    .bind(run)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(depths, [(None, 1), (Some(run), 1)], "the run and its branch");
    let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
    let path = format!("/{}/api/flow-runs", h.a.slug);
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(retry)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["chainDepth"], json!(1), "{body}");
}

/// Kn-dev spec p6/12 C37: `document.generated` is triggerable with `readPermission: MANAGE_USERS`,
/// so a flow author without it cannot trigger on it.
#[sqlx::test(migrations = false)]
async fn a_document_generated_trigger_needs_manage_users(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let author = flow_author(&h).await;
    let attributes = event_flow(
        "on-documents",
        "document.generated",
        Some("author@tenant-a.example.com"),
        false,
    );
    let (status, body) = h.post(&h.a, author, "flows", attributes.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "eventNotPermitted", "{body}");
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "flows",
            event_flow("on-documents", "document.generated", None, false),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Kn-dev spec p10/09 R35, R37: the event keeps its stored UUIDs, and the run it starts gets wire ids,
/// the record's by the collection the event names, so the flow reads that record and generates a
/// document of it. The test service never renders: `Document.Busy` is past the record's lookup. The
/// values are read from the rows, since the harness turns the ids of an answer into UUIDs.
#[sqlx::test(migrations = false)]
async fn an_event_run_acts_on_the_record_that_started_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record: Uuid = super::documents::invoice(&h).await.parse().unwrap();
    super::documents::template(&h, "invoice", true).await;
    let mut admin = h.tdb.admin().await;
    let prefix: String =
        sqlx::query_scalar("SELECT id_prefix FROM collection WHERE tenant_id = $1 AND name = 'invoices'")
            .bind(h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    let events = consumer(&h).await;
    let (document, form, actor) = (Uuid::now_v7(), Uuid::now_v7(), h.b.admin);
    let actor = json!({"type": "user", "kind": "person", "userId": actor, "tenantId": h.b.uuid(), "login": null});
    let generated = json!({"actor": actor, "user": null, "client": null,
        "target": {"type": "document", "id": document, "name": null},
        "details": {"template": "invoice", "templateVersion": 1, "collection": "invoices", "record": record,
            "pageCount": 1, "byteSize": 1, "via": "api"}});
    let signed = json!({"actor": actor, "user": null, "client": null,
        "target": {"type": "form-document", "id": form, "name": null},
        "details": {"template": "election", "collection": "invoices", "record": record, "templateVersion": 1,
            "method": "typed", "app": null, "contentDigest": "0".repeat(64), "document": document}});
    let cases = [
        ("document.generated", generated, wire("gdo", document)),
        ("form-document.signed", signed, wire("fdo", form)),
    ];
    for (event, payload, target) in cases {
        let mut attributes = event_flow("acts", event, Some(&admin_email(&h.b)), true);
        attributes["name"] = json!(event.replace('.', "-"));
        attributes["definition"] = json!({"startAt": "Read", "states": {
            "Read": {"type": "task", "tool": "record.query", "resultPath": "$.read", "next": "Generate",
                "parameters": {"collection": "invoices", "filter": {"id": {"eq.$": "$.input.details.record"}}}},
            "Generate": {"type": "task", "tool": "document.generate", "retry": [], "end": true,
                "parameters": {"template": "invoice", "record.$": "$.input.details.record"}}}});
        let (status, body) = h.post(&h.b, h.b.admin, "flows", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let flow = body["data"]["id"].as_str().unwrap().to_owned();
        let id = Uuid::now_v7();
        let started = events.start(&message_of(h.b.uuid(), event, id, None, &payload)).await;
        assert_eq!(started.unwrap(), Started::Runs(1));

        let (_, _, input, _) = run_of(&h, &flow, id).await;
        let mut expected = payload.clone();
        expected["actor"]["userId"] = json!(wire("usr", h.b.admin));
        expected["actor"]["tenantId"] = json!(wire("tnt", h.b.uuid()));
        expected["target"]["id"] = json!(target);
        expected["details"]["record"] = json!(wire(&prefix, record));
        if event == "form-document.signed" {
            expected["details"]["document"] = json!(wire("gdo", document));
        }
        assert_eq!(input, expected, "{event}");

        let run: Uuid = sqlx::query_scalar("SELECT id FROM flow_run WHERE trigger_event = $1")
            .bind(id.to_string())
            .fetch_one(&mut admin)
            .await
            .unwrap();
        ended(&h, run).await;
        let read: Value =
            sqlx::query_scalar("SELECT output FROM flow_run_step WHERE run_id = $1 AND state_name = 'Read'")
                .bind(run)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert!(read.to_string().contains(&wire(&prefix, record)), "{event}: {read}");
        let (_, error, _, _) = run_of(&h, &flow, id).await;
        assert_eq!(error.as_deref(), Some(crate::record_tools::documents::BUSY), "{event}");
    }
}
