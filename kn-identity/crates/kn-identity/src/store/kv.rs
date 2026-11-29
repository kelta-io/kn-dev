//! The NATS KV buckets (spec p1/09a → Storage, spec p1/09b → Storage): `KN_IDENTITY_PENDING`,
//! `KN_IDENTITY_CODES`, `KN_IDENTITY_SESSIONS`, `KN_IDENTITY_TICKETS` and `KN_IDENTITY_CHALLENGES`
//! (kn-dev spec p5/11), one bucket per kind of state, so a flood of anonymous authorization requests fills only the pending bucket
//! (finding 6).
//!
//! Rules for every call (findings 6 and 7):
//!
//! - **Expiry is in the value**: every value carries `expiresAt` and [`KvStore::read`] refuses an
//!   entry past it as if it were missing. The TTL is cleanup only.
//! - **Single use is a purge at the revision read** with a TTL on the marker, never a delete.
//! - **A code is redeemed by a compare-and-swap update with a new TTL**, a raw JetStream publish
//!   with `Nats-Expected-Last-Subject-Sequence` and `Nats-TTL` ([`Kv::update`]).
//! - **Size** is checked before every write; a full bucket (discard `new`) refuses the write.
//! - **Timeouts**: every call is bounded by `identity.kv.timeout-ms`; a failure or timeout is
//!   [`KvError::Unavailable`] and the caller answers `503`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_nats::jetstream::consumer::{DeliverPolicy, ReplayPolicy, push};
use async_nats::jetstream::context::PublishErrorKind;
use async_nats::jetstream::kv::{self, Operation};
use async_nats::jetstream::{self, stream::StorageType};
use bytes::Bytes;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::Live;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::OnceCell;

use crate::store::sql::UserLock;

/// How long a purge marker stays (the bucket's `max_age` bounds it anyway).
pub const MARKER_TTL: Duration = Duration::from_secs(60);

/// The buckets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Bucket {
    /// Pending authorization requests.
    Pending,
    /// Authorization codes.
    Codes,
    /// Browser sessions.
    Sessions,
    /// Forced password-change tickets (spec p1/09b → Forced change at sign-in).
    Tickets,
    /// Solved bot challenges, each claimed once (kn-dev spec p5/11 → Bot challenge).
    Challenges,
}

impl Bucket {
    /// Every bucket, in provisioning order.
    pub const ALL: [Self; 5] = [
        Self::Pending,
        Self::Codes,
        Self::Sessions,
        Self::Tickets,
        Self::Challenges,
    ];

    /// The bucket name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "KN_IDENTITY_PENDING",
            Self::Codes => "KN_IDENTITY_CODES",
            Self::Sessions => "KN_IDENTITY_SESSIONS",
            Self::Tickets => "KN_IDENTITY_TICKETS",
            Self::Challenges => "KN_IDENTITY_CHALLENGES",
        }
    }

    /// The name in lower case with `-` for `_` (spec 05 Q33's pattern).
    pub fn slug(self) -> String {
        self.name().to_lowercase().replace('_', "-")
    }

    /// The bucket's `max_age`: the largest TTL its settings allow.
    pub fn max_age(self) -> Duration {
        Duration::from_secs(match self {
            // `identity.bot-challenge.ttl-seconds`' maximum is 3600, too.
            Self::Pending | Self::Tickets | Self::Challenges => 3_600,
            Self::Codes => 86_400,
            Self::Sessions => 2_592_000,
        })
    }

    /// The setting of the bucket's `max_bytes`.
    pub fn max_bytes_key(self) -> String {
        format!("identity.stream.{}.max-bytes", self.slug())
    }

    /// The bucket config `kn migrate` provisions.
    pub fn config(self, max_bytes: u64) -> kv::Config {
        kv::Config {
            bucket: self.name().to_owned(),
            description: format!("kn-identity {} (spec p1/09a)", self.slug()),
            history: 1,
            max_age: self.max_age(),
            max_bytes: i64::try_from(max_bytes).unwrap_or(i64::MAX),
            storage: StorageType::File,
            limit_markers: Some(Duration::from_secs(1)),
            ..Default::default()
        }
    }
}

/// One stored value.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The value's bytes.
    pub value: Bytes,
    /// The revision read (the stream sequence).
    pub revision: u64,
}

/// Why a KV call failed.
#[derive(Debug, thiserror::Error)]
pub enum KvError {
    /// `create` found the key.
    #[error("the key exists")]
    Exists,
    /// The revision changed since it was read (another request won).
    #[error("the revision changed")]
    Conflict,
    /// The value is larger than its bound.
    #[error("the value is too large")]
    TooLarge,
    /// NATS failed or timed out, or the bucket is full: answer `503`.
    #[error("KV unavailable: {0}")]
    Unavailable(String),
}

/// The KV operations kn-identity uses. The NATS implementation is [`NatsKv`]; tests use
/// [`MemoryKv`].
pub trait Kv: Send + Sync + 'static {
    /// The live entry of `key`.
    fn get<'a>(&'a self, bucket: Bucket, key: &'a str) -> BoxFuture<'a, Result<Option<Entry>, KvError>>;
    /// Creates `key` with `ttl`; [`KvError::Exists`] when it is there.
    fn create<'a>(
        &'a self,
        bucket: Bucket,
        key: &'a str,
        value: Bytes,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<u64, KvError>>;
    /// Replaces `key` at `revision` with a new TTL; [`KvError::Conflict`] when the revision
    /// changed.
    fn update<'a>(
        &'a self,
        bucket: Bucket,
        key: &'a str,
        value: Bytes,
        revision: u64,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<u64, KvError>>;
    /// Purges `key` at `revision` (any revision when `None`), leaving a marker for
    /// [`MARKER_TTL`]; [`KvError::Conflict`] when the revision changed.
    fn purge<'a>(&'a self, bucket: Bucket, key: &'a str, revision: Option<u64>) -> BoxFuture<'a, Result<(), KvError>>;
    /// The live keys under `filter` (a NATS subject filter relative to the bucket, such as
    /// `u.<tenantId>.<userId>.>`): a headers-only listing, no value read (spec p1/09b →
    /// Listing), bounded as `listing` says. A deleted or purged key is not listed.
    fn keys<'a>(
        &'a self,
        bucket: Bucket,
        filter: &'a str,
        listing: Listing,
    ) -> BoxFuture<'a, Result<Vec<String>, KvError>>;
}

/// The bound of a tenant-wide key listing when `identity.kv.timeout-ms` is shorter: one listing
/// of `u.<tenantId>.>` reads every session key of a tenant, which a per-call KV bound would cut
/// short on a large tenant (review finding 1, `sessions.md` → Listing). It stays under the
/// sweep consumers' 30 s `ack_wait`.
pub const TENANT_LISTING_TIMEOUT: Duration = Duration::from_secs(20);

/// What a key listing covers, which sets its bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    /// One user's keys: `identity.kv.timeout-ms`, as every other call.
    User,
    /// A whole tenant's keys (the sweeps): [`TENANT_LISTING_TIMEOUT`], or
    /// `identity.kv.timeout-ms` when that is longer.
    Tenant,
}

impl Listing {
    /// The bound of this listing when every other KV call has `call`.
    pub fn bound(self, call: Duration) -> Duration {
        match self {
            Self::User => call,
            Self::Tenant => call.max(TENANT_LISTING_TIMEOUT),
        }
    }
}

/// A value with its own expiry.
pub trait Expires {
    /// When the value stops being valid.
    fn expires_at(&self) -> Timestamp;
}

/// The typed layer over a [`Kv`]: JSON values, expiry in the value, size checks.
#[derive(Clone)]
pub struct KvStore {
    kv: Arc<dyn Kv>,
}

impl std::fmt::Debug for KvStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KvStore").finish_non_exhaustive()
    }
}

/// A value read with its revision.
#[derive(Debug)]
pub struct Read<T> {
    /// The value.
    pub value: T,
    /// Its revision.
    pub revision: u64,
}

impl KvStore {
    /// Over `kv`.
    pub fn new(kv: Arc<dyn Kv>) -> Self {
        Self { kv }
    }

    /// The value of `key`, if present, readable and not past its `expiresAt` at `now`.
    pub async fn read<T: DeserializeOwned + Expires>(
        &self,
        bucket: Bucket,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Read<T>>, KvError> {
        let Some(entry) = self.kv.get(bucket, key).await? else {
            return Ok(None);
        };
        let Ok(value) = serde_json::from_slice::<T>(&entry.value) else {
            tracing::warn!(bucket = bucket.name(), "unreadable KV value ignored");
            return Ok(None);
        };
        if value.expires_at() <= now {
            return Ok(None);
        }
        Ok(Some(Read {
            value,
            revision: entry.revision,
        }))
    }

    fn encode<T: Serialize>(value: &T, max_bytes: usize) -> Result<Bytes, KvError> {
        let bytes = serde_json::to_vec(value).map_err(|e| KvError::Unavailable(e.to_string()))?;
        if bytes.len() > max_bytes {
            return Err(KvError::TooLarge);
        }
        Ok(Bytes::from(bytes))
    }

    /// Creates `key` holding `value`, at most `max_bytes` long, with `ttl`.
    pub async fn create<T: Serialize>(
        &self,
        bucket: Bucket,
        key: &str,
        value: &T,
        ttl: Duration,
        max_bytes: usize,
    ) -> Result<u64, KvError> {
        let bytes = Self::encode(value, max_bytes)?;
        self.kv.create(bucket, key, bytes, ttl).await
    }

    /// Replaces `key` at `revision` (compare-and-swap) with `ttl`.
    pub async fn update<T: Serialize>(
        &self,
        bucket: Bucket,
        key: &str,
        value: &T,
        revision: u64,
        ttl: Duration,
        max_bytes: usize,
    ) -> Result<u64, KvError> {
        let bytes = Self::encode(value, max_bytes)?;
        self.kv.update(bucket, key, bytes, revision, ttl).await
    }

    /// Takes `key` at `revision` (single use). Never a session: see [`KvStore::remove`].
    pub async fn take(&self, bucket: Bucket, key: &str, revision: u64) -> Result<(), KvError> {
        refuse_sessions(bucket)?;
        self.kv.purge(bucket, key, Some(revision)).await
    }

    /// Removes `key` whatever its revision. Never a session: a session ends only through
    /// [`crate::session::purge`], under its user's lock (`locking.md`), so `Bucket::Sessions`
    /// is refused here.
    pub async fn remove(&self, bucket: Bucket, key: &str) -> Result<(), KvError> {
        refuse_sessions(bucket)?;
        self.kv.purge(bucket, key, None).await
    }

    /// Purges the session `key` whatever its revision. The `&UserLock` proves the user lock is
    /// held; [`crate::session::purge`], its one caller, checks the lock is the transaction's and
    /// the key the locked user's.
    pub(crate) async fn purge_session(&self, _lock: &UserLock, key: &str) -> Result<(), KvError> {
        self.kv.purge(Bucket::Sessions, key, None).await
    }

    /// The live keys of `bucket` under `filter` (headers only): one user's keys, bounded by
    /// `identity.kv.timeout-ms`.
    pub async fn keys(&self, bucket: Bucket, filter: &str) -> Result<Vec<String>, KvError> {
        self.kv.keys(bucket, filter, Listing::User).await
    }

    /// The live keys of `bucket` under a tenant-wide `filter` (headers only), bounded by
    /// [`Listing::Tenant`].
    pub async fn tenant_keys(&self, bucket: Bucket, filter: &str) -> Result<Vec<String>, KvError> {
        self.kv.keys(bucket, filter, Listing::Tenant).await
    }
}

/// A session is purged only under its user's lock ([`KvStore::purge_session`]): the generic
/// removals refuse its bucket, so a path without the lock fails closed.
fn refuse_sessions(bucket: Bucket) -> Result<(), KvError> {
    if bucket == Bucket::Sessions {
        tracing::error!(
            bucket = bucket.name(),
            "a session removal without the user lock was refused"
        );
        return Err(KvError::Unavailable(
            "a session is purged only under its user lock".to_owned(),
        ));
    }
    Ok(())
}

/// The NATS implementation: one `async-nats` KV store per bucket, every call bounded by
/// `identity.kv.timeout-ms`.
pub struct NatsKv {
    jetstream: jetstream::Context,
    stores: HashMap<Bucket, OnceCell<kv::Store>>,
    timeout: Live<Duration>,
}

impl std::fmt::Debug for NatsKv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NatsKv").finish_non_exhaustive()
    }
}

fn unavailable(e: impl std::fmt::Display) -> KvError {
    KvError::Unavailable(e.to_string())
}

impl NatsKv {
    /// Over `jetstream`, with `timeout` per call.
    pub fn new(jetstream: jetstream::Context, timeout: impl Into<Live<Duration>>) -> Self {
        Self {
            jetstream,
            stores: Bucket::ALL.into_iter().map(|b| (b, OnceCell::new())).collect(),
            timeout: timeout.into(),
        }
    }

    async fn bounded<T, F>(&self, work: F) -> Result<T, KvError>
    where
        F: Future<Output = Result<T, KvError>>,
    {
        Self::within(self.timeout.get(), work).await
    }

    async fn within<T, F>(bound: Duration, work: F) -> Result<T, KvError>
    where
        F: Future<Output = Result<T, KvError>>,
    {
        tokio::time::timeout(bound, work)
            .await
            .unwrap_or_else(|_| Err(KvError::Unavailable("timed out".to_owned())))
    }

    async fn store(&self, bucket: Bucket) -> Result<&kv::Store, KvError> {
        let cell = self
            .stores
            .get(&bucket)
            .ok_or_else(|| KvError::Unavailable("unknown bucket".to_owned()))?;
        cell.get_or_try_init(|| async { self.jetstream.get_key_value(bucket.name()).await.map_err(unavailable) })
            .await
    }

    fn subject(bucket: Bucket, key: &str) -> String {
        format!("$KV.{}.{key}", bucket.name())
    }

    async fn publish(&self, subject: String, headers: async_nats::HeaderMap, value: Bytes) -> Result<u64, KvError> {
        let ack = self
            .jetstream
            .publish_with_headers(subject, headers, value)
            .await
            .map_err(unavailable)?
            .await;
        match ack {
            Ok(ack) => Ok(ack.sequence),
            Err(e) if e.kind() == PublishErrorKind::WrongLastSequence => Err(KvError::Conflict),
            Err(e) => Err(unavailable(e)),
        }
    }

    /// Checks every bucket exists (startup).
    pub async fn check(&self) -> Result<(), KvError> {
        for bucket in Bucket::ALL {
            self.bounded(async { self.store(bucket).await.map(drop) }).await?;
        }
        Ok(())
    }
}

fn ttl_header(ttl: Duration) -> String {
    format!("{}s", ttl.as_secs().max(1))
}

impl Kv for NatsKv {
    fn get<'a>(&'a self, bucket: Bucket, key: &'a str) -> BoxFuture<'a, Result<Option<Entry>, KvError>> {
        Box::pin(self.bounded(async move {
            let store = self.store(bucket).await?;
            let entry = store.entry(key).await.map_err(unavailable)?;
            Ok(entry.and_then(|e| match e.operation {
                Operation::Put => Some(Entry {
                    value: e.value,
                    revision: e.revision,
                }),
                Operation::Delete | Operation::Purge => None,
            }))
        }))
    }

    fn create<'a>(
        &'a self,
        bucket: Bucket,
        key: &'a str,
        value: Bytes,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<u64, KvError>> {
        Box::pin(self.bounded(async move {
            let store = self.store(bucket).await?;
            store
                .create_with_ttl(key, value, Duration::from_secs(ttl.as_secs().max(1)))
                .await
                .map_err(|e| match e.kind() {
                    kv::CreateErrorKind::AlreadyExists => KvError::Exists,
                    _ => unavailable(e),
                })
        }))
    }

    fn update<'a>(
        &'a self,
        bucket: Bucket,
        key: &'a str,
        value: Bytes,
        revision: u64,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<u64, KvError>> {
        Box::pin(self.bounded(async move {
            let mut headers = async_nats::HeaderMap::new();
            headers.insert("Nats-Expected-Last-Subject-Sequence", revision.to_string().as_str());
            headers.insert("Nats-TTL", ttl_header(ttl).as_str());
            self.publish(Self::subject(bucket, key), headers, value).await
        }))
    }

    fn purge<'a>(&'a self, bucket: Bucket, key: &'a str, revision: Option<u64>) -> BoxFuture<'a, Result<(), KvError>> {
        Box::pin(self.bounded(async move {
            let mut headers = async_nats::HeaderMap::new();
            headers.insert("KV-Operation", "PURGE");
            headers.insert("Nats-Rollup", "sub");
            headers.insert("Nats-TTL", ttl_header(MARKER_TTL).as_str());
            if let Some(revision) = revision {
                headers.insert("Nats-Expected-Last-Subject-Sequence", revision.to_string().as_str());
            }
            self.publish(Self::subject(bucket, key), headers, Bytes::new())
                .await
                .map(drop)
        }))
    }

    fn keys<'a>(
        &'a self,
        bucket: Bucket,
        filter: &'a str,
        listing: Listing,
    ) -> BoxFuture<'a, Result<Vec<String>, KvError>> {
        let bound = listing.bound(self.timeout.get());
        Box::pin(Self::within(bound, async move {
            let stream = self
                .jetstream
                .get_stream(format!("KV_{}", bucket.name()))
                .await
                .map_err(unavailable)?;
            let prefix = format!("$KV.{}.", bucket.name());
            // An ordered, headers-only push consumer over the last message of each subject: the
            // keys without their values (spike h decision 4).
            let consumer = stream
                .create_consumer(push::OrderedConfig {
                    deliver_subject: self.jetstream.client().new_inbox(),
                    description: Some("kn-identity key listing".to_owned()),
                    filter_subject: format!("{prefix}{filter}"),
                    headers_only: true,
                    replay_policy: ReplayPolicy::Instant,
                    deliver_policy: DeliverPolicy::LastPerSubject,
                    ..Default::default()
                })
                .await
                .map_err(unavailable)?;
            if consumer.cached_info().num_pending == 0 {
                return Ok(Vec::new());
            }
            let mut messages = consumer.messages().await.map_err(unavailable)?;
            let mut keys = Vec::new();
            while let Some(message) = messages.next().await {
                let message = message.map_err(unavailable)?;
                let pending = message.info().map_err(unavailable)?.pending;
                let ended = message
                    .headers
                    .as_ref()
                    .is_some_and(|h| h.get("KV-Operation").is_some() || h.get("Nats-Marker-Reason").is_some());
                if !ended && let Some(key) = message.subject.strip_prefix(prefix.as_str()) {
                    keys.push(key.to_owned());
                }
                if pending == 0 {
                    break;
                }
            }
            Ok(keys)
        }))
    }
}

/// Creates or updates every bucket with its `max_bytes` (the `kn migrate` step).
pub async fn provision(jetstream: &jetstream::Context, max_bytes: impl Fn(Bucket) -> u64) -> Result<(), String> {
    for bucket in Bucket::ALL {
        jetstream
            .create_or_update_key_value(bucket.config(max_bytes(bucket)))
            .await
            .map_err(|e| format!("{}: {e}", bucket.name()))?;
    }
    Ok(())
}

type MemoryEntries = HashMap<(Bucket, String), (Bytes, u64, tokio::time::Instant)>;

/// One recorded call: `(operation, bucket, revision, ttl)`.
pub type MemoryCall = (&'static str, Bucket, Option<u64>, Option<Duration>);

/// An in-memory [`Kv`] with the same revision and TTL rules, for unit tests. `fail` makes every
/// call [`KvError::Unavailable`].
#[derive(Debug, Default)]
pub struct MemoryKv {
    entries: Mutex<MemoryEntries>,
    sequence: AtomicU64,
    fail: std::sync::atomic::AtomicBool,
    fail_purges: std::sync::atomic::AtomicBool,
    fail_session_purges: std::sync::atomic::AtomicBool,
    /// Every call made, as `(operation, bucket, revision, ttl)`.
    calls: Mutex<Vec<MemoryCall>>,
    #[cfg(test)]
    pause_session_purges: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    session_purge_attempts: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    session_purge_paused: tokio::sync::Notify,
}

impl MemoryKv {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every later call fail (or succeed again).
    pub fn set_failing(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    /// Makes every later purge fail (or succeed again); other calls are unchanged.
    pub fn set_failing_purges(&self, fail: bool) {
        self.fail_purges.store(fail, Ordering::SeqCst);
    }

    /// Makes every later purge in `KN_IDENTITY_SESSIONS` fail (or succeed again); a ticket or a
    /// code is still taken.
    pub fn set_failing_session_purges(&self, fail: bool) {
        self.fail_session_purges.store(fail, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn pause_session_purges_after(&self, completed: usize) {
        self.pause_session_purges
            .store(completed.saturating_add(1), Ordering::SeqCst);
    }
    #[cfg(test)]
    pub(crate) async fn wait_for_session_purge_pause(&self) {
        self.session_purge_paused.notified().await;
    }
    #[cfg(test)]
    pub(crate) fn session_purge_attempts(&self) -> usize {
        self.session_purge_attempts.load(Ordering::SeqCst)
    }

    /// The calls made so far.
    pub fn calls(&self) -> Vec<MemoryCall> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// How many live keys `bucket` holds.
    pub fn len(&self, bucket: Bucket) -> usize {
        let now = tokio::time::Instant::now();
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|((b, _), (_, _, until))| *b == bucket && *until > now)
            .count()
    }

    /// Every live key of `bucket` and its value, for tests that look for a stored secret
    /// (kn-dev spec p8/03 R16).
    #[cfg(test)]
    pub(crate) fn dump(&self, bucket: Bucket) -> Vec<(String, Vec<u8>)> {
        let now = tokio::time::Instant::now();
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|((b, _), (_, _, until))| *b == bucket && *until > now)
            .map(|((_, key), (value, _, _))| (key.clone(), value.to_vec()))
            .collect()
    }

    /// Whether no bucket holds a live key.
    pub fn is_empty(&self) -> bool {
        Bucket::ALL.iter().all(|b| self.len(*b) == 0)
    }

    fn record(
        &self,
        op: &'static str,
        bucket: Bucket,
        revision: Option<u64>,
        ttl: Option<Duration>,
    ) -> Result<(), KvError> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((op, bucket, revision, ttl));
        let purge_fails = op == "purge"
            && (self.fail_purges.load(Ordering::SeqCst)
                || (bucket == Bucket::Sessions && self.fail_session_purges.load(Ordering::SeqCst)));
        if self.fail.load(Ordering::SeqCst) || purge_fails {
            Err(KvError::Unavailable("failing".to_owned()))
        } else {
            Ok(())
        }
    }

    fn next(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::SeqCst) + 1
    }
}

impl Kv for MemoryKv {
    fn get<'a>(&'a self, bucket: Bucket, key: &'a str) -> BoxFuture<'a, Result<Option<Entry>, KvError>> {
        Box::pin(async move {
            self.record("get", bucket, None, None)?;
            let now = tokio::time::Instant::now();
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(entries
                .get(&(bucket, key.to_owned()))
                .filter(|(_, _, until)| *until > now)
                .map(|(value, revision, _)| Entry {
                    value: value.clone(),
                    revision: *revision,
                }))
        })
    }

    fn create<'a>(
        &'a self,
        bucket: Bucket,
        key: &'a str,
        value: Bytes,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<u64, KvError>> {
        Box::pin(async move {
            self.record("create", bucket, None, Some(ttl))?;
            let now = tokio::time::Instant::now();
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if entries
                .get(&(bucket, key.to_owned()))
                .is_some_and(|(_, _, until)| *until > now)
            {
                return Err(KvError::Exists);
            }
            let revision = self.next();
            entries.insert((bucket, key.to_owned()), (value, revision, now + ttl));
            Ok(revision)
        })
    }

    fn update<'a>(
        &'a self,
        bucket: Bucket,
        key: &'a str,
        value: Bytes,
        revision: u64,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<u64, KvError>> {
        Box::pin(async move {
            self.record("update", bucket, Some(revision), Some(ttl))?;
            let now = tokio::time::Instant::now();
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            match entries.get(&(bucket, key.to_owned())) {
                Some((_, current, until)) if *current == revision && *until > now => {}
                _ => return Err(KvError::Conflict),
            }
            let next = self.next();
            entries.insert((bucket, key.to_owned()), (value, next, now + ttl));
            Ok(next)
        })
    }

    fn purge<'a>(&'a self, bucket: Bucket, key: &'a str, revision: Option<u64>) -> BoxFuture<'a, Result<(), KvError>> {
        Box::pin(async move {
            self.record("purge", bucket, revision, Some(MARKER_TTL))?;
            #[cfg(test)]
            if bucket == Bucket::Sessions {
                let attempt = self.session_purge_attempts.fetch_add(1, Ordering::SeqCst) + 1;
                let pause = self.pause_session_purges.load(Ordering::SeqCst);
                if pause > 0 && attempt >= pause {
                    self.session_purge_paused.notify_one();
                    std::future::pending::<()>().await;
                }
            }
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            let id = (bucket, key.to_owned());
            if let Some(expected) = revision {
                match entries.get(&id) {
                    Some((_, current, _)) if *current == expected => {}
                    _ => return Err(KvError::Conflict),
                }
            }
            entries.remove(&id);
            Ok(())
        })
    }

    fn keys<'a>(
        &'a self,
        bucket: Bucket,
        filter: &'a str,
        _listing: Listing,
    ) -> BoxFuture<'a, Result<Vec<String>, KvError>> {
        Box::pin(async move {
            self.record("keys", bucket, None, None)?;
            let now = tokio::time::Instant::now();
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            let mut keys: Vec<String> = entries
                .iter()
                .filter(|((b, key), (_, _, until))| *b == bucket && *until > now && subject_matches(filter, key))
                .map(|((_, key), _)| key.clone())
                .collect();
            keys.sort();
            Ok(keys)
        })
    }
}

/// Whether the NATS subject filter `filter` (`*` one token, a final `>` one or more) matches
/// `subject`.
pub fn subject_matches(filter: &str, subject: &str) -> bool {
    let mut tokens = subject.split('.');
    for part in filter.split('.') {
        match (part, tokens.next()) {
            (">", Some(_)) => return true,
            ("*", Some(_)) => {}
            (expected, Some(token)) if expected == token => {}
            _ => return false,
        }
    }
    tokens.next().is_none()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde::Deserialize;

    use super::*;

    #[test]
    fn bucket_ceilings_cover_setting_maxima() {
        let definitions = crate::settings::definitions();
        for (bucket, key) in [
            (Bucket::Pending, crate::settings::PENDING_TTL),
            (Bucket::Tickets, crate::settings::PENDING_TTL),
            (Bucket::Sessions, crate::settings::SESSION_MAX_AGE),
            (Bucket::Challenges, crate::settings::BOT_CHALLENGE_TTL),
        ] {
            let maximum = definitions
                .iter()
                .find(|definition| definition.key == key)
                .and_then(|definition| definition.schema.get("maximum"))
                .and_then(serde_json::Value::as_u64)
                .unwrap();
            assert!(
                bucket.max_age() >= Duration::from_secs(maximum),
                "{} must cover {key}",
                bucket.name()
            );
        }
        assert!(Bucket::Codes.max_age() >= crate::oidc::CODE_TTL);
    }

    #[derive(Debug, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct V {
        n: u32,
        expires_at: Timestamp,
    }

    impl Expires for V {
        fn expires_at(&self) -> Timestamp {
            self.expires_at
        }
    }

    fn later(secs: i64) -> Timestamp {
        Timestamp::now() + jiff::SignedDuration::from_secs(secs)
    }

    /// The listing's filter (spec p1/09b → Listing): `*` is one token, a final `>` one or more.
    #[test]
    fn subject_filters() {
        assert!(subject_matches("u.t.a.>", "u.t.a.h1"));
        assert!(!subject_matches("u.t.a.>", "u.t.a"));
        assert!(!subject_matches("u.t.a.>", "u.t.ab.h1"));
        assert!(subject_matches("u.t.>", "u.t.a.h1"));
        assert!(subject_matches("u.*.a.h1", "u.t.a.h1"));
        assert!(!subject_matches("u.t.a.h1", "u.t.a.h1.x"));
        assert!(subject_matches("u.t.a.h1", "u.t.a.h1"));
    }

    #[test]
    fn bucket_slugs_and_keys() {
        assert_eq!(Bucket::Pending.slug(), "kn-identity-pending");
        assert_eq!(
            Bucket::Sessions.max_bytes_key(),
            "identity.stream.kn-identity-sessions.max-bytes"
        );
        let config = Bucket::Codes.config(1_048_576);
        assert_eq!(config.history, 1);
        assert_eq!(config.max_age, Duration::from_secs(86_400));
        assert_eq!(config.max_bytes, 1_048_576);
        assert!(config.limit_markers.is_some());
        assert_eq!(Bucket::Tickets.name(), "KN_IDENTITY_TICKETS");
        assert_eq!(
            Bucket::Tickets.max_bytes_key(),
            "identity.stream.kn-identity-tickets.max-bytes"
        );
        assert_eq!(Bucket::Tickets.max_age(), Duration::from_secs(3_600));
    }

    #[tokio::test]
    async fn pending_request_taken_once() {
        let kv = KvStore::new(Arc::new(MemoryKv::new()));
        let v = V {
            n: 1,
            expires_at: later(60),
        };
        kv.create(Bucket::Pending, "p.a", &v, Duration::from_secs(60), 1024)
            .await
            .unwrap();
        let read = kv
            .read::<V>(Bucket::Pending, "p.a", Timestamp::now())
            .await
            .unwrap()
            .unwrap();
        kv.take(Bucket::Pending, "p.a", read.revision).await.unwrap();
        assert!(matches!(
            kv.take(Bucket::Pending, "p.a", read.revision).await,
            Err(KvError::Conflict)
        ));
        assert!(
            kv.read::<V>(Bucket::Pending, "p.a", Timestamp::now())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn code_redeemed_once_under_race() {
        let kv = KvStore::new(Arc::new(MemoryKv::new()));
        let v = V {
            n: 1,
            expires_at: later(60),
        };
        let rev = kv
            .create(Bucket::Codes, "c.a", &v, Duration::from_secs(300), 1024)
            .await
            .unwrap();
        let first = kv
            .update(Bucket::Codes, "c.a", &v, rev, Duration::from_secs(3600), 1024)
            .await;
        let second = kv
            .update(Bucket::Codes, "c.a", &v, rev, Duration::from_secs(3600), 1024)
            .await;
        assert!(first.is_ok());
        assert!(matches!(second, Err(KvError::Conflict)));
    }

    /// Finding 7: an entry present past its `expiresAt` is refused.
    #[tokio::test]
    async fn expired_but_present_entry_is_refused() {
        let kv = KvStore::new(Arc::new(MemoryKv::new()));
        let v = V {
            n: 1,
            expires_at: later(10),
        };
        kv.create(Bucket::Codes, "c.a", &v, Duration::from_secs(300), 1024)
            .await
            .unwrap();
        assert!(kv.read::<V>(Bucket::Codes, "c.a", later(11)).await.unwrap().is_none());
        assert!(kv.read::<V>(Bucket::Codes, "c.a", later(9)).await.unwrap().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn ttl_expires_keys() {
        let mem = Arc::new(MemoryKv::new());
        let kv = KvStore::new(mem.clone());
        let v = V {
            n: 1,
            expires_at: later(3600),
        };
        kv.create(Bucket::Pending, "p.a", &v, Duration::from_secs(2), 1024)
            .await
            .unwrap();
        tokio::time::advance(Duration::from_secs(3)).await;
        assert_eq!(mem.len(Bucket::Pending), 0);
    }

    /// Finding 7: single use is a purge with a marker TTL, never a plain delete.
    #[tokio::test]
    async fn single_use_leaves_no_permanent_marker() {
        let mem = Arc::new(MemoryKv::new());
        let kv = KvStore::new(mem.clone());
        let v = V {
            n: 1,
            expires_at: later(60),
        };
        let rev = kv
            .create(Bucket::Pending, "p.a", &v, Duration::from_secs(60), 1024)
            .await
            .unwrap();
        kv.take(Bucket::Pending, "p.a", rev).await.unwrap();
        let purge = mem.calls().into_iter().find(|c| c.0 == "purge").unwrap();
        assert_eq!(purge.2, Some(rev));
        assert_eq!(purge.3, Some(MARKER_TTL));
        assert_eq!(ttl_header(MARKER_TTL), "60s");
    }

    #[tokio::test]
    async fn code_update_sends_expected_sequence_and_ttl() {
        let mem = Arc::new(MemoryKv::new());
        let kv = KvStore::new(mem.clone());
        let v = V {
            n: 1,
            expires_at: later(60),
        };
        let rev = kv
            .create(Bucket::Codes, "c.a", &v, Duration::from_secs(300), 1024)
            .await
            .unwrap();
        kv.update(Bucket::Codes, "c.a", &v, rev, Duration::from_secs(3600), 1024)
            .await
            .unwrap();
        let update = mem.calls().into_iter().find(|c| c.0 == "update").unwrap();
        assert_eq!((update.2, update.3), (Some(rev), Some(Duration::from_secs(3600))));
    }

    #[tokio::test]
    async fn kv_unavailable_fails_closed() {
        let mem = Arc::new(MemoryKv::new());
        mem.set_failing(true);
        let kv = KvStore::new(mem);
        assert!(matches!(
            kv.read::<V>(Bucket::Sessions, "u.a", Timestamp::now()).await,
            Err(KvError::Unavailable(_))
        ));
    }

    /// Review finding 1: a tenant-wide listing gets its own, longer bound; one user's listing
    /// keeps the per-call bound.
    #[test]
    fn tenant_listing_has_its_own_bound() {
        let call = Duration::from_millis(1000);
        assert_eq!(Listing::User.bound(call), call);
        assert_eq!(Listing::Tenant.bound(call), TENANT_LISTING_TIMEOUT);
        assert!(TENANT_LISTING_TIMEOUT > call);
        let long = Duration::from_secs(60);
        assert_eq!(Listing::Tenant.bound(long), long, "never shorter than a call");
    }

    /// Spec 09b → Ending (`locking.md`): the generic removals refuse a session, which ends only
    /// through `session::purge` under its user lock; nothing reaches KV.
    #[tokio::test]
    async fn session_is_never_removed_without_the_user_lock() {
        let mem = Arc::new(MemoryKv::new());
        let kv = KvStore::new(mem.clone());
        assert!(matches!(
            kv.remove(Bucket::Sessions, "u.a").await,
            Err(KvError::Unavailable(_))
        ));
        assert!(matches!(
            kv.take(Bucket::Sessions, "u.a", 1).await,
            Err(KvError::Unavailable(_))
        ));
        assert!(mem.calls().is_empty());
        kv.remove(Bucket::Pending, "p.a").await.unwrap();
    }

    #[tokio::test]
    async fn value_size_is_checked_before_write() {
        let mem = Arc::new(MemoryKv::new());
        let kv = KvStore::new(mem.clone());
        let v = V {
            n: 1,
            expires_at: later(60),
        };
        assert!(matches!(
            kv.create(Bucket::Pending, "p.a", &v, Duration::from_secs(60), 4).await,
            Err(KvError::TooLarge)
        ));
        assert!(mem.calls().is_empty());
    }
}
