//! Kn-dev spec p4/04 on the core process as `serve` wires it, with the recording module of spec
//! p4/03's cases: an install's settings (C19–C21), its breaker and health probe (C28–C31) and the
//! health check on demand (C32).

use core_modules::health::{self, Breaker, Change};

use super::*;

const CHECKS: &str = "tenant-module-health-checks";
const HEALTHY: &str = r#"{"status": "ok"}"#;

fn settings_file(region: &[&str], with_batch: bool) -> Value {
    let mut settings = vec![json!({
        "key": "region", "displayName": "Region", "schema": {"enum": region}, "default": region[0]
    })];
    if with_batch {
        settings.push(json!({
            "key": "batch.size", "displayName": "Batch size",
            "schema": {"type": "integer", "minimum": 1, "maximum": 500}, "default": 50
        }));
    }
    json!({
        "path": "module-settings.json",
        "content": json!({"formatVersion": 1, "settings": settings}).to_string()
    })
}

fn with_settings<'a>(id: &'a str, version: &'a str, region: &[&str], with_batch: bool) -> Version<'a> {
    Version {
        id,
        version,
        files: vec![settings_file(region, with_batch)],
        permissions: json!({}),
    }
}

fn plain<'a>(id: &'a str, version: &'a str) -> Version<'a> {
    Version {
        id,
        version,
        files: Vec::new(),
        permissions: json!({}),
    }
}

impl Fixture {
    async fn read_install(&self, install: Uuid) -> Value {
        let path = format!("{}/{install}", api_path(&self.h.b, INSTALLS));
        let (status, body) = self.h.get(&path, &self.h.b, self.h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    pub(super) async fn patch(&self, install: Uuid, attributes: Value, amr_pat: bool) -> (StatusCode, Value) {
        let path = format!("{}/{install}", api_path(&self.h.b, INSTALLS));
        let body = json!({ "data": { "type": INSTALLS, "id": install, "attributes": attributes } });
        if amr_pat {
            pat(&self.h, Method::PATCH, &path, &self.h.b, self.h.b.admin, Some(body)).await
        } else {
            self.h
                .call(Method::PATCH, &path, &self.h.b, Some(self.h.b.admin), Some(body))
                .await
        }
    }

    async fn check(&self, install: Uuid) -> (StatusCode, Value) {
        let body = json!({"data": {"type": CHECKS, "relationships": {
            "tenantModule": {"data": {"type": INSTALLS, "id": install}}}}});
        self.h
            .call(
                Method::POST,
                &api_path(&self.h.b, CHECKS),
                &self.h.b,
                Some(self.h.b.admin),
                Some(body),
            )
            .await
    }

    async fn probes_queued(&self) -> i64 {
        self.h
            .count(
                "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'modules.health-probe'",
                &self.h.b,
            )
            .await
    }

    pub(super) async fn health_rows(&self) -> i64 {
        self.h
            .count(
                "SELECT count(*) FROM tenant_module_health WHERE tenant_id = $1",
                &self.h.b,
            )
            .await
    }

    /// The module's requests to `/health`.
    fn health_calls(&self) -> Vec<super::super::module_calls::Seen> {
        self.module
            .requests()
            .into_iter()
            .filter(|seen| seen.target() == "/health")
            .collect()
    }
}

fn failing(status: u16) -> Answer {
    Answer {
        status,
        ..Answer::ok("{}")
    }
}

/// C19–C21: the plan lists the definitions; the install starts from the defaults; a `PATCH`
/// replaces the values, checked against the definitions, and is audited by key; an upgrade
/// refuses a value its schema no longer takes and drops a key it no longer defines.
#[sqlx::test(migrations = false)]
async fn a_settings_default_the_tenants_value_and_its_validation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let v1 = f
        .stored(&with_settings("acc-settings", "1.0.0", &["eu", "us"], true))
        .await;

    let (status, body) = f.plan(&install_of(&v1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["blockers"], json!([]), "{body}");
    assert_eq!(
        body["data"]["attributes"]["settings"],
        json!([
            {"key": "region", "displayName": "Region", "default": "eu", "set": false, "value": null, "dropped": false},
            {"key": "batch.size", "displayName": "Batch size", "default": 50, "set": false, "value": null, "dropped": false},
        ])
    );

    let (install, _) = f.install(&v1).await;
    f.settled(install).await;
    let shown = f.read_install(install).await;
    assert_eq!(shown["settings"], json!({}));
    assert_eq!(shown["resolvedSettings"], json!({"region": "eu", "batch.size": 50}));
    assert_eq!(shown["health"]["state"], json!("ok"));

    // A setting is not consent: a personal access token may write it.
    let (status, body) = f.patch(install, json!({"settings": {"region": "us"}}), true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["settings"], json!({"region": "us"}));
    assert_eq!(
        body["data"]["attributes"]["resolvedSettings"],
        json!({"region": "us", "batch.size": 50})
    );
    let audited = audited(&f.h, &f.h.b, "tenant-module.settings-changed", 1).await;
    assert_eq!(audited.len(), 1);
    assert_eq!(audited[0]["keys"], json!(["region"]));
    assert!(
        !audited[0].to_string().contains("\"us\""),
        "never a value: {}",
        audited[0]
    );

    // The same values again write nothing.
    let (status, _) = f.patch(install, json!({"settings": {"region": "us"}}), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(audited_now(&f, "tenant-module.settings-changed").await, 1);

    for (settings, code, pointer) in [
        (json!({"nope": 1}), "unknownKey", "/data/attributes/settings/nope"),
        (json!({"region": "asia"}), "enum", "/data/attributes/settings/region"),
        (
            json!({"batch.size": 0}),
            "minValue",
            "/data/attributes/settings/batch.size",
        ),
    ] {
        let (status, body) = f.patch(install, json!({"settings": settings}), false).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"][0]["code"], json!(code), "{body}");
        assert_eq!(body["errors"][0]["source"]["pointer"], json!(pointer), "{body}");
        assert!(
            !body.to_string().contains("asia"),
            "an error never holds the value: {body}"
        );
    }
    // With `enabled`, a refused value changes neither.
    let (status, _) = f
        .patch(install, json!({"enabled": false, "settings": {"nope": 1}}), false)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(f.row(install).await.unwrap().enabled);
    let (status, body) = f.patch(install, json!({"version": "9.9.9"}), false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["errors"][0]["code"], json!("immutable"), "{body}");

    // An upgrade whose schema refuses the tenant's value is blocked until the value changes.
    let (status, _) = f
        .patch(install, json!({"settings": {"region": "us", "batch.size": 100}}), false)
        .await;
    assert_eq!(status, StatusCode::OK);
    let v2 = f.stored(&with_settings("acc-settings", "1.1.0", &["eu"], false)).await;
    let (status, body) = f.plan(&upgrade_of(install, &v2)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let blockers = &body["data"]["attributes"]["blockers"];
    assert_eq!(blockers[0]["code"], json!("MODULE_SETTING_VALUE_INVALID"), "{body}");
    assert_eq!(blockers[0]["meta"]["key"], json!("region"), "{body}");
    let dropped: Vec<&Value> = body["data"]["attributes"]["settings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["dropped"] == json!(true))
        .collect();
    assert_eq!(dropped.len(), 1, "{body}");
    assert_eq!(dropped[0]["key"], json!("batch.size"));

    let (status, _) = f
        .patch(install, json!({"settings": {"region": "eu", "batch.size": 100}}), false)
        .await;
    assert_eq!(status, StatusCode::OK);
    f.applied(&upgrade_of(install, &v2), false).await;
    f.settled(install).await;
    let shown = f.read_install(install).await;
    assert_eq!(
        shown["settings"],
        json!({"region": "eu"}),
        "the dropped key's value is gone"
    );
    assert_eq!(shown["resolvedSettings"], json!({"region": "eu"}));
}

async fn audited_now(f: &Fixture, event_type: &'static str) -> i64 {
    let mut admin = f.h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND event_type = $2")
        .bind(f.h.b.uuid())
        .bind(event_type)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C19: a settings file that does not check is refused at the fetch, and nothing is stored.
#[sqlx::test(migrations = false)]
async fn a_bad_settings_file_is_refused_at_the_fetch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let bad = Version {
        id: "acc-bad-settings",
        version: "1.0.0",
        files: vec![json!({
            "path": "module-settings.json",
            "content": json!({"formatVersion": 1, "settings": [
                {"key": "region", "displayName": "Region", "schema": {"enum": ["eu"]}, "default": "us"}]}).to_string()
        })],
        permissions: json!({}),
    };
    let url = f.serve(&bad);
    let body = json!({ "data": { "type": VERSIONS, "attributes": { "url": url } } });
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, VERSIONS),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("INVALID_PACKAGE"), "{body}");
    assert!(body.to_string().contains("module-settings.json"), "{body}");
}

/// C28–C31: failed health answers count; at the threshold the breaker opens, with one probe job
/// and the `degraded` audit event; the install reads `degraded` but keeps its status; a healthy
/// probe, sent without a principal token, closes it and audits `recovered`.
#[sqlx::test(migrations = false)]
async fn repeated_failures_degrade_the_install_and_a_healthy_probe_recovers_it(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let settings = [
        ("modules.breaker.failure-threshold", "2"),
        ("modules.breaker.open-seconds", "5"),
        ("modules.health.checks-per-minute", "600"),
    ];
    let f = Fixture::new(pool, connect, &settings).await;
    let version = f.stored(&plain("acc-health", "1.0.0")).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    assert_eq!(f.health_rows().await, 0, "a healthy install has no row");

    // A healthy check on a healthy install writes nothing (C28).
    f.module.answer(Answer::ok(HEALTHY));
    let (status, body) = f.check(install).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["healthy"], json!(true), "{body}");
    assert_eq!(body["data"]["attributes"]["status"], json!(200));
    assert_eq!(body["data"]["attributes"]["code"], Value::Null);
    assert_eq!(body["data"]["attributes"]["health"]["state"], json!("ok"));
    assert_eq!(
        body["data"]["relationships"]["tenantModule"]["data"]["id"],
        json!(install)
    );
    assert_eq!(f.health_rows().await, 0);
    let probe = f.health_calls().pop().unwrap();
    assert!(probe.head.starts_with("GET /health "), "{}", probe.head);
    assert!(probe.header("authorization").is_some(), "the probe is signed");
    assert_eq!(probe.header("kn-access-token"), None, "a health check carries no token");
    assert!(probe.body.is_empty());

    // `"degraded"` is not healthy (the reference took any status string).
    f.module.answer(Answer::ok(r#"{"status": "degraded"}"#));
    let (_, body) = f.check(install).await;
    assert_eq!(body["data"]["attributes"]["healthy"], json!(false), "{body}");
    assert_eq!(body["data"]["attributes"]["code"], json!("MODULE_ANSWER_INVALID"));
    assert_eq!(body["data"]["attributes"]["health"]["consecutiveFailures"], json!(1));
    assert_eq!(
        body["data"]["attributes"]["health"]["state"],
        json!("ok"),
        "one failure does not open"
    );
    assert_eq!(f.probes_queued().await, 0);

    // The second counted failure opens the breaker.
    f.module.answer(failing(503));
    let (_, body) = f.check(install).await;
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["status"], json!(503), "{body}");
    assert_eq!(attributes["code"], json!("MODULE_STATUS"));
    assert_eq!(attributes["health"]["state"], json!("degraded"), "{body}");
    assert!(attributes["health"]["retryAt"].is_string(), "{body}");
    assert_eq!(f.probes_queued().await, 1, "one probe job per open breaker");
    let shown = f.read_install(install).await;
    assert_eq!(shown["health"]["state"], json!("degraded"));
    assert_eq!(shown["health"]["lastFailure"]["code"], json!("MODULE_STATUS"));
    assert_eq!(shown["status"], json!("active"), "degraded is not a status");
    let degraded = audited(&f.h, &f.h.b, "tenant-module.degraded", 1).await;
    assert_eq!(degraded[0]["consecutiveFailures"], json!(2), "{degraded:?}");
    assert_eq!(degraded[0]["moduleId"], json!("acc-health"));

    // A check on demand of an open breaker records nothing more and keeps the probe's schedule.
    let (_, body) = f.check(install).await;
    assert_eq!(
        body["data"]["attributes"]["health"]["consecutiveFailures"],
        json!(2),
        "{body}"
    );
    assert_eq!(f.probes_queued().await, 1);

    // The probe finds the module healthy and closes the breaker.
    f.module.answer(Answer::ok(HEALTHY));
    let mut closed = false;
    for _ in 0..200 {
        if f.health_rows().await == 0 {
            closed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(closed, "the probe never closed the breaker");
    let recovered = audited(&f.h, &f.h.b, "tenant-module.recovered", 1).await;
    assert_eq!(recovered.len(), 1);
    assert_eq!(f.read_install(install).await["health"]["state"], json!("ok"));
    assert_eq!(f.probes_queued().await, 0);
}

/// C29: a `4xx` is an answer, never an outage. C32: a check of an install that is not active is
/// `409 MODULE_NOT_ACTIVE`, an unknown one `404`, and the rate is per install.
#[sqlx::test(migrations = false)]
async fn a_4xx_never_opens_the_breaker_and_a_check_has_its_refusals(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("modules.breaker.failure-threshold", "1"),
        ("modules.health.checks-per-minute", "3"),
    ];
    let f = Fixture::new(pool, connect, &settings).await;
    let version = f.stored(&plain("acc-refusals", "1.0.0")).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;

    // A probe's `4xx` is not healthy, and a probe counts whatever it is (C30); but the breaker's
    // own classifier never counts a call's `4xx` (C29).
    let answered = |status: u16| {
        Ok(kn_egress::Response {
            status: StatusCode::from_u16(status).unwrap(),
            headers: axum::http::HeaderMap::new(),
            body: axum::body::Bytes::new(),
        })
    };
    assert_eq!(health::count(&answered(404)), health::Count::Neutral);
    assert_eq!(health::count(&answered(422)), health::Count::Neutral);
    assert_eq!(
        health::count(&answered(500)),
        health::Count::Failure(health::MODULE_STATUS)
    );

    let (status, body) = f.check(Uuid::now_v7()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let member = f.h.user(&f.h.b, "member@tenant-b.example.com", "Standard User").await;
    let check = json!({"data": {"type": CHECKS, "relationships": {
        "tenantModule": {"data": {"type": INSTALLS, "id": install}}}}});
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, CHECKS),
            &f.h.b,
            Some(member),
            Some(check.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // Another tenant's admin sees no such install.
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.a, CHECKS),
            &f.h.a,
            Some(f.h.a.admin),
            Some(check),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    f.module.answer(Answer::ok(HEALTHY));
    for _ in 0..3 {
        let (status, body) = f.check(install).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = f.check(install).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("RATE_LIMIT_EXCEEDED"), "{body}");

    let (status, _) = f.patch(install, json!({"enabled": false}), false).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = f.check(install).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("MODULE_NOT_ACTIVE"), "{body}");
}

fn policy(threshold: u32, open: u64, max_open: u64) -> Breaker {
    Breaker {
        threshold,
        open: Duration::from_secs(open),
        max_open: Duration::from_secs(max_open),
        connect: Duration::from_secs(1),
        timeout: Duration::from_secs(1),
        checks_per_minute: 12,
    }
}

/// C28, C30: two replicas share one breaker (the row), a failed probe doubles the wait up to the
/// maximum, a stale probe changes nothing, and disable clears the row.
#[sqlx::test(migrations = false)]
async fn two_replicas_share_one_breaker_and_the_probe_backs_off_to_the_maximum(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f.stored(&plain("acc-breaker", "1.0.0")).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    let scope = f.h.scope(&f.h.b).await;
    let policy = policy(3, 5, 30);

    // Two "replicas": two transactions on two connections, one row.
    let mut first =
        f.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        health::failure(&mut first, install, "TIMEOUT", &policy).await.unwrap(),
        Change::None
    );
    first.commit().await.unwrap();
    let mut second =
        f.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        health::failure(&mut second, install, "TIMEOUT", &policy).await.unwrap(),
        Change::None
    );
    let row = health::read(&mut second, install).await.unwrap().unwrap();
    assert_eq!((row.consecutive_failures, row.is_open()), (2, false));
    second.commit().await.unwrap();

    // A success resets a closed breaker's failures; on a healthy install it deletes nothing.
    let mut tx =
        f.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    health::success(&mut tx, install).await.unwrap();
    assert!(health::read(&mut tx, install).await.unwrap().is_none());
    health::success(&mut tx, install).await.unwrap();

    let mut opened = None;
    for n in 1..=3 {
        let change = health::failure(&mut tx, install, "UNREACHABLE", &policy).await.unwrap();
        if n < 3 {
            assert_eq!(change, Change::None, "failure {n}");
        } else {
            opened = Some(change);
        }
    }
    let Some(Change::Opened { probe, delay, failures }) = opened else {
        panic!("the third failure opens: {opened:?}");
    };
    assert_eq!((delay, failures), (Duration::from_secs(5), 3));
    // A further failure of an open breaker opens nothing again.
    assert_eq!(
        health::failure(&mut tx, install, "UNREACHABLE", &policy).await.unwrap(),
        Change::None
    );
    // A success never closes an open breaker: only its probe does.
    health::success(&mut tx, install).await.unwrap();
    assert!(health::read(&mut tx, install).await.unwrap().unwrap().is_open());

    let mut current = probe;
    for expected in [10, 20, 30, 30] {
        let change = health::backoff(&mut tx, install, current, "TIMEOUT", &policy)
            .await
            .unwrap();
        let Change::Backoff { probe: next, delay } = change else {
            panic!("an open breaker backs off: {change:?}");
        };
        assert_eq!(delay, Duration::from_secs(expected));
        assert_ne!(next, current);
        current = next;
    }
    // The first probe's job is stale now: it neither backs off nor closes.
    assert_eq!(
        health::backoff(&mut tx, install, probe, "TIMEOUT", &policy)
            .await
            .unwrap(),
        Change::None
    );
    assert_eq!(
        health::close(&mut tx, install, Some(probe)).await.unwrap(),
        Change::None
    );
    assert!(health::read(&mut tx, install).await.unwrap().is_some());
    assert_eq!(
        health::close(&mut tx, install, Some(current)).await.unwrap(),
        Change::Recovered
    );
    assert!(health::read(&mut tx, install).await.unwrap().is_none());

    // Disable clears the row (C30): a new start is closed.
    health::failure(&mut tx, install, "TIMEOUT", &policy).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(f.health_rows().await, 1);
    let (status, _) = f.patch(install, json!({"enabled": false}), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.health_rows().await, 0);
}

/// C33: each module call setting, with its range, default and guard.
#[sqlx::test(migrations = false)]
async fn module_call_settings_definitions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut admin = f.h.tdb.admin().await;
    let rows: Vec<(String, Value, Value, bool)> = sqlx::query_as(
        "SELECT key, schema, default_value, guard FROM setting_definition WHERE key LIKE 'modules.%' ORDER BY key",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for (key, min, max, default) in [
        ("modules.actions.max-response-bytes", 1024, 4_194_304, 1_048_576),
        ("modules.breaker.failure-threshold", 1, 100, 5),
        ("modules.breaker.max-open-seconds", 30, 86_400, 300),
        ("modules.breaker.open-seconds", 5, 3600, 30),
        ("modules.calls.connect-timeout-ms", 500, 10_000, 2000),
        ("modules.credential-reads.max-per-minute", 1, 6000, 60),
        ("modules.health.checks-per-minute", 1, 600, 12),
        ("modules.health.timeout-ms", 500, 10_000, 2000),
        ("modules.settings.max-bytes", 1024, 262_144, 16_384),
        ("modules.tasks.max-duration-seconds", 60, 604_800, 86_400),
        ("modules.tasks.max-pending-per-install", 1, 100_000, 1000),
    ] {
        let (_, schema, stored, guard) = rows
            .iter()
            .find(|(k, ..)| k == key)
            .unwrap_or_else(|| panic!("{key} is not defined"));
        assert_eq!(schema["minimum"], json!(min), "{key}");
        assert_eq!(schema["maximum"], json!(max), "{key}");
        assert_eq!(stored, &json!(default), "{key}");
        assert!(guard, "{key} is a guard setting");
    }
}
