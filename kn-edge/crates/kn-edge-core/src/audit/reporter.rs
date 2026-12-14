//! The edge's audit reports (kn-dev spec p2/11 → Edge reports; kn-protocol
//! `openapi/internal/audit.yaml`).
//!
//! The edge has no database, so it holds its `access.denied` events in memory and sends them in
//! batches to core's `POST /internal/audit-events`, which enqueues them. [`Reporter::record`] is
//! all a request does: a short lock, never a call, so a slow or absent core costs a denial
//! nothing (R8). The report is best-effort and its loss is counted:
//! `kn_edge_audit_dropped_total{reason}`.
//!
//! - **Buffer.** At most `edge.audit.buffer-max` items wait; a denial that needs a slot and finds
//!   none is dropped (`buffer-full`): new work is dropped, never the oldest.
//! - **Flush.** Every `edge.audit.flush-ms`, or at once at `edge.audit.batch-max` items, the
//!   `audit reports` task closes the windows past their deadline and sends the buffer in batches
//!   of at most `batch-max`, one after the other.
//! - **Retry.** A failed or timed-out call is sent once more with the same items, whose `eventId`s
//!   make it idempotent. A second failure drops the batch (`core-unavailable`). `400` says the
//!   body is wrong, which a retry cannot change: the batch is dropped at once (`malformed`).
//! - **Timeouts.** Every call runs under `edge.internal-call.timeout-ms` (rule 8).
//! - **Shutdown.** [`Reporter::shutdown`] closes every window and flushes, within the process's
//!   shutdown deadline. What it cannot send by then is counted.
//!
//! A value of `edge.audit.*` is read where it is used, from the settings the `ConfigChanged`
//! handler keeps (rule 3): this module holds no copy of one.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use kn_audit::AuditPayload;
use kn_config::Live;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::coalesce::{Denial, Observation, Observed, WindowLimits, Windows};
use crate::clients::CoreApi;
use crate::metrics::metrics;
use crate::settings::{
    AUDIT_BATCH_MAX, AUDIT_BUFFER_MAX, AUDIT_COALESCE, AUDIT_FLUSH, AUDIT_MAX_WINDOWS, EdgeSettings,
};

/// A buffer the setting filled: the denial is dropped.
pub const DROPPED_BUFFER_FULL: &str = "buffer-full";
/// A batch that failed twice, or what the shutdown deadline left.
pub const DROPPED_CORE_UNAVAILABLE: &str = "core-unavailable";
/// A batch core refused as malformed.
pub const DROPPED_MALFORMED: &str = "malformed";
/// An event the catalog refused.
pub const DROPPED_INVALID: &str = "invalid";

/// How often the task re-reads `edge.audit.flush-ms`, so a changed interval applies at once.
const FLUSH_POLL: Duration = Duration::from_secs(1);

/// One item of a report (`audit-intake.v1`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportItem {
    /// Made when the window opened; a retry repeats it.
    pub event_id: Uuid,
    /// The catalog name.
    pub event_type: String,
    /// The tenant.
    pub tenant_id: Uuid,
    /// The request id of the window's first denial.
    pub correlation_id: Option<String>,
    /// When it happened.
    pub occurred_at: String,
    /// `audit-event.v1`.
    pub payload: AuditPayload,
}

/// The body of `POST /internal/audit-events`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditReport {
    /// 1 to `edge.audit.batch-max` items.
    pub events: Vec<ReportItem>,
}

/// Why core did not take a report.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReportError {
    /// `400`: not `audit-intake.v1`. Retrying the same body cannot help.
    #[error("core refused the report as malformed")]
    Malformed,
    /// Anything else: refused, timed out, or another status. Names the path, never the token.
    #[error("{0}")]
    Failed(String),
}

/// `edge.audit.*`, read for each use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportLimits {
    /// The window settings.
    pub windows: WindowLimits,
    /// `edge.audit.flush-ms`.
    pub flush: Duration,
    /// `edge.audit.batch-max`.
    pub batch_max: usize,
    /// `edge.audit.buffer-max`.
    pub buffer_max: usize,
}

impl ReportLimits {
    /// The current values of `settings`, from the registry its `ConfigChanged` handler swaps.
    pub fn live(settings: &EdgeSettings) -> Live<Self> {
        let settings = settings.clone();
        let size = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
        Live::from_fn(move || {
            let platform = settings.platform();
            Self {
                windows: WindowLimits {
                    length: platform.seconds(AUDIT_COALESCE),
                    max_open: size(platform.u64(AUDIT_MAX_WINDOWS)),
                },
                flush: platform.millis(AUDIT_FLUSH),
                batch_max: size(platform.u64(AUDIT_BATCH_MAX)),
                buffer_max: size(platform.u64(AUDIT_BUFFER_MAX)),
            }
        })
    }
}

#[derive(Debug, Default)]
struct State {
    windows: Windows,
    buffer: VecDeque<Observation>,
}

impl State {
    fn room(&self, limits: &ReportLimits) -> usize {
        limits.buffer_max.saturating_sub(self.buffer.len())
    }
}

/// What the reporter dropped, beside the metric: for its tests and diagnostics.
#[derive(Debug, Default)]
struct Dropped(Mutex<HashMap<&'static str, u64>>);

/// The buffer, the windows and the sender.
pub struct Reporter {
    core: Arc<dyn CoreApi>,
    limits: Live<ReportLimits>,
    state: Mutex<State>,
    batch_ready: Notify,
    dropped: Dropped,
    reported: AtomicU64,
}

impl std::fmt::Debug for Reporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reporter").finish_non_exhaustive()
    }
}

impl Reporter {
    /// A reporter to `core`.
    pub fn new(core: Arc<dyn CoreApi>, limits: Live<ReportLimits>) -> Self {
        Self {
            core,
            limits,
            state: Mutex::new(State::default()),
            batch_ready: Notify::new(),
            dropped: Dropped::default(),
            reported: AtomicU64::new(0),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn drop_items(&self, reason: &'static str, items: u64) {
        if items == 0 {
            return;
        }
        metrics().audit_dropped(reason, items);
        let mut dropped = self.dropped.0.lock().unwrap_or_else(PoisonError::into_inner);
        *dropped.entry(reason).or_insert(0) += items;
    }

    /// The items dropped for `reason` so far.
    pub fn dropped(&self, reason: &str) -> u64 {
        let dropped = self.dropped.0.lock().unwrap_or_else(PoisonError::into_inner);
        dropped.get(reason).copied().unwrap_or(0)
    }

    /// The items core took so far.
    pub fn reported(&self) -> u64 {
        self.reported.load(Ordering::Relaxed)
    }

    /// The items waiting.
    pub fn buffered(&self) -> usize {
        self.state().buffer.len()
    }

    /// The open windows.
    pub fn open_windows(&self) -> usize {
        self.state().windows.len()
    }

    /// One denial, at `now`. Never waits on anything but this reporter's own short lock.
    pub fn record(&self, denial: &Denial<'_>, now: Timestamp) {
        let limits = self.limits.get();
        let mut state = self.state();
        let room = state.room(&limits);
        match state.windows.observe(denial, now, limits.windows, room) {
            Observed::Repeat => {}
            Observed::Opened { first, evicted } => {
                if !evicted.is_empty() {
                    metrics().audit_windows_evicted(evicted.len() as u64);
                }
                state.buffer.extend(evicted);
                state.buffer.push_back(*first);
                let full = state.buffer.len() >= limits.batch_max;
                drop(state);
                if full {
                    self.batch_ready.notify_one();
                }
            }
            Observed::NoRoom => {
                drop(state);
                self.drop_items(DROPPED_BUFFER_FULL, 1);
            }
            Observed::Invalid(error) => {
                drop(state);
                tracing::error!(%error, "access.denied event refused");
                self.drop_items(DROPPED_INVALID, 1);
            }
        }
    }

    /// Moves closed events into the buffer, as far as it has room: those past their deadline, or
    /// every window when `all`.
    pub fn close_windows(&self, now: Timestamp, all: bool) {
        let limits = self.limits.get();
        let mut state = self.state();
        let room = state.room(&limits);
        let closed = state.windows.close(now, all, room);
        state.buffer.extend(closed);
    }

    /// Sends the next batch. `false` when the buffer is empty. `until` cuts both attempts short:
    /// the shutdown deadline; every other bound is the call's own timeout.
    pub async fn send_next(&self, until: Option<Instant>) -> bool {
        let limits = self.limits.get();
        let batch: Vec<Observation> = {
            let mut state = self.state();
            let count = state.buffer.len().min(limits.batch_max.max(1));
            state.buffer.drain(..count).collect()
        };
        if batch.is_empty() {
            return false;
        }
        let items = batch.len() as u64;
        let report = AuditReport {
            events: batch.iter().map(|o| o.item.clone()).collect(),
        };
        let reason = match self.post(&report, until).await {
            Ok(()) => None,
            Err(ReportError::Malformed) => Some(DROPPED_MALFORMED),
            Err(ReportError::Failed(_)) => match self.post(&report, until).await {
                Ok(()) => None,
                Err(ReportError::Malformed) => Some(DROPPED_MALFORMED),
                Err(ReportError::Failed(error)) => {
                    tracing::warn!(%error, items, "audit report dropped");
                    Some(DROPPED_CORE_UNAVAILABLE)
                }
            },
        };
        match reason {
            None => {
                self.reported.fetch_add(items, Ordering::Relaxed);
                metrics().audit_reported(items);
            }
            Some(reason) => {
                self.drop_items(reason, items);
                self.state().windows.first_lost(batch.iter().filter_map(|o| o.first_of));
            }
        }
        true
    }

    async fn post(&self, report: &AuditReport, until: Option<Instant>) -> Result<(), ReportError> {
        let call = self.core.audit_events(report);
        match until {
            None => call.await,
            Some(until) => tokio::time::timeout_at(until, call)
                .await
                .unwrap_or_else(|_| Err(ReportError::Failed("the shutdown deadline passed".to_owned()))),
        }
    }

    /// The `audit reports` task: until `cancel`, flushes on the interval and on a full batch. A
    /// call in flight finishes under its own timeout, so no batch ends uncounted.
    pub async fn run(&self, cancel: &CancellationToken) {
        let mut started = Instant::now();
        while !cancel.is_cancelled() {
            let end = started + self.limits.get().flush;
            let now = Instant::now();
            if now < end {
                tokio::select! {
                    () = cancel.cancelled() => return,
                    () = self.batch_ready.notified() => {}
                    () = tokio::time::sleep_until(end.min(now + FLUSH_POLL)) => continue,
                }
            }
            started = Instant::now();
            self.close_windows(Timestamp::now(), false);
            while !cancel.is_cancelled() && self.send_next(None).await {}
        }
    }

    /// The shutdown flush: closes every window and sends what there is, by `deadline`. A closed
    /// event that waits for room gets it as batches leave. What is left is counted.
    pub async fn shutdown(&self, deadline: Instant) {
        loop {
            self.close_windows(Timestamp::now(), true);
            if Instant::now() >= deadline || !self.send_next(Some(deadline)).await {
                break;
            }
        }
        let left = {
            let mut state = self.state();
            let left = state.buffer.len() + state.windows.len();
            state.buffer.clear();
            state.windows = Windows::default();
            left
        };
        self.drop_items(DROPPED_CORE_UNAVAILABLE, left as u64);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::AtomicUsize;

    use futures::FutureExt as _;
    use futures::future::BoxFuture;
    use serde_json::Value;

    use super::*;
    use crate::testing::FakeCore;

    fn limits() -> ReportLimits {
        ReportLimits {
            windows: WindowLimits {
                length: Duration::from_secs(300),
                max_open: 1000,
            },
            flush: Duration::from_millis(200),
            batch_max: 500,
            buffer_max: 100,
        }
    }

    fn denial(user: Uuid) -> Denial<'static> {
        Denial {
            tenant: Uuid::from_u128(7),
            user,
            route: "core.api.admin",
            method: "GET",
            amr: "oidc",
            actor: None,
            permission: Some("MANAGE_USERS"),
            policy: None,
            client: "203.0.113.7".parse().unwrap(),
            user_agent: Some(b"curl/8.9.1"),
            request_id: "req-1",
        }
    }

    fn reporter(core: &Arc<FakeCore>, limits: ReportLimits) -> Reporter {
        Reporter::new(core.clone(), Live::fixed(limits))
    }

    fn record_new(reporter: &Reporter, count: usize) {
        for _ in 0..count {
            reporter.record(&denial(Uuid::now_v7()), Timestamp::now());
        }
    }

    async fn until(mut done: impl FnMut() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(5), "timed out");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn details(item: &ReportItem) -> Value {
        serde_json::from_str(item.payload.details.get()).unwrap()
    }

    /// A core that never answers: only the caller's bounds end the call.
    struct HangingCore(FakeCoreCalls);

    #[derive(Default)]
    struct FakeCoreCalls(AtomicUsize);

    macro_rules! hanging_api {
        ($($method:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
            $(fn $method(&self, $($arg: $ty),*) -> BoxFuture<'_, Result<$out, crate::clients::CallError>> {
                $(let _ = $arg;)*
                futures::future::pending().boxed()
            })*
        };
    }

    impl CoreApi for HangingCore {
        hanging_api! {
            tenants() -> Vec<crate::tenant::TenantDoc>;
            tenant(id: Uuid) -> crate::tenant::TenantDoc;
            edge_routes() -> Value;
            edge_route_policies() -> crate::authz::PolicyDoc;
            principal(tenant: Uuid, user: Uuid, assignment: Option<Uuid>) -> crate::principal::Principal;
        }

        fn pat<'a>(
            &'a self,
            _tenant: Uuid,
            _sha256: &'a str,
        ) -> BoxFuture<'a, Result<crate::pat::PatDoc, crate::clients::CallError>> {
            futures::future::pending().boxed()
        }

        fn pats_last_used<'a>(
            &'a self,
            _report: &'a crate::pat::LastUsed,
        ) -> BoxFuture<'a, Result<(), crate::clients::CallError>> {
            futures::future::pending().boxed()
        }

        fn quota_usage<'a>(
            &'a self,
            _report: &'a crate::usage::UsageReport,
        ) -> BoxFuture<'a, Result<(), crate::clients::CallError>> {
            futures::future::pending().boxed()
        }

        fn audit_events<'a>(&'a self, _report: &'a AuditReport) -> BoxFuture<'a, Result<(), ReportError>> {
            (self.0).0.fetch_add(1, Ordering::SeqCst);
            futures::future::pending().boxed()
        }
    }

    #[tokio::test]
    async fn flushes_on_interval_and_batch_max() {
        // The interval: what waits is sent though no batch is full.
        let core = Arc::new(FakeCore::default());
        let reporter = Arc::new(reporter(&core, limits()));
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let (reporter, cancel) = (reporter.clone(), cancel.clone());
            async move { reporter.run(&cancel).await }
        });
        record_new(&reporter, 3);
        until(|| reporter.reported() == 3).await;
        assert_eq!(core.audit_reports().len(), 1);
        assert_eq!(core.audit_reports()[0].events.len(), 3);
        cancel.cancel();
        task.await.unwrap();

        // A full batch goes at once, long before the interval.
        let core = Arc::new(FakeCore::default());
        let reporter = Arc::new(self::reporter(
            &core,
            ReportLimits {
                flush: Duration::from_secs(60),
                batch_max: 4,
                ..limits()
            },
        ));
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let (reporter, cancel) = (reporter.clone(), cancel.clone());
            async move { reporter.run(&cancel).await }
        });
        record_new(&reporter, 3);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(core.audit_reports().is_empty(), "three of four: not yet");
        record_new(&reporter, 1);
        until(|| reporter.reported() == 4).await;
        assert_eq!(core.audit_reports()[0].events.len(), 4);
        cancel.cancel();
        task.await.unwrap();
    }

    /// A flush sends everything, in batches of at most `batch-max`, oldest first.
    #[tokio::test]
    async fn batches_hold_at_most_the_max_in_order() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(
            &core,
            ReportLimits {
                batch_max: 2,
                ..limits()
            },
        );
        let users: Vec<Uuid> = (0..5).map(|_| Uuid::now_v7()).collect();
        for user in &users {
            reporter.record(&denial(*user), Timestamp::now());
        }
        while reporter.send_next(None).await {}
        let reports = core.audit_reports();
        assert_eq!(reports.iter().map(|r| r.events.len()).collect::<Vec<_>>(), [2, 2, 1]);
        let sent: Vec<Option<Uuid>> = reports
            .iter()
            .flat_map(|r| r.events.iter().map(|e| e.payload.user))
            .collect();
        assert_eq!(sent, users.iter().copied().map(Some).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn retries_once_then_drops_and_counts() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(&core, limits());

        // One failure: the second call carries the same items, and nothing is lost.
        record_new(&reporter, 2);
        core.fail_next_audit_events(1);
        assert!(reporter.send_next(None).await);
        let calls = core.audit_calls();
        assert_eq!(calls.len(), 2);
        let ids = |report: &AuditReport| report.events.iter().map(|e| e.event_id).collect::<Vec<_>>();
        assert_eq!(ids(&calls[0]), ids(&calls[1]));
        assert_eq!(
            serde_json::to_string(&calls[0]).unwrap(),
            serde_json::to_string(&calls[1]).unwrap(),
            "the retry is the identical body"
        );
        assert_eq!(reporter.reported(), 2);
        assert_eq!(reporter.dropped(DROPPED_CORE_UNAVAILABLE), 0);

        // Two failures: the batch goes, counted per item, and no third call is made.
        record_new(&reporter, 3);
        core.fail_next_audit_events(2);
        assert!(reporter.send_next(None).await);
        assert_eq!(core.audit_calls().len(), 4);
        assert_eq!(reporter.dropped(DROPPED_CORE_UNAVAILABLE), 3);
        assert_eq!(reporter.buffered(), 0);
        assert!(!reporter.send_next(None).await, "a dropped batch is not resent");
    }

    /// `400` says the body is wrong: the contract drops it without a retry.
    #[tokio::test]
    async fn a_malformed_answer_drops_without_a_retry() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(&core, limits());
        record_new(&reporter, 2);
        core.refuse_audit_events(true);
        assert!(reporter.send_next(None).await);
        assert_eq!(core.audit_calls().len(), 1);
        assert_eq!(reporter.dropped(DROPPED_MALFORMED), 2);
        assert_eq!(reporter.dropped(DROPPED_CORE_UNAVAILABLE), 0);
    }

    /// A first event that never reached core labels its window's closed event, and the denials
    /// after the loss are still counted there.
    #[tokio::test]
    async fn a_dropped_first_labels_the_summary() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(&core, limits());
        let user = Uuid::now_v7();
        reporter.record(&denial(user), Timestamp::now());
        core.fail_next_audit_events(2);
        assert!(reporter.send_next(None).await);
        reporter.record(&denial(user), Timestamp::now());
        assert_eq!(reporter.buffered(), 0, "it counts in the open window");
        reporter.close_windows(Timestamp::now(), true);
        assert!(reporter.send_next(None).await);
        let reports = core.audit_reports();
        let closed = details(&reports[0].events[0]);
        assert_eq!(closed["repeats"], 1);
        assert_eq!(closed["coalescing"]["incomplete"], true);
        assert_eq!(closed["coalescing"]["lostRepeats"], true);
    }

    #[tokio::test]
    async fn buffer_full_drops_and_counts() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(
            &core,
            ReportLimits {
                buffer_max: 100,
                ..limits()
            },
        );
        let oldest = Uuid::now_v7();
        reporter.record(&denial(oldest), Timestamp::now());
        record_new(&reporter, 99);
        assert_eq!(reporter.buffered(), 100);
        let late = Uuid::now_v7();
        reporter.record(&denial(late), Timestamp::now());
        reporter.record(&denial(Uuid::now_v7()), Timestamp::now());
        assert_eq!(reporter.buffered(), 100);
        assert_eq!(reporter.dropped(DROPPED_BUFFER_FULL), 2);
        assert_eq!(reporter.open_windows(), 100, "a dropped first opens no window");

        // Repeats of an open window need no slot.
        reporter.record(&denial(oldest), Timestamp::now());
        assert_eq!(reporter.dropped(DROPPED_BUFFER_FULL), 2);

        // Drop-new: the oldest item is still there, and the dropped caller reports once room frees.
        while reporter.send_next(None).await {}
        let sent = core.audit_reports();
        assert_eq!(sent[0].events[0].payload.user, Some(oldest));
        reporter.record(&denial(late), Timestamp::now());
        assert_eq!(reporter.buffered(), 1);
    }

    /// The fault matrix's maximum cardinality: a flood of distinct keys holds to the bounds, and
    /// core receives first and closed once per window, with no id twice.
    #[tokio::test]
    async fn a_flood_of_distinct_callers_stays_inside_its_bounds() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(
            &core,
            ReportLimits {
                windows: WindowLimits {
                    length: Duration::from_secs(300),
                    max_open: 100,
                },
                buffer_max: 300,
                ..limits()
            },
        );
        for _ in 0..50 {
            record_new(&reporter, 20);
            assert!(reporter.buffered() <= 300);
            assert!(reporter.open_windows() <= 100);
            while reporter.send_next(None).await {}
        }
        reporter.shutdown(Instant::now() + Duration::from_secs(5)).await;
        let mut phases: HashMap<String, Vec<String>> = HashMap::new();
        let mut ids = std::collections::HashSet::new();
        for item in core.audit_reports().iter().flat_map(|r| r.events.iter()) {
            assert!(ids.insert(item.event_id), "one id twice");
            let coalescing = &details(item)["coalescing"];
            phases
                .entry(coalescing["windowId"].as_str().unwrap().to_owned())
                .or_default()
                .push(coalescing["phase"].as_str().unwrap().to_owned());
        }
        assert_eq!(phases.len(), 1000);
        assert!(phases.values().all(|p| p == &["first", "closed"]), "{phases:?}");
    }

    #[tokio::test]
    async fn flushes_on_shutdown() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(&core, limits());
        record_new(&reporter, 2);
        reporter.shutdown(Instant::now() + Duration::from_secs(5)).await;
        let phases: Vec<String> = core
            .audit_reports()
            .iter()
            .flat_map(|r| r.events.iter())
            .map(|e| details(e)["coalescing"]["phase"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(phases.iter().filter(|p| *p == "first").count(), 2);
        assert_eq!(
            phases.iter().filter(|p| *p == "closed").count(),
            2,
            "open windows close"
        );
        assert_eq!(reporter.open_windows(), 0);
        assert_eq!(reporter.buffered(), 0);
    }

    /// More windows than the buffer holds: closed events get room as batches leave.
    #[tokio::test]
    async fn shutdown_closes_more_windows_than_the_buffer_holds() {
        let core = Arc::new(FakeCore::default());
        let reporter = reporter(
            &core,
            ReportLimits {
                buffer_max: 100,
                batch_max: 50,
                ..limits()
            },
        );
        record_new(&reporter, 100);
        while reporter.send_next(None).await {}
        record_new(&reporter, 100);
        reporter.shutdown(Instant::now() + Duration::from_secs(5)).await;
        assert_eq!(reporter.reported(), 400);
        assert_eq!(reporter.dropped(DROPPED_CORE_UNAVAILABLE), 0);
    }

    /// A core that hangs cannot hold shutdown past its deadline, and what is left is counted.
    #[tokio::test]
    async fn shutdown_stops_at_the_deadline_and_counts_what_is_left() {
        let core = Arc::new(HangingCore(FakeCoreCalls::default()));
        let reporter = Reporter::new(core.clone(), Live::fixed(limits()));
        record_new(&reporter, 3);
        let started = std::time::Instant::now();
        reporter.shutdown(Instant::now() + Duration::from_millis(200)).await;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(reporter.buffered(), 0);
        assert_eq!(reporter.open_windows(), 0);
        // Three firsts and their closed events, each counted once.
        assert_eq!(reporter.dropped(DROPPED_CORE_UNAVAILABLE), 6);
    }

    #[tokio::test]
    async fn the_task_closes_windows_past_their_deadline() {
        let core = Arc::new(FakeCore::default());
        let reporter = Arc::new(self::reporter(&core, limits()));
        let long_ago = Timestamp::now().checked_sub(Duration::from_secs(600)).unwrap();
        reporter.record(&denial(Uuid::now_v7()), long_ago);
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let (reporter, cancel) = (reporter.clone(), cancel.clone());
            async move { reporter.run(&cancel).await }
        });
        until(|| reporter.reported() == 2).await;
        assert_eq!(reporter.open_windows(), 0);
        cancel.cancel();
        task.await.unwrap();
    }

    /// `edge.audit.*` are read for each use, so a value the handler swapped applies at once.
    #[tokio::test]
    async fn a_changed_limit_applies_at_once() {
        let core = Arc::new(FakeCore::default());
        let buffer_max = Arc::new(AtomicUsize::new(100));
        let read = buffer_max.clone();
        let reporter = Reporter::new(
            core,
            Live::from_fn(move || ReportLimits {
                buffer_max: read.load(Ordering::SeqCst),
                ..limits()
            }),
        );
        record_new(&reporter, 3);
        buffer_max.store(3, Ordering::SeqCst);
        record_new(&reporter, 1);
        assert_eq!(reporter.buffered(), 3);
        assert_eq!(reporter.dropped(DROPPED_BUFFER_FULL), 1);
    }

    /// R8: a denial does not wait for core, however long core takes.
    #[tokio::test]
    async fn core_down_never_delays_the_answer() {
        let core = Arc::new(HangingCore(FakeCoreCalls::default()));
        let reporter = Arc::new(Reporter::new(
            core.clone(),
            Live::fixed(ReportLimits {
                batch_max: 1,
                ..limits()
            }),
        ));
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let (reporter, cancel) = (reporter.clone(), cancel.clone());
            async move { reporter.run(&cancel).await }
        });
        record_new(&reporter, 1);
        until(|| (core.0).0.load(Ordering::SeqCst) == 1).await;
        // The sender is inside a call that never ends; a denial still takes no time.
        let started = std::time::Instant::now();
        record_new(&reporter, 50);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(reporter.buffered(), 50);
        task.abort();
    }

    #[test]
    fn the_body_is_the_contract_shape() {
        let body = serde_json::to_value(AuditReport { events: Vec::new() }).unwrap();
        assert_eq!(body, serde_json::json!({"events": []}));
    }
}
