//! `connected-apps` (kn-dev spec p5/08 C1–C4, C13, C14) through the real core router against a
//! real Postgres: the item, its session rule, its grants and their bound, the app principal's
//! lifecycle, the prune of a deleted collection's grants and kn-identity's internal read.

use core_identity_data::users::MANAGED_BY_CONNECTED_APP;

use super::apply_prereqs::pat;
use super::*;

const TYPE: &str = "connected-apps";
const NEEDS_SESSION: &str = "CONNECTED_APP_NEEDS_SESSION";

fn machine(name: &str, permissions: Value) -> Value {
    json!({
        "name": name,
        "clientType": "confidential",
        "grantTypes": ["client_credentials"],
        "scopes": ["api"],
        "permissions": permissions,
    })
}

fn body(id: &str, attributes: Value) -> Option<Value> {
    let mut body = create_body(TYPE, attributes);
    body["data"]["id"] = json!(id);
    Some(body)
}

async fn create(h: &Harness, tenant: &T, user: Uuid, attributes: Value) -> Value {
    let (status, body) = h.post(tenant, user, TYPE, attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"].clone()
}

async fn user_row(h: &Harness, tenant: &T, id: &str) -> (String, Option<String>, String) {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT u.status, u.retired_at::text, u.first_name FROM platform_user u \
         WHERE u.tenant_id = $1 AND u.id = $2::uuid",
    )
    .bind(tenant.uuid())
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

async fn system_grants(h: &Harness, tenant: &T, principal: &str) -> Vec<String> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT g.permission_name FROM profile_system_permission g \
         JOIN platform_user u ON u.tenant_id = g.tenant_id AND u.profile_id = g.profile_id \
         WHERE g.tenant_id = $1 AND u.id = $2::uuid ORDER BY 1",
    )
    .bind(tenant.uuid())
    .bind(principal)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// A user of `a` whose profile holds `API_ACCESS` and `MANAGE_CONNECTED_APPS` only.
async fn app_manager(h: &Harness) -> Uuid {
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": "App Manager"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    for permission in ["API_ACCESS", "MANAGE_CONNECTED_APPS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    h.user(&h.a, "apps@tenant-a.example.com", "App Manager").await
}

/// C2, C14: a machine app gets a `kca_` client id and a principal in its create's answer; the
/// principal is a `SERVICE` user on `connected-app-<id>` holding the grants and `API_ACCESS`; a
/// `permissions` change is `set_grants`, a rename renames it, `active: false` suspends and `true`
/// resumes it, and the delete retires it, which never resumes.
#[sqlx::test(migrations = false)]
async fn lifecycle_follows_the_item(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let app = create(
        &h,
        &h.a,
        admin,
        machine("sync-bot", json!({"system": ["VIEW_ALL_DATA"]})),
    )
    .await;
    let id = app["id"].as_str().unwrap().to_owned();
    let client = app["attributes"]["clientId"].as_str().unwrap();
    assert!(core_identity_data::connected_apps::is_client_id(client), "{app}");
    let principal = app["attributes"]["principalId"]
        .as_str()
        .expect("the answer carries principalId")
        .to_owned();
    assert_eq!(
        system_grants(&h, &h.a, &principal).await,
        ["API_ACCESS", "VIEW_ALL_DATA"]
    );
    let (status, _, name) = user_row(&h, &h.a, &principal).await;
    assert_eq!((status.as_str(), name.as_str()), ("ACTIVE", "sync-bot"));
    let profile: String = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT p.name FROM profile p JOIN platform_user u ON u.profile_id = p.id AND u.tenant_id = p.tenant_id \
             WHERE u.tenant_id = $1 AND u.id = $2::uuid",
        )
        .bind(h.a.uuid())
        .bind(&principal)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    assert_eq!(profile, format!("connected-app-{id}"));

    let (status, answer) = h
        .patch(
            &h.a,
            admin,
            TYPE,
            &id,
            json!({"permissions": {}, "displayName": "Sync Bot"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(system_grants(&h, &h.a, &principal).await, ["API_ACCESS"]);
    assert_eq!(
        user_row(&h, &h.a, &principal).await.2,
        "Sync Bot",
        "rename_updates_display_name"
    );

    let (status, answer) = h.patch(&h.a, admin, TYPE, &id, json!({"active": false})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(user_row(&h, &h.a, &principal).await.0, "INACTIVE");
    let (status, answer) = h.patch(&h.a, admin, TYPE, &id, json!({"active": true})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(user_row(&h, &h.a, &principal).await.0, "ACTIVE");

    let (status, answer) = h.delete(&h.a, admin, TYPE, &id).await;
    assert!(status.is_success(), "{status} {answer}");
    let (status, retired, _) = user_row(&h, &h.a, &principal).await;
    assert_eq!(status, "INACTIVE");
    assert!(retired.is_some(), "the delete retires the principal");

    // A code-flow app has no principal.
    let code = create(
        &h,
        &h.a,
        admin,
        json!({"name": "portal", "clientType": "public", "grantTypes": ["authorization_code"],
               "scopes": ["openid"], "redirectUris": ["https://app.example.com/cb"]}),
    )
    .await;
    assert_eq!(code["attributes"]["principalId"], Value::Null, "{code}");
}

/// C14: the users API refuses an update or delete of an app principal with
/// `403 MANAGED_BY_CONNECTED_APP`, and so does a write of its profile.
#[sqlx::test(migrations = false)]
async fn users_api_refuses_managed_by_connected_app(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let app = create(&h, &h.a, admin, machine("locked", json!({}))).await;
    let principal = app["attributes"]["principalId"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.a, admin, "users", &principal, json!({"status": "INACTIVE"}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, MANAGED_BY_CONNECTED_APP),
        "{body}"
    );
    let (status, body) = h.delete(&h.a, admin, "users", &principal).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, MANAGED_BY_CONNECTED_APP),
        "{body}"
    );
    let profile = {
        let mut db = h.tdb.admin().await;
        sqlx::query_scalar::<_, Uuid>("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2::uuid")
            .bind(h.a.uuid())
            .bind(&principal)
            .fetch_one(&mut db)
            .await
            .unwrap()
    };
    let (status, body) = h
        .patch(
            &h.a,
            admin,
            "profiles",
            &profile.to_string(),
            json!({"description": "mine now"}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, MANAGED_BY_CONNECTED_APP),
        "{body}"
    );
}

/// C3a: a PAT may switch an app off, never create, widen or revive one.
#[sqlx::test(migrations = false)]
async fn widening_needs_a_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let path = api_path(&h.a, TYPE);
    let (status, answer) = pat(
        &h,
        Method::POST,
        &path,
        &h.a,
        admin,
        Some(create_body(TYPE, machine("x", json!({})))),
    )
    .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, NEEDS_SESSION),
        "{answer}"
    );

    let app = create(&h, &h.a, admin, machine("kill-switch", json!({}))).await;
    let id = app["id"].as_str().unwrap().to_owned();
    let item = api_path(&h.a, &format!("{TYPE}/{id}"));
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.a,
        admin,
        body(&id, json!({"scopes": ["api", "openid"]})),
    )
    .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, NEEDS_SESSION),
        "{answer}"
    );
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.a,
        admin,
        body(&id, json!({"active": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.a,
        admin,
        body(&id, json!({"displayName": "Renamed"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a rename admits a PAT: {answer}");
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.a,
        admin,
        body(&id, json!({"active": true})),
    )
    .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, NEEDS_SESSION),
        "{answer}"
    );

    // kn-dev spec p5/09 C2: turning consent off widens the app; turning it on narrows it.
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.a,
        admin,
        body(&id, json!({"requireConsent": false})),
    )
    .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, NEEDS_SESSION),
        "{answer}"
    );
    let (status, answer) = h
        .call(
            Method::PATCH,
            &item,
            &h.a,
            Some(admin),
            body(&id, json!({"requireConsent": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "a session turns it off: {answer}");
    let (status, answer) = pat(
        &h,
        Method::PATCH,
        &item,
        &h.a,
        admin,
        body(&id, json!({"requireConsent": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a PAT turns it on: {answer}");
    let mut off = machine("no-consent", json!({}));
    off["requireConsent"] = json!(false);
    let (status, answer) = pat(&h, Method::POST, &path, &h.a, admin, Some(create_body(TYPE, off))).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, NEEDS_SESSION),
        "{answer}"
    );
}

/// kn-dev spec p5/09 C2: in a config apply, turning `requireConsent` off needs a session too,
/// even where the tenant lets a PAT apply destructive plans.
#[sqlx::test(migrations = false)]
async fn apply_turning_consent_off_needs_a_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    create(&h, &h.a, admin, machine("consent-app", json!({}))).await;
    // Whatever `config.apply.destructive-by-pat` says (spec p5/08 C3a): opt the tenant in.
    let route = format!("/{}/api/admin/setting-values", h.a.slug);
    let opt_in = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "tenant", "key": "config.apply.destructive-by-pat", "value": true}}});
    let (status, answer) = h.call(Method::POST, &route, &h.a, Some(admin), Some(opt_in)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let mut content = machine("consent-app", json!({}));
    content["requireConsent"] = json!(false);
    let items = json!({"items": [{"configType": TYPE, "content": content}]});
    let plans = format!("/{}/api/admin/config/plans", h.a.slug);
    let applies = format!("/{}/api/admin/config/applies", h.a.slug);
    let (status, plan) = h
        .call(
            Method::POST,
            &plans,
            &h.a,
            Some(admin),
            Some(json!({"data": {"type": "config-plans", "attributes": items}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut attributes = items.clone();
    attributes["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    attributes["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    attributes["allowDestructive"] = json!(true);
    let apply = json!({"data": {"type": "config-applies", "attributes": attributes}});
    let (status, answer) = pat(&h, Method::POST, &applies, &h.a, admin, Some(apply.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert!(answer.to_string().contains(NEEDS_SESSION), "{answer}");
    let (status, answer) = h.call(Method::POST, &applies, &h.a, Some(admin), Some(apply)).await;
    assert_eq!(status, StatusCode::CREATED, "a session applies it: {answer}");
    let mut db = h.tdb.admin().await;
    let stored: bool =
        sqlx::query_scalar("SELECT require_consent FROM connected_app WHERE tenant_id = $1 AND name = $2")
            .bind(h.a.uuid())
            .bind("consent-app")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert!(!stored);
}

/// C13: the module grant rules at the value's pointer, `MANAGE_CONNECTED_APPS` is not grantable,
/// `API_ACCESS` is implied, and the bound checks only the grants a write adds.
#[sqlx::test(migrations = false)]
async fn grants_follow_the_module_rules_and_the_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    for (permissions, expected, pointer) in [
        (
            json!({"system": ["MANAGE_CONNECTED_APPS"]}),
            "PERMISSION_NOT_GRANTABLE",
            "/data/attributes/permissions/system/0",
        ),
        (
            json!({"system": ["NO_SUCH"]}),
            "PERMISSION_UNKNOWN",
            "/data/attributes/permissions/system/0",
        ),
        (
            json!({"system": ["API_ACCESS"]}),
            "API_ACCESS_IMPLIED",
            "/data/attributes/permissions/system",
        ),
        (
            json!({"objects": [{"collection": "users", "actions": ["edit"]}]}),
            "SYSTEM_COLLECTION_WRITE",
            "/data/attributes/permissions/objects/0/actions",
        ),
        (
            json!({"objects": [{"collection": "nothing_here", "actions": ["read"]}]}),
            "COLLECTION_UNKNOWN",
            "/data/attributes/permissions/objects/0/collection",
        ),
    ] {
        let (status, body) = h.post(&h.a, admin, TYPE, machine("refused", permissions.clone())).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, expected),
            "{permissions}: {body}"
        );
        let found = body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default();
        assert!(found.starts_with(pointer), "{permissions}: {found}");
    }

    // bound_checks_only_changed_grants
    let manager = app_manager(&h).await;
    let wide = json!({"system": ["VIEW_ALL_DATA"]});
    let (status, body) = h.post(&h.a, manager, TYPE, machine("too-wide", wide.clone())).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "CONSENT_EXCEEDS_CALLER"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["meta"]["grant"],
        json!({"system": "VIEW_ALL_DATA"}),
        "{body}"
    );
    let app = create(&h, &h.a, admin, machine("held", wide)).await;
    let id = app["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.a, manager, TYPE, &id, json!({"displayName": "Renamed by a manager"}))
        .await;
    assert_eq!(status, StatusCode::OK, "a rename checks no grant: {body}");
}

/// C13: deleting a collection removes the entries naming it from every app's `permissions`.
#[sqlx::test(migrations = false)]
async fn dropping_a_collection_prunes_app_permissions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.a, None),
            &h.a,
            Some(admin),
            Some(definition("widgets", json!([{"name": "title", "type": "STRING"}]))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let app = create(
        &h,
        &h.a,
        admin,
        machine(
            "reader",
            json!({"objects": [{"collection": "widgets", "actions": ["read"]}],
                                 "fields": [{"collection": "widgets", "field": "title", "visibility": "READ_ONLY"}]}),
        ),
    )
    .await;
    let id = app["id"].as_str().unwrap().to_owned();
    let collection = h.collection_id(&h.a, "widgets").await;
    let (status, body) = h
        .call(
            Method::DELETE,
            &format!(
                "{}?confirmDestructive=true",
                api_path(&h.a, &format!("collections/{collection}"))
            ),
            &h.a,
            Some(admin),
            None,
        )
        .await;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = h.get(&api_path(&h.a, &format!("{TYPE}/{id}")), &h.a, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["permissions"], json!({}), "{body}");
}

/// C4: kn-identity's read lists apps by tenant without `permissions` and answers one with
/// `callerCovers`; both need the internal token.
#[sqlx::test(migrations = false)]
async fn internal_read_lists_apps_and_answers_caller_covers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let app = create(&h, &h.a, admin, machine("listed", json!({"system": ["VIEW_ALL_DATA"]}))).await;
    let id = app["id"].as_str().unwrap().to_owned();
    create(&h, &h.b, h.b.admin, machine("other", json!({}))).await;

    let (status, _) = h.internal(Method::GET, "/internal/connected-apps", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let path = format!("/internal/connected-apps?filter%5Btenant%5D={}", h.a.uuid());
    let (status, page) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let rows = page["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{page}");
    assert_eq!(rows[0]["appId"], json!(id));
    assert!(rows[0].get("permissions").is_none(), "{page}");
    assert_eq!(page["next"], Value::Null);

    let (status, page) = h
        .internal(
            Method::GET,
            "/internal/connected-apps?page%5Bsize%5D=1",
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["data"].as_array().map(Vec::len), Some(1));
    let next = page["next"].as_str().expect("a full page has a next cursor").to_owned();
    let (status, rest) = h
        .internal(
            Method::GET,
            &format!("/internal/connected-apps?page%5Bsize%5D=1&page%5Bafter%5D={next}"),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    assert_ne!(rest["data"][0]["appId"], page["data"][0]["appId"], "{rest}");

    let one = format!("/internal/connected-apps/{}/{id}?caller={admin}", h.a.uuid());
    let (status, row) = h.internal(Method::GET, &one, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{row}");
    assert_eq!(row["callerCovers"], json!(true), "{row}");
    let manager = app_manager(&h).await;
    let one = format!("/internal/connected-apps/{}/{id}?caller={manager}", h.a.uuid());
    let (_, row) = h.internal(Method::GET, &one, Some(TOKEN), None).await;
    assert_eq!(row["callerCovers"], json!(false), "{row}");
    let elsewhere = format!("/internal/connected-apps/{}/{id}", h.b.uuid());
    let (status, _) = h.internal(Method::GET, &elsewhere, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another tenant's app is unknown");
}
