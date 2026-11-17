//! The revocation view (spec p1/10 → Revocation view; startup task 6).
//!
//! The edge's one `kn_revocation::RevocationView` of the bucket `KN_REVOCATIONS`. The replay is
//! startup task 6: it fails while the bucket is missing (`kn migrate` provisions it), and the
//! task retries. The follower that keeps the view current runs as a background task; it recreates
//! its watch on any error and on every reconnect, and never fails. While NATS is down the view
//! keeps enforcing the markers it holds. The edge reads `j.<jti>` keys (access tokens, and a
//! delegated token's access-token source), `pat.<sha256>` keys (PATs, kn-dev spec p2/01) and
//! `pid.<id>` keys (only a delegated token's PAT source, kn-dev spec p5/01 C15); other keys are
//! held and never consulted.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use kn_nats::Nats;
use kn_revocation::{Follower, RevocationError, RevocationView, jwt_key, now_ms};
use tokio_util::sync::CancellationToken;

use crate::metrics::{REVOCATION_MARKERS, REVOCATION_STALENESS};

/// The view and its follower.
#[derive(Clone, Debug, Default)]
pub struct Revocations {
    view: RevocationView,
    follower: Arc<Mutex<Option<Follower>>>,
    replayed: Arc<std::sync::atomic::AtomicBool>,
}

impl Revocations {
    /// An empty view.
    pub fn new() -> Self {
        Self::default()
    }

    /// The view.
    pub fn view(&self) -> &RevocationView {
        &self.view
    }

    /// Whether the startup replay finished.
    pub fn is_replayed(&self) -> bool {
        self.replayed.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Startup task 6: replays the bucket up to its last revision. A second call after a
    /// successful replay does nothing.
    pub async fn replay(&self, nats: &Nats) -> Result<(), RevocationError> {
        if self.is_replayed() {
            return Ok(());
        }
        let follower = self.view.replay(nats).await?;
        *self.follower.lock().unwrap_or_else(PoisonError::into_inner) = Some(follower);
        self.replayed.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// The background task: applies live changes until `cancel`. Errors only when the replay
    /// never ran (a wiring error).
    pub async fn follow(&self, nats: Nats, cancel: CancellationToken) -> Result<(), &'static str> {
        let follower = self.follower.lock().unwrap_or_else(PoisonError::into_inner).take();
        match follower {
            Some(follower) => {
                follower.run(nats, cancel).await;
                Ok(())
            }
            None => Err("the revocation view was not replayed"),
        }
    }

    /// `true` when the access token `jti` has a live marker (JWT check 11).
    pub fn is_jti_revoked(&self, jti: &str) -> bool {
        self.is_revoked(&jwt_key(jti))
    }

    /// `true` when the marker `key` (`j.<jti>`, `pat.<sha256>` or `pid.<id>`) is live: JWT
    /// checks 11 and 12.
    pub fn is_revoked(&self, key: &str) -> bool {
        self.view.is_revoked(key, now_ms())
    }

    /// Time since the view last confirmed it is current.
    pub fn staleness(&self) -> Duration {
        self.view.staleness()
    }
}

/// Registers the gauges `kn_edge_revocation_markers` and
/// `kn_edge_revocation_view_staleness_seconds` on the global meter, once per process: the first
/// view registered is the one observed.
pub fn observe(revocations: &Revocations) {
    static GAUGES: OnceLock<()> = OnceLock::new();
    GAUGES.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-edge");
        let markers = revocations.view.clone();
        let _markers = meter
            .u64_observable_gauge(REVOCATION_MARKERS)
            .with_callback(move |observer| {
                observer.observe(u64::try_from(markers.len()).unwrap_or(u64::MAX), &[]);
            })
            .build();
        let staleness = revocations.view.clone();
        let _staleness = meter
            .f64_observable_gauge(REVOCATION_STALENESS)
            .with_callback(move |observer| observer.observe(staleness.staleness().as_secs_f64(), &[]))
            .build();
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use async_nats::jetstream::kv::Operation;
    use bytes::Bytes;
    use kn_nats::NatsOptions;
    use kn_nats::buckets::{CORE_BUCKETS, KN_REVOCATIONS};
    use kn_nats::testing::NatsServer;
    use kn_revocation::Marker;
    use serde_json::json;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing;

    fn marker(now: i64, ttl_ms: i64) -> Bytes {
        Bytes::from(
            serde_json::to_vec(&Marker {
                revoked_at_ms: now,
                expires_at_ms: now + ttl_ms,
            })
            .unwrap(),
        )
    }

    async fn connect(server: &NatsServer) -> Nats {
        let options = NatsOptions {
            reconnect_delay: Duration::from_millis(200),
            ..NatsOptions::default()
        };
        let nats = Nats::connect(&server.config(), "kn-edge-test", options).unwrap();
        nats.wait_connected(Duration::from_secs(10)).await.unwrap();
        nats
    }

    /// Writes a marker, retrying while the server is coming back.
    async fn write(nats: &Nats, key: &str) {
        let ttl = Duration::from_secs(600);
        let mut last = String::new();
        for _ in 0..60 {
            match nats.jetstream().get_key_value(KN_REVOCATIONS.name).await {
                Ok(kv) => match kv.create_with_ttl(key, marker(now_ms(), 600_000), ttl).await {
                    Ok(_) => return,
                    Err(e) => last = e.to_string(),
                },
                Err(e) => last = e.to_string(),
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        panic!("cannot write {key}: {last}");
    }

    async fn eventually(revocations: &Revocations, jti: &str) {
        for _ in 0..400 {
            if revocations.is_jti_revoked(jti) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{jti} never reached the view");
    }

    #[tokio::test]
    async fn replay_then_live() {
        let server = NatsServer::start();
        let nats = connect(&server).await;
        kn_nats::buckets::provision(&nats, &CORE_BUCKETS).await.unwrap();
        write(&nats, "j.before").await;
        let revocations = Revocations::new();
        revocations.replay(&nats).await.unwrap();
        assert!(revocations.is_replayed());
        assert!(revocations.is_jti_revoked("before"), "replayed marker missing");
        assert!(!revocations.is_jti_revoked("after"));
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let (revocations, nats, cancel) = (revocations.clone(), nats.clone(), cancel.clone());
            async move { revocations.follow(nats, cancel).await }
        });
        write(&nats, "j.after").await;
        eventually(&revocations, "after").await;
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn recreates_watch_on_reconnect() {
        let server = NatsServer::start();
        let nats = connect(&server).await;
        kn_nats::buckets::provision(&nats, &CORE_BUCKETS).await.unwrap();
        let revocations = Revocations::new();
        revocations.replay(&nats).await.unwrap();
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let (revocations, nats, cancel) = (revocations.clone(), nats.clone(), cancel.clone());
            async move { revocations.follow(nats, cancel).await }
        });
        write(&nats, "j.first").await;
        eventually(&revocations, "first").await;
        server.restart();
        write(&nats, "j.after-restart").await;
        eventually(&revocations, "after-restart").await;
        // The view kept what it held across the outage.
        assert!(revocations.is_jti_revoked("first"));
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[test]
    fn entries_expire_locally() {
        let revocations = Revocations::new();
        let now = now_ms();
        revocations
            .view()
            .apply(&jwt_key("short"), Operation::Put, &marker(now, 1_000), 1, now);
        assert!(revocations.view().is_revoked(&jwt_key("short"), now + 500));
        // No event arrives when the marker ends: the view ends it on its own clock.
        assert!(!revocations.view().is_revoked(&jwt_key("short"), now + 1_000));
        // A delete before the end does not end it early.
        revocations
            .view()
            .apply(&jwt_key("short"), Operation::Delete, &[], 2, now);
        assert!(revocations.view().is_revoked(&jwt_key("short"), now + 500));
    }

    #[tokio::test]
    async fn jti_marker_refuses_token() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let token = builder.token_with(|c| c["jti"] = json!("revoked-jti"));
        let head = testing::head(
            "GET",
            "/acme/api/users",
            &[("authorization", &format!("Bearer {token}"))],
        );
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        let now = now_ms();
        edge.revocations()
            .view()
            .apply(&jwt_key("revoked-jti"), Operation::Put, &marker(now, 600_000), 1, now);
        let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
            panic!("a revoked token was forwarded");
        };
        assert_eq!(reply.status, 401);
    }

    #[tokio::test]
    async fn unknown_key_family_is_ignored() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let now = now_ms();
        let view = edge.revocations().view();
        // The dropped `user.` family and any other key never refuse a token.
        let user_key = format!("user.{}.{}", builder.tenant, builder.user);
        view.apply(&user_key, Operation::Put, &marker(now, 600_000), 1, now);
        view.apply("x.some-jti", Operation::Put, &marker(now, 600_000), 2, now);
        let token = builder.token_with(|c| c["jti"] = json!("some-jti"));
        let head = testing::head(
            "GET",
            "/acme/api/users",
            &[("authorization", &format!("Bearer {token}"))],
        );
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        assert!(!edge.revocations().is_jti_revoked("some-jti"));
    }
}
