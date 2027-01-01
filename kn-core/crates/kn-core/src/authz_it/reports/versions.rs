//! The versions of a report: what makes one, who reads one, and when they go (kn-dev spec p11/04
//! R6 to R8).

use super::*;

const VERSIONS: &str = "report-versions";

/// A definition that names a customer: what an owner takes out before others see the report.
fn private() -> Value {
    let mut definition = count_of_jobs();
    definition["datasets"][0]["title"] = json!("Only for me");
    definition
}

impl World {
    async fn change(&self, user: Uuid, id: &str, attributes: Value) {
        let body = json!({"data": {"type": REPORTS, "id": id, "attributes": attributes}});
        let (status, body) = self
            .call(user, None, Method::PATCH, &format!("{REPORTS}/{id}"), Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// The versions of `report` as `user` lists them.
    async fn past(&self, user: Uuid, at: Option<Binding>, report: &str) -> (StatusCode, Value) {
        let path = format!("{VERSIONS}?filter[report]={report}");
        self.call(user, at, Method::GET, &path, None).await
    }

    /// The numbers of `report`'s versions as its owner lists them.
    async fn numbers(&self, user: Uuid, report: &str) -> Vec<i64> {
        let (status, body) = self.past(user, None, report).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = body["data"].as_array().unwrap().iter();
        rows.map(|row| row["attributes"]["number"].as_i64().unwrap()).collect()
    }
}

/// R6: a save that changes what a report says keeps a version; one that does not, does not.
#[sqlx::test(migrations = false)]
async fn versions_are_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.create(w.owner, None, "mine").await;
    assert_eq!(w.numbers(w.owner, &id).await, [1]);
    w.change(w.owner, &id, json!({"displayName": "Mine"})).await;
    w.change(w.owner, &id, json!({"description": "What I looked at"})).await;
    w.change(w.owner, &id, json!({"definition": private()})).await;
    assert_eq!(w.numbers(w.owner, &id).await, [4, 3, 2, 1]);
    w.change(w.owner, &id, json!({"displayName": "Mine"})).await;
    w.change(w.owner, &id, json!({"name": "renamed"})).await;
    assert_eq!(w.numbers(w.owner, &id).await, [4, 3, 2, 1], "it says the same");

    let (_, listed) = w.past(w.owner, None, &id).await;
    let (last, first) = (&listed["data"][0], &listed["data"][3]);
    assert!(!listed.to_string().contains("schemaVersion"), "{listed}");
    assert_eq!(
        (&last["attributes"]["present"], &first["attributes"]["present"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(first["attributes"]["title"], "mine");
    assert!(first["attributes"]["savedByName"].is_string(), "{first}");
    assert_eq!(
        listed["meta"]["page"]["totalElements"]
            .as_u64()
            .or(listed["meta"]["page"]["total"].as_u64()),
        Some(4),
        "{listed}"
    );
    let one = format!("{VERSIONS}/{}", first["id"].as_str().unwrap());
    let (status, body) = w.call(w.owner, None, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["definition"], count_of_jobs());
    assert_eq!(body["data"]["relationships"]["report"]["data"]["id"], id);

    // A lower limit applies at the next save.
    let limit = json!({"data": {"type": "setting-values", "attributes": {
        "key": "reports.versions.max-per-report", "scope": "tenant", "value": 2}}});
    let path = format!("/{}/api/admin/setting-values", t.slug);
    let (status, body) = w.h.call(Method::POST, &path, t, Some(t.admin), Some(limit)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(w.numbers(w.owner, &id).await.len(), 4);
    // The setting takes a moment to arrive.
    let mut kept = Vec::new();
    for round in 0..100 {
        w.change(w.owner, &id, json!({"displayName": format!("Mine {round}")}))
            .await;
        kept = w.numbers(w.owner, &id).await;
        if kept.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert_eq!(kept[0], kept[1] + 1);

    let path = format!("{REPORTS}/{id}");
    let (status, body) = w.call(w.owner, None, Method::DELETE, &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        w.h.count("SELECT count(*) FROM report_version WHERE tenant_id = $1", t)
            .await,
        0
    );
}

/// R7: an earlier definition can name what its owner took out, so nobody a report is shared with
/// reads one, whatever they may do with the report.
#[sqlx::test(migrations = false)]
async fn versions_are_the_owners(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.create(w.owner, None, "mine").await;
    w.change(w.owner, &id, json!({"definition": private()})).await;
    w.change(w.owner, &id, json!({"definition": count_of_jobs()})).await;
    for (user, access) in [(w.editor, "edit"), (w.reader, "open")] {
        let more = json!({"access": access});
        let (status, body) = w.share(w.owner, &id, ("user", "users", user), more).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (_, own) = w.past(w.owner, None, &id).await;
    let old = format!("{VERSIONS}/{}", own["data"][1]["id"].as_str().unwrap());
    let nobody = Uuid::now_v7();
    // An editor, a reader, a stranger of type PORTAL, and the administrator, who manages reports.
    for user in [w.editor, w.reader, w.portal, t.admin] {
        let (status, body) = w.past(user, None, &id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let (status, theirs) = w.call(user, None, Method::GET, &old, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{theirs}");
        assert!(!theirs.to_string().contains("Only for me"));
        let (_, none) = w
            .call(user, None, Method::GET, &format!("{VERSIONS}/{nobody}"), None)
            .await;
        assert_eq!(
            theirs["errors"][0]["detail"], none["errors"][0]["detail"],
            "it cannot be told apart"
        );
    }
    let (status, body) = w.past(w.owner, Some(w.north[&w.owner]), &id).await;
    assert_eq!(status, StatusCode::OK, "an owner reads their own at any node: {body}");
    // The list says whose versions, and takes nothing else.
    for (query, parameter) in [("", "filter[report]"), ("?sort=number", "sort")] {
        let (status, body) = w
            .call(w.owner, None, Method::GET, &format!("{VERSIONS}{query}"), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"][0]["source"]["parameter"], parameter, "{body}");
    }

    // A workspace report's are read by who writes the workspace's reports, at the root.
    let ours = w.workspace("ours").await;
    let (status, body) = w.past(t.admin, None, &ours).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for user in [w.owner, w.reader] {
        let (status, body) = w.past(user, None, &ours).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }
}

/// R7: no generic route, history, export or search holds a version.
#[sqlx::test(migrations = false)]
async fn versions_have_no_side_door(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let id = w.create(w.owner, None, "mine").await;
    w.change(w.owner, &id, json!({"definition": private()})).await;
    w.change(w.owner, &id, json!({"definition": count_of_jobs()})).await;
    for path in [
        format!("{REPORTS}/{id}?include=versions"),
        format!("{REPORTS}/{id}/_history"),
        format!("{VERSIONS}/_aggregate"),
        format!("{VERSIONS}/_export"),
        "collection-definitions/report-versions".to_owned(),
        "_search?q=Only".to_owned(),
    ] {
        let (_, body) = w.call(w.owner, None, Method::GET, &path, None).await;
        assert!(!body.to_string().contains("Only for me"), "{path}: {body}");
    }
    for (method, path) in [
        (Method::POST, VERSIONS.to_owned()),
        (Method::DELETE, format!("{VERSIONS}/{}", Uuid::now_v7())),
    ] {
        let (status, body) = w
            .call(w.owner, None, method, &path, Some(json!({"data": {"type": VERSIONS}})))
            .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{path}: {body}");
    }
}

/// R8: only the present version changes hands, outlives its owner and an erasure.
#[sqlx::test(migrations = false)]
async fn only_the_present_one_goes_on(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.create(w.owner, None, "mine").await;
    w.change(w.owner, &id, json!({"definition": private()})).await;
    w.change(w.owner, &id, json!({"definition": count_of_jobs()})).await;
    let give = |dry: bool| {
        json!({"data": {"type": "report-transfers", "attributes": {"to": "user", "dryRun": dry}, "relationships": {
            "report": {"data": {"type": REPORTS, "id": id}},
            "user": {"data": {"type": "users", "id": w.editor}},
        }}})
    };
    for (dry, left) in [(true, 3), (false, 1)] {
        let (status, body) = w
            .call(t.admin, None, Method::POST, "report-transfers", Some(give(dry)))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["data"]["attributes"]["removedVersions"], 2, "{body}");
        let kept = "SELECT count(*) FROM report_version WHERE tenant_id = $1";
        assert_eq!(w.h.count(kept, t).await, left);
    }
    assert_eq!(w.numbers(w.editor, &id).await, [3]);
    let (status, _) = w.past(w.owner, None, &id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Someone who leaves: what they shared stays, as it is now.
    w.change(w.editor, &id, json!({"definition": private()})).await;
    w.change(w.editor, &id, json!({"definition": count_of_jobs()})).await;
    let (status, body) = w.share(w.editor, &id, ("user", "users", w.reader), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.h.write_user(t, &PLATFORM, Some(w.editor), json!({"status": "ANONYMIZED"}))
        .await
        .unwrap();
    let old = "SELECT count(*) FROM report_version WHERE tenant_id = $1 AND definition::text LIKE '%Only for me%'";
    let all = "SELECT count(*) FROM report_version WHERE tenant_id = $1";
    assert_eq!((w.h.count(all, t).await, w.h.count(old, t).await), (1, 0));

    // An erasure: every report of the workspace keeps what it says now.
    let other = w.create(w.owner, None, "other").await;
    w.change(w.owner, &other, json!({"definition": private()})).await;
    w.change(w.owner, &other, json!({"definition": count_of_jobs()})).await;
    let scope = w.h.scope(t).await;
    let mut tx =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    crate::reports::runs::forget_results(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((w.h.count(all, t).await, w.h.count(old, t).await), (2, 0));
}
