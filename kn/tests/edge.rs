//! The edge in `kn serve` (spec p1/10): the real edge, core, identity and database in one
//! process. A user's access token, sent to the edge's public listener, reaches core as that user
//! (C7, spec 09a review decision 2): the edge verifies the token, reads the principal, checks the
//! route, strips the client's identity headers and signs `Kn-Assertion` with the key core trusts.
//! The real server runs on every CI run with the lockfile `kn` resolves (M1).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use common::{Client, Serve, database_url, free_port, migrate};
use futures_util::{SinkExt as _, StreamExt as _};
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use kn_service::assertion::testing::TestSigner;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _, http::HeaderValue};
use uuid::Uuid;

/// C7, M1: the admin's access token reaches core's `/api/me` as the admin. A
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

    let mut serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, claims) = client.sign_in().await;
    let user: Uuid = claims["sub"].as_str().unwrap().parse().unwrap();
    let me = format!("/{}/api/me", common::SLUG);

    let answer = client.get_as(&access, &me).await;
    assert_eq!(
        answer.status,
        200,
        "{}; authorization audit: {:?}",
        answer.body,
        serve.authorization_diagnostics()
    );
    let caller =
        |body: &str| common::decode_wire_id("usr", &serde_json::from_str::<Value>(body).unwrap()["data"]["id"]);
    assert_eq!(caller(&answer.body), user, "core sees another caller");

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
    assert_eq!(caller(&answer.body), user, "the forged assertion reached core");

    // The forged assertion alone: the edge needs a credential on core's API route.
    let answer = client
        .send_with("GET", &me, &[("kn-assertion", &forged)], &[], None)
        .await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    serve.stop();
}

/// Spec p2/02 C1, E2, E9, C20: a browser's handshake (the token as the subprotocol entry
/// `kn.bearer.<token>` beside `kn.realtime.v1`) through the edge in `kn serve` reaches core's
/// socket on the loopback listener as the user: core selects `kn.realtime.v1`, answers a subscribe
/// of a collection the admin may list, and answers an unknown message with its error.
#[sqlx::test(migrations = false)]
async fn a_socket_through_the_edge_reaches_core_as_the_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let port = free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let serve = Serve::ready(&url, &nats, port);
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;

    let socket_url = format!("ws://127.0.0.1:{port}/{}/ws/realtime", common::SLUG);
    let mut request = socket_url.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
        "sec-websocket-protocol",
        HeaderValue::from_str(&format!("kn.realtime.v1, kn.bearer.{access}")).unwrap(),
    );
    let (mut socket, response) = tokio_tungstenite::connect_async(request).await.unwrap();
    assert_eq!(response.status(), 101);
    assert_eq!(
        response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok()),
        Some("kn.realtime.v1")
    );

    socket
        .send(Message::text(r#"{"type":"subscribe","collection":"users"}"#))
        .await
        .unwrap();
    let reply = read_json(&mut socket).await;
    assert_eq!(reply, serde_json::json!({"type": "subscribed", "collection": "users"}));

    socket.send(Message::text(r#"{"type":"presence.join"}"#)).await.unwrap();
    let reply = read_json(&mut socket).await;
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["code"], "UNKNOWN_TYPE");

    // Without a credential the edge refuses the handshake before the upgrade.
    let mut bare = socket_url.as_str().into_client_request().unwrap();
    bare.headers_mut()
        .insert("sec-websocket-protocol", HeaderValue::from_static("kn.realtime.v1"));
    match tokio_tungstenite::connect_async(bare).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(answer)) => assert_eq!(answer.status(), 401),
        other => panic!("expected 401, got {other:?}"),
    }

    let _ = socket.close(None).await;
    serve.stop();
}

/// The next text frame as JSON, skipping pings.
async fn read_json<S>(socket: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(20), socket.next())
            .await
            .expect("a message within 20 s")
            .expect("the socket stays open")
            .unwrap();
        if let Message::Text(text) = frame {
            return serde_json::from_str(&text).unwrap();
        }
    }
}
