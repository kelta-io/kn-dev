//! Kn-dev spec p4/07 C14–C17, C21 on the core process as `serve` wires it: a distribution
//! module's job type runs as a signed native call at the module's native address, with the run id
//! as its idempotency key, `settings: {}`, no access token and no install.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::*;

const TYPE: &str = "kn-notify.email-log.retention";

/// kn-notify's native job route under `/modules/kn-notify`: answers the retention output and
/// records each request.
async fn module() -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    let app = axum::Router::new().route(
        "/modules/kn-notify/jobs/email-log.retention",
        axum::routing::post(move |headers: axum::http::HeaderMap, body: axum::Json<Value>| {
            let kept = kept.clone();
            async move {
                let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
                kept.lock().unwrap().push(json!({
                    "authorization": header("authorization"),
                    "accessToken": header("kn-access-token"),
                    "idempotencyKey": header("idempotency-key"),
                    "body": body.0,
                }));
                axum::Json(json!({"output": {"dryRun": true, "cutoff": "2026-08-10T00:00:00Z",
                    "matched": 0, "deleted": 0, "remaining": false}}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/modules/kn-notify"), seen)
}

/// The run's attributes once it is final (20 s at most).
async fn finished(h: &Harness, run: &str) -> Value {
    let path = format!("/{}/api/job-runs/{run}", h.a.slug);
    let mut last = Value::Null;
    for _ in 0..200 {
        let (status, body) = h.get(&path, &h.a, h.a.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        last = body["data"]["attributes"].clone();
        if matches!(
            last["status"].as_str(),
            Some("SUCCEEDED" | "FAILED" | "SKIPPED" | "CANCELLED")
        ) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run never ended: {last}");
}

/// A run now of the seeded `email-log-retention` schedule; the run's id.
async fn run_now(h: &Harness) -> String {
    let path = format!("/{}/api/scheduled-jobs?filter[name][eq]=email-log-retention", h.a.slug);
    let (status, body) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Kn-dev spec p4/07 C21: kn-notify's registered schedule names its job type.
    assert_eq!(body["data"][0]["attributes"]["jobType"], json!(TYPE), "{body}");
    let schedule = body["data"][0]["id"].as_str().unwrap().to_owned();
    let run = json!({"data": {"type": "job-runs", "attributes": {}, "relationships": {
        "scheduledJob": {"data": {"type": "scheduled-jobs", "id": schedule}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/{}/api/job-runs", h.a.slug),
            &h.a,
            Some(h.a.admin),
            Some(run),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// C21, C15: the job engine calls `POST {native address}/jobs/email-log.retention`, signed for
/// `kn-native://kn-notify` with the run's tenant, the run id as `Idempotency-Key`, no access
/// token and `settings: {}`; the module's output is stored on the run.
#[sqlx::test(migrations = false)]
async fn a_native_job_is_called_at_its_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (address, seen) = module().await;
    let native = core_modules::native::NativeAddresses::of([("kn-notify", address.as_str())]).unwrap();
    let h = Harness::with_native(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://platform.example.test\"")],
        native,
    )
    .await;
    h.off_the_clock(&["email-log-retention"]).await;
    seen.lock().unwrap().clear();
    let run = run_now(&h).await;
    let done = finished(&h, &run).await;
    assert_eq!(done["status"], json!("SUCCEEDED"), "{done}");
    assert_eq!(done["output"]["matched"], json!(0), "{done}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["idempotencyKey"], json!(run));
    assert_eq!(seen[0]["accessToken"], Value::Null);
    assert_eq!(seen[0]["body"]["settings"], json!({}));
    let token = seen[0]["authorization"]
        .as_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap();
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(claims["aud"], json!("kn-native://kn-notify"), "{claims}");
    assert_eq!(claims["sub"], json!("kn-notify"), "{claims}");
    assert_eq!(
        claims["htu"],
        json!("kn-native://kn-notify/jobs/email-log.retention"),
        "{claims}"
    );
    assert_eq!(claims["tenant_id"], json!(h.a.uuid().to_string()), "{claims}");
    assert_eq!(claims["idk"], json!(run), "{claims}");
}

/// C17: without the module's address in this process the run is transient `MODULE_UNAVAILABLE`:
/// it is not called, and the type's retry may run it once the module is deployed.
#[sqlx::test(migrations = false)]
async fn a_native_job_without_an_address_is_not_deployed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_native(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://platform.example.test\"")],
        core_modules::native::NativeAddresses::none(),
    )
    .await;
    let run = run_now(&h).await;
    let mut last_error: Option<String> = None;
    for _ in 0..200 {
        last_error = sqlx::query_scalar(
            "SELECT last_error FROM job_queue WHERE kind = 'core.job-run' AND payload->>'runId' = $1",
        )
        .bind(&run)
        .fetch_optional(&mut h.tdb.admin().await)
        .await
        .unwrap()
        .flatten();
        if last_error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(last_error.as_deref(), Some("MODULE_UNAVAILABLE"));
    let (status, body) = h
        .get(&format!("/{}/api/job-runs/{run}", h.a.slug), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["data"]["attributes"]["status"], json!("SUCCEEDED"), "{body}");
}
