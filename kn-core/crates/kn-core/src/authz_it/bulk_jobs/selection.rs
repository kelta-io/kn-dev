//! Selection jobs (kn-dev spec p8/26 R12–R19) on the running core: a member who holds
//! `RUN_BULK_ACTIONS` runs one `ui-record-actions` row of scope `selection` over a list's
//! records, as the job's owner, row by row. The black-box cases are kn-dev
//! `acceptance/automation/tests/bulk-jobs.spec.ts` (P8.26).

use super::super::flow_launch::{QUOTES, REP, VIEWER, World, launched_by};
use super::*;

const CAP: &str = "flows.launch.max-active-per-user";

/// The id of `b`'s profile `name`.
async fn profile(h: &Harness, name: &str) -> String {
    let (status, body) = h
        .get(
            &api_path(&h.b, &format!("profiles?filter[name]={}", name.replace(' ', "%20"))),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"][0]["id"].as_str().unwrap().to_owned()
}

/// Grants `RUN_BULK_ACTIONS` to the profile `name`.
async fn may_run_bulk_actions(h: &Harness, name: &str) {
    let grant = json!({"profileId": profile(h, name).await, "permissionName": "RUN_BULK_ACTIONS"});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A selection action on `quotes` named `name`: a flow launch of `flow`.
async fn flow_action(h: &Harness, name: &str, flow: &str) {
    let attributes = json!({"name": name, "label": name, "kind": "flow", "scope": "selection",
        "collection": QUOTES, "config": {"flow": flow}});
    let (status, body) = h.post(&h.b, h.b.admin, "ui-record-actions", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn selection(action: &str, ids: &[&str]) -> Value {
    json!({"data": {"type": JOBS, "attributes": {"action": action, "source": {"ids": ids}}}})
}

/// `user`'s create of `body`, until the grant has reached their bundle.
async fn create_as(h: &Harness, user: Uuid, body: Value) -> String {
    for _ in 0..100 {
        let (status, answer) = create(h, user, body.clone()).await;
        if status == StatusCode::CREATED {
            return resource_id(&answer);
        }
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{user} never could create {body}");
}

/// The job `id` once final, as `user` reads it.
async fn finished_as(h: &Harness, user: Uuid, id: &str) -> Value {
    for _ in 0..600 {
        let (status, body) = row(h, user, id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if matches!(
            attributes(&body)["status"].as_str(),
            Some("COMPLETED" | "FAILED" | "CANCELLED")
        ) {
            return attributes(&body).clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("bulk job {id} never ended");
}

async fn more_quotes(h: &Harness, count: usize) -> Vec<String> {
    let mut ids = Vec::new();
    for n in 0..count {
        let (status, body) = h
            .post(&h.b, h.b.admin, QUOTES, json!({"title": format!("extra-{n}")}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(resource_id(&body));
    }
    ids
}

async fn runs(h: &Harness, flow: &str) -> Vec<(Option<Uuid>, Option<Uuid>, Option<Uuid>)> {
    let mut db = h.tdb.admin().await;
    sqlx::query_as("SELECT actor_id, created_by, bulk_job_id FROM flow_run WHERE tenant_id = $1 AND flow_name = $2")
        .bind(h.b.uuid())
        .bind(flow)
        .fetch_all(&mut db)
        .await
        .unwrap()
}

/// R19: a `flow` selection job launches the flow about each record as the job's owner, one
/// `launched` result with the run's id per row; the runs carry the job's mark.
#[sqlx::test(migrations = false)]
async fn selection_flow_launches_each_row_as_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let h = &w.h;
    flow_action(h, "tenant.send-all", "send-quote").await;
    may_run_bulk_actions(h, REP).await;
    let mut ids = more_quotes(h, 2).await;
    ids.push(w.quote.clone());
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();

    let id = create_as(h, w.rep, selection("tenant.send-all", &refs)).await;
    let job = finished_as(h, w.rep, &id).await;
    let (_, shown) = h
        .get(&api_path(&h.b, &format!("{JOBS}/{id}/results")), &h.b, w.rep)
        .await;
    assert_eq!(job["status"], json!("COMPLETED"), "{job}");
    assert_eq!(
        (
            &job["format"],
            &job["operation"],
            &job["rowsSucceeded"],
            &job["rowsFailed"]
        ),
        (&json!("selection"), &json!("flow"), &json!(3), &json!(0)),
        "{job} {}",
        shown["data"][0]["attributes"]
    );
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{JOBS}/{id}/results")), &h.b, w.rep)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = body["data"].as_array().unwrap();
    assert_eq!(data.len(), 3, "{body}");
    for result in data {
        let attributes = &result["attributes"];
        assert_eq!(attributes["action"], json!("launched"), "{body}");
        assert!(attributes["runId"].is_string(), "{body}");
        assert!(attributes["recordId"].is_string(), "{body}");
    }
    let launched = runs(h, "send-quote").await;
    assert_eq!(launched.len(), 3, "{launched:?}");
    for (actor, created_by, bulk) in launched {
        assert_eq!(created_by, Some(w.rep), "the job's owner launched it");
        assert_eq!(actor, Some(w.rep), "and the run acts as them");
        assert_eq!(
            bulk.map(|b| b.to_string()),
            Some(id.clone()),
            "the run carries the job's mark"
        );
    }
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{JOBS}/{id}/results")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R19: runs a bulk job launches do not count toward `flows.launch.max-active-per-user`: with a
/// cap of one, three bulk launches all start, and the member's own launch still passes.
#[sqlx::test(migrations = false)]
async fn bulk_runs_do_not_count_toward_the_member_cap(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::on(Harness::with_settings(pool, connect, &[(CAP, "1")]).await).await;
    let h = &w.h;
    let waits = json!({"startAt": "Wait", "states": {
        "Wait": {"type": "wait", "seconds": 30, "next": "Done"}, "Done": {"type": "succeed"}}});
    let slow = w.flow("slow", launched_by(&[REP], None), waits).await;
    flow_action(h, "tenant.slow-all", "slow").await;
    may_run_bulk_actions(h, REP).await;
    let mut ids = more_quotes(h, 2).await;
    ids.push(w.quote.clone());
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();

    let id = create_as(h, w.rep, selection("tenant.slow-all", &refs)).await;
    let job = finished_as(h, w.rep, &id).await;
    assert_eq!(
        (&job["rowsSucceeded"], &job["rowsFailed"]),
        (&json!(3), &json!(0)),
        "the cap does not bind a bulk launch: {job}"
    );
    assert_eq!(runs(h, "slow").await.len(), 3);
    let (status, body) = w.launch(w.rep, &slow).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "three active bulk runs are not the member's: {body}"
    );
    let (status, body) = w.launch(w.rep, &slow).await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "the member's own run counts: {body}"
    );
}

/// R19: the launch checks run per row as the owner: a viewer who may run the action but not edit
/// the quote gets `FORBIDDEN` on that row, a missing record is `NOT_FOUND`, the job completes and
/// no run exists.
#[sqlx::test(migrations = false)]
async fn record_access_refusal_is_per_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let h = &w.h;
    flow_action(h, "tenant.send-all", "send-quote").await;
    may_run_bulk_actions(h, VIEWER).await;
    let gone = more_quotes(h, 1).await.remove(0);
    let (status, body) = h
        .call(
            Method::DELETE,
            &api_path(&h.b, &format!("{QUOTES}/{gone}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let wire = gone;

    let id = create_as(h, w.viewer, selection("tenant.send-all", &[&w.quote, &wire])).await;
    let job = finished_as(h, w.viewer, &id).await;
    assert_eq!(job["status"], json!("COMPLETED"), "{job}");
    assert_eq!(
        (&job["rowsSucceeded"], &job["rowsFailed"]),
        (&json!(0), &json!(2)),
        "{job}"
    );
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{JOBS}/{id}/results")), &h.b, w.viewer)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let codes: Vec<&Value> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["attributes"]["errors"][0]["code"])
        .collect();
    assert_eq!(codes[0], &json!("FORBIDDEN"), "{body}");
    assert_eq!(codes[1], &json!("NOT_FOUND"), "{body}");
    assert!(runs(h, "send-quote").await.is_empty(), "no run was made");
}
