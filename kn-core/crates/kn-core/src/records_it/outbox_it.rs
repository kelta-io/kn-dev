//! Kn-dev spec p9/06 R36–R38 on core's emitter: a record event names the record's node (after
//! the write; a delete the node it had; a move adds the one before), carries the writer's
//! binding (R11), the outbox row stores the node the relay publishes as `X-Org-Node-Id`, and an
//! event naming a node outside the write's reach is refused. The spec names them
//! `outbox_it::…`; they live here for the record harness.

use core_outbox::{EmitError, Event, RecordChange, RecordWrite};
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, Subject};

use super::tree::Tree;
use super::*;

/// `gadgets` (no records yet) and the tree.
async fn gadgets(h: &Harness) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.tree().await
}

/// The newest `gadgets` record event: the row's node and the envelope.
async fn last_event(h: &Harness) -> (Uuid, Value) {
    let subject = format!("kelta.record.changed.{}.gadgets", h.scope.id().as_uuid());
    let mut admin = h.tdb.admin().await;
    let (node, payload): (Uuid, Vec<u8>) = sqlx::query_as(
        "SELECT org_node_id, payload FROM outbox WHERE tenant_id = $1 AND kind = $2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(h.scope.id().as_uuid())
    .bind(&subject)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    (node, serde_json::from_slice(&payload).unwrap())
}

/// The admin's root assignment.
async fn root_assignment(h: &Harness) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1")
        .bind(h.scope.id().as_uuid())
        .bind(h.admin)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

fn moved_to(id: &str, node: Uuid) -> Value {
    let node = node.to_string();
    let mut doc = linked(json!({}), &[("orgNode", "org-nodes", Some(node.as_str()))]);
    doc["data"]["id"] = json!(id);
    doc
}

/// R36, R37, R11: a created record's event names its node, in the envelope and on the outbox
/// row, and carries the writer's bound assignment with the instant it was seen alive.
#[sqlx::test(migrations = false)]
async fn record_event_names_the_records_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.at("gadgets", t.a1, json!({"name": "x"})).await;
    let (row, envelope) = last_event(&h).await;
    assert_eq!(row, t.a1);
    assert_eq!(envelope["orgNodeId"], json!(t.a1));
    assert_eq!(envelope["eventType"], "record.created");
    let payload = &envelope["payload"];
    assert_eq!(payload["actorOrgAssignment"], json!(root_assignment(&h).await));
    let bound: jiff::Timestamp = payload["actorBoundAt"].as_str().unwrap().parse().unwrap();
    let occurred: jiff::Timestamp = envelope["timestamp"].as_str().unwrap().parse().unwrap();
    assert!(
        (occurred - bound).get_seconds().abs() < 60,
        "boundAt is the write's own check: {bound} vs {occurred}"
    );
    assert!(payload.get("previousOrgNodeId").is_none(), "{payload}");

    // An update that does not move the record names its node and no previous one.
    let id = h.at("gadgets", t.b, json!({"name": "y"})).await;
    let doc = json!({"data": {"id": id, "attributes": {"size": 3}}});
    let (status, body) = h.call(Method::PATCH, &format!("gadgets/{id}"), Some(doc)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (row, envelope) = last_event(&h).await;
    assert_eq!((row, &envelope["orgNodeId"]), (t.b, &json!(t.b)));
    assert!(envelope["payload"].get("previousOrgNodeId").is_none(), "{envelope}");
    h.stop().await;
}

/// R36: a delete names the node the record had.
#[sqlx::test(migrations = false)]
async fn delete_names_the_old_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let id = h.at("gadgets", t.a1, json!({"name": "x"})).await;
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (row, envelope) = last_event(&h).await;
    assert_eq!(envelope["eventType"], "record.deleted");
    assert_eq!(row, t.a1);
    assert_eq!(envelope["orgNodeId"], json!(t.a1));
    h.stop().await;
}

/// R36: a move names the node after the write and adds the one before.
#[sqlx::test(migrations = false)]
async fn move_carries_previous_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let id = h.at("gadgets", t.a1, json!({"name": "x"})).await;
    let (status, body) = h
        .call(Method::PATCH, &format!("gadgets/{id}"), Some(moved_to(&id, t.b)))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (row, envelope) = last_event(&h).await;
    assert_eq!(envelope["eventType"], "record.updated");
    assert_eq!(row, t.b);
    assert_eq!(envelope["orgNodeId"], json!(t.b));
    assert_eq!(envelope["payload"]["previousOrgNodeId"], json!(t.a1));
    h.stop().await;
}

/// R38: a transaction bound at `a` may name `a` and its subtree; a node outside its reach is
/// `EmitError::OutOfReach`, for a record event and for any other event, and nothing is enqueued.
/// A transaction bound at the root names any node. The writer's binding is its live assignment
/// nearest above the transaction's node; a system writer carries `null` (R11).
#[sqlx::test(migrations = false)]
async fn emitter_refuses_a_node_out_of_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let tenant = h.scope.id();
    let context = EventContext {
        correlation_id: None,
        user_id: Some(h.admin),
        org_node: None,
    };
    let event = |node: Uuid| Event {
        subject: Subject::new(format!("kn.inval.test.{node}")).unwrap(),
        key: PartitionKey::new(["test", "key"]),
        event_type: kn_nats::event_types::CACHE_INVALIDATED,
        org_node: Some(node),
        payload: json!({"cache": "test", "key": "key"}),
    };
    let row = record(json!({"id": Uuid::now_v7().to_string(), "name": "x"}));
    let write = |node: Uuid| RecordWrite {
        collection: "gadgets",
        record_id: Uuid::now_v7(),
        change: RecordChange::Created { record: &row },
        withheld: &[],
        written_protected: &[],
        contains_masked_fields: false,
        owner_scoped: false,
        flow_run: None,
        approval_request: None,
        bulk_job: None,
        via: None,
        org_node: Some(node),
        previous_org_node: None,
    };

    // A hop of the admin's work at `a`, acting through its root assignment (R1, R3): the binding
    // names the assignment, so the writer's binding is read there.
    let acting = root_assignment(&h).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::assigned(t.a, acting))
            .await
            .unwrap();
    for node in [t.b, t.root] {
        let refused = h.emitter.emit(&mut tx, &context, event(node)).await.unwrap_err();
        assert!(
            matches!(refused, EmitError::OutOfReach { node: n, .. } if n == node),
            "{refused}"
        );
        let refused = h
            .emitter
            .emit_record_changed(&mut tx, &context, write(node))
            .await
            .unwrap_err();
        assert!(
            matches!(refused, EmitError::OutOfReach { node: n, .. } if n == node),
            "{refused}"
        );
    }
    let mut pending = Vec::new();
    for node in [t.a, t.a1] {
        pending.push(h.emitter.emit(&mut tx, &context, event(node)).await.unwrap());
    }
    pending.push(
        h.emitter
            .emit_record_changed(&mut tx, &context, write(t.a1))
            .await
            .unwrap(),
    );
    let system = EventContext::default();
    pending.push(
        h.emitter
            .emit_record_changed(&mut tx, &system, write(t.a1))
            .await
            .unwrap(),
    );
    h.emitter.outbox().commit(tx, pending).await.unwrap();

    let mut admin = h.tdb.admin().await;
    let rows: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT org_node_id, payload FROM outbox WHERE tenant_id = $1 \
         AND (kind LIKE 'kn.inval.test.%' OR kind = $2) ORDER BY seq",
    )
    .bind(tenant.as_uuid())
    .bind(format!("kelta.record.changed.{}.gadgets", tenant.as_uuid()))
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let nodes: Vec<Uuid> = rows.iter().map(|(node, _)| *node).collect();
    assert_eq!(nodes, [t.a, t.a1, t.a1, t.a1], "only the events in reach were enqueued");
    let by_admin: Value = serde_json::from_slice(&rows[2].1).unwrap();
    assert_eq!(by_admin["orgNodeId"], json!(t.a1));
    assert_eq!(
        by_admin["payload"]["actorOrgAssignment"],
        json!(root_assignment(&h).await),
        "the admin's root assignment covers a"
    );
    assert!(by_admin["payload"]["actorBoundAt"].is_string());
    let by_system: Value = serde_json::from_slice(&rows[3].1).unwrap();
    assert_eq!(by_system["payload"]["actorOrgAssignment"], Value::Null);
    assert_eq!(by_system["payload"]["actorBoundAt"], Value::Null);
    drop(admin);

    let mut root =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let pending = vec![h.emitter.emit(&mut root, &context, event(t.b)).await.unwrap()];
    h.emitter.outbox().commit(root, pending).await.unwrap();
    h.stop().await;
}
