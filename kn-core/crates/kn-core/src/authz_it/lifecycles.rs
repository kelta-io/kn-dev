//! Kn-dev spec p10/01 over the running core: what a lifecycle does to the records, the picklist,
//! the approvals and the reads around it (R2, R10, R13, R19, R22, R23, R28). The engine's own
//! rules (the single writer, the firing, the guard) are `records_it::lifecycles`.

use super::record_tools::converged;
use super::*;

const SALES: &str = "Quote Sales";
const SALES_EMAIL: &str = "sales@tenant-b.example.com";
const READER: &str = "Quote Reader";
const READER_EMAIL: &str = "reader@tenant-b.example.com";
const STRANGER: &str = "Quote Stranger";
const STRANGER_EMAIL: &str = "stranger@tenant-b.example.com";
const APPROVER: &str = "Quote Approver";
const APPROVER_EMAIL: &str = "approver@tenant-b.example.com";

fn stage() -> Value {
    json!({"name": "stage", "type": "PICKLIST", "picklist": {
        "values": [{"value": "draft"}, {"value": "review"}, {"value": "accepted"}, {"value": "void"}],
        "restricted": true}})
}

/// `quotes` of `b`: `title`, `amount` and the picklist `stage`.
async fn quotes(h: &Harness) {
    let fields = json!([{"name": "title", "type": "STRING"}, {"name": "amount", "type": "INTEGER"}, stage()]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("quotes", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A profile `name` of `b` with `permissions` and `crud` on `quotes`, and its user `email`.
async fn user_of(h: &Harness, name: &str, email: &str, permissions: &[&str], crud: Option<Value>) -> Uuid {
    let admin = h.b.admin;
    let reads = crud.is_some();
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in permissions.iter().chain(&["API_ACCESS"]) {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    if let Some(mut object) = crud {
        object["profileId"] = json!(profile);
        object["collectionId"] = json!(h.collection_id(&h.b, "quotes").await);
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let user = h.user(&h.b, email, name).await;
    converged(h, user, move |access| {
        (access["objectPermissions"]["quotes"]["canRead"] == true) == reads
    })
    .await;
    user
}

/// The lifecycle of the quotes: `submit` and `approve` belong to an approval, `send` needs the
/// permission `MANAGE_APPROVALS`, `retract` is open to every editor.
fn graph() -> Value {
    json!({
        "name": "quote-flow", "displayName": "Quote flow", "collection": "quotes", "field": "stage",
        "initialState": "draft", "createStates": ["draft", "void"],
        "states": [{"name": "draft"}, {"name": "review"}, {"name": "accepted", "final": true}, {"name": "void", "final": true}],
        "transitions": [
            {"name": "submit", "from": ["draft"], "to": "review", "approvalOnly": true},
            {"name": "approve", "from": ["review"], "to": "accepted", "approvalOnly": true, "reason": "optional"},
            {"name": "reject", "from": ["review"], "to": "draft", "approvalOnly": true},
            {"name": "send", "from": ["draft"], "to": "review", "permission": "MANAGE_APPROVALS",
             "guard": "amount > 0", "guardMessage": "The amount must be above zero"},
            {"name": "retract", "from": ["draft", "review"], "to": "void", "reason": "required"},
        ],
    })
}

async fn lifecycle(h: &Harness, attributes: Value) -> (StatusCode, Value) {
    h.post(&h.b, h.b.admin, "lifecycles", attributes).await
}

async fn quote(h: &Harness, attributes: Value) -> String {
    let (status, body) = h.post(&h.b, h.b.admin, "quotes", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

async fn field_id(h: &Harness, name: &str) -> String {
    let mut sql = h.tdb.admin().await;
    sqlx::query_scalar::<_, Uuid>(
        "SELECT f.id FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = 'quotes' AND f.name = $2",
    )
    .bind(h.b.uuid())
    .bind(name)
    .fetch_one(&mut sql)
    .await
    .unwrap()
    .to_string()
}

fn firing(id: &str, transition: &str, attributes: Value) -> Value {
    let mut attrs = json!({"transition": transition});
    attrs
        .as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    json!({"data": {"type": "record-transitions", "attributes": attrs,
        "relationships": {"record": {"data": {"type": "quotes", "id": id}}}}})
}

async fn fire(h: &Harness, user: Uuid, id: &str, transition: &str, attributes: Value) -> (StatusCode, Value) {
    let path = api_path(&h.b, "record-transitions");
    h.call(
        Method::POST,
        &path,
        &h.b,
        Some(user),
        Some(firing(id, transition, attributes)),
    )
    .await
}

async fn read(h: &Harness, user: Uuid, rest: &str) -> (StatusCode, Value) {
    h.get(&api_path(&h.b, rest), &h.b, user).await
}

fn meta(body: &Value, member: &str) -> Value {
    body["errors"][0]["meta"][member].clone()
}

/// R2, R10: a lifecycle binds a field only when every stored value is a state; the bound field
/// cannot be deleted, a state's option cannot be removed (retiring one is allowed), and a state
/// that a record holds cannot be removed from the lifecycle.
#[sqlx::test(migrations = false)]
async fn a_lifecycle_keeps_what_records_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    quotes(&h).await;
    // A stored null is no state: binding is refused, naming the (blank) state and a bounded count.
    let held = quote(&h, json!({"title": "old", "amount": 1})).await;
    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(meta(&body, "count"), json!(1), "{body}");
    assert_eq!(meta(&body, "countCapped"), json!(false), "{body}");
    let (status, body) = h
        .patch(&h.b, h.b.admin, "quotes", &held, json!({"stage": "draft"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let lifecycle_id = resource_id(&body);
    let mut sql = h.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM record_transition WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut sql)
        .await
        .unwrap();
    assert_eq!(rows, 0, "binding writes no transition record for a stored value");

    let voided = quote(&h, json!({"title": "dead", "stage": "void"})).await;
    // R2: the field and its options.
    let stage_id = field_id(&h, "stage").await;
    let (status, body) = h.delete(&h.b, h.b.admin, "fields", &stage_id).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let without = |options: &[&str], retired: &[&str]| {
        let values: Vec<Value> = options
            .iter()
            .map(|v| json!({"value": v}))
            .chain(retired.iter().map(|v| json!({"value": v, "active": false})))
            .collect();
        json!({"picklist": {"values": values, "restricted": true}})
    };
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "fields",
            &stage_id,
            without(&["draft", "review", "accepted"], &[]),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(meta(&body, "state"), json!("void"), "{body}");
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "fields",
            &stage_id,
            without(&["draft", "review", "accepted"], &["void"]),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "retiring an option is allowed: {body}");

    // R10: a state a record holds stays: `void` is dropped from the lifecycle (its option is
    // retired, its transition and create state gone) while a quote is in it.
    let mut smaller = graph();
    smaller["states"] = json!([{"name": "draft"}, {"name": "review"}, {"name": "accepted", "final": true}]);
    smaller["createStates"] = json!(["draft"]);
    smaller["transitions"] = json!([
        {"name": "submit", "from": ["draft"], "to": "review"},
        {"name": "approve", "from": ["review"], "to": "accepted"},
    ]);
    let attributes = json!({"states": smaller["states"], "createStates": smaller["createStates"],
        "transitions": smaller["transitions"]});
    let (status, body) = h
        .patch(&h.b, h.b.admin, "lifecycles", &lifecycle_id, attributes.clone())
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(
        (meta(&body, "state"), meta(&body, "count")),
        (json!("void"), json!(1)),
        "{body}"
    );
    let (status, body) = h.delete(&h.b, h.b.admin, "quotes", &voided).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.patch(&h.b, h.b.admin, "lifecycles", &lifecycle_id, attributes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R19: `meta.transitions` on a read is per caller and per state: the permission held, the guard
/// true on the stored record, the caller's own edit; a list serves it only on request and within
/// its cap.
#[sqlx::test(migrations = false)]
async fn meta_transitions_is_per_caller_and_per_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    quotes(&h).await;
    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let edit = json!({"canRead": true, "canEdit": true, "canCreate": true});
    let sender = user_of(&h, SALES, SALES_EMAIL, &["MANAGE_APPROVALS"], Some(edit.clone())).await;
    let reader = user_of(&h, READER, READER_EMAIL, &[], Some(json!({"canRead": true}))).await;
    let editor = user_of(&h, "Quote Editor", "editor@tenant-b.example.com", &[], Some(edit)).await;
    let empty = quote(&h, json!({"title": "zero", "amount": 0})).await;
    let priced = quote(&h, json!({"title": "priced", "amount": 5})).await;

    let names = |body: &Value| -> Vec<String> {
        body["data"]["meta"]["transitions"][0]["available"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let (status, body) = read(&h, sender, &format!("quotes/{priced}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entry = &body["data"]["meta"]["transitions"][0];
    assert_eq!(
        (&entry["lifecycle"], &entry["field"], &entry["state"]),
        (&json!("quote-flow"), &json!("stage"), &json!("draft"))
    );
    assert_eq!(names(&body), ["submit", "send", "retract"], "{body}");
    assert_eq!(entry["available"][0]["approvalOnly"], true);
    assert_eq!(entry["available"][2]["reason"], "required");
    // The guard is false on a zero amount; an editor without the permission lacks `send`.
    assert_eq!(
        names(&read(&h, sender, &format!("quotes/{empty}")).await.1),
        ["submit", "retract"]
    );
    assert_eq!(
        names(&read(&h, editor, &format!("quotes/{priced}")).await.1),
        ["submit", "retract"]
    );
    // A reader may not edit: no transition is on offer.
    let (_, body) = read(&h, reader, &format!("quotes/{priced}")).await;
    assert_eq!(names(&body), Vec::<String>::new(), "{body}");

    // A list serves it on request, and within the cap.
    let (status, body) = read(&h, sender, "quotes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"][0]["meta"].get("transitions").is_none(), "{body}");
    let (status, body) = read(&h, sender, "quotes?withTransitions=true&page[size]=10").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2);
    assert!(
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["meta"]["transitions"][0]["state"] == "draft")
    );
    let (status, body) = read(&h, sender, "quotes?withTransitions=true&page[size]=101").await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "pageTooLarge"),
        "{body}"
    );
}

/// R28: a transition record is read as its record is: a reader of the quote reads its trail, a
/// stranger reads none, by list or by id; naming the record alone is `400 required`.
#[sqlx::test(migrations = false)]
async fn the_trail_is_read_as_the_record_is(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    quotes(&h).await;
    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reader = user_of(&h, READER, READER_EMAIL, &[], Some(json!({"canRead": true}))).await;
    let stranger = user_of(&h, STRANGER, STRANGER_EMAIL, &[], None).await;
    let id = quote(&h, json!({"title": "trail", "amount": 3})).await;
    let (status, body) = fire(&h, h.b.admin, &id, "retract", json!({"reason": "mistake"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let row = resource_id(&body);

    let pair = format!("record-transitions?filter[collection][eq]=quotes&filter[record][eq]={id}&sort=-createdAt");
    let (status, body) = read(&h, reader, &pair).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "the create row and the move: {body}");
    assert_eq!(rows[0]["attributes"]["toState"], "void");
    let (status, body) = read(&h, reader, &format!("record-transitions/{row}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The whole collection is the reader's, who reads every quote.
    let (status, body) = read(&h, reader, "record-transitions?filter[collection][eq]=quotes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "{body}");
    // The record alone is not a scope: refused to the reader, `400 required` to the admitted.
    let (status, body) = read(&h, reader, &format!("record-transitions?filter[record][eq]={id}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = read(&h, h.b.admin, &format!("record-transitions?filter[record][eq]={id}")).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "required"), "{body}");
    // No filter at all is no scope: the whole list stays the admin's.
    let (status, body) = read(&h, reader, "record-transitions").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // A stranger reads no quote and so none of its trail.
    let (status, body) = read(&h, stranger, &pair).await;
    assert!(
        status == StatusCode::FORBIDDEN || body["data"].as_array().is_some_and(Vec::is_empty),
        "{status} {body}"
    );
    let (status, body) = read(&h, stranger, &format!("record-transitions/{row}")).await;
    assert!(
        matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
        "{status} {body}"
    );
    let (status, body) = read(&h, stranger, "record-transitions?filter[collection][eq]=quotes").await;
    assert!(
        status == StatusCode::FORBIDDEN || body["data"].as_array().is_some_and(Vec::is_empty),
        "{status} {body}"
    );
}

/// R13, R22, R23: an approval process moves a record by naming a transition, never by a field
/// update; the outcome fires as the approval (no permission, an `approvalOnly` transition
/// admitted, the decision's comment as the reason), the record is locked meanwhile, and a failed
/// check keeps the request pending.
#[sqlx::test(migrations = false)]
async fn an_approval_moves_a_record_by_a_transition(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    quotes(&h).await;
    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let approver = user_of(&h, APPROVER, APPROVER_EMAIL, &[], Some(json!({"canRead": true}))).await;
    let steps = json!([{"name": "review", "approvers": [{"user": APPROVER_EMAIL}]}]);
    let process = |name: &str, extra: Value| {
        let mut attributes = json!({"name": name, "displayName": name, "collection": "quotes", "steps": steps});
        attributes
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        attributes
    };

    // R13: a field update of the bound field is refused on save, at its pointer.
    let by_field = json!({"fieldUpdates": {"approve": [{"field": "stage", "value": "accepted"}]}});
    let (status, body) = h
        .post(&h.b, h.b.admin, "approval-processes", process("by-field", by_field))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "transitionManaged"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/fieldUpdates/approve/0/field",
        "{body}"
    );
    // R22: a transition the lifecycle lacks is a bad reference, at its pointer.
    let missing = json!({"outcomeTransitions": {"approve": {"lifecycle": "quote-flow", "transition": "nope"}}});
    let (status, body) = h
        .post(&h.b, h.b.admin, "approval-processes", process("missing", missing))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "reference"), "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/outcomeTransitions/approve/transition",
        "{body}"
    );

    let named = |t: &str| json!({"lifecycle": "quote-flow", "transition": t});
    let outcomes = json!({"outcomeTransitions": {
        "submit": named("submit"), "approve": named("approve"), "reject": named("reject")}});
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "approval-processes",
            process("by-transition", outcomes),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let id = quote(&h, json!({"title": "q", "amount": 3})).await;
    let submit = |record: &str| {
        json!({"data": {"type": "approval-requests", "attributes": {},
            "relationships": {"record": {"data": {"type": "quotes", "id": record}}}}})
    };
    let path = api_path(&h.b, "approval-requests");
    let (status, body) = h
        .call(Method::POST, &path, &h.b, Some(h.b.admin), Some(submit(&id)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let request = resource_id(&body);
    // The submit moved the record into review, an `approvalOnly` transition fired by the approval.
    let (_, body) = read(&h, h.b.admin, &format!("quotes/{id}")).await;
    assert_eq!(body["data"]["attributes"]["stage"], "review", "{body}");
    // R23: the record is locked while the request pends, a firing included.
    let (status, body) = fire(&h, h.b.admin, &id, "retract", json!({"reason": "x"})).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_LOCKED"), "{body}");

    let mut sql = h.tdb.admin().await;
    let assignment: Uuid =
        sqlx::query_scalar("SELECT id FROM approval_assignment WHERE tenant_id = $1 AND request_id = $2")
            .bind(h.b.uuid())
            .bind(crate::testing::parse_any(&request).unwrap())
            .fetch_one(&mut sql)
            .await
            .unwrap();
    let assignment = assignment.to_string();
    let decide = |comment: Value| {
        let mut attributes = json!({"status": "APPROVED"});
        attributes
            .as_object_mut()
            .unwrap()
            .extend(comment.as_object().unwrap().clone());
        attributes
    };
    let (status, body) = h
        .patch(
            &h.b,
            approver,
            "approval-assignments",
            &assignment,
            decide(json!({"comment": "looks right"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = read(&h, h.b.admin, &format!("quotes/{id}")).await;
    assert_eq!(body["data"]["attributes"]["stage"], "accepted", "{body}");
    let (source, reason, request_id, actor): (String, Option<String>, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT change_source, reason, approval_request_id, actor_id FROM record_transition \
         WHERE tenant_id = $1 AND transition = 'approve'",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut sql)
    .await
    .unwrap();
    assert_eq!(source, "APPROVAL");
    assert_eq!(reason.as_deref(), Some("looks right"));
    assert_eq!(request_id.map(|r| r.to_string()), Some(request));
    assert_eq!(actor, Some(approver));
}

/// R22, R23: an approval whose transition no longer fits the record (it left the `from` state) fails
/// the decision with the transition's own answer, and the request stays pending.
#[sqlx::test(migrations = false)]
async fn a_failed_outcome_keeps_the_request_pending(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    quotes(&h).await;
    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let approver = user_of(&h, APPROVER, APPROVER_EMAIL, &[], Some(json!({"canRead": true}))).await;
    let steps = json!([{"name": "review", "approvers": [{"user": APPROVER_EMAIL}]}]);
    let outcomes = json!({"outcomeTransitions": {"approve": {"lifecycle": "quote-flow", "transition": "approve"}}});
    let attributes = json!({"name": "late", "displayName": "late", "collection": "quotes", "steps": steps,
        "outcomeTransitions": outcomes["outcomeTransitions"]});
    let (status, body) = h.post(&h.b, h.b.admin, "approval-processes", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The record is still in `draft`, from which `approve` does not leave.
    let id = quote(&h, json!({"title": "q", "amount": 3})).await;
    let body = json!({"data": {"type": "approval-requests", "attributes": {},
        "relationships": {"record": {"data": {"type": "quotes", "id": id}}}}});
    let path = api_path(&h.b, "approval-requests");
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let request = resource_id(&body);
    let mut sql = h.tdb.admin().await;
    let assignment: Uuid =
        sqlx::query_scalar("SELECT id FROM approval_assignment WHERE tenant_id = $1 AND request_id = $2")
            .bind(h.b.uuid())
            .bind(crate::testing::parse_any(&request).unwrap())
            .fetch_one(&mut sql)
            .await
            .unwrap();
    let (status, body) = h
        .patch(
            &h.b,
            approver,
            "approval-assignments",
            &assignment.to_string(),
            json!({"status": "APPROVED"}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "TRANSITION_NOT_ALLOWED"),
        "{body}"
    );
    let (_, body) = read(&h, h.b.admin, &format!("approval-requests/{request}")).await;
    assert_eq!(body["data"]["attributes"]["status"], "PENDING", "{body}");
    let (_, body) = read(&h, h.b.admin, &format!("quotes/{id}")).await;
    assert_eq!(body["data"]["attributes"]["stage"], "draft", "{body}");
}

/// Kn-dev spec p8/31 R3a: a member's definition marks the field a lifecycle binds, and the marker
/// stays when field security takes another field out of their view.
#[sqlx::test(migrations = false)]
async fn a_member_definition_marks_the_bound_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    quotes(&h).await;
    let reader = user_of(
        &h,
        READER,
        READER_EMAIL,
        &[],
        Some(json!({"canRead": true, "canCreate": false, "canEdit": false, "canDelete": false})),
    )
    .await;
    let fields = |body: &Value| -> Vec<(String, Value)> {
        body["data"]["attributes"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["name"].as_str().unwrap().to_owned(), f["lifecycle"].clone()))
            .collect()
    };
    let named = |fields: &[(String, Value)], name: &str| fields.iter().find(|f| f.0 == name).map(|f| f.1.clone());

    let (status, body) = read(&h, reader, "collection-definitions/quotes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(named(&fields(&body), "stage"), Some(Value::Null), "unbound: {body}");

    let (status, body) = lifecycle(&h, graph()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = read(
        &h,
        h.b.admin,
        &format!("profiles?filter[name][eq]={}", "Quote%20Reader"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hidden = json!({"profileId": body["data"][0]["id"], "fieldId": field_id(&h, "amount").await,
        "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-field-permissions", hidden).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let mut last = Value::Null;
    for _ in 0..200 {
        let (status, body) = read(&h, reader, "collection-definitions/quotes").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let fields = fields(&body);
        if named(&fields, "amount").is_none() {
            assert_eq!(named(&fields, "stage"), Some(json!("quote-flow")), "{body}");
            assert_eq!(named(&fields, "title"), Some(Value::Null), "{body}");
            return;
        }
        last = body;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the field never left the reader's view: {last}");
}
