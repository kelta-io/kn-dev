//! One process, several listeners: every listener tells the truth about the whole process
//! (spec p1/01, C16), on a database and NATS `kn migrate` brought to head (spec p1/02, C16;
//! spec p1/05, C15). `kn serve`'s three: the loopback listener of core and identity, the edge's
//! public listener and its health-only listener (spec p1/01 Q10; spec p1/10 → Listeners and
//! trust). Readiness includes identity's settings load and the edge's startup tasks, which call
//! core's and identity's internal routes over the loopback listener (spec p1/09a, p1/10).

#![allow(clippy::unwrap_used, missing_docs)]

use std::net::SocketAddr;
use std::time::Duration;

use kn_db::DbOptions;
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use kn_service::{Exit, Process, Signals, Timings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

async fn status(address: SocketAddr, path: &str) -> u16 {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

async fn readiness(addresses: &[SocketAddr]) -> Vec<u16> {
    let mut codes = Vec::new();
    for address in addresses {
        codes.push(status(*address, "/actuator/health/readiness").await);
    }
    codes
}

#[sqlx::test(migrations = false)]
async fn every_listener_reports_process_readiness(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let nats = NatsServer::start();
    let steps = kn::steps(nats.config(), kn_core::tenancy::CoreSegments::new(None));
    if let Err(e) = kn_db::migrate::run(&tdb.database(), &kn::migrations(), &steps, &DbOptions::default()).await {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    let (url, nats_url) = (tdb.database().connect_url().expose().to_string(), nats.url());
    let loopback = TcpListener::bind(kn::serve::LOOPBACK).await.unwrap();
    let public = kn_edge::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let health = kn_edge::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addresses = [
        loopback.local_addr().unwrap(),
        public.local_addr().unwrap(),
        health.local_addr().unwrap(),
    ];
    let jwk_set = kn_identity::keys::testing::jwk_set();
    let signing_key = kn_edge_core::testing::signing_key_pem();
    let config = kn::config_from([
        ("DATABASE_URL", url.as_str()),
        ("NATS_URL", nats_url.as_str()),
        ("KELTA_ENCRYPTION_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
        ("KN_INTERNAL_TOKEN", "dev-internal-token-0123456789abcdef"),
        ("KELTA_AUTH_ISSUER_URI", "http://localhost:8080/auth"),
        ("JWK_SET", jwk_set.as_str()),
        ("KN_IDENTITY_HASH_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"),
        ("KN_EDGE_ASSERTION_SIGNING_KEY", signing_key.as_str()),
    ])
    .unwrap();
    // The drain must outlast the probes below on a loaded runner: once it ends, the listeners
    // close and a probe waiting in a backlog is reset.
    let mut process = Process::new(kn::BUILD).timings(Timings {
        drain_delay: Duration::from_secs(5),
        shutdown_deadline: Duration::from_secs(15),
        ..Timings::default()
    });
    let listeners = kn::Listeners {
        loopback: addresses[0],
        public,
        health: Some(health),
        tls: None,
    };
    for service in kn::services(&config, listeners).unwrap() {
        process = process.service(service);
    }
    let readiness_handle = process.readiness();

    let (signals, rx) = Signals::channel();
    let running = tokio::spawn(process.run(vec![loopback], rx));

    // Ready once the schema is at head and the streams exist; the NATS client connects in the
    // background.
    for _ in 0..6000 {
        if readiness_handle.is_ready() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(readiness_handle.is_ready(), "not ready");
    assert_eq!(readiness(&addresses).await, [200, 200, 200]);
    for address in addresses {
        assert_eq!(status(address, "/actuator/info").await, 200);
    }
    // The health listener serves the health and info routes only: never core's or identity's.
    for path in ["/internal/tenants", "/internal/jwks", "/acme/api/me", "/robots.txt"] {
        assert_eq!(status(addresses[2], path).await, 404, "{path} on the health listener");
    }

    signals.send();
    // Draining: every listener reports not ready until the drain ends.
    let mut codes = readiness(&addresses).await;
    for _ in 0..100 {
        if codes == [503, 503, 503] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        codes = readiness(&addresses).await;
    }
    assert_eq!(codes, [503, 503, 503]);

    assert_eq!(running.await.unwrap(), Exit::Clean);
}
