//! Spike (h): the edge and identity state that today's Kelta keeps in Redis, rebuilt on
//! NATS JetStream KV plus in-process structures.
//!
//! | Module | Replaces |
//! |---|---|
//! | [`sessions`] | kelta-auth Spring Session (`kelta:auth:session:*`) and the SSO session (`kelta:auth:sso:*`) |
//! | [`revocation`] | `pat:revoked:<hash>`, `user:revoked:<tenant>:<user>` (pushed to every edge by a KV watch) |
//! | [`cache`] | `pat:<hash>`, `user-identity:<tenant>:<email>` (moka + NATS invalidation, TTL backstop) |
//! | [`ratelimit`] | `ratelimit:*`, `authratelimit:*`, `ai-ratelimit:*` (governor GCRA with replica-aware shares) |
//!
//! Nothing here is production code; it is the smallest honest implementation that lets the
//! spike measure the properties the slice specs need.

pub mod cache;
pub mod conn;
pub mod error;
pub mod ratelimit;
pub mod revocation;
pub mod sessions;
pub mod stats;

pub use error::{Error, Result};

/// Milliseconds since the Unix epoch (wall clock; every spike process runs on one host).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Microseconds since the Unix epoch.
pub fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}
