//! Unkeyed SHA-256 digests the reference stores or compares: lowercase hex of the UTF-8 text.
//!
//! - PAT `user_api_token.token_hash` (`klt_` + 40 `[A-Za-z0-9]`; `token_prefix` = first 8 chars)
//! - `portal_login_token.token_hash` (raw = 64 hex chars), `scim_client.token_hash`,
//!   `connected_app_token.token_hash` (of the JWT `jti`), `sms_verification.code_hash`,
//!   web-push `push_device.device_token` (of the endpoint URL)
//! - content checksums: module JAR / UI bundle, `api_spec.spec_hash`, idempotency
//!   `response_hash`, telehealth archive `sha256`, mailbox raw-mail digest

use sha2::{Digest, Sha256};

use crate::java;

pub const PAT_PREFIX: &str = "klt_";

pub fn sha256_hex(text: &str) -> String {
    sha256_hex_bytes(text.as_bytes())
}

pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The display prefix the PAT list shows (`rawToken.substring(0, min(len, 8))`).
pub fn pat_display_prefix(token: &str) -> String {
    token.chars().take(8).collect()
}

/// Gateway `PatAuthenticationFilter`: a bearer token is a PAT iff it starts with `klt_`.
pub fn is_pat(token: &str) -> bool {
    token.starts_with(PAT_PREFIX)
}

/// `ModuleAssertionSigner.bodySha256`: base64url (unpadded) SHA-256.
pub fn body_sha256_b64url(body: &[u8]) -> String {
    java::b64url_encode(&Sha256::digest(body))
}

/// LiveKit webhook `sha256` claim: standard padded base64 SHA-256.
pub fn body_sha256_b64(body: &[u8]) -> String {
    java::b64_encode(&Sha256::digest(body))
}
