//! `GET /internal/identity/sign-in/{tenantId}` (kn-dev spec p5/02 C3, C7, C16) through the real
//! core process and a real Postgres. The pure parts (locales, keys, the cap) are unit tests in
//! `core_authz::internal::sign_in::tests`.

use super::*;

fn path(tenant: Uuid, query: &str) -> String {
    format!("/internal/identity/sign-in/{tenant}{query}")
}

/// Every `ERROR` event's `event` field.
#[derive(Clone, Default)]
struct Errors(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for Errors {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Named(Option<String>);
        impl Visit for Named {
            fn record_str(&mut self, field: &Field, value: &str) {
                if field.name() == "event" {
                    self.0 = Some(value.to_owned());
                }
            }
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                if field.name() == "event" {
                    self.0 = Some(format!("{value:?}").trim_matches('"').to_owned());
                }
            }
        }
        if *event.metadata().level() != tracing::Level::ERROR {
            return;
        }
        let mut named = Named(None);
        event.record(&mut named);
        if let Some(name) = named.0 {
            self.0.lock().unwrap().push(name);
        }
    }
}

/// C7: the enabled methods by `position`, then `name`; a disabled row is never sent; the answer
/// is `no-store`; a missing or wrong token is `401`, an unreadable locale list `400`.
#[sqlx::test(migrations = false)]
async fn answers_enabled_methods_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    // Rows only a later slice's kinds can make, written past the hooks: order and the disabled
    // filter are the route's, whatever the kind.
    sqlx::query(
        "INSERT INTO auth_method (id, tenant_id, name, kind, position, enabled, user_types, mfa, updated_at) VALUES \
         (gen_random_uuid(), $1, 'beta', 'password', 10, true, '[\"INTERNAL\"]', '{\"required\":\"never\"}', now()), \
         (gen_random_uuid(), $1, 'alpha', 'password', 10, true, '[\"INTERNAL\"]', '{\"required\":\"never\"}', now()), \
         (gen_random_uuid(), $1, 'off', 'password', 1, false, '[\"INTERNAL\"]', '{\"required\":\"never\"}', now())",
    )
    .bind(h.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();

    let response = h
        .http
        .get(h.running.url(&path(h.a.uuid(), "?locales=en")))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let (status, data) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(data["tenantId"], json!(h.a.uuid()));
    assert_eq!(data["seeded"], json!(true));
    let names: Vec<&str> = data["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "beta", "password"], "{data}");
    assert_eq!(
        without_id(&data["methods"][2]),
        json!({"name": "password", "kind": "password", "label": null, "position": 100,
            "userTypes": ["INTERNAL", "PORTAL"], "provider": null, "mfa": {"required": "never"},
            "profiles": null, "orgNodeId": null})
    );
    assert_eq!(data["theme"], Value::Null);
    assert_eq!(data["locale"], json!("en"));
    let keys = data["messages"].as_object().unwrap();
    assert!(!keys.is_empty(), "kn-identity's packaged copy is sent: {data}");
    assert!(
        keys.keys()
            .all(|k| k.starts_with("module.kn-identity.") || k.starts_with("label.auth-methods.")),
        "{data}"
    );

    for token in [None, Some("wrong")] {
        let (status, _) = h.internal(Method::GET, &path(h.a.uuid(), ""), token, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    for query in [
        "?locales=EN",
        "?locales=en,en",
        "?other=en",
        "?locales=a,b,c,d,e,f,g,h,i",
    ] {
        let (status, _) = h
            .internal(Method::GET, &path(h.a.uuid(), query), Some(TOKEN), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }
    let (status, data) = h.internal(Method::GET, &path(h.a.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(
        (status, data["locale"].clone()),
        (StatusCode::OK, json!("en")),
        "no list is en"
    );
}

/// C7: a tenant that is not `ACTIVE`, or no tenant, is `404 {"reason": "tenant-not-active"}`.
#[sqlx::test(migrations = false)]
async fn a_tenant_that_is_not_active_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let missing = Uuid::now_v7();
    let (status, body) = h.internal(Method::GET, &path(missing, ""), Some(TOKEN), None).await;
    assert_eq!(
        (status, body),
        (StatusCode::NOT_FOUND, json!({"reason": "tenant-not-active"}))
    );

    let body = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let admin = admin_path(&h.a, &format!("tenants/{}", h.b.uuid()));
    let (status, answer) = h.call(Method::PATCH, &admin, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, body) = h.internal(Method::GET, &path(h.b.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(
        (status, body),
        (StatusCode::NOT_FOUND, json!({"reason": "tenant-not-active"}))
    );
}

/// C3: a tenant with no `auth-methods` row at all answers `seeded: false` with no method and
/// logs `ERROR` `auth-methods.unseeded`; every row disabled is still `seeded: true`.
#[sqlx::test(migrations = false)]
async fn no_rows_is_unseeded_and_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let errors = Errors::default();
    // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(errors.clone()));
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE auth_method SET enabled = false WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("DELETE FROM auth_method WHERE tenant_id = $1")
        .bind(h.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("SET session_replication_role = origin")
        .execute(&mut admin)
        .await
        .unwrap();
    errors.0.lock().unwrap().clear();

    let (status, data) = h.internal(Method::GET, &path(h.b.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(
        (data["seeded"].clone(), data["methods"].clone()),
        (json!(true), json!([]))
    );
    assert!(errors.0.lock().unwrap().is_empty(), "a disabled row is not unseeded");

    let (status, data) = h.internal(Method::GET, &path(h.a.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(
        (data["seeded"].clone(), data["methods"].clone()),
        (json!(false), json!([]))
    );
    assert_eq!(*errors.0.lock().unwrap(), ["auth-methods.unseeded"]);
}

/// C16: the theme is the one the tenant-scope `ui.theme.active` names, never a profile's value;
/// its logo keeps only URLs from an origin `edge.image-origins` lists.
#[sqlx::test(migrations = false)]
async fn a_profile_theme_is_not_used(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("edge.image-origins", "[\"https://cdn.example.com\"]")],
    )
    .await;
    let tokens = core_model::protocol::schema(core_metadata::theme::TOKENS_SCHEMA_ID)
        .unwrap()
        .document["examples"][0]
        .clone();
    for (name, logo) in [
        (
            "tenant-look",
            json!({"light": "https://cdn.example.com/l.svg", "dark": "https://elsewhere.example.com/d.svg"}),
        ),
        ("profile-look", Value::Null),
    ] {
        let body = json!({"data": {"type": "ui-themes", "attributes": {
            "name": name, "displayName": name, "tokens": tokens, "logo": logo}}});
        let (status, made) = h
            .call(
                Method::POST,
                &api_path(&h.a, "ui-themes"),
                &h.a,
                Some(h.a.admin),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
    }
    let route = format!("/{}/api/admin/setting-values", h.a.slug);
    let profile = h.profile(&h.a, "System Administrator").await;
    for body in [
        json!({"data": {"type": "setting-values",
            "attributes": {"scope": "profile", "key": "ui.theme.active", "value": "profile-look"},
            "relationships": {"profileId": {"data": {"type": "profiles", "id": profile}}}}}),
        json!({"data": {"type": "setting-values",
            "attributes": {"scope": "tenant", "key": "ui.theme.active", "value": "tenant-look"}}}),
    ] {
        let (status, answer) = h.call(Method::POST, &route, &h.a, Some(h.a.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    let (status, data) = h.internal(Method::GET, &path(h.a.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(data["theme"]["name"], json!("tenant-look"), "{data}");
    assert_eq!(data["theme"]["tokens"], tokens);
    assert_eq!(
        data["theme"]["logo"],
        json!({"light": "https://cdn.example.com/l.svg"}),
        "the dark logo's origin is not listed"
    );
    // The mail brand (C17) reads the same row.
    let (status, variants) = h
        .internal(
            Method::GET,
            &format!("/internal/message-templates/{}/user.invite?locales=en", h.a.uuid()),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{variants}");
    assert_eq!(
        variants["brand"]["logoUrl"],
        json!("https://cdn.example.com/l.svg"),
        "{variants}"
    );
    // Tenant B has no active theme.
    let (_, data) = h.internal(Method::GET, &path(h.b.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(data["theme"], Value::Null);
}

/// Kn-dev spec p5/10 (sign-in data v1.3): a `magic-link` method is sent like any method, in the
/// tenant's order, with no member of its own; a disabled one is not sent.
#[sqlx::test(migrations = false)]
async fn a_magic_link_method_is_sent_like_any_method(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "auth-methods",
            json!({"name": "magic-link", "kind": "magic-link", "userTypes": ["PORTAL"], "position": 200,
                "label": "Customers: email me a link"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, data) = h.internal(Method::GET, &path(h.a.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    let methods = data["methods"].as_array().unwrap();
    assert_eq!(
        methods.iter().map(|m| m["name"].as_str().unwrap()).collect::<Vec<_>>(),
        ["password", "magic-link"],
        "{data}"
    );
    assert_eq!(
        without_id(&methods[1]),
        json!({"name": "magic-link", "kind": "magic-link", "label": "Customers: email me a link",
            "position": 200, "userTypes": ["PORTAL"], "provider": null, "mfa": {"required": "never"},
            "profiles": null, "orgNodeId": null})
    );

    let (status, body) = h
        .patch(&h.a, h.a.admin, "auth-methods", &id, json!({"enabled": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, data) = h.internal(Method::GET, &path(h.a.uuid(), ""), Some(TOKEN), None).await;
    assert_eq!(data["methods"].as_array().unwrap().len(), 1, "{data}");
}

/// `method` without its `id` (sign-in data v1.6, kn-dev spec p9/09 R25), which must be a UUID.
fn without_id(method: &Value) -> Value {
    let mut method = method.clone();
    let id = method.as_object_mut().and_then(|m| m.remove("id"));
    assert!(
        id.as_ref()
            .and_then(Value::as_str)
            .is_some_and(|id| crate::testing::parse_any(id).is_ok()),
        "{method}"
    );
    method
}
