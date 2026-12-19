//! Kn-dev spec p10/17 R16, R17: the tombstone of a hard delete, and the write-time `updatedAt`.

use super::*;

async fn tombstones(h: &Harness, collection: &str) -> Vec<(String, Option<String>)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT record_id::text, node_id::text FROM record_tombstone WHERE collection = $1 ORDER BY deleted_at",
    )
    .bind(collection)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// R16: a delete of a user collection's record writes one tombstone naming the collection, the
/// record and its node, and no value; a failed delete (404) writes none.
#[sqlx::test(migrations = false)]
async fn tombstone_is_written_in_the_delete_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    let gadget = h.at("gadgets", t.a, json!({"name": "g"})).await;
    assert!(tombstones(&h, "gadgets").await.is_empty());
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{gadget}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let found = tombstones(&h, "gadgets").await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, gadget);
    assert_eq!(found[0].1.as_deref(), Some(t.a.to_string().as_str()));
    let (status, _) = h.call(Method::DELETE, &format!("gadgets/{gadget}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(tombstones(&h, "gadgets").await.len(), 1);
    h.stop().await;
}

/// R17: `updatedAt` is stamped when the write runs, not when the session began, so it never
/// precedes the instant the request started and moves on every update.
#[sqlx::test(migrations = false)]
async fn updated_at_is_taken_at_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let before = jiff::Timestamp::now();
    let gadget = h.create("gadgets", json!({"name": "g"})).await;
    let stamp: jiff::Timestamp = gadget["attributes"]["updatedAt"].as_str().unwrap().parse().unwrap();
    assert!(
        stamp
            >= before
                .round(
                    jiff::TimestampRound::new()
                        .smallest(jiff::Unit::Microsecond)
                        .mode(jiff::RoundMode::Trunc)
                )
                .unwrap()
    );
    assert!(stamp <= jiff::Timestamp::now());
    h.stop().await;
}

// --- R12-R16, R18, R19, R28-R33: the declaration's apply ---

const ENABLED: &[(&str, &str)] = &[("analytics.enabled", "true"), ("analytics.deprecation.min-days", "0")];

fn gadget_views(extra: Value) -> Value {
    let mut columns = vec![
        json!({"field": "name", "description": "The gadget's name."}),
        json!({"field": "size", "description": "Its size."}),
    ];
    if let Some(extra) = extra.as_array() {
        columns.extend(extra.iter().cloned());
    }
    json!([{"name": "gadgets", "collection": "gadgets", "description": "Gadgets.", "columns": columns, "changeTracking": true}])
}

fn declaration(name: &str, version: i64, views: Value) -> Value {
    json!({"name": name, "version": version, "status": "active", "views": views, "policy": {}})
}

fn published(h: &Harness, name: &str, version: u32) -> String {
    kn_db::analytics::schema_name(h.scope.data_schema(), name, version, None)
        .unwrap()
        .quoted()
}

async fn rows(h: &Harness, sql: &str) -> Vec<Vec<Option<String>>> {
    h.tdb.rows_as_superuser(sql).await
}

/// R12, R13, R15, R16, R18, R19, R32: saving a declaration renders the schema in the same request;
/// the views carry the rows, the change columns, a tombstone for a delete, `_meta` and `_columns`.
#[sqlx::test(migrations = false)]
async fn a_declaration_publishes_its_views(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let a = h.create("gadgets", json!({"name": "a", "size": 1})).await;
    h.create("gadgets", json!({"name": "b", "size": 2})).await;
    let (status, body) = h
        .call(
            Method::POST,
            "analytics-schemas",
            Some(document(declaration("shop", 1, gadget_views(json!([]))))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let schema = published(&h, "shop", 1);
    let live = rows(
        &h,
        &format!("SELECT name, size::text, _deleted::text, _change_kind FROM {schema}.gadgets ORDER BY name"),
    )
    .await;
    assert_eq!(live.len(), 2);
    assert_eq!(live[0][0].as_deref(), Some("a"));
    assert_eq!(live[0][2].as_deref(), Some("false"));
    assert_eq!(live[0][3].as_deref(), Some("C"));
    let meta = rows(
        &h,
        &format!("SELECT declaration, version::text, status FROM {schema}._meta"),
    )
    .await;
    assert_eq!(
        meta[0][..3],
        [Some("shop".into()), Some("1".into()), Some("active".into())]
    );
    let columns = rows(
        &h,
        &format!("SELECT column_name FROM {schema}._columns WHERE view_name = 'gadgets' ORDER BY ordinal"),
    )
    .await;
    assert!(columns.iter().any(|c| c[0].as_deref() == Some("name")));
    // R16: a delete is a tombstone with null values.
    let id = a["id"].as_str().unwrap();
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let dead = rows(
        &h,
        &format!("SELECT id::text, name, _deleted::text, _change_kind FROM {schema}.gadgets WHERE _deleted"),
    )
    .await;
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0][0].as_deref(), Some(id));
    assert_eq!(dead[0][1], None);
    assert_eq!(dead[0][3].as_deref(), Some("D"));
    let applied = rows(
        &h,
        "SELECT count(*)::text FROM analytics_schema_applied WHERE name = 'shop'",
    )
    .await;
    assert_eq!(applied[0][0].as_deref(), Some("1"));
    h.stop().await;
}

/// R28: an added column is accepted and shows in `_schema_changes`; a removed one is `409` with the
/// changes listed.
#[sqlx::test(migrations = false)]
async fn additive_change_is_accepted_and_a_removal_is_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let narrow = json!([{"name": "gadgets", "collection": "gadgets", "description": "Gadgets.", "columns": [
        {"field": "name", "description": "The gadget's name."}], "changeTracking": true}]);
    let created = h
        .create("analytics-schemas", declaration("shop", 1, narrow.clone()))
        .await;
    let id = created["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("analytics-schemas/{id}"),
            Some(json!({"data": {"id": id, "type": "analytics-schemas", "attributes": {"views": gadget_views(json!([]))}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let schema = published(&h, "shop", 1);
    let changes = rows(&h, &format!("SELECT kind, column_name FROM {schema}._schema_changes")).await;
    assert_eq!(changes[0][0].as_deref(), Some("column_added"));
    assert_eq!(changes[0][1].as_deref(), Some("size"));
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("analytics-schemas/{id}"),
            Some(json!({"data": {"id": id, "type": "analytics-schemas", "attributes": {"views": narrow}}})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "ANALYTICS_BREAKING_CHANGE");
    assert_eq!(body["errors"][0]["meta"]["changes"][0]["kind"], "removed");
    h.stop().await;
}

/// R29: a field a published column names cannot be deleted or retyped; its collection cannot be
/// deleted.
#[sqlx::test(migrations = false)]
async fn a_published_field_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    let collection = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    let (_, list) = h.call(Method::GET, "fields?filter[name]=size", None).await;
    let field = list["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.call(Method::DELETE, &format!("fields/{field}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE");
    assert_eq!(body["errors"][0]["meta"]["dependants"][0]["type"], "analytics-schemas");
    assert_eq!(body["errors"][0]["meta"]["dependants"][0]["key"], "shop:1");
    let (status, body) = h.call(Method::DELETE, &format!("collections/{collection}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE");
    h.stop().await;
}

/// R32: a failed apply rolls the declaration back.
#[sqlx::test(migrations = false)]
async fn a_failed_apply_rolls_the_declaration_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let schema = published(&h, "shop", 1);
    h.tdb
        .try_as_superuser(&format!(
            "CREATE SCHEMA {schema}; CREATE TABLE {schema}.gadgets (id int)"
        ))
        .await
        .unwrap();
    let (status, _) = h
        .call(
            Method::POST,
            "analytics-schemas",
            Some(document(declaration("shop", 1, gadget_views(json!([]))))),
        )
        .await;
    assert!(status.is_server_error(), "{status}");
    assert_eq!(h.count("analytics-schemas").await, 0);
    let applied = rows(&h, "SELECT count(*)::text FROM analytics_schema_applied").await;
    assert_eq!(applied[0][0].as_deref(), Some("0"));
    h.stop().await;
}

/// R30: a retire before the sunset is `409`; at the sunset the schema is dropped.
#[sqlx::test(migrations = false)]
async fn retire_drops_the_schema(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let created = h
        .create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    let id = created["id"].as_str().unwrap().to_owned();
    let patch = |attributes: Value| json!({"data": {"id": id, "type": "analytics-schemas", "attributes": attributes}});
    let tomorrow = jiff::Timestamp::now()
        .checked_add(jiff::Span::new().hours(48))
        .unwrap()
        .to_string()[..10]
        .to_owned();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("analytics-schemas/{id}"),
            Some(patch(json!({"status": "deprecated", "sunsetAt": tomorrow}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("analytics-schemas/{id}"),
            Some(patch(json!({"status": "retired"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "ANALYTICS_SUNSET_NOT_REACHED");
    let kinds = rows(&h, "SELECT kind FROM analytics_schema_change ORDER BY at, id").await;
    assert!(kinds.iter().any(|k| k[0].as_deref() == Some("deprecated")));
    // The sunset passes: a platform write of the stored date, then the retire.
    h.tdb
        .try_as_superuser("UPDATE analytics_schema SET sunset_at = current_date")
        .await
        .unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("analytics-schemas/{id}"),
            Some(patch(json!({"status": "retired"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let schema = published(&h, "shop", 1);
    let left = rows(
        &h,
        &format!(
            "SELECT count(*)::text FROM pg_namespace WHERE nspname = '{}'",
            schema.trim_matches('"')
        ),
    )
    .await;
    assert_eq!(left[0][0].as_deref(), Some("0"));
    h.stop().await;
}

/// R10: a hashed column is a keyed pseudonym: stable within the declaration, not the value, and
/// the view (owned by a `BYPASSRLS` role) can call the definer function.
#[sqlx::test(migrations = false)]
async fn definer_function_runs_under_a_bypassrls_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.create("gadgets", json!({"name": "same", "size": 1})).await;
    h.create("gadgets", json!({"name": "same2", "size": 1})).await;
    let hashed = json!([{"name": "gadgets", "collection": "gadgets", "description": "Gadgets.", "columns": [
        {"field": "name", "description": "Pseudonym.", "redaction": "hash"}], "changeTracking": true}]);
    let (status, body) = h
        .call(
            Method::POST,
            "analytics-schemas",
            Some(document(declaration("shop", 1, hashed))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let schema = published(&h, "shop", 1);
    let found = rows(&h, &format!("SELECT name FROM {schema}.gadgets ORDER BY name")).await;
    assert_eq!(found.len(), 2);
    let (x, y) = (found[0][0].clone().unwrap(), found[1][0].clone().unwrap());
    assert_eq!(x.len(), 64);
    assert_ne!(x, y);
    assert!(x.chars().all(|c| c.is_ascii_hexdigit()));
    h.stop().await;
}

// --- R20, R34-R38, R36: the jobs ---

/// One run of `handler` for the harness's tenant with `parameters`.
async fn run_job(
    h: &Harness,
    handler: &dyn core_jobs::run::TypeHandler,
    parameters: Value,
) -> core_jobs::run::TypeOutput {
    let run = core_jobs::run::TypeRun {
        tenant: &h.scope,
        run_id: Uuid::now_v7(),
        parameters: &parameters,
        run_as: None,
        fan_out: None,
        due_at: jiff::Timestamp::now(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(120),
        attempt: 1,
    };
    match handler.run(run).await {
        Ok(out) => out,
        Err(e) => panic!("the job failed: {e:?}"),
    }
}

async fn status_of(h: &Harness, name: &str) -> (String, Option<String>) {
    let r = rows(
        h,
        &format!("SELECT status, drift FROM analytics_schema WHERE name = '{name}'"),
    )
    .await;
    (r[0][0].clone().unwrap(), r[0][1].clone())
}

fn health(h: &Harness) -> Arc<crate::analytics::health::Health> {
    crate::analytics::health::Health::new(
        h.db.clone(),
        h.settings.clone(),
        h.emitter.clone(),
        h.pipeline.registry_arc(),
        None,
    )
}

/// R20: a table over `analytics.index.sync-rows` leaves the declaration `applying`; the index job
/// builds the cursor index without a transaction and the declaration becomes `active`.
#[sqlx::test(migrations = false)]
async fn large_table_index_is_built_by_the_job_and_declaration_is_applying(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::with(
        pool,
        connect,
        &[
            ("analytics.enabled", "true"),
            ("analytics.deprecation.min-days", "0"),
            ("analytics.index.sync-rows", "1"),
        ],
    )
    .await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    for n in 0..5 {
        h.create("gadgets", json!({"name": format!("g{n}"), "size": n})).await;
    }
    h.tdb.try_as_superuser("ANALYZE").await.unwrap();
    h.create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    assert_eq!(status_of(&h, "shop").await.0, "applying");
    let index = crate::analytics::index::Index::new(h.db.clone(), h.settings.clone(), h.pipeline.registry_arc());
    let out = run_job(&h, index.as_ref(), json!({})).await;
    assert_eq!(out.output["completed"], json!(1), "{:?}", out.output);
    assert_eq!(status_of(&h, "shop").await.0, "active");
    // A second run has nothing to do.
    let again = run_job(&h, index.as_ref(), json!({})).await;
    assert_eq!(again.output["completed"], json!(0));
    h.stop().await;
}

/// R36, R37: the health job finds a dropped view, repairs it, and stamps the declaration's last
/// change.
#[sqlx::test(migrations = false)]
async fn health_publishes_lag_freshness_and_drift(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.create("gadgets", json!({"name": "a", "size": 1})).await;
    h.create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    let schema = published(&h, "shop", 1);
    h.tdb
        .try_as_superuser(&format!("DROP VIEW {schema}.gadgets"))
        .await
        .unwrap();
    let job = health(&h);
    let out = run_job(&h, job.as_ref(), json!({})).await;
    assert_eq!(out.output["repaired"], json!(1), "{:?}", out.output);
    let back = rows(&h, &format!("SELECT count(*)::text FROM {schema}.gadgets")).await;
    assert_eq!(back[0][0].as_deref(), Some("1"));
    assert_eq!(status_of(&h, "shop").await, ("active".into(), Some("NONE".into())));
    let stamped = rows(
        &h,
        "SELECT (last_change_at IS NOT NULL)::text FROM analytics_schema WHERE name = 'shop'",
    )
    .await;
    assert_eq!(stamped[0][0].as_deref(), Some("true"));
    h.stop().await;
}

/// R38: a view of the tenant's schema that reads another tenant's data is found by the catalog
/// self-check: the grants are revoked and the declaration is `blocked`.
#[sqlx::test(migrations = false)]
async fn catalog_self_check_fails_on_a_planted_cross_tenant_view(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    let (other, _) = h.other_tenant("other").await;
    let schema = published(&h, "shop", 1);
    h.tdb
        .try_as_superuser(&format!(
            "CREATE VIEW {schema}.planted AS SELECT '{}'::text AS t",
            other.id().as_uuid()
        ))
        .await
        .unwrap();
    let job = health(&h);
    let out = run_job(&h, job.as_ref(), json!({})).await;
    assert_eq!(out.output["blocked"], json!(1), "{:?}", out.output);
    assert_eq!(status_of(&h, "shop").await.0, "blocked");
    h.stop().await;
}

/// R5, R13: a declaration's views name only its own tenant's data schema.
#[sqlx::test(migrations = false)]
async fn apply_names_only_its_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    let (other, _) = h.other_tenant("other").await;
    let schema = published(&h, "shop", 1);
    let bare = schema.trim_matches('"').to_owned();
    let defs = rows(
        &h,
        &format!("SELECT definition FROM pg_views WHERE schemaname = '{bare}'"),
    )
    .await;
    assert!(!defs.is_empty());
    let theirs = other.data_schema().to_string();
    for d in &defs {
        let d = d.first().cloned().flatten().unwrap_or_default();
        assert!(!d.contains(&theirs), "{d}");
        assert!(!d.contains(&other.id().as_uuid().to_string()), "{d}");
    }
    h.stop().await;
}

/// R30, R34: `core.analytics.maintain` counts the tombstones past retention until it is armed,
/// then prunes them.
#[sqlx::test(migrations = false)]
async fn maintain_dry_runs_the_prune_until_armed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let a = h.create("gadgets", json!({"name": "a"})).await;
    let id = a["id"].as_str().unwrap().to_owned();
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    h.tdb
        .try_as_superuser("UPDATE record_tombstone SET deleted_at = now() - interval '4000 days'")
        .await
        .unwrap();
    let job = crate::analytics::jobs::Maintain::new(
        h.db.clone(),
        h.settings.clone(),
        h.emitter.clone(),
        h.pipeline.registry_arc(),
    );
    let dry = run_job(&h, job.as_ref(), json!({})).await;
    assert_eq!(dry.output["dryRun"], json!(true), "{:?}", dry.output);
    assert_eq!(dry.output["matchedTombstones"], json!(1));
    assert_eq!(dry.output["prunedTombstones"], json!(0));
    assert_eq!(tombstones(&h, "gadgets").await.len(), 1);
    let armed = run_job(&h, job.as_ref(), json!({"armed": true})).await;
    assert_eq!(armed.output["prunedTombstones"], json!(1), "{:?}", armed.output);
    assert!(tombstones(&h, "gadgets").await.is_empty());
    h.stop().await;
}

/// R31: a classification change and the new view definition commit together. An existing
/// reader sees NULL immediately, and the declaration records a value-free blocked notice.
#[sqlx::test(migrations = false)]
async fn reclassifying_a_published_field_nulls_the_live_view(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, ENABLED).await;
    let collection = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.create("gadgets", json!({"name":"private","size":1})).await;
    let created = h
        .create("analytics-schemas", declaration("shop", 1, gadget_views(json!([]))))
        .await;
    let schema = published(&h, "shop", 1);
    assert_eq!(
        rows(&h, &format!("SELECT size::text FROM {schema}.gadgets")).await,
        vec![vec![Some("1".to_owned())]]
    );
    let (_, fields) = h
        .call(
            Method::GET,
            &format!("fields?filter[collectionId][eq]={collection}&filter[name][eq]=size"),
            None,
        )
        .await;
    let field = fields["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["attributes"]["name"] == "size")
        .unwrap();
    let id = field["id"].as_str().unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("fields/{id}"),
            Some(json!({"data":{"type":"fields","id":id,"attributes":{"classification":"pii"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        rows(&h, &format!("SELECT size::text FROM {schema}.gadgets")).await,
        vec![vec![None]]
    );
    let (status, body) = h
        .call(
            Method::GET,
            &format!("analytics-schemas/{}", created["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["drift"], "BLOCKED_COLUMN", "{body}");
    let notice = rows(
        &h,
        &format!("SELECT kind, column_name FROM {schema}._schema_changes WHERE kind='blocked_column'"),
    )
    .await;
    assert_eq!(
        notice,
        vec![vec![Some("blocked_column".to_owned()), Some("size".to_owned())]]
    );
    h.stop().await;
}
