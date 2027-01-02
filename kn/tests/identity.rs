//! kn-identity's tenant sign-in pages on two all-in-one replicas (spec p5/02).
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::time::Duration;

use common::{CHALLENGE, CLIENT, Client, REDIRECT, SLUG, Serve};
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

/// The sign-in page `client`'s replica renders for an authorization request of the seeded SPA
/// client: the authorize redirect, then the login page, both asked of that replica. A `503`
/// ("Sign-in is temporarily unavailable": the page fails closed when its sign-in data read from
/// core fails, which a loaded CI node's core-call timeout reaches) is asked again, as a person
/// would; it renders no label, so it never stands in for a stale one.
async fn sign_in_page(client: &Client) -> String {
    let authorize = Client::issuer_path(&format!(
        "/oauth2/authorize?{}",
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("response_type", "code"),
                ("client_id", CLIENT),
                ("redirect_uri", REDIRECT),
                ("scope", "openid profile email"),
                ("state", "s1"),
                ("nonce", "n1"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
            ])
            .finish()
    ));
    let started = client.get_when_ready(&authorize, &[]).await;
    assert_eq!(started.status, 302, "{}", started.body);
    // The redirect names the shared issuer's origin; the path is asked of this replica.
    let location = started.location.as_deref().unwrap();
    let login = &location[location.find("/auth/").expect("a login path under the issuer")..];
    let page = client.get_when_ready(login, &started.cookies).await;
    assert_eq!(page.status, 200, "{}", page.body);
    page.body
}

/// Spec p5/02 R3, C7: kn-identity reads the sign-in data from core on every render, with no
/// cache, so a method's new label shows at the next render on every replica. Two `kn serve`
/// replicas on one database, each asked directly, both show it at once: no retry, no wait.
#[sqlx::test(migrations = false)]
async fn a_label_change_shows_on_both_replicas(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = common::database_url(&tdb);
    let nats = NatsServer::start();
    assert!(common::migrate(&url, &nats).status.success());
    let port = common::free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let mut first = Serve::start(&url, &nats, port, "warn");
    first.wait_ready(port);
    let other_port = common::free_port();
    let mut second = Serve::start_with_issuer(&url, &nats, other_port, port, "warn");
    second.wait_ready(other_port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    let replicas = [Client::new(port), Client::new(other_port)];

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let base = format!("{}/{SLUG}/api/auth-methods", common::origin(port));
    let listed = http
        .get(format!("{base}?filter[name][eq]=password"))
        .bearer_auth(&access)
        .header("accept", "application/vnd.api+json")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let listed: Value = serde_json::from_str(&listed).unwrap_or_else(|_| panic!("{listed}"));
    let id = listed["data"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["attributes"]["name"] == "password"))
        .and_then(|row| row["id"].as_str())
        .unwrap_or_else(|| panic!("the seeded password method: {listed}"))
        .to_owned();

    for label in ["Work password one", "Work password two"] {
        let patched = http
            .patch(format!("{base}/{id}"))
            .bearer_auth(&access)
            .header("accept", "application/vnd.api+json")
            .header("content-type", "application/vnd.api+json")
            .body(json!({"data":{"type":"auth-methods","id":id,"attributes":{"label":label}}}).to_string())
            .send()
            .await
            .unwrap();
        let status = patched.status();
        assert_eq!(status, 200, "{}", patched.text().await.unwrap());
        for (n, replica) in replicas.iter().enumerate() {
            let page = sign_in_page(replica).await;
            assert!(
                page.contains(&format!("aria-label=\"{label}\"")),
                "replica {n} shows the label {label:?} at its next render"
            );
        }
    }
    second.stop();
    first.stop();
}

/// Kn-dev spec p5/08 C24: core runs kn-identity's `kn-identity.authorization.retention` as a
/// signed native call to kn-identity's module routes on the loopback listener
/// (`KN_NATIVE_MODULE_URLS`, which `kn serve` sets), with nothing to configure. Run now on the
/// seeded row ends `SUCCEEDED` with the sweep's output: dry-run (the default) matches the grant
/// that expired before the 30-day window and deletes nothing.
#[sqlx::test(migrations = false)]
async fn core_runs_identity_retention_as_a_native_job(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = common::database_url(&tdb);
    let nats = NatsServer::start();
    assert!(common::migrate(&url, &nats).status.success());
    let port = common::free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    // The module issuer (spec p4/02 C8): blank, core signs no native job call (spec p4/07 C15),
    // and kn-identity verifies none. Seeded before serve starts, so core and kn-identity both hold
    // it once ready; written after, kn-identity could refuse the run's first attempt (`503`) before
    // the broadcast reaches it, and the type's retry comes back only after 60 s.
    common::seed_platform_setting(&tdb, "platform.public-base-url", &json!(common::origin(port))).await;
    let serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    let me = client.get_as(&access, &format!("/{SLUG}/api/me")).await;
    assert_eq!(me.status, 200, "{}", me.body);
    let principal: Value = serde_json::from_str(&me.body).unwrap();
    let tenant = common::decode_wire_id("tnt", &principal["data"]["relationships"]["tenant"]["data"]["id"]);
    let user = common::decode_wire_id("usr", &principal["data"]["id"]);

    // One grant that expired 100 days ago, one that expired 10 days ago (inside the window).
    let mut inserted = Vec::new();
    for days in [100, 10] {
        let id = uuid::Uuid::now_v7();
        inserted.push(id);
        // Bound to the user's root assignment, as every grant is (kn-dev spec p9/02 R18).
        let done = sqlx::query(
            "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
             updated_at, grant_type, org_assignment_id, org_node_id, bound_at) \
             SELECT $1, $2, $3, 'retention-test', '{openid}', now() - make_interval(days => $4 + 1), \
             now() - make_interval(days => $4), now(), 'authorization_code', a.id, a.org_node_id, now() \
             FROM public.org_assignment a WHERE a.tenant_id = $2 AND a.user_id = $3 AND a.org_node_id = $2",
        )
        .bind(id)
        .bind(tenant)
        .bind(user)
        .bind(days)
        .execute(&mut tdb.admin().await)
        .await
        .unwrap();
        assert_eq!(done.rows_affected(), 1, "the user's root assignment");
    }

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let base = format!("{}/{SLUG}", common::origin(port));
    let post = async |path: &str, body: Value| -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let response = http
                .post(format!("{base}{path}"))
                .bearer_auth(&access)
                .header("accept", "application/vnd.api+json")
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string())
                .send()
                .await
                .unwrap();
            let status = response.status();
            let text = response.text().await.unwrap();
            if status == 503 && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            assert_eq!(status, 201, "{path}: {text}");
            return serde_json::from_str(&text).unwrap();
        }
    };
    let jobs = client
        .get_as(
            &access,
            &format!("/{SLUG}/api/scheduled-jobs?filter%5Bname%5D=authorization-retention"),
        )
        .await;
    assert_eq!(jobs.status, 200, "{}", jobs.body);
    let jobs: Value = serde_json::from_str(&jobs.body).unwrap();
    let job = &jobs["data"][0];
    assert_eq!(
        job["attributes"]["jobType"], "kn-identity.authorization.retention",
        "{jobs}"
    );
    let queued = post(
        "/api/job-runs",
        json!({"data":{"type":"job-runs","attributes":{},"relationships":{
            "scheduledJob":{"data":{"type":"scheduled-jobs","id":job["id"]}}}}}),
    )
    .await;
    let run = queued["data"]["id"].as_str().unwrap().to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let attributes = loop {
        let read = client.get_as(&access, &format!("/{SLUG}/api/job-runs/{run}")).await;
        assert_eq!(read.status, 200, "{}", read.body);
        let read: Value = serde_json::from_str(&read.body).unwrap();
        let attributes = read["data"]["attributes"].clone();
        if ["SUCCEEDED", "FAILED", "SKIPPED", "CANCELLED"].contains(&attributes["status"].as_str().unwrap_or("")) {
            break attributes;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run did not finish: {attributes}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(attributes["status"], "SUCCEEDED", "{attributes}");
    let output = &attributes["output"];
    assert_eq!(output["dryRun"], true, "{output}");
    assert_eq!(output["matched"], 1, "{output}");
    assert_eq!(output["deleted"], 0, "{output}");
    assert_eq!(output["remaining"], false, "{output}");
    assert!(output["cutoff"].is_string(), "{output}");

    let (kept,): (i64,) = sqlx::query_as("SELECT count(*) FROM identity.grant WHERE id = ANY($1)")
        .bind(&inserted)
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(kept, 2, "a dry run deletes nothing");
    serve.stop();
}

/// Spec ops/dev-quickstart C3, C4 on the whole `kn`: `kn bootstrap` with the platform's address and
/// a local password is all the setup there is. The shell's own callback at that address signs in
/// with that password and no forced change, and no origin was added to `identity.clients`. The same
/// callback at another origin is refused.
#[sqlx::test(migrations = false)]
async fn a_fresh_install_signs_in_with_only_the_public_base_url(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = common::database_url(&tdb);
    let nats = NatsServer::start();
    assert!(common::migrate(&url, &nats).status.success());
    let port = common::free_port();
    let origin = common::origin(port);
    let bootstrapped = common::kn()
        .arg("bootstrap")
        .env("DATABASE_URL", &url)
        .env("KELTA_AUTH_ISSUER_URI", common::issuer_base(port))
        .env("KN_BOOTSTRAP_TENANT_SLUG", SLUG)
        .env("KN_BOOTSTRAP_TENANT_NAME", "Acme")
        .env("KN_BOOTSTRAP_ADMIN_EMAIL", common::ADMIN_EMAIL)
        .env("KELTA_BOOTSTRAP_ADMIN_PASSWORD", common::ADMIN_PASSWORD)
        .env("KN_BOOTSTRAP_LOCAL_PASSWORD", "true")
        .env("KN_BOOTSTRAP_APP_URL", &origin)
        .output()
        .unwrap();
    assert!(
        bootstrapped.status.success(),
        "{}",
        String::from_utf8_lossy(&bootstrapped.stderr)
    );
    let mut serve = Serve::start(&url, &nats, port, "warn");
    serve.wait_ready(port);
    let client = Client::new(port);
    let (access, claims) = client.sign_in_at(&format!("{origin}/{SLUG}/auth/callback")).await;
    assert_eq!(claims["iss"], format!("{}/{SLUG}", common::issuer_base(port)));
    let me = client.get_as(&access, &format!("/{SLUG}/api/me")).await;
    assert_eq!(me.status, 200, "{}", me.body);

    let elsewhere = Client::issuer_path(&format!(
        "/oauth2/authorize?{}",
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("response_type", "code"),
                ("client_id", CLIENT),
                ("redirect_uri", "http://localhost:1/acme/auth/callback"),
                ("scope", "openid"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
            ])
            .finish()
    ));
    let refused = client.get_when_ready(&elsewhere, &[]).await;
    assert_eq!((refused.status, refused.location), (400, None), "{}", refused.body);
    serve.stop();
}
