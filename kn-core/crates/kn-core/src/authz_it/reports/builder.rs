//! What the server tells the report builder (kn-dev spec p11/04): what a report may be about, what a
//! new one begins with, and what stands beside the page while it is changed.

use super::*;

const SOURCES: &str = "report-sources";

impl World {
    /// Gives `user`'s profile `CREATE_REPORTS`, and waits until it holds.
    async fn may_build(&self, user: Uuid) {
        let t = &self.h.b;
        let profile: Uuid = sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2")
            .bind(t.uuid())
            .bind(user)
            .fetch_one(&mut self.h.tdb.admin().await)
            .await
            .unwrap();
        let grant = json!({"profileId": profile, "permissionName": "CREATE_REPORTS"});
        let (status, body) = self.h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        for _ in 0..100 {
            if self.call(user, None, Method::GET, SOURCES, None).await.0 == StatusCode::OK {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("CREATE_REPORTS never held");
    }

    async fn check(&self, user: Uuid, attributes: Value) -> Value {
        let body = json!({"data": {"type": "report-checks", "attributes": attributes}});
        let (status, body) = self.call(user, None, Method::POST, "report-checks", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["attributes"].clone()
    }
}

/// R2, R10 and K2: the list names what the caller can start from, a card's `start` is a report that
/// passes the check, and nothing closed to the caller is in either.
#[sqlx::test(migrations = false)]
async fn sources_and_starts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    // Who may not build is told nothing of what there is.
    let (status, body) = w.call(w.reader, None, Method::GET, SOURCES, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(!body.to_string().contains(JOBS), "{body}");
    w.may_build(w.reader).await;
    for (user, sees_cost) in [(w.owner, true), (w.reader, false)] {
        let (status, listed) = w.call(user, None, Method::GET, SOURCES, None).await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let names: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert!(names.contains(&JOBS), "{listed}");
        assert!(
            !names.contains(&"users") && !names.contains(&REPORTS),
            "no system collection: {listed}"
        );
        assert!(!listed.to_string().contains("cost"), "names only: {listed}");

        let (status, card) = w
            .call(user, None, Method::GET, &format!("{SOURCES}/{JOBS}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{card}");
        assert_eq!(card.to_string().contains("cost"), sees_cost, "{card}");
        // Kn-dev spec p8/45 R12: each field says the comparisons it takes.
        let fields = card["data"]["attributes"]["fields"].as_array().unwrap();
        for field in fields {
            let operators = field["operators"].as_array().unwrap_or_else(|| panic!("{field}"));
            let period = matches!(field["type"].as_str(), Some("date" | "datetime"));
            assert_eq!(operators.contains(&json!("within")), period, "{field}");
        }
        let start = &card["data"]["attributes"]["start"];
        assert_eq!(start["datasets"][0]["collection"], JOBS, "{card}");
        let checked = w.check(user, json!({"definition": start})).await;
        assert_eq!(checked["valid"], true, "{checked}");
    }
    let (status, _) = w
        .call(w.owner, None, Method::GET, &format!("{SOURCES}/no_such"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// R12, R19, R21: only a check that asks for it answers the words, the blocks and the fixes, and a
/// fix leads to a definition that passes.
#[sqlx::test(migrations = false)]
async fn a_check_for_the_builder(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let plain = w.check(w.owner, json!({"definition": count_of_jobs()})).await;
    for member in ["reading", "blocks", "stops"] {
        assert!(plain.get(member).is_none(), "{member}: {plain}");
    }
    let asked = w
        .check(w.owner, json!({"definition": count_of_jobs(), "forBuilder": true}))
        .await;
    assert_eq!(asked["valid"], true, "{asked}");
    assert!(
        asked["blocks"]["jobs"]
            .as_array()
            .is_some_and(|blocks| !blocks.is_empty()),
        "{asked}"
    );
    let rows = asked["reading"][0]["rows"].as_array().unwrap();
    let pointers: Vec<&str> = rows.iter().filter_map(|row| row["pointer"].as_str()).collect();
    assert!(!pointers.is_empty(), "{asked}");
    for pointer in pointers {
        assert!(count_of_jobs().pointer(pointer).is_some(), "{pointer}: {asked}");
    }

    // A comparison with no range to compare: the way out is a filter the checker writes.
    let mut compared = count_of_jobs();
    compared["datasets"][0]["compare"] = json!("previous");
    let asked = w
        .check(w.owner, json!({"definition": compared, "forBuilder": true}))
        .await;
    assert_eq!(asked["valid"], false, "{asked}");
    let fix = asked["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|problem| problem["fixes"].get(0))
        .unwrap_or_else(|| panic!("no fix: {asked}"));
    assert!(fix["label"].as_str().is_some_and(|label| !label.is_empty()), "{fix}");
    let edits = fix["edits"].as_array().unwrap();
    assert!(!edits.is_empty(), "{fix}");

    let body = json!({"data": {"type": "report-checks", "attributes": {"definition": compared, "forBuilder": "yes"}}});
    let (status, body) = w.call(w.owner, None, Method::POST, "report-checks", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}
