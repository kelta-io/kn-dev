//! `auth-methods` (kn-dev spec p5/02 C1, C3, C15, access attributes) through the real core router,
//! the config plan and apply, the package loader, reset and provisioning, against a real Postgres.

use super::apply_prereqs::pat;
use super::config_plan::item_path;
use super::*;

const TYPE: &str = "auth-methods";
const LOCKOUT: &str = "AUTH_METHODS_LOCKOUT";
const NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";

/// The tenant's row `name` as the API answers it.
async fn row(h: &Harness, tenant: &T, name: &str) -> Value {
    let path = format!("{}?filter[name]={name}", api_path(tenant, TYPE));
    let (status, body) = h.get(&path, tenant, tenant.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"][0].clone()
}

async fn password_id(h: &Harness, tenant: &T) -> String {
    row(h, tenant, "password").await["id"].as_str().unwrap().to_owned()
}

/// Writes `sql` (binding the tenant) as the superuser with triggers off: a state no write path
/// can reach, for the guard to find.
async fn force(h: &Harness, tenant: &T, sql: &'static str) {
    let mut admin = h.tdb.admin().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(sql).bind(tenant.uuid()).execute(&mut admin).await.unwrap();
    sqlx::query("SET session_replication_role = origin")
        .execute(&mut admin)
        .await
        .unwrap();
}

async fn enabled_internal(h: &Harness, tenant: &T) -> i64 {
    h.count(
        "SELECT count(*) FROM auth_method WHERE tenant_id = $1 AND enabled \
         AND user_types @> '[\"INTERNAL\"]'::jsonb",
        tenant,
    )
    .await
}

async fn reset_item(h: &Harness, tenant: &T, key: &str) -> (StatusCode, Value) {
    let path = format!("/{}/api/admin/config/item-resets", tenant.slug);
    let body = json!({"data": {"type": "config-item-resets", "attributes": {"configType": TYPE, "key": key}}});
    h.call(Method::POST, &path, tenant, Some(tenant.admin), Some(body))
        .await
}

/// C1: the seeded row reads back; a label edit and a revert land in the config history; a second
/// row of one kind is `409 AUTH_METHOD_DUPLICATE` naming the existing row; disabling or deleting
/// the last method is `409 AUTH_METHODS_LOCKOUT` with `meta.userType`.
#[sqlx::test(migrations = false)]
async fn crud_and_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let seeded = row(&h, &h.a, "password").await;
    assert_eq!(
        seeded["attributes"]["userTypes"],
        json!(["INTERNAL", "PORTAL"]),
        "{seeded}"
    );
    assert_eq!(seeded["attributes"]["mfa"], json!({"required": "never"}));
    assert_eq!(seeded["attributes"]["position"], json!(100));
    let id = password_id(&h, &h.a).await;

    let (status, body) = h
        .patch(&h.a, h.a.admin, TYPE, &id, json!({"label": "Email and password"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            TYPE,
            &id,
            json!({"mfa": {"required": "never"}, "position": 5}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = format!(
        "/{}/api/admin/config/audit?filter[configType][eq]={TYPE}&filter[recordUUID][eq]={id}",
        h.a.slug
    );
    let (status, history) = h.get(&audit, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{history}");
    let changed: Vec<Value> = history["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["attributes"]["changedFields"].clone())
        .collect();
    assert!(changed.iter().any(|f| f.to_string().contains("label")), "{history}");
    assert!(changed.iter().any(|f| f.to_string().contains("position")), "{history}");

    let (status, body) = h
        .post(&h.a, h.a.admin, TYPE, json!({"name": "second", "kind": "password"}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "AUTH_METHOD_DUPLICATE"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["existing"], json!("password"), "{body}");

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            TYPE,
            json!({"name": "robots", "kind": "password", "userTypes": ["ROBOT"]}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/userTypes/0"),
        "{body}"
    );

    for (status, body) in [
        h.patch(&h.a, h.a.admin, TYPE, &id, json!({"enabled": false})).await,
        h.patch(&h.a, h.a.admin, TYPE, &id, json!({"userTypes": ["PORTAL"]}))
            .await,
        h.delete(&h.a, h.a.admin, TYPE, &id).await,
    ] {
        assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LOCKOUT), "{body}");
        assert_eq!(body["errors"][0]["meta"]["userType"], json!("INTERNAL"), "{body}");
    }
    assert_eq!(enabled_internal(&h, &h.a).await, 1);
    // Tenant B is untouched by A's edits.
    assert_eq!(row(&h, &h.b, "password").await["attributes"]["position"], json!(100));
}

/// C3: two concurrent disables of the tenant's two enabled methods: one passes, the other is
/// `409 AUTH_METHODS_LOCKOUT`. The metadata fence orders them, so the second sees the first.
#[sqlx::test(migrations = false)]
async fn concurrent_disables_keep_one_method(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // A second enabled method: only `password` is served, so no write path can make one.
    force(
        &h,
        &h.a,
        "INSERT INTO auth_method (id, tenant_id, name, kind, position, enabled, user_types, mfa, updated_at) \
         VALUES (gen_random_uuid(), $1, 'backup', 'password', 200, true, '[\"INTERNAL\"]', '{\"required\":\"never\"}', now())",
    )
    .await;
    let one = password_id(&h, &h.a).await;
    let two = row(&h, &h.a, "backup").await["id"].as_str().unwrap().to_owned();
    let off = json!({"enabled": false});
    let (first, second) = tokio::join!(
        h.patch(&h.a, h.a.admin, TYPE, &one, off.clone()),
        h.patch(&h.a, h.a.admin, TYPE, &two, off.clone()),
    );
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{} / {}",
        first.1,
        second.1
    );
    let refused = if first.0 == StatusCode::CONFLICT {
        &first.1
    } else {
        &second.1
    };
    assert_eq!(code(refused), LOCKOUT, "{refused}");
    assert_eq!(enabled_internal(&h, &h.a).await, 1);
}

/// C3 on a config apply: a plan that disables the last method is `blocked` with
/// `blockedBy: AUTH_METHODS_LOCKOUT`, and its apply is that `409`; a tree that disables one
/// method and enables another (the end state keeps a method) plans and applies, although its
/// first step alone would lock the tenant out.
#[sqlx::test(migrations = false)]
async fn an_apply_is_judged_on_its_end_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // An unmodified core row is not in the tree; a label edit puts it there.
    let id = password_id(&h, &h.a).await;
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &id, json!({"label": "Password"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = item_path(TYPE, "password");
    let tree = h.tree(&h.a).await.authored();

    let mut disabled = tree.clone();
    disabled.edit(&path, |item| item["enabled"] = json!(false));
    let (status, plan) = h.plan(&h.a, h.a.admin, &disabled, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
    let step = steps.iter().find(|s| s["type"] == json!(TYPE)).unwrap();
    assert_eq!(step["blocked"], json!(true), "{plan}");
    assert_eq!(step["blockedBy"], json!(LOCKOUT), "{plan}");
    let (status, refused) = h.apply(&h.a, h.a.admin, &disabled, &plan, json!({})).await;
    assert_eq!((status, code(&refused)), (StatusCode::CONFLICT, LOCKOUT), "{refused}");
    assert_eq!(enabled_internal(&h, &h.a).await, 1);

    // A second, disabled method (only `password` is served, so no write path makes one), then a
    // tree that disables `password` and enables `secondary`: the first step alone would lock the
    // tenant out, the end state does not.
    force(
        &h,
        &h.a,
        "INSERT INTO auth_method (id, tenant_id, name, kind, position, enabled, user_types, mfa, updated_at) \
         VALUES (gen_random_uuid(), $1, 'secondary', 'password', 200, false, '[\"INTERNAL\"]', '{\"required\":\"never\"}', now())",
    )
    .await;
    let mut swapped = h.tree(&h.a).await.authored();
    swapped.edit(&path, |item| item["enabled"] = json!(false));
    swapped.edit(&item_path(TYPE, "secondary"), |item| item["enabled"] = json!(true));
    let (status, plan) = h.plan(&h.a, h.a.admin, &swapped, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
    assert_eq!(steps.iter().filter(|s| s["type"] == json!(TYPE)).count(), 2, "{plan}");
    assert!(steps.iter().all(|s| s["blocked"] != json!(true)), "{plan}");
    let (status, applied) = h
        .apply(&h.a, h.a.admin, &swapped, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert_eq!(row(&h, &h.a, "password").await["attributes"]["enabled"], json!(false));
    assert_eq!(row(&h, &h.a, "secondary").await["attributes"]["enabled"], json!(true));
    assert_eq!(enabled_internal(&h, &h.a).await, 1);
}

/// C3 on the package loader and reset: each runs the guard on the transaction that writes an
/// `auth-methods` row. A tenant left with no enabled method (a state no write path reaches) is
/// put back by a reset of the packaged row and by a package load that recreates it, and the guard
/// itself refuses that state.
#[sqlx::test(migrations = false)]
async fn package_load_and_reset_run_the_guard(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.a).await;

    force(&h, &h.a, "UPDATE auth_method SET enabled = false WHERE tenant_id = $1").await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = core_metadata::auth_methods::lockout_in(&mut tx).await.unwrap_err();
    tx.rollback().await.unwrap();
    assert!(
        matches!(&refused, WriteError::Conflict { code, .. } if *code == LOCKOUT),
        "{refused:?}"
    );

    let (status, body) = reset_item(&h, &h.a, "password").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["changed"], json!(true), "{body}");
    assert_eq!(enabled_internal(&h, &h.a).await, 1, "the reset wrote the packaged row");

    // The row and its provenance gone, and the package marked stale: the next load installs it
    // as a new row, in a transaction that runs the guard.
    force(&h, &h.a, "DELETE FROM auth_method WHERE tenant_id = $1").await;
    force(
        &h,
        &h.a,
        "DELETE FROM package_resource WHERE tenant_id = $1 AND resource_type = 'auth-methods'",
    )
    .await;
    force(
        &h,
        &h.a,
        "UPDATE package_install SET package_hash = 'stale' WHERE tenant_id = $1",
    )
    .await;
    let loader = Loader::new(h.registry.clone(), h.emitter.clone());
    loader.run(&h.db, &|_| {}).await.unwrap();
    assert_eq!(
        enabled_internal(&h, &h.a).await,
        1,
        "the load recreated the packaged row"
    );
    assert_eq!(enabled_internal(&h, &h.b).await, 1);
}

/// C3, C6: a new tenant gets the seeded `password` row in the transaction that creates it.
#[sqlx::test(migrations = false)]
async fn provisioning_seeds_in_the_creating_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let settings = crate::settings::over(&h.db, &TenantRegistry::new(h.db.clone()));
    settings.load().await.unwrap();
    let provisioner = Provisioner::new(
        h.pipeline.clone(),
        Loader::new(h.registry.clone(), h.emitter.clone()),
        settings,
        Arc::new(CoreSegments::new(None)),
    );
    let c = provision(&h.db, &provisioner, &h.emitter, "tenant-c").await;
    let mut admin = h.tdb.admin().await;
    let (name, same): (String, bool) = sqlx::query_as(
        "SELECT a.name, a.xmin::text = t.xmin::text FROM auth_method a JOIN tenant t ON t.id = a.tenant_id \
         WHERE t.id = $1",
    )
    .bind(c.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(name, "password");
    assert!(same, "the row was written by the tenant's creating transaction");
    assert_eq!(enabled_internal(&h, &c).await, 1);
}

/// Access attributes: `enabled` is an access attribute, so a PAT's disable is
/// `403 DESTRUCTIVE_NEEDS_SESSION` until the tenant sets `config.apply.destructive-by-pat`; then it
/// reaches the lockout guard. `position` is not, and a PAT changes it.
#[sqlx::test(migrations = false)]
async fn a_pat_needs_destructive_by_pat_to_disable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = password_id(&h, &h.b).await;
    let item = api_path(&h.b, &format!("{TYPE}/{id}"));
    let body = |attributes: Value| {
        let mut body = create_body(TYPE, attributes);
        body["data"]["id"] = json!(id);
        Some(body)
    };
    let (status, answer) = pat(&h, Method::PATCH, &item, &h.b, h.b.admin, body(json!({"position": 7}))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.b,
        h.b.admin,
        body(json!({"enabled": false})),
    )
    .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, NEEDS_SESSION),
        "{answer}"
    );

    let route = format!("/{}/api/admin/setting-values", h.b.slug);
    let opt_in = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "tenant", "key": "config.apply.destructive-by-pat", "value": true}}});
    let (status, answer) = h.call(Method::POST, &route, &h.b, Some(h.b.admin), Some(opt_in)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.b,
        h.b.admin,
        body(json!({"enabled": false})),
    )
    .await;
    assert_eq!((status, code(&answer)), (StatusCode::CONFLICT, LOCKOUT), "{answer}");

    // A plan lists the change of an access attribute as an access step, and no other.
    let path = item_path(TYPE, "password");
    let tree = h.tree(&h.b).await.authored();
    let mut moved = tree.clone();
    moved.edit(&path, |item| item["position"] = json!(8));
    let (status, plan) = h.plan(&h.b, h.b.admin, &moved, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["access"], json!([]), "{plan}");
    let mut disabled = tree;
    disabled.edit(&path, |item| item["enabled"] = json!(false));
    let (status, plan) = h.plan(&h.b, h.b.admin, &disabled, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(
        plan["data"]["attributes"]["access"].to_string().contains(TYPE),
        "{plan}"
    );
}

/// C15: a `label.auth-methods.<name>.label` row translates the method's label in the sign-in
/// data, and only a caller with `MANAGE_USERS` writes one.
#[sqlx::test(migrations = false)]
async fn a_label_row_translates_the_label(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let key = "label.auth-methods.password.label";
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let row = json!({"key": key, "locale": "nl", "area": "app", "text": "Met wachtwoord"});
    let (status, body) = h.post(&h.a, member, "ui-messages", row.clone()).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    let (status, body) = h.post(&h.a, h.a.admin, "ui-messages", row).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let path = format!("/internal/identity/sign-in/{}?locales=nl", h.a.uuid());
    let (status, data) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(data["messages"][key], json!("Met wachtwoord"), "{data}");
    assert_eq!(data["locale"], json!("nl"), "{data}");
    // Another locale falls back to no row (kn-identity then shows the method's own label).
    let path = format!("/internal/identity/sign-in/{}?locales=de", h.a.uuid());
    let (_, data) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert!(data["messages"].get(key).is_none(), "{data}");
    // Tenant B never sees A's row.
    let path = format!("/internal/identity/sign-in/{}?locales=nl", h.b.uuid());
    let (_, data) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert!(data["messages"].get(key).is_none(), "{data}");
}

// Kn-dev spec p5/06 C5, C15: what counts as a usable method, and the writes that run the guard.

/// Tenant B with a ready provider `idp` and its method `idp-sign-in` open to the profile `Ops`
/// (which holds `MANAGE_USERS`, held by the `ACTIVE` user `ops`), and its password method
/// disabled: the oidc method is the tenant's only usable one. The harness, the credential's,
/// `Ops`' and `ops`' ids, and the Ops grant of `MANAGE_USERS`.
struct OidcOnly {
    h: Harness,
    credential: String,
    profile: String,
    user: Uuid,
    grant: String,
}

async fn oidc_only(pool: PgPoolOptions, connect: PgConnectOptions) -> OidcOnly {
    use super::oidc_providers::{
        document, issuer_server, oidc_credential, oidc_method, provider, provider_status, serve, with_issuer_host,
    };
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let issuer = format!("https://localhost:{port}/idp");
    serve(
        &routes,
        "/idp",
        &document(&issuer, &format!("https://localhost:{port}/idp")),
    );
    let credential = oidc_credential(&h, &h.b, "idp-client", &issuer, "kn", "guardSecret1").await;
    let id = provider(&h, &h.b, "idp", &issuer, "kn", "idp-client").await;
    provider_status(&h, &h.b, &id, "discovered").await;
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Ops"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "profile-system-permissions",
            json!({"profileId": profile, "permissionName": "MANAGE_USERS"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let grant = resource_id(&body);
    let user = h.user(&h.b, "ops@tenant-b.example.com", "Ops").await;
    oidc_method(&h, &h.b, "idp-sign-in", "idp", json!({"profiles": ["Ops"]})).await;
    let password = password_id(&h, &h.b).await;
    let (status, body) = h
        .patch(&h.b, h.b.admin, TYPE, &password, json!({"enabled": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    OidcOnly {
        h,
        credential,
        profile,
        user,
        grant,
    }
}

fn lockout(status: StatusCode, body: &Value) {
    assert_eq!((status, code(body)), (StatusCode::CONFLICT, LOCKOUT), "{body}");
}

/// C5, C15: a ready oidc method open to a held `MANAGE_USERS` profile counts, so the password
/// method may be disabled; an unready provider's method, one whose credential is inactive, and one
/// open only to a profile without `MANAGE_USERS` do not; an unknown profile is refused.
#[sqlx::test(migrations = false)]
async fn an_inactive_credential_or_an_unheld_profile_does_not_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let OidcOnly { h, credential, .. } = oidc_only(pool, connect).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("credentials/{credential}")),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "credentials", "id": credential, "attributes": {"active": false}}})),
        )
        .await;
    lockout(status, &body);
    let method = row(&h, &h.b, "idp-sign-in").await["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, TYPE, &method, json!({"profiles": ["Standard User"]}))
        .await;
    lockout(status, &body);
    let (status, body) = h
        .patch(&h.b, h.b.admin, TYPE, &method, json!({"profiles": ["Nobody Has This"]}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_PROFILE_UNKNOWN"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/profiles/0"),
        "{body}"
    );
    // A second oidc method whose provider is not ready does not count either.
    let (status, body) = h.patch(&h.b, h.b.admin, TYPE, &method, json!({"profiles": null})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["profiles"], Value::Null, "{body}");
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE oidc_provider SET discovered_at = NULL WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap_err();
    // The trigger refuses the unready state at commit: the database's backstop.
}

/// C15: a write of a credential (its secret cleared) and of a user (suspended, or moved to a
/// profile the method does not name) runs the guard.
#[sqlx::test(migrations = false)]
async fn credential_and_user_writes_run_the_guard(pool: PgPoolOptions, connect: PgConnectOptions) {
    let OidcOnly {
        h, credential, user, ..
    } = oidc_only(pool, connect).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("credentials/{credential}")),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "credentials", "id": credential, "attributes": {"secret": null}}})),
        )
        .await;
    lockout(status, &body);
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "users",
            &user.to_string(),
            json!({"status": "INACTIVE"}),
        )
        .await;
    lockout(status, &body);
    let standard = h.profile(&h.b, "Standard User").await;
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "users",
            &user.to_string(),
            json!({"profileId": standard}),
        )
        .await;
    lockout(status, &body);
    // A second Ops user makes the first one's suspension safe.
    h.user(&h.b, "ops2@tenant-b.example.com", "Ops").await;
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "users",
            &user.to_string(),
            json!({"status": "INACTIVE"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C15: removing the profile's `MANAGE_USERS` grant runs the guard; renaming the profile the
/// method names is the reference guard's `409 IN_USE` (the name is a `by: key` reference).
#[sqlx::test(migrations = false)]
async fn profile_and_grant_writes_run_the_guard(pool: PgPoolOptions, connect: PgConnectOptions) {
    let OidcOnly { h, profile, grant, .. } = oidc_only(pool, connect).await;
    let (status, body) = h.delete(&h.b, h.b.admin, "profile-system-permissions", &grant).await;
    lockout(status, &body);
    let (status, body) = h
        .patch(&h.b, h.b.admin, "profiles", &profile, json!({"name": "Operations"}))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    // Nothing changed.
    assert_eq!(
        h.count(
            "SELECT count(*) FROM profile WHERE tenant_id = $1 AND name = 'Ops'",
            &h.b
        )
        .await,
        1
    );
}

/// C15: a profile an `auth-methods` row names cannot be deleted: `409 IN_USE` naming the method.
#[sqlx::test(migrations = false)]
async fn a_profile_a_method_names_cannot_be_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Unused"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let password = password_id(&h, &h.a).await;
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            TYPE,
            &password,
            json!({"profiles": ["Unused", "System Administrator"]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["profiles"],
        json!(["System Administrator", "Unused"]),
        "sorted on write: {body}"
    );
    let (status, body) = h.delete(&h.a, h.a.admin, "profiles", &profile).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let dependant = &body["errors"][0]["meta"]["dependants"][0];
    assert_eq!(
        (&dependant["type"], &dependant["key"]),
        (&json!("auth-methods"), &json!("password")),
        "{body}"
    );
    let (status, body) = h
        .patch(&h.a, h.a.admin, TYPE, &password, json!({"profiles": null}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.delete(&h.a, h.a.admin, "profiles", &profile).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// Kn-dev spec p5/10: a `magic-link` method serves `PORTAL` only (`400 AUTH_METHOD_NOT_SERVED` at
/// the `INTERNAL` member), names no provider, is at most one per tenant (`409
/// AUTH_METHOD_DUPLICATE`), and is never a usable `INTERNAL` method: with the password method
/// disabled beside it, the tenant is locked out.
#[sqlx::test(migrations = false)]
async fn a_magic_link_method_serves_portal_users_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            TYPE,
            json!({"name": "magic-link", "kind": "magic-link", "userTypes": ["PORTAL"]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        body["data"]["attributes"]["mfa"],
        json!({"required": "never"}),
        "{body}"
    );

    let (status, body) = h
        .patch(&h.a, h.a.admin, TYPE, &id, json!({"userTypes": ["PORTAL", "INTERNAL"]}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_NOT_SERVED"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/userTypes/1"),
        "{body}"
    );

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            TYPE,
            json!({"name": "second-link", "kind": "magic-link", "userTypes": ["PORTAL"]}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "AUTH_METHOD_DUPLICATE"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["existing"], json!("magic-link"), "{body}");

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            TYPE,
            json!({"name": "third-link", "kind": "magic-link", "userTypes": ["PORTAL"], "provider": "acc-none"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["code"] == "AUTH_METHOD_PROVIDER_UNEXPECTED"
                && e["source"]["pointer"] == "/data/attributes/provider"),
        "{body}"
    );

    let (status, body) = h
        .patch(&h.a, h.a.admin, TYPE, &id, json!({"mfa": {"required": "always"}}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_NOT_SERVED"),
        "{body}"
    );

    let password = password_id(&h, &h.a).await;
    let (status, body) = h
        .patch(&h.a, h.a.admin, TYPE, &password, json!({"enabled": false}))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LOCKOUT), "{body}");
}

/// Kn-dev spec p5/05 C2 rule 4a: with `required: profiles`, each name in `mfa.profiles` is a
/// profile of the tenant, else `400 AUTH_METHOD_PROFILE_UNKNOWN` at its item with `meta.profile`.
/// A known list is sorted on write.
#[sqlx::test(migrations = false)]
async fn an_unknown_mfa_profile_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let password = password_id(&h, &h.a).await;
    // Sent in sorted order: the set is sorted before it is checked, so the pointer indexes it.
    let mfa = json!({"mfa": {"required": "profiles", "profiles": ["Nobody", "System Administrator"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_PROFILE_UNKNOWN"),
        "{body}"
    );
    let error = &body["errors"][0];
    assert_eq!(
        error["source"]["pointer"],
        json!("/data/attributes/mfa/profiles/0"),
        "{body}"
    );
    assert_eq!(error["meta"]["profile"], json!("Nobody"), "{body}");
    // Tenant B's profile does not count for tenant A.
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Only In B"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mfa = json!({"mfa": {"required": "profiles", "profiles": ["Only In B"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_PROFILE_UNKNOWN"),
        "{body}"
    );

    let (status, body) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Auditors"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mfa = json!({"mfa": {"required": "profiles", "profiles": ["System Administrator", "Auditors"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["mfa"],
        json!({"required": "profiles", "profiles": ["Auditors", "System Administrator"]}),
        "sorted on write: {body}"
    );
}

/// Kn-dev spec p5/05 C2 rule 4b, C3: `acceptAmr` is served only on an `oidc` method: on the
/// `password` method it is `400 AUTH_METHOD_NOT_SERVED` at `/data/attributes/mfa/acceptAmr`.
/// A single-factor value is refused by the schema.
#[sqlx::test(migrations = false)]
async fn accept_amr_is_refused_on_a_password_method(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let password = password_id(&h, &h.a).await;
    let mfa = json!({"mfa": {"required": "always", "acceptAmr": ["otp"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_NOT_SERVED"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/mfa/acceptAmr"),
        "{body}"
    );
    let mfa = json!({"mfa": {"required": "always", "acceptAmr": ["pwd"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["errors"][0]["source"]["pointer"]
            .as_str()
            .is_some_and(|pointer| pointer.starts_with("/data/attributes/mfa")),
        "{body}"
    );
    assert_eq!(
        row(&h, &h.a, "password").await["attributes"]["mfa"],
        json!({"required": "never"})
    );
}

/// Kn-dev spec p5/05 C2: a profile a method's MFA rule names cannot be deleted: `409 IN_USE`
/// naming the method; once the rule no longer names it, the delete passes.
#[sqlx::test(migrations = false)]
async fn a_profile_an_mfa_rule_names_cannot_be_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Staff"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let password = password_id(&h, &h.a).await;
    let mfa = json!({"mfa": {"required": "profiles", "profiles": ["Staff"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.delete(&h.a, h.a.admin, "profiles", &profile).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let dependant = &body["errors"][0]["meta"]["dependants"][0];
    assert_eq!(
        (&dependant["type"], &dependant["key"]),
        (&json!("auth-methods"), &json!("password")),
        "{body}"
    );
    let mfa = json!({"mfa": {"required": "never"}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.delete(&h.a, h.a.admin, "profiles", &profile).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// Kn-dev spec p5/05 C2 (commit stage): a config plan that deletes a profile the MFA rule names
/// is refused alone (`409 IN_USE` naming the method), and passes when the same plan also takes
/// the profile out of the rule: the plan is judged on its end state.
#[sqlx::test(migrations = false)]
async fn a_profile_delete_with_the_rule_change_in_one_apply_passes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Staff"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let password = password_id(&h, &h.a).await;
    let mfa = json!({"mfa": {"required": "profiles", "profiles": ["Staff"]}});
    let (status, body) = h.patch(&h.a, h.a.admin, TYPE, &password, mfa).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let method = item_path(TYPE, "password");
    let staff = item_path("profiles", "Staff");

    let mut alone = h.tree(&h.a).await.authored();
    alone.remove(&staff);
    let (status, refused) = h.plan(&h.a, h.a.admin, &alone, json!({})).await;
    assert_eq!((status, code(&refused)), (StatusCode::CONFLICT, "IN_USE"), "{refused}");
    let meta = &refused["errors"][0]["meta"];
    assert_eq!(meta["item"], json!({"type": "profiles", "key": "Staff"}), "{refused}");
    assert_eq!(
        meta["dependants"],
        json!([{"type": "auth-methods", "key": "password"}]),
        "{refused}"
    );

    let mut both = h.tree(&h.a).await.authored();
    both.remove(&staff);
    both.edit(&method, |item| item["mfa"] = json!({"required": "never"}));
    let (status, plan) = h.plan(&h.a, h.a.admin, &both, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
    assert!(steps.iter().all(|s| s["blocked"] != json!(true)), "{plan}");
    let (status, applied) = h
        .apply(&h.a, h.a.admin, &both, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert_eq!(
        row(&h, &h.a, "password").await["attributes"]["mfa"],
        json!({"required": "never"})
    );
    let path = format!("{}?filter[name]=Staff", api_path(&h.a, "profiles"));
    let (status, body) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "{body}");
}
