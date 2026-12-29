//! A message no tenant edited lives in the package, once (kn-dev spec ops/tenant-provisioning
//! Part A): reads, the first edit, deletes, resets and upgrades.

use core_metadata::loader::Loader;

use super::*;

const MESSAGES: &str = "ui-messages";
/// Two seeded keys without placeholders.
const KEY: &str = "core.apiTokens.create";
const OTHER: &str = "core.apiTokens.name";

impl Harness {
    /// The id the API serves for the seeded message `key`.
    async fn seeded(&self, tenant: &T, key: &str) -> Value {
        let path = api_path(tenant, &format!("{MESSAGES}?filter[key]={key}"));
        let (status, body) = self.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
        body["data"][0].clone()
    }

    /// (rows, provenance rows, versions) the tenant itself holds of the message `key`.
    async fn copies_of(&self, tenant: &T, key: &str) -> (i64, i64, i64) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM ui_message WHERE tenant_id = $1 AND key = $2), \
                    (SELECT count(*) FROM package_resource WHERE tenant_id = $1 AND resource_type = 'ui-messages' \
                     AND split_part(natural_key, ':', 1) = $2), \
                    (SELECT count(*) FROM record_version v JOIN ui_message_packaged p ON p.id = v.record_id \
                     WHERE v.tenant_id = $1 AND p.key = $2)",
        )
        .bind(tenant.uuid())
        .bind(key)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    async fn edit(&self, tenant: &T, key: &str, text: &str) -> (StatusCode, Value) {
        let id = self.seeded(tenant, key).await["id"].as_str().unwrap().to_owned();
        self.patch(tenant, tenant.admin, MESSAGES, &id, json!({ "text": text }))
            .await
    }

    /// Changes the package's text of `key`, as a new release does, and loads it into every tenant.
    async fn upgrade(&self, key: &str, text: &str) {
        let mut packages = self.registry.content_packages().to_vec();
        let core = &mut packages[0];
        for file in &mut core.records {
            if file.collection == MESSAGES {
                for record in &mut file.records {
                    if record["key"] == json!(key) {
                        record.insert("text".into(), json!(text));
                    }
                }
            }
        }
        core.hash = format!("{}-{text}", core.hash);
        let core = packages.remove(0);
        let registry = core_model::SystemCollectionRegistry::build_with_modules(
            core,
            packages,
            crate::wiring::platform_resources(),
            &crate::wiring::reserved_segments(),
            1_000_000usize,
        )
        .unwrap();
        Loader::new(Arc::new(registry), self.emitter.clone())
            .run(&self.db, &|_| {})
            .await
            .unwrap();
    }
}

fn text(row: &Value) -> &Value {
    &row["attributes"]["text"]
}

/// A2, A6: a new tenant holds no message, and list, get by id and the catalog answer each one.
#[sqlx::test(migrations = false)]
async fn reads_answer_the_packaged_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    assert_eq!(
        h.count("SELECT count(*) FROM ui_message WHERE tenant_id = $1", &h.a)
            .await,
        0,
        "a new tenant holds no unedited message"
    );
    let row = h.seeded(&h.a, KEY).await;
    assert_eq!(text(&row), &json!("Create token"));
    let id = row["id"].as_str().unwrap();
    assert_eq!(h.seeded(&h.b, KEY).await["id"], row["id"], "one id in every tenant");
    let path = api_path(&h.a, &format!("{MESSAGES}/{id}"));
    let (status, body) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(text(&body["data"]), &json!("Create token"));
    let (status, body) = h.get(&format!("{path}/_history"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "nothing was written");
    assert_eq!(h.copies_of(&h.a, KEY).await, (0, 0, 0), "a read writes nothing");
}

/// A4, A5: the first edit copies the one row, keeps its id and has the packaged text as version 1;
/// the other tenant, and the other messages, stay as they were.
#[sqlx::test(migrations = false)]
async fn the_first_edit_copies_the_row_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before = h.seeded(&h.a, KEY).await;
    let (status, body) = h.edit(&h.a, KEY, "Make a token").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = h.seeded(&h.a, KEY).await;
    assert_eq!(after["id"], before["id"]);
    assert_eq!(text(&after), &json!("Make a token"));
    assert_eq!(h.copies_of(&h.a, KEY).await, (1, 1, 2));
    let (status, _) = h.edit(&h.a, KEY, "Make one").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.copies_of(&h.a, KEY).await, (1, 1, 3), "copied once");
    let mut admin = h.tdb.admin().await;
    let versions: Vec<(i64, String, String, Value)> = sqlx::query_as(
        "SELECT version_number::bigint, change_type, change_source, snapshot->'text' FROM record_version v \
         JOIN ui_message_packaged p ON p.id = v.record_id WHERE v.tenant_id = $1 AND p.key = $2 ORDER BY 1",
    )
    .bind(h.a.uuid())
    .bind(KEY)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        versions[0],
        (1, "CREATED".into(), "SYSTEM".into(), json!("Create token"))
    );
    assert_eq!(versions[1].1, "UPDATED");
    assert_eq!(
        h.count("SELECT count(*) FROM ui_message WHERE tenant_id = $1", &h.a)
            .await,
        1
    );
    // An edit stays in its tenant.
    assert_eq!(text(&h.seeded(&h.b, KEY).await), &json!("Create token"));
    assert_eq!(h.copies_of(&h.b, KEY).await, (0, 0, 0));
}

/// A5: a refused first edit leaves nothing behind.
#[sqlx::test(migrations = false)]
async fn a_refused_first_edit_copies_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.seeded(&h.a, KEY).await["id"].as_str().unwrap().to_owned();
    let (status, body) = h.patch(&h.a, h.a.admin, MESSAGES, &id, json!({"text": 7})).await;
    assert!(status.is_client_error(), "{status} {body}");
    assert_eq!(h.copies_of(&h.a, KEY).await, (0, 0, 0));
}

/// A3: a deleted message stays deleted, through an upgrade too, and only in its tenant.
#[sqlx::test(migrations = false)]
async fn a_deleted_packaged_row_stays_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.seeded(&h.a, KEY).await["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(&h.a, h.a.admin, MESSAGES, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let path = api_path(&h.a, &format!("{MESSAGES}/{id}"));
    assert_eq!(h.get(&path, &h.a, h.a.admin).await.0, StatusCode::NOT_FOUND);
    h.upgrade(KEY, "New token").await;
    assert_eq!(h.get(&path, &h.a, h.a.admin).await.0, StatusCode::NOT_FOUND);
    assert_eq!(text(&h.seeded(&h.b, KEY).await), &json!("New token"));
}

/// R4: an upgrade reaches an untouched message and leaves an edited one.
#[sqlx::test(migrations = false)]
async fn an_upgrade_follows_the_provenance_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.edit(&h.a, KEY, "Mine").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.upgrade(KEY, "New token").await;
    assert_eq!(text(&h.seeded(&h.a, KEY).await), &json!("Mine"));
    assert_eq!(text(&h.seeded(&h.b, KEY).await), &json!("New token"));
    assert_eq!(h.copies_of(&h.b, KEY).await, (0, 0, 0));
}

/// A8: the copies an earlier release made go, when the tenant never edited them; an edited one
/// stays with its history.
#[sqlx::test(migrations = false)]
async fn an_unedited_copy_is_removed_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // A copy as an earlier release left it: the row, its provenance and version 1.
    let (status, _) = h.edit(&h.a, KEY, "Mine").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = h.edit(&h.a, OTHER, "Temporary").await;
    assert_eq!(status, StatusCode::OK);
    let mut admin = h.tdb.admin().await;
    for statement in [
        "DELETE FROM record_version v USING ui_message_packaged p \
         WHERE p.id = v.record_id AND v.tenant_id = $1 AND p.key = $2 AND v.version_number > 1",
        "UPDATE ui_message t SET text = p.text FROM ui_message_packaged p \
         WHERE p.id = t.id AND t.tenant_id = $1 AND p.key = $2",
    ] {
        sqlx::query(statement)
            .bind(h.a.uuid())
            .bind(OTHER)
            .execute(&mut admin)
            .await
            .unwrap();
    }
    assert_eq!(h.copies_of(&h.a, OTHER).await, (1, 1, 1));
    let packaged = text(&h.seeded(&h.b, OTHER).await).clone();
    h.upgrade("core.apiTokens.days", "unrelated").await;
    assert_eq!(h.copies_of(&h.a, OTHER).await, (0, 0, 0), "the unedited copy went");
    assert_eq!(text(&h.seeded(&h.a, OTHER).await), &packaged);
    assert_eq!(h.copies_of(&h.a, KEY).await, (1, 1, 2), "the edited one stayed");
    assert_eq!(text(&h.seeded(&h.a, KEY).await), &json!("Mine"));
}

/// A7: a config read says an untouched message is the package's and unmodified, and an edited one
/// modified; a reset puts the packaged text back, for an edited and for a deleted message.
#[sqlx::test(migrations = false)]
async fn a_reset_restores_the_packaged_text(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let natural_key = h.item(KEY).await["attributes"]["key"].as_str().unwrap().to_owned();
    let untouched = h.item(KEY).await;
    assert_eq!(untouched["attributes"]["modified"], json!(false), "{untouched}");
    assert_eq!(untouched["attributes"]["provenance"], json!("core"), "{untouched}");
    let reset = json!({"data": {"type": "config-item-resets",
                                "attributes": {"configType": MESSAGES, "key": natural_key}}});
    let path = format!("/{}/api/admin/config/item-resets", h.a.slug);

    let (status, body) = h.edit(&h.a, KEY, "Mine").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.item(KEY).await["attributes"]["modified"], json!(true));
    let (status, body) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(reset.clone()))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(text(&h.seeded(&h.a, KEY).await), &json!("Create token"));
    assert_eq!(h.item(KEY).await["attributes"]["modified"], json!(false));

    let id = h.seeded(&h.a, KEY).await["id"].as_str().unwrap().to_owned();
    assert_eq!(h.delete(&h.a, h.a.admin, MESSAGES, &id).await.0, StatusCode::NO_CONTENT);
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(reset)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(text(&h.seeded(&h.a, KEY).await), &json!("Create token"));
}

/// A5: two first edits at once make one copy, and both are kept as versions.
#[sqlx::test(migrations = false)]
async fn two_first_edits_serialize(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.seeded(&h.a, KEY).await["id"].as_str().unwrap().to_owned();
    let (one, two) = tokio::join!(
        h.patch(&h.a, h.a.admin, MESSAGES, &id, json!({"text": "One"})),
        h.patch(&h.a, h.a.admin, MESSAGES, &id, json!({"text": "Two"})),
    );
    assert_eq!(one.0, StatusCode::OK, "{}", one.1);
    assert_eq!(two.0, StatusCode::OK, "{}", two.1);
    assert_eq!(h.copies_of(&h.a, KEY).await, (1, 1, 3));
}

/// A2: a packaged key is taken for a create, although the tenant holds no row of it.
#[sqlx::test(migrations = false)]
async fn a_packaged_key_is_taken(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let body = json!({"key": KEY, "locale": "en", "area": "setup", "text": "Mine"});
    let (status, body) = h.post(&h.a, h.a.admin, MESSAGES, body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

/// A1: no tenant transaction writes the shared table, and no tenant sees another's rows through
/// the views.
#[sqlx::test(migrations = false)]
async fn tenants_only_read_the_shared_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, _) = h.edit(&h.b, KEY, "B's own").await;
    assert_eq!(status, StatusCode::OK);
    let scope = h.scope(&h.a).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    for view in ["ui_message_live", "ui_message_untouched", "package_resource_live"] {
        let others: i64 =
            sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT count(*) FROM {view} WHERE tenant_id <> "))
                .push_bind(h.a.uuid())
                .build_query_scalar()
                .fetch_one(tx.conn())
                .await
                .unwrap();
        assert_eq!(others, 0, "{view}");
    }
    tx.rollback().await.unwrap();
    for statement in [
        "UPDATE ui_message_packaged SET text = '\"x\"'::jsonb",
        "DELETE FROM ui_message_packaged",
        "INSERT INTO ui_message_packaged (id, package_key, package_version, natural_key, content_hash, key, locale, \
         area, text) VALUES (gen_random_uuid(), 'core', '1', 'x', 'x', 'x.y', 'en', 'app', '\"x\"'::jsonb)",
    ] {
        let mut tx =
            h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let written = sqlx::query(statement).execute(tx.conn()).await;
        assert!(
            written.map_or(true, |done| done.rows_affected() == 0),
            "a tenant wrote the shared rows: {statement}"
        );
        tx.rollback().await.unwrap();
    }
}

impl Harness {
    /// The config item of tenant A's message `key`.
    async fn item(&self, key: &str) -> Value {
        let mut next = Some(format!(
            "/{}/api/admin/config/types/{MESSAGES}/items?page[size]=200",
            self.a.slug
        ));
        while let Some(path) = next {
            let (status, body) = self.get(&path, &self.a, self.a.admin).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let found = body["data"].as_array().unwrap().iter().find(|item| {
                item["attributes"]["key"]
                    .as_str()
                    .is_some_and(|k| k == key || k.starts_with(&format!("{key}:")))
            });
            if let Some(found) = found {
                return found.clone();
            }
            next = body["links"]["next"].as_str().map(str::to_owned);
        }
        panic!("no config item {key}");
    }
}
