//! The NATS KV buckets (spec p1/09a → Storage): `KN_IDENTITY_PENDING`, `KN_IDENTITY_CODES` and
//! `KN_IDENTITY_SESSIONS`, one bucket per kind of state, so a flood of anonymous authorization
//! requests fills only the pending bucket (finding 6).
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

use async_nats::jetstream::context::PublishErrorKind;
use async_nats::jetstream::kv::{self, Operation};
use async_nats::jetstream::{self, stream::StorageType};
use bytes::Bytes;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::Live;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::OnceCell;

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
}

impl Bucket {
    /// Every bucket, in provisioning order.
    pub const ALL: [Self; 3] = [Self::Pending, Self::Codes, Self::Sessions];

    /// The bucket name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "KN_IDENTITY_PENDING",
            Self::Codes => "KN_IDENTITY_CODES",
            Self::Sessions => "KN_IDENTITY_SESSIONS",
        }
    }

    /// The name in lower case with `-` for `_` (spec 05 Q33's pattern).
    pub fn slug(self) -> String {
        self.name().to_lowercase().replace('_', "-")
    }

    /// The bucket's `max_age`: the largest TTL its settings allow.
    pub fn max_age(self) -> Duration {
        Duration::from_secs(match self {
            Self::Pending => 3_600,
            Self::Codes => 86_400,
            Self::Sessions => 2_592_000,
        })
    }

    /// The setting of the bucket's `max_bytes`.
    pub fn max_bytes_key(self) -> String {
        format!("identity.stream.{}.max-bytes", self.slug())
    }

    /// The seeded `max_bytes`.
    pub fn default_max_bytes(self) -> u64 {
        match self {
            Self::Pending | Self::Codes => 67_108_864,
            Self::Sessions => 268_435_456,
        }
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

    /// Takes `key` at `revision` (single use).
    pub async fn take(&self, bucket: Bucket, key: &str, revision: u64) -> Result<(), KvError> {
        self.kv.purge(bucket, key, Some(revision)).await
    }

    /// Removes `key` whatever its revision.
    pub async fn remove(&self, bucket: Bucket, key: &str) -> Result<(), KvError> {
        self.kv.purge(bucket, key, None).await
    }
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
        tokio::time::timeout(self.timeout.get(), work)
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
    /// Every call made, as `(operation, bucket, revision, ttl)`.
    calls: Mutex<Vec<MemoryCall>>,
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
        if self.fail.load(Ordering::SeqCst) {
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
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde::Deserialize;

    use super::*;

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
