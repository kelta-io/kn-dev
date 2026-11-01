//! NATS connection with an observable connection state.
//!
//! Every consumer of edge state needs to know two things the client hides by default: whether
//! it is connected right now, and whether it has reconnected since it last looked (core-NATS
//! messages sent while it was away are gone, so caches must flush and peers must not be
//! expired on stale heartbeats).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_nats::jetstream;
use tokio::sync::watch;

use crate::error::{Result, nats};

#[derive(Clone)]
pub struct ConnState {
    inner: Arc<ConnInner>,
}

struct ConnInner {
    connected: AtomicBool,
    /// Incremented on every (re)connect after the first.
    epoch: watch::Sender<u64>,
    /// Milliseconds (since `origin`) of the last state change.
    changed_at_ms: AtomicU64,
    origin: Instant,
}

impl ConnState {
    fn new() -> Self {
        let (tx, _) = watch::channel(0);
        Self {
            inner: Arc::new(ConnInner {
                connected: AtomicBool::new(true),
                epoch: tx,
                changed_at_ms: AtomicU64::new(0),
                origin: Instant::now(),
            }),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::Acquire)
    }

    /// How long the current state (connected or not) has lasted.
    pub fn in_state_for(&self) -> Duration {
        let now = self.inner.origin.elapsed().as_millis() as u64;
        Duration::from_millis(now.saturating_sub(self.inner.changed_at_ms.load(Ordering::Acquire)))
    }

    pub fn epoch(&self) -> u64 {
        *self.inner.epoch.borrow()
    }

    /// Receiver that ticks on every reconnect.
    pub fn subscribe_reconnects(&self) -> watch::Receiver<u64> {
        self.inner.epoch.subscribe()
    }

    fn set(&self, connected: bool) {
        let was = self.inner.connected.swap(connected, Ordering::AcqRel);
        if was != connected {
            self.inner.changed_at_ms.store(
                self.inner.origin.elapsed().as_millis() as u64,
                Ordering::Release,
            );
            if connected {
                self.inner.epoch.send_modify(|e| *e += 1);
            }
        }
    }
}

pub struct Nats {
    pub client: async_nats::Client,
    pub js: jetstream::Context,
    pub state: ConnState,
}

/// Connects (fails fast if NATS is not reachable at start) and keeps reconnecting forever
/// afterwards with a short capped delay. `op_timeout` is the JetStream API / publish-ack and
/// request timeout.
pub async fn connect(url: &str, name: &str, op_timeout: Duration) -> Result<Nats> {
    let state = ConnState::new();
    let s = state.clone();
    let client = async_nats::ConnectOptions::new()
        .name(name)
        .request_timeout(Some(op_timeout))
        .connection_timeout(Duration::from_secs(2))
        .max_reconnects(None)
        .reconnect_delay_callback(|attempts| {
            Duration::from_millis((attempts as u64 * 100).min(500))
        })
        .event_callback(move |ev| {
            let s = s.clone();
            async move {
                match ev {
                    async_nats::Event::Connected => s.set(true),
                    async_nats::Event::Disconnected => s.set(false),
                    _ => {}
                }
            }
        })
        .connect(url)
        .await
        .map_err(nats("connect"))?;
    let js = jetstream::ContextBuilder::new()
        .timeout(op_timeout)
        .build(client.clone());
    Ok(Nats { client, js, state })
}
