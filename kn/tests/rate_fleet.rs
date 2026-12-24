//! Rate admission across a fleet (kn-dev spec p2/18 test map R9, C5): three real `kn serve`
//! processes, each with its own edge, Core and pool, on one PostgreSQL ledger. Their answers are
//! held to a central GCRA oracle written here, apart from `kn-rate`.
//!
//! The ledger's clock is the test provider of kn-core's ledger tests: `kn_infra.test_clock`,
//! which only the test moves, so every window is exact and the oracle needs no tolerance. The
//! edges' own deny memo holds a key only for waits of at least `admission-timeout-ms`; the
//! budget's period (100 ms) is below the timeout set here (2 s), so no edge answers from memory
//! after the test moves the clock.
//!
//! The public request is an anonymous `GET /acme/api/things` with `X-Forwarded-For` from a trusted
//! loopback hop: the preauth bundle's generic-IP key spends before the tenant is looked up, so a
//! spend answers `404` (no tenant `acme`) and a refusal `429`. Each test runs three processes, so
//! the suite runs nightly (`#[ignore]`).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{Serve, database_url, free_port, kn, migrate, seed_platform_setting, status};
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

/// The budget: 600 a minute (one credit each 100 ms) with a burst of 20.
const PER_MINUTE: i64 = 600;
const BURST: i64 = 20;
const PERIOD_NS: i64 = 60_000_000_000 / PER_MINUTE;
const PATH: &str = "/acme/api/things";

/// The central GCRA oracle (spec p2/18 → Authority and arithmetic), one key: allow iff
/// `max(TAT, t) + T <= t + B·T`, and an allow sets `TAT = max(TAT, t) + T`.
#[derive(Default)]
struct Oracle {
    tat: Option<i64>,
    tick: i64,
}

impl Oracle {
    fn advance(&mut self, ns: i64) {
        self.tick += ns;
    }

    /// How many of `offered` calls at the current tick pass.
    fn offer(&mut self, offered: usize) -> usize {
        let mut passed = 0;
        for _ in 0..offered {
            let start = self.tat.map_or(self.tick, |tat| tat.max(self.tick));
            if start + PERIOD_NS <= self.tick + BURST * PERIOD_NS {
                self.tat = Some(start + PERIOD_NS);
                passed += 1;
            }
        }
        passed
    }
}

/// What one public request got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Got {
    /// Admitted: the request went on (`404`, no such tenant).
    Spent,
    /// `429`.
    Refused,
    /// `503`.
    Closed,
}

/// `GET PATH` on `port` as client `ip` through a trusted loopback hop.
async fn get(port: u16, ip: &str) -> Got {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request =
        format!("GET {PATH} HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: {ip}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8_lossy(&response);
    let status: u16 = response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no status line: {response}"));
    match status {
        404 => Got::Spent,
        429 => Got::Refused,
        503 => Got::Closed,
        other => panic!("unexpected {other}: {response}"),
    }
}

/// Sends every `(port, ip)` at once and counts the answers.
async fn burst(requests: Vec<(u16, String)>) -> Vec<Got> {
    let mut tasks = tokio::task::JoinSet::new();
    for (index, (port, ip)) in requests.into_iter().enumerate() {
        tasks.spawn(async move { (index, get(port, &ip).await) });
    }
    let mut got = Vec::new();
    while let Some(done) = tasks.join_next().await {
        got.push(done.unwrap());
    }
    got.sort_by_key(|(index, _)| *index);
    got.into_iter().map(|(_, got)| got).collect()
}

fn spent(got: &[Got]) -> usize {
    got.iter().filter(|got| **got == Got::Spent).count()
}

fn closed(got: &[Got]) -> usize {
    got.iter().filter(|got| **got == Got::Closed).count()
}

/// A TCP proxy in front of PostgreSQL that the test can cut: a real partition between one
/// process's Core and the ledger. A cut closes every open connection and refuses new ones.
struct Partition {
    port: u16,
    cut: Arc<AtomicBool>,
    open: Arc<Mutex<Vec<JoinHandle<()>>>>,
    accept: JoinHandle<()>,
}

impl Partition {
    async fn start(upstream: (String, u16)) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cut = Arc::new(AtomicBool::new(false));
        let open: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
        let accept = tokio::spawn({
            let cut = cut.clone();
            let open = open.clone();
            async move {
                loop {
                    let Ok((mut inbound, _)) = listener.accept().await else {
                        return;
                    };
                    if cut.load(Ordering::SeqCst) {
                        drop(inbound);
                        continue;
                    }
                    let upstream = upstream.clone();
                    let relay = tokio::spawn(async move {
                        if let Ok(mut outbound) = TcpStream::connect(upstream).await {
                            let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                        }
                    });
                    open.lock().await.push(relay);
                }
            }
        });
        Self {
            port,
            cut,
            open,
            accept,
        }
    }

    async fn cut(&self) {
        self.cut.store(true, Ordering::SeqCst);
        for relay in self.open.lock().await.drain(..) {
            relay.abort();
        }
    }

    fn heal(&self) {
        self.cut.store(false, Ordering::SeqCst);
    }
}

impl Drop for Partition {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Three processes on one ledger, installed and holding their contexts.
struct Fleet {
    tdb: TestDatabase,
    nats: NatsServer,
    url: String,
    ports: [u16; 3],
    serves: Vec<Option<Serve>>,
    partition: Partition,
    oracle: Oracle,
}

impl Fleet {
    /// Three processes; the rule's burst is `burst`.
    async fn start(pool: PgPoolOptions, connect: PgConnectOptions, burst: i64) -> Self {
        let tdb = TestDatabase::provision(pool, connect).await;
        let url = database_url(&tdb);
        let nats = NatsServer::start();
        let migrated = migrate(&url, &nats);
        assert!(
            migrated.status.success(),
            "{}",
            String::from_utf8_lossy(&migrated.stdout)
        );
        clock_provider(&tdb).await;
        let installed = kn()
            .args(["rate-admission", "install"])
            .env("DATABASE_URL", &url)
            .output()
            .unwrap();
        assert!(
            installed.status.success(),
            "install: {}{}",
            String::from_utf8_lossy(&installed.stdout),
            String::from_utf8_lossy(&installed.stderr)
        );
        let rules = json!([{"surface": "app", "pathPrefix": "/api", "requestsPerMinute": PER_MINUTE, "burst": burst}]);
        seed_platform_setting(&tdb, "edge.rate-limit.ip-path-budgets", &rules).await;
        seed_platform_setting(&tdb, "edge.trusted-proxies", &json!(["127.0.0.1/32"])).await;
        // The setting's maximum: one address's calls take turns on its ledger row, and a CI pod's
        // database needs seconds for a whole burst of them.
        seed_platform_setting(&tdb, "edge.rate-limit.admission-timeout-ms", &json!(5000)).await;

        let partition = Partition::start(tdb.server()).await;
        let ports = [free_port(), free_port(), free_port()];
        let mut fleet = Self {
            tdb,
            nats,
            url,
            ports,
            serves: vec![None, None, None],
            partition,
            oracle: Oracle::default(),
        };
        for replica in 0..3 {
            fleet.start_replica(replica);
        }
        for replica in 0..3 {
            fleet.wait_ready(replica).await;
        }
        fleet
    }

    /// Replica 1 reaches the ledger through [`Partition`], which listens on this process's loopback
    /// (the database itself may be on another host, as in CI); the others directly.
    fn database_url(&self, replica: usize) -> String {
        if replica != 1 {
            return self.url.clone();
        }
        self.tdb
            .database_via("127.0.0.1", self.partition.port)
            .connect_url()
            .expose()
            .to_string()
    }

    fn start_replica(&mut self, replica: usize) {
        let port = self.ports[replica];
        let url = self.database_url(replica);
        self.serves[replica] = Some(Serve::start_with_issuer(&url, &self.nats, port, self.ports[0], "warn"));
    }

    /// Ready, and its edge holds a context: an untouched address spends nothing yet, so a call on
    /// one that no test uses answers `404` or `429` once the context is there, `503` before.
    ///
    /// Readiness is polled off the runtime: replica 1's database traffic runs through
    /// [`Partition`] on this runtime, which a blocking wait would starve.
    async fn wait_ready(&mut self, replica: usize) {
        let port = self.ports[replica];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let ready = tokio::task::spawn_blocking(move || status(port, "/actuator/health/readiness"))
                .await
                .unwrap();
            if ready == Some(200) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "replica {replica} never ready");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let probe = format!("198.51.100.{}", 10 + replica);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            if get(port, &probe).await != Got::Closed {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "replica {replica} holds no context"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// Kills the process (dropping a running [`Serve`] kills it): no shutdown step runs, and its
    /// context stays as it was.
    fn crash(&mut self, replica: usize) {
        drop(self.serves[replica].take());
    }

    /// Moves the ledger's clock and the oracle's together.
    async fn advance(&mut self, ns: i64) {
        sqlx::query("UPDATE kn_infra.test_clock SET tick = tick + $1")
            .bind(ns)
            .execute(&mut self.tdb.admin().await)
            .await
            .unwrap();
        self.oracle.advance(ns);
    }

    /// `offered` calls as `ip`, spread over the replicas `70/20/10`.
    fn skewed(&self, offered: usize, ip: &str) -> Vec<(u16, String)> {
        (0..offered)
            .map(|call| {
                let replica = match call % 10 {
                    0..=6 => 0,
                    7 | 8 => 1,
                    _ => 2,
                };
                (self.ports[replica], ip.to_owned())
            })
            .collect()
    }
}

/// kn-core's test provider (`kn_core::testing::clock_provider`): ABI 1 over a table only the test
/// moves.
async fn clock_provider(tdb: &TestDatabase) {
    let mut admin = tdb.admin().await;
    for statement in [
        "CREATE SCHEMA kn_infra",
        "CREATE TABLE kn_infra.test_clock (boot_id text NOT NULL, term bigint NOT NULL, tick bigint NOT NULL, healthy boolean NOT NULL)",
        "INSERT INTO kn_infra.test_clock VALUES ('boot-1', 1, 1000000000000, true)",
        "CREATE FUNCTION kn_infra.rate_clock_sample_v1() RETURNS TABLE (abi_version integer, source_fingerprint text, \
         domain_id text, boot_id text, authority_term bigint, tick_ns bigint, resolution_ns bigint, drift_ppm bigint, \
         supported boolean, healthy boolean) LANGUAGE sql VOLATILE AS \
         $$ SELECT 1, 'test', 'domain-1', c.boot_id, c.term, c.tick, 1::bigint, 1000::bigint, true, c.healthy FROM kn_infra.test_clock c $$",
        "GRANT USAGE ON SCHEMA kn_infra TO PUBLIC",
        "GRANT SELECT ON kn_infra.test_clock TO PUBLIC",
    ] {
        sqlx::query(statement).execute(&mut admin).await.unwrap();
    }
}

/// The full burst first, then refill windows at 0.8×, 1.2× and 2× the refill, all spread
/// 70/20/10: the fleet spends exactly what one central GCRA would, well inside ±10 %, with no
/// `503` and no window's overspend hidden in a total.
#[ignore = "three kn serve processes: nightly"]
#[sqlx::test(migrations = false)]
async fn three_edges_match_central_gcra_within_ten_percent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut fleet = Fleet::start(pool, connect, BURST).await;
    let ip = "203.0.113.7";
    // Ten credits refill in each window.
    let window = 10;
    let mut windows = vec![("burst", 3 * usize::try_from(BURST).unwrap())];
    for load in [8, 12, 20, 8, 12, 20] {
        windows.push(("refill", load));
    }
    for (index, (kind, offered)) in windows.into_iter().enumerate() {
        if index > 0 {
            fleet.advance(window * PERIOD_NS).await;
        }
        let expected = fleet.oracle.offer(offered);
        let got = burst(fleet.skewed(offered, ip)).await;
        assert_eq!(closed(&got), 0, "window {index} ({kind}, {offered} offered): {got:?}");
        let accepted = spent(&got);
        let bound = expected.div_ceil(10);
        assert!(
            accepted.abs_diff(expected) <= bound,
            "window {index} ({kind}, {offered} offered): {accepted} accepted, the oracle {expected}"
        );
        assert_eq!(accepted, expected, "window {index}: exact on a shared ledger");
    }
}

/// Forty one-shot addresses with a burst of one, each first sent to a pseudo-random replica: every
/// first attempt passes, whichever replica it reached, and every second attempt, from another
/// replica, is refused.
#[ignore = "three kn serve processes: nightly"]
#[sqlx::test(migrations = false)]
async fn random_ingress_cold_one_shot_b1(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fleet = Fleet::start(pool, connect, 1).await;
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut first = Vec::new();
    let mut second = Vec::new();
    for address in 0..40 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let replica = usize::try_from(seed % 3).unwrap();
        let ip = format!("192.0.2.{}", 10 + address);
        first.push((fleet.ports[replica], ip.clone()));
        second.push((fleet.ports[(replica + 1) % 3], ip));
    }
    let got = burst(first).await;
    assert_eq!(spent(&got), 40, "every cold key's first call passes: {got:?}");
    let got = burst(second).await;
    assert!(got.iter().all(|got| *got == Got::Refused), "{got:?}");
}

/// Two hot addresses offered from all three replicas at once, each replica sending them in its
/// own order: each address spends exactly its burst. Nothing is stranded on a replica that saw
/// less of one address, as replica-local allowances would strand it.
#[ignore = "three kn serve processes: nightly"]
#[sqlx::test(migrations = false)]
async fn complementary_hot_pairs_do_not_strand_capacity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fleet = Fleet::start(pool, connect, BURST).await;
    let (x, y) = ("203.0.113.21", "203.0.113.22");
    let mut requests = Vec::new();
    for call in 0..usize::try_from(BURST).unwrap() {
        // Replica 0 sends x twice for each y; replica 1 the reverse; replica 2 alternates.
        requests.push((fleet.ports[0], if call % 3 == 2 { y } else { x }.to_owned()));
        requests.push((fleet.ports[1], if call % 3 == 2 { x } else { y }.to_owned()));
        requests.push((fleet.ports[2], if call % 2 == 0 { x } else { y }.to_owned()));
    }
    let got = burst(requests.clone()).await;
    assert_eq!(closed(&got), 0, "{got:?}");
    let by = |address: &str| {
        requests
            .iter()
            .zip(&got)
            .filter(|((_, ip), got)| ip == address && **got == Got::Spent)
            .count()
    };
    let burst_size = usize::try_from(BURST).unwrap();
    assert_eq!(by(x), burst_size, "x spends its whole burst");
    assert_eq!(by(y), burst_size, "y spends its whole burst");
}

/// A spent key stays spent through a partition between one replica's Core and the ledger, and
/// through a replica's crash and restart: the partitioned replica answers `503`, never a pass;
/// once healed it refuses from the ledger's debt; the restarted replica refuses too. One more
/// period then passes exactly one call in the whole fleet.
#[ignore = "three kn serve processes: nightly"]
#[sqlx::test(migrations = false)]
async fn partition_and_restart_preserve_committed_debt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut fleet = Fleet::start(pool, connect, BURST).await;
    let ip = "203.0.113.31";
    let offered = 2 * usize::try_from(BURST).unwrap();
    let expected = fleet.oracle.offer(offered);
    let got = burst(fleet.skewed(offered, ip)).await;
    assert_eq!(spent(&got), expected);

    // The partition: replica 1's Core cannot reach the ledger.
    fleet.partition.cut().await;
    let got = burst(vec![(fleet.ports[1], ip.to_owned()); 3]).await;
    assert!(
        got.iter().all(|got| *got == Got::Closed),
        "a partitioned replica passes nothing: {got:?}"
    );
    let got = burst(vec![(fleet.ports[0], ip.to_owned()), (fleet.ports[2], ip.to_owned())]).await;
    assert!(
        got.iter().all(|got| *got == Got::Refused),
        "the others keep the debt: {got:?}"
    );

    // Healed: replica 1 answers from the ledger again, and the debt is still there.
    fleet.partition.heal();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        match get(fleet.ports[1], ip).await {
            Got::Refused => break,
            Got::Closed => {}
            Got::Spent => panic!("a healed replica passed a spent key"),
        }
        assert!(tokio::time::Instant::now() < deadline, "replica 1 never healed");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // A crash and restart of replica 0: a new incarnation, the same debt.
    fleet.crash(0);
    fleet.start_replica(0);
    fleet.wait_ready(0).await;
    assert_eq!(get(fleet.ports[0], ip).await, Got::Refused);

    // One period: one call in the whole fleet.
    fleet.advance(PERIOD_NS).await;
    let expected = fleet.oracle.offer(6);
    assert_eq!(expected, 1);
    let requests: Vec<(u16, String)> = (0..6).map(|call| (fleet.ports[call % 3], ip.to_owned())).collect();
    let got = burst(requests).await;
    assert_eq!(closed(&got), 0, "{got:?}");
    assert_eq!(spent(&got), expected, "{got:?}");
}
