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
/// client: the authorize redirect, then the login page, both asked of that replica.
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
    let started = client.send("GET", &authorize, &[], None).await;
    assert_eq!(started.status, 302, "{}", started.body);
    // The redirect names the shared issuer's origin; the path is asked of this replica.
    let location = started.location.as_deref().unwrap();
    let login = &location[location.find("/auth/").expect("a login path under the issuer")..];
    let page = client.send("GET", login, &started.cookies, None).await;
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
    let first = Serve::start(&url, &nats, port, "warn");
    common::wait_for("first replica readiness", Duration::from_secs(90), || {
        common::status(port, "/actuator/health/readiness") == Some(200)
    });
    let other_port = common::free_port();
    let second = Serve::start_with_issuer(&url, &nats, other_port, port, "warn");
    common::wait_for("second replica readiness", Duration::from_secs(90), || {
        common::status(other_port, "/actuator/health/readiness") == Some(200)
    });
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
