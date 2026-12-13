//! The proof of a name (kn-dev spec p9/10 R9, R10, R13, R14, C11, C17): the challenge token, the
//! TXT record, the DNS check with its bounds, and the `PENDING → ACTIVE → LAPSED` machine with its
//! clocks. Generic over what is proven: this slice proves hosts, slice 09 will prove email domains
//! with the same code.

use std::collections::BTreeSet;
use std::net::{SocketAddr, ToSocketAddrs as _};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};

use super::dns::{self, Answer};

/// The record value's prefix (R9).
pub const VALUE_PREFIX: &str = "kn-domain-verification=";
/// The record type a reader sees (R3).
pub const RECORD_TYPE: &str = "TXT";
/// The token's length: 32 bytes, unpadded base64url.
pub const TOKEN_LENGTH: usize = 43;

/// A fresh token: 32 bytes from the OS's CSPRNG, unpadded base64url (R9). Generated once per row.
pub fn token() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// `<label>.<name>` (R9), fixed on the row when it is added.
pub fn record_name(label: &str, name: &str) -> String {
    format!("{label}.{name}")
}

/// `kn-domain-verification=<token>` (R9).
pub fn record_value(token: &str) -> String {
    format!("{VALUE_PREFIX}{token}")
}

/// `name` as an absolute DNS name, with its trailing dot, so no search domain applies (R10).
pub fn absolute(name: &str) -> String {
    format!("{}.", name.trim_end_matches('.'))
}

/// A check's bounds (R10): `domains.dns.*` and `domains.check.deadline-ms`.
#[derive(Clone, Debug)]
pub struct Lookup {
    /// `domains.dns.resolvers`, resolved; the OS resolver's when the setting is empty.
    pub resolvers: Vec<SocketAddr>,
    /// Per query.
    pub timeout: Duration,
    /// UDP attempts per resolver.
    pub attempts: u32,
    /// The whole check.
    pub deadline: Duration,
}

impl Lookup {
    /// `domains.dns.resolvers` entries (`ip:port`, or `host:port` resolved through the OS), or
    /// the OS resolver's name servers from `/etc/resolv.conf` when the list is empty. An entry
    /// that does not resolve is skipped; no resolver at all is an error.
    pub fn resolvers(entries: &[String]) -> Result<Vec<SocketAddr>, &'static str> {
        let mut out = Vec::new();
        if entries.is_empty() {
            let conf = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
            out.extend(os_resolvers(&conf));
        } else {
            for entry in entries {
                if let Ok(addr) = entry.parse::<SocketAddr>() {
                    out.push(addr);
                } else if let Ok(mut addrs) = entry.to_socket_addrs() {
                    out.extend(addrs.next());
                }
            }
        }
        out.dedup();
        if out.is_empty() {
            Err("no DNS resolver")
        } else {
            Ok(out)
        }
    }
}

/// The `nameserver` lines of a `resolv.conf`, port 53.
pub fn os_resolvers(conf: &str) -> Vec<SocketAddr> {
    conf.lines()
        .filter_map(|line| line.trim().strip_prefix("nameserver"))
        .filter_map(|rest| rest.trim().split(['%', ' ', '\t']).next())
        .filter_map(|ip| ip.parse::<std::net::IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .collect()
}

/// What every resolver agreed on (R10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// The TXT values at the name (empty for `NXDOMAIN` or no TXT record).
    Values(BTreeSet<String>),
    /// A timeout, a resolver error, the deadline, or resolvers that disagree: `DNS_ERROR`.
    Error,
}

impl Seen {
    /// Whether `value` is published (C17: exact match after joining).
    pub fn has(&self, value: &str) -> bool {
        matches!(self, Seen::Values(values) if values.contains(value))
    }
}

/// Reads the TXT records at `name` through every resolver, concurrently, the whole check bounded
/// by `lookup.deadline` (R10). An empty answer and `NXDOMAIN` agree; any other difference between
/// two resolvers is `DNS_ERROR`.
pub async fn read(lookup: &Lookup, name: &str) -> Seen {
    let name = absolute(name);
    let asks = lookup
        .resolvers
        .iter()
        .map(|resolver| dns::lookup(*resolver, &name, lookup.timeout, lookup.attempts));
    let Ok(answers) = tokio::time::timeout(lookup.deadline, futures::future::join_all(asks)).await else {
        return Seen::Error;
    };
    agree(&answers)
}

/// R10's agreement over every resolver's answer.
pub fn agree(answers: &[Answer]) -> Seen {
    let mut agreed: Option<BTreeSet<String>> = None;
    for answer in answers {
        let values: BTreeSet<String> = match answer {
            Answer::Values(values) => values.iter().cloned().collect(),
            Answer::NxDomain => BTreeSet::new(),
            Answer::Error(_) => return Seen::Error,
        };
        match &agreed {
            Some(previous) if *previous != values => return Seen::Error,
            Some(_) => {}
            None => agreed = Some(values),
        }
    }
    agreed.map_or(Seen::Error, Seen::Values)
}

/// A check's result (R10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A match, and the claim gave the row its name.
    Verified,
    /// `NXDOMAIN`, or `NOERROR` without a match.
    RecordMissing,
    /// A match, but another holder's proof is still present.
    InUse,
    /// A match; another holder's proof is absent, not yet confirmed.
    TakeoverPending,
    /// See [`Seen::Error`].
    DnsError,
}

impl Outcome {
    /// The API value.
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Verified => "VERIFIED",
            Outcome::RecordMissing => "RECORD_MISSING",
            Outcome::InUse => "IN_USE",
            Outcome::TakeoverPending => "TAKEOVER_PENDING",
            Outcome::DnsError => "DNS_ERROR",
        }
    }
}

/// A proven row's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Added, not yet proven.
    Pending,
    /// Proven and holding.
    Active,
    /// Was active; lost its proof or its name.
    Lapsed,
}

impl Status {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "PENDING",
            Status::Active => "ACTIVE",
            Status::Lapsed => "LAPSED",
        }
    }

    /// From the stored value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "PENDING" => Some(Status::Pending),
            "ACTIVE" => Some(Status::Active),
            "LAPSED" => Some(Status::Lapsed),
            _ => None,
        }
    }
}

/// Why a row lapsed (R12, R14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LapseReason {
    /// The proof was missing longer than the grace.
    ProofMissing,
    /// Another holder took the name.
    TakenOver,
    /// The name became reserved.
    Reserved,
}

impl LapseReason {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            LapseReason::ProofMissing => "proof-missing",
            LapseReason::TakenOver => "taken-over",
            LapseReason::Reserved => "reserved",
        }
    }
}

/// The machine's clocks (R13, R14): `domains.*` settings.
#[derive(Clone, Copy, Debug)]
pub struct Clocks {
    /// `domains.check.min-interval-seconds`.
    pub min_interval: SignedDuration,
    /// `domains.check.pending-interval-minutes`.
    pub pending_interval: SignedDuration,
    /// `domains.recheck-interval-hours`.
    pub recheck_interval: SignedDuration,
    /// `domains.pending-ttl-hours`.
    pub pending_ttl: SignedDuration,
    /// `domains.lapse-after-hours`.
    pub lapse_after: SignedDuration,
    /// `domains.lapsed-retention-days`.
    pub lapsed_retention: SignedDuration,
}

/// What the machine reads of a row.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// The status.
    pub status: Status,
    /// When it was added.
    pub created_at: Timestamp,
    /// When its status last changed.
    pub status_changed_at: Timestamp,
    /// The last check, by anyone.
    pub last_checked_at: Option<Timestamp>,
    /// R14's clock.
    pub proof_missing_since: Option<Timestamp>,
}

/// What the scheduled job does with a row now (R13, R14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// Nothing yet.
    Wait,
    /// Check it.
    Check,
    /// Delete it (`PENDING` past its TTL, or `LAPSED` past its retention): `expired`.
    Expire,
}

/// R13 and R14: whether the row is due. Never a row checked within the minimum interval, so a
/// scheduled check never throttles a person's (R11).
pub fn due(row: &Row, now: Timestamp, clocks: &Clocks) -> Due {
    match row.status {
        Status::Pending if now.duration_since(row.created_at) >= clocks.pending_ttl => return Due::Expire,
        Status::Lapsed if now.duration_since(row.status_changed_at) >= clocks.lapsed_retention => {
            return Due::Expire;
        }
        _ => {}
    }
    let interval = match row.status {
        Status::Pending => clocks.pending_interval,
        Status::Active | Status::Lapsed => clocks.recheck_interval,
    };
    let since = row.last_checked_at.map(|at| now.duration_since(at));
    match since {
        Some(since) if since < clocks.min_interval || since < interval => Due::Wait,
        _ => Due::Check,
    }
}

/// What a check does to a row (R12, R14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Status unchanged; the new `proofMissingSince`.
    Keep {
        /// R14's clock after the check.
        proof_missing_since: Option<Timestamp>,
    },
    /// The row now holds its name: `ACTIVE`, clock cleared.
    Activate,
    /// Release the name first, then `LAPSED` with the reason.
    Lapse(LapseReason),
}

/// R12 and R14 after one check: `VERIFIED` activates (or keeps) a row, `RECORD_MISSING` starts or
/// runs the active row's clock until it passes the grace, `DNS_ERROR` changes nothing.
pub fn after_check(row: &Row, outcome: Outcome, now: Timestamp, clocks: &Clocks) -> Step {
    let keep = |proof_missing_since| Step::Keep { proof_missing_since };
    match (row.status, outcome) {
        (Status::Active, Outcome::Verified) => keep(None),
        (_, Outcome::Verified) => Step::Activate,
        (Status::Active, Outcome::RecordMissing) => {
            let since = row.proof_missing_since.unwrap_or(now);
            if now.duration_since(since) >= clocks.lapse_after {
                Step::Lapse(LapseReason::ProofMissing)
            } else {
                keep(Some(since))
            }
        }
        (_, Outcome::DnsError) => keep(row.proof_missing_since),
        (Status::Active, Outcome::InUse | Outcome::TakeoverPending) => keep(row.proof_missing_since),
        (_, _) => keep(None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, UdpSocket};

    use super::*;
    use crate::domains::dns::testing::answer;

    /// A resolver on `127.0.0.1`: `udp` answers each datagram (or nothing), `tcp` each stream.
    struct Fake {
        addr: SocketAddr,
        tcp_hits: Arc<AtomicUsize>,
        names: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    type Reply = fn(&[u8]) -> Option<Vec<u8>>;

    async fn fake(udp: Reply, tcp: Reply) -> Fake {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let listener = TcpListener::bind(addr).await.unwrap();
        let tcp_hits = Arc::new(AtomicUsize::new(0));
        let names = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = names.clone();
        tokio::spawn(async move {
            let mut buffer = [0_u8; 512];
            loop {
                let Ok((n, from)) = socket.recv_from(&mut buffer).await else {
                    return;
                };
                seen.lock().unwrap().push(buffer[..n].to_vec());
                if let Some(reply) = udp(&buffer[..n]) {
                    let _ = socket.send_to(&reply, from).await;
                }
            }
        });
        let hits = tcp_hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                hits.fetch_add(1, Ordering::SeqCst);
                let mut prefix = [0_u8; 2];
                if stream.read_exact(&mut prefix).await.is_err() {
                    continue;
                }
                let mut question = vec![0_u8; usize::from(u16::from_be_bytes(prefix))];
                if stream.read_exact(&mut question).await.is_err() {
                    continue;
                }
                if let Some(reply) = tcp(&question) {
                    let mut framed = u16::try_from(reply.len()).unwrap().to_be_bytes().to_vec();
                    framed.extend_from_slice(&reply);
                    let _ = stream.write_all(&framed).await;
                }
            }
        });
        Fake { addr, tcp_hits, names }
    }

    fn lookup(resolvers: Vec<SocketAddr>) -> Lookup {
        Lookup {
            resolvers,
            timeout: Duration::from_millis(200),
            attempts: 2,
            deadline: Duration::from_secs(3),
        }
    }

    fn none(_: &[u8]) -> Option<Vec<u8>> {
        None
    }

    fn values(items: &[&str]) -> Seen {
        Seen::Values(items.iter().map(|s| (*s).to_owned()).collect())
    }

    /// R9: 43 characters of base64url, never the same twice.
    #[test]
    fn tokens_are_43_chars_and_distinct() {
        let tokens: HashSet<String> = (0..64).map(|_| token().unwrap()).collect();
        assert_eq!(tokens.len(), 64);
        for token in &tokens {
            assert_eq!(token.len(), TOKEN_LENGTH);
            assert!(
                token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            );
        }
        assert_eq!(record_name("_kn-challenge", "a.example"), "_kn-challenge.a.example");
        assert!(record_value("t").starts_with("kn-domain-verification="));
    }

    /// C17: a record's character-strings are joined, and the value matched exactly.
    #[tokio::test]
    async fn strings_are_joined() {
        let resolver = fake(
            |q| {
                Some(answer(
                    q,
                    0,
                    false,
                    &[vec!["kn-domain-", "verification=abc"], vec!["other"]],
                    true,
                ))
            },
            none,
        )
        .await;
        let seen = read(&lookup(vec![resolver.addr]), "_kn-challenge.a.example").await;
        assert!(seen.has("kn-domain-verification=abc"));
        assert!(!seen.has("kn-domain-verification=ab"));
        assert!(!seen.has("\"kn-domain-verification=abc\""));
    }

    /// R10: `SERVFAIL` (and `REFUSED`) is `DNS_ERROR`, never missing.
    #[tokio::test]
    async fn servfail_is_dns_error() {
        let servfail = fake(|q| Some(answer(q, 2, false, &[], false)), none).await;
        assert_eq!(read(&lookup(vec![servfail.addr]), "x.example").await, Seen::Error);
        let refused = fake(|q| Some(answer(q, 5, false, &[], false)), none).await;
        assert_eq!(read(&lookup(vec![refused.addr]), "x.example").await, Seen::Error);
    }

    /// R10: `NXDOMAIN` is a definite answer: nothing published.
    #[tokio::test]
    async fn nxdomain_is_missing() {
        let resolver = fake(|q| Some(answer(q, 3, false, &[], false)), none).await;
        let seen = read(&lookup(vec![resolver.addr]), "x.example").await;
        assert_eq!(seen, values(&[]));
        assert!(!seen.has("kn-domain-verification=abc"));
    }

    /// R10, rule 8: a resolver that never answers costs `timeout × attempts`, then `DNS_ERROR`.
    #[tokio::test]
    async fn a_lookup_is_bounded_by_the_timeout() {
        let silent = fake(none, none).await;
        let started = std::time::Instant::now();
        let answer = dns::lookup(silent.addr, "x.example.", Duration::from_millis(150), 2).await;
        let took = started.elapsed();
        assert_eq!(answer, Answer::Error("TIMEOUT"));
        assert!(took >= Duration::from_millis(290), "{took:?}");
        assert!(took < Duration::from_millis(1500), "{took:?}");
        assert_eq!(silent.names.lock().unwrap().len(), 2, "two attempts");
    }

    /// R10, rule 8: the whole check ends at its deadline whatever the per-query bounds.
    #[tokio::test]
    async fn a_check_is_bounded_by_its_deadline() {
        let silent = fake(none, none).await;
        let bounds = Lookup {
            resolvers: vec![silent.addr],
            timeout: Duration::from_secs(5),
            attempts: 3,
            deadline: Duration::from_millis(200),
        };
        let started = std::time::Instant::now();
        assert_eq!(read(&bounds, "x.example").await, Seen::Error);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// R10: a truncated UDP answer is asked again over TCP; a truncated TCP answer is an error.
    #[tokio::test]
    async fn truncated_udp_retries_over_tcp() {
        let resolver = fake(
            |q| Some(answer(q, 0, true, &[], false)),
            |q| Some(answer(q, 0, false, &[vec!["kn-domain-verification=big"]], false)),
        )
        .await;
        let seen = read(&lookup(vec![resolver.addr]), "x.example").await;
        assert!(seen.has("kn-domain-verification=big"));
        assert_eq!(resolver.tcp_hits.load(Ordering::SeqCst), 1);
        let worse = fake(
            |q| Some(answer(q, 0, true, &[], false)),
            |q| Some(answer(q, 0, true, &[], false)),
        )
        .await;
        assert_eq!(read(&lookup(vec![worse.addr]), "x.example").await, Seen::Error);
    }

    /// R10: the question is the absolute name, so no search domain applies.
    #[tokio::test]
    async fn names_are_absolute() {
        assert_eq!(absolute("a.example"), "a.example.");
        assert_eq!(absolute("a.example."), "a.example.");
        let resolver = fake(|q| Some(answer(q, 3, false, &[], false)), none).await;
        let _ = read(&lookup(vec![resolver.addr]), "_kn-challenge.a.example").await;
        let asked = resolver.names.lock().unwrap()[0].clone();
        // The question's name ends with the root label, and nothing follows the last label.
        assert_eq!(
            &asked[12..],
            dns::query(0, "_kn-challenge.a.example.").unwrap()[12..].to_vec()
        );
        assert_eq!(asked[asked.len() - 5], 0, "the root label");
        assert!(asked.windows(8).any(|w| w == b"\x07example"));
    }

    /// R10: every resolver is asked; two that answer differently are `DNS_ERROR`.
    #[tokio::test]
    async fn resolvers_that_disagree_are_dns_error() {
        let one = fake(
            |q| Some(answer(q, 0, false, &[vec!["kn-domain-verification=a"]], false)),
            none,
        )
        .await;
        let two = fake(
            |q| Some(answer(q, 0, false, &[vec!["kn-domain-verification=b"]], false)),
            none,
        )
        .await;
        let same = fake(
            |q| Some(answer(q, 0, false, &[vec!["kn-domain-verification=a"]], false)),
            none,
        )
        .await;
        assert_eq!(read(&lookup(vec![one.addr, two.addr]), "x.example").await, Seen::Error);
        assert!(
            read(&lookup(vec![one.addr, same.addr]), "x.example")
                .await
                .has("kn-domain-verification=a")
        );
        assert_eq!(same.names.lock().unwrap().len(), 1, "every resolver is asked");
        assert_eq!(agree(&[Answer::NxDomain, Answer::Values(vec![])]), values(&[]));
        assert_eq!(agree(&[]), Seen::Error);
        assert_eq!(
            os_resolvers("# c\nnameserver 192.0.2.53\nnameserver fe80::1%en0\nsearch x\n").len(),
            2
        );
    }

    fn clocks() -> Clocks {
        Clocks {
            min_interval: SignedDuration::from_secs(10),
            pending_interval: SignedDuration::from_mins(5),
            recheck_interval: SignedDuration::from_hours(24),
            pending_ttl: SignedDuration::from_hours(168),
            lapse_after: SignedDuration::from_hours(72),
            lapsed_retention: SignedDuration::from_hours(24 * 30),
        }
    }

    /// C11: the machine knows nothing of hosts: it takes a status, clocks and an outcome, so
    /// slice 09's email domains run it unchanged.
    #[test]
    fn machine_is_generic() {
        let t0: Timestamp = "2026-12-01T00:00:00Z".parse().unwrap();
        let hours = |h: i64| t0 + SignedDuration::from_hours(h);
        let c = clocks();
        let pending = Row {
            status: Status::Pending,
            created_at: t0,
            status_changed_at: t0,
            last_checked_at: None,
            proof_missing_since: None,
        };
        assert_eq!(due(&pending, hours(0), &c), Due::Check);
        assert_eq!(
            due(
                &Row {
                    last_checked_at: Some(t0),
                    ..pending
                },
                t0 + SignedDuration::from_secs(5),
                &c
            ),
            Due::Wait
        );
        assert_eq!(due(&pending, hours(168), &c), Due::Expire);
        assert_eq!(after_check(&pending, Outcome::Verified, t0, &c), Step::Activate);
        assert_eq!(
            after_check(&pending, Outcome::RecordMissing, t0, &c),
            Step::Keep {
                proof_missing_since: None
            }
        );

        let active = Row {
            status: Status::Active,
            ..pending
        };
        assert_eq!(
            due(
                &Row {
                    last_checked_at: Some(t0),
                    ..active
                },
                hours(23),
                &c
            ),
            Due::Wait
        );
        assert_eq!(
            due(
                &Row {
                    last_checked_at: Some(t0),
                    ..active
                },
                hours(24),
                &c
            ),
            Due::Check
        );
        assert_eq!(
            after_check(&active, Outcome::RecordMissing, hours(1), &c),
            Step::Keep {
                proof_missing_since: Some(hours(1))
            }
        );
        let missing = Row {
            proof_missing_since: Some(hours(1)),
            ..active
        };
        assert_eq!(
            after_check(&missing, Outcome::DnsError, hours(100), &c),
            Step::Keep {
                proof_missing_since: Some(hours(1))
            }
        );
        assert_eq!(
            after_check(&missing, Outcome::RecordMissing, hours(72), &c),
            Step::Keep {
                proof_missing_since: Some(hours(1))
            }
        );
        assert_eq!(
            after_check(&missing, Outcome::RecordMissing, hours(73), &c),
            Step::Lapse(LapseReason::ProofMissing)
        );
        assert_eq!(
            after_check(&missing, Outcome::Verified, hours(50), &c),
            Step::Keep {
                proof_missing_since: None
            }
        );

        let lapsed = Row {
            status: Status::Lapsed,
            status_changed_at: hours(1),
            ..pending
        };
        assert_eq!(after_check(&lapsed, Outcome::Verified, hours(2), &c), Step::Activate);
        assert_eq!(due(&lapsed, hours(1 + 24 * 30), &c), Due::Expire);
        assert_eq!(Status::parse("LAPSED"), Some(Status::Lapsed));
        assert_eq!(LapseReason::TakenOver.as_str(), "taken-over");
    }
}
