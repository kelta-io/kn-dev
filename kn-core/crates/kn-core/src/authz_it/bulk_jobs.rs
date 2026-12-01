//! Bulk record jobs (kn-dev spec p6/09) on the core process as `serve` wires it: the create
//! route, the `core.records.bulk` batches the process's own job workers run as the job's owner,
//! the results in both representations, cancel, the active limit and the per-reader view. The
//! black-box cases are kn-dev `acceptance/automation/tests/bulk-jobs.spec.ts`.

use base64::Engine as _;

use super::*;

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

/// The job once final, within 60 s.
async fn finished(h: &Harness, id: &str) -> Value {
    for _ in 0..600 {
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

/// C2: a batch checks the owner again; an owner deactivated mid-job fails it
/// `ACTOR_UNAVAILABLE` and no later row is written.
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
    h.write_user(&h.b, &PLATFORM, Some(owner), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    let job = finished(&h, &id).await;
    assert_eq!(
        (&job["status"], &job["errorCode"]),
        (&json!("FAILED"), &json!("ACTOR_UNAVAILABLE")),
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
    let run = Uuid::parse_str(&resource_id(&created)).unwrap();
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
