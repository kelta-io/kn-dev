//! Repeatable measurements through the core HTTP routes and its real bulk workers.

use std::fmt::Write as _;
use std::time::Instant;

use super::*;

const ROWS: usize = 2_010;
const IMPORT_SAMPLES: usize = 3;
const EXPORT_SAMPLES: usize = 20;
const QUERY_SAMPLES: usize = 60;

async fn export(h: &Harness, id: &str) -> usize {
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
            .starts_with("text/csv")
    );
    let csv = response.bytes().await.unwrap();
    assert!(csv.starts_with(b"row,outcome,action,recordId,errorCodes,errorColumns"));
    assert_eq!(std::str::from_utf8(&csv).unwrap().lines().count(), ROWS + 1);
    csv.len()
}

async fn read_samples(h: &Harness, route: &str, data: impl Fn(&Value)) -> Vec<f64> {
    let path = api_path(&h.b, route);
    let mut samples = Vec::with_capacity(QUERY_SAMPLES);
    for sample in 0..=QUERY_SAMPLES {
        let start = Instant::now();
        let (status, body) = h.get(&path, &h.b, h.b.admin).await;
        let elapsed = start.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(status, StatusCode::OK, "{body}");
        data(&body["data"]);
        if sample > 0 {
            samples.push(elapsed);
        }
    }
    samples
}

#[sqlx::test(migrations = false)]
#[ignore = "opt-in PostgreSQL comparison, run in isolation"]
#[allow(clippy::print_stdout, reason = "manual benchmark runs print the measurements")]
async fn postgres_benchmark(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("bulk.rows-per-second", "1000")]).await;
    let server_version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::int")
        .fetch_one(&mut h.tdb.admin().await)
        .await
        .unwrap();
    contacts(&h).await;

    let mut imports = Vec::with_capacity(IMPORT_SAMPLES);
    let mut last_job = String::new();
    for sample in 0..=IMPORT_SAMPLES {
        let mut csv = String::from("name,email,age\n");
        for row in 0..ROWS {
            let number = sample * ROWS + row;
            writeln!(csv, "Contact {number},contact-{number:05}@example.test,{}", row % 10).unwrap();
        }
        let body = job("insert", &csv, json!({}));
        let start = Instant::now();
        last_job = created(&h, body).await;
        let done = finished(&h, &last_job).await;
        let elapsed = start.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(done["status"], "COMPLETED", "{done}");
        assert_eq!(done["rowsSucceeded"], ROWS, "{done}");
        assert_eq!(done["rowsFailed"], 0, "{done}");
        if sample > 0 {
            imports.push(elapsed);
        }
    }

    let bytes = export(&h, &last_job).await;
    let mut exports = Vec::with_capacity(EXPORT_SAMPLES);
    for _ in 0..EXPORT_SAMPLES {
        let start = Instant::now();
        assert_eq!(export(&h, &last_job).await, bytes);
        exports.push(start.elapsed().as_secs_f64() * 1_000.0);
    }

    let list = read_samples(
        &h,
        "contacts?filter[age][gte]=5&sort=email&page[number]=10&page[size]=50",
        |data| assert_eq!(data.as_array().unwrap().len(), 50),
    )
    .await;
    let aggregate = read_samples(&h, "contacts/_aggregate?groupBy=age&sumOf=age", |data| {
        let attributes = &data["attributes"];
        assert_eq!(attributes["total"], ROWS * (IMPORT_SAMPLES + 1));
        assert_eq!(attributes["groups"].as_array().unwrap().len(), 10);
    })
    .await;

    let report = json!({
        "server_version_num": server_version,
        "rows_per_import": ROWS,
        "query_fixture_rows": ROWS * (IMPORT_SAMPLES + 1),
        "csv_bytes": bytes,
        "samples_ms": {
            "CSV import": imports,
            "Bulk results CSV export": exports,
            "Filtered, sorted record list": list,
            "Grouped record aggregate": aggregate,
        },
    });
    let report = serde_json::to_string_pretty(&report).unwrap();
    if let Some(path) = std::env::var_os("KN_POSTGRES_BENCHMARK_REPORT") {
        std::fs::write(path, &report).unwrap();
    } else {
        println!("{report}");
    }
}
