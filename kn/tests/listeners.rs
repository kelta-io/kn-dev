//! One process, several listeners: every listener tells the truth about the whole process
//! (spec p1/01, C16), on a database and NATS `kn migrate` brought to head (spec p1/02, C16;
//! spec p1/05, C15). Readiness includes identity's settings load, which calls core's internal
//! settings route over the process's own listener (spec p1/09a).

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
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addresses = [first.local_addr().unwrap(), second.local_addr().unwrap()];
    let key = kn_service::assertion::testing::TestSigner::new().public_key_pem();
    let core_url = format!("http://{}", addresses[0]);
    let jwk_set = kn_identity::keys::testing::jwk_set();
    let (bootstrap, identity) = kn::config_from([
        ("DATABASE_URL", url.as_str()),
        ("NATS_URL", nats_url.as_str()),
        ("KELTA_ENCRYPTION_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
        ("KN_INTERNAL_TOKEN", "dev-internal-token-0123456789abcdef"),
        ("KN_ASSERTION_PUBLIC_KEYS", key.as_str()),
        ("KELTA_AUTH_ISSUER_URI", "http://localhost:8080"),
        ("JWK_SET", jwk_set.as_str()),
        ("KN_IDENTITY_HASH_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"),
        ("KN_CORE_URL", core_url.as_str()),
    ])
    .unwrap();
    let mut process = Process::new(kn::BUILD).timings(Timings {
        drain_delay: Duration::from_millis(400),
        shutdown_deadline: Duration::from_secs(5),
        ..Timings::default()
    });
    for service in kn::services(&bootstrap, &identity).unwrap() {
        process = process.service(service);
    }
    let readiness_handle = process.readiness();

    let (signals, rx) = Signals::channel();
    let running = tokio::spawn(process.run(vec![first, second], rx));

    // Ready once the schema is at head and the streams exist; the NATS client connects in the
    // background.
    for _ in 0..1500 {
        if readiness_handle.is_ready() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(readiness(&addresses).await, [200, 200]);
    for address in addresses {
        assert_eq!(status(address, "/actuator/info").await, 200);
    }

    signals.send();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(readiness(&addresses).await, [503, 503]);

    assert_eq!(running.await.unwrap(), Exit::Clean);
}
