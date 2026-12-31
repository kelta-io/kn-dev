//! The store port (kn-dev spec p6/04 C3, C5, C8): `ObjectStore`, the object key, and the one S3
//! adapter ([`s3`]) with its self-test ([`selftest`]).
//!
//! Every call has a deadline (C13). A `403` is an error, never "missing" (B4): only a `404` is
//! [`StoreError::NotFound`].
pub mod s3;
pub mod selftest;
pub mod sigv4;
pub mod slot;

use bytes::Bytes;
use futures::future::BoxFuture;
use jiff::Timestamp;
use url::Url;
use uuid::Uuid;

/// The store's key of one object: built from ids only (C5), never from a name or client input.
#[derive(Clone, PartialEq, Eq)]
pub struct ObjectKey(String);

impl ObjectKey {
    /// `t/<tenantId>/a/<attachmentId>`.
    pub fn attachment(tenant: Uuid, attachment: Uuid) -> Self {
        Self(format!("t/{tenant}/a/{attachment}"))
    }

    /// `t/<tenantId>/m/<publicId>`: a separate private metadata-stripped derivative.
    pub fn public_derivative(tenant: Uuid, public: Uuid) -> Self {
        Self(format!("t/{tenant}/m/{public}"))
    }

    /// `t/_probe/<id>`: the self-test's probe object (C3).
    pub fn probe(id: Uuid) -> Self {
        Self(format!("t/_probe/{id}"))
    }

    /// The key, for the adapter's URL only: never served or logged.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ObjectKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ObjectKey([redacted])")
    }
}

/// A presigned upload or download link: a bearer capability (→ Terms). No `Debug` prints the URL.
pub struct Link {
    /// The presigned URL.
    pub url: Url,
    /// The headers the signature covers and the client must send (an upload's four, C8).
    pub headers: Vec<(String, String)>,
    /// When the signature expires.
    pub expires_at: Timestamp,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("url", &"[redacted]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// What a `HEAD` with checksum mode answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// `Content-Length`.
    pub size: u64,
    /// `x-amz-checksum-sha256` (base64), when the store returned one.
    pub checksum_sha256: Option<String>,
    /// `ETag`, as sent (quoted).
    pub etag: String,
}

/// An object's bytes as they arrive (kn-dev spec p4/16 C9, the streamed download): its
/// `Content-Length` and the body, never held whole in memory.
pub struct ObjectStream {
    /// `Content-Length`: the bytes the body yields.
    pub size: u64,
    /// The body, chunk by chunk; a transport failure ends it with an error.
    pub body: futures::stream::BoxStream<'static, Result<Bytes, std::io::Error>>,
}

impl std::fmt::Debug for ObjectStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectStream")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Why a store call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// `404`: the key holds no object. The only "missing" answer.
    #[error("the object does not exist")]
    NotFound,
    /// `412`: a condition (`If-Match`, `If-None-Match`) failed.
    #[error("the store refused a precondition")]
    PreconditionFailed,
    /// Any other refusal (`403` included): an error, never "missing".
    #[error("the store answered {status} {code}")]
    Refused {
        /// The status.
        status: u16,
        /// The S3 error code, when the body named one.
        code: String,
    },
    /// No answer within the deadline, or no connection.
    #[error("the store is unreachable: {0}")]
    Unavailable(String),
}

/// The object store (C3): presigns are local computation; the rest are remote calls, each with
/// the adapter's deadline.
pub trait ObjectStore: Send + Sync {
    /// A `PUT` link for exactly one write of `size` bytes with SHA-256 `sha256_b64`, refusing an
    /// existing key (C8).
    fn presign_put(
        &self,
        key: &ObjectKey,
        size: u64,
        sha256_b64: &str,
        ttl_seconds: u32,
        now: Timestamp,
    ) -> Link;

    /// A `GET` link with the signed response overrides `response-content-type` and
    /// `response-content-disposition` (→ Download).
    fn presign_get(
        &self,
        key: &ObjectKey,
        content_type: &str,
        disposition: &str,
        ttl_seconds: u32,
        now: Timestamp,
    ) -> Link;

    /// `HEAD` with `x-amz-checksum-mode: ENABLED`.
    fn head<'a>(&'a self, key: &'a ObjectKey) -> BoxFuture<'a, Result<Head, StoreError>>;

    /// Bytes `0..len` of the object, only while its `ETag` is `if_match`.
    fn get_range<'a>(
        &'a self,
        key: &'a ObjectKey,
        len: u64,
        if_match: &'a str,
    ) -> BoxFuture<'a, Result<Bytes, StoreError>>;

    /// `GET` of the whole object, streamed: the connect deadline and an idle deadline between
    /// chunks apply, never a deadline on the whole body (the route's own timeouts bound it).
    fn get_stream<'a>(
        &'a self,
        key: &'a ObjectKey,
    ) -> BoxFuture<'a, Result<ObjectStream, StoreError>>;

    /// `GET` the exact immutable ETag, streamed with no fallback on a mismatch.
    fn get_stream_version<'a>(
        &'a self,
        key: &'a ObjectKey,
        etag: &'a str,
    ) -> BoxFuture<'a, Result<ObjectStream, StoreError>>;

    /// `DELETE`: a `404` counts as deleted.
    fn delete<'a>(&'a self, key: &'a ObjectKey) -> BoxFuture<'a, Result<(), StoreError>>;

    /// A server-side `PUT` of `body` with `x-amz-checksum-sha256: checksum_b64` and
    /// `If-None-Match: *`: the self-test probe or a native generated private media derivative.
    fn put_immutable<'a>(
        &'a self,
        key: &'a ObjectKey,
        body: Bytes,
        checksum_b64: &'a str,
    ) -> BoxFuture<'a, Result<(), StoreError>>;
}

#[cfg(test)]
pub(crate) mod it;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_holds_ids_only() {
        let tenant = Uuid::now_v7();
        let id = Uuid::now_v7();
        let key = ObjectKey::attachment(tenant, id);
        assert_eq!(key.as_str(), format!("t/{tenant}/a/{id}"));
        assert!(key.as_str().bytes().all(|b| b.is_ascii_hexdigit()
            || b == b'-'
            || b == b'/'
            || b == b't'
            || b == b'a'));
        assert_eq!(format!("{key:?}"), "ObjectKey([redacted])");
        assert!(ObjectKey::probe(id).as_str().starts_with("t/_probe/"));
    }
}
