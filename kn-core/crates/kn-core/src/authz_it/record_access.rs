//! Kn-dev spec p6/04 C6 on the real record gate: the record-access decision a native platform
//! module asks for (`record_tools::principal_record_access`) is the record routes' own `GET` and
//! empty-`PATCH` decision, and a job's `exists` (`record_tools::records_exist`) names no principal.

use core_api::RecordsState;
use core_authz::records::RecordGate;

use super::run_identity::state;
use super::*;
use crate::record_tools::{self, RecordAccess};

const COLLECTION: &str = "notes";
const OWNER: &str = "owner@b.example.com";
const OTHER: &str = "other@b.example.com";
const READER: &str = "reader@b.example.com";
const EDITORS: &str = "Note editors";
const READERS: &str = "Note readers";

/// `notes` of `b`, a profile per `crud`, and their members: `(collection id, owner, other, reader)`.
async fn world(h: &Harness) -> (Uuid, Uuid, Uuid, Uuid) {
    let admin = h.b.admin;
    let fields = json!([{"name": "title", "type": "STRING"}]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(admin),
            Some(definition(COLLECTION, fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = h.collection_id(&h.b, COLLECTION).await;
    let all = json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
    let read = json!({"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false});
    for (name, crud) in [(EDITORS, all), (READERS, read)] {
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let mut object = crud;
        object["profileId"] = json!(profile);
        object["collectionId"] = json!(collection);
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let owner = h.user(&h.b, OWNER, EDITORS).await;
    let other = h.user(&h.b, OTHER, EDITORS).await;
    let reader = h.user(&h.b, READER, READERS).await;
    (collection, owner, other, reader)
}

async fn note(h: &Harness, user: Uuid, title: &str) -> String {
    let (status, body) = h.post(&h.b, user, COLLECTION, json!({"title": title})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The admin scopes `notes` to `createdBy`, reads open or not.
async fn owner_scope(h: &Harness, collection: Uuid, reads: bool) {
    let attributes = json!({"ownerField": "createdBy", "ownerScope": "ALL", "ownerScopeReads": reads});
    let (status, body) = h
        .patch(&h.b, h.b.admin, "collections", &collection.to_string(), attributes)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn asker(principal: Uuid, via: Option<Uuid>, binding: Option<kn_service::assertion::Binding>) -> record_tools::Asker {
    record_tools::Asker {
        principal,
        via,
        binding,
    }
}

async fn decide(
    records: &RecordsState<RecordGate>,
    h: &Harness,
    principal: Uuid,
    ids: &[&str],
    access: RecordAccess,
) -> Vec<bool> {
    decide_via(records, h, principal, None, ids, access).await
}

/// [`decide`] for `principal` acting through the install principal `via` (kn-dev spec p8/05 C9).
async fn decide_via(
    records: &RecordsState<RecordGate>,
    h: &Harness,
    principal: Uuid,
    via: Option<Uuid>,
    ids: &[&str],
    access: RecordAccess,
) -> Vec<bool> {
    let ids: Vec<String> = ids
        .iter()
        .map(|id| records.engine().wire_id(h.b.id, COLLECTION, id))
        .collect();
    // The bundle follows a grant or scope change; the decision reads the converged one.
    let mut last = None;
    for _ in 0..200 {
        match record_tools::principal_record_access(
            records,
            h.b.id,
            asker(principal, via, None),
            COLLECTION,
            &ids,
            access,
        )
        .await
        {
            Ok(answer) => return answer,
            Err(error) => last = Some(error),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the record-access decision for {principal} never answered: {last:?}");
}

/// Asks until `check` passes on the answer: the bundle reached the decision.
async fn settled(
    records: &RecordsState<RecordGate>,
    h: &Harness,
    principal: Uuid,
    ids: &[&str],
    access: RecordAccess,
    expected: &[bool],
) {
    let mut last = Vec::new();
    for _ in 0..200 {
        last = decide(records, h, principal, ids, access).await;
        if last == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{access:?} for {principal}: expected {expected:?}, answered {last:?}");
}

/// C6: `update` answers what an empty `PATCH` would: the collection grant (a read-only profile
/// reads and never updates), and owner scope's row condition (with reads open, a member reads a
/// foreign row and updates only their own), each the same as the record routes answer.
#[sqlx::test(migrations = false)]
async fn update_is_the_patch_decision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (collection, owner, other, reader) = world(&h).await;
    let own = note(&h, owner, "own").await;
    let foreign = note(&h, other, "foreign").await;
    let ids = [own.as_str(), foreign.as_str()];
    // `state` loads the authorization once and follows no change: built after each one.
    let (records, _gate) = state(&h).await;

    // The collection grant: read, never update.
    settled(&records, &h, reader, &ids, RecordAccess::Read, &[true, true]).await;
    settled(&records, &h, reader, &ids, RecordAccess::Update, &[false, false]).await;
    let (status, _) = h.patch(&h.b, reader, COLLECTION, &own, json!({})).await;
    assert_ne!(status, StatusCode::OK, "the route refuses the reader's PATCH too");

    // Owner scope with reads open: both readable, only the own row updatable.
    owner_scope(&h, collection, false).await;
    let (records, _gate) = state(&h).await;
    settled(&records, &h, owner, &ids, RecordAccess::Update, &[true, false]).await;
    settled(&records, &h, owner, &ids, RecordAccess::Read, &[true, true]).await;
    let (status, body) = h.patch(&h.b, owner, COLLECTION, &own, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = h.patch(&h.b, owner, COLLECTION, &foreign, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the route refuses the foreign PATCH too");

    // Owner scope on reads too: the foreign row is not even readable.
    owner_scope(&h, collection, true).await;
    let (records, _gate) = state(&h).await;
    settled(&records, &h, owner, &ids, RecordAccess::Read, &[true, false]).await;
    settled(&records, &h, owner, &ids, RecordAccess::Update, &[true, false]).await;

    // Nothing was written: the titles are as created.
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{COLLECTION}/{own}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["title"], "own", "{body}");
}

/// C6: a record that does not exist, an id that is not a UUID and a record the principal cannot
/// read all answer `false`, and so does every id of an unknown collection; `exists` names no
/// principal and tells an unknown collection apart.
#[sqlx::test(migrations = false)]
async fn missing_and_unreadable_answer_the_same(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (collection, owner, other, _) = world(&h).await;
    let own = note(&h, owner, "own").await;
    let foreign = note(&h, other, "foreign").await;
    owner_scope(&h, collection, true).await;
    let (records, _gate) = state(&h).await;
    let missing = Uuid::now_v7().to_string();
    let ids = [own.as_str(), foreign.as_str(), missing.as_str(), "own"];
    settled(
        &records,
        &h,
        owner,
        &ids,
        RecordAccess::Read,
        &[true, false, false, false],
    )
    .await;

    let unknown = record_tools::principal_record_access(
        &records,
        h.b.id,
        asker(owner, None, None),
        "no_such_collection",
        std::slice::from_ref(&own),
        RecordAccess::Read,
    )
    .await
    .unwrap();
    assert_eq!(unknown, [false]);

    let scope = h.scope(&h.b).await;
    let ids: Vec<String> = ids
        .iter()
        .map(|id| records.engine().wire_id(h.b.id, COLLECTION, id))
        .collect();
    let (exists, answers) = record_tools::records_exist(&records, &scope, COLLECTION, &ids)
        .await
        .unwrap();
    assert!(exists);
    assert_eq!(answers, [true, true, false, false], "exists ignores who may read");
    let (exists, answers) = record_tools::records_exist(&records, &scope, "no_such_collection", &ids[..1])
        .await
        .unwrap();
    assert!(!exists);
    assert_eq!(answers, [false]);
}

/// C6, C12: kn-files' sweep deletes the attachments of a collection that is gone, so `exists` never
/// says so while it cannot tell: a tenant whose authorization snapshot is reloading (as after a
/// module install or a grant) is an error, and the same question answers once it is back.
#[sqlx::test(migrations = false)]
async fn exists_is_an_error_while_the_snapshot_reloads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, owner, ..) = world(&h).await;
    let own = note(&h, owner, "own").await;
    let (records, gate) = state(&h).await;
    let scope = h.scope(&h.b).await;
    let ids = [records.engine().wire_id(h.b.id, COLLECTION, &own)];
    let exists = || record_tools::records_exist(&records, &scope, COLLECTION, &ids);
    assert_eq!(exists().await.unwrap(), (true, vec![true]));

    let authorization = gate.media_authorization().unwrap();
    authorization.invalidate(h.b.id, core_authz::snapshot::Generation::default());
    let error = exists().await.unwrap_err();
    assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);

    authorization.load_all().await.unwrap();
    assert_eq!(exists().await.unwrap(), (true, vec![true]));
}

/// Kn-dev spec p8/05 C9: a native module's record-access decision for a delegated call (the
/// signed `caller.via`) is two-sided: a record the caller reads is `false` when the acting
/// install's delegated grants do not read the collection, and `true` when they do.
#[sqlx::test(migrations = false)]
async fn module_record_access_is_two_sided(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = super::module_installs::Fixture::new(pool, connect, &[]).await;
    let (_, owner, _, _) = world(&f.h).await;
    let own = note(&f.h, owner, "own").await;
    let acting = |id: &'static str, delegated: Value| super::module_installs::Version {
        id,
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": delegated }),
    };
    let (_, narrow) = f
        .acting_install(&acting("rv-narrow", json!({ "system": ["VIEW_SETUP"] })))
        .await;
    let (_, wide) = f
        .acting_install(&acting(
            "rv-wide",
            json!({ "objects": [{ "collection": COLLECTION, "actions": ["read"] }] }),
        ))
        .await;
    let ids = [own.as_str()];
    let mut last = Vec::new();
    for _ in 0..200 {
        let (records, _gate) = state(&f.h).await;
        let caller = decide(&records, &f.h, owner, &ids, RecordAccess::Read).await;
        let through_narrow = decide_via(&records, &f.h, owner, Some(narrow), &ids, RecordAccess::Read).await;
        let through_wide = decide_via(&records, &f.h, owner, Some(wide), &ids, RecordAccess::Read).await;
        last = vec![caller, through_narrow, through_wide];
        if last == [vec![true], vec![false], vec![true]] {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("caller, narrow and wide: expected [[true], [false], [true]], answered {last:?}");
}

/// Kn-dev spec p9/06 R50: the decision reads the actor at the assertion's assignment (`aid`), not
/// at the user's root: a user who edits at the root and only reads at node X may read X's note
/// but not update it through a call bound at X, and updates it through a call bound at the root.
#[sqlx::test(migrations = false)]
async fn decides_at_the_assertions_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, owner, _, _) = world(&h).await;
    let x = h.region_node(&h.b, "X").await;
    let mut admin = h.tdb.admin().await;
    let readers: Uuid = sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = $2")
        .bind(h.b.uuid())
        .bind(READERS)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let root_assignment: Uuid =
        sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1")
            .bind(h.b.uuid())
            .bind(owner)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    drop(admin);
    let (status, body) = h.assign(&h.b, h.b.admin, owner, x, readers).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_x_assignment = crate::testing::parse_any(&resource_id(&body)).unwrap();

    let placed = json!({"data": {"type": COLLECTION, "attributes": {"title": "x"},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": x.to_string()}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, COLLECTION),
            &h.b,
            Some(h.b.admin),
            Some(placed),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_x = resource_id(&body);
    let (records, _gate) = state(&h).await;
    let ids = vec![records.engine().wire_id(h.b.id, COLLECTION, &at_x)];
    settled(&records, &h, owner, &[&at_x], RecordAccess::Update, &[true]).await;

    let ask = |binding, access| {
        let ids = ids.clone();
        let records = &records;
        async move {
            record_tools::principal_record_access(
                records,
                h.b.id,
                asker(owner, None, Some(binding)),
                COLLECTION,
                &ids,
                access,
            )
            .await
            .unwrap()
        }
    };
    let at_node = kn_service::assertion::Binding {
        node: x,
        assignment: at_x_assignment,
    };
    let at_root = kn_service::assertion::Binding {
        node: h.b.uuid(),
        assignment: root_assignment,
    };
    // At X the user's profile there reads and never updates.
    assert_eq!(ask(at_node, RecordAccess::Read).await, [true]);
    assert_eq!(ask(at_node, RecordAccess::Update).await, [false]);
    // At the root the user's editor profile updates the same row.
    assert_eq!(ask(at_root, RecordAccess::Update).await, [true]);
}

/// Kn-dev spec p9/03 R39: a route call's answer stays inside the reach of the user's request:
/// bound to region X, the owner may read X's note and not the root's; unbound (a run at the
/// root), both.
#[sqlx::test(migrations = false)]
async fn answers_within_the_users_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, owner, _, _) = world(&h).await;
    let x = h.region_node(&h.b, "X").await;
    let mut admin = h.tdb.admin().await;
    let profile: Uuid = sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = $2")
        .bind(h.b.uuid())
        .bind(EDITORS)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = h.assign(&h.b, h.b.admin, owner, x, profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let assignment = crate::testing::parse_any(&resource_id(&body)).unwrap();

    let at_root = note(&h, owner, "root").await;
    let placed = json!({"data": {"type": COLLECTION, "attributes": {"title": "x"},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": x.to_string()}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, COLLECTION),
            &h.b,
            Some(h.b.admin),
            Some(placed),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_x = resource_id(&body);
    let (records, _gate) = state(&h).await;
    let ids = [&at_root, &at_x]
        .into_iter()
        .map(|id| records.engine().wire_id(h.b.id, COLLECTION, id))
        .collect::<Vec<_>>();
    settled(
        &records,
        &h,
        owner,
        &[&at_root, &at_x],
        RecordAccess::Read,
        &[true, true],
    )
    .await;
    let binding = kn_service::assertion::Binding { node: x, assignment };
    for access in [RecordAccess::Read, RecordAccess::Update] {
        let bound = record_tools::principal_record_access(
            &records,
            h.b.id,
            asker(owner, None, Some(binding)),
            COLLECTION,
            &ids,
            access,
        )
        .await
        .unwrap();
        assert_eq!(bound, [false, true], "{access:?}");
    }
}

/// Kn-dev spec p9/12 R26: a record at a frozen node is readable and never updatable, so a native
/// module (kn-files) adds and removes nothing there; a record beside it is unchanged.
#[sqlx::test(migrations = false)]
async fn frozen_record_is_not_updatable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, owner, _, _) = world(&h).await;
    let x = h.region_node(&h.b, "X").await;
    let at_root = note(&h, owner, "root").await;
    let placed = json!({"data": {"type": COLLECTION, "attributes": {"title": "x"},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": x.to_string()}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, COLLECTION),
            &h.b,
            Some(h.b.admin),
            Some(placed),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_x = resource_id(&body);
    let (records, _gate) = state(&h).await;
    settled(
        &records,
        &h,
        owner,
        &[&at_root, &at_x],
        RecordAccess::Update,
        &[true, true],
    )
    .await;

    let suspend = json!({"data": {"type": "org-nodes", "id": x, "attributes": {"status": "SUSPENDED"}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("org-nodes/{x}")),
            &h.b,
            Some(h.b.admin),
            Some(suspend),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let start = json!({"data": {"type": "org-node-offboardings",
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": x}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "org-node-offboardings"),
            &h.b,
            Some(h.b.admin),
            Some(start),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    settled(
        &records,
        &h,
        owner,
        &[&at_root, &at_x],
        RecordAccess::Read,
        &[true, true],
    )
    .await;
    settled(
        &records,
        &h,
        owner,
        &[&at_root, &at_x],
        RecordAccess::Update,
        &[true, false],
    )
    .await;
}
