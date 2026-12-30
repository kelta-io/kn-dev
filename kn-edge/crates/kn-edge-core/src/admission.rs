//! The edge's half of rate admission (kn-dev spec p2/18): the context, the per-realm sequences,
//! the deny memo and the bounded calls to Core's ledger.
//!
//! Core decides every finite path. The edge holds no allowance: without a context a finite
//! request answers `503`, and a request never waits for one. An unlimited path reaches none of
//! this; see the checks in [`crate::pipeline`].

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::future::BoxFuture;
use http::header::{HeaderName, RETRY_AFTER};
use http::{HeaderMap, HeaderValue};
use kn_rate::Key;
use kn_rate::policy::{AUTHORITY_INSTALLED, Surface};
use kn_rate::wire::{
    Admission, CloseThrough, CloseThroughKind, Context, ContextCreate, ContextCreateKind, ContextRenew,
    ContextRenewKind, Decision, Guest, LimitingKey, Phase, Postauth, Preauth, RENEW_AFTER_MS, Realm, Verdict, WINDOW,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::clients::{CoreApi, RateError};
use crate::guest::{GuestDebit, GuestLedger, LedgerAnswer};
use crate::settings::EdgeSettings;

/// `edge.rate-limit.admission-timeout-ms`.
pub const ADMISSION_TIMEOUT: &str = "edge.rate-limit.admission-timeout-ms";
/// `edge.rate-limit.max-active-keys`.
pub const MAX_ACTIVE_KEYS: &str = "edge.rate-limit.max-active-keys";

/// The most realms a context holds: every active tenant and the one IP realm.
const MAX_REALMS: usize = 4097;
/// How often the supervisor looks at the context.
const TICK: Duration = Duration::from_secs(1);

/// A refusal by a budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Denial {
    /// The denying key.
    pub key: LimitingKey,
    /// Its burst; `0` on a budget of zero.
    pub burst: u64,
    /// The wait, rounded up; `None` on a budget of zero.
    pub retry_after_ms: Option<u64>,
}

/// `X-RateLimit-Limit`.
pub const LIMIT_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-limit");
/// `X-RateLimit-Remaining`.
pub const REMAINING_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-remaining");
/// `X-RateLimit-Reset`.
pub const RESET_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-reset");

/// The headers of a `429`: the wait rounds up to at least one second, and a budget of zero has
/// neither `Reset` nor `Retry-After`, since nothing refills.
pub fn denial_headers(denial: &Denial, now: i64, headers: &mut HeaderMap) {
    headers.insert(LIMIT_HEADER, HeaderValue::from(denial.burst));
    headers.insert(REMAINING_HEADER, HeaderValue::from(0));
    if let Some(ms) = denial.retry_after_ms {
        let seconds = ms.div_ceil(1000).max(1);
        headers.insert(RETRY_AFTER, HeaderValue::from(seconds));
        let reset = now.saturating_add(i64::try_from(seconds).unwrap_or(i64::MAX));
        headers.insert(RESET_HEADER, HeaderValue::from(reset));
    }
}

/// The headers of a finite success. `Reset` estimates when the burst is whole again.
pub fn allowance_headers(allowance: &Allowance, now: i64, headers: &mut HeaderMap) {
    headers.insert(LIMIT_HEADER, HeaderValue::from(allowance.burst));
    headers.insert(REMAINING_HEADER, HeaderValue::from(allowance.remaining));
    let spent = u128::from(allowance.burst.saturating_sub(allowance.remaining));
    let wait = (spent * u128::from(allowance.period_ns)).div_ceil(1_000_000_000);
    let reset = now.saturating_add(i64::try_from(wait).unwrap_or(i64::MAX));
    headers.insert(RESET_HEADER, HeaderValue::from(reset));
}

/// A finite success, for `X-RateLimit-*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    /// The reported key's burst.
    pub burst: u64,
    /// How many more would pass now.
    pub remaining: u64,
    /// One credit's period, for the estimated reset.
    pub period_ns: u64,
}

/// What a bundle got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Every key debited.
    Allow(Allowance),
    /// No key debited.
    Deny(Denial),
    /// No decision: `503`.
    Unavailable,
}

/// The sequences of one realm. A sequence is terminal once its call ended, however it ended; the
/// watermark only passes terminal sequences, so a closed one can never be forwarded.
#[derive(Debug, Default)]
struct Sequences {
    last: u64,
    closed: u64,
    finished: BTreeSet<u64>,
    reported: u64,
}

impl Sequences {
    fn issue(&mut self) -> Option<(u64, u64)> {
        let next = self.last.checked_add(1)?;
        if next > self.closed.saturating_add(WINDOW) {
            return None;
        }
        self.last = next;
        Some((next, self.closed))
    }

    fn finish(&mut self, sequence: u64) {
        self.finished.insert(sequence);
        while self.finished.remove(&(self.closed + 1)) {
            self.closed += 1;
        }
    }
}

#[derive(Debug)]
struct Held {
    context: Context,
    renew_at: Instant,
    expires_at: Instant,
    realms: HashMap<Realm, Sequences>,
}

impl Held {
    fn new(context: Context, now: Instant) -> Self {
        Self {
            context,
            renew_at: now + Duration::from_millis(context.renew_after_ms),
            expires_at: now + Duration::from_millis(context.lifetime_ms),
            realms: HashMap::new(),
        }
    }
}

#[derive(Debug)]
struct State {
    incarnation: Uuid,
    held: Option<Held>,
    next_create: Instant,
    backoff: Duration,
}

/// A denied key's hold.
#[derive(Clone, Copy, Debug)]
struct Memo {
    revision_hash: u64,
    until: Option<Instant>,
    denial: Denial,
}

/// The rate admission client of one edge process.
pub struct RateAdmission {
    core: Arc<dyn CoreApi>,
    settings: EdgeSettings,
    state: Mutex<State>,
    memo: Mutex<HashMap<String, Memo>>,
}

impl std::fmt::Debug for RateAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RateAdmission").finish_non_exhaustive()
    }
}

/// Marks a sequence terminal when its call ends, a dropped request's included.
struct Ticket {
    admission: Arc<RateAdmission>,
    context: Uuid,
    realm: Realm,
    sequence: u64,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut state = self.admission.state();
        if let Some(held) = state
            .held
            .as_mut()
            .filter(|held| held.context.context_id == self.context)
            && let Some(sequences) = held.realms.get_mut(&self.realm)
        {
            sequences.finish(self.sequence);
        }
    }
}

/// The revision's memo tag: an entry of another policy is no entry.
fn tag(revision: &str) -> u64 {
    revision.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What the bundle's calls share.
#[derive(Clone, Copy, Debug)]
struct Issued {
    context: Uuid,
    sequence: u64,
    closed_through: u64,
    timeout_ms: u64,
}

impl RateAdmission {
    /// A client of `core`, with a fresh incarnation.
    pub fn new(core: Arc<dyn CoreApi>, settings: EdgeSettings) -> Arc<Self> {
        Arc::new(Self {
            core,
            settings,
            state: Mutex::new(State {
                incarnation: Uuid::now_v7(),
                held: None,
                next_create: Instant::now(),
                backoff: TICK,
            }),
            memo: Mutex::new(HashMap::new()),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn memo(&self) -> MutexGuard<'_, HashMap<String, Memo>> {
        self.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn timeout(&self) -> Duration {
        self.settings.platform().millis(ADMISSION_TIMEOUT)
    }

    fn installed(&self) -> bool {
        self.settings
            .platform()
            .view()
            .effective(AUTHORITY_INSTALLED)
            .is_ok_and(|effective| effective.value.as_bool() == Some(true))
    }

    /// Whether this process holds a context it can use now.
    pub fn has_context(&self) -> bool {
        self.state()
            .held
            .as_ref()
            .is_some_and(|held| Instant::now() < held.expires_at)
    }

    /// Clears the memo: a policy change or a `reloaded` delivery.
    pub fn clear_memo(&self) {
        self.memo().clear();
    }

    /// The startup attempt: at most one call, bounded by the admission timeout. Readiness waits
    /// for it to end, never for it to succeed.
    pub async fn startup(&self) {
        if self.installed() {
            self.create().await;
        }
    }

    /// Keeps the context until `cancel`: creates, renews, closes idle realms.
    pub async fn supervise(self: Arc<Self>, cancel: CancellationToken) {
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = cancel.cancelled() => return,
                _ = interval.tick() => {}
            }
            self.tick().await;
        }
    }

    /// One supervisor pass.
    pub async fn tick(&self) {
        let now = Instant::now();
        let (due_create, due_renew) = {
            let mut state = self.state();
            if state.held.as_ref().is_some_and(|held| now >= held.expires_at) {
                state.held = None;
            }
            match &state.held {
                None => (now >= state.next_create, None),
                Some(held) => (false, (now >= held.renew_at).then_some(held.context.context_id)),
            }
        };
        if due_create && self.installed() {
            self.create().await;
        }
        if let Some(context) = due_renew {
            self.renew(context).await;
            self.close_idle().await;
        }
    }

    async fn create(&self) {
        let incarnation = self.state().incarnation;
        let body = ContextCreate {
            kind: ContextCreateKind::Kind,
            incarnation_id: incarnation,
        };
        let answer = self.core.rate_context_create(&body, self.timeout()).await;
        let mut state = self.state();
        match answer {
            Ok(context) => {
                state.held = Some(Held::new(context, Instant::now()));
                state.backoff = TICK;
            }
            Err(error) => {
                // Only Core's proof ends an incarnation: a lost reply retries the same one.
                if matches!(&error, RateError::Refused(reason) if reason == "fenced") {
                    state.incarnation = Uuid::now_v7();
                }
                tracing::debug!(%error, "rate admission context not created");
                state.next_create = Instant::now() + state.backoff;
                state.backoff = (state.backoff * 2).min(Duration::from_millis(RENEW_AFTER_MS));
            }
        }
    }

    async fn renew(&self, context: Uuid) {
        let answer = self
            .core
            .rate_context_renew(
                &ContextRenew {
                    kind: ContextRenewKind::Kind,
                    context_id: context,
                },
                self.timeout(),
            )
            .await;
        let mut state = self.state();
        let Some(held) = state.held.as_mut().filter(|held| held.context.context_id == context) else {
            return;
        };
        let now = Instant::now();
        match answer {
            Ok(renewed) => {
                held.renew_at = now + Duration::from_millis(renewed.renew_after_ms);
                held.expires_at = now + Duration::from_millis(renewed.lifetime_ms);
            }
            Err(RateError::Refused(_)) => {
                state.held = None;
                state.next_create = now;
            }
            Err(RateError::Call(_)) => held.renew_at = now + TICK,
        }
    }

    /// One coalesced close per dirty realm: a control call, never on a request's path.
    async fn close_idle(&self) {
        let dirty: Vec<CloseThrough> = {
            let mut state = self.state();
            let Some(held) = state.held.as_mut() else {
                return;
            };
            let context_id = held.context.context_id;
            held.realms
                .iter_mut()
                .filter(|(_, sequences)| sequences.closed > sequences.reported)
                .map(|(realm, sequences)| {
                    sequences.reported = sequences.closed;
                    CloseThrough {
                        kind: CloseThroughKind::Kind,
                        context_id,
                        realm: *realm,
                        closed_through: sequences.closed,
                    }
                })
                .collect()
        };
        for close in dirty {
            if let Err(error) = self.core.rate_close_through(&close, self.timeout()).await {
                tracing::debug!(%error, "rate admission close not sent");
            }
        }
    }

    fn held_denial(&self, keys: &[Key], revision: u64) -> Option<Denial> {
        let now = Instant::now();
        let mut memo = self.memo();
        for key in keys {
            let Some(entry) = memo.get(&key.hash).copied() else {
                continue;
            };
            if entry.revision_hash == revision && entry.until.is_none_or(|until| now < until) {
                return Some(entry.denial);
            }
            memo.remove(&key.hash);
        }
        None
    }

    fn hold(&self, keys: &[Key], revision: u64, denial: Denial, timeout: Duration) {
        let until = match denial.retry_after_ms {
            None => None,
            Some(ms) if Duration::from_millis(ms) >= timeout => Some(Instant::now() + Duration::from_millis(ms)),
            Some(_) => return,
        };
        let Some(key) = keys.iter().find(|key| LimitingKey::from(key.kind) == denial.key) else {
            return;
        };
        let bound = usize::try_from(self.settings.platform().u64(MAX_ACTIVE_KEYS)).unwrap_or(usize::MAX);
        let mut memo = self.memo();
        if memo.len() >= bound
            && let Some(evicted) = memo.keys().next().cloned()
        {
            memo.remove(&evicted);
        }
        memo.insert(
            key.hash.clone(),
            Memo {
                revision_hash: revision,
                until,
                denial,
            },
        );
    }

    fn issue(self: &Arc<Self>, realm: Realm, timeout: Duration) -> Option<(Issued, Ticket)> {
        let mut state = self.state();
        let held = state.held.as_mut().filter(|held| Instant::now() < held.expires_at)?;
        if !held.realms.contains_key(&realm) && held.realms.len() >= MAX_REALMS {
            return None;
        }
        let context = held.context.context_id;
        let (sequence, closed_through) = held.realms.entry(realm).or_default().issue()?;
        if let Some(sequences) = held.realms.get_mut(&realm) {
            sequences.reported = sequences.reported.max(closed_through);
        }
        let issued = Issued {
            context,
            sequence,
            closed_through,
            timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
        };
        let ticket = Ticket {
            admission: self.clone(),
            context,
            realm,
            sequence,
        };
        Some((issued, ticket))
    }

    /// One bundle: the memo, then one bounded call, no retry. `keys` is what this view computes;
    /// Core recomputes them.
    async fn call(
        self: &Arc<Self>,
        keys: &[Key],
        revision: &str,
        realm: Realm,
        phase: Phase,
        build: impl FnOnce(Issued) -> Admission,
    ) -> Answer {
        let tagged = tag(revision);
        if let Some(denial) = self.held_denial(keys, tagged) {
            return Answer::Deny(denial);
        }
        let timeout = self.timeout();
        let Some((issued, ticket)) = self.issue(realm, timeout) else {
            return Answer::Unavailable;
        };
        let body = build(issued);
        let reply = tokio::time::timeout(timeout, self.core.rate_admit(&body, timeout)).await;
        let reply = match reply {
            Ok(Ok(decision)) => decision,
            Ok(Err(RateError::Refused(reason))) => {
                if matches!(reason.as_str(), "context" | "fenced" | "recovering") {
                    let mut state = self.state();
                    state.held = None;
                    state.next_create = Instant::now();
                }
                tracing::debug!(%reason, "rate admission refused");
                return Answer::Unavailable;
            }
            Ok(Err(RateError::Call(error))) => {
                tracing::debug!(%error, "rate admission call failed");
                return Answer::Unavailable;
            }
            Err(_) => return Answer::Unavailable,
        };
        drop(ticket);
        if !echoes(&reply, &issued, revision, realm, phase) {
            tracing::warn!("rate admission reply does not match its request");
            return Answer::Unavailable;
        }
        match reply.decision {
            Verdict::Allow => match (reply.burst, reply.remaining) {
                (Some(burst), Some(remaining)) => Answer::Allow(Allowance {
                    burst,
                    remaining,
                    period_ns: keys
                        .iter()
                        .find(|key| key.rate.burst == burst)
                        .map_or(0, |key| key.rate.period_ns),
                }),
                _ => Answer::Unavailable,
            },
            Verdict::Deny => {
                let denial = Denial {
                    key: reply.limiting_key,
                    burst: reply.burst.unwrap_or(0),
                    retry_after_ms: reply.retry_after_ms,
                };
                self.hold(keys, tagged, denial, timeout);
                Answer::Deny(denial)
            }
        }
    }

    /// The address bundle.
    pub async fn preauth(self: &Arc<Self>, keys: &[Key], revision: &str, facts: &PreauthRequest) -> Answer {
        self.call(keys, revision, Realm::Ip, Phase::Preauth, |issued| {
            Admission::Preauth(Preauth {
                context_id: issued.context,
                sequence: issued.sequence,
                closed_through: issued.closed_through,
                policy_revision: revision.to_owned(),
                timeout_ms: issued.timeout_ms,
                method: facts.method.clone(),
                surface: facts.surface,
                path: facts.path.clone(),
                origin_path: facts.origin_path.clone(),
                client_ip: facts.client_ip.clone(),
                login_get: facts.login_get,
                pat_lookup: facts.pat_lookup,
                url_client: facts.url_client,
            })
        })
        .await
    }

    /// The tenant and member bundle. `node` is the credential's verified `nid` (kn-dev spec p9/11
    /// R21): core adds the node key of its nearest share, which this view never computes. `app` is
    /// an `app` token's client id (spec p10/15 R17): core adds the app's key the same way.
    pub async fn postauth(
        self: &Arc<Self>,
        keys: &[Key],
        revision: &str,
        request: &TenantRequest,
        user: Uuid,
        node: Uuid,
        app: Option<&str>,
    ) -> Answer {
        let realm = Realm::Tenant {
            tenant_id: request.tenant,
        };
        self.call(keys, revision, realm, Phase::Postauth, |issued| {
            Admission::Postauth(Postauth {
                context_id: issued.context,
                sequence: issued.sequence,
                closed_through: issued.closed_through,
                policy_revision: revision.to_owned(),
                timeout_ms: issued.timeout_ms,
                method: request.method.clone(),
                surface: request.surface,
                path: request.path.clone(),
                tenant_id: request.tenant,
                user_id: user,
                org_node_id: Some(node),
                app_id: app.map(str::to_owned),
            })
        })
        .await
    }

    /// The anonymous bundle.
    pub async fn guest(self: &Arc<Self>, keys: &[Key], revision: &str, request: &TenantRequest) -> Answer {
        let realm = Realm::Tenant {
            tenant_id: request.tenant,
        };
        self.call(keys, revision, realm, Phase::Postauth, |issued| {
            Admission::Guest(Guest {
                context_id: issued.context,
                sequence: issued.sequence,
                closed_through: issued.closed_through,
                policy_revision: revision.to_owned(),
                timeout_ms: issued.timeout_ms,
                method: request.method.clone(),
                surface: request.surface,
                path: request.path.clone(),
                tenant_id: request.tenant,
            })
        })
        .await
    }
}

/// A reply is this call's only if all five echoes match.
fn echoes(reply: &Decision, issued: &Issued, revision: &str, realm: Realm, phase: Phase) -> bool {
    reply.context_id == issued.context
        && reply.sequence == issued.sequence
        && reply.policy_revision == revision
        && reply.realm == realm
        && reply.phase == phase
}

/// A preauth request's facts on the wire.
#[derive(Clone, Debug)]
pub struct PreauthRequest {
    /// The method.
    pub method: String,
    /// `app` or `issuer`.
    pub surface: Surface,
    /// The path relative to `surface`.
    pub path: String,
    /// The path from the origin.
    pub origin_path: String,
    /// The trusted address, as a literal.
    pub client_ip: String,
    /// `GET` or `HEAD` of the canonical sign-in page.
    pub login_get: bool,
    /// The request would reach a real PAT lookup.
    pub pat_lookup: bool,
    /// A URL client's authorization request (kn-dev spec p8/07 C8, `kn_rate::url_client_request`).
    pub url_client: bool,
}

/// A request in a tenant's realm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantRequest {
    /// The target tenant.
    pub tenant: Uuid,
    /// The method.
    pub method: String,
    /// `app` or `issuer`.
    pub surface: Surface,
    /// The path relative to `surface`.
    pub path: String,
}

/// The durable guest debit: spec p2/25's seam, on the ledger.
#[derive(Clone, Debug)]
pub struct LedgerGuests(pub Arc<RateAdmission>);

impl GuestLedger for LedgerGuests {
    fn debit(&self, debit: GuestDebit) -> BoxFuture<'_, LedgerAnswer> {
        async move {
            let keys = kn_rate::guest_request_keys(
                &debit.policy,
                &debit.request.method,
                debit.request.surface,
                &debit.request.path,
            );
            match self.0.guest(&keys, &debit.policy.revision(), &debit.request).await {
                Answer::Allow(_) => LedgerAnswer::Debited,
                Answer::Deny(denial) => LedgerAnswer::Spent(denial),
                Answer::Unavailable => LedgerAnswer::Unavailable,
            }
        }
        .boxed()
    }
}

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    use kn_rate::wire::DecisionKind;

    use super::*;

    #[test]
    fn the_watermark_only_passes_terminal_sequences() {
        let mut sequences = Sequences::default();
        let first = sequences.issue();
        let second = sequences.issue();
        assert_eq!(first, Some((1, 0)));
        assert_eq!(second, Some((2, 0)));
        sequences.finish(2);
        assert_eq!(sequences.closed, 0);
        sequences.finish(1);
        assert_eq!(sequences.closed, 2);
        assert_eq!(sequences.issue(), Some((3, 2)));
    }

    #[test]
    fn an_open_oldest_sequence_fills_the_window() {
        let mut sequences = Sequences::default();
        for _ in 0..WINDOW {
            assert!(sequences.issue().is_some());
        }
        assert_eq!(sequences.issue(), None);
        sequences.finish(1);
        assert!(sequences.issue().is_some());
    }

    #[test]
    fn a_reply_matches_only_on_all_five_echoes() {
        let context = Uuid::now_v7();
        let issued = Issued {
            context,
            sequence: 7,
            closed_through: 0,
            timeout_ms: 250,
        };
        let decision = Decision {
            kind: DecisionKind::Kind,
            context_id: context,
            sequence: 7,
            policy_revision: "r".to_owned(),
            decision: Verdict::Allow,
            limiting_key: LimitingKey::None,
            burst: Some(1),
            remaining: Some(0),
            retry_after_ms: None,
            phase: Phase::Preauth,
            realm: Realm::Ip,
        };
        assert!(echoes(&decision, &issued, "r", Realm::Ip, Phase::Preauth));
        assert!(!echoes(&decision, &issued, "s", Realm::Ip, Phase::Preauth));
        assert!(!echoes(&decision, &issued, "r", Realm::Ip, Phase::Postauth));
        let tenant = Realm::Tenant { tenant_id: context };
        assert!(!echoes(&decision, &issued, "r", tenant, Phase::Preauth));
    }
}
