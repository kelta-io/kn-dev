//! Bulk record jobs (kn-dev spec p6/09) on the core process as `serve` wires it: the create
//! route, the `core.records.bulk` batches the process's own job workers run as the job's owner,
//! the results in both representations, cancel, the active limit and the per-reader view. The
//! black-box cases are kn-dev `acceptance/automation/tests/bulk-jobs.spec.ts`.

use base64::Engine as _;

use super::*;

mod benchmark;
mod selection;

const JOBS: &str = "bulk-jobs";

/// `contacts` of `b`: `name`, the unique `email`, `age` and the encrypted `note`.
async fn contacts(h: &Harness) {
    let fields = json!([
        {"name": "name", "type": "STRING"},
        {"name": "email", "type": "STRING", "unique": true},
        {"name": "age", "type": "INTEGER"},
        {"name": "note", "type": "STRING", "encrypted": true},
    ]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some({
                let mut body = definition("contacts", fields);
                body["data"]["attributes"]["displayField"] = json!("name");
                body
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A create body of `operation` on `contacts` with `csv` as the file.
fn job(operation: &str, csv: &str, extra: Value) -> Value {
    let content = base64::engine::general_purpose::STANDARD.encode(csv.as_bytes());
    let mut attributes = json!({
        "operation": operation, "collection": "contacts",
        "file": {"name": "people.csv", "mediaType": "text/csv", "content": content},
    });
    if let (Some(attributes), Some(extra)) = (attributes.as_object_mut(), extra.as_object()) {
        attributes.extend(extra.clone());
    }
    json!({"data": {"type": JOBS, "attributes": attributes}})
}

async fn create(h: &Harness, user: Uuid, body: Value) -> (StatusCode, Value) {
    h.call(Method::POST, &api_path(&h.b, JOBS), &h.b, Some(user), Some(body))
        .await
}

/// Creates the job as `b`'s admin; its id.
async fn created(h: &Harness, body: Value) -> String {
    let (status, body) = create(h, h.b.admin, body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["status"], json!("QUEUED"), "{body}");
    resource_id(&body)
}

async fn row(h: &Harness, user: Uuid, id: &str) -> (StatusCode, Value) {
    h.get(&api_path(&h.b, &format!("{JOBS}/{id}")), &h.b, user).await
}

/// The job once final, within 180 s: a loaded CI runner has taken over 60 s for 2 000 rows.
async fn finished(h: &Harness, id: &str) -> Value {
    for _ in 0..1_800 {
        let (status, body) = row(h, h.b.admin, id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if matches!(
            attributes(&body)["status"].as_str(),
            Some("COMPLETED" | "FAILED" | "CANCELLED")
        ) {
            return attributes(&body).clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("bulk job {id} never ended: {:?}", row(h, h.b.admin, id).await);
}

/// Waits until the job has processed a row.
async fn started(h: &Harness, id: &str) {
    for _ in 0..1_800 {
        let (status, body) = row(h, h.b.admin, id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if attributes(&body)["rowsProcessed"].as_i64().unwrap() > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("bulk job {id} never started: {:?}", row(h, h.b.admin, id).await);
}

/// The job's results as JSON:API, ordered by row.
async fn results(h: &Harness, user: Uuid, id: &str) -> (StatusCode, Value) {
    h.get(&api_path(&h.b, &format!("{JOBS}/{id}/results")), &h.b, user)
        .await
}

/// The names of `b`'s contacts, as its admin reads them.
async fn contacts_named(h: &Harness) -> Vec<String> {
    let (status, body) = h.get(&api_path(&h.b, "contacts?page[size]=200"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut names: Vec<String> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["attributes"]["name"].as_str().map(str::to_owned))
        .collect();
    names.sort();
    names
}

async fn stored_rows(h: &Harness, id: &str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM bulk_job_row WHERE job_id = $1::uuid")
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C5, C9, C12, C23: an insert applies every row as the owner, one result each; a failed row is
/// recorded with its code and column, and the job's rows are gone once it is final. The CSV
/// answer quotes every cell.
#[sqlx::test(migrations = false)]
async fn an_insert_runs_every_row_and_records_each_result(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let id = created(
        &h,
        job(
            "insert",
            "name,email,age\nAda,ada@x.test,36\nBob,bob@x.test,old\n",
            json!({}),
        ),
    )
    .await;
    let job = finished(&h, &id).await;
    assert_eq!(job["status"], json!("COMPLETED"), "{job}");
    assert_eq!(
        (&job["rowsTotal"], &job["rowsSucceeded"], &job["rowsFailed"]),
        (&json!(2), &json!(1), &json!(1)),
        "{job}"
    );
    assert_eq!(job["fileName"], json!("people.csv"), "the owner sees the file name");
    assert_eq!(contacts_named(&h).await, ["Ada"]);
    assert_eq!(stored_rows(&h, &id).await, 0, "C9: the rows go with the final write");

    let (status, body) = results(&h, h.b.admin, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = body["data"].as_array().unwrap();
    assert_eq!(data.len(), 2, "{body}");
    assert_eq!(data[0]["attributes"]["outcome"], json!("SUCCEEDED"));
    assert_eq!(data[0]["attributes"]["action"], json!("created"));
    assert!(data[0]["attributes"]["recordId"].is_string(), "{body}");
    assert_eq!(data[1]["attributes"]["outcome"], json!("FAILED"));
    assert_eq!(data[1]["attributes"]["errors"][0]["pointer"], json!("/age"), "{body}");

    let path = api_path(&h.b, &format!("{JOBS}/{id}/results"));
    let path = crate::testing::wire_path(h.registry.prefixes(), &path);
    let assertion = h.running.assertion(h.b.uuid(), Some(h.b.admin), "GET", &path);
    let response = h
        .http
        .get(h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion)
        .header("accept", "text/csv")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/csv"),
        "{:?}",
        response.headers()
    );
    let csv = response.text().await.unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], "row,outcome,action,recordId,errorCodes,errorColumns");
    assert!(lines[1].starts_with("\"1\",\"SUCCEEDED\",\"created\","), "{csv}");
    assert!(lines[2].starts_with("\"2\",\"FAILED\",\"\",\"\","), "{csv}");
}

/// C7, C23: an update by the match field writes the matched record; a missing match is
/// `NOT_FOUND`, an empty one `MATCH_EMPTY`; a delete removes the match.
#[sqlx::test(migrations = false)]
async fn update_and_delete_find_their_record_by_the_match_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let id = created(
        &h,
        job("insert", "name,email\nAda,ada@x.test\nBob,bob@x.test\n", json!({})),
    )
    .await;
    assert_eq!(finished(&h, &id).await["rowsSucceeded"], json!(2));

    let body = job(
        "update",
        "email,name\nada@x.test,Ada L\nnone@x.test,Nobody\n,Empty\n",
        json!({"matchField": "email"}),
    );
    let id = created(&h, body).await;
    let job_row = finished(&h, &id).await;
    assert_eq!(
        (&job_row["rowsSucceeded"], &job_row["rowsFailed"]),
        (&json!(1), &json!(2)),
        "{job_row}"
    );
    let (_, body) = results(&h, h.b.admin, &id).await;
    let codes: Vec<&Value> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["attributes"]["errors"])
        .collect();
    assert_eq!(codes[0], &json!([]));
    assert_eq!(codes[1][0]["code"], json!("NOT_FOUND"), "{body}");
    assert_eq!(codes[2][0]["code"], json!("MATCH_EMPTY"), "{body}");
    assert_eq!(contacts_named(&h).await, ["Ada L", "Bob"]);

    let id = created(&h, job("delete", "email\nbob@x.test\n", json!({"matchField": "email"}))).await;
    assert_eq!(finished(&h, &id).await["rowsSucceeded"], json!(1));
    assert_eq!(contacts_named(&h).await, ["Ada L"]);
}

/// C21: a dry run checks every row and writes no record.
#[sqlx::test(migrations = false)]
async fn a_dry_run_writes_no_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let id = created(
        &h,
        job("insert", "name,email\nAda,ada@x.test\n", json!({"dryRun": true})),
    )
    .await;
    let job = finished(&h, &id).await;
    assert_eq!(
        (&job["status"], &job["rowsSucceeded"]),
        (&json!("COMPLETED"), &json!(1)),
        "{job}"
    );
    assert!(contacts_named(&h).await.is_empty());
    let (_, body) = results(&h, h.b.admin, &id).await;
    assert_eq!(body["data"][0]["attributes"]["action"], json!("created"), "{body}");
}

/// C8, C23: an unknown column, a protected one and an `id` column on an insert are refused at
/// create, before any row is stored.
#[sqlx::test(migrations = false)]
async fn columns_are_checked_against_what_the_caller_may_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    for (csv, code) in [
        ("name,colour\nAda,red\n", "bulkColumnUnknown"),
        ("name,note\nAda,secret\n", "bulkColumnProtected"),
        ("name,createdAt\nAda,2020-01-01T00:00:00Z\n", "bulkColumnNotWritable"),
    ] {
        let (status, body) = create(&h, h.b.admin, job("insert", csv, json!({}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{csv}: {body}");
        assert_eq!(body["errors"][0]["code"], json!(code), "{csv}: {body}");
    }
    let mut admin = h.tdb.admin().await;
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM bulk_job WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
}

/// C5: content that is not base64 and a collection that is not a user collection are refused.
#[sqlx::test(migrations = false)]
async fn the_create_shape_is_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let mut body = job("insert", "name\nAda\n", json!({}));
    body["data"]["attributes"]["file"]["content"] = json!("not base64!");
    let (status, answer) = create(&h, h.b.admin, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["errors"][0]["source"]["pointer"],
        json!("/data/attributes/file/content")
    );
    let mut body = job("insert", "name\nAda\n", json!({}));
    body["data"]["attributes"]["collection"] = json!("users");
    let (status, answer) = create(&h, h.b.admin, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["errors"][0]["code"],
        json!("bulkCollectionNotAllowed"),
        "{answer}"
    );
}

/// C4, C12: a user without `BULK_RECORD_JOBS` cannot create a job, and another user cannot
/// read the owner's job or its results.
#[sqlx::test(migrations = false)]
async fn results_are_403_without_the_permission_and_404_outside_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let id = created(&h, job("insert", "name\nAda\n", json!({}))).await;
    finished(&h, &id).await;
    let user = h.user(&h.b, "plain@tenant-b.example.com", "Standard User").await;
    let (status, body) = create(&h, user, job("insert", "name\nBob\n", json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = results(&h, user, &id).await;
    assert!(
        matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "{status}: {body}"
    );
}

/// C14: a cancel ends an active job, deletes its rows and is final; a second cancel is `409`;
/// an update of anything else is refused; a final job may be deleted, an active one not.
#[sqlx::test(migrations = false)]
async fn cancel_ends_the_job_and_a_final_job_may_be_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("bulk.batch-size", "1"), ("bulk.rows-per-second", "1")],
    )
    .await;
    contacts(&h).await;
    let csv: String = std::iter::once("name\n".to_owned())
        .chain((0..30).map(|n| format!("P{n}\n")))
        .collect();
    let id = created(&h, job("insert", &csv, json!({}))).await;
    let (status, body) = h.delete(&h.b, h.b.admin, JOBS, &id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("BULK_JOB_ACTIVE"), "{body}");
    let (status, body) = h.patch(&h.b, h.b.admin, JOBS, &id, json!({"dryRun": true})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .patch(&h.b, h.b.admin, JOBS, &id, json!({"status": "CANCELLED"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job = finished(&h, &id).await;
    assert_eq!(job["status"], json!("CANCELLED"), "{job}");
    assert!(job["rowsProcessed"].as_i64().unwrap() < 30, "{job}");
    assert_eq!(stored_rows(&h, &id).await, 0);
    let (status, body) = h
        .patch(&h.b, h.b.admin, JOBS, &id, json!({"status": "CANCELLED"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("BULK_JOB_FINAL"), "{body}");
    let (status, body) = h.delete(&h.b, h.b.admin, JOBS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let mut admin = h.tdb.admin().await;
    let results: i64 = sqlx::query_scalar("SELECT count(*) FROM bulk_job_result WHERE job_id = $1::uuid")
        .bind(&id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(results, 0, "the results go with the job");
}

/// C6: a user at `bulk.max-active-jobs-per-user` cannot create another job until one ends.
#[sqlx::test(migrations = false)]
async fn the_active_limit_holds(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("bulk.batch-size", "1"),
            ("bulk.rows-per-second", "1"),
            ("bulk.max-active-jobs-per-user", "1"),
        ],
    )
    .await;
    contacts(&h).await;
    let id = created(&h, job("insert", "name\nA\nB\nC\nD\nE\nF\n", json!({}))).await;
    let (status, body) = create(&h, h.b.admin, job("insert", "name\nZ\n", json!({}))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("BULK_JOB_LIMIT"), "{body}");
    let (status, body) = h
        .patch(&h.b, h.b.admin, JOBS, &id, json!({"status": "CANCELLED"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    finished(&h, &id).await;
    created(&h, job("insert", "name\nZ\n", json!({}))).await;
}

/// C2: a batch checks the owner again; an owner deactivated mid-job fails it and no later row is
/// written. Kn-dev spec p9/06 R3 (c), R4: the job acts through the owner's assignment, which is
/// no longer live, so the hop before the batch ends it `ORG_CONTEXT_ENDED`.
#[sqlx::test(migrations = false)]
async fn the_owner_is_checked_at_every_batch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("bulk.batch-size", "1"), ("bulk.rows-per-second", "1")],
    )
    .await;
    contacts(&h).await;
    let owner = h.user(&h.b, "owner@tenant-b.example.com", "System Administrator").await;
    let csv: String = std::iter::once("name\n".to_owned())
        .chain((0..30).map(|n| format!("P{n}\n")))
        .collect();
    let (status, body) = create(&h, owner, job("insert", &csv, json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    // Mid-job: a job not yet started ends `ACTOR_UNAVAILABLE` instead.
    started(&h, &id).await;
    h.write_user(&h.b, &PLATFORM, Some(owner), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    let job = finished(&h, &id).await;
    assert_eq!(
        (&job["status"], &job["errorCode"]),
        (&json!("FAILED"), &json!("ORG_CONTEXT_ENDED")),
        "{job}"
    );
    assert!(job["rowsProcessed"].as_i64().unwrap() < 30, "{job}");
    assert_eq!(
        i64::try_from(contacts_named(&h).await.len()).unwrap(),
        job["rowsSucceeded"].as_i64().unwrap()
    );
}

/// C22: another reader of the job sees no file name; the owner does.
#[sqlx::test(migrations = false)]
async fn a_reader_who_is_not_the_owner_sees_no_file_name(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let id = created(&h, job("insert", "name\nAda\n", json!({}))).await;
    finished(&h, &id).await;
    let other = h.user(&h.b, "other@tenant-b.example.com", "System Administrator").await;
    let (status, body) = row(&h, other, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(attributes(&body)["fileName"], Value::Null, "{body}");
    assert_eq!(attributes(&body)["columns"], json!(["name"]), "{body}");
    let (_, body) = row(&h, h.b.admin, &id).await;
    assert_eq!(attributes(&body)["fileName"], json!("people.csv"), "{body}");
}

/// Runs the seeded `bulk-jobs-retention` now in `b`: the run's status and output.
async fn retention_now(h: &Harness) -> (String, Value) {
    let (status, body) = h
        .get(
            &api_path(&h.b, "scheduled-jobs?filter[name][eq]=bulk-jobs-retention"),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job = body["data"][0]["id"].as_str().unwrap().to_owned();
    let body = json!({"data": {"type": "job-runs", "relationships": {
        "scheduledJob": {"data": {"type": "scheduled-jobs", "id": job}}}}});
    let (status, created) = h
        .call(
            Method::POST,
            &api_path(&h.b, "job-runs"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let run = crate::testing::parse_any(&resource_id(&created)).unwrap();
    let mut admin = h.tdb.admin().await;
    for _ in 0..600 {
        let row: (String, Option<String>, Option<Value>) =
            sqlx::query_as("SELECT status, error_detail, output FROM job_run WHERE id = $1")
                .bind(run)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        if matches!(row.0.as_str(), "SUCCEEDED" | "FAILED") {
            assert_eq!(row.0, "SUCCEEDED", "{:?}", row.1);
            return (row.0, row.2.unwrap_or(Value::Null));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("retention run {run} did not finish");
}

/// C11, C15: a job whose queue job is gone is ended `FAILED ABANDONED` by the retention type's
/// first step, armed or not (the seeded row is a dry run); a final job is no orphan.
#[sqlx::test(migrations = false)]
async fn a_dead_queue_job_is_ended_by_retention(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("bulk.batch-size", "1"), ("bulk.rows-per-second", "1")],
    )
    .await;
    contacts(&h).await;
    let csv: String = std::iter::once("name\n".to_owned())
        .chain((0..60).map(|n| format!("P{n}\n")))
        .collect();
    let id = created(&h, job("insert", &csv, json!({}))).await;
    // Take the job's queue job away, including a successor a running batch enqueues.
    let mut admin = h.tdb.admin().await;
    let mut quiet = 0;
    for _ in 0..100 {
        let gone = sqlx::query("DELETE FROM job_queue WHERE kind = 'core.records.bulk' AND payload->>'jobId' = $1")
            .bind(&id)
            .execute(&mut admin)
            .await
            .unwrap()
            .rows_affected();
        quiet = if gone == 0 { quiet + 1 } else { 0 };
        if quiet >= 15 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(quiet >= 15, "the batches never stopped");
    sqlx::query("UPDATE bulk_job SET updated_at = now() - interval '1 day' WHERE id = $1::uuid")
        .bind(&id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (_, output) = retention_now(&h).await;
    assert_eq!(output["dryRun"], json!(true), "{output}");
    let job = finished(&h, &id).await;
    assert_eq!(
        (&job["status"], &job["errorCode"]),
        (&json!("FAILED"), &json!("ABANDONED")),
        "{job}"
    );
    assert_eq!(stored_rows(&h, &id).await, 0);
    let (_, output) = retention_now(&h).await;
    assert_eq!(output["matched"], json!(0), "a job inside its window stays: {output}");
    assert_eq!(
        finished(&h, &id).await["errorCode"],
        json!("ABANDONED"),
        "a final job is no orphan"
    );
}

/// C1: the list of `bulk-jobs` is the generic read beside the create's own route, not a `405`.
#[sqlx::test(migrations = false)]
async fn the_jobs_list_is_the_generic_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    contacts(&h).await;
    let id = created(&h, job("insert", "name\nAda\n", json!({}))).await;
    let (status, body) = h
        .get(&api_path(&h.b, &format!("{JOBS}?page[size]=20")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert_eq!(ids, vec![id.as_str()], "{body}");
}

/// Creates a job on `contacts` as `b`'s admin with `assertion` (a PAT's or an app's); its id.
async fn created_with(h: &Harness, assertion: String, body: Value) -> String {
    let path = api_path(&h.b, JOBS);
    let response = h
        .http
        .post(h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion)
        .header("content-type", "application/vnd.api+json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The job's stored creating credential (server-only, never served).
async fn stored_credential(h: &Harness, id: &str) -> Value {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar::<_, Option<Value>>("SELECT credential FROM bulk_job WHERE id = $1::uuid")
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
        .unwrap_or(Value::Null)
}

/// C2 (review S5): a job records the PAT or connected app that created it, and each batch checks
/// it is still live. Revoking the PAT or suspending the app fails the job `CREDENTIAL_REVOKED` at
/// its next batch; a PAT that only expired does not stop it; a browser-session job records none.
#[sqlx::test(migrations = false)]
async fn a_revoked_credential_fails_the_job(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("bulk.batch-size", "1"), ("bulk.rows-per-second", "2")],
    )
    .await;
    contacts(&h).await;
    let tenant = h.b.uuid();
    let admin_user = h.b.admin;
    let path = api_path(&h.b, JOBS);
    let long: String = std::iter::once("name\n".to_owned())
        .chain((0..30).map(|n| format!("P{n}\n")))
        .collect();
    let pat = |id: Uuid| {
        h.running.signer.for_request_with_pat(
            crate::AUDIENCE,
            tenant,
            admin_user,
            "POST",
            &path,
            (jiff::Timestamp::now().as_second() + 3600, id),
        )
    };
    let insert_pat = async |id: Uuid, name: &str| {
        let mut admin = h.tdb.admin().await;
        sqlx::query(
            "INSERT INTO personal_access_token (id, tenant_id, user_id, name, token_prefix, token_hash, expires_at) \
             VALUES ($1, $2, $3, $4, 'klt_abcd', $5, now() + interval '1 day')",
        )
        .bind(id)
        .bind(tenant)
        .bind(admin_user)
        .bind(name)
        .bind(id.as_bytes().repeat(2))
        .execute(&mut admin)
        .await
        .unwrap();
    };

    // The creating PAT revoked.
    let revoked = Uuid::now_v7();
    insert_pat(revoked, "revoked").await;
    let id = created_with(&h, pat(revoked), job("insert", &long, json!({}))).await;
    assert_eq!(stored_credential(&h, &id).await, json!({"kind": "pat", "id": revoked}));
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE personal_access_token SET revoked_at = now() WHERE id = $1")
        .bind(revoked)
        .execute(&mut admin)
        .await
        .unwrap();
    let job_row = finished(&h, &id).await;
    assert_eq!(
        (&job_row["status"], &job_row["errorCode"]),
        (&json!("FAILED"), &json!("CREDENTIAL_REVOKED")),
        "{job_row}"
    );
    assert!(job_row["rowsProcessed"].as_i64().unwrap() < 30, "{job_row}");
    assert!(job_row.get("credential").is_none(), "never served: {job_row}");

    // The creating app suspended.
    let client_id = "kca_01jz0000000000000000000000";
    sqlx::query(
        "INSERT INTO connected_app (id, tenant_id, name, client_type, grant_types, scopes, client_id, updated_at) \
         VALUES ($1, $2, 'bulk-app', 'confidential', '[]', '[]', $3, now())",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(client_id)
    .execute(&mut admin)
    .await
    .unwrap();
    let app = h
        .running
        .signer
        .for_request_with_app(crate::AUDIENCE, tenant, admin_user, "POST", &path, client_id);
    let id = created_with(&h, app, job("insert", &long.replace('P', "A"), json!({}))).await;
    assert_eq!(
        stored_credential(&h, &id).await,
        json!({"kind": "app", "id": client_id})
    );
    sqlx::query("UPDATE connected_app SET active = false WHERE client_id = $1")
        .bind(client_id)
        .execute(&mut admin)
        .await
        .unwrap();
    let job_row = finished(&h, &id).await;
    assert_eq!(
        (&job_row["status"], &job_row["errorCode"]),
        (&json!("FAILED"), &json!("CREDENTIAL_REVOKED")),
        "{job_row}"
    );

    // A PAT that only expired does not stop the job.
    let expired = Uuid::now_v7();
    insert_pat(expired, "expired").await;
    let id = created_with(&h, pat(expired), job("insert", "name\nE1\nE2\nE3\n", json!({}))).await;
    sqlx::query("UPDATE personal_access_token SET expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(expired)
        .execute(&mut admin)
        .await
        .unwrap();
    let job_row = finished(&h, &id).await;
    assert_eq!(job_row["status"], json!("COMPLETED"), "{job_row}");
    assert_eq!(job_row["rowsSucceeded"], json!(3), "{job_row}");

    // A browser-session job records no credential.
    let id = created(&h, job("insert", "name\nS1\n", json!({}))).await;
    assert_eq!(stored_credential(&h, &id).await, Value::Null);
    assert_eq!(finished(&h, &id).await["status"], json!("COMPLETED"));
}

/// `contacts` named `names`, each with the email `<lower-case name>@x.test`, through a finished
/// insert job.
async fn seeded(h: &Harness, names: &[&str]) {
    let csv: String = std::iter::once("name,email\n".to_owned())
        .chain(names.iter().map(|n| format!("{n},{}@x.test\n", n.to_lowercase())))
        .collect();
    let id = created(h, job("insert", &csv, json!({}))).await;
    let done = finished(h, &id).await;
    assert_eq!(done["rowsSucceeded"], json!(names.len()), "{done}");
}

/// An admin connection in an open transaction holding the row lock of `email`'s contact.
async fn lock_contact(h: &Harness, email: &str) -> sqlx::PgConnection {
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    let mut admin = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut admin).await.unwrap();
    lock_more(&mut admin, &schema, email).await;
    admin
}

/// Takes `email`'s contact row lock on `admin`'s open transaction, waiting for it.
async fn lock_more(admin: &mut sqlx::PgConnection, schema: &str, email: &str) {
    let mut query =
        sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT 1 FROM \"{schema}\".contacts WHERE email = "));
    query.push_bind(email).push(" FOR UPDATE");
    let locked: Option<i32> = query.build_query_scalar().fetch_optional(&mut *admin).await.unwrap();
    assert_eq!(locked, Some(1), "no contact {email}");
}

/// The pid of the one backend waiting on a lock with a statement matching `pattern` (`ILIKE`),
/// within 30 s.
async fn waiting(h: &Harness, pattern: &str) -> i32 {
    let mut admin = h.tdb.admin().await;
    for _ in 0..300 {
        let pid: Option<i32> = sqlx::query_scalar(
            "SELECT pid FROM pg_stat_activity WHERE datname = current_database() \
             AND wait_event_type = 'Lock' AND query ILIKE $1 ORDER BY query_start LIMIT 1",
        )
        .bind(pattern)
        .fetch_optional(&mut admin)
        .await
        .unwrap();
        if let Some(pid) = pid {
            return pid;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no backend waits on a lock for {pattern}");
}

/// The `last_error` of the job's live queue job, once it equals `error`, within 30 s.
async fn queue_error(h: &Harness, id: &str, error: &str) {
    let mut admin = h.tdb.admin().await;
    for _ in 0..300 {
        let found: Option<String> = sqlx::query_scalar(
            "SELECT last_error FROM job_queue WHERE kind = 'core.records.bulk' AND payload->>'jobId' = $1",
        )
        .bind(id)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
        .flatten();
        if found.as_deref() == Some(error) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the queue job of {id} never failed with {error}");
}

/// The job's results, one per row: the row numbers, sorted.
async fn result_rows(h: &Harness, id: &str) -> Vec<i32> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT \"row\" FROM bulk_job_result WHERE job_id = $1::uuid ORDER BY \"row\"")
        .bind(id)
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// C9: the batch's transaction killed after its first row's write (its backend terminated while
/// it waits to insert that row's result): nothing of it stays, and the re-claimed queue job writes
/// each row once, one result each.
#[sqlx::test(migrations = false)]
async fn a_crash_before_commit_reapplies_nothing_twice(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("bulk.batch-retry.backoff-seconds", "1")]).await;
    contacts(&h).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut admin).await.unwrap();
    sqlx::query("LOCK TABLE bulk_job_result IN SHARE MODE")
        .execute(&mut admin)
        .await
        .unwrap();
    let id = created(&h, job("insert", "name\nC1\nC2\nC3\n", json!({}))).await;
    let batch = waiting(&h, "%bulk_job_result%").await;
    // The batch has written its first record and waits to record its result.
    let killed: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1)")
        .bind(batch)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert!(killed);
    sqlx::query("ROLLBACK").execute(&mut admin).await.unwrap();
    let done = finished(&h, &id).await;
    assert_eq!(
        (&done["status"], &done["rowsSucceeded"], &done["rowsFailed"]),
        (&json!("COMPLETED"), &json!(3), &json!(0)),
        "{done}"
    );
    assert_eq!(contacts_named(&h).await, ["C1", "C2", "C3"], "each row written once");
    assert_eq!(result_rows(&h, &id).await, [1, 2, 3], "one result per row");
}

/// Locks `d2`, lets a two-row update batch write `d1` and wait on `d2`, then takes `d1`'s lock
/// too: Postgres ends the batch's transaction as the deadlock's victim (`40P01`, a row's
/// `DATABASE_BUSY`). Answers the job id and the admin connection, still in its transaction.
async fn deadlocked_update(h: &Harness) -> (String, sqlx::PgConnection) {
    seeded(h, &["D1", "D2"]).await;
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    let mut admin = lock_contact(h, "d2@x.test").await;
    let id = created(
        h,
        job(
            "update",
            "email,name\nd1@x.test,D1 new\nd2@x.test,D2 new\n",
            json!({"matchField": "email"}),
        ),
    )
    .await;
    waiting(h, "%contacts%").await;
    // Waits on the batch, which holds d1; the batch, waiting longer, detects the cycle and ends.
    lock_more(&mut admin, &schema, "d1@x.test").await;
    (id, admin)
}

/// C11: a row's busy answer (`DATABASE_BUSY`, here a deadlock) fails the batch, not the row: the
/// batch is rolled back and retried, and the retry writes both rows.
#[sqlx::test(migrations = false)]
async fn a_busy_row_retries_the_batch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("bulk.batch-retry.backoff-seconds", "1")]).await;
    contacts(&h).await;
    let (id, mut admin) = deadlocked_update(&h).await;
    queue_error(&h, &id, "DATABASE_BUSY").await;
    sqlx::query("ROLLBACK").execute(&mut admin).await.unwrap();
    let done = finished(&h, &id).await;
    assert_eq!(
        (&done["status"], &done["rowsSucceeded"], &done["rowsFailed"]),
        (&json!("COMPLETED"), &json!(2), &json!(0)),
        "{done}"
    );
    assert_eq!(contacts_named(&h).await, ["D1 new", "D2 new"]);
    assert_eq!(result_rows(&h, &id).await, [1, 2], "no row recorded as failed");
}

/// C11: when the last attempt is busy, the job is `FAILED` `EXHAUSTED` and nothing of the batch
/// stays.
#[sqlx::test(migrations = false)]
async fn exhausted_retries_fail_the_job_exhausted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("bulk.batch-retry.max-attempts", "1")]).await;
    contacts(&h).await;
    let (id, mut admin) = deadlocked_update(&h).await;
    let done = finished(&h, &id).await;
    sqlx::query("ROLLBACK").execute(&mut admin).await.unwrap();
    assert_eq!(
        (&done["status"], &done["errorCode"], &done["rowsProcessed"]),
        (&json!("FAILED"), &json!("EXHAUSTED"), &json!(0)),
        "{done}"
    );
    assert_eq!(contacts_named(&h).await, ["D1", "D2"]);
    assert_eq!(stored_rows(&h, &id).await, 0, "C11: a given-up job's rows are deleted");
}

/// The settings of the timeout cases: a 5 s batch timeout (the least, at least twice
/// `bulk.batch-max-seconds`) and a 1 s backoff.
const TIMEOUT_SETTINGS: [(&str, &str); 3] = [
    ("bulk.batch-timeout-seconds", "5"),
    ("bulk.batch-max-seconds", "2"),
    ("bulk.batch-retry.backoff-seconds", "1"),
];

/// C11: a batch past `bulk.batch-timeout-seconds` (waiting on a row another transaction holds) is
/// cancelled, rolled back and retried as an attempt; the retry writes the row once.
#[sqlx::test(migrations = false)]
async fn a_batch_past_its_timeout_rolls_back_and_retries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut settings = TIMEOUT_SETTINGS.to_vec();
    settings.push(("bulk.batch-retry.max-attempts", "2"));
    let h = Harness::with_settings(pool, connect, &settings).await;
    contacts(&h).await;
    seeded(&h, &["T1"]).await;
    let mut admin = lock_contact(&h, "t1@x.test").await;
    let id = created(
        &h,
        job(
            "update",
            "email,name\nt1@x.test,T1 new\n",
            json!({"matchField": "email"}),
        ),
    )
    .await;
    waiting(&h, "%contacts%").await;
    queue_error(&h, &id, "BATCH_TIMED_OUT").await;
    sqlx::query("ROLLBACK").execute(&mut admin).await.unwrap();
    let done = finished(&h, &id).await;
    assert_eq!(
        (&done["status"], &done["rowsSucceeded"]),
        (&json!("COMPLETED"), &json!(1)),
        "{done}"
    );
    assert_eq!(contacts_named(&h).await, ["T1 new"]);
    assert_eq!(result_rows(&h, &id).await, [1]);
}

/// C11: when the last attempt runs past its timeout, the job is `FAILED` `TIMEOUT`.
#[sqlx::test(migrations = false)]
async fn the_last_failed_attempt_fails_the_job_timeout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut settings = TIMEOUT_SETTINGS.to_vec();
    settings.push(("bulk.batch-retry.max-attempts", "1"));
    let h = Harness::with_settings(pool, connect, &settings).await;
    contacts(&h).await;
    seeded(&h, &["T1"]).await;
    let mut admin = lock_contact(&h, "t1@x.test").await;
    let id = created(
        &h,
        job(
            "update",
            "email,name\nt1@x.test,T1 new\n",
            json!({"matchField": "email"}),
        ),
    )
    .await;
    waiting(&h, "%contacts%").await;
    // The give-up waits for the cancelled batch's transaction, which waits on the held row.
    waiting(&h, "%FROM bulk_job WHERE%FOR UPDATE%").await;
    sqlx::query("ROLLBACK").execute(&mut admin).await.unwrap();
    let done = finished(&h, &id).await;
    assert_eq!(
        (&done["status"], &done["errorCode"], &done["rowsProcessed"]),
        (&json!("FAILED"), &json!("TIMEOUT"), &json!(0)),
        "{done}"
    );
    assert_eq!(contacts_named(&h).await, ["T1"]);
}

/// C3: a batch holds one connection: a job runs to its end on a pool of one.
#[sqlx::test(migrations = false)]
async fn a_batch_holds_one_connection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_pool_limit(pool, connect, Some(1)).await;
    contacts(&h).await;
    let csv: String = std::iter::once("name,email\n".to_owned())
        .chain((0..20).map(|n| format!("P{n:02},p{n}@x.test\n")))
        .collect();
    let id = created(&h, job("insert", &csv, json!({}))).await;
    let done = finished(&h, &id).await;
    assert_eq!(
        (&done["status"], &done["rowsSucceeded"], &done["rowsFailed"]),
        (&json!("COMPLETED"), &json!(20), &json!(0)),
        "{done}"
    );
    let id = created(
        &h,
        job(
            "update",
            "email,name\np0@x.test,First\n",
            json!({"matchField": "email"}),
        ),
    )
    .await;
    assert_eq!(finished(&h, &id).await["rowsSucceeded"], json!(1));
}

/// A one-sheet `.xlsx` of `rows` (the first is the header), every cell an inline string.
fn xlsx(rows: impl Iterator<Item = Vec<String>>) -> Vec<u8> {
    use std::fmt::Write as _;
    use std::io::Write as _;
    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (n, cells) in rows.enumerate() {
        let r = n + 1;
        let _ = write!(sheet, r#"<row r="{r}">"#);
        for (c, text) in cells.iter().enumerate() {
            let column = char::from(b'A' + u8::try_from(c).unwrap());
            let _ = write!(sheet, r#"<c r="{column}{r}" t="inlineStr"><is><t>{text}</t></is></c>"#);
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");
    let parts: [(&str, &[u8]); 5] = [
        ("[Content_Types].xml", br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#),
        ("_rels/.rels", br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Rows" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ];
    let mut out = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut out);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in parts {
        writer.start_file(name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
    out.into_inner()
}

/// C6, C5: the decode and the parse hold no connection. On a pool of one, a create whose large
/// workbook parses (much longer than one read takes) and is then refused for an unknown column,
/// so nothing is stored, runs while reads on the same pool keep answering: none waits for the
/// parse. (Holding a transaction across the parse fails it: the reads wait the parse out.)
#[sqlx::test(migrations = false)]
async fn the_parse_holds_no_connection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::build(
        pool,
        connect,
        Some(1),
        false,
        &[("bulk.max-rows", "100000")],
        core_modules::native::NativeAddresses::none(),
    )
    .await;
    contacts(&h).await;
    let rows = std::iter::once(vec!["name".to_owned(), "bogus".to_owned()])
        .chain((0..100_000).map(|n| vec![format!("P{n}"), "x".repeat(20)]));
    let content = base64::engine::general_purpose::STANDARD.encode(xlsx(rows));
    let body = json!({"data": {"type": JOBS, "attributes": {
        "operation": "insert", "collection": "contacts",
        "file": {"name": "people.xlsx",
            "mediaType": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "content": content},
    }}});
    let reads = api_path(&h.b, JOBS);
    let started = std::time::Instant::now();
    let creating = create(&h, h.b.admin, body);
    tokio::pin!(creating);
    let mut slowest = Duration::ZERO;
    let mut answered = 0;
    let (status, refusal) = loop {
        let read = std::time::Instant::now();
        tokio::select! {
            done = &mut creating => break done,
            (status, body) = h.get(&reads, &h.b, h.b.admin) => {
                assert_eq!(status, StatusCode::OK, "{body}");
                slowest = slowest.max(read.elapsed());
                answered += 1;
            }
        }
    };
    let took = started.elapsed();
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refusal}");
    assert_eq!(refusal["errors"][0]["code"], json!("bulkColumnUnknown"), "{refusal}");
    assert!(answered >= 2, "{answered} reads in {took:?}");
    assert!(
        slowest * 3 < took,
        "a read waited {slowest:?} during a create of {took:?}: the parse held the connection"
    );
}

/// C12: the CSV is streamed a page at a time: a job of more than two pages (1000 results each)
/// answers every row once, in order, with no length known up front.
#[sqlx::test(migrations = false)]
async fn the_results_csv_streams_page_by_page(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[("bulk.batch-size", "1000"), ("bulk.rows-per-second", "1000")],
    )
    .await;
    contacts(&h).await;
    let csv: String = std::iter::once("name\n".to_owned())
        .chain((1..=2_001).map(|n| format!("P{n}\n")))
        .collect();
    let id = created(&h, job("insert", &csv, json!({"dryRun": true}))).await;
    let done = finished(&h, &id).await;
    assert_eq!(done["rowsSucceeded"], json!(2_001), "{done}");
    let path = api_path(&h.b, &format!("{JOBS}/{id}/results"));
    let path = crate::testing::wire_path(h.registry.prefixes(), &path);
    let assertion = h.running.assertion(h.b.uuid(), Some(h.b.admin), "GET", &path);
    let response = h
        .http
        .get(h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion)
        .header("accept", "text/csv")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers().get("content-length").is_none(),
        "streamed, not sized up front: {:?}",
        response.headers()
    );
    let csv = response.text().await.unwrap();
    let rows: Vec<&str> = csv.lines().skip(1).map(|l| l.split(',').next().unwrap()).collect();
    let expected: Vec<String> = (1..=2_001).map(|n| format!("\"{n}\"")).collect();
    assert_eq!(rows, expected);
}

/// C18: the served `bulk-jobs` definition lists the create's `file` as a write-only `JSON` input,
/// so the seeded form's `kn.file-input` has a field; the schema never requires it of a record.
#[sqlx::test(migrations = false)]
async fn the_definition_serves_file_as_a_write_only_input(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.get(&definitions_path(&h.b, Some(JOBS)), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    let file = attributes["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "file")
        .unwrap_or_else(|| panic!("no file field: {attributes}"));
    assert_eq!(
        (&file["type"], &file["writeOnly"]),
        (&json!("JSON"), &json!(true)),
        "{file}"
    );
    let property = &attributes["schema"]["properties"]["file"];
    assert_eq!(property["writeOnly"], json!(true), "{property}");
    let required = attributes["schema"]["required"].as_array().cloned().unwrap_or_default();
    assert!(!required.contains(&json!("file")), "{required:?}");
}

/// A contact of `b` named `name` at `node`, written by its admin at the root; its id.
async fn contact_at(h: &Harness, name: &str, node: Uuid) -> Uuid {
    let body = json!({"data": {"type": "contacts", "attributes": {"name": name},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "contacts"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    crate::testing::parse_any(&resource_id(&body)).unwrap()
}

/// Kn-dev spec p9/06 R30, R31: a job sits at its creator's bound node and acts through their
/// assignment there; its batches read and write only that node's reach, so a row naming a sibling
/// node's record is `NOT_FOUND` and changes nothing. The job, its rows and its results sit at the
/// node, and a binding there reads no job outside its reach (`404`, absent from the list).
#[sqlx::test(migrations = false)]
async fn batch_checks_the_context(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    contacts(&h).await;
    let north = h.region_node(t, "North").await;
    let south = h.region_node(t, "South").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let administrator = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, member, north, administrator).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_north = kn_service::assertion::Binding {
        node: north,
        assignment: crate::testing::parse_any(&resource_id(&body)).unwrap(),
    };
    let in_north = contact_at(&h, "N", north).await;
    let in_south = contact_at(&h, "S", south).await;

    let csv = crate::testing::rewire(&format!("id,name\n{in_south},S2\n{in_north},N2\n"));
    let (status, body) = h
        .call_bound(
            at_north,
            Method::POST,
            &api_path(t, JOBS),
            t,
            member,
            Some(job("update", &csv, json!({}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["orgNode"]["data"]["id"],
        json!(north.to_string()),
        "{body}"
    );
    let id = resource_id(&body);
    let ended = finished(&h, &id).await;
    assert_eq!(
        (&ended["status"], &ended["rowsSucceeded"], &ended["rowsFailed"]),
        (&json!("COMPLETED"), &json!(1), &json!(1)),
        "{ended}"
    );
    let (status, body) = results(&h, t.admin, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let outcomes: Vec<(&Value, &Value)> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["attributes"]["outcome"], &r["attributes"]["errors"]))
        .collect();
    assert_eq!(outcomes[0].0, &json!("FAILED"), "{body}");
    assert_eq!(outcomes[0].1[0]["code"], json!("NOT_FOUND"), "{body}");
    assert_eq!(outcomes[1], (&json!("SUCCEEDED"), &json!([])), "{body}");
    assert_eq!(contacts_named(&h).await, ["N2", "S"], "the south record is untouched");

    let mut admin = h.tdb.admin().await;
    let (node, assignment): (Uuid, Option<Uuid>) =
        sqlx::query_as("SELECT org_node_id, org_assignment_id FROM bulk_job WHERE id = $1::uuid")
            .bind(&id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!((node, assignment), (north, Some(at_north.assignment)));
    let elsewhere: i64 =
        sqlx::query_scalar("SELECT count(*) FROM bulk_job_result WHERE job_id = $1::uuid AND org_node_id <> $2")
            .bind(&id)
            .bind(north)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(elsewhere, 0, "every result sits at the job's node");
    drop(admin);

    // A job made at the root is outside North's reach: not listed, and `404` with its results.
    let at_root = created(&h, job("insert", "name\nR\n", json!({}))).await;
    finished(&h, &at_root).await;
    for path in [format!("{JOBS}/{at_root}"), format!("{JOBS}/{at_root}/results")] {
        let (status, body) = h
            .call_bound(at_north, Method::GET, &api_path(t, &path), t, member, None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    let (status, body) = h
        .call_bound(at_north, Method::GET, &api_path(t, JOBS), t, member, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|j| j["id"].as_str())
        .collect();
    assert_eq!(listed, [id.as_str()], "{body}");
    // The root reads both.
    let (status, body) = h.get(&api_path(t, JOBS), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "{body}");
}
