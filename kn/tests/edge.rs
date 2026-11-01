//! The edge in `kn serve` (spec p1/10): the real edge, core, identity and database in one
//! process. A user's access token, sent to the edge's public listener, reaches core as that user
//! (C7, spec 09a review decision 2): the edge verifies the token, reads the principal, checks the
//! route, strips the client's identity headers and signs `Kn-Assertion` with the key core trusts.
//! The real server runs on every CI run with the lockfile `kn` resolves (M1).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use common::{Client, Serve, database_url, free_port, migrate};
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use kn_service::assertion::testing::TestSigner;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

/// C7, M1: the admin's access token reaches core's `/api/me/identity` as the admin. A
/// `Kn-Assertion` the client sends along (signed by a key nobody trusts, for another user) is
/// stripped: core sees the edge's assertion only. Without a token the edge answers `401` itself.
#[sqlx::test(migrations = false)]
async fn a_request_through_the_edge_reaches_core_as_the_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let tenant: Uuid = sqlx::query_scalar::<_, String>("SELECT id::text FROM tenant WHERE slug = $1")
        .bind(common::SLUG)
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap()
        .parse()
        .unwrap();

    let serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, claims) = client.sign_in().await;
    let user = claims["sub"].as_str().unwrap().to_owned();
    let me = format!("/{}/api/me/identity", common::SLUG);

    let answer = client.get_as(&access, &me).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let caller = |body: &str| serde_json::from_str::<Value>(body).unwrap()["userId"].clone();
    assert_eq!(caller(&answer.body), user.as_str(), "core sees another caller");

    // A forged assertion for another user, with the token: stripped, so the answer is the same.
    let forged = TestSigner::new().for_request(kn_core::AUDIENCE, tenant, Some(Uuid::now_v7()), "GET", &me);
    let bearer = format!("Bearer {access}");
    let answer = client
        .send_with(
            "GET",
            &me,
            &[("authorization", &bearer), ("kn-assertion", &forged)],
            &[],
            None,
        )
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(caller(&answer.body), user.as_str(), "the forged assertion reached core");

    // The forged assertion alone: the edge needs a credential on core's API route.
    let answer = client
        .send_with("GET", &me, &[("kn-assertion", &forged)], &[], None)
        .await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    serve.stop();
}
