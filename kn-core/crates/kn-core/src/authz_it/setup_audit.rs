//! Setup history (spec p2/19): option A on a config type's history routes (annex §5) and the
//! setup audit trail `GET /api/admin/config/audit` (R7, C1, annex §4) against a real Postgres and
//! the core process.

use super::*;

fn audit_path(tenant: &T, query: &str) -> String {
    format!("/{}/api/admin/config/audit{query}", tenant.slug)
}

fn ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap().to_owned())
        .collect()
}

/// The path and query of a link, as the harness calls it.
fn local(link: &Value) -> String {
    link.as_str().unwrap().to_owned()
}

/// R7, C1: a committed config write is in the trail, newest first, with its operation, version,
/// actor and readable changed fields; pages are a keyset with no repeat; the filters and the
/// position are checked; option A refuses a caller without `VIEW_SETUP`.
#[sqlx::test(migrations = false)]
async fn setup_audit_projects_metadata_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profiles",
            json!({"name": "Auditors", "description": "first"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, admin, "profiles", &id, json!({"description": "second"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let filtered = format!("?filter[configType][eq]=profiles&filter[recordId][eq]={id}");
    let (status, body) = h.get(&audit_path(&h.b, &filtered), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries = body["data"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{body}");
    let newest = &entries[0]["attributes"];
    assert_eq!(entries[0]["type"], json!("config-audit-entries"));
    assert!(
        entries[0]["id"]
            .as_str()
            .unwrap()
            .starts_with(&format!("profiles/{id}/"))
    );
    assert_eq!(newest["operation"], json!("UPDATED"));
    assert_eq!(newest["version"], json!("2"));
    assert_eq!(newest["source"], json!("API"));
    assert_eq!(newest["actorId"], json!(admin.to_string()));
    assert_eq!(newest["changedFields"], json!(["description"]));
    assert_eq!(entries[1]["attributes"]["operation"], json!("CREATED"));
    assert!(body["links"]["next"].is_null(), "{body}");
    assert!(body["meta"]["range"]["since"].is_string());

    // Pages of one: a keyset traversal, every entry once, then exhausted.
    let (status, page1) = h
        .get(&audit_path(&h.b, &format!("{filtered}&page[size]=1")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{page1}");
    assert_eq!(ids(&page1), vec![entries[0]["id"].as_str().unwrap().to_owned()]);
    let next = local(&page1["links"]["next"]);
    assert!(next.contains("filter%5Bbefore%5D="), "{next}");
    let (status, page2) = h.get(&next, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    assert_eq!(ids(&page2), vec![entries[1]["id"].as_str().unwrap().to_owned()]);
    assert!(page2["links"]["next"].is_null(), "{page2}");
    // Refresh: the first link starts again without a position.
    assert!(!local(&page2["links"]["first"]).contains("before"));

    // A position is bound to its filters, and nothing but these filters is admitted.
    let tampered = next.replace("filter%5BrecordId%5D%5Beq%5D=", "filter%5BactorId%5D%5Beq%5D=");
    let (status, body) = h.get(&tampered, &h.b, admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );
    for bad in [
        "?filter[configType][eq]=nope",
        "?filter[name][eq]=x",
        "?filter[recordId][eq]=12",
        "?filter[since]=yesterday",
        "?filter[since]=2026-01-02T00:00:00Z&filter[until]=2026-01-01T00:00:00Z",
        "?filter[since]=2020-01-01T00:00:00Z&filter[until]=2026-01-01T00:00:00Z",
        "?filter[before]=garbage",
        "?page[number]=2",
    ] {
        let (status, body) = h.get(&audit_path(&h.b, bad), &h.b, admin).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{bad}: {body}"
        );
    }

    // A refused write adds nothing: the stale write commits no version.
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profiles",
            json!({"name": "Auditors", "description": "duplicate"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, body) = h.get(&audit_path(&h.b, &filtered), &h.b, admin).await;
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "{body}");

    // Option A: no `VIEW_SETUP`, no setup history, though the collection itself is readable.
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h.get(&audit_path(&h.b, ""), &h.b, member).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    // `ui-setup-categories` has no read permission; `ui-routes` needs `VIEW_SETUP` (spec p2/33).
    let categories = api_path(&h.b, "ui-setup-categories?page[size]=1");
    let (status, body) = h.get(&categories, &h.b, member).await;
    assert_eq!(status, StatusCode::OK, "the member reads setup categories: {body}");
    let category = body["data"][0]["id"].as_str().unwrap().to_owned();
    for rest in [
        format!("ui-setup-categories/{category}/_history"),
        format!("ui-setup-categories/{category}/_history/1"),
        format!("ui-setup-categories/{category}/_diff?fromVersion=1"),
        "ui-setup-categories/_history".to_owned(),
    ] {
        let (status, body) = h.get(&api_path(&h.b, &rest), &h.b, member).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::FORBIDDEN, "FORBIDDEN"),
            "{rest}: {body}"
        );
        assert_eq!(detail(&body), core_api::records::SETUP_HISTORY_REQUIRED, "{rest}");
    }
    let (status, body) = h
        .get(&api_path(&h.b, &format!("profiles/{id}/_history")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "the admin keeps setup history: {body}");

    // Another tenant's admin sees none of it.
    let (status, body) = h.get(&audit_path(&h.a, &filtered), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "{body}");
}

/// Spec p2/40 rules 4 and 10: every entry's `links.self` is its own route, which serves it under
/// the list's authorization (`404` for an unknown, malformed or foreign id); the list's links are
/// the JSON:API set, and `prev` of a later page is the page before it.
#[sqlx::test(migrations = false)]
async fn setup_audit_entries_link_to_themselves(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, body) = h
        .post(
            &h.b,
            admin,
            "profiles",
            json!({"name": "Linked", "description": "first"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    for description in ["second", "third"] {
        let (status, body) = h
            .patch(&h.b, admin, "profiles", &id, json!({"description": description}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let filtered = format!("?filter[configType][eq]=profiles&filter[recordId][eq]={id}");
    let (status, list) = h.get(&audit_path(&h.b, &filtered), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let entries = list["data"].as_array().unwrap().clone();
    assert_eq!(entries.len(), 3, "{list}");
    for name in ["self", "first", "last"] {
        assert!(list["links"][name].is_string(), "links.{name}: {list}");
    }
    assert!(list["links"]["prev"].is_null(), "{list}");
    assert!(list["links"]["next"].is_null(), "{list}");

    // Every entry links to itself, and the link serves that entry alone.
    for entry in &entries {
        let entry_id = entry["id"].as_str().unwrap();
        let self_link = local(&entry["links"]["self"]);
        assert_eq!(
            self_link,
            format!("/{}/api/admin/config/audit/{}", h.b.slug, entry_id.replace('/', "%2F")),
        );
        let response = h.send(Method::GET, &self_link, &h.b, Some(admin), None).await;
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        let (status, one) = read(response).await;
        assert_eq!(status, StatusCode::OK, "{one}");
        assert_eq!(one["data"], *entry, "{one}");
        assert_eq!(one["jsonapi"], json!({"version": "1.1"}));
    }

    // Pages of one: next, then prev back to the page before; last is the oldest entry.
    let (status, page1) = h
        .get(&audit_path(&h.b, &format!("{filtered}&page[size]=1")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{page1}");
    assert_eq!(page1["data"], json!([entries[0]]), "{page1}");
    assert!(page1["links"]["prev"].is_null(), "{page1}");
    let (status, page2) = h.get(&local(&page1["links"]["next"]), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    assert_eq!(page2["data"], json!([entries[1]]), "{page2}");
    let prev = local(&page2["links"]["prev"]);
    assert!(prev.contains("filter%5Bafter%5D="), "{prev}");
    let (status, back) = h.get(&prev, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(back["data"], page1["data"], "prev of next is the first page: {back}");
    assert!(
        back["links"]["prev"].is_null(),
        "nothing is newer than the newest: {back}"
    );
    assert!(back["links"]["next"].is_string(), "{back}");
    let (status, last) = h.get(&local(&page1["links"]["last"]), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{last}");
    assert_eq!(last["data"], json!([entries[2]]), "{last}");
    assert_eq!(last["data"][0]["attributes"]["operation"], json!("CREATED"));
    assert!(
        last["links"]["next"].is_null(),
        "nothing is older than the oldest: {last}"
    );
    let (status, before_last) = h.get(&local(&last["links"]["prev"]), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{before_last}");
    assert_eq!(before_last["data"], page2["data"], "{before_last}");

    // A position names one direction, and is bound to its filters.
    let both = format!("{prev}&filter%5Bbefore%5D=x");
    let (status, body) = h.get(&both, &h.b, admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );
    let tampered = prev.replace("filter%5BrecordId%5D%5Beq%5D=", "filter%5BactorId%5D%5Beq%5D=");
    let (status, body) = h.get(&tampered, &h.b, admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );

    // The bytes served hold wire ids (kn-dev spec p10/09 R14, R18, R33), `links.history` works as
    // served, and a bare UUID is refused (R23, R26).
    let record: Uuid = id.parse().unwrap();
    let wired = kn_wire_id::encode(kn_wire_id::Prefix::parse("prf").unwrap(), record);
    let (status, served) = raw(&h, &audit_path(&h.b, &filtered.replace(&id, &wired)), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{served}");
    let first = &served["data"][0];
    assert_eq!(first["attributes"]["recordId"], json!(wired), "{first}");
    let actor = kn_wire_id::encode(kn_wire_id::Prefix::parse("usr").unwrap(), admin);
    assert_eq!(first["attributes"]["actorId"], json!(actor), "{first}");
    assert!(
        first["id"]
            .as_str()
            .unwrap()
            .starts_with(&format!("profiles/{wired}/rvn_")),
        "{first}"
    );
    let history = first["links"]["history"].as_str().unwrap();
    assert!(
        history.contains(&format!("/api/profiles/{wired}/_history/")),
        "{history}"
    );
    let (status, version) = raw(&h, history, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{version}");
    let path = |filter: &str, value: &str| audit_path(&h.b, &format!("?filter%5B{filter}%5D%5Beq%5D={value}"));
    for (filter, value, wanted) in [
        ("recordId", wired.as_str(), StatusCode::OK),
        ("actorId", actor.as_str(), StatusCode::OK),
        ("recordId", &record.to_string(), StatusCode::BAD_REQUEST),
        ("actorId", &admin.to_string(), StatusCode::BAD_REQUEST),
        ("actorId", wired.as_str(), StatusCode::BAD_REQUEST),
        ("recordUUID", &record.to_string(), StatusCode::BAD_REQUEST),
    ] {
        let (status, body) = raw(&h, &path(filter, value), &h.b, admin).await;
        assert_eq!(status, wanted, "{filter}={value}: {body}");
    }
    let bare = entries[0]["id"].as_str().unwrap().replace('/', "%2F");
    let (status, body) = raw(&h, &audit_path(&h.b, &format!("/{bare}")), &h.b, admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Unknown, malformed and foreign ids are not found.
    let entry_id = entries[0]["id"].as_str().unwrap().to_owned();
    let entry_path =
        |tenant: &T, id: &str| format!("/{}/api/admin/config/audit/{}", tenant.slug, id.replace('/', "%2F"));
    let unknown = format!("profiles/{id}/{}", Uuid::now_v7());
    let other_record = format!("profiles/{}/{}", Uuid::now_v7(), entry_id.rsplit('/').next().unwrap());
    let other_type = entry_id.replacen("profiles/", "roles/", 1);
    for missing in [
        unknown.as_str(),
        other_record.as_str(),
        other_type.as_str(),
        "profiles",
        "nope/x/y",
    ] {
        let (status, body) = h.get(&entry_path(&h.b, missing), &h.b, admin).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{missing}: {body}"
        );
    }
    let (status, body) = h.get(&entry_path(&h.a, &entry_id), &h.a, h.a.admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::NOT_FOUND, "NOT_FOUND"),
        "another tenant's admin: {body}"
    );

    // The list's caller check: no `VIEW_SETUP`, no entry.
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h.get(&entry_path(&h.b, &entry_id), &h.b, member).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
}

/// Annex §4: history is append-only, so a cursor's tuple never moves.
#[sqlx::test(migrations = false)]
async fn record_versions_are_append_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Immutable"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut admin = h.tdb.admin().await;
    let refused = sqlx::query("UPDATE record_version SET created_at = now() - interval '1 day' WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("append-only"), "{refused}");
}

// --- Annex S07, S09 and the large-item proof (spec p2/19 §10) ---

const PICKLISTS: &str = "global-picklists";

fn picklist(name: &str, description: &str) -> Value {
    json!({"name": name, "description": description, "restricted": false, "values": [{"value": "a"}]})
}

/// The picklist audit of one tenant, newest first, `size` a page.
fn picklist_audit(tenant: &T, size: usize) -> String {
    audit_path(
        tenant,
        &format!("?filter[configType][eq]={PICKLISTS}&page[size]={size}"),
    )
}

impl Harness {
    /// A created picklist's id.
    async fn picklist(&self, tenant: &T, name: &str, description: &str) -> String {
        let (status, body) = self
            .post(tenant, tenant.admin, PICKLISTS, picklist(name, description))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    /// Every entry from `path` on, following `links.next` to the end, with no entry twice.
    async fn traverse(&self, tenant: &T, user: Uuid, path: String) -> Vec<String> {
        let mut seen = Vec::new();
        let mut next = Some(path);
        while let Some(path) = next.take() {
            let (status, page) = self.get(&path, tenant, user).await;
            assert_eq!(status, StatusCode::OK, "{path}: {page}");
            for id in ids(&page) {
                assert!(!seen.contains(&id), "{id} twice in one traversal");
                seen.push(id);
            }
            next = page["links"]["next"].as_str().map(str::to_owned);
        }
        seen
    }

    /// The audit entry ids of one record, newest first.
    async fn entries_of(&self, tenant: &T, record: &str) -> Vec<String> {
        let path = audit_path(tenant, &format!("?filter[recordId][eq]={record}"));
        let (status, body) = self.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        ids(&body)
    }
}

/// A connection that holds one picklist row `FOR UPDATE`, so a write to it waits inside its own
/// transaction: that transaction began, and stamped its history `created_at`, before the wait.
struct RowHold(sqlx::PgConnection);

impl RowHold {
    async fn take(h: &Harness, id: &str) -> Self {
        let mut connection = h.tdb.admin().await;
        sqlx::query("BEGIN").execute(&mut connection).await.unwrap();
        sqlx::query("SELECT 1 FROM global_picklist WHERE id = $1 FOR UPDATE")
            .bind(crate::testing::parse_any(id).unwrap())
            .execute(&mut connection)
            .await
            .unwrap();
        Self(connection)
    }

    /// Waits until another session waits on a lock, then returns.
    async fn waited_on(h: &Harness) {
        let mut watcher = h.tdb.admin().await;
        for _ in 0..500 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&mut watcher)
            .await
            .unwrap();
            if waiting > 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no write waited on the held row");
    }

    async fn release(mut self) {
        sqlx::query("COMMIT").execute(&mut self.0).await.unwrap();
    }
}

/// Annex S07, option A on a deleted config item: its history and diff stay readable to a
/// `VIEW_SETUP` reader of the type, the trail keeps the delete, `toVersion=current` has no row to
/// read, and a revert does not bring the item back; a caller without the grant and another
/// tenant see nothing.
#[sqlx::test(migrations = false)]
async fn deleted_config_history_stays_readable_and_never_resurrects(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let id = h.picklist(&h.b, "doomed", "first").await;
    let (status, body) = h
        .patch(&h.b, admin, PICKLISTS, &id, json!({"description": "second"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.delete(&h.b, admin, PICKLISTS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let history = api_path(&h.b, &format!("{PICKLISTS}/{id}/_history"));
    let (status, body) = h.get(&history, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let types: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["attributes"]["changeType"].as_str().unwrap())
        .collect();
    assert_eq!(types, ["DELETED", "UPDATED", "CREATED"], "{body}");
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{PICKLISTS}/{id}/_history/2")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["snapshot"]["description"], "second");
    let diff = api_path(&h.b, &format!("{PICKLISTS}/{id}/_diff?fromVersion=1&toVersion=2"));
    let (status, body) = h.get(&diff, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["data"]["attributes"]["changes"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "description", "from": "first", "to": "second"})),
        "{body}"
    );
    let current = api_path(&h.b, &format!("{PICKLISTS}/{id}/_diff?fromVersion=1&toVersion=current"));
    let (status, body) = h.get(&current, &h.b, admin).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");

    // No resurrection: a revert of a deleted item is not found and writes nothing.
    let revert = json!({"data": {"type": "metadata-reverts", "attributes": {"version": 2}}});
    let path = api_path(&h.b, &format!("{PICKLISTS}/{id}/_revert"));
    let (status, body) = h.call(Method::POST, &path, &h.b, Some(admin), Some(revert)).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    let (status, _) = h.get(&api_path(&h.b, &format!("{PICKLISTS}/{id}")), &h.b, admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = h.get(&history, &h.b, admin).await;
    assert_eq!(
        body["data"].as_array().unwrap().len(),
        3,
        "the revert wrote no version: {body}"
    );

    // The trail keeps the delete, newest first.
    let entries = h.entries_of(&h.b, &id).await;
    assert_eq!(entries.len(), 3, "{entries:?}");
    let (status, body) = h
        .get(&audit_path(&h.b, &format!("?filter[recordId][eq]={id}")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["attributes"]["operation"], json!("DELETED"), "{body}");

    // Option A holds on a deleted item: no `VIEW_SETUP`, no history, no trail.
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    for path in [history.clone(), diff.clone()] {
        let (status, body) = h.get(&path, &h.b, member).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }
    // Another tenant's admin: no such record, no entry.
    let foreign = api_path(&h.a, &format!("{PICKLISTS}/{id}/_history"));
    let (status, body) = h.get(&foreign, &h.a, h.a.admin).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    assert!(h.entries_of(&h.a, &id).await.is_empty());
}

/// Annex S09 (`audit_late_commit_below_cursor_joins_live_page`): a writer whose transaction began
/// before a newer committed entry, and commits after the first page was read, has a tuple below
/// that page's position: the continuation shows it once, and no entry repeats. The late writer is
/// a picklist update, which holds the tenant's metadata fence while it waits (picklists feed the
/// authorization compiler), so the newer entry is a flow, which takes no fence; the audit is read
/// across types from the database's clock just before the test's first write.
#[sqlx::test(migrations = false)]
async fn audit_late_commit_below_cursor_joins_live_page(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let since: String =
        sqlx::query_scalar("SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")
            .fetch_one(&mut h.tdb.admin().await)
            .await
            .unwrap();
    let audit = |size: usize| audit_path(&h.b, &format!("?filter[since]={since}&page[size]={size}"));
    let base = h.picklist(&h.b, "base", "base").await;
    let late = h.picklist(&h.b, "late", "before").await;

    let hold = RowHold::take(&h, &late).await;
    let writer = h.patch(&h.b, admin, PICKLISTS, &late, json!({"description": "after"}));
    let reader = async {
        RowHold::waited_on(&h).await;
        // Committed after the writer's transaction began: newer than the writer's tuple.
        let flow = json!({
            "name": "newer", "displayName": "newer", "active": false,
            "trigger": {"type": "manual", "config": {}},
            "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}},
        });
        let (status, body) = h.post(&h.b, admin, "flows", flow).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let newer = body["data"]["id"].as_str().unwrap().to_owned();
        let (status, page1) = h.get(&audit(1), &h.b, admin).await;
        assert_eq!(status, StatusCode::OK, "{page1}");
        assert_eq!(ids(&page1), h.entries_of(&h.b, &newer).await, "{page1}");
        hold.release().await;
        page1
    };
    let ((status, body), page1) = tokio::join!(writer, reader);
    assert_eq!(status, StatusCode::OK, "{body}");

    let late_entries = h.entries_of(&h.b, &late).await;
    assert_eq!(late_entries.len(), 2, "{late_entries:?}");
    let updated = late_entries[0].clone();
    let rest = h
        .traverse(&h.b, admin, page1["links"]["next"].as_str().unwrap().to_owned())
        .await;
    assert_eq!(
        rest.iter().filter(|id| **id == updated).count(),
        1,
        "the late update joins the continuation once: {rest:?}"
    );
    assert!(rest.contains(&late_entries[1]) && rest.ends_with(&h.entries_of(&h.b, &base).await));
    assert!(!rest.contains(&ids(&page1)[0]), "page 1's entry never repeats");
    // Refresh: a new traversal from the top holds every entry once, the newer flow first.
    let full = h.traverse(&h.b, admin, audit(1)).await;
    assert_eq!(full[1..], rest[..], "{full:?}");
}

/// Annex S09 (`audit_late_commit_above_cursor_requires_refresh`): a writer that began before the
/// first page and commits after it, with nothing newer committed meanwhile, lands above the
/// page's position: the continuation never shows it, and Refresh (`links.first`, a new
/// traversal) does, first. Equal timestamps (one apply, one transaction) are ordered by id with
/// no entry lost or repeated; a caller whose grant is revoked mid-traversal is refused.
#[sqlx::test(migrations = false)]
async fn audit_late_commit_above_cursor_requires_refresh(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    // Two items in one config apply: one transaction, one `created_at`.
    let items = json!({"items": [
        {"configType": PICKLISTS, "content": {"name": "twin-one", "values": [{"value": "a"}]}},
        {"configType": PICKLISTS, "content": {"name": "twin-two", "values": [{"value": "a"}]}},
    ]});
    let plans = format!("/{}/api/admin/config/plans", h.b.slug);
    let (status, plan) = h
        .call(
            Method::POST,
            &plans,
            &h.b,
            Some(admin),
            Some(json!({"data": {"type": "config-plans", "attributes": items}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut apply = items.clone();
    apply["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    apply["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    let applies = format!("/{}/api/admin/config/applies", h.b.slug);
    let (status, applied) = h
        .call(
            Method::POST,
            &applies,
            &h.b,
            Some(admin),
            Some(json!({"data": {"type": "config-applies", "attributes": apply}})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let late = h.picklist(&h.b, "late", "before").await;

    let (_, all) = h.get(&picklist_audit(&h.b, 100), &h.b, admin).await;
    let (status, listed) = h
        .get(
            &api_path(&h.b, &format!("{PICKLISTS}?filter[name][in]=twin-one,twin-two")),
            &h.b,
            admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let twin_ids = ids(&listed);
    let twins: Vec<&Value> = all["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| {
            twin_ids
                .iter()
                .any(|id| entry["id"].as_str().unwrap().contains(id.as_str()))
        })
        .collect();
    assert_eq!(twins.len(), 2, "{all}");
    assert_eq!(
        twins[0]["attributes"]["changedAt"], twins[1]["attributes"]["changedAt"],
        "one transaction, one timestamp: {all}"
    );
    let full = ids(&all);

    let hold = RowHold::take(&h, &late).await;
    let writer = h.patch(&h.b, admin, PICKLISTS, &late, json!({"description": "after"}));
    let reader = async {
        RowHold::waited_on(&h).await;
        let (status, page1) = h.get(&picklist_audit(&h.b, 1), &h.b, admin).await;
        assert_eq!(status, StatusCode::OK, "{page1}");
        hold.release().await;
        page1
    };
    let ((status, body), page1) = tokio::join!(writer, reader);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&page1), full[..1], "page 1 is the newest committed entry");

    let updated = h.entries_of(&h.b, &late).await[0].clone();
    assert!(!full.contains(&updated));
    let rest = h
        .traverse(&h.b, admin, page1["links"]["next"].as_str().unwrap().to_owned())
        .await;
    assert!(
        !rest.contains(&updated),
        "above the position: not in this traversal: {rest:?}"
    );
    assert_eq!(rest, full[1..], "every older entry once, ties by id: {rest:?}");

    // Refresh starts a new traversal at the newest: the late update first.
    let refreshed = h
        .traverse(&h.b, admin, page1["links"]["first"].as_str().unwrap().to_owned())
        .await;
    assert_eq!(refreshed[0], updated, "{refreshed:?}");
    assert_eq!(refreshed[1..], full[..], "{refreshed:?}");

    // Authority is checked on every page: a revoked reader's next page is refused.
    let reader = h
        .user(&h.b, "reader@tenant-b.example.com", "System Administrator")
        .await;
    let (status, page1) = h.get(&picklist_audit(&h.b, 1), &h.b, reader).await;
    assert_eq!(status, StatusCode::OK, "{page1}");
    let standard = h.profile(&h.b, "Standard User").await;
    let (status, body) = h
        .patch(
            &h.b,
            admin,
            "users",
            &reader.to_string(),
            json!({"profileId": standard}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.get(page1["links"]["next"].as_str().unwrap(), &h.b, reader).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
}

/// The annex's large-item proof: a legal config item over 1 MiB is written, read, versioned,
/// diffed and audited through the real API under the default body limit, with nothing cut.
#[sqlx::test(migrations = false)]
async fn config_item_over_one_mib_round_trips(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let first = "a".repeat(1_536 * 1024);
    let second = "b".repeat(1_536 * 1024);
    let id = h.picklist(&h.b, "large", &first).await;
    let (status, body) = h
        .patch(&h.b, admin, PICKLISTS, &id, json!({"description": second}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = h.get(&api_path(&h.b, &format!("{PICKLISTS}/{id}")), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["description"], json!(second));
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{PICKLISTS}/{id}/_history/1")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["attributes"]["snapshot"]["description"], json!(first));
    let diff = api_path(&h.b, &format!("{PICKLISTS}/{id}/_diff?fromVersion=1&toVersion=current"));
    let (status, body) = h.get(&diff, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["data"]["attributes"]["changes"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "description", "from": first, "to": second})),
        "the diff of two large versions is whole"
    );
    let (status, body) = h
        .get(&audit_path(&h.b, &format!("?filter[recordId][eq]={id}")), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["attributes"]["changedFields"], json!(["description"]));
}

/// The large-item proof's lower bound: under a lower body limit a large write is the explicit
/// `413 PAYLOAD_TOO_LARGE`, and the item and its history are what they were.
#[sqlx::test(migrations = false)]
async fn a_lower_body_limit_refuses_a_large_item_and_loses_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[(crate::settings::MAX_BODY_BYTES, "1048576")]).await;
    let admin = h.b.admin;
    let id = h.picklist(&h.b, "kept", "small").await;
    let large = "c".repeat(1_536 * 1024);
    let (status, body) = h.post(&h.b, admin, PICKLISTS, picklist("large", &large)).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE"),
        "{body}"
    );
    let (status, body) = h
        .patch(&h.b, admin, PICKLISTS, &id, json!({"description": large}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE"),
        "{body}"
    );
    let (status, body) = h.get(&api_path(&h.b, &format!("{PICKLISTS}/{id}")), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["description"], "small");
    assert_eq!(
        h.entries_of(&h.b, &id).await.len(),
        1,
        "the refused write left no version"
    );
}
