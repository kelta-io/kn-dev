//! The store port's stand-in ([`MemoryStore`]) and the self-test against it (kn-dev spec p6/04
//! C3, C8, B3, B4). The stand-in is the tests' object store: it keeps objects in memory and can
//! be made to break each rule the self-test checks.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::selftest::{self, SelfTestError, Unsafe};
use super::{Head, Link, ObjectKey, ObjectStore, ObjectStream, StoreError};
use base64::Engine as _;
use bytes::Bytes;
use futures::future::BoxFuture;
use jiff::Timestamp;
use sha2::Digest as _;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// A store in memory. Each flag breaks one rule; `down` makes every call unavailable.
#[derive(Default)]
pub(crate) struct MemoryStore {
    objects: Mutex<BTreeMap<String, (Bytes, String, String)>>,
    /// Takes a body whose checksum is not the signed one.
    pub ignore_checksum: AtomicBool,
    /// Takes a second `PUT` under `If-None-Match: *`.
    pub ignore_condition: AtomicBool,
    /// Answers `HEAD` without the checksum.
    pub no_checksum: AtomicBool,
    /// Answers `403` for a missing key (no `s3:ListBucket`).
    pub forbid_missing: AtomicBool,
    /// Every call fails as unreachable.
    pub down: AtomicBool,
    /// Held: the next ranged `GET` says it is reached, then waits to be released (a race).
    pub hold_get: Mutex<Option<(Arc<Notify>, Arc<Notify>)>>,
    etags: AtomicU64,
    /// Remote calls made.
    pub calls: AtomicU64,
}

impl MemoryStore {
    /// Writes `body` at `key` as a client's `PUT` through its link would.
    pub(crate) fn put(&self, key: &ObjectKey, body: &[u8]) {
        let checksum = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(body));
        let etag = format!("\"e{}\"", self.etags.fetch_add(1, Ordering::Relaxed));
        self.objects.lock().unwrap().insert(
            key.as_str().to_owned(),
            (Bytes::copy_from_slice(body), checksum, etag),
        );
    }

    /// Whether `key` holds an object.
    pub(crate) fn has(&self, key: &ObjectKey) -> bool {
        self.objects.lock().unwrap().contains_key(key.as_str())
    }

    /// Removes `key`'s object (one deleted behind kn-files' back).
    pub(crate) fn remove(&self, key: &ObjectKey) {
        self.objects.lock().unwrap().remove(key.as_str());
    }

    /// How many objects it holds.
    pub(crate) fn len(&self) -> usize {
        self.objects.lock().unwrap().len()
    }

    /// Holds the next ranged `GET`: `(reached, release)`.
    pub(crate) fn hold_next_get(&self) -> (Arc<Notify>, Arc<Notify>) {
        let pair = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        *self.hold_get.lock().unwrap() = Some(pair.clone());
        pair
    }

    /// How many calls reached the store.
    pub(crate) fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), StoreError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.down.load(Ordering::Relaxed) {
            Err(StoreError::Unavailable("down".to_owned()))
        } else {
            Ok(())
        }
    }
}

impl ObjectStore for MemoryStore {
    fn presign_put(
        &self,
        key: &ObjectKey,
        size: u64,
        sha256_b64: &str,
        ttl_seconds: u32,
        now: Timestamp,
    ) -> Link {
        Link {
            url: url::Url::parse(&format!("https://store.test/bucket/{}?put", key.as_str()))
                .unwrap(),
            headers: vec![
                (
                    "content-type".to_owned(),
                    "application/octet-stream".to_owned(),
                ),
                ("content-length".to_owned(), size.to_string()),
                ("x-amz-checksum-sha256".to_owned(), sha256_b64.to_owned()),
                ("if-none-match".to_owned(), "*".to_owned()),
            ],
            expires_at: now + jiff::SignedDuration::from_secs(i64::from(ttl_seconds)),
        }
    }

    fn presign_get(
        &self,
        key: &ObjectKey,
        _: &str,
        _: &str,
        ttl_seconds: u32,
        now: Timestamp,
    ) -> Link {
        Link {
            url: url::Url::parse(&format!("https://store.test/bucket/{}?get", key.as_str()))
                .unwrap(),
            headers: Vec::new(),
            expires_at: now + jiff::SignedDuration::from_secs(i64::from(ttl_seconds)),
        }
    }

    fn head<'a>(&'a self, key: &'a ObjectKey) -> BoxFuture<'a, Result<Head, StoreError>> {
        Box::pin(async move {
            self.check()?;
            let objects = self.objects.lock().unwrap();
            let Some((body, checksum, etag)) = objects.get(key.as_str()) else {
                return Err(if self.forbid_missing.load(Ordering::Relaxed) {
                    StoreError::Refused {
                        status: 403,
                        code: "AccessDenied".to_owned(),
                    }
                } else {
                    StoreError::NotFound
                });
            };
            Ok(Head {
                size: body.len() as u64,
                checksum_sha256: (!self.no_checksum.load(Ordering::Relaxed))
                    .then(|| checksum.clone()),
                etag: etag.clone(),
            })
        })
    }

    fn get_range<'a>(
        &'a self,
        key: &'a ObjectKey,
        len: u64,
        if_match: &'a str,
    ) -> BoxFuture<'a, Result<Bytes, StoreError>> {
        Box::pin(async move {
            let hold = self.hold_get.lock().unwrap().take();
            if let Some((reached, release)) = hold {
                reached.notify_one();
                release.notified().await;
            }
            self.check()?;
            let objects = self.objects.lock().unwrap();
            let (body, _, etag) = objects.get(key.as_str()).ok_or(StoreError::NotFound)?;
            if etag != if_match {
                return Err(StoreError::PreconditionFailed);
            }
            let end = usize::try_from(len).unwrap_or(usize::MAX).min(body.len());
            Ok(body.slice(..end))
        })
    }

    fn get_stream<'a>(
        &'a self,
        key: &'a ObjectKey,
    ) -> BoxFuture<'a, Result<ObjectStream, StoreError>> {
        Box::pin(async move {
            self.check()?;
            let objects = self.objects.lock().unwrap();
            let (body, _, _) = objects.get(key.as_str()).ok_or(StoreError::NotFound)?;
            // Two chunks, so a reader that keeps only the first is caught.
            let half = body.len() / 2;
            let chunks = vec![Ok(body.slice(..half)), Ok(body.slice(half..))];
            Ok(ObjectStream {
                size: body.len() as u64,
                body: Box::pin(futures::stream::iter(chunks)),
            })
        })
    }

    fn get_stream_version<'a>(
        &'a self,
        key: &'a ObjectKey,
        etag: &'a str,
    ) -> BoxFuture<'a, Result<ObjectStream, StoreError>> {
        Box::pin(async move {
            self.check()?;
            let objects = self.objects.lock().unwrap();
            let (body, _, version) = objects.get(key.as_str()).ok_or(StoreError::NotFound)?;
            if version != etag {
                return Err(StoreError::PreconditionFailed);
            }
            // Two chunks, so a reader that keeps only the first is caught.
            let half = body.len() / 2;
            let chunks = vec![Ok(body.slice(..half)), Ok(body.slice(half..))];
            Ok(ObjectStream {
                size: body.len() as u64,
                body: Box::pin(futures::stream::iter(chunks)),
            })
        })
    }

    fn delete<'a>(&'a self, key: &'a ObjectKey) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            self.check()?;
            self.objects.lock().unwrap().remove(key.as_str());
            Ok(())
        })
    }

    fn put_immutable<'a>(
        &'a self,
        key: &'a ObjectKey,
        body: Bytes,
        checksum_b64: &'a str,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            self.check()?;
            let actual =
                base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(&body));
            if actual != checksum_b64 && !self.ignore_checksum.load(Ordering::Relaxed) {
                return Err(StoreError::Refused {
                    status: 400,
                    code: "BadDigest".to_owned(),
                });
            }
            if self.has(key) && !self.ignore_condition.load(Ordering::Relaxed) {
                return Err(StoreError::PreconditionFailed);
            }
            if actual == checksum_b64 {
                self.put(key, &body);
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn the_self_test_refuses_a_store_that_ignores_checksums_or_conditions() {
    let good = MemoryStore::default();
    selftest::run(&good).await.unwrap();
    // The probe is gone.
    assert_eq!(good.len(), 0);
    type Flag = fn(&MemoryStore) -> &AtomicBool;
    let cases: [(Flag, Unsafe); 4] = [
        (|s| &s.ignore_checksum, Unsafe::IgnoresChecksum),
        (|s| &s.ignore_condition, Unsafe::IgnoresCondition),
        (|s| &s.no_checksum, Unsafe::NoStoredChecksum),
        (|s| &s.forbid_missing, Unsafe::MissingIsNot404),
    ];
    for (flag, expected) in cases {
        let store = MemoryStore::default();
        flag(&store).store(true, Ordering::Relaxed);
        assert_eq!(
            selftest::run(&store).await,
            Err(SelfTestError::Unsafe(expected))
        );
        assert_eq!(store.len(), 0, "{expected:?}: the probe is deleted");
    }
    let down = MemoryStore::default();
    down.down.store(true, Ordering::Relaxed);
    assert!(matches!(
        selftest::run(&down).await,
        Err(SelfTestError::Unavailable(_))
    ));
}
