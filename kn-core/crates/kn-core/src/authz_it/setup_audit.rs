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

    let filtered = format!("?filter[configType][eq]=profiles&filter[recordUUID][eq]={id}");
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
    let tampered = next.replace("filter%5BrecordUUID%5D%5Beq%5D=", "filter%5BactorUUID%5D%5Beq%5D=");
    let (status, body) = h.get(&tampered, &h.b, admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );
    for bad in [
        "?filter[configType][eq]=nope",
        "?filter[name][eq]=x",
        "?filter[recordUUID][eq]=12",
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
    let filtered = format!("?filter[configType][eq]=profiles&filter[recordUUID][eq]={id}");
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
    let tampered = prev.replace("filter%5BrecordUUID%5D%5Beq%5D=", "filter%5BactorUUID%5D%5Beq%5D=");
    let (status, body) = h.get(&tampered, &h.b, admin).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );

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
