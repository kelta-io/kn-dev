//! The plan and base digests (spec p2/31 R24): the lower-case hex SHA-256 of an ASCII domain
//! followed by the canonical compact JSON of one object.

use core_model::canonical::to_canonical_string;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

const PLAN_DOMAIN: &[u8] = b"kn-config-plan\0v1\0";
const BASE_DOMAIN: &[u8] = b"kn-config-base\0v1\0";
/// A scoped plan's domain (kn-dev spec p6/03 C18): its object adds `scope`.
const SCOPED_PLAN_DOMAIN: &[u8] = b"kn-config-plan\0v2\0";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn framed(domain: &[u8], value: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(to_canonical_string(value).as_bytes());
    hex(&hasher.finalize())
}

/// The digest of a plan object.
pub fn plan(value: &Value) -> String {
    framed(PLAN_DOMAIN, value)
}

/// The digest of a scoped plan object (kn-dev spec p6/03 C18).
pub fn scoped_plan(value: &Value) -> String {
    framed(SCOPED_PLAN_DOMAIN, value)
}

/// The digest of a base object.
pub fn base(value: &Value) -> String {
    framed(BASE_DOMAIN, value)
}

/// The SHA-256 of `value`'s canonical compact JSON, with no domain: an item, `ddl` or `cascade`
/// hash.
pub fn content(value: &Value) -> String {
    hex(&Sha256::digest(to_canonical_string(value).as_bytes()))
}

/// The SHA-256 of `text`: a sidecar-sized value in a change (R26).
pub fn text(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use serde_json::Value;

    const VECTORS: &str = include_str!("../../../schemas/config/31-plan-digest-vectors.json");

    /// kn-protocol's vectors fix the framing.
    #[test]
    fn vectors_match() {
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        for vector in vectors["plan"].as_array().unwrap() {
            assert_eq!(super::plan(&vector["input"]), vector["digest"], "{}", vector["name"]);
        }
        for vector in vectors["scopedPlan"].as_array().unwrap() {
            assert_eq!(
                super::scoped_plan(&vector["input"]),
                vector["digest"],
                "{}",
                vector["name"]
            );
        }
        for vector in vectors["base"].as_array().unwrap() {
            assert_eq!(super::base(&vector["input"]), vector["digest"], "{}", vector["name"]);
        }
    }
}
