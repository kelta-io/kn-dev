//! Kn-dev spec p8/25 on the real record gate, over the process as `serve` wires it: an entry is
//! read, written and placed by its record.

use bytes::Bytes;
use core_jobs::run::TypeOutput;
use kn_nats::headers::TENANT_ID;
use kn_nats::work::WorkMessage;
use kn_service::assertion::Binding;

use super::run_identity::state;
use super::*;

const COLLECTION: &str = "jobs";
const ENTRIES: &str = "record-entries";
const EDITORS: &str = "Job editors";
const OUTSIDERS: &str = "Job outsiders";

struct World {
    editor: Uuid,
    outsider: Uuid,
}

/// `jobs` of `b`, taking notes and tasks; an editor of it and a user who cannot read it.
async fn world(h: &Harness) -> World {
    let admin = h.b.admin;
    let mut body = definition(COLLECTION, json!([{"name": "title", "type": "STRING"}]));
    body["data"]["attributes"]["composer"] = json!(["note", "task"]);
    body["data"]["attributes"]["treeScope"] = json!("node");
    body["data"]["attributes"]["treeReads"] = json!("down-and-up");
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = h.collection_id(&h.b, COLLECTION).await;
    for (name, edits) in [(EDITORS, true), (OUTSIDERS, false)] {
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        if edits {
            let object = json!({"profileId": profile, "collectionId": collection,
                "canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
            let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
    }
    World {
        editor: h.user(&h.b, "editor@b.example.com", EDITORS).await,
        outsider: h.user(&h.b, "outsider@b.example.com", OUTSIDERS).await,
    }
}

async fn job(h: &Harness, node: Uuid) -> String {
    let body = json!({"data": {"type": COLLECTION, "attributes": {"title": "Roof"},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}});
    let mut last = Value::Null;
    // The bundle follows the collection and its grants.
    for _ in 0..200 {
        let (status, answer) = h
            .call(
                Method::POST,
                &api_path(&h.b, COLLECTION),
                &h.b,
                Some(h.b.admin),
                Some(body.clone()),
            )
            .await;
        if status == StatusCode::CREATED {
            return resource_id(&answer);
        }
        last = answer;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no job: {last}");
}

fn entry(record: &str, kind: &str, assignee: Option<Uuid>) -> Value {
    let attributes = match kind {
        "task" => json!({"entryType": "task", "title": "Order tiles"}),
        _ => json!({"entryType": "note", "body": {
            "type": "doc", "version": 1, "children": [
                {"type": "paragraph", "children": [{"type": "text", "text": "Called"}]}]}}),
    };
    let mut relationships = json!({"record": {"data": {"type": COLLECTION, "id": record}}});
    if let Some(user) = assignee {
        relationships["assignee"] = json!({"data": {"type": "users", "id": user}});
    }
    json!({"data": {"type": ENTRIES, "attributes": attributes, "relationships": relationships}})
}

/// Writes an entry, waiting out the bundle's convergence.
async fn write(h: &Harness, user: Uuid, body: Value) -> (StatusCode, Value) {
    let path = api_path(&h.b, ENTRIES);
    let mut last = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..200 {
        last = h.call(Method::POST, &path, &h.b, Some(user), Some(body.clone())).await;
        if last.0 != StatusCode::SERVICE_UNAVAILABLE {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    last
}

async fn list(h: &Harness, user: Uuid, record: &str) -> (StatusCode, Value) {
    let path = format!("{ENTRIES}?filter[recordCollection]={COLLECTION}&filter[record]={record}");
    h.get(&api_path(&h.b, &path), &h.b, user).await
}

async fn nodes_of(h: &Harness) -> Vec<Uuid> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT org_node_id FROM record_entry WHERE tenant_id = $1 ORDER BY created_at")
        .bind(h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

async fn entries(h: &Harness) -> i64 {
    h.count("SELECT count(*) FROM record_entry WHERE tenant_id = $1", &h.b)
        .await
}

/// R5, R6: an entry sits at its record's node, moves with it and goes with it.
#[sqlx::test(migrations = false)]
async fn entries_follow_their_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let world = world(&h).await;
    let north = h.region_node(&h.b, "North").await;
    let south = h.region_node(&h.b, "South").await;
    let record = job(&h, north).await;
    let (status, body) = write(&h, world.editor, entry(&record, "note", None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(nodes_of(&h).await, [north], "entry_follows_parent_node");

    let moved = json!({"data": {"type": COLLECTION, "id": record,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": south}}}}});
    let path = api_path(&h.b, &format!("{COLLECTION}/{record}"));
    let (status, body) = h.call(Method::PATCH, &path, &h.b, Some(h.b.admin), Some(moved)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(nodes_of(&h).await, [south], "parent_move_moves_entries");

    let (status, body) = h.delete(&h.b, h.b.admin, COLLECTION, &record).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..200 {
        if entries(&h).await == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(entries(&h).await, 0, "parent_delete_removes_entries");
}

/// R3, R8, R10: the entries of a record are read and written where the record is, and only
/// through it; Q9: the writer is told when the assignee cannot read it.
#[sqlx::test(migrations = false)]
async fn entries_are_read_through_their_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let world = world(&h).await;
    let record = job(&h, h.b.uuid()).await;
    let (status, body) = write(&h, world.editor, entry(&record, "task", Some(world.outsider))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["meta"]["assigneeCanRead"], json!(false), "{body}");
    let id = resource_id(&body);

    let (status, body) = list(&h, world.editor, &record).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");
    let (status, body) = list(&h, world.outsider, &record).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "an unreadable record lists nothing");
    let one = api_path(&h.b, &format!("{ENTRIES}/{id}"));
    let (status, body) = h.get(&one, &h.b, world.outsider).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = h.get(&api_path(&h.b, ENTRIES), &h.b, h.b.admin).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "no list of all entries, admins too: {body}"
    );
    let (status, body) = write(&h, world.outsider, entry(&record, "note", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// R12: the assignee completes a task above their node, and changes nothing else there.
#[sqlx::test(migrations = false)]
async fn an_assignee_completes_a_task_above_their_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let world = world(&h).await;
    let north = h.region_node(&h.b, "North").await;
    let profile = h.profile(&h.b, EDITORS).await;
    let (status, body) = h.assign(&h.b, h.b.admin, world.editor, north, profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let assignment = h.assignment_at(&h.b, world.editor, north).await.unwrap().0;
    let record = job(&h, h.b.uuid()).await;
    let (status, body) = write(&h, h.b.admin, entry(&record, "task", Some(world.editor))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);

    let binding = Binding {
        node: north,
        assignment,
    };
    let path = api_path(&h.b, &format!("{ENTRIES}/{id}"));
    let patch = |attributes: Value| json!({"data": {"type": ENTRIES, "id": id, "attributes": attributes}});
    let (status, body) = h
        .call_bound(
            binding,
            Method::PATCH,
            &path,
            &h.b,
            world.editor,
            Some(patch(json!({"title": "Other"}))),
        )
        .await;
    assert!(
        matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "{status}: {body}"
    );
    let (status, body) = h
        .call_bound(
            binding,
            Method::PATCH,
            &path,
            &h.b,
            world.editor,
            Some(patch(json!({"status": "done"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], "done", "{body}");
}

/// R6: an erasure's message removes the entries of the records it names, and the sweep removes
/// what no message did.
#[sqlx::test(migrations = false)]
async fn erasures_and_the_sweep_remove_entries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.off_the_clock(&["record-entries-sweep"]).await;
    let world = world(&h).await;
    let record = job(&h, h.b.uuid()).await;
    let other = job(&h, h.b.uuid()).await;
    for on in [&record, &other] {
        let (status, body) = write(&h, world.editor, entry(on, "note", None)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    assert_eq!(entries(&h).await, 2);

    let tenant = h.b.uuid();
    let event = Uuid::now_v7();
    let erased = crate::testing::parse_any(&record).unwrap();
    let message = WorkMessage {
        subject: format!("kelta.record.erased.{tenant}.{COLLECTION}"),
        headers: vec![(TENANT_ID.to_owned(), tenant.to_string())],
        payload: Bytes::from(
            json!({"eventId": event, "tenantId": tenant,
                "payload": {"collection": COLLECTION, "ids": [erased]}})
            .to_string(),
        ),
        message_id: Some(event),
        stream_seq: 1,
        deliveries: 1,
    };
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let removed = crate::record_entries::RecordEntryCleanup::new(h.db.clone(), tenants)
        .apply(&message)
        .await
        .unwrap();
    assert_eq!(removed, 1, "erase_removes_entries");

    // A record gone with no message.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE record_entry SET record_id = $2 WHERE tenant_id = $1")
        .bind(tenant)
        .bind(Uuid::now_v7())
        .execute(&mut admin)
        .await
        .unwrap();
    let (records, _) = state(&h).await;
    let TypeOutput { output, .. } = crate::record_entries::Sweep::new(records)
        .sweep(&h.scope(&h.b).await)
        .await
        .unwrap();
    assert_eq!(output, json!({"removed": 1}), "sweep_backstop");
    assert_eq!(entries(&h).await, 0);
}
