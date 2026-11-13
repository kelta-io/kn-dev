//! The real `kn` binary as a child process: `kn migrate` is the all-in-one schema, stream and
//! bucket writer, and `kn serve` stays not ready, naming `kn migrate`, until it has run (spec
//! p1/02, C15, C16, R16; spec p1/05, C15; spec p1/09a), `KN_REVOCATIONS` included (spec p1/09b,
//! C10). `kn bootstrap` is kn-identity's (spec p1/09a → Bootstrap); kn-identity tests what it
//! does, these tests that `kn` wires it. Compose runs the same two commands as the `kn-migrate`
//! and `kn` services. The operator commands `kn outbox dead` and `kn streams sync` are kn-core's,
//! run as `kn` (spec p1/05, C12, C15, C23); kn-core tests what they do, these tests that `kn`
//! wires them. kn-identity's own outbox and relay run in `kn serve` next to core's: a revocation
//! reaches `KN_REVOCATIONS` (spec p1/09b, C18), and the edge in front of them refuses the revoked
//! token (spec p1/10 → Revocation view). Serve also waits for the distribution's module seed in the
//! platform registry (spec p4/01 C23). Every request goes through the edge on `SERVER_PORT`.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::process::Output;
use std::time::{Duration, Instant};

use common::{Client, HASH_KEY, Serve, database_url, free_port, kn, migrate, status, wait_for};
use kn_db::migrate::check_schema;
use kn_db::testing::TestDatabase;
use kn_nats::buckets::KN_REVOCATIONS;
use kn_nats::testing::NatsServer;
use kn_service::Service;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[sqlx::test(migrations = false)]
async fn migrate_needs_only_database_and_nats_values_and_reaches_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    for run in ["first", "second"] {
        let Output { status, stdout, .. } = migrate(&url, &nats);
        let stdout = String::from_utf8_lossy(&stdout);
        assert!(status.success(), "{run} run: {status}\n{stdout}");
        // Logs go to stderr: stdout is the steps' JSON-lines report only (spec p1/03).
        assert!(
            stdout.lines().all(|line| line.starts_with("{\"kind\":")),
            "{run} run printed a non-report line:\n{stdout}"
        );
        assert!(
            stdout.lines().last().is_some_and(|line| line.contains("\"summary\"")),
            "{run} run: no summary line:\n{stdout}"
        );
    }
    for set in kn::migrations() {
        check_schema(&tdb.db(), &set, kn::MIGRATE_COMMAND).await.unwrap();
    }
}

#[sqlx::test(migrations = false)]
async fn serve_names_kn_migrate_until_migrated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let port = free_port();
    let mut serve = Serve::start(&url, &nats, port, "warn");

    // Core's check names every core migration from 0001 (more with each kn-core release);
    // identity's has only two, so `0003` picks core's line.
    let behind = "schema behind: run `kn migrate` (missing 0001, 0002, 0003,";
    serve.wait_for_log("a schema check failure", Duration::from_secs(10), |lines| {
        lines.iter().any(|line| line.contains(behind))
    });
    // The edge's public listener answers spec p1/01's health routes before readiness.
    wait_for("the listener", Duration::from_secs(10), || {
        status(port, "/actuator/health/liveness") == Some(200)
    });
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));

    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    // Spec p4/07 D7: a process reads the registry's distribution modules once, at start. This one
    // started on an empty schema, so kn-notify's version is outside what it loaded: its `module
    // registry seed` names the restart, and it stays unready until then.
    serve.wait_for_log("the restart notice", Duration::from_secs(90), |lines| {
        lines
            .iter()
            .any(|line| line.contains("restart it once `kn migrate` has run"))
    });
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));
    serve.stop();
    let serve = Serve::start(&url, &nats, port, "warn");
    wait_for(
        "readiness after kn migrate and a restart",
        Duration::from_secs(90),
        || status(port, "/actuator/health/readiness") == Some(200),
    );
    serve.stop();
}

/// Spec p4/01 C23: `kn serve` is not ready while a version of the distribution's module seed is
/// missing from the platform registry. Core's startup task `module registry seed` names
/// `kn migrate`, and a rerun of `kn migrate` registers the version again.
#[sqlx::test(migrations = false)]
async fn serve_waits_for_the_module_seed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let mut admin = tdb.admin().await;
    let removed = sqlx::query("DELETE FROM module_version WHERE module_id = 'kn-shell'")
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(removed.rows_affected(), 1, "the seed registers kn-shell once");

    let port = free_port();
    let mut serve = Serve::start(&url, &nats, port, "info");
    let behind = "module registry behind: run `kn migrate` (module kn-shell ";
    serve.wait_for_log("the module seed check failure", Duration::from_secs(60), |lines| {
        lines
            .iter()
            .any(|line| line.contains(kn_core::module_seed::SEED_TASK) && line.contains(behind))
    });
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));

    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    wait_for("readiness once the seed is stored", Duration::from_secs(90), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    serve.stop();
}

/// `kn outbox dead` reads only the `DATABASE_*` values: `list` prints the header of the empty
/// dead tables (core's and kn-identity's), an unknown id exits `1`, kn-identity's and kn-edge's
/// declared `KN_*` values are accepted while an undeclared one exits `78`, and no `DATABASE_URL`
/// exits `78`.
#[sqlx::test(migrations = false)]
async fn outbox_dead_needs_only_database_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let dead = |args: &[&str]| {
        kn().args(["outbox", "dead"])
            .args(args)
            .env("DATABASE_URL", &url)
            .output()
            .unwrap()
    };

    let Output { status, stdout, stderr } = dead(&["list"]);
    assert!(status.success(), "{status}\n{}", String::from_utf8_lossy(&stderr));
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "id\tschema\tqueue\ttenant\tsubject\tbytes\tdead_at\treason\n"
    );

    let id = "019a3f6e-0000-7000-8000-000000000001";
    let Output { status, stdout, .. } = dead(&["discard", id]);
    assert_eq!(status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&stdout), format!("no dead row {id}\n"));

    // In the `kn` container, which also holds kn-identity's and the edge's `KN_*` values
    // (`kn::DECLARED_VARS`): accepted, while an undeclared `KN_*` name is still refused.
    let in_kn_container = kn()
        .args(["outbox", "dead", "list"])
        .env("DATABASE_URL", &url)
        .env("KN_IDENTITY_HASH_KEY", HASH_KEY)
        .env(
            "KN_EDGE_ASSERTION_SIGNING_KEY_FILE",
            "/run/secrets/kn_edge_assertion_signing_key",
        )
        .env("KN_SHELL_URL", "http://kn-shell:8080")
        .output()
        .unwrap();
    assert!(
        in_kn_container.status.success(),
        "{}\n{}",
        in_kn_container.status,
        String::from_utf8_lossy(&in_kn_container.stderr)
    );
    let undeclared = kn()
        .args(["outbox", "dead", "list"])
        .env("DATABASE_URL", &url)
        .env("KN_NOT_A_VARIABLE", "x")
        .output()
        .unwrap();
    assert_eq!(undeclared.status.code(), Some(78));

    let unconfigured = kn().args(["outbox", "dead", "list"]).output().unwrap();
    assert_eq!(unconfigured.status.code(), Some(78));
}

/// `kn streams sync` reads the `NATS_*` values, and the `DATABASE_*` values for the stream
/// settings (the defaults here: the database has no settings tables yet), and connects as `kn`
/// (C23): it creates the missing streams, then finds them unchanged. No `NATS_URL` exits `78`.
#[sqlx::test(migrations = false)]
async fn streams_sync_connects_as_kn(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    for outcome in ["Created", "Unchanged"] {
        let Output { status, stdout, stderr } = kn()
            .args(["streams", "sync"])
            .env("DATABASE_URL", &url)
            .env("NATS_URL", nats.url())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&stdout);
        assert!(status.success(), "{status}\n{}", String::from_utf8_lossy(&stderr));
        assert!(
            stdout.contains(&format!("{outcome}(\"KELTA_RECORDS\")"))
                && stdout.lines().all(|line| line.starts_with(outcome)),
            "expected every stream {outcome}:\n{stdout}"
        );
    }
    wait_for("both kn connections to close", Duration::from_secs(5), || {
        nats.monitor_get("/connz?state=closed")
            .is_ok_and(|connz| connz.matches("\"name\": \"kn\"").count() == 2)
    });

    let unconfigured = kn()
        .args(["streams", "sync"])
        .env("DATABASE_URL", &url)
        .output()
        .unwrap();
    assert_eq!(unconfigured.status.code(), Some(78));
}

/// `kn bootstrap` runs kn-identity's bootstrap as `kn`: it provisions the tenant and grants its
/// admin once, a rerun changes nothing, the password reaches neither stdout nor stderr, and no
/// config exits `78`.
#[sqlx::test(migrations = false)]
async fn bootstrap_provisions_once_and_prints_no_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let password = "kn-wiring-correct-horse-battery-0123";
    let bootstrap = || {
        kn().arg("bootstrap")
            .env("DATABASE_URL", &url)
            .env("KELTA_AUTH_ISSUER_URI", "https://auth.example.test")
            .env("KN_BOOTSTRAP_TENANT_SLUG", "acme")
            .env("KN_BOOTSTRAP_TENANT_NAME", "Acme")
            .env("KN_BOOTSTRAP_ADMIN_EMAIL", "admin@example.test")
            .env("KELTA_BOOTSTRAP_ADMIN_PASSWORD", password)
            .env("KN_EDGE_UPSTREAM_POOL_MAX", "16")
            .env("KN_SHELL_URL", "http://kn-shell:8080")
            .output()
            .unwrap()
    };
    for (run, provisioned) in [("first", true), ("second", false)] {
        let Output { status, stdout, stderr } = bootstrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
        assert!(status.success(), "{run} run: {status}\n{stderr}");
        assert!(stdout.is_empty(), "{run} run printed to stdout:\n{stdout}");
        assert!(!stderr.contains(password), "{run} run printed the password");
        assert!(
            stderr.contains(&format!("provisioned={provisioned}"))
                || stderr.contains(&format!("\"provisioned\":{provisioned}")),
            "{run} run: expected provisioned={provisioned}:\n{stderr}"
        );
    }

    let undeclared = kn()
        .arg("bootstrap")
        .env("DATABASE_URL", &url)
        .env("KN_UNDECLARED_TEST", "must-never-appear")
        .output()
        .unwrap();
    assert_eq!(undeclared.status.code(), Some(78));
    assert!(!String::from_utf8_lossy(&undeclared.stderr).contains("must-never-appear"));

    let unconfigured = kn().arg("bootstrap").env("DATABASE_URL", &url).output().unwrap();
    assert_eq!(unconfigured.status.code(), Some(78));
}

/// Spec p1/09b C10 (finding 4): kn-identity's relay has nowhere to put its markers without
/// `KN_REVOCATIONS`, so `kn serve` stays not ready while the bucket is missing, with the schema
/// at head and every other stream and bucket present: every other startup task finishes, the
/// revocations check keeps failing and names `kn migrate`, and readiness answers `503`. Once
/// `kn migrate` provisions the bucket again, serve is ready without a restart. The edge's
/// revocation view needs the bucket too (spec p1/10 → Startup, task 6), and so does core's
/// realtime revocation view (spec p2/02 C20), so both wait with it.
#[sqlx::test(migrations = false)]
async fn missing_revocations_bucket_is_not_ready(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let client = kn_nats::Nats::connect(&nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    client.wait_connected(Duration::from_secs(10)).await.unwrap();
    client.jetstream().delete_key_value(KN_REVOCATIONS.name).await.unwrap();

    let port = free_port();
    // Every startup task of the process but the three that need the bucket.
    let others = {
        let config = kn::config_from(common::serve_vars(&url, &nats, port)).unwrap();
        let listeners = kn::Listeners {
            loopback: kn::serve::LOOPBACK,
            public: kn_edge::bind("127.0.0.1:0".parse().unwrap()).unwrap(),
            health: None,
        };
        let tasks: Vec<&str> = kn::services(&config, listeners)
            .unwrap()
            .iter()
            .flat_map(Service::startup_task_names)
            .collect();
        for check in [
            kn_identity::wiring::REVOCATIONS_CHECK,
            kn_edge_core::startup::REVOCATION_VIEW,
            // kn-core's socket hub (core-realtime) names its task without a public constant.
            "realtime revocation view",
        ] {
            assert_eq!(tasks.iter().filter(|t| **t == check).count(), 1, "{tasks:?}");
        }
        tasks.len() - 3
    };
    let mut serve = Serve::start(&url, &nats, port, "info");
    let field = |line: &str, name: &str| -> Option<String> {
        let json: Value = serde_json::from_str(line).ok()?;
        let fields = json.get("fields").unwrap_or(&json);
        fields.get(name)?.as_str().map(str::to_owned)
    };
    serve.wait_for_log(
        "every other startup task done, the revocations check failed twice",
        Duration::from_secs(60),
        |lines| {
            let done = lines
                .iter()
                .filter(|l| field(l, "message").as_deref() == Some("startup task done"))
                .count();
            let failed = lines
                .iter()
                .filter(|l| {
                    field(l, "message").as_deref() == Some("startup task failed")
                        && field(l, "task").as_deref() == Some(kn_identity::wiring::REVOCATIONS_CHECK)
                })
                .collect::<Vec<_>>();
            done == others
                && failed.len() >= 2
                && failed.iter().all(|l| {
                    field(l, "error").is_some_and(|e| e.contains("KN_REVOCATIONS") && e.contains("run `kn migrate`"))
                })
        },
    );
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));

    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    wait_for("readiness once KN_REVOCATIONS exists", Duration::from_secs(90), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    serve.stop();
}

/// Spec p1/09b C18 (finding 4) in the all-in-one binary: a revoked grant's access token gets its
/// marker at `$KV.KN_REVOCATIONS.j.<jti>` through kn-identity's own outbox and relay, which `kn
/// serve` runs next to core's. The admin gets first access by claim link (Q9), signs in with the
/// code flow and revokes the access token at `/oauth2/revoke`, all through the edge; the marker
/// arrives with spec 10's values, kn-identity's outbox drains with no dead row, and the edge's
/// revocation view then refuses the token (spec p1/10 → Revocation view).
#[sqlx::test(migrations = false)]
async fn identity_markers_are_relayed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);

    let mut serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, claims) = client.sign_in().await;
    let jti = claims["jti"].as_str().unwrap().to_owned();
    let me = format!("/{}/api/me", common::SLUG);
    let answer = client.get_as(&access, &me).await;
    assert_eq!(
        answer.status,
        200,
        "{}; authorization audit: {:?}",
        answer.body,
        serve.authorization_diagnostics()
    );

    // Revocation ends the grant; kn-identity's relay publishes the access token's marker.
    let revoked = client
        .send(
            "POST",
            &Client::issuer_path("/oauth2/revoke"),
            &[],
            Some(&[("client_id", common::CLIENT), ("token", &access)]),
        )
        .await;
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    let nats_client = kn_nats::Nats::connect(&nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    nats_client.wait_connected(Duration::from_secs(10)).await.unwrap();
    let bucket = nats_client
        .jetstream()
        .get_key_value(KN_REVOCATIONS.name)
        .await
        .unwrap();
    let key = format!("j.{jti}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let marker = loop {
        if let Some(value) = bucket.get(&key).await.unwrap() {
            break serde_json::from_slice::<Value>(&value).unwrap();
        }
        assert!(Instant::now() < deadline, "no marker at {key}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let exp_ms = claims["exp"].as_i64().unwrap() * 1000;
    assert!(
        (marker["expiresAtMs"].as_i64().unwrap() - (exp_ms + 120_000)).abs() < 1000,
        "{marker}"
    );
    assert!(marker["revokedAtMs"].as_i64().is_some(), "{marker}");

    // kn-identity's own outbox (schema `identity`) drained, with no dead row.
    let mut admin = tdb.admin().await;
    for (table, sql) in [
        ("identity.outbox", "SELECT count(*) FROM identity.outbox"),
        ("identity.outbox_dead", "SELECT count(*) FROM identity.outbox_dead"),
    ] {
        let rows: i64 = sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap();
        assert_eq!(rows, 0, "{table}");
    }

    // The edge's view follows the bucket: the revoked token no longer reaches core.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let answer = client.get_as(&access, &me).await;
        if answer.status == 401 {
            break;
        }
        assert_eq!(answer.status, 200, "{}", answer.body);
        assert!(Instant::now() < deadline, "the edge still lets the revoked token in");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    serve.stop();
}
