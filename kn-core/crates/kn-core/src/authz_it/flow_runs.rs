//! Retrying a flow run (kn-dev spec p3/03 C13) through core-authz's `run_as::RetryCovered`: the
//! retry acts as the original run's actor, so a caller who is not that actor needs a profile that
//! gives every grant the actor's profile gives (spec p3/06 C17).

use super::*;

/// A profile that runs flows and reads users (the retry check reads the users' profiles, spec
/// p2/24 §1); with `setup`, also `VIEW_SETUP`, which the other lacks.
async fn runner_profile(h: &Harness, name: &str, setup: bool) {
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    let mut permissions = vec!["API_ACCESS", "MANAGE_WORKFLOWS"];
    if setup {
        permissions.push("VIEW_SETUP");
    }
    for permission in permissions {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let users = h.collection_id(&h.a, "users").await;
    let object = json!({"profileId": profile, "collectionId": users, "canRead": true});
    let (status, body) = h.post(&h.a, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

impl Harness {
    async fn runs_call(&self, method: Method, rest: &str, user: Uuid, body: Option<Value>) -> (StatusCode, Value) {
        let path = format!("/{}/api/{rest}", self.a.slug);
        self.call(method, &path, &self.a, Some(user), body).await
    }

    /// Launches `flow` as `user`: the run's id once it failed.
    async fn failed_run(&self, flow: &str, user: Uuid) -> String {
        let launch = json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
        let (status, body) = self.runs_call(Method::POST, "flow-runs", user, Some(launch)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = body["data"]["id"].as_str().unwrap().to_owned();
        for _ in 0..100 {
            let (_, body) = self
                .runs_call(Method::GET, &format!("flow-runs/{id}"), self.a.admin, None)
                .await;
            if body["data"]["attributes"]["status"] == "FAILED" {
                return id;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("the run {id} did not fail");
    }

    async fn retry(&self, run: &str, user: Uuid) -> (StatusCode, Value) {
        let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
            "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
        self.runs_call(Method::POST, "flow-runs", user, Some(retry)).await
    }
}

/// C13: a run whose actor is another user is retried only by a caller whose profile covers the
/// actor's; the actor, a user of the same profile and a superset pass, and the retry keeps the
/// original actor.
#[sqlx::test(migrations = false)]
async fn another_actors_run_needs_a_superset_of_their_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    runner_profile(&h, "Flow Author", true).await;
    runner_profile(&h, "Flow Runner", false).await;
    let author = h.user(&h.a, "author@tenant-a.example.com", "Flow Author").await;
    let peer = h.user(&h.a, "peer@tenant-a.example.com", "Flow Author").await;
    let runner = h.user(&h.a, "runner@tenant-a.example.com", "Flow Runner").await;
    let flow = json!({"data": {"type": "flows", "attributes": {"name": "breaks", "displayName": "Breaks",
        "trigger": {"type": "manual", "config": {}}, "active": true,
        "definition": {"startAt": "Boom", "states": {"Boom": {"type": "fail", "error": "Test.Boom"}}}}}});
    let (status, body) = h.runs_call(Method::POST, "flows", h.a.admin, Some(flow)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = body["data"]["id"].as_str().unwrap().to_owned();

    let theirs = h.failed_run(&flow, author).await;
    let (status, body) = h.retry(&theirs, runner).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "RUN_AS_NOT_PERMITTED", "{body}");
    for caller in [author, peer, h.a.admin] {
        let (status, body) = h.retry(&theirs, caller).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(
            body["data"]["relationships"]["actor"]["data"]["id"],
            json!(author.to_string()),
            "the retry acts as the original actor: {body}"
        );
        assert_eq!(body["data"]["attributes"]["actorSource"], "ORIGINAL", "{body}");
    }
    // Flow Author gives VIEW_SETUP, which Flow Runner lacks: the other way round passes.
    let runners = h.failed_run(&flow, runner).await;
    let (status, body) = h.retry(&runners, author).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
