//! Kn-dev spec p8/06 R9–R14 on the core process as `serve` wires it, against a real Postgres: the
//! plan routes, the plan gate's consumption, the internal reservations and the sweep's rules. The
//! test map's names are `crate::plans_it`'s, which call these bodies.

use kn_service::assertion::Amr;

use super::module_installs::{Fixture, Version};
use super::*;
use crate::operation_plans::store;

/// The setting value an approved `createSettingValue` stores.
fn setting_value() -> Value {
    json!({"data": {"type": "setting-values", "attributes": {
        "key": "query.page-size.default", "scope": "tenant", "value": 25
    }}})
}

fn plans_path(tenant: &T) -> String {
    format!("/{}/api/operation-plans", tenant.slug)
}

/// A request for `user` of tenant b signed in by `amr`, carrying `plan` as `Kn-Operation-Plan`.
async fn send(
    h: &Harness,
    (user, amr): (Uuid, Amr),
    method: Method,
    path: &str,
    plan: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let tenant = &h.b;
    let assertion = if amr == Amr::Oidc {
        h.running.assertion(tenant.uuid(), Some(user), method.as_str(), path)
    } else {
        h.running
            .signer
            .for_request_as(crate::AUDIENCE, tenant.uuid(), user, amr, method.as_str(), path)
    };
    let mut request = h
        .http
        .request(method, h.running.url(path))
        .header(kn_service::assertion::HEADER, assertion);
    if let Some(plan) = plan {
        request = request.header(kn_service::operation_plan::HEADER, plan);
    }
    if let Some(body) = body {
        request = request
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string());
    }
    read(request.send().await.unwrap()).await
}

/// `user`'s draft of `attributes` on its session.
async fn draft(h: &Harness, tenant: &T, user: Uuid, attributes: Value) -> (StatusCode, Value) {
    let body = json!({"data": {"type": "operation-plans", "attributes": attributes}});
    h.call(Method::POST, &plans_path(tenant), tenant, Some(user), Some(body))
        .await
}

/// The wire id of a setting value no tenant has (kn-dev spec p10/09 R21).
fn missing_value() -> String {
    kn_wire_id::encode(kn_wire_id::Prefix::parse("sva").unwrap(), Uuid::now_v7())
}

/// The admin of b drafts `createSettingValue`; the plan's id.
async fn drafted(h: &Harness) -> String {
    let (status, body) = draft(
        h,
        &h.b,
        h.b.admin,
        json!({"operation": "createSettingValue", "body": setting_value(), "note": "page size"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

async fn count(h: &Harness, sql: &'static str, tenant: &T) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(sql)
        .bind(tenant.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn state_of(h: &Harness, id: &str) -> String {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT state FROM operation_plan WHERE id = $1::uuid")
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

const VALUES: &str = "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND key = 'query.page-size.default'";

/// R9: a draft is `201` with `Location`, `pending`, the digest and `approveCommand`, and changes
/// nothing else.
pub(crate) async fn create_stores_and_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before = count(&h, VALUES, &h.b).await;
    let body = json!({"data": {"type": "operation-plans", "attributes": {
        "operation": "createSettingValue", "body": setting_value(), "note": "page size"
    }}});
    let response = h
        .send(Method::POST, &plans_path(&h.b), &h.b, Some(h.b.admin), Some(body))
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let (_, body) = read(response).await;
    let id = resource_id(&body);
    assert_eq!(location, format!("/{}/api/operation-plans/{id}", h.b.slug));
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["state"], "pending", "{body}");
    assert_eq!(attributes["approveCommand"], format!("kelta approve {id}"), "{body}");
    assert_eq!(attributes["method"], "POST", "{body}");
    assert_eq!(attributes["pathTemplate"], "/api/admin/setting-values", "{body}");
    assert_eq!(attributes["requestDigest"].as_str().unwrap().len(), 64, "{body}");
    assert_eq!(
        body["data"]["relationships"]["requestedBy"]["data"]["id"],
        h.b.admin.to_string()
    );
    assert!(body["data"]["relationships"]["via"]["data"].is_null(), "{body}");
    assert_eq!(count(&h, VALUES, &h.b).await, before, "drafting stores nothing else");
    assert_eq!(
        count(&h, "SELECT count(*) FROM operation_plan WHERE tenant_id = $1", &h.b).await,
        1
    );
}

/// R9: a read operation, an unknown one and a records write of a collection that is not a plan
/// collection are `422 OPERATION_NOT_PLANNABLE`.
pub(crate) async fn not_plannable_operation_is_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for attributes in [
        json!({"operation": "listConfigApplies"}),
        json!({"operation": "createRecord", "parameters": {"collection": "credentials"}, "body": {"data": {"type": "credentials"}}}),
    ] {
        let (status, body) = draft(&h, &h.b, h.b.admin, attributes).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(code(&body), crate::operation_plans::OPERATION_NOT_PLANNABLE, "{body}");
    }
}

/// R9: a `never` operation is not in `agent-tools.json`, so it is not plannable either.
pub(crate) async fn never_operation_is_not_plannable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = draft(&h, &h.b, h.b.admin, json!({"operation": "createPersonalAccessToken"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), crate::operation_plans::OPERATION_NOT_PLANNABLE, "{body}");
}

/// R9: a body its schema refuses is `400` under `/data/attributes/body`.
pub(crate) async fn a_body_against_the_schema(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let bad = json!({"data": {"type": "setting-values", "attributes": {"key": "x", "scope": "galaxy", "value": 1}}});
    let (status, body) = draft(
        &h,
        &h.b,
        h.b.admin,
        json!({"operation": "createSettingValue", "body": bad}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let pointer = body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default();
    assert!(pointer.starts_with("/data/attributes/body"), "{body}");
}

/// R9: `slug` as a parameter, or a body `tenantId` of another tenant, is `422 CROSS_TENANT_PLAN`.
pub(crate) async fn cross_tenant_plan_is_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = draft(
        &h,
        &h.b,
        h.b.admin,
        json!({"operation": "deleteSettingValue", "parameters": {"id": missing_value(), "slug": h.a.slug}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), crate::operation_plans::CROSS_TENANT_PLAN, "{body}");
}

/// R9: past `operations.plans.max-pending` a caller's next draft is `429`; a withdrawn plan frees
/// its place.
pub(crate) async fn too_many_pending_is_429(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("operations.plans.max-pending", "1")]).await;
    let id = drafted(&h).await;
    let attributes = json!({"operation": "createSettingValue", "body": setting_value()});
    let (status, body) = draft(&h, &h.b, h.b.admin, attributes.clone()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(code(&body), crate::operation_plans::TOO_MANY_PENDING_PLANS, "{body}");
    withdraw(&h, &id, h.b.admin).await;
    let (status, body) = draft(&h, &h.b, h.b.admin, attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn withdraw(h: &Harness, id: &str, user: Uuid) -> (StatusCode, Value) {
    let path = format!("{}/{id}", plans_path(&h.b));
    let body = json!({"data": {"type": "operation-plans", "id": id, "attributes": {"state": "withdrawn"}}});
    h.call(Method::PATCH, &path, &h.b, Some(user), Some(body)).await
}

/// R10: the requester withdraws a pending plan; a second withdraw is `409 CONFLICT` with
/// `meta.state`, and another caller's plan is `404`.
pub(crate) async fn withdraw_only_pending(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = drafted(&h).await;
    let member = h.user(&h.b, "member@b.example.com", "Standard User").await;
    let (status, body) = withdraw(&h, &id, member).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = withdraw(&h, &id, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["state"], "withdrawn", "{body}");
    let (status, body) = withdraw(&h, &id, h.b.admin).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["meta"]["state"], "withdrawn", "{body}");
}

/// R10, R12: a consumed plan never goes back: a second request with the header is `state`, and a
/// withdraw of an applied plan is `409`.
pub(crate) async fn states_move_forward_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = drafted(&h).await;
    let path = format!("/{}/api/admin/setting-values", h.b.slug);
    let (status, body) = send(
        &h,
        (h.b.admin, Amr::Oidc),
        Method::POST,
        &path,
        Some(&id),
        Some(setting_value()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(state_of(&h, &id).await, "applied");
    let (status, body) = send(
        &h,
        (h.b.admin, Amr::Oidc),
        Method::POST,
        &path,
        Some(&id),
        Some(setting_value()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "state", "{body}");
    let (status, _) = withdraw(&h, &id, h.b.admin).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(state_of(&h, &id).await, "applied");
}

/// R11: `applyConfigTree` needs its basis, equal to the body's `planDigest`.
pub(crate) async fn basis_required_for_config_and_module_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let digest = "a".repeat(64);
    let apply = json!({"data": {"type": "config-applies", "attributes": {"planDigest": digest, "files": []}}});
    let (status, body) = draft(
        &h,
        &h.b,
        h.b.admin,
        json!({"operation": "applyConfigTree", "body": apply}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/basis",
        "{body}"
    );
    let (status, body) = draft(
        &h,
        &h.b,
        h.b.admin,
        json!({"operation": "applyConfigTree", "body": apply, "basis": {"kind": "config", "digest": digest}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R12: the person's request with the header carries the plan out: it is `applied`, with the
/// operation's own status as its outcome.
pub(crate) async fn a_success_is_applied_with_its_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = drafted(&h).await;
    let before = count(&h, VALUES, &h.b).await;
    let path = format!("/{}/api/admin/setting-values", h.b.slug);
    let (status, body) = send(
        &h,
        (h.b.admin, Amr::Oidc),
        Method::POST,
        &path,
        Some(&id),
        Some(setting_value()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(count(&h, VALUES, &h.b).await, before + 1);
    let (status, plan) = h.get(&format!("{}/{id}", plans_path(&h.b)), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["state"], "applied", "{plan}");
    assert_eq!(plan["data"]["attributes"]["outcome"]["status"], 201, "{plan}");
}

/// R12 as D10 builds it: core reserves before the handler and records the outcome after it, so a
/// request that fails leaves the plan `failed` (never `pending`) with its error codes, and nothing
/// of the operation is stored.
pub(crate) async fn a_failure_is_failed_never_pending(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let missing = missing_value();
    let (status, body) = draft(
        &h,
        &h.b,
        h.b.admin,
        json!({"operation": "deleteSettingValue", "parameters": {"id": missing}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let path = format!("/{}/api/admin/setting-values/{missing}", h.b.slug);
    let (status, body) = send(&h, (h.b.admin, Amr::Oidc), Method::DELETE, &path, Some(&id), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (_, plan) = h.get(&format!("{}/{id}", plans_path(&h.b)), &h.b, h.b.admin).await;
    assert_eq!(plan["data"]["attributes"]["state"], "failed", "{plan}");
    assert_eq!(plan["data"]["attributes"]["outcome"]["status"], 404, "{plan}");
    assert_eq!(
        plan["data"]["attributes"]["outcome"]["errorCodes"][0],
        code(&body),
        "{plan}"
    );
}

/// R12: each refusal is `409 PLAN_MISMATCH` with its reason, and nothing runs.
pub(crate) async fn mismatch_reasons(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = drafted(&h).await;
    let before = count(&h, VALUES, &h.b).await;
    let path = format!("/{}/api/admin/setting-values", h.b.slug);
    let member = h.user(&h.b, "member@b.example.com", "Standard User").await;
    let edited = json!({"data": {"type": "setting-values", "attributes": {
        "key": "query.page-size.default", "scope": "tenant", "value": 26
    }}});
    let reindex = format!("/{}/api/admin/search-reindexes", h.b.slug);
    let cases = [
        (h.b.admin, Amr::Pat, path.as_str(), setting_value(), "session"),
        (member, Amr::Oidc, path.as_str(), setting_value(), "actor"),
        (
            h.b.admin,
            Amr::Oidc,
            reindex.as_str(),
            json!({"data": {"type": "search-reindexes"}}),
            "operation",
        ),
        (h.b.admin, Amr::Oidc, path.as_str(), edited, "digest"),
    ];
    for (user, amr, path, body, reason) in cases {
        let (status, answer) = send(&h, (user, amr), Method::POST, path, Some(&id), Some(body)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{reason}: {answer}");
        assert_eq!(code(&answer), crate::operation_plans::PLAN_MISMATCH, "{answer}");
        assert_eq!(answer["errors"][0]["meta"]["reason"], reason, "{answer}");
    }
    assert_eq!(count(&h, VALUES, &h.b).await, before, "nothing ran");
    assert_eq!(state_of(&h, &id).await, "pending");
    let unknown = Uuid::now_v7().to_string();
    let (status, answer) = send(
        &h,
        (h.b.admin, Amr::Oidc),
        Method::POST,
        &path,
        Some(&unknown),
        Some(setting_value()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["errors"][0]["meta"]["reason"], "state", "{answer}");
}

/// R9 → digest: the draft's digest is the one the received request yields.
pub(crate) async fn digest_is_canonical(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, body) = draft(
        &h,
        &h.b,
        h.b.admin,
        json!({"operation": "createSettingValue", "body": setting_value()}),
    )
    .await;
    let expected = crate::operation_plans::consume::received_digest(
        h.b.uuid(),
        "createSettingValue",
        "/api/admin/setting-values",
        None,
        &serde_json::to_vec(&setting_value()).unwrap(),
    )
    .unwrap();
    assert_eq!(body["data"]["attributes"]["requestDigest"], expected, "{body}");
}

/// The internal reservation's body for the admin of b.
fn reservation(h: &Harness, digest: &str) -> Value {
    json!({"tenantId": h.b.uuid(), "actor": h.b.admin, "amr": "oidc", "operation": "createSettingValue", "requestDigest": digest})
}

async fn digest_of(h: &Harness, id: &str) -> String {
    let (_, plan) = h.get(&format!("{}/{id}", plans_path(&h.b)), &h.b, h.b.admin).await;
    plan["data"]["attributes"]["requestDigest"].as_str().unwrap().to_owned()
}

/// R12: two reservations at once: one wins (`204`), the other is `409` reason `state`; then the
/// outcome makes it `applied`, and a second outcome is `409 CONFLICT`.
pub(crate) async fn one_wins_a_race(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = drafted(&h).await;
    let digest = digest_of(&h, &id).await;
    let path = format!("/internal/operation-plans/{id}/reservations");
    let (status, _) = h
        .internal(Method::POST, &path, None, Some(reservation(&h, &digest)))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (first, second) = tokio::join!(
        h.internal(Method::POST, &path, Some(TOKEN), Some(reservation(&h, &digest))),
        h.internal(Method::POST, &path, Some(TOKEN), Some(reservation(&h, &digest))),
    );
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::NO_CONTENT, StatusCode::CONFLICT],
        "{first:?} {second:?}"
    );
    let loser = if first.0 == StatusCode::CONFLICT {
        first.1
    } else {
        second.1
    };
    assert_eq!(loser["errors"][0]["meta"]["reason"], "state", "{loser}");
    assert_eq!(state_of(&h, &id).await, "reserved");
    let outcomes = format!("/internal/operation-plans/{id}/outcomes");
    let outcome = json!({"tenantId": h.b.uuid(), "status": 201, "errorCodes": []});
    let (status, body) = h
        .internal(Method::POST, &outcomes, Some(TOKEN), Some(outcome.clone()))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(state_of(&h, &id).await, "applied");
    let (status, _) = h.internal(Method::POST, &outcomes, Some(TOKEN), Some(outcome)).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// R12: a reserved plan with no outcome after `operations.plans.reservation-seconds` becomes
/// `unknown` (the sweep's statement, in the tenant's `TenantTx`).
pub(crate) async fn unknown_after_reservation_seconds(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.off_the_clock(&["operation-plans-sweep"]).await;
    let id = drafted(&h).await;
    let digest = digest_of(&h, &id).await;
    let path = format!("/internal/operation-plans/{id}/reservations");
    let (status, body) = h
        .internal(Method::POST, &path, Some(TOKEN), Some(reservation(&h, &digest)))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(store::abandon(&mut tx, 30, 200).await.unwrap().is_empty(), "not yet");
    tx.commit().await.unwrap();
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE operation_plan SET reserved_at = now() - interval '31 seconds' WHERE id = $1::uuid")
        .bind(&id)
        .execute(&mut admin)
        .await
        .unwrap();
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let moved = store::abandon(&mut tx, 30, 200).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(moved.len(), 1);
    assert_eq!(state_of(&h, &id).await, "unknown");
}

/// R14: expiry runs per tenant: one tenant's sweep moves only its own lapsed plans.
pub(crate) async fn expiry_runs_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.off_the_clock(&["operation-plans-sweep"]).await;
    let b = drafted(&h).await;
    let (status, body) = draft(
        &h,
        &h.a,
        h.a.admin,
        json!({"operation": "createSettingValue", "body": setting_value()}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let a = resource_id(&body);
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE operation_plan SET expires_at = now() - interval '1 second', created_at = now() - interval '2 seconds'",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    let (_, plan) = h.get(&format!("{}/{b}", plans_path(&h.b)), &h.b, h.b.admin).await;
    assert_eq!(
        plan["data"]["attributes"]["state"], "expired",
        "a lapsed plan reads as expired: {plan}"
    );
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let moved = store::expire(&mut tx, 200).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        moved.iter().map(|p| p.id.to_string()).collect::<Vec<_>>(),
        vec![b.clone()]
    );
    let stored: Vec<(String, String)> = sqlx::query_as("SELECT id::text, state FROM operation_plan ORDER BY id")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert!(stored.contains(&(b, "expired".to_owned())), "{stored:?}");
    assert!(
        stored.contains(&(a, "pending".to_owned())),
        "a's plan waits for a's sweep: {stored:?}"
    );
}

/// The module whose delegated grants these tests use: `VIEW_SETUP` in full, `MANAGE_SANDBOXES`
/// read-only.
fn reader() -> Version<'static> {
    Version {
        id: "op-planner",
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": {
            "system": ["VIEW_SETUP"],
            "objects": [],
            "readOnlySystem": ["MANAGE_SANDBOXES"],
        }}),
    }
}

/// R9: for drafting only, a delegated caller's read-only grants count: `updateSandbox`
/// (`MANAGE_SANDBOXES`, read-only here) is drafted, `createSettingValue`
/// (`CUSTOMIZE_APPLICATION`, held by neither side together) is `403`. The plan names the install.
pub(crate) async fn gate_counts_read_only_for_drafting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&reader()).await;
    let admin = f.h.b.admin;
    let path = plans_path(&f.h.b);
    let sandbox = Uuid::now_v7().to_string();
    let update = json!({"data": {"type": "operation-plans", "attributes": {
        "operation": "updateSandbox", "parameters": {"id": sandbox},
        "body": {"data": {"type": "sandboxes", "id": sandbox, "attributes": {"description": "Q3"}}}
    }}});
    let (status, body) = f.delegated(admin, via, Method::POST, &path, Some(update)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["via"]["data"]["id"],
        via.to_string(),
        "{body}"
    );
    let setting = json!({"data": {"type": "operation-plans", "attributes": {
        "operation": "createSettingValue", "body": setting_value()
    }}});
    let (status, body) = f.delegated(admin, via, Method::POST, &path, Some(setting)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R10: a delegated caller lists only its own user's plans; a session caller without
/// `VIEW_SETUP` its own; with it, every plan of the tenant.
pub(crate) async fn a_delegated_caller_reads_only_its_plans(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&reader()).await;
    let h = &f.h;
    drafted(h).await;
    let member = h.user(&h.b, "member@b.example.com", "Standard User").await;
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let theirs = store::insert(
        &mut tx,
        &store::NewPlan {
            id: Uuid::now_v7(),
            operation: "deleteSettingValue",
            method: "DELETE",
            path_template: "/api/admin/setting-values/{id}",
            parameters: &json!({"id": "x"}),
            body: &Value::Null,
            basis: None,
            note: "",
            request_digest: &"b".repeat(64),
            requested_by: member,
            via: None,
            org_assignment: None,
            ttl_seconds: 3600,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let path = plans_path(&h.b);
    let ids = |body: &Value| -> Vec<String> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                p["relationships"]["requestedBy"]["data"]["id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    let (status, body) = f.delegated(h.b.admin, via, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), vec![h.b.admin.to_string()], "{body}");
    let (status, body) = f
        .delegated(h.b.admin, via, Method::GET, &format!("{path}/{}", theirs.id), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (_, body) = h.get(&path, &h.b, member).await;
    assert_eq!(ids(&body), vec![member.to_string()], "{body}");
    let (_, body) = h.get(&format!("{path}?filter[state]=pending"), &h.b, h.b.admin).await;
    assert_eq!(ids(&body).len(), 2, "VIEW_SETUP reads the tenant's: {body}");
}

/// R10: a session caller with `VIEW_SETUP` reads every plan, another's included.
pub(crate) async fn view_setup_session_reads_all(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@b.example.com", "Standard User").await;
    let id = drafted(&h).await;
    let one = format!("{}/{id}", plans_path(&h.b));
    let (status, _) = h.get(&one, &h.b, member).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another's plan");
    let (status, body) = h.get(&one, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .get(&format!("{}?filter[state]=bogus", plans_path(&h.b)), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// `b`'s admin assigned at a new region `North` on System Administrator: North's binding.
async fn admin_at_north(h: &Harness) -> kn_service::assertion::Binding {
    let north = h.region_node(&h.b, "North").await;
    let administrator = h.profile(&h.b, "System Administrator").await;
    let (status, body) = h.assign(&h.b, h.b.admin, h.b.admin, north, administrator).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    kn_service::assertion::Binding {
        node: north,
        assignment: crate::testing::parse_any(&resource_id(&body)).unwrap(),
    }
}

/// `b`'s admin drafts `createSettingValue` at `binding`: the plan's id.
async fn drafted_at(h: &Harness, binding: kn_service::assertion::Binding) -> String {
    let body = json!({"data": {"type": "operation-plans", "attributes":
        {"operation": "createSettingValue", "body": setting_value(), "note": "page size"}}});
    let (status, body) = h
        .call_bound(binding, Method::POST, &plans_path(&h.b), &h.b, h.b.admin, Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// Kn-dev spec p9/06 R33: a plan drafted at one assignment is carried out only at it: the same
/// person, session and request at another binding is `409 PLAN_MISMATCH` with reason `binding`,
/// and nothing runs. A plan drafted at the binding that consumes it is applied.
pub(crate) async fn another_binding_is_plan_mismatch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let at_north = admin_at_north(&h).await;
    let id = drafted_at(&h, at_north).await;
    let mut admin = h.tdb.admin().await;
    let stored: Option<Uuid> = sqlx::query_scalar("SELECT org_assignment_id FROM operation_plan WHERE id = $1::uuid")
        .bind(&id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(
        stored,
        Some(at_north.assignment),
        "the plan names the drafting assignment"
    );
    let before = count(&h, VALUES, &h.b).await;
    let path = format!("/{}/api/admin/setting-values", h.b.slug);
    // The root binding: the same admin, a session, the same request.
    let (status, answer) = send(
        &h,
        (h.b.admin, Amr::Oidc),
        Method::POST,
        &path,
        Some(&id),
        Some(setting_value()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(code(&answer), crate::operation_plans::PLAN_MISMATCH, "{answer}");
    assert_eq!(answer["errors"][0]["meta"]["reason"], "binding", "{answer}");
    assert_eq!(count(&h, VALUES, &h.b).await, before, "nothing ran");
    assert_eq!(state_of(&h, &id).await, "pending");

    // Drafted at the root, the root carries it out.
    let id = drafted(&h).await;
    let (status, body) = send(
        &h,
        (h.b.admin, Amr::Oidc),
        Method::POST,
        &path,
        Some(&id),
        Some(setting_value()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(state_of(&h, &id).await, "applied");
}

/// Kn-dev spec p9/06 R33: below the root, a binding lists and reads only the plans its own
/// assignment drafted, `VIEW_SETUP` or not; the root binding with `VIEW_SETUP` reads them all.
pub(crate) async fn node_binding_lists_only_own_plans(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let at_root = drafted(&h).await;
    let at_north = admin_at_north(&h).await;
    let north_plan = drafted_at(&h, at_north).await;
    let path = plans_path(&h.b);
    let ids = |body: &Value| -> Vec<String> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let (status, body) = h.call_bound(at_north, Method::GET, &path, &h.b, h.b.admin, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), vec![north_plan.clone()], "{body}");
    let (status, body) = h
        .call_bound(
            at_north,
            Method::GET,
            &format!("{path}/{at_root}"),
            &h.b,
            h.b.admin,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the root's plan from North: {body}");
    let (status, body) = h
        .call_bound(
            at_north,
            Method::GET,
            &format!("{path}/{north_plan}"),
            &h.b,
            h.b.admin,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut all = ids(&body);
    all.sort();
    let mut expected = vec![at_root, north_plan];
    expected.sort();
    assert_eq!(all, expected, "the root reads every plan: {body}");
}
