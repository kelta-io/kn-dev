//! Just-in-time provisioning (kn-dev spec p5/07): `POST /internal/tenants/{id}/federated-users`
//! through the real core router against a real Postgres. KC-it in the spec's test map.

use futures::StreamExt;
use sha2::{Digest, Sha256};

use super::oidc_providers::{
    PROVIDERS, document, issuer_server, oidc_credential, oidc_method, provider, provider_status, serve,
    with_issuer_host,
};
use super::*;
use crate::federation::provision::{self, Body, Outcome};

const USERS: &str = "users";

/// A tenant's ready provider `idp`, an enabled `oidc` method naming it, and its `provisioning`.
struct Setup {
    h: Harness,
    issuer: String,
    provider: String,
}

/// The provisioning value most tests use: create and reapply on `example.com`, `/groups` picks
/// `Read Only` for `readers` and `Standard User` for `staff`, else `Minimum Access`.
fn rules() -> Value {
    json!({
        "create": true,
        "reapply": true,
        "emailDomains": ["example.com"],
        "profile": {
            "rules": [
                {"claim": "/groups", "oneOf": ["readers"], "profile": "Read Only"},
                {"claim": "/groups", "oneOf": ["staff"], "profile": "Standard User"},
            ],
            "default": "Minimum Access",
        },
        "attributes": {"firstName": "/given_name", "lastName": "/family_name", "locale": "/locale"},
    })
}

/// `b`'s provider `idp` (and `a`'s with the same issuer when `both`), discovered, with an
/// `oidc` method and `provisioning`.
async fn setup(pool: PgPoolOptions, connect: PgConnectOptions, provisioning: Value, both: bool) -> Setup {
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let issuer = format!("https://localhost:{port}/idp");
    serve(
        &routes,
        "/idp",
        &document(&issuer, &format!("https://localhost:{port}/idp")),
    );
    let tenants: Vec<&T> = if both { vec![&h.b, &h.a] } else { vec![&h.b] };
    let mut ids = Vec::new();
    for tenant in tenants {
        oidc_credential(&h, tenant, "idp-client", &issuer, "kn", "provisionSecret1").await;
        let id = provider(&h, tenant, "idp", &issuer, "kn", "idp-client").await;
        provider_status(&h, tenant, &id, "discovered").await;
        oidc_method(&h, tenant, "idp-sign-in", "idp", Value::Null).await;
        let (status, body) = h
            .patch(
                tenant,
                tenant.admin,
                PROVIDERS,
                &id,
                json!({"provisioning": provisioning}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        ids.push(id);
    }
    Setup {
        h,
        issuer,
        provider: ids.remove(0),
    }
}

fn subject(sub: &str) -> String {
    Sha256::digest(sub.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn create_body(issuer: &str, sub: &str, email: &str, claims: Value) -> Value {
    json!({"mode": "create", "provider": "idp", "issuer": issuer, "subjectSha256": subject(sub),
        "email": email, "claims": claims})
}

fn reapply_body(issuer: &str, sub: &str, user: Uuid, claims: Value) -> Value {
    json!({"mode": "reapply", "provider": "idp", "issuer": issuer, "subjectSha256": subject(sub),
        "userId": user, "claims": claims})
}

fn path(tenant: &T) -> String {
    format!("/internal/tenants/{}/federated-users", tenant.uuid())
}

async fn call(h: &Harness, tenant: &T, body: Value) -> (StatusCode, Value) {
    h.internal(Method::POST, &path(tenant), Some(TOKEN), Some(body)).await
}

fn user_id(answer: &Value) -> Uuid {
    answer["user"]["userId"].as_str().unwrap().parse().unwrap()
}

fn refused(status: StatusCode, body: &Value, expected: (StatusCode, &str)) {
    assert_eq!((status, code(body)), expected, "{body}");
}

async fn count(h: &Harness, tenant: &T, sql: &'static str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(sql)
        .bind(tenant.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn users(h: &Harness, tenant: &T) -> i64 {
    count(h, tenant, "SELECT count(*) FROM platform_user WHERE tenant_id = $1").await
}

async fn receipts(h: &Harness, tenant: &T) -> i64 {
    count(
        h,
        tenant,
        "SELECT count(*) FROM federated_user_receipt WHERE tenant_id = $1",
    )
    .await
}

/// The user's stored attributes as the admin reads them.
async fn stored(h: &Harness, tenant: &T, user: Uuid) -> Value {
    let (status, body) = h
        .get(&api_path(tenant, &format!("{USERS}/{user}")), tenant, tenant.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"].clone()
}

/// The audit details of `tenant` of `event_type`, once `expected` arrived (15 s at most).
async fn audited(h: &Harness, tenant: &T, event_type: &str, expected: usize) -> Vec<(Value, Option<Uuid>)> {
    let mut admin = h.tdb.admin().await;
    let mut rows = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_as::<_, (Value, Option<Uuid>)>(
            "SELECT details, actor_id FROM audit_event WHERE tenant_id = $1 AND event_type = $2 \
             ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if rows.len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

/// The user's stored profile id.
async fn profile_of(h: &Harness, tenant: &T, user: Uuid) -> Option<Uuid> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(tenant.uuid())
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Turns `user` into a `SERVICE` row, a state only the module host writes (triggers off). A service
/// row is never `PENDING_ACTIVATION` (`platform_user_service_status`), so a pending one becomes active.
async fn make_service(h: &Harness, tenant: &T, user: Uuid) {
    let mut admin = h.tdb.admin().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE platform_user SET user_type = 'SERVICE', email = NULL, username = NULL, \
         status = CASE WHEN status = 'PENDING_ACTIVATION' THEN 'ACTIVE' ELSE status END \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant.uuid())
    .bind(user)
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("SET session_replication_role = DEFAULT")
        .execute(&mut admin)
        .await
        .unwrap();
}

/// R2, C6: a create makes the user and its receipt; the same identity again answers `existing`
/// and writes nothing, even when the email changed at the IdP.
#[sqlx::test(migrations = false)]
async fn create_is_idempotent_by_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let before = users(&h, &h.b).await;
    let body = create_body(
        &issuer,
        "sub-ada",
        "ada@example.com",
        json!({"/groups": ["staff"], "/given_name": "Ada", "/family_name": "Lovelace"}),
    );
    let (status, created) = call(&h, &h.b, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["outcome"], json!("created"), "{created}");
    assert_eq!(created["user"]["status"], json!("ACTIVE"), "{created}");
    assert_eq!(created["user"]["profileName"], json!("Standard User"), "{created}");
    assert_eq!(created["user"]["firstName"], json!("Ada"), "{created}");
    assert_eq!(created["user"]["userType"], json!("INTERNAL"), "{created}");
    assert_eq!(users(&h, &h.b).await, before + 1);
    assert_eq!(receipts(&h, &h.b).await, 1);
    let user = user_id(&created);

    let (status, again) = call(&h, &h.b, body).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["outcome"], json!("existing"), "{again}");
    assert_eq!(user_id(&again), user);
    let moved = create_body(&issuer, "sub-ada", "ada.l@example.com", json!({}));
    let (status, again) = call(&h, &h.b, moved).await;
    assert_eq!(
        (status, again["outcome"].clone()),
        (StatusCode::OK, json!("existing")),
        "{again}"
    );
    assert_eq!(users(&h, &h.b).await, before + 1);
    assert_eq!(audited(&h, &h.b, provision::PROVISIONED_EVENT, 1).await.len(), 1);
}

/// C12: a create is a user write like an admin's, so the seat quota (`quota.max-users`) refuses
/// it at the limit, and nothing is written.
#[sqlx::test(migrations = false)]
async fn create_at_the_seat_limit_is_quota_exceeded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let before = users(&h, &h.b).await;
    {
        let mut admin = h.tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), $1, 'tenant', 'quota.max-users', '0', now())",
        )
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let body = create_body(&issuer, "sub-seat", "seat@example.com", json!({"/groups": ["staff"]}));
    let (status, answer) = call(&h, &h.b, body).await;
    refused(status, &answer, (StatusCode::CONFLICT, "QUOTA_EXCEEDED"));
    assert_eq!(users(&h, &h.b).await, before);
    assert_eq!(receipts(&h, &h.b).await, 0);
}

/// C6: concurrent creates of one identity make one user; every answer names it.
#[sqlx::test(migrations = false)]
async fn concurrent_creates_make_one_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let before = users(&h, &h.b).await;
    let body = create_body(&issuer, "sub-race", "race@example.com", json!({"/groups": "staff"}));
    let answers = futures::future::join_all((0..6).map(|_| call(&h, &h.b, body.clone()))).await;
    let mut ids = std::collections::BTreeSet::new();
    let mut created = 0;
    for (status, answer) in &answers {
        assert_eq!(*status, StatusCode::OK, "{answer}");
        if answer["outcome"] == json!("created") {
            created += 1;
        }
        ids.insert(user_id(answer));
    }
    assert_eq!(created, 1, "{answers:?}");
    assert_eq!(ids.len(), 1);
    assert_eq!(users(&h, &h.b).await, before + 1);
    assert_eq!(receipts(&h, &h.b).await, 1);
}

/// R3, C5: string and array claims, the first rule that holds, an absent claim, and an over-long
/// value or array, which is absent (the default applies, nothing is refused).
#[sqlx::test(migrations = false)]
async fn rules_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let long = "r".repeat(1025);
    let many: Vec<String> = (0..501).map(|i| format!("g{i}")).collect();
    for (sub, claims, expected) in [
        ("s1", json!({"/groups": ["staff", "readers"]}), "Read Only"),
        ("s2", json!({"/groups": "staff"}), "Standard User"),
        ("s3", json!({}), "Minimum Access"),
        ("s4", json!({"/groups": long}), "Minimum Access"),
        ("s5", json!({"/groups": many}), "Minimum Access"),
        ("s6", json!({"/groups": 7}), "Minimum Access"),
    ] {
        let email = format!("{sub}@example.com");
        let (status, answer) = call(&h, &h.b, create_body(&issuer, sub, &email, claims)).await;
        assert_eq!(status, StatusCode::OK, "{sub}: {answer}");
        assert_eq!(answer["user"]["profileName"], json!(expected), "{sub}: {answer}");
    }
}

/// R7: a reapply of a `SERVICE` user is `PROVISIONING_USER`.
#[sqlx::test(migrations = false)]
async fn reapply_refuses_a_service_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let user = h.user(&h.b, "svc@example.com", "Standard User").await;
    make_service(&h, &h.b, user).await;
    let (status, body) = call(&h, &h.b, reapply_body(&issuer, "svc", user, json!({}))).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_USER));
}

/// C8: a reapply of a platform-admin grant holder is `PROVISIONING_USER` and changes nothing
/// (the grant is read under the user's row lock).
#[sqlx::test(migrations = false)]
async fn reapply_refuses_a_grant_holder(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), true).await;
    let before = profile_of(&h, &h.a, h.a.admin).await;
    assert!(before.is_some());
    let (status, body) = call(
        &h,
        &h.a,
        reapply_body(&issuer, "admin", h.a.admin, json!({"/groups": "readers"})),
    )
    .await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_USER));
    assert_eq!(profile_of(&h, &h.a, h.a.admin).await, before);
}

/// R7: a receipt that names a `SERVICE` user never answers it: the create goes on as if there
/// were none.
#[sqlx::test(migrations = false)]
async fn create_never_answers_a_service_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let (status, created) = call(
        &h,
        &h.b,
        create_body(&issuer, "sub-svc", "first@example.com", json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let first = user_id(&created);
    make_service(&h, &h.b, first).await;
    let (status, again) = call(
        &h,
        &h.b,
        create_body(&issuer, "sub-svc", "second@example.com", json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["outcome"], json!("created"), "{again}");
    assert_ne!(user_id(&again), first);
}

/// R8: no token or a wrong one is `401` with no body, before the body is read.
#[sqlx::test(migrations = false)]
async fn needs_the_internal_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for token in [None, Some("not-the-token")] {
        let (status, body) = h
            .internal(Method::POST, &path(&h.b), token, Some(json!("not even a body")))
            .await;
        assert_eq!((status, body), (StatusCode::UNAUTHORIZED, Value::Null));
    }
    let (status, body) = call(&h, &h.b, json!({"mode": "create"})).await;
    refused(status, &body, (StatusCode::BAD_REQUEST, provision::INVALID_PAYLOAD));
}

/// R8, C4: the rules are the row's: a body that names a profile or status is `400`; a pointer the
/// row does not name holds nothing.
#[sqlx::test(migrations = false)]
async fn evaluates_its_own_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    for (member, value) in [
        ("profile", json!("System Administrator")),
        ("status", json!("ACTIVE")),
        ("rules", rules()),
    ] {
        let mut body = create_body(&issuer, "s", "s@example.com", json!({}));
        body[member] = value;
        let (status, answer) = call(&h, &h.b, body).await;
        refused(status, &answer, (StatusCode::BAD_REQUEST, provision::INVALID_PAYLOAD));
    }
    let (status, answer) = call(
        &h,
        &h.b,
        create_body(
            &issuer,
            "s",
            "s@example.com",
            json!({"/roles": ["staff"], "/admin": "true"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["user"]["profileName"], json!("Minimum Access"), "{answer}");
}

/// R8: each `404` and `409` of the route's order.
#[sqlx::test(migrations = false)]
async fn checks_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut provisioning = rules();
    provisioning["require"] = json!([{"claim": "/hd", "oneOf": ["example.com"]}]);
    provisioning["reapply"] = json!(false);
    let Setup {
        h, issuer, provider, ..
    } = setup(pool, connect, provisioning, false).await;
    let hd = json!({"/hd": "example.com"});
    // An unknown tenant.
    let (status, body) = h
        .internal(
            Method::POST,
            &format!("/internal/tenants/{}/federated-users", Uuid::now_v7()),
            Some(TOKEN),
            Some(create_body(&issuer, "s", "s@example.com", hd.clone())),
        )
        .await;
    refused(status, &body, (StatusCode::NOT_FOUND, "TENANT_NOT_FOUND"));
    // Another provider name, another issuer.
    let mut other = create_body(&issuer, "s", "s@example.com", hd.clone());
    other["provider"] = json!("nobody");
    let (status, body) = call(&h, &h.b, other).await;
    refused(status, &body, (StatusCode::NOT_FOUND, provision::PROVIDER_NOT_FOUND));
    let (status, body) = call(
        &h,
        &h.b,
        create_body(&format!("{issuer}/"), "s", "s@example.com", hd.clone()),
    )
    .await;
    refused(status, &body, (StatusCode::NOT_FOUND, provision::PROVIDER_NOT_FOUND));
    // Reapply off.
    let user = h.user(&h.b, "linked@example.com", "Standard User").await;
    let (status, body) = call(&h, &h.b, reapply_body(&issuer, "l", user, hd.clone())).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_OFF));
    // The domain, then the condition (meta.claim), then the email.
    let (status, body) = call(&h, &h.b, create_body(&issuer, "s", "s@example.org", json!({}))).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_DOMAIN));
    let (status, body) = call(&h, &h.b, create_body(&issuer, "s", "s@example.com", json!({}))).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_CONDITION));
    assert_eq!(body["errors"][0]["meta"]["claim"], json!("/hd"), "{body}");
    let (status, body) = call(&h, &h.b, create_body(&issuer, "s", "LINKED@example.com", hd.clone())).await;
    refused(
        status,
        &body,
        (StatusCode::CONFLICT, provision::PROVISIONING_EMAIL_TAKEN),
    );
    // A provider no enabled method names.
    let (status, body) = h
        .patch(&h.b, h.b.admin, PROVIDERS, &provider, json!({"provisioning": null}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(&h, &h.b, create_body(&issuer, "s", "s@example.com", hd)).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_OFF));
    assert_eq!(receipts(&h, &h.b).await, 0);
}

/// C11: a service profile, a delegation profile and the system `Guest` are not assignable by a
/// rule or as the default.
#[sqlx::test(migrations = false)]
async fn service_delegation_and_guest_profiles_are_not_assignable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, provider, .. } = setup(pool, connect, rules(), false).await;
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Delegate"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Both flags are system-maintained: only the module host sets them (triggers off here).
    let mut admin = h.tdb.admin().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE profile SET delegation = true, service_principal = true WHERE tenant_id = $1 AND name = 'Delegate'",
    )
    .bind(h.b.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("UPDATE profile SET service_principal = true WHERE tenant_id = $1 AND name = 'Read Only'")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("SET session_replication_role = DEFAULT")
        .execute(&mut admin)
        .await
        .unwrap();
    for name in ["Delegate", "Guest", "Read Only"] {
        let mut as_default = rules();
        as_default["profile"]["default"] = json!(name);
        let mut as_rule = rules();
        as_rule["profile"]["rules"][1]["profile"] = json!(name);
        for value in [as_default, as_rule] {
            let (status, body) = h
                .patch(&h.b, h.b.admin, PROVIDERS, &provider, json!({"provisioning": value}))
                .await;
            assert_eq!(
                (status, code(&body)),
                (StatusCode::BAD_REQUEST, "OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE"),
                "{name}: {body}"
            );
        }
    }
}

/// C8: a reapply whose rules give the stored profile and attributes answers `unchanged` and
/// writes nothing; one that differs writes once and is audited `federated-user.remapped`.
#[sqlx::test(migrations = false)]
async fn reapply_unchanged_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let claims = json!({"/groups": "staff", "/given_name": "Ada", "/family_name": "Lovelace"});
    let (status, created) = call(&h, &h.b, create_body(&issuer, "sub-r", "r@example.com", claims.clone())).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let user = user_id(&created);
    let before = stored(&h, &h.b, user).await;
    let (status, answer) = call(&h, &h.b, reapply_body(&issuer, "sub-r", user, claims)).await;
    assert_eq!(
        (status, answer["outcome"].clone()),
        (StatusCode::OK, json!("unchanged")),
        "{answer}"
    );
    assert_eq!(stored(&h, &h.b, user).await["updatedAt"], before["updatedAt"]);

    let (status, answer) = call(
        &h,
        &h.b,
        reapply_body(
            &issuer,
            "sub-r",
            user,
            json!({"/groups": "readers", "/given_name": "Ada"}),
        ),
    )
    .await;
    assert_eq!(
        (status, answer["outcome"].clone()),
        (StatusCode::OK, json!("updated")),
        "{answer}"
    );
    assert_eq!(answer["user"]["profileName"], json!("Read Only"), "{answer}");
    // An absent claim never clears the attribute.
    assert_eq!(answer["user"]["lastName"], json!("Lovelace"), "{answer}");
    let remapped = audited(&h, &h.b, provision::REMAPPED_EVENT, 1).await;
    assert_eq!(remapped.len(), 1);
    assert_eq!(remapped[0].0["changed"], json!(["profileId"]), "{remapped:?}");
    assert_eq!(remapped[0].0["toProfile"], json!("Read Only"), "{remapped:?}");
    // No rule and no default: PROVISIONING_UNMAPPED, nothing changes.
    let mut no_default = rules();
    no_default["profile"]["default"] = Value::Null;
    let id = h.profile(&h.b, "Read Only").await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE oidc_provider SET provisioning = $2 WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .bind(&no_default)
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = call(&h, &h.b, reapply_body(&issuer, "sub-r", user, json!({}))).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_UNMAPPED));
    assert_eq!(profile_of(&h, &h.b, user).await, Some(id));
}

/// C8: a reapply that would leave no usable sign-in method for a `MANAGE_USERS` holder is
/// `AUTH_METHODS_LOCKOUT` and changes nothing.
#[sqlx::test(migrations = false)]
async fn reapply_that_locks_out_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Ops"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ops = resource_id(&body);
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "profile-system-permissions",
            json!({"profileId": ops, "permissionName": "MANAGE_USERS"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = h.user(&h.b, "ops@example.com", "Ops").await;
    let method = "auth-methods";
    let path = format!("{}?filter[name]=idp-sign-in", api_path(&h.b, method));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let idp = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, method, &idp, json!({"profiles": ["Ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = format!("{}?filter[name]=password", api_path(&h.b, method));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let password = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, method, &password, json!({"enabled": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = call(
        &h,
        &h.b,
        reapply_body(&issuer, "sub-ops", user, json!({"/groups": "staff"})),
    )
    .await;
    refused(status, &body, (StatusCode::CONFLICT, "AUTH_METHODS_LOCKOUT"));
    assert_eq!(profile_of(&h, &h.b, user).await.map(|p| p.to_string()), Some(ops));
    assert!(audited(&h, &h.b, provision::REMAPPED_EVENT, 0).await.is_empty());
}

/// Kn-dev spec p9/02 R8: on a root assignment the `org-assignments` write keeps the lockout
/// guard (`409 AUTH_METHODS_LOCKOUT`), and an assignment below the root never counts toward it.
/// The spec names it `core_org_tree::assignments::it::auth_methods_lockout_is_kept`.
#[sqlx::test(migrations = false)]
async fn auth_methods_lockout_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, .. } = setup(pool, connect, rules(), false).await;
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Ops"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ops = crate::testing::parse_any(&resource_id(&body)).unwrap();
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "profile-system-permissions",
            json!({"profileId": ops, "permissionName": "MANAGE_USERS"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = h.user(&h.b, "ops@example.com", "Ops").await;
    let method = "auth-methods";
    let path = format!("{}?filter[name]=idp-sign-in", api_path(&h.b, method));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let idp = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, method, &idp, json!({"profiles": ["Ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = format!("{}?filter[name]=password", api_path(&h.b, method));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let password = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, method, &password, json!({"enabled": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // An Ops assignment below the root, the admin's: it never counts.
    let north = h.region_node(&h.b, "North").await;
    let (status, body) = h.assign(&h.b, h.b.admin, h.b.admin, north, ops).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let root = h.root_of(&h.b, user).await;
    let (status, body) = h
        .change(&h.b, h.b.admin, root, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    refused(status, &body, (StatusCode::CONFLICT, "AUTH_METHODS_LOCKOUT"));
    let (status, body) = h.delete(&h.b, h.b.admin, "org-assignments", &root.to_string()).await;
    refused(status, &body, (StatusCode::CONFLICT, "AUTH_METHODS_LOCKOUT"));
    assert_eq!(profile_of(&h, &h.b, user).await, Some(ops));
}

/// C10: an invalid attribute value is skipped and named in the audit entry; the user is still
/// created.
#[sqlx::test(migrations = false)]
async fn an_invalid_attribute_is_skipped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let (status, answer) = call(
        &h,
        &h.b,
        create_body(
            &issuer,
            "sub-a",
            "a@example.com",
            json!({"/given_name": "Ada", "/locale": "not a locale", "/family_name": "x".repeat(101)}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["user"]["firstName"], json!("Ada"), "{answer}");
    let user = user_id(&answer);
    assert_ne!(stored(&h, &h.b, user).await["locale"], json!("not a locale"));
    let entries = audited(&h, &h.b, provision::PROVISIONED_EVENT, 1).await;
    assert_eq!(entries[0].0["skipped"], json!(["lastName", "locale"]), "{entries:?}");
}

/// C10: `email` and `status` are never attributes: a row that names them is refused, and the
/// claims never move them.
#[sqlx::test(migrations = false)]
async fn email_and_status_are_never_mapped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, provider } = setup(pool, connect, rules(), false).await;
    for attribute in ["email", "status", "userType", "profileId"] {
        let mut value = rules();
        value["attributes"][attribute] = json!("/x");
        let (status, body) = h
            .patch(&h.b, h.b.admin, PROVIDERS, &provider, json!({"provisioning": value}))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{attribute}: {body}");
    }
    let (status, answer) = call(
        &h,
        &h.b,
        create_body(
            &issuer,
            "sub-e",
            "e@example.com",
            json!({"/email": "other@example.com", "/status": "INACTIVE"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["user"]["email"], json!("e@example.com"), "{answer}");
    assert_eq!(answer["user"]["status"], json!("ACTIVE"), "{answer}");
}

/// C12, C14: the write runs as the federation writer: the audit entry's actor is `system`
/// (no actor id), it holds no claim, email or subject, and the record event is published.
#[sqlx::test(migrations = false)]
async fn audit_and_events_name_the_federation_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let mut events = h
        .nats
        .client()
        .subscribe(format!("kelta.record.changed.{}.users", h.b.uuid()))
        .await
        .unwrap();
    let (status, answer) = call(
        &h,
        &h.b,
        create_body(
            &issuer,
            "sub-w",
            "w@example.com",
            json!({"/groups": "staff", "/given_name": "Wanda"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let user = user_id(&answer);
    let entries = audited(&h, &h.b, provision::PROVISIONED_EVENT, 1).await;
    let (details, actor) = &entries[0];
    assert_eq!(*actor, None);
    assert_eq!(details["provider"], json!("idp"), "{details}");
    assert_eq!(details["status"], json!("ACTIVE"), "{details}");
    assert_eq!(details["profile"], json!("Standard User"), "{details}");
    let text = details.to_string();
    for secret in ["w@example.com", "Wanda", "staff", &subject("sub-w")] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }
    let message = tokio::time::timeout(Duration::from_secs(15), events.next())
        .await
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(event["payload"]["recordId"], json!(user), "{event}");
    assert_eq!(event["userId"], Value::Null, "{event}");
}

/// C12: a reapply that changes the profile enqueues `kn.inval.principal.<userId>`.
#[sqlx::test(migrations = false)]
async fn a_profile_change_invalidates_the_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let (status, created) = call(
        &h,
        &h.b,
        create_body(&issuer, "sub-p", "p@example.com", json!({"/groups": "staff"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let user = user_id(&created);
    let mut invals = h.nats.client().subscribe("kn.inval.principal.>").await.unwrap();
    let (status, answer) = call(
        &h,
        &h.b,
        reapply_body(&issuer, "sub-p", user, json!({"/groups": "readers"})),
    )
    .await;
    assert_eq!(
        (status, answer["outcome"].clone()),
        (StatusCode::OK, json!("updated")),
        "{answer}"
    );
    let message = tokio::time::timeout(Duration::from_secs(15), invals.next())
        .await
        .unwrap()
        .unwrap();
    assert!(message.subject.ends_with(&user.to_string()), "{}", message.subject);
}

/// Isolation: the route's tenant is the URL's; another tenant's provider is not found.
#[sqlx::test(migrations = false)]
async fn another_tenants_provider_is_not_found(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let (status, body) = call(&h, &h.a, create_body(&issuer, "s", "s@example.com", json!({}))).await;
    refused(status, &body, (StatusCode::NOT_FOUND, provision::PROVIDER_NOT_FOUND));
    assert_eq!(receipts(&h, &h.a).await + receipts(&h, &h.b).await, 0);
}

/// Isolation: the same identity at two tenants with the same issuer makes a user in each; a
/// tenant's receipt never answers another's.
#[sqlx::test(migrations = false)]
async fn another_tenants_receipt_is_not_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), true).await;
    let body = create_body(&issuer, "sub-x", "x@example.com", json!({}));
    let (status, in_b) = call(&h, &h.b, body.clone()).await;
    assert_eq!(
        (status, in_b["outcome"].clone()),
        (StatusCode::OK, json!("created")),
        "{in_b}"
    );
    let (status, in_a) = call(&h, &h.a, body).await;
    assert_eq!(
        (status, in_a["outcome"].clone()),
        (StatusCode::OK, json!("created")),
        "{in_a}"
    );
    assert_ne!(user_id(&in_a), user_id(&in_b));
}

/// R8: every statement of the route names its tenant: under `predicate_only_tx` (RLS off) `b`
/// finds no provider of `a`'s, no receipt of `a`'s and no user of `a`'s.
#[sqlx::test(migrations = false)]
async fn every_statement_carries_the_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), true).await;
    let (status, in_a) = call(
        &h,
        &h.a,
        create_body(&issuer, "sub-t", "t@example.com", json!({"/groups": "staff"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{in_a}");
    // `b`'s provider moves to an issuer of its own (triggers off: a state no write reaches).
    let own = format!("{issuer}/b");
    let mut admin = h.tdb.admin().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE oidc_provider SET issuer = $2 WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .bind(&own)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);

    let scope = h.scope(&h.b).await;
    let parsed = |value: Value| -> Body { provision::parse(value.to_string().as_bytes()).unwrap() };
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    // `a`'s issuer: only `a`'s provider has it.
    let body = parsed(create_body(&issuer, "sub-t", "t@example.com", json!({})));
    let error = provision::run(&h.pipeline, &h.db, &mut tx, &body).await.unwrap_err();
    assert_eq!(error.code(), provision::PROVIDER_NOT_FOUND);
    tx.rollback().await.unwrap();

    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    // A reapply in `b` of `a`'s user finds no such user.
    let body = parsed(reapply_body(&own, "sub-t", user_id(&in_a), json!({})));
    let error = provision::run(&h.pipeline, &h.db, &mut tx, &body).await.unwrap_err();
    assert_eq!(error.code(), provision::PROVISIONING_USER);
    tx.rollback().await.unwrap();

    // The same subject and email in `b`: `a`'s receipt and user are not read, so the create
    // makes `b`'s own user.
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let body = parsed(create_body(&own, "sub-t", "t@example.com", json!({"/groups": "staff"})));
    let (outcome, answer, _, _) = provision::run(&h.pipeline, &h.db, &mut tx, &body).await.unwrap();
    assert_eq!(outcome, Outcome::Created);
    assert_ne!(user_id(&json!({"user": answer})), user_id(&in_a));
    tx.rollback().await.unwrap();
}

/// Kn-dev spec p5/03 C9 (review finding 6): a JIT user is created verified only when the request
/// says the ID token's `email_verified` was true; without it (an `emailTrust: asserted` provider's
/// user) or with `false` it starts unverified. A reapply carrying it is refused.
#[sqlx::test(migrations = false)]
async fn a_jit_user_is_verified_only_on_the_id_tokens_claim(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let claims = json!({"/groups": ["staff"]});

    let mut verified = create_body(&issuer, "sub-ver", "ver@example.com", claims.clone());
    verified["emailVerified"] = json!(true);
    let (status, created) = call(&h, &h.b, verified).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let user = user_id(&created);
    assert!(stored(&h, &h.b, user).await["emailVerifiedAt"].is_string());

    // An `asserted` provider's user: kn-identity sends no claim.
    let asserted = create_body(&issuer, "sub-asr", "asr@example.com", claims.clone());
    let (status, created) = call(&h, &h.b, asserted).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert!(stored(&h, &h.b, user_id(&created)).await["emailVerifiedAt"].is_null());

    let mut unverified = create_body(&issuer, "sub-unv", "unv@example.com", claims.clone());
    unverified["emailVerified"] = json!(false);
    let (status, created) = call(&h, &h.b, unverified).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert!(stored(&h, &h.b, user_id(&created)).await["emailVerifiedAt"].is_null());

    let mut reapply = reapply_body(&issuer, "sub-ver", user, claims);
    reapply["emailVerified"] = json!(true);
    let (status, body) = call(&h, &h.b, reapply).await;
    refused(status, &body, (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"));
}

// -----------------------------------------------------------------------------------------------
// Activation of an invited user (kn-dev spec p10/14 R1, R3)
// -----------------------------------------------------------------------------------------------

fn activate_body(issuer: &str, sub: &str, user: Uuid) -> Value {
    json!({"mode": "activate", "provider": "idp", "issuer": issuer, "subjectSha256": subject(sub),
        "userId": user, "claims": {}})
}

/// Turns the provider on for activation (it needs `linkRule: verified-email`, R1).
async fn allow_activation(h: &Harness, provider: &str) {
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            PROVIDERS,
            provider,
            json!({"linkRule": "verified-email", "activatePending": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// An invited user: `PENDING_ACTIVATION` with no verified email, as an invitation leaves it.
async fn invited(h: &Harness, email: &str) -> Uuid {
    let user = h.user(&h.b, email, "Standard User").await;
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE platform_user SET status = 'PENDING_ACTIVATION', email_verified_at = NULL \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(user)
    .execute(&mut admin)
    .await
    .unwrap();
    user
}

async fn status_of(h: &Harness, user: Uuid) -> (String, bool) {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT status, email_verified_at IS NOT NULL FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// R3: an activation writes `status: ACTIVE` and `emailVerifiedAt` as `FEDERATION`, and the
/// users write's own principal event and audit entry go with it (open claim links end on that
/// event in kn-identity, spec p2/17).
#[sqlx::test(migrations = false)]
async fn activate_writes_status_and_verified_at(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, provider } = setup(pool, connect, rules(), false).await;
    allow_activation(&h, &provider).await;
    let user = invited(&h, "grace@example.com").await;
    assert_eq!(status_of(&h, user).await, ("PENDING_ACTIVATION".to_owned(), false));
    let (status, body) = call(&h, &h.b, activate_body(&issuer, "sub-grace", user)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(status_of(&h, user).await, ("ACTIVE".to_owned(), true));
    let events = audited(&h, &h.b, provision::ACTIVATED_EVENT, 1).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0["provider"], json!("idp"));
}

/// R3: an activation of a user who is not pending (active, or a service user) is
/// `PROVISIONING_USER` and changes nothing.
#[sqlx::test(migrations = false)]
async fn activate_refuses_a_user_that_is_not_pending(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, provider } = setup(pool, connect, rules(), false).await;
    allow_activation(&h, &provider).await;
    let active = h.user(&h.b, "active@example.com", "Standard User").await;
    let (status, body) = call(&h, &h.b, activate_body(&issuer, "sub-a", active)).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_USER));
    let service = invited(&h, "svc2@example.com").await;
    make_service(&h, &h.b, service).await;
    let (status, body) = call(&h, &h.b, activate_body(&issuer, "sub-s", service)).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_USER));
    assert_eq!(status_of(&h, active).await.0, "ACTIVE");
}

/// R1: a provider without `activatePending` activates nobody.
#[sqlx::test(migrations = false)]
async fn activate_needs_the_providers_flag(pool: PgPoolOptions, connect: PgConnectOptions) {
    let Setup { h, issuer, .. } = setup(pool, connect, rules(), false).await;
    let user = invited(&h, "off@example.com").await;
    let (status, body) = call(&h, &h.b, activate_body(&issuer, "sub-off", user)).await;
    refused(status, &body, (StatusCode::CONFLICT, provision::PROVISIONING_OFF));
    assert_eq!(status_of(&h, user).await.0, "PENDING_ACTIVATION");
}
