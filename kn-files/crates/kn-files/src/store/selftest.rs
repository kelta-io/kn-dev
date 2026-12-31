//! The store's self-test (kn-dev spec p6/04 C3, B3, B4): integrity and immutability are checked,
//! never assumed from "S3-compatible".
//!
//! Run when the store settings or the credential change and at startup. It writes a probe under
//! `t/_probe/`, then checks, in order, that the store:
//!
//! 1. refuses a `PUT` whose `x-amz-checksum-sha256` is not the body's (`400`, `BadDigest`);
//! 2. takes a `PUT` with the right checksum and `If-None-Match: *`;
//! 3. refuses a second conditional `PUT` to the key (`412`);
//! 4. answers a `HEAD` with checksum mode with that checksum;
//! 5. answers `404` for a key that holds nothing (without `s3:ListBucket` it answers `403`);
//!
//! then deletes the probe. A store that fails any is [`Unsafe`]; a store that cannot be reached is
//! [`SelfTestError::Unavailable`].
use super::{ObjectKey, ObjectStore, StoreError};
use base64::Engine as _;
use bytes::Bytes;
use sha2::Digest as _;
use uuid::Uuid;

/// Which check a store failed: [`SelfTestError::Unsafe`]'s detail, for the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsafe {
    /// It took a body whose checksum was not the signed one.
    IgnoresChecksum,
    /// It took a second `PUT` to a key under `If-None-Match: *`.
    IgnoresCondition,
    /// `HEAD` with checksum mode returned no checksum, or another one.
    NoStoredChecksum,
    /// A key that holds nothing answered something other than `404`.
    MissingIsNot404,
}

impl Unsafe {
    /// A static line for logs and the `422 FILES_STORE_UNSAFE` detail.
    pub fn detail(self) -> &'static str {
        match self {
            Self::IgnoresChecksum => {
                "the store accepted bytes that do not match x-amz-checksum-sha256"
            }
            Self::IgnoresCondition => "the store accepted a second PUT under If-None-Match: *",
            Self::NoStoredChecksum => {
                "HEAD with x-amz-checksum-mode did not return the stored checksum"
            }
            Self::MissingIsNot404 => {
                "a missing key did not answer 404: the key needs s3:ListBucket on t/*"
            }
        }
    }
}

/// Why the self-test did not pass.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SelfTestError {
    /// The store answered, and broke a rule.
    #[error("the store is unsafe: {}", .0.detail())]
    Unsafe(Unsafe),
    /// The store did not answer, or refused the probe itself.
    #[error("the store is unavailable: {0}")]
    Unavailable(String),
}

fn unavailable(error: &StoreError) -> SelfTestError {
    SelfTestError::Unavailable(error.to_string())
}

/// Runs the self-test against `store`.
///
/// # Errors
/// [`SelfTestError`]: the store must not be used.
pub async fn run(store: &dyn ObjectStore) -> Result<(), SelfTestError> {
    let key = ObjectKey::probe(Uuid::now_v7());
    let body = Bytes::from_static(b"kn-files self-test probe\n");
    let right = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(&body));
    let wrong = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(b"other"));
    let outcome = checks(store, &key, body, &right, &wrong).await;
    // The probe goes whatever the outcome; a failed delete is the bucket's lifecycle's.
    let _ = store.delete(&key).await;
    outcome
}

async fn checks(
    store: &dyn ObjectStore,
    key: &ObjectKey,
    body: Bytes,
    right: &str,
    wrong: &str,
) -> Result<(), SelfTestError> {
    match store.put_immutable(key, body.clone(), wrong).await {
        Err(StoreError::Refused { status: 400, .. }) => {}
        Ok(()) => return Err(SelfTestError::Unsafe(Unsafe::IgnoresChecksum)),
        Err(error) => return Err(unavailable(&error)),
    }
    store
        .put_immutable(key, body.clone(), right)
        .await
        .map_err(|error| unavailable(&error))?;
    match store.put_immutable(key, body, right).await {
        Err(StoreError::PreconditionFailed) => {}
        Ok(()) => return Err(SelfTestError::Unsafe(Unsafe::IgnoresCondition)),
        Err(error) => return Err(unavailable(&error)),
    }
    let head = store.head(key).await.map_err(|error| unavailable(&error))?;
    if head.checksum_sha256.as_deref() != Some(right) {
        return Err(SelfTestError::Unsafe(Unsafe::NoStoredChecksum));
    }
    match store.head(&ObjectKey::probe(Uuid::now_v7())).await {
        Err(StoreError::NotFound) => Ok(()),
        Err(StoreError::Refused { status: 403, .. }) | Ok(_) => {
            Err(SelfTestError::Unsafe(Unsafe::MissingIsNot404))
        }
        Err(error) => Err(unavailable(&error)),
    }
}
