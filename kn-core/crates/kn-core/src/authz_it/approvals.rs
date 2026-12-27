//! Kn-dev spec p3/11 on the core process: submit, decisions, the record lock and the outcome
//! writes, through the routes of the three approvals collections and the `approval.submit` tool.

use core_flow_runs::ToolCall;

use super::record_tools::converged;
use super::run_identity::state;
use super::*;
use crate::record_tools;

const APPROVER: &str = "Widget Approver";
const FIRST: &str = "first@tenant-b.example.com";
const SECOND: &str = "second@tenant-b.example.com";

/// `widgets` of `b`, with history: `title`, `stage`, `amount`, the user lookup `reviewer` and
/// the encrypted `note`.
async fn widgets(h: &Harness) {
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "stage", "type": "STRING"},
        {"name": "amount", "type": "INTEGER"},
        {"name": "reviewer", "type": "LOOKUP", "reference": {"collection": "users"}},
        {"name": "note", "type": "STRING", "encrypted": true},
    ]);
    let path = definitions_path(&h.b, None);
    let body = definition("widgets", fields);
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = h.collection_id(&h.b, "widgets").await.to_string();
    let tracked = json!({"trackHistory": true});
    let (status, body) = h.patch(&h.b, h.b.admin, "collections", &collection, tracked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A profile `name` of `b` with `permissions` and `crud` on `widgets`.
async fn profile(h: &Harness, name: &str, permissions: &[&str], crud: Value) {
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in permissions {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let mut object = crud;
    object["profileId"] = json!(profile);
    object["collectionId"] = json!(h.collection_id(&h.b, "widgets").await);
    let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A user `email` of `b` on the approvers' profile (`API_ACCESS`, read on `widgets`), once the
/// process holds its bundle.
async fn approver(h: &Harness, email: &str) -> Uuid {
    let user = h.user(&h.b, email, APPROVER).await;
    converged(h, user, |access| {
        access["objectPermissions"]["widgets"]["canRead"] == true
    })
    .await;
    user
}

/// `widgets`, the approvers' profile and the approver `FIRST`.
async fn world(h: &Harness) -> Uuid {
    widgets(h).await;
    profile(h, APPROVER, &["API_ACCESS"], json!({"canRead": true})).await;
    approver(h, FIRST).await
}

/// One step `name` that `approvers` decide.
fn step(name: &str, approvers: Value) -> Value {
    json!({"name": name, "approvers": approvers})
}

/// An active process `name` on `widgets` with `steps` and the attributes `extra`: its id.
async fn process(h: &Harness, name: &str, steps: Value, extra: Value) -> String {
    let (status, body) = post_process(h, h.b.admin, name, steps, extra).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

async fn post_process(h: &Harness, user: Uuid, name: &str, steps: Value, extra: Value) -> (StatusCode, Value) {
    let mut attributes = json!({"name": name, "displayName": name, "collection": "widgets", "steps": steps});
    attributes
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    h.post(&h.b, user, "approval-processes", attributes).await
}

/// A widget of `b` written by its admin: its id.
async fn widget(h: &Harness, attributes: Value) -> String {
    record(h, "widgets", attributes, json!({})).await
}

/// A record of `collection` written by `b`'s admin, its lookups `references` as `field: (type,
/// id)` linkages: its id.
async fn record(h: &Harness, collection: &str, attributes: Value, references: Value) -> String {
    let mut relationships = serde_json::Map::new();
    for (field, target) in references.as_object().unwrap() {
        let linkage = json!({"data": {"type": target[0], "id": target[1]}});
        relationships.insert(field.clone(), linkage);
    }
    let body = json!({"data": {"type": collection, "attributes": attributes, "relationships": relationships}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, collection),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// `POST approval-requests` for the widget `record` as `user`, naming `process` when given.
async fn submit(h: &Harness, user: Uuid, record: &str, process: Option<&str>) -> (StatusCode, Value) {
    let mut relationships = json!({"record": {"data": {"type": "widgets", "id": record}}});
    if let Some(process) = process {
        relationships["process"] = json!({"data": {"type": "approval-processes", "id": process}});
    }
    let body = json!({"data": {"type": "approval-requests", "attributes": {}, "relationships": relationships}});
    let path = api_path(&h.b, "approval-requests");
    h.call(Method::POST, &path, &h.b, Some(user), Some(body)).await
}

/// A submit by the admin that must pass: the request's id.
async fn submitted(h: &Harness, record: &str, process: Option<&str>) -> String {
    let (status, body) = submit(h, h.b.admin, record, process).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The request's attributes as the admin reads them.
async fn request(h: &Harness, id: &str) -> Value {
    let path = api_path(&h.b, &format!("approval-requests/{id}"));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"].clone()
}

/// The request's assignments as `(id, approver, status)`, oldest first.
async fn assignments(h: &Harness, request: &str) -> Vec<(String, Uuid, String)> {
    let mut admin = h.tdb.admin().await;
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT id, approver_id, status FROM approval_assignment
         WHERE tenant_id = $1 AND request_id = $2 ORDER BY step_index, id",
    )
    .bind(h.b.uuid())
    .bind(crate::testing::parse_any(request).unwrap())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(id, approver, status)| (id.to_string(), approver, status))
        .collect()
}

async fn decide(h: &Harness, user: Uuid, assignment: &str, status: &str) -> (StatusCode, Value) {
    h.patch(
        &h.b,
        user,
        "approval-assignments",
        assignment,
        json!({"status": status}),
    )
    .await
}

/// The widget's attributes as the admin reads them.
async fn read_widget(h: &Harness, id: &str) -> Value {
    let (status, body) = h.get(&api_path(&h.b, &format!("widgets/{id}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"].clone()
}

fn meta<'a>(body: &'a Value, member: &str) -> &'a Value {
    &body["errors"][0]["meta"][member]
}

/// C3, C9, C10, C11: a submit locks the record and assigns its step; the last approval writes the
/// `approve` updates through the pipeline, attributed to the approver and recorded as `APPROVAL`
/// naming the request, and unlocks the record.
#[sqlx::test(migrations = false)]
async fn an_approval_writes_through_the_pipeline_and_unlocks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    let updates = json!({"fieldUpdates": {"approve": [{"field": "stage", "value": "APPROVED"}]}});
    process(&h, "review", json!([step("review", json!([{"user": FIRST}]))]), updates).await;
    let record = widget(&h, json!({"title": "w", "stage": "DRAFT"})).await;
    let id = submitted(&h, &record, None).await;
    let submitted = request(&h, &id).await;
    assert_eq!(
        (&submitted["status"], &submitted["currentStep"]),
        (&json!("PENDING"), &json!("review")),
        "{submitted}"
    );
    assert!(
        submitted.get("pinned").is_none(),
        "the pin is never served: {submitted}"
    );

    let (status, body) = h
        .patch(&h.b, h.b.admin, "widgets", &record, json!({"title": "edited"}))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_LOCKED"), "{body}");

    let assigned = assignments(&h, &id).await;
    assert_eq!(assigned.len(), 1, "{assigned:?}");
    assert_eq!((assigned[0].1, assigned[0].2.as_str()), (first, "PENDING"));
    let (status, body) = decide(&h, first, &assigned[0].0, "APPROVED").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let approved = request(&h, &id).await;
    assert_eq!(approved["status"], "APPROVED", "{approved}");
    assert!(approved["completedAt"].is_string(), "{approved}");
    assert_eq!(read_widget(&h, &record).await["stage"], "APPROVED");
    let mut admin = h.tdb.admin().await;
    let (source, changed_by, request_id): (String, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT change_source, changed_by, approval_request_id FROM data_record_version
         WHERE tenant_id = $1 AND record_id = $2 ORDER BY version_number DESC LIMIT 1",
    )
    .bind(h.b.uuid())
    .bind(crate::testing::parse_any(&record).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        (source.as_str(), changed_by, request_id.map(|r| r.to_string())),
        ("APPROVAL", Some(first), Some(id))
    );

    let (status, body) = h
        .patch(&h.b, h.b.admin, "widgets", &record, json!({"title": "edited"}))
        .await;
    assert_eq!(status, StatusCode::OK, "the record is unlocked: {body}");
}

/// C7: two approvers of one step decide at once: the record lock orders them, one approval
/// completes the step and the other finds its assignment cancelled.
#[sqlx::test(migrations = false)]
async fn concurrent_first_decisions_take_one(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    let second = approver(&h, SECOND).await;
    let approvers = json!([{"user": FIRST}, {"user": SECOND}]);
    process(&h, "either", json!([step("either", approvers)]), json!({})).await;
    let record = widget(&h, json!({"title": "w"})).await;
    let id = submitted(&h, &record, None).await;
    let assigned = assignments(&h, &id).await;
    let of = |user: Uuid| assigned.iter().find(|a| a.1 == user).unwrap().0.clone();
    let (one, other) = (of(first), of(second));
    let (a, b) = tokio::join!(
        decide(&h, first, &one, "APPROVED"),
        decide(&h, second, &other, "APPROVED")
    );
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT], "{} {}", a.1, b.1);
    let refused = if a.0 == StatusCode::CONFLICT { &a.1 } else { &b.1 };
    assert_eq!(code(refused), "APPROVAL_NOT_PENDING", "{refused}");
    assert_eq!(request(&h, &id).await["status"], "APPROVED");
    let mut ends: Vec<String> = assignments(&h, &id).await.into_iter().map(|a| a.2).collect();
    ends.sort();
    assert_eq!(ends, ["APPROVED", "CANCELLED"]);
}

/// C8, C9: a validation rule added after the submit refuses the `approve` update: the decision
/// changes nothing, and an approvals admin's cancel frees the record.
#[sqlx::test(migrations = false)]
async fn a_refused_outcome_changes_nothing_and_cancel_frees_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    let updates = json!({"fieldUpdates": {"approve": [{"field": "amount", "value": 7}]}});
    process(&h, "review", json!([step("review", json!([{"user": FIRST}]))]), updates).await;
    let record = widget(&h, json!({"title": "w"})).await;
    let id = submitted(&h, &record, None).await;
    let rule = json!({"collectionId": h.collection_id(&h.b, "widgets").await, "name": "too_big",
        "errorConditionFormula": "amount > 5", "errorMessage": "Too big"});
    let (status, body) = h.post(&h.b, h.b.admin, "validation-rules", rule).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let assignment = assignments(&h, &id).await.remove(0).0;
    let (status, body) = decide(&h, first, &assignment, "APPROVED").await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "APPROVAL_OUTCOME_REFUSED"),
        "{body}"
    );
    assert_eq!(
        (meta(&body, "outcome"), meta(&body, "code")),
        (&json!("approve"), &json!("VALIDATION_RULE_FAILED")),
        "{body}"
    );
    assert!(body["errors"][0].get("source").is_none(), "{body}");
    assert_eq!(request(&h, &id).await["status"], "PENDING");
    assert_eq!(assignments(&h, &id).await[0].2, "PENDING");
    assert!(read_widget(&h, &record).await["amount"].is_null());

    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "approval-requests",
            &id,
            json!({"status": "CANCELLED"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(assignments(&h, &id).await[0].2, "CANCELLED");
    let (status, body) = h
        .patch(&h.b, h.b.admin, "widgets", &record, json!({"title": "free"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C11: under `LOCKED` a delete is refused; under `ADMIN_ONLY` an owner-exempt admin's delete,
/// and a cascade from the record's master, cancel the pending request in the same transaction.
#[sqlx::test(migrations = false)]
async fn every_delete_cancels_the_pending_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "widget", "type": "MASTER_DETAIL", "reference": {"collection": "widgets"}},
    ]);
    let path = definitions_path(&h.b, None);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("parts", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The approver reads `parts` too: an approver must read the record (C5).
    let reads = json!({"profileId": h.profile(&h.b, APPROVER).await,
        "collectionId": h.collection_id(&h.b, "parts").await, "canRead": true});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-object-permissions", reads).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    converged(&h, first, |access| {
        access["objectPermissions"]["parts"]["canRead"] == true
    })
    .await;
    let steps = json!([step("review", json!([{"user": FIRST}]))]);
    let locked = process(&h, "locked", steps.clone(), json!({})).await;
    let admin_only = process(
        &h,
        "admin-only",
        steps.clone(),
        json!({"recordEditability": "ADMIN_ONLY"}),
    )
    .await;
    let parts = json!({"name": "parts-review", "displayName": "parts", "collection": "parts", "steps": steps,
        "recordEditability": "ADMIN_ONLY"});
    let (status, body) = h.post(&h.b, h.b.admin, "approval-processes", parts).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let kept = widget(&h, json!({"title": "kept"})).await;
    let first = submitted(&h, &kept, Some(&locked)).await;
    let (status, body) = h.delete(&h.b, h.b.admin, "widgets", &kept).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_LOCKED"), "{body}");
    assert_eq!(request(&h, &first).await["status"], "PENDING");

    let gone = widget(&h, json!({"title": "gone"})).await;
    let second = submitted(&h, &gone, Some(&admin_only)).await;
    let (status, body) = h.delete(&h.b, h.b.admin, "widgets", &gone).await;
    assert!(status.is_success(), "{body}");
    assert_eq!(request(&h, &second).await["status"], "CANCELLED");
    assert_eq!(assignments(&h, &second).await[0].2, "CANCELLED");

    let master = widget(&h, json!({"title": "master"})).await;
    let part = record(
        &h,
        "parts",
        json!({"title": "detail"}),
        json!({"widget": ["widgets", master]}),
    )
    .await;
    let body = json!({"data": {"type": "approval-requests", "attributes": {},
        "relationships": {"record": {"data": {"type": "parts", "id": part}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "approval-requests"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let third = resource_id(&body);
    let (status, body) = h.delete(&h.b, h.b.admin, "widgets", &master).await;
    assert!(status.is_success(), "{body}");
    assert_eq!(request(&h, &third).await["status"], "CANCELLED");
}

/// C5: an approver who is inactive, has no `API_ACCESS` or cannot read the record refuses the
/// submit with `APPROVER_UNAVAILABLE`, naming the step.
#[sqlx::test(migrations = false)]
async fn unavailable_approver_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    profile(&h, "Blind", &["API_ACCESS"], json!({"canRead": false})).await;
    profile(&h, "No Api", &[], json!({"canRead": true})).await;
    let blind = h.user(&h.b, "blind@tenant-b.example.com", "Blind").await;
    h.user(&h.b, "no-api@tenant-b.example.com", "No Api").await;
    let inactive = approver(&h, SECOND).await;
    h.write_user(&h.b, &PLATFORM, Some(inactive), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    converged(&h, blind, |access| access["systemPermissions"]["API_ACCESS"] == true).await;
    let record = widget(&h, json!({"title": "w"})).await;
    for (name, email) in [
        ("blind", "blind@tenant-b.example.com"),
        ("no-api", "no-api@tenant-b.example.com"),
        ("inactive", SECOND),
    ] {
        let chosen = process(&h, name, json!([step(name, json!([{"user": email}]))]), json!({})).await;
        let (status, body) = submit(&h, h.b.admin, &record, Some(&chosen)).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "APPROVER_UNAVAILABLE"),
            "{name}: {body}"
        );
        assert_eq!(meta(&body, "step"), &json!(name), "{body}");
    }
    let mut admin = h.tdb.admin().await;
    let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM approval_request WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(requests, 0);
}

/// C5: a `requireAll` step needs every approver it names, distinct: a field approver the record
/// leaves empty, or one that names the same user twice, refuses the submit.
#[sqlx::test(migrations = false)]
async fn require_all_refuses_a_missing_or_collapsed_approver(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    let second = approver(&h, SECOND).await;
    let all = json!([{"name": "all", "requireAll": true, "approvers": [{"user": FIRST}, {"field": "reviewer"}]}]);
    process(&h, "all", all, json!({})).await;
    for reviewer in [json!({}), json!({"reviewer": ["users", first]})] {
        let record = record(&h, "widgets", json!({"title": "w"}), reviewer.clone()).await;
        let (status, body) = submit(&h, h.b.admin, &record, None).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "APPROVER_UNAVAILABLE"),
            "{reviewer}: {body}"
        );
    }
    let reviewer = json!({"reviewer": ["users", second]});
    let record = record(&h, "widgets", json!({"title": "w"}), reviewer).await;
    let id = submitted(&h, &record, None).await;
    let mut approvers: Vec<Uuid> = assignments(&h, &id).await.into_iter().map(|a| a.1).collect();
    approvers.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(approvers, expected);
}

/// C5: a `submitterManager` approver is the submitter's `managerId`.
#[sqlx::test(migrations = false)]
async fn submitter_manager_resolves_manager_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    h.write_user(&h.b, &PLATFORM, Some(h.b.admin), json!({"managerId": first}))
        .await
        .unwrap();
    process(
        &h,
        "manager",
        json!([step("manager", json!([{"submitterManager": true}]))]),
        json!({}),
    )
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    let id = submitted(&h, &record, None).await;
    let assigned = assignments(&h, &id).await;
    assert_eq!(assigned.iter().map(|a| a.1).collect::<Vec<_>>(), [first]);
}

/// C12: a field update is saved only by a writer who could write the field themselves, and
/// never for a field kind no approval may write.
#[sqlx::test(migrations = false)]
async fn field_updates_are_checked_as_their_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    let clerk_profile = "Approvals Clerk";
    profile(
        &h,
        clerk_profile,
        &["API_ACCESS", "MANAGE_APPROVALS"],
        json!({"canRead": true}),
    )
    .await;
    let clerk = h.user(&h.b, "clerk@tenant-b.example.com", clerk_profile).await;
    converged(&h, clerk, |access| {
        access["systemPermissions"]["MANAGE_APPROVALS"] == true
    })
    .await;
    let steps = json!([step("review", json!([{"user": FIRST}]))]);
    let stage = json!({"fieldUpdates": {"approve": [{"field": "stage", "value": "APPROVED"}]}});

    let (status, body) = post_process(&h, clerk, "by-clerk", steps.clone(), stage.clone()).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "fieldUpdateNotPermitted"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/fieldUpdates/approve/0/field",
        "{body}"
    );
    let (status, body) = post_process(&h, clerk, "by-clerk", steps.clone(), json!({})).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "without the update the clerk saves it: {body}"
    );
    let (status, body) = post_process(&h, h.b.admin, "by-admin", steps.clone(), stage).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    for field in ["note", "createdBy"] {
        let updates = json!({"fieldUpdates": {"reject": [{"field": field, "value": "x"}]}});
        let (status, body) = post_process(&h, h.b.admin, "kinds", steps.clone(), updates).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {body}");
        assert_eq!(code(&body), "fieldUpdateNotAllowed", "{field}: {body}");
    }
}

/// C12: the collection's owner field cannot move to a field a process writes.
#[sqlx::test(migrations = false)]
async fn owner_field_change_to_a_written_field_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    let updates = json!({"fieldUpdates": {"approve": [{"field": "reviewer", "value": first}]}});
    process(&h, "review", json!([step("review", json!([{"user": FIRST}]))]), updates).await;
    let collection = h.collection_id(&h.b, "widgets").await.to_string();
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "collections",
            &collection,
            json!({"ownerField": "reviewer"}),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
}

/// C4: a pending request's pin keeps the fields and collection it names, and its process.
#[sqlx::test(migrations = false)]
async fn pinned_fields_block_field_and_collection_deletes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    let updates = json!({"fieldUpdates": {"approve": [{"field": "stage", "value": "APPROVED"}]}});
    let chosen = process(&h, "review", json!([step("review", json!([{"user": FIRST}]))]), updates).await;
    let record = widget(&h, json!({"title": "w"})).await;
    submitted(&h, &record, None).await;

    let collection = h.collection_id(&h.b, "widgets").await;
    let mut admin = h.tdb.admin().await;
    let stage: Uuid =
        sqlx::query_scalar("SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = 'stage'")
            .bind(h.b.uuid())
            .bind(collection)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    let (status, body) = h.delete(&h.b, h.b.admin, "fields", &stage.to_string()).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let (status, body) = h.delete(&h.b, h.b.admin, "collections", &collection.to_string()).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let (status, body) = h.delete(&h.b, h.b.admin, "approval-processes", &chosen).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(meta(&body, "pendingRequests"), &json!(1), "{body}");
}

/// C15: `approval.submit` answers the submit's refusals under the tool's error names.
#[sqlx::test(migrations = false)]
async fn submit_errors_have_flow_names(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    profile(&h, "Blind", &["API_ACCESS"], json!({"canRead": false})).await;
    let blind = h.user(&h.b, "blind@tenant-b.example.com", "Blind").await;
    converged(&h, blind, |access| access["systemPermissions"]["API_ACCESS"] == true).await;
    let record = widget(&h, json!({"title": "w"})).await;
    let (records, _) = state(&h).await;
    let tools = record_tools::tools(records);
    let tool = tools.get_step(record_tools::SUBMIT).unwrap();
    let scope = h.scope(&h.b).await;
    let call = |parameters: Value| {
        let tool = tool.clone();
        let scope = &scope;
        let admin = h.b.admin;
        let db = h.db.clone();
        async move {
            let call = ToolCall {
                tenant: scope,
                run_id: Uuid::now_v7(),
                step_id: Uuid::now_v7(),
                call_id: Uuid::now_v7(),
                flow_id: None,
                record: None,
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                root_run_id: Uuid::now_v7(),
                actor: Some(admin),
                parameters: &parameters,
                written: Some(&parameters),
                context: None,
                actor_via: None,
            };
            let prepared = tool.prepare(call).await?;
            let mut tx = db.begin_tenant(scope, kn_db::NodeBinding::root("test")).await.unwrap();
            let answer = prepared.call(&mut tx).await;
            match answer {
                Ok(output) => {
                    tx.commit().await.unwrap();
                    Ok(output)
                }
                Err(error) => {
                    tx.rollback().await.unwrap();
                    Err(error)
                }
            }
        }
    };
    let prefix = crate::testing::test_prefix("widgets");
    let prefixes = core_model::Prefixes::of([("widgets", prefix.as_str())]);
    let record_id = prefixes.wire("widgets", &record);
    let widgets = |extra: Value| {
        let mut parameters = json!({"collection": "widgets", "id": record_id});
        parameters
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        parameters
    };

    // No process applies; then a process name that does not exist.
    let error = call(widgets(json!({}))).await.err().unwrap();
    assert_eq!(error.name, record_tools::NOT_APPLICABLE);
    let error = call(widgets(json!({"process": "nothing"}))).await.err().unwrap();
    assert_eq!(error.name, record_tools::NOT_APPLICABLE);

    // An approver who cannot approve, then a record already pending.
    process(
        &h,
        "nobody",
        json!([step("nobody", json!([{"user": "blind@tenant-b.example.com"}]))]),
        json!({}),
    )
    .await;
    let error = call(widgets(json!({"process": "nobody"}))).await.err().unwrap();
    assert_eq!(error.name, record_tools::NOT_APPLICABLE);
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let mut output = None;
    for _ in 0..50 {
        match call(widgets(json!({"process": "review"}))).await {
            Err(error) if error.name == record_tools::BUSY => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            answer => {
                output = Some(answer.unwrap());
                break;
            }
        }
    }
    assert!(output.is_some());
    let error = call(widgets(json!({"process": "review"}))).await.err().unwrap();
    assert_eq!(error.name, record_tools::NOT_APPLICABLE);

    // The unlocked conflict of a pending record is the record tools' `Record.Conflict`.
    let update = tools.get_step(record_tools::UPDATE).unwrap();
    let parameters = json!({"collection": "widgets", "id": record_id, "attributes": {"title": "x"}});
    let call = ToolCall {
        tenant: &scope,
        run_id: Uuid::now_v7(),
        step_id: Uuid::now_v7(),
        call_id: Uuid::now_v7(),
        flow_id: None,
        record: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(30),
        root_run_id: Uuid::now_v7(),
        actor: Some(h.b.admin),
        parameters: &parameters,
        written: Some(&parameters),
        context: None,
        actor_via: None,
    };
    let prepared = update.prepare(call).await.unwrap();
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let error = prepared.call(&mut tx).await.err().unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(error.name, record_tools::CONFLICT);
}

/// `GET widgets/{id}` as `user`: the resource's `meta.approval`, `Null` when absent.
async fn approval_of(h: &Harness, user: Uuid, record: &str) -> Value {
    let (status, body) = h.get(&api_path(&h.b, &format!("widgets/{record}")), &h.b, user).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["meta"]["approval"].clone()
}

/// The editors' profile: `API_ACCESS`, read and edit on `widgets`, never owner-exempt.
const EDITOR: &str = "Widget Editor";

/// Kn-dev spec p3/12 C1: absent without a process; then each reader's state, from the server's
/// rules: the submitter's recall per the pin, the approver's own assignment, the approvals
/// admin's recall and cancel, and the `ADMIN_ONLY` lock per owner exemption.
#[sqlx::test(migrations = false)]
async fn approval_meta_serves_each_readers_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    profile(&h, EDITOR, &["API_ACCESS"], json!({"canRead": true, "canEdit": true})).await;
    let editor = h.user(&h.b, SECOND, EDITOR).await;
    converged(&h, editor, |access| {
        access["objectPermissions"]["widgets"]["canEdit"] == true
    })
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    assert_eq!(
        approval_of(&h, editor, &record).await,
        Value::Null,
        "no process, nothing pending"
    );

    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({"recordEditability": "ADMIN_ONLY", "allowRecall": true}),
    )
    .await;
    assert_eq!(
        approval_of(&h, editor, &record).await,
        json!({"submittable": true, "pending": null})
    );
    assert_eq!(
        approval_of(&h, first, &record).await,
        json!({"submittable": false, "pending": null}),
        "the approver may not update the record"
    );

    let (status, body) = submit(&h, editor, &record, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let request = resource_id(&body);
    let assignment = assignments(&h, &request).await[0].0.clone();
    let pending = |assignment: Option<&str>, recallable: bool, cancellable: bool, locked: bool| {
        let mut pending = json!({"request": request, "submittedBy": editor, "currentStep": "review",
            "recallable": recallable, "cancellable": cancellable,
            "locked": {"update": locked, "delete": locked}});
        if let Some(assignment) = assignment {
            pending["assignment"] = json!(assignment);
        }
        json!({"submittable": false, "pending": pending})
    };
    assert_eq!(approval_of(&h, editor, &record).await, pending(None, true, false, true));
    assert_eq!(
        approval_of(&h, first, &record).await,
        pending(Some(&assignment), false, false, true),
        "a reader who cannot update still sees the lock"
    );
    // The harness reads a body's wire ids as UUIDs, so the literal document is checked here: the ids
    // are the ones the approvals' own routes take (kn-dev spec p10/09 R14).
    let prefixes = h.registry.prefixes();
    let path = crate::testing::rewire(&api_path(&h.b, &format!("widgets/{record}")));
    let (status, body) = read_exact(h.send_exact(Method::GET, &path, &h.b, Some(first), None).await).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let served = &body["data"]["meta"]["approval"]["pending"];
    for (member, collection, stored) in [
        ("request", "approval-requests", &request),
        ("assignment", "approval-assignments", &assignment),
        ("submittedBy", "users", &editor.to_string()),
    ] {
        let wire = prefixes.wire(collection, stored);
        assert_ne!(&wire, stored, "{collection} has a prefix");
        assert_eq!(served[member], json!(wire), "{member}: {body}");
    }
    assert_eq!(
        approval_of(&h, h.b.admin, &record).await,
        pending(None, true, true, false),
        "the admin is owner-exempt under ADMIN_ONLY"
    );

    // A pin without recall: the submitter no longer recalls; the admin still does.
    let (status, body) = h
        .patch(
            &h.b,
            editor,
            "approval-requests",
            &request,
            json!({"status": "RECALLED"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let locked = process(
        &h,
        "locked",
        json!([step("locked", json!([{"user": FIRST}]))]),
        json!({"allowRecall": false}),
    )
    .await;
    let (status, body) = submit(&h, editor, &record, Some(&locked)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let approval = approval_of(&h, editor, &record).await;
    assert_eq!(approval["pending"]["recallable"], json!(false), "{approval}");
    assert_eq!(
        approval["pending"]["locked"],
        json!({"update": true, "delete": true}),
        "{approval}"
    );
    let approval = approval_of(&h, h.b.admin, &record).await;
    assert_eq!(
        (
            &approval["pending"]["recallable"],
            &approval["pending"]["locked"]["update"]
        ),
        (&json!(true), &json!(true)),
        "LOCKED refuses even the admin: {approval}"
    );
}

/// Kn-dev spec p3/12 C1: never on a list, an `include` or a write's answer.
#[sqlx::test(migrations = false)]
async fn approval_meta_never_on_lists_includes_or_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let created = json!({"data": {"type": "widgets", "attributes": {"title": "w"}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "widgets"),
            &h.b,
            Some(h.b.admin),
            Some(created),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["data"]["meta"].get("approval").is_none(), "create: {body}");
    let widget_id = resource_id(&body);
    let (status, body) = h
        .patch(&h.b, h.b.admin, "widgets", &widget_id, json!({"title": "v"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["meta"].get("approval").is_none(), "update: {body}");
    assert!(approval_of(&h, h.b.admin, &widget_id).await.is_object());

    let (status, body) = h.get(&api_path(&h.b, "widgets"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"][0]["meta"].get("approval").is_none(), "list: {body}");

    // An `include` of a pending record carries no state either.
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "widget", "type": "MASTER_DETAIL", "reference": {"collection": "widgets"}},
    ]);
    let path = definitions_path(&h.b, None);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("parts", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let part = record(
        &h,
        "parts",
        json!({"title": "p"}),
        json!({"widget": ["widgets", widget_id]}),
    )
    .await;
    submitted(&h, &widget_id, None).await;
    assert!(approval_of(&h, h.b.admin, &widget_id).await["pending"].is_object());
    let path = api_path(&h.b, &format!("parts/{part}?include=widget"));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["included"][0]["id"], json!(widget_id), "{body}");
    assert!(body["included"][0]["meta"].get("approval").is_none(), "include: {body}");
}

/// Grants Guest read on `widgets` and waits until an anonymous read reaches it.
async fn open_widgets_to_guests(h: &Harness) {
    let guest = h.profile(&h.b, "Guest").await;
    let grant = json!({"profileId": guest, "collectionId": h.collection_id(&h.b, "widgets").await, "canRead": true});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-object-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for _ in 0..200 {
        let (status, _) = h.call(Method::GET, &api_path(&h.b, "widgets"), &h.b, None, None).await;
        if status == StatusCode::OK {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the guest grant never reached the bundle");
}

/// Kn-dev spec p3/12 C1, C5: a guest reads a pending record with no `meta.approval`, and is
/// refused the requests' and assignments' record path.
#[sqlx::test(migrations = false)]
async fn approval_meta_never_for_a_guest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    submitted(&h, &record, None).await;
    open_widgets_to_guests(&h).await;
    let path = api_path(&h.b, &format!("widgets/{record}"));
    let (status, body) = h.call(Method::GET, &path, &h.b, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["data"]
            .get("meta")
            .is_none_or(|meta| meta.get("approval").is_none()),
        "{body}"
    );
}

/// Kn-dev spec p3/12 C5 (amends p3/11 C13): no guest reads requests or assignments, the record
/// path included: Guest cannot be granted either collection (a system collection), so the
/// preflight refuses every path with the guest's one answer, and the access stage refuses a guest
/// on both even if it were reached (`read_scope::cedar_access`).
#[sqlx::test(migrations = false)]
async fn record_path_refuses_guests(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    submitted(&h, &record, None).await;
    let guest = h.profile(&h.b, "Guest").await;
    for collection in ["approval-requests", "approval-assignments"] {
        let grant =
            json!({"profileId": guest, "collectionId": h.collection_id(&h.b, collection).await, "canRead": true});
        let (status, body) = h.post(&h.b, h.b.admin, "profile-object-permissions", grant).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{collection}: {body}");
    }
    open_widgets_to_guests(&h).await;
    for collection in ["approval-requests", "approval-assignments"] {
        let query = format!("{collection}?filter[collection][eq]=widgets&filter[record][eq]={record}");
        for path in [query, collection.to_owned(), format!("{collection}/_aggregate")] {
            let (status, body) = h.call(Method::GET, &api_path(&h.b, &path), &h.b, None, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {body}");
        }
    }
}

/// Kn-dev spec p3/12 C1: an approver who lost `API_ACCESS` is no longer available (spec p3/11
/// C6), so the read serves no assignment.
#[sqlx::test(migrations = false)]
async fn approval_meta_unavailable_approver_has_no_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    submitted(&h, &record, None).await;
    assert!(approval_of(&h, first, &record).await["pending"]["assignment"].is_string());

    let profile = h.profile(&h.b, APPROVER).await;
    let query =
        format!("profile-system-permissions?filter[profileId][eq]={profile}&filter[permissionName][eq]=API_ACCESS");
    let (status, body) = h.get(&api_path(&h.b, &query), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let grant = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(&h.b, h.b.admin, "profile-system-permissions", &grant).await;
    assert!(status.is_success(), "{body}");
    converged(&h, first, |access| access["systemPermissions"]["API_ACCESS"] != true).await;
    let approval = approval_of(&h, first, &record).await;
    assert!(approval["pending"].is_object(), "{approval}");
    assert!(approval["pending"].get("assignment").is_none(), "{approval}");
}

/// Kn-dev spec p3/12 C5: an assignment carries its request's collection, record and submitter,
/// copied when its step started, and `createdAt`.
#[sqlx::test(migrations = false)]
async fn assignment_copies_collection_record_and_submitter(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    submitted(&h, &record, None).await;
    let first_id = h.registry.prefixes().wire("users", &first.to_string());
    let query = format!("approval-assignments?filter[approver][eq]={first_id}&filter[status][eq]=PENDING");
    let (status, body) = h.get(&api_path(&h.b, &query), &h.b, first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let assignment = &body["data"][0];
    assert_eq!(assignment["attributes"]["collection"], "widgets", "{body}");
    assert!(assignment["attributes"]["createdAt"].is_string(), "{body}");
    assert_eq!(
        assignment["relationships"]["record"]["data"],
        json!({"type": "widgets", "id": record}),
        "{body}"
    );
    assert_eq!(
        assignment["relationships"]["submittedBy"]["data"],
        json!({"type": "users", "id": h.b.admin}),
        "{body}"
    );
}

/// Kn-dev spec p3/12 C5: the inbox's filters and sorts answer; `filter[collection]` or
/// `filter[record]` alone is `400 required` on both collections.
#[sqlx::test(migrations = false)]
async fn assignment_filters_and_sorts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let first = world(&h).await;
    process(
        &h,
        "review",
        json!([step("review", json!([{"user": FIRST}]))]),
        json!({}),
    )
    .await;
    let record = widget(&h, json!({"title": "w"})).await;
    submitted(&h, &record, None).await;
    let admin = h.b.admin;
    let first_id = h.registry.prefixes().wire("users", &first.to_string());
    let admin_id = h.registry.prefixes().wire("users", &admin.to_string());
    for (user, query) in [
        (
            first,
            format!("approval-assignments?filter[approver][eq]={first_id}&filter[status][eq]=PENDING&sort=createdAt"),
        ),
        (first, "approval-assignments?sort=-decidedAt".to_owned()),
        (
            admin,
            format!("approval-assignments?filter[submittedBy][eq]={admin_id}"),
        ),
        (
            admin,
            "approval-assignments?filter[collection][eq]=widgets&filter[record][eq]=".to_owned() + &record,
        ),
        (
            admin,
            format!("approval-assignments/_aggregate?filter[approver][eq]={first_id}&filter[status][eq]=PENDING"),
        ),
    ] {
        let (status, body) = h.get(&api_path(&h.b, &query), &h.b, user).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        if !query.contains("_aggregate") {
            assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{query}: {body}");
        }
    }
    for collection in ["approval-requests", "approval-assignments"] {
        for (query, missing) in [
            ("filter[collection][eq]=widgets".to_owned(), "filter[record]"),
            (format!("filter[record][eq]={record}"), "filter[collection]"),
        ] {
            for path in [collection.to_owned(), format!("{collection}/_aggregate")] {
                let (status, body) = h.get(&api_path(&h.b, &format!("{path}?{query}")), &h.b, first).await;
                assert_eq!(
                    (status, code(&body)),
                    (StatusCode::BAD_REQUEST, "required"),
                    "{path}?{query}: {body}"
                );
                assert_eq!(body["errors"][0]["source"]["parameter"], missing, "{body}");
            }
        }
    }
}

/// A widget of `b` at `node`, written by its admin at the root: its id.
async fn widget_at(h: &Harness, title: &str, node: Uuid) -> String {
    record(
        h,
        "widgets",
        json!({"title": title}),
        json!({"orgNode": ["org-nodes", node]}),
    )
    .await
}

/// `PATCH widgets/{id}` as `b`'s admin, moving it to `node`.
async fn move_widget(h: &Harness, id: &str, node: Uuid) -> (StatusCode, Value) {
    let body = json!({"data": {"type": "widgets", "id": id, "attributes": {},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}});
    h.call(
        Method::PATCH,
        &api_path(&h.b, &format!("widgets/{id}")),
        &h.b,
        Some(h.b.admin),
        Some(body),
    )
    .await
}

/// A move of the widget `id` to `node` by a platform writer, through a pipeline that runs the
/// record lock as the process does: the write's answer, rolled back either way.
async fn platform_move(h: &Harness, id: &str, node: Uuid) -> Result<(), WriteError> {
    let pipeline = h.pipeline.clone().with_record_lock(core_approvals::record_lock());
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let users = core_storage::UserCollections::new(h.db.clone(), Arc::new(crate::collections::Scopes(tenants)));
    users.load().await.unwrap();
    let engine = core_query::Engine::new(pipeline.clone(), users);
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let widgets = engine
        .resolve(&mut tx, "widgets", core_query::Fresh::Database { lock: false })
        .await
        .unwrap()
        .collection;
    let request = Request::testing(&PLATFORM, None, None);
    let written = pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            &widgets,
            crate::testing::parse_any(id).unwrap(),
            super::record(json!({"orgNode": node.to_string()})),
        )
        .await;
    tx.rollback().await.unwrap();
    written.map(|_| ())
}

/// Kn-dev spec p9/06 R27: a record with a pending request cannot move, by any writer: the
/// submitter's admin, an `ADMIN_ONLY` process's exempt administrator (whose field updates pass)
/// and a platform writer are all `409 RECORD_LOCKED`. Once the request is recalled, the move
/// passes.
#[sqlx::test(migrations = false)]
async fn pending_record_cannot_move(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    let north = h.region_node(&h.b, "North").await;
    let steps = json!([step("review", json!([{"user": FIRST}]))]);
    let locked = process(&h, "locked", steps.clone(), json!({})).await;
    let admin_only = process(&h, "admin-only", steps, json!({"recordEditability": "ADMIN_ONLY"})).await;

    let first = widget(&h, json!({"title": "locked"})).await;
    let request = submitted(&h, &first, Some(&locked)).await;
    let (status, body) = move_widget(&h, &first, north).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_LOCKED"), "{body}");
    let refused = platform_move(&h, &first, north).await.unwrap_err();
    assert!(
        matches!(
            refused,
            WriteError::Conflict {
                code: "RECORD_LOCKED",
                ..
            }
        ),
        "{refused:?}"
    );

    let second = widget(&h, json!({"title": "admin-only"})).await;
    submitted(&h, &second, Some(&admin_only)).await;
    let (status, body) = h
        .patch(&h.b, h.b.admin, "widgets", &second, json!({"title": "edited"}))
        .await;
    assert_eq!(status, StatusCode::OK, "the exempt administrator edits a field: {body}");
    let (status, body) = move_widget(&h, &second, north).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_LOCKED"), "{body}");
    let refused = platform_move(&h, &second, north).await.unwrap_err();
    assert!(
        matches!(
            refused,
            WriteError::Conflict {
                code: "RECORD_LOCKED",
                ..
            }
        ),
        "{refused:?}"
    );

    // Recalled, the record moves.
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "approval-requests",
            &request,
            json!({"status": "RECALLED"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(platform_move(&h, &first, north).await.is_ok());
    let (status, body) = move_widget(&h, &first, north).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Kn-dev spec p9/06 R26, R28: a request sits at its record's node, and its assignments with it;
/// an approver whose only live assignment does not cover that node (at it or an ancestor) is
/// unavailable, `409 APPROVER_UNAVAILABLE`. The same approver is assigned at a node it covers.
#[sqlx::test(migrations = false)]
async fn approver_outside_the_node_is_unavailable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    world(&h).await;
    let north = h.region_node(&h.b, "North").await;
    let south = h.region_node(&h.b, "South").await;
    let second = approver(&h, SECOND).await;
    let approvers = h.profile(&h.b, APPROVER).await;
    let (status, body) = h.assign(&h.b, h.b.admin, second, south, approvers).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The approver's root assignment ends: South's is its only live one.
    let root = h.root_of(&h.b, second).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE org_assignment SET status = 'SUSPENDED' WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(root)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let chosen = process(
        &h,
        "south",
        json!([step("south", json!([{"user": SECOND}]))]),
        json!({}),
    )
    .await;

    let in_north = widget_at(&h, "n", north).await;
    let (status, body) = submit(&h, h.b.admin, &in_north, Some(&chosen)).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "APPROVER_UNAVAILABLE"),
        "{body}"
    );
    assert_eq!(meta(&body, "step"), &json!("south"), "{body}");

    let in_south = widget_at(&h, "s", south).await;
    let id = submitted(&h, &in_south, Some(&chosen)).await;
    let assigned = assignments(&h, &id).await;
    assert_eq!(assigned.len(), 1, "{assigned:?}");
    assert_eq!(assigned[0].1, second);
    let mut admin = h.tdb.admin().await;
    let request_node: Uuid = sqlx::query_scalar("SELECT org_node_id FROM approval_request WHERE id = $1::uuid")
        .bind(&id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let assignment_node: Uuid =
        sqlx::query_scalar("SELECT org_node_id FROM approval_assignment WHERE request_id = $1::uuid")
            .bind(&id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!((request_node, assignment_node), (south, south));
}
