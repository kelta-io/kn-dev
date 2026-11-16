//! One socket's parts that need no network (spec p2/02 → Backpressure and liveness): the send
//! queue (a full queue becomes one `resync`), the liveness rule (no frame for two ping
//! intervals ends the socket) and the client message rate.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use crate::protocol;

/// A no-I/O notification admission check retained until the socket actually sends it.
/// Production guards hold only a weak hub reference, so queued frames cannot retain sockets.
#[derive(Clone)]
pub struct NotificationGuard(Arc<dyn Fn() -> bool + Send + Sync>);

impl NotificationGuard {
    /// Explicitly constructed by the realtime delivery path from its captured scope epoch.
    pub fn new(current: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(current))
    }
    /// Rechecks admission without network/database work.
    pub fn current(&self) -> bool {
        (self.0)()
    }
}

impl std::fmt::Debug for NotificationGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("NotificationGuard").finish()
    }
}
impl PartialEq for NotificationGuard {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for NotificationGuard {}

/// What the socket sends next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outgoing {
    /// A text frame.
    Text(String),
    /// A record notification whose scope must still be current immediately before send.
    GuardedText(String, NotificationGuard),
    /// A close frame with its code and reason; nothing is sent after it.
    Close(u16, String),
}

/// What a push did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    /// Queued.
    Queued,
    /// The queue was full: its `n` messages were dropped and one `resync` replaced them.
    Overflowed(usize),
    /// The socket is closing; nothing was queued.
    Closing,
}

#[derive(Debug)]
struct Queued {
    text: String,
    guard: Option<NotificationGuard>,
    control: bool,
}

impl Queued {
    fn resync() -> Self {
        Self {
            text: protocol::resync(),
            guard: None,
            control: true,
        }
    }
}

#[derive(Debug)]
struct State {
    messages: VecDeque<Queued>,
    resync_pending: bool,
    close: Option<(u16, String)>,
    capacity: usize,
}

/// A socket's bounded send queue (`realtime.socket.send-queue-messages`). The consumer and the
/// socket's own replies push into it; the socket's task drains it. A close request goes first.
#[derive(Debug)]
pub struct SendQueue {
    state: Mutex<State>,
    notify: Notify,
}

impl SendQueue {
    /// An empty queue of `capacity` messages (at least one).
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(State {
                messages: VecDeque::new(),
                resync_pending: false,
                close: None,
                capacity: capacity.max(1),
            }),
            notify: Notify::new(),
        }
    }

    /// Everything queued, in order.
    #[cfg(test)]
    pub(crate) fn drain_for_test(&self) -> Vec<String> {
        self.lock().messages.drain(..).map(|queued| queued.text).collect()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `text`. When the queue is full it is cleared and one `resync` takes the place of
    /// everything in it (D6): the client refetches instead of being disconnected.
    pub fn push(&self, text: String) -> Pushed {
        self.push_inner(text, None, false)
    }

    /// Queues an explicit protocol control reply. Authorization invalidation preserves it.
    pub fn push_control(&self, text: String) -> Pushed {
        self.push_inner(text, None, true)
    }

    /// Records alone carry this guard; control/resync frames remain unconditional.
    pub fn push_authorized(&self, text: String, guard: NotificationGuard) -> Pushed {
        self.push_inner(text, Some(guard), false)
    }

    fn push_inner(&self, text: String, guard: Option<NotificationGuard>, control: bool) -> Pushed {
        let pushed = {
            let mut state = self.lock();
            if state.close.is_some() {
                return Pushed::Closing;
            }
            if state.messages.len() >= state.capacity {
                let dropped = state.messages.len();
                state.messages.clear();
                state.messages.push_back(Queued::resync());
                state.resync_pending = false;
                Pushed::Overflowed(dropped)
            } else {
                state.messages.push_back(Queued { text, guard, control });
                Pushed::Queued
            }
        };
        self.notify.notify_one();
        pushed
    }

    /// Loss/gap invalidation always requests resync while preserving explicit control replies.
    /// Queued records are discarded; a previously dequeued record still has its send guard.
    pub fn invalidate(&self) {
        self.invalidate_inner(true);
    }

    /// A known input change needs resync only when notifications were discarded. Records
    /// arriving while the scope is suspended independently request resync in the registry.
    pub fn invalidate_input(&self) {
        self.invalidate_inner(false);
    }

    fn invalidate_inner(&self, force: bool) {
        {
            let mut state = self.lock();
            if state.close.is_some() {
                return;
            }
            let before = state.messages.len();
            state.messages.retain(|message| message.control);
            let dropped = before != state.messages.len();
            if (force || dropped) && !state.messages.iter().any(|message| message.text == protocol::resync()) {
                if state.messages.len() < state.capacity {
                    state.messages.push_back(Queued::resync());
                } else {
                    state.resync_pending = true;
                }
            }
        }
        self.notify.notify_one();
    }

    /// Asks the socket to close with `code` and `reason`; the first request wins.
    pub fn close(&self, code: u16, reason: &str) {
        {
            let mut state = self.lock();
            if state.close.is_some() {
                return;
            }
            state.close = Some((code, reason.to_owned()));
            state.messages.clear();
        }
        self.notify.notify_one();
    }

    /// `true` once a close was asked for.
    pub fn is_closing(&self) -> bool {
        self.lock().close.is_some()
    }

    fn take(&self) -> Option<Outgoing> {
        let mut state = self.lock();
        if let Some((code, reason)) = &state.close {
            return Some(Outgoing::Close(*code, reason.clone()));
        }
        let next = state.messages.pop_front()?;
        if state.resync_pending {
            state.messages.push_back(Queued::resync());
            state.resync_pending = false;
        }
        Some(match next.guard {
            Some(guard) => Outgoing::GuardedText(next.text, guard),
            None => Outgoing::Text(next.text),
        })
    }

    /// The next thing to send; waits while there is none.
    pub async fn next(&self) -> Outgoing {
        loop {
            let notified = self.notify.notified();
            if let Some(next) = self.take() {
                return next;
            }
            notified.await;
        }
    }

    /// Messages waiting.
    pub fn len(&self) -> usize {
        self.lock().messages.len()
    }

    /// `true` when nothing waits.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The liveness rule: a socket that sent no frame (a pong or anything else) for two ping
/// intervals is dead.
#[derive(Clone, Copy, Debug)]
pub struct Liveness {
    last_seen: Instant,
}

impl Liveness {
    /// Seen at `now`.
    pub fn new(now: Instant) -> Self {
        Self { last_seen: now }
    }

    /// A frame arrived at `now`.
    pub fn seen(&mut self, now: Instant) {
        self.last_seen = now;
    }

    /// `true` when nothing arrived for two `interval`s before `now`.
    pub fn is_dead(&self, now: Instant, interval: Duration) -> bool {
        now.saturating_duration_since(self.last_seen) >= interval * 2
    }
}

/// The client message rate: at most `limit` messages per minute (a fixed window that starts at
/// the window's first message).
#[derive(Clone, Copy, Debug)]
pub struct Rate {
    window_start: Option<Instant>,
    count: u64,
}

/// The rate's window.
pub const RATE_WINDOW: Duration = Duration::from_secs(60);

impl Default for Rate {
    fn default() -> Self {
        Self::new()
    }
}

impl Rate {
    /// No message yet.
    pub fn new() -> Self {
        Self {
            window_start: None,
            count: 0,
        }
    }

    /// Counts one message at `now`; `true` when it is over `limit` in its window.
    pub fn over(&mut self, now: Instant, limit: u64) -> bool {
        match self.window_start {
            Some(start) if now.saturating_duration_since(start) < RATE_WINDOW => self.count += 1,
            _ => {
                self.window_start = Some(now);
                self.count = 1;
            }
        }
        self.count > limit
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// C12, D6: a full queue is cleared and holds one `resync`; it fills again from there.
    #[tokio::test]
    async fn full_queue_becomes_one_resync() {
        let queue = SendQueue::new(3);
        for n in 0..3 {
            assert_eq!(queue.push(format!("e{n}")), Pushed::Queued);
        }
        assert_eq!(queue.push("e3".into()), Pushed::Overflowed(3));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.next().await, Outgoing::Text(protocol::resync()));
        assert_eq!(queue.push("e4".into()), Pushed::Queued);
        assert_eq!(queue.next().await, Outgoing::Text("e4".into()));
        queue.close(4001, "token expired");
        queue.close(1012, "service restart");
        assert_eq!(queue.push("e5".into()), Pushed::Closing);
        assert_eq!(queue.next().await, Outgoing::Close(4001, "token expired".into()));
    }

    /// C12: no frame for two ping intervals is a dead socket; any frame keeps it alive.
    #[tokio::test(start_paused = true)]
    async fn no_pong_for_two_intervals_closes() {
        let interval = Duration::from_secs(30);
        let start = Instant::now();
        let mut live = Liveness::new(start);
        assert!(!live.is_dead(start + interval, interval));
        assert!(!live.is_dead(start + interval * 2 - Duration::from_millis(1), interval));
        assert!(live.is_dead(start + interval * 2, interval));
        live.seen(start + interval);
        assert!(!live.is_dead(start + interval * 2, interval));
        assert!(live.is_dead(start + interval * 3, interval));
    }

    /// The rate limit counts messages per minute.
    #[tokio::test(start_paused = true)]
    async fn rate_counts_per_minute() {
        let start = Instant::now();
        let mut rate = Rate::new();
        for _ in 0..10 {
            assert!(!rate.over(start, 10));
        }
        assert!(rate.over(start + Duration::from_secs(59), 10));
        assert!(!rate.over(start + RATE_WINDOW, 10));
    }

    /// A waiting socket wakes on a push.
    #[tokio::test]
    async fn next_waits_for_a_push() {
        let queue = std::sync::Arc::new(SendQueue::new(4));
        let waiter = tokio::spawn({
            let queue = queue.clone();
            async move { queue.next().await }
        });
        tokio::task::yield_now().await;
        queue.push("hello".into());
        assert_eq!(waiter.await.unwrap(), Outgoing::Text("hello".into()));
    }

    #[tokio::test]
    async fn queued_notification_keeps_its_guard_until_actual_send_and_invalidation_resyncs() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let current = Arc::new(AtomicBool::new(true));
        let captured = current.clone();
        let queue = SendQueue::new(4);
        queue.push_authorized(
            "record notification".into(),
            NotificationGuard::new(move || captured.load(Ordering::SeqCst)),
        );
        let Outgoing::GuardedText(text, guard) = queue.next().await else {
            panic!("notification lost its guard");
        };
        assert_eq!(text, "record notification");
        assert!(guard.current());
        // Even a frame already dequeued before the observed transition cannot pass its
        // send-time guard after the transition.
        current.store(false, Ordering::SeqCst);
        assert!(!guard.current());
        queue.push("queued old record".into());
        queue.invalidate();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.next().await, Outgoing::Text(protocol::resync()));
        assert!(queue.is_empty());
    }
    #[tokio::test]
    async fn input_invalidation_preserves_controls_and_only_resyncs_discarded_records() {
        let queue = SendQueue::new(4);
        queue.invalidate_input();
        assert!(
            queue.is_empty(),
            "known change with no missed record needs no unsolicited resync"
        );
        let error = "required forbidden control".to_owned();
        queue.push_control(error.clone());
        queue.push_authorized("old private record".into(), NotificationGuard::new(|| true));
        queue.invalidate_input();
        queue.invalidate_input();
        assert_eq!(queue.next().await, Outgoing::Text(error));
        assert_eq!(queue.next().await, Outgoing::Text(protocol::resync()));
        assert!(
            queue.is_empty(),
            "discarded records never survive and resync is deduplicated"
        );
    }

    #[tokio::test]
    async fn forced_resync_preserves_a_full_control_queue_without_exceeding_capacity() {
        let queue = SendQueue::new(1);
        queue.push_control("required not-found control".into());
        queue.invalidate();
        queue.invalidate();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.next().await, Outgoing::Text("required not-found control".into()));
        assert_eq!(queue.len(), 1, "one deferred resync takes the newly freed slot");
        assert_eq!(queue.next().await, Outgoing::Text(protocol::resync()));
        assert!(queue.is_empty());
    }
}
