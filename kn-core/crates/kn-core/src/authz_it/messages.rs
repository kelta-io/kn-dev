//! `ui-messages`, `GET /api/ui/messages` and the manifest's `messagesVersion` and label overlay
//! against a real Postgres and the core process (spec p2/41 → Copy).

use super::*;

const MESSAGES: &str = "ui-messages";

/// A seeded key with a `{count}` placeholder in every plural form but none.
const PLURAL_KEY: &str = "core.apiTokens.days";

/// A seeded key without placeholders.
const PLAIN_KEY: &str = "core.apiTokens.create";

impl Harness {
    async fn catalog(&self, tenant: &T, user: Uuid) -> Value {
        let (status, body) = self
            .get(&format!("/{}/api/ui/messages", tenant.slug), tenant, user)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn message_id(&self, tenant: &T, key: &str, locale: &str) -> String {
        let mut admin = self.tdb.admin().await;
        let id: Uuid =
            sqlx::query_scalar("SELECT id FROM ui_message WHERE tenant_id = $1 AND key = $2 AND locale = $3")
                .bind(tenant.uuid())
                .bind(key)
                .bind(locale)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        id.to_string()
    }

    async fn set_locale(&self, tenant: &T, user: Uuid, locale: &str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE platform_user SET locale = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(tenant.uuid())
            .bind(user)
            .bind(locale)
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

fn messages(catalog: &Value) -> &serde_json::Map<String, Value> {
    catalog["data"]["attributes"]["messages"].as_object().unwrap()
}

fn field_codes(body: &Value) -> Vec<(String, String)> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            (
                error["code"].as_str().unwrap_or_default().to_owned(),
                error["source"]["pointer"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// R27: a message write and a view writer cannot cross: the write waits at the tenant fence (UI
/// input shared, then the tenant's metadata exclusive) and commits only after the writer.
#[sqlx::test(migrations = false)]
async fn message_write_takes_the_tenant_fence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.ui_input_shared().await.unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    let write = async {
        let reply = h
            .post(
                &h.a,
                h.a.admin,
                MESSAGES,
                json!({"key": "tenant.fenced", "locale": "en", "area": "app", "text": "Fenced"}),
            )
            .await;
        (reply, tokio::time::Instant::now())
    };
    let commit = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        writer.commit().await.unwrap();
        tokio::time::Instant::now()
    };
    let (((status, body), written), committed) = tokio::join!(write, commit);
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(written >= committed, "the write finished before the fence was released");
}

/// R15: the catalog holds the caller's locale, then its language, then `en`; a member's catalog
/// holds no setup row; the route takes no query parameter and is never cached.
#[sqlx::test(migrations = false)]
async fn the_catalog_is_by_locale_and_setup_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;

    let admin = h.catalog(&h.a, h.a.admin).await;
    assert_eq!(admin["data"]["type"], json!("ui-message-catalogs"));
    assert_eq!(admin["data"]["id"], json!("en"));
    assert_eq!(admin["data"]["attributes"]["locale"], json!("en"));
    assert_eq!(messages(&admin)[PLAIN_KEY], json!("Create token"));
    assert!(messages(&admin).len() > 500);
    assert!(
        messages(&h.catalog(&h.b, h.b.admin).await).len() > 500,
        "every tenant is seeded"
    );

    // A member holds no setup copy, only the seeded `app` rows (kn-dev spec p3/12's copy); an
    // `app` row reaches everyone.
    let app: serde_json::Map<String, Value> =
        serde_json::from_str(include_str!("../../../../metadata/ui-messages.app.en.json")).unwrap();
    let seeded = h.catalog(&h.a, member).await;
    // Kn-dev spec p10/13: the inbox page's two `app` messages come with kn-notify's package.
    let mut own = messages(&seeded).clone();
    let mut app = app;
    for key in ["module.kn-notify.inbox.title", "module.kn-notify.inbox.unread"] {
        let text = own.remove(key).unwrap_or_else(|| panic!("{key}"));
        app.insert(key.to_owned(), text);
    }
    assert_eq!(
        own.len() + 2,
        app.len(),
        "a member's catalog is the app copy and the inbox's two"
    );
    assert_eq!(messages(&seeded), &app, "a member's catalog is the app copy alone");
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            MESSAGES,
            json!({"key": "tenant.hello", "locale": "en", "area": "app", "text": "Hello"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut expected = app.clone();
    expected.insert("tenant.hello".to_owned(), json!("Hello"));
    assert_eq!(messages(&h.catalog(&h.a, member).await), &expected);

    // Locale, then language, then `en`, per key.
    for (key, locale, text) in [
        (PLAIN_KEY, "de", "Token erstellen"),
        ("tenant.hello", "de", "Hallo"),
        ("tenant.hello", "de-CH", "Grüezi"),
    ] {
        let (status, body) = h
            .post(
                &h.a,
                h.a.admin,
                MESSAGES,
                json!({"key": key, "locale": locale, "area": "app", "text": text}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    h.set_locale(&h.a, h.a.admin, "de-CH").await;
    let swiss = h.catalog(&h.a, h.a.admin).await;
    assert_eq!(swiss["data"]["id"], json!("de-ch"));
    assert_eq!(messages(&swiss)["tenant.hello"], json!("Grüezi"));
    assert_eq!(messages(&swiss)[PLAIN_KEY], json!("Token erstellen"));
    assert_eq!(messages(&swiss)[PLURAL_KEY]["other"], json!("{count} days"));

    // A locale variant of a key is unique ignoring case.
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            MESSAGES,
            json!({"key": "tenant.hello", "locale": "de-ch", "area": "app", "text": "Again"}),
        )
        .await;
    assert!(status.is_client_error(), "{status} {body}");

    let path = format!("/{}/api/ui/messages?locale=fr", h.a.slug);
    let (status, body) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let reply = h
        .send(
            Method::GET,
            &format!("/{}/api/ui/messages", h.a.slug),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(reply.headers()["cache-control"], "no-store");
}

/// R15, `messageKeyReserved`, `messagePlaceholders`: a tenant key starts `tenant.` or `label.`,
/// a packaged key keeps its placeholders in every form and locale, and the text is a string or a
/// plural map with `other`.
#[sqlx::test(migrations = false)]
async fn writes_keep_keys_and_placeholders(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            MESSAGES,
            json!({"key": "core.mine", "locale": "en", "text": "Mine"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        field_codes(&body).contains(&("messageKeyReserved".into(), "/data/attributes/key".into())),
        "{body}"
    );

    let id = h.message_id(&h.a, PLURAL_KEY, "en").await;
    let (status, body) = h
        .patch(&h.a, h.a.admin, MESSAGES, &id, json!({"text": "No placeholders"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        field_codes(&body).contains(&("messagePlaceholders".into(), "/data/attributes/text".into())),
        "{body}"
    );
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            MESSAGES,
            json!({"key": PLURAL_KEY, "locale": "de", "text": {"one": "ein Tag", "other": "{count} Tage {extra}"}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "messagePlaceholders", "{body}");
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            MESSAGES,
            &id,
            json!({"text": {"one": "a day", "other": "{count} days!"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            MESSAGES,
            json!({"key": "tenant.plural", "locale": "en", "text": {"one": "x"}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "required", "{body}");

    // Markup is stored as written: it is text, never HTML.
    let plain = h.message_id(&h.a, PLAIN_KEY, "en").await;
    let marker = "<img src=x onerror=\"alert(1)\">";
    let (status, body) = h
        .patch(&h.a, h.a.admin, MESSAGES, &plain, json!({"text": marker}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(messages(&h.catalog(&h.a, h.a.admin).await)[PLAIN_KEY], json!(marker));
}

/// R9, R12, C5: the manifest's `messagesVersion` moves with any copy change, a SQL edit shows at
/// the next read, a malformed row is left out, and a `label.` row retitles a route.
#[sqlx::test(migrations = false)]
async fn the_manifest_follows_the_catalog(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before = h.manifest(&h.a, h.a.admin).await;
    let version = before["data"]["attributes"]["messagesVersion"].clone();
    assert_eq!(version.as_str().unwrap().len(), 64, "{before}");
    let stamp = before["data"]["attributes"]["version"].clone();

    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE ui_message SET text = to_jsonb('By SQL'::text), updated_at = now() \
         WHERE tenant_id = $1 AND key = $2 AND locale = 'en'",
    )
    .bind(h.a.uuid())
    .bind(PLAIN_KEY)
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ui_message (id, tenant_id, key, locale, area, text, updated_at) \
         VALUES (gen_random_uuid(), $1, 'tenant.broken', 'en', 'app', '{\"one\": \"no other\"}'::jsonb, now())",
    )
    .bind(h.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    let catalog = h.catalog(&h.a, h.a.admin).await;
    assert_eq!(messages(&catalog)[PLAIN_KEY], json!("By SQL"));
    assert!(!messages(&catalog).contains_key("tenant.broken"));
    let after = h.manifest(&h.a, h.a.admin).await;
    assert_ne!(after["data"]["attributes"]["messagesVersion"], version);
    assert_ne!(after["data"]["attributes"]["version"], stamp);

    let route = after["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "ui-routes")
        .unwrap();
    let name = route["attributes"]["name"].as_str().unwrap().to_owned();
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            MESSAGES,
            json!({"key": format!("label.ui-routes.{name}.title"), "locale": "en", "text": "Renamed"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let renamed = h.manifest(&h.a, h.a.admin).await;
    let route = renamed["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "ui-routes" && item["attributes"]["name"] == json!(name))
        .unwrap();
    assert_eq!(route["attributes"]["title"], json!("Renamed"), "{route}");

    // Another tenant's copy is its own.
    let other = h.catalog(&h.b, h.b.admin).await;
    assert_ne!(messages(&other)[PLAIN_KEY], json!("By SQL"));
}
