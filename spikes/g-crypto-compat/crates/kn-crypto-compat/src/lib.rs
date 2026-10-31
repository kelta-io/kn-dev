//! Spike (g): read, verify or reproduce every crypto format today's Kelta (Java) persists in the
//! database, hands out in URLs/emails, or verifies on input.
//!
//! Each module mirrors one reference implementation and documents where the Rust side has to
//! copy a Java quirk (lenient base64, UTF-16 key order, secrets used as raw UTF-8, ...). The
//! vectors under `vectors/` are produced by the reference's own classes (`java/gen-vectors.sh`)
//! and exercised by `tests/vectors.rs`.

pub mod canonical_json;
pub mod digest;
pub mod envelope;
pub mod error;
pub mod field;
pub mod java;
pub mod jose;
pub mod module_jar;
pub mod password;
pub mod saml;
pub mod signed_tokens;
pub mod totp;
pub mod webhooks;
pub mod webpush;

pub use error::CryptoError;
