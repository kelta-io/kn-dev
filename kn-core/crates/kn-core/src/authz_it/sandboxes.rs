//! Sandboxes (kn-dev spec p6/03), over the served routes and the job workers: the create and its
//! provision run, the copy as the owner, refresh, archive, the owner and session rules, the
//! isolation of the three writers and routability through the parent. The black-box cases are
//! kn-dev `acceptance/config/tests/sandboxes.spec.ts` and `acceptance/auth/tests/sandbox-admin.spec.ts`.

use super::*;

const SANDBOXES: &str = "sandboxes";

fn sandboxes(tenant: &T) -> String {
    admin_path(tenant, SANDBOXES)
}

fn sandbox(tenant: &T, id: &str, rest: &str) -> String {
    let path = format!("{}/{id}", sandboxes(tenant));
    if rest.is_empty() {
        path
    } else {
        format!("{path}/{rest}")
    }
}

fn new_sandbox(attributes: Value) -> Value {
    json!({"data": {"type": SANDBOXES, "attributes": attributes}})
}

fn action(kind: &str) -> Value {
    json!({"data": {"type": kind}})
}

/// A request signed with `amr` (`pat`, `oidc`, …).
async fn as_amr(
    h: &Harness,
    method: Method,
    path: &str,
    tenant: &T,
    user: Uuid,
    amr: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let path = &crate::testing::wire_path(h.registry.prefixes(), path);
    let body = body.map(|body| crate::testing::wire_body(h.registry.prefixes(), &body));
    let now = jiff::Timestamp::now().as_second();
    let assertion = h.running.sign_bound(&json!({
        "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
        "tid": tenant.uuid().to_string(), "sub": user.to_string(), "amr": amr,
        "htm": method.as_str(), "htu": path,
    }));
    let mut request = h
        .http
        .request(method, h.running.url(path))
        .header(kn_service::assertion::HEADER, assertion);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string());
    }
    read(request.send().await.unwrap()).await
}

/// Creates the sandbox `name` of `tenant` as `user`; answers the row's id.
async fn create(h: &Harness, tenant: &T, user: Uuid, name: &str, copy: bool) -> String {
    let (status, body) = h
        .call(
            Method::POST,
            &sandboxes(tenant),
            tenant,
            Some(user),
            Some(new_sandbox(json!({"name": name, "copyConfig": copy}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["status"], json!("PROVISIONING"), "{body}");
    resource_id(&body)
}

/// The row of `id`, read as `tenant`'s admin.
async fn row(h: &Harness, tenant: &T, id: &str) -> Value {
    let (status, body) = h.get(&sandbox(tenant, id, ""), tenant, tenant.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    attributes(&body).clone()
}

/// The row once its run ended: neither `PROVISIONING` nor `ARCHIVING`. A run has 2 attempts, 60 s
/// apart, so the wait of 150 s leaves room for the second one.
async fn settled(h: &Harness, tenant: &T, id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(150);
    while tokio::time::Instant::now() < deadline {
        let row = row(h, tenant, id).await;
        if !matches!(row["status"].as_str(), Some("PROVISIONING" | "ARCHIVING")) {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut admin = h.tdb.admin().await;
    let jobs: Vec<(String, i32, Option<String>)> =
        sqlx::query_as("SELECT kind, attempts, last_error FROM job_queue WHERE payload->>'sandboxId' = $1")
            .bind(id)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    panic!(
        "sandbox {id} never settled: {}; its jobs: {jobs:?}",
        row(h, tenant, id).await
    );
}

/// A sandbox that became `ACTIVE`, as a [`T`] whose admin is the owner's sandbox user.
async fn active(h: &Harness, tenant: &T, name: &str, copy: bool) -> (String, T) {
    let id = create(h, tenant, tenant.admin, name, copy).await;
    let row = settled(h, tenant, &id).await;
    assert_eq!(row["status"], json!("ACTIVE"), "{row}");
    let sandbox = T {
        id: TenantId::from_uuid(crate::testing::parse_any(row["sandboxTenantId"].as_str().unwrap()).unwrap()).unwrap(),
        slug: Box::leak(row["slug"].as_str().unwrap().to_owned().into_boxed_str()),
        admin: crate::testing::parse_any(row["adminUserId"].as_str().unwrap()).unwrap(),
    };
    (id, sandbox)
}

/// Plans a refresh of `id` as `user`.
async fn plan(h: &Harness, tenant: &T, user: Uuid, id: &str) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &sandbox(tenant, id, "refresh-plans"),
        tenant,
        Some(user),
        Some(action("sandbox-refresh-plans")),
    )
    .await
}

/// Applies the refresh `planned`, every destructive step consented.
async fn refresh(h: &Harness, tenant: &T, user: Uuid, id: &str, planned: &Value) -> (StatusCode, Value) {
    let plan = &planned["data"]["attributes"];
    let body = json!({"data": {"type": "sandbox-refreshes", "attributes": {
        "planDigest": plan["digest"], "touchesAdministrators": plan["touchesAdministrators"],
        "allowDestructive": true}}});
    h.call(
        Method::POST,
        &sandbox(tenant, id, "refreshes"),
        tenant,
        Some(user),
        Some(body),
    )
    .await
}

/// Plans, then applies, as the owner.
async fn refreshed(h: &Harness, tenant: &T, id: &str) -> Value {
    let (status, planned) = plan(h, tenant, tenant.admin, id).await;
    assert_eq!(status, StatusCode::OK, "{planned}");
    let (status, body) = refresh(h, tenant, tenant.admin, id, &planned).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn sql_row_status(h: &Harness, id: &str, status: &str) {
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE sandbox SET status = $2 WHERE id = $1")
        .bind(crate::testing::parse_any(id).unwrap())
        .bind(status)
        .execute(&mut admin)
        .await
        .unwrap();
}

async fn tenant_value(h: &Harness, tenant: Uuid, key: &str) -> Option<Value> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT value FROM setting_value WHERE tenant_id = $1 AND scope = 'tenant' AND key = $2")
        .bind(tenant)
        .bind(key)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
}

/// Sets `tenant`'s value of `key` through the platform admin's tenant settings route.
async fn set_tenant_value(h: &Harness, tenant: &T, key: &str, value: Value) {
    let path = format!("/{}/api/admin/tenants/{}/setting-values", h.a.slug, tenant.uuid());
    let body =
        json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": key, "value": value}}});
    let (status, answer) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    if status == StatusCode::CREATED {
        return;
    }
    // The tenant holds a value already (a seeded one): update it.
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    let id = answer["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
    let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
    let (status, answer) = h
        .call(
            Method::PATCH,
            &format!("{path}/{id}"),
            &h.a,
            Some(h.a.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

/// R1: a member without `MANAGE_SANDBOXES` is refused every route, anonymous is `401`.
#[sqlx::test(migrations = false)]
async fn admission_needs_manage_sandboxes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (status, body) = h.get(&sandboxes(&h.a), &h.a, member).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            &sandboxes(&h.a),
            &h.a,
            Some(member),
            Some(new_sandbox(json!({"name": "dev"}))),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h.call(Method::GET, &sandboxes(&h.a), &h.a, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

/// R2: the parent is the caller's tenant; a body that names a parent, a slug or a tenant is
/// refused at its member.
#[sqlx::test(migrations = false)]
async fn a_body_cannot_name_the_parent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for (body, pointer) in [
        (
            new_sandbox(json!({"name": "dev", "parentTenantId": h.b.uuid()})),
            "/data/attributes/parentTenantId",
        ),
        (
            new_sandbox(json!({"name": "dev", "slug": "tenant-b--dev"})),
            "/data/attributes/slug",
        ),
        (
            new_sandbox(json!({"name": "dev", "sandboxTenantId": h.b.uuid()})),
            "/data/attributes/sandboxTenantId",
        ),
        (
            json!({"data": {"type": SANDBOXES, "attributes": {"name": "dev"},
                "relationships": {"parent": {"data": {"type": "tenants", "id": h.b.uuid()}}}}}),
            "/data/relationships",
        ),
    ] {
        let (status, answer) = h
            .call(Method::POST, &sandboxes(&h.a), &h.a, Some(h.a.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["errors"][0]["source"]["pointer"], json!(pointer), "{answer}");
    }
    let mut admin = h.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM sandbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

/// Copying the admin's object grant changes the semantic security generation. The initial
/// authority's single receipt must be finalized at the end of the guarded copy, so the actual
/// Identity claim link can be used with the new generation.
#[sqlx::test(migrations = false)]
async fn initial_invitation_uses_the_copied_profile_generation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "collections",
            json!({"name":"media","displayName":"Media"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = h.collection_id(&h.a, "media").await;
    let profile = h.profile(&h.a, "System Administrator").await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "profile-object-permissions",
            json!({"profileId":profile,"collectionId":collection,"canRead":true,"canCreate":true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, dev) = active(&h, &h.a, "copy", true).await;
    let mut admin = h.tdb.admin().await;
    let (operation, initial, final_id, final_generation, created_user, origin): (Uuid,String,Uuid,String,Uuid,String) = sqlx::query_as("SELECT i.operation_id,i.subject_generation,r.id,r.subject_generation,r.user_id,r.origin FROM sandbox_initial_invitation i JOIN identity_creation_receipt r ON r.tenant_id=i.tenant_id AND r.user_id=i.user_id WHERE i.tenant_id=$1")
        .bind(dev.uuid()).fetch_one(&mut admin).await.unwrap();
    assert_eq!(operation, final_id);
    assert_eq!(created_user, dev.admin);
    assert_eq!(origin, "RUNTIME_FIRST_ADMIN");
    assert_ne!(initial, final_generation, "the copied profile changed its generation");
    let db = h.tdb.db();
    let mut tx = db.begin_platform_read("test:sandbox initial invitation").await.unwrap();
    tx.security_metadata_shared(dev.id).await.unwrap();
    let current = core_identity_data::security::target_in_platform(&mut tx, dev.id, dev.admin)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.subject_generation, final_generation);
    tx.commit().await.unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity_creation_receipt WHERE tenant_id=$1 AND user_id=$2")
            .bind(dev.uuid())
            .bind(dev.admin)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(count, 1);
}

/// R2, R3, C1, C6, C9: the sandbox is a tenant whose parent is the caller's; its copy is one apply
/// written as the owner's sandbox user with origin `sandbox-owner`; afterwards a plan is empty;
/// a sandbox made without the copy refreshes into one.
#[sqlx::test(migrations = false)]
async fn the_copy_is_one_apply_as_the_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // The parent's own configuration, which the copy carries.
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "collections",
            json!({"name": "orders", "displayName": "Orders"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (id, dev) = active(&h, &h.a, "dev", true).await;
    assert_eq!(dev.slug, "tenant-a--dev");
    let mut admin = h.tdb.admin().await;
    let parent: Option<Uuid> = sqlx::query_scalar("SELECT parent_tenant_id FROM tenant WHERE id = $1")
        .bind(dev.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(parent, Some(h.a.uuid()));
    let applies: Vec<(Option<Uuid>, Option<String>, String)> =
        sqlx::query_as("SELECT actor_id, origin, outcome FROM config_apply WHERE tenant_id = $1 ORDER BY started_at")
            .bind(dev.uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(applies.len(), 1, "{applies:?}");
    assert_eq!(applies[0].0, Some(dev.admin), "the owner's sandbox user wrote it");
    assert_eq!(applies[0].1.as_deref(), Some("sandbox-owner"));
    let copied = row(&h, &h.a, &id).await;
    assert!(
        copied["lastApplyId"].is_string() && copied["lastAppliedAt"].is_string(),
        "{copied}"
    );

    let (status, planned) = plan(&h, &h.a, h.a.admin, &id).await;
    assert_eq!(status, StatusCode::OK, "{planned}");
    assert_eq!(planned["data"]["type"], json!("sandbox-refresh-plans"), "{planned}");
    assert_eq!(planned["data"]["attributes"]["steps"], json!([]), "{planned}");

    // C9: without the copy, the sandbox holds only its package; a refresh copies.
    let (empty_id, empty) = active(&h, &h.a, "empty", false).await;
    let applies: i64 = sqlx::query_scalar("SELECT count(*) FROM config_apply WHERE tenant_id = $1")
        .bind(empty.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(applies, 0);
    refreshed(&h, &h.a, &empty_id).await;
    assert_eq!(row(&h, &h.a, &empty_id).await["status"], json!("ACTIVE"));
}

/// R4: a sandbox cannot create a sandbox.
#[sqlx::test(migrations = false)]
async fn a_sandbox_cannot_create_a_sandbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, dev) = active(&h, &h.a, "dev", false).await;
    let (status, body) = h
        .call(
            Method::POST,
            &sandboxes(&dev),
            &dev,
            Some(dev.admin),
            Some(new_sandbox(json!({"name": "x"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "SANDBOX_OF_SANDBOX"),
        "{body}"
    );
}

/// R5, R7: the name is a slug suffix that fits; a used name, archived included, conflicts with
/// the row it names.
#[sqlx::test(migrations = false)]
async fn names_fit_the_slug_and_stay_taken(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for name in ["d", "Dev", "dev--x", "dev-", &"a".repeat(64 - h.a.slug.len() - 2)] {
        let (status, body) = h
            .call(
                Method::POST,
                &sandboxes(&h.a),
                &h.a,
                Some(h.a.admin),
                Some(new_sandbox(json!({"name": name}))),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"],
            json!("/data/attributes/name"),
            "{body}"
        );
    }
    let id = create(&h, &h.a, h.a.admin, "dev", false).await;
    let (status, body) = h
        .call(
            Method::POST,
            &sandboxes(&h.a),
            &h.a,
            Some(h.a.admin),
            Some(new_sandbox(json!({"name": "dev"}))),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "unique"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["conflicting"]["id"], json!(id), "{body}");
}

/// R6: a slug another tenant took after the request fails the run with `unique`; R12: the
/// failure names its code and holds no configuration content.
#[sqlx::test(migrations = false)]
async fn a_slug_taken_after_the_request_fails_unique(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // Another tenant holds the slug only in the database: the registry learns of it later.
    h.execute(
        "UPDATE tenant SET slug = 'tenant-a--old' WHERE id = $1 AND $2 = $2",
        h.b.uuid(),
        h.b.uuid(),
    )
    .await;
    let id = create(&h, &h.a, h.a.admin, "old", true).await;
    let row = settled(&h, &h.a, &id).await;
    assert_eq!(row["status"], json!("FAILED"), "{row}");
    let failure = row["failure"].as_object().unwrap();
    assert_eq!(failure.keys().collect::<Vec<_>>(), ["code", "detail"], "{row}");
    assert!(!failure["code"].as_str().unwrap().is_empty(), "{row}");
    assert!(failure["detail"].as_str().unwrap().chars().count() <= 500, "{row}");
    let mut admin = h.tdb.admin().await;
    let tenants: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant WHERE parent_tenant_id = $1")
        .bind(h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(tenants, 0, "no second tenant");
}

/// R8, C4: only flagged definitions follow the parent: a raised parent quota reaches the sandbox
/// at a refresh, an unflagged value stays the sandbox's own.
#[sqlx::test(migrations = false)]
async fn only_flagged_values_follow_the_parent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    set_tenant_value(&h, &h.a, "quota.max-collections", json!(7)).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    assert_eq!(
        tenant_value(&h, dev.uuid(), "quota.max-collections").await,
        Some(json!(7))
    );
    set_tenant_value(&h, &h.a, "quota.max-collections", json!(9)).await;
    assert_eq!(
        tenant_value(&h, dev.uuid(), "quota.max-collections").await,
        Some(json!(7)),
        "until a refresh"
    );
    refreshed(&h, &h.a, &id).await;
    assert_eq!(
        tenant_value(&h, dev.uuid(), "quota.max-collections").await,
        Some(json!(9))
    );
    // An unflagged quota is never inherited.
    set_tenant_value(&h, &h.a, "quota.max-users", json!(3)).await;
    refreshed(&h, &h.a, &id).await;
    assert_eq!(tenant_value(&h, dev.uuid(), "quota.max-users").await, None);
}

/// R13: the parent's audit events name the sandbox tenant.
#[sqlx::test(migrations = false)]
async fn audit_events_name_the_sandbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    // A parent change, so the refresh applies.
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "collections",
            json!({"name": "orders", "displayName": "Orders"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    refreshed(&h, &h.a, &id).await;
    let mut admin = h.tdb.admin().await;
    for event in ["sandbox.created", "sandbox.refreshed"] {
        let mut found = 0;
        for _ in 0..100 {
            found = sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND event_type = $2 AND target_id = $3",
            )
            .bind(h.a.uuid())
            .bind(event)
            .bind(dev.uuid().to_string())
            .fetch_one(&mut admin)
            .await
            .unwrap();
            if found > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(found, 1, "{event}");
    }
}

/// R15, C15: neither run kind is a job type a schedule may name.
#[sqlx::test(migrations = false)]
async fn neither_job_type_can_be_scheduled(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for kind in [
        "core.sandboxes.provision",
        "core.sandboxes.archive",
        "core.sandboxes.first-admin",
    ] {
        let (status, body) = h
            .post(
                &h.a,
                h.a.admin,
                "scheduled-jobs",
                json!({"name": format!("x-{kind}"), "jobType": kind,
                "cron": "0 * * * *", "timezone": "UTC", "parameters": {}}),
            )
            .await;
        assert!(status.is_client_error(), "{kind}: {status} {body}");
    }
}

/// C5: a sandbox answers only while its parent does.
#[sqlx::test(migrations = false)]
async fn a_suspended_parent_stops_its_sandboxes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, dev) = active(&h, &h.b, "dev", false).await;
    let (status, body) = h.get(&me_resource(&dev), &dev, dev.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tenant = admin_path(&h.a, &format!("tenants/{}", h.b.uuid()));
    let suspend = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let (status, body) = h
        .call(Method::PATCH, &tenant, &h.a, Some(h.a.admin), Some(suspend))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut answered = StatusCode::OK;
    for _ in 0..100 {
        answered = h.get(&me_resource(&dev), &dev, dev.admin).await.0;
        if answered != StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_ne!(answered, StatusCode::OK, "the sandbox stopped with its parent");
    let mut admin = h.tdb.admin().await;
    let status: String = sqlx::query_scalar("SELECT status FROM tenant WHERE id = $1")
        .bind(dev.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(status, "ACTIVE", "no write to the sandbox's own status");
}

/// C6: only the owner refreshes; an inactive owner user stops refreshes; the owner's sandbox
/// user never reads the parent.
#[sqlx::test(migrations = false)]
async fn only_an_active_owner_refreshes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    let other = h
        .user(&h.a, "second@tenant-a.example.com", "System Administrator")
        .await;
    let (status, body) = plan(&h, &h.a, other, &id).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "SANDBOX_OWNER_REQUIRED"),
        "{body}"
    );

    let (status, body) = h.get(&me_resource(&h.a), &h.a, dev.admin).await;
    assert!(status.is_client_error(), "{status}: {body}");

    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE id = $1 AND tenant_id = $2",
        dev.admin,
        dev.uuid(),
    )
    .await;
    let (status, body) = plan(&h, &h.a, h.a.admin, &id).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "SANDBOX_OWNER_INACTIVE"),
        "{body}"
    );
}

/// C7: a write needs a signed-in session; a PAT may list.
#[sqlx::test(migrations = false)]
async fn a_pat_can_list_but_not_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = sandboxes(&h.a);
    let (status, body) = as_amr(&h, Method::GET, &path, &h.a, h.a.admin, "pat", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = as_amr(
        &h,
        Method::POST,
        &path,
        &h.a,
        h.a.admin,
        "pat",
        Some(new_sandbox(json!({"name": "dev"}))),
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "SANDBOX_NEEDS_SESSION"),
        "{body}"
    );
}

/// C19: a sandbox user cannot hold a platform grant.
#[sqlx::test(migrations = false)]
async fn a_sandbox_user_cannot_hold_a_platform_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, dev) = active(&h, &h.a, "dev", false).await;
    let body = json!({"data": {"type": "platform-admins", "attributes": {
        "granteeTenantId": h.registry.prefixes().wire("tenants", &dev.uuid().to_string()), "granteeUserId": h.registry.prefixes().wire("users", &dev.admin.to_string())}}});
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(&h.a, "platform-admins"),
            &h.a,
            Some(h.a.admin),
            Some(body),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "SANDBOX_USER"),
        "{body}"
    );
}

/// Lifecycle: refresh and archive wait while a run holds the row; a failed row refreshes to
/// `ACTIVE`; archive decommissions; a refresh after archive writes nothing; delete is `405`.
#[sqlx::test(migrations = false)]
async fn the_lifecycle_orders_runs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    sql_row_status(&h, &id, "PROVISIONING").await;
    let (status, body) = plan(&h, &h.a, h.a.admin, &id).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "SANDBOX_BUSY"), "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            &sandbox(&h.a, &id, "archives"),
            &h.a,
            Some(h.a.admin),
            Some(action("sandbox-archives")),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "SANDBOX_BUSY"), "{body}");

    sql_row_status(&h, &id, "FAILED").await;
    refreshed(&h, &h.a, &id).await;
    assert_eq!(row(&h, &h.a, &id).await["status"], json!("ACTIVE"));

    let (status, body) = h
        .call(Method::DELETE, &sandbox(&h.a, &id, ""), &h.a, Some(h.a.admin), None)
        .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{body}");

    let (status, body) = h
        .call(
            Method::POST,
            &sandbox(&h.a, &id, "archives"),
            &h.a,
            Some(h.a.admin),
            Some(action("sandbox-archives")),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let archived = settled(&h, &h.a, &id).await;
    assert_eq!(archived["status"], json!("ARCHIVED"), "{archived}");
    let mut admin = h.tdb.admin().await;
    let status: String = sqlx::query_scalar("SELECT status FROM tenant WHERE id = $1")
        .bind(dev.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(status, "DECOMMISSIONED");
    let (status, body) = plan(&h, &h.a, h.a.admin, &id).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "SANDBOX_ARCHIVED"),
        "{body}"
    );
}

/// Isolation: the platform tenant API ignores `parentTenantId`, and a plain tenant cannot take a
/// sandbox slug (C20).
#[sqlx::test(migrations = false)]
async fn the_tenant_api_ignores_parent_tenant_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = admin_path(&h.a, "tenants");
    let body = json!({"data": {"type": "tenants", "attributes": {"slug": "plain-c", "name": "C",
        "adminEmail": "admin@c.example.com", "parentTenantId": h.a.uuid()}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["parentTenantId"], Value::Null, "{body}");
    let mut admin = h.tdb.admin().await;
    let parent: Option<Uuid> = sqlx::query_scalar("SELECT parent_tenant_id FROM tenant WHERE slug = 'plain-c'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(parent, None);

    let body = json!({"data": {"type": "tenants", "attributes": {"slug": "tenant-a--x", "name": "X",
        "adminEmail": "admin@x.example.com"}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// Enqueues a provision run of row `id` with `token` in `tenant`'s transaction, as create does.
async fn enqueue_provision(h: &Harness, tenant: &T, id: &str, token: &str) {
    let scope = h.scope(tenant).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.sandboxes.provision");
    kn_jobs::JobQueue::core()
        .enqueue(
            &mut tx,
            &system,
            kn_jobs::NewJob::new(
                core_authz::sandboxes::PROVISION_KIND,
                json!({"sandboxId": id, "runToken": token}),
            ),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// The sandbox tenants of `parent`, the users of `sandbox` and its applies.
async fn made(h: &Harness, parent: &T, sandbox: &T) -> (i64, i64, i64) {
    let mut admin = h.tdb.admin().await;
    let mut counts = Vec::new();
    for (sql, id) in [
        ("SELECT count(*) FROM tenant WHERE parent_tenant_id = $1", parent.uuid()),
        (
            "SELECT count(*) FROM platform_user WHERE tenant_id = $1",
            sandbox.uuid(),
        ),
        ("SELECT count(*) FROM config_apply WHERE tenant_id = $1", sandbox.uuid()),
    ] {
        let n: i64 = sqlx::query_scalar(sql).bind(id).fetch_one(&mut admin).await.unwrap();
        counts.push(n);
    }
    (counts[0], counts[1], counts[2])
}

/// R15, C15: a run whose token is not its row's does nothing; a provision run again after its
/// steps committed (a crash before the row became `ACTIVE`) resumes: no second tenant, no second
/// admin, no second copy, and the row becomes `ACTIVE`.
#[sqlx::test(migrations = false)]
async fn a_resumed_run_makes_no_second_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "collections",
            json!({"name": "orders", "displayName": "Orders"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (id, dev) = active(&h, &h.a, "dev", true).await;
    let once = made(&h, &h.a, &dev).await;
    assert_eq!(once, (1, 1, 1));

    // The row as a crash after step 4 leaves it.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE sandbox SET status = 'PROVISIONING', run_token = 'resume-token' WHERE id = $1")
        .bind(crate::testing::parse_any(&id).unwrap())
        .execute(&mut admin)
        .await
        .unwrap();

    enqueue_provision(&h, &h.a, &id, "another-token").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        row(&h, &h.a, &id).await["status"],
        json!("PROVISIONING"),
        "a stranger's run did nothing"
    );

    enqueue_provision(&h, &h.a, &id, "resume-token").await;
    let resumed = settled(&h, &h.a, &id).await;
    assert_eq!(resumed["status"], json!("ACTIVE"), "{resumed}");
    assert_eq!(made(&h, &h.a, &dev).await, once);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity_creation_receipt WHERE tenant_id=$1 AND user_id=$2")
            .bind(dev.uuid())
            .bind(dev.admin)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(count, 1, "a resumed copy does not mint a second invitation");
}

/// Page: every tenant is seeded the setup route `core.sandboxes`, behind `MANAGE_SANDBOXES`, in
/// the `environments` category, showing the view `core.sandboxes` that places the block
/// `kn.sandboxes`.
#[sqlx::test(migrations = false)]
async fn the_sandboxes_page_is_seeded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let route: Value =
        sqlx::query_scalar("SELECT to_jsonb(r) FROM ui_route r WHERE tenant_id = $1 AND name = 'core.sandboxes'")
            .bind(h.a.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    let route = route.to_string();
    for wanted in ["\"/sandboxes\"", "MANAGE_SANDBOXES", "\"environments\""] {
        assert!(route.contains(wanted), "{wanted}: {route}");
    }
    let view: Value =
        sqlx::query_scalar("SELECT to_jsonb(v) FROM ui_view v WHERE tenant_id = $1 AND name = 'core.sandboxes'")
            .bind(h.a.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(view.to_string().contains("\"kn.sandboxes\""), "{view}");
}

/// C12: a create's copy consents on its own authority only to a pristine sandbox; a sandbox its
/// owner changed first fails `SANDBOX_CHANGED_BEFORE_COPY`, and nothing of the owner's is lost.
#[sqlx::test(migrations = false)]
async fn an_edit_before_the_create_copy_withdraws_its_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    let (status, body) = h
        .post(
            &dev,
            dev.admin,
            "collections",
            json!({"name": "drafts", "displayName": "Drafts"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // The create's copy runs only now, as a resumed provision does.
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE sandbox SET status = 'PROVISIONING', run_token = 'copy-token', copy_config = true WHERE id = $1",
    )
    .bind(crate::testing::parse_any(&id).unwrap())
    .execute(&mut admin)
    .await
    .unwrap();
    enqueue_provision(&h, &h.a, &id, "copy-token").await;
    let failed = settled(&h, &h.a, &id).await;
    assert_eq!(failed["status"], json!("FAILED"), "{failed}");
    assert_eq!(
        failed["failure"]["code"],
        json!("SANDBOX_CHANGED_BEFORE_COPY"),
        "{failed}"
    );
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM collection WHERE tenant_id = $1 AND name = 'drafts'")
        .bind(dev.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(kept, 1, "the owner's change stays");
}

/// Kn-dev spec p8/06 R11: a sandbox refresh has no basis an agent computes: `refresh-plans` still
/// needs the signed-in owner, so a delegated request is refused by p6/03's own rule (`403`), never
/// by the plan tier, even for a module that reads `MANAGE_SANDBOXES`.
#[sqlx::test(migrations = false)]
async fn a_delegated_refresh_plan_stays_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::module_installs::{Fixture, Version};
    let f = Fixture::new(pool, connect, &[]).await;
    let reader = Version {
        id: "sb-reader",
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": {
            "system": ["VIEW_SETUP"], "objects": [], "readOnlySystem": ["MANAGE_SANDBOXES"],
        }}),
    };
    let (_, via) = f.acting_install(&reader).await;
    let path = sandbox(&f.h.b, &Uuid::now_v7().to_string(), "refresh-plans");
    let (status, body) = f
        .delegated(
            f.h.b.admin,
            via,
            Method::POST,
            &path,
            Some(action("sandbox-refresh-plans")),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_ne!(code(&body), core_authz::agent_tier::OPERATION_NEEDS_APPROVAL, "{body}");
}

/// Kn-dev spec p9/01 R7: a sandbox, a tenant of its own, gets its own root at provisioning: its
/// id is the sandbox's tenant id, and the parent tenant's root is not shared.
#[sqlx::test(migrations = false)]
async fn a_sandbox_gets_its_own_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, sandbox) = active(&h, &h.a, "dev", false).await;
    let mut admin = h.tdb.admin().await;
    let roots: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT tenant_id, id, node_type FROM org_node WHERE parent_id IS NULL AND tenant_id IN ($1, $2) \
         ORDER BY tenant_id = $1 DESC",
    )
    .bind(h.a.id.as_uuid())
    .bind(sandbox.id.as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        roots,
        [
            (h.a.id.as_uuid(), h.a.id.as_uuid(), "root".to_owned()),
            (sandbox.id.as_uuid(), sandbox.id.as_uuid(), "root".to_owned()),
        ]
    );
}

/// Kn-dev spec p9/10 R37 (the test map's `domains_it::decommission_releases_and_deletes_before_nodes`):
/// archiving a sandbox decommissions it, which releases every host it holds and deletes its
/// domains in the decommission, so no `RESTRICT` from a domain keeps a node and no key outlives it.
pub(crate) async fn decommission_releases_and_deletes_before_nodes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    let north = h.region_node(&dev, "North").await;
    let (status, body) = super::domains::add(&h, &dev, "dev.example.com", north).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let domain = resource_id(&body);
    super::domains::hold(&h, &dev, &domain, "dev.example.com").await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE org_node_domain SET status = 'ACTIVE' WHERE id = $1::uuid")
        .bind(&domain)
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = h
        .call(
            Method::POST,
            &sandbox(&h.a, &id, "archives"),
            &h.a,
            Some(h.a.admin),
            Some(action("sandbox-archives")),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let archived = settled(&h, &h.a, &id).await;
    assert_eq!(archived["status"], json!("ARCHIVED"), "{archived}");
    assert_eq!(super::domains::held(&h, "dev.example.com").await, 0, "released");
    let domains: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node_domain WHERE tenant_id = $1")
        .bind(dev.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(domains, 0, "deleted with the decommission");
    let nodes: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node WHERE id = $1")
        .bind(north)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        nodes, 1,
        "the node stays for the tenant's later removal, no longer restricted"
    );
}

/// Kn-dev spec p9/09 R12, R33: at `node` of `t`, an email domain, a node setting value, a
/// node-bound provider (not discovered) and its disabled method.
pub(super) async fn node_identity(h: &Harness, t: &T, node: Uuid) {
    let (status, body) = super::email_domains::add(h, t, "node.example.com", node).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let value = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "org-node", "key": "ui.brand.name", "value": "North"},
        "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": node}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(t, "setting-values"),
            t,
            Some(t.admin),
            Some(value),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    bound_provider(h, t, node, "node-idp").await;
}

/// Kn-dev spec p9/09 R12: at `node` of `t`, the provider `name` (not discovered) and its
/// disabled method `<name>-sign-in`.
pub(super) async fn bound_provider(h: &Harness, t: &T, node: Uuid, name: &str) {
    let issuer = format!("https://{name}.node.example.com/realm");
    let credential = format!("{name}-client");
    super::oidc_providers::oidc_credential(h, t, &credential, &issuer, "kn", "nodeSecret1").await;
    let mut provider = super::oidc_providers::provider_attributes(name, &issuer, "kn", &credential);
    provider["orgNodeId"] = json!(node);
    let (status, body) = h.post(t, t.admin, "oidc-providers", provider).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let method = json!({"name": format!("{name}-sign-in"), "kind": "oidc", "provider": name,
        "userTypes": ["INTERNAL"], "enabled": false, "orgNodeId": node});
    let (status, body) = h.post(t, t.admin, "auth-methods", method).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// The rows of `t` [`node_identity`] writes: email domains, node values, node-bound methods and
/// node-bound providers.
pub(super) async fn node_identity_rows(h: &Harness, t: &T) -> [i64; 4] {
    [
        h.count("SELECT count(*) FROM org_node_email_domain WHERE tenant_id = $1", t)
            .await,
        h.count(
            "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
            t,
        )
        .await,
        h.count(
            "SELECT count(*) FROM auth_method WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
            t,
        )
        .await,
        h.count(
            "SELECT count(*) FROM oidc_provider WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
            t,
        )
        .await,
    ]
}

/// Kn-dev spec p9/09 R12, R33 (the test map's `sandboxes_it::a_copy_carries_no_node_bound_row`):
/// a sandbox's copy of its parent's configuration carries no email domain and no node-bound
/// provider or method; they are the parent's nodes' data, never config.
pub(crate) async fn a_copy_carries_no_node_bound_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.a, "North").await;
    node_identity(&h, &h.a, north).await;
    assert_eq!(node_identity_rows(&h, &h.a).await, [1, 1, 1, 1]);
    let (_, dev) = active(&h, &h.a, "dev", true).await;
    assert_eq!(node_identity_rows(&h, &dev).await, [0, 0, 0, 0]);
    let (status, body) = h
        .get(&api_path(&dev, "oidc-providers?filter[name]=node-idp"), &dev, dev.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "{body}");
}

/// Kn-dev spec p9/09 R33 (the test map's `email_domains_it::decommission_deletes_before_nodes`):
/// archiving a sandbox decommissions it, which deletes its email domains, its node setting
/// values, its node-bound methods and then its node-bound providers, so none keeps a node.
pub(crate) async fn decommission_deletes_node_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, dev) = active(&h, &h.a, "dev", false).await;
    let north = h.region_node(&dev, "North").await;
    node_identity(&h, &dev, north).await;
    assert_eq!(node_identity_rows(&h, &dev).await, [1, 1, 1, 1]);
    let (status, body) = h
        .call(
            Method::POST,
            &sandbox(&h.a, &id, "archives"),
            &h.a,
            Some(h.a.admin),
            Some(action("sandbox-archives")),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let archived = settled(&h, &h.a, &id).await;
    assert_eq!(archived["status"], json!("ARCHIVED"), "{archived}");
    assert_eq!(node_identity_rows(&h, &dev).await, [0, 0, 0, 0]);
    let mut admin = h.tdb.admin().await;
    let nodes: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node WHERE id = $1")
        .bind(north)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        nodes, 1,
        "the node stays for the tenant's later removal, no longer restricted"
    );
}
