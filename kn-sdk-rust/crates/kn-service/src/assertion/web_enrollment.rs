//! Closed route-specific browser push proof (P6.14 A4–A5). A syntactically valid body
//! establishes neither caller identity nor admission nor subscription validity.
use super::AssertionError;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use kn_config::Secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// Fixed audience of the original native route.
pub const AUDIENCE: &str = "kn-notify";
/// Protected header of the single dedicated internal forwarding route.
pub const FORWARDED_HEADER: &str = "kn-web-enrollment-assertion";
/// Maximum exact body that the pinned edge transport can replay for the web proof.
pub const MAX_PROOF_BODY_BYTES: u64 = 64 * 1024;
const KIND: &str = "web-push-enrollment";

/// A purpose-bound proof. Sensitive hashes and the nonce are redacted from debug.
#[derive(Clone, PartialEq, Eq)]
pub struct Proof {
    nonce: Secret<[u8; 16]>,
    digest: Secret<[u8; 32]>,
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebEnrollmentProof(<redacted>)")
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    kind: String,
    nonce: String,
    digest: String,
}

fn decode<const N: usize>(value: &str) -> Result<[u8; N], AssertionError> {
    let bytes: [u8; N] = URL_SAFE_NO_PAD
        .decode(value)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(AssertionError::Malformed("invalid web enrollment proof"))?;
    if URL_SAFE_NO_PAD.encode(bytes) != value {
        return Err(AssertionError::Malformed("invalid web enrollment proof"));
    }
    Ok(bytes)
}

impl Proof {
    /// Bind the exact bytes to a unique nonce supplied by the edge's CSPRNG.
    pub fn bind(nonce: [u8; 16], body: &[u8]) -> Self {
        Self {
            nonce: Secret::new(nonce),
            digest: Secret::new(Sha256::digest(body).into()),
        }
    }

    /// The receipt uniqueness key. Never public output.
    pub fn nonce(&self) -> &[u8; 16] {
        self.nonce.expose()
    }

    /// Check the exact forwarded bytes before parsing or using them.
    pub fn matches(&self, body: &[u8]) -> bool {
        let digest: [u8; 32] = Sha256::digest(body).into();
        *self.digest.expose() == digest
    }
}

impl Serialize for Proof {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Wire {
            kind: KIND.to_owned(),
            nonce: URL_SAFE_NO_PAD.encode(self.nonce.expose()),
            digest: URL_SAFE_NO_PAD.encode(self.digest.expose()),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Proof {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = Wire::deserialize(deserializer)?;
        if wire.kind != KIND {
            return Err(serde::de::Error::custom("invalid web enrollment proof"));
        }
        let nonce = decode(&wire.nonce).map_err(serde::de::Error::custom)?;
        let digest = decode(&wire.digest).map_err(serde::de::Error::custom)?;
        Ok(Self {
            nonce: Secret::new(nonce),
            digest: Secret::new(digest),
        })
    }
}

/// Only the canonical tenant-prefixed native route, with no query. The authority still
/// compares this slug with the signed tenant's trusted current registry entry.
pub fn target_slug(target: &str) -> Option<&str> {
    let slug = target.strip_prefix('/')?.strip_suffix("/api/notify/push-devices")?;
    let bytes = slug.as_bytes();
    ((3..=63).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && (bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit()))
    .then_some(slug)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    data: Resource,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource {
    #[serde(rename = "type")]
    kind: ResourceKind,
    attributes: Attributes,
}

#[derive(Deserialize)]
enum ResourceKind {
    #[serde(rename = "push-devices")]
    PushDevices,
}

#[derive(Deserialize)]
enum Platform {
    #[serde(rename = "web")]
    Web,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Attributes {
    platform: Platform,
    app_id: String,
    key_version: String,
    locale: String,
    subscription: Subscription,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscription {
    endpoint: String,
    p256dh: String,
    auth: String,
}

/// Closed browser registration body; raw subscription values remain redacted.
#[derive(Debug)]
pub struct Body {
    /// Requested connected application.
    pub app_id: String,
    /// Requested current VAPID key version.
    pub key_version: String,
    /// Device locale as sent.
    pub locale: String,
    /// Sensitive provider subscription URL.
    pub endpoint: Secret<String>,
    /// Sensitive subscription ECDH point.
    pub p256dh: Secret<String>,
    /// Sensitive subscription authentication secret.
    pub auth: Secret<String>,
}

/// Existing native device locale grammar, shared by both browser enrollment authorities.
pub fn valid_locale(locale: &str) -> bool {
    if locale.len() > 35 || !locale.is_ascii() {
        return false;
    }
    let mut parts = locale.split('-');
    let language = parts.next().unwrap_or_default();
    (2..=3).contains(&language.len())
        && language.bytes().all(|c| c.is_ascii_lowercase())
        && parts.all(|part| (2..=8).contains(&part.len()) && part.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Closed typed parsing rejects duplicate members, extra identity fields and native shapes.
/// Callers enforce the route body-size limit and independently validate values.
pub fn parse_body(bytes: &[u8]) -> Option<Body> {
    let Document { data } = serde_json::from_slice(bytes).ok()?;
    let Resource {
        kind: ResourceKind::PushDevices,
        attributes,
    } = data;
    let Attributes {
        platform: Platform::Web,
        app_id,
        key_version,
        locale,
        subscription,
    } = attributes;
    Some(Body {
        app_id,
        key_version,
        locale,
        endpoint: Secret::new(subscription.endpoint),
        p256dh: Secret::new(subscription.p256dh),
        auth: Secret::new(subscription.auth),
    })
}

// An explicitly present marker must be an object; only an omitted claim denotes absence.
pub(super) fn present_proof<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Proof>, D::Error> {
    Proof::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    const BODY: &str = r#"{"data":{"type":"push-devices","attributes":{"platform":"web","appId":"fixture","keyVersion":"v1","locale":"en","subscription":{"endpoint":"https://example.test/secret","p256dh":"point","auth":"secret"}}}}"#;

    #[test]
    fn strict_body_rejects_duplicate_fields_even_when_equal() {
        assert_eq!(parse_body(BODY.as_bytes()).unwrap().app_id, "fixture");
        for body in [
            BODY.replace(r#""platform":"web""#, r#""platform":"web","platform":"web""#),
            BODY.replace(r#""platform":"web""#, r#""platform":"apple","platform":"web""#),
            BODY.replace(
                r#""type":"push-devices""#,
                r#""type":"push-devices","type":"push-devices""#,
            ),
            BODY.replace(r#""auth":"secret""#, r#""auth":"secret","auth":"secret""#),
            BODY.replace(r#""locale":"en""#, r#""locale":"en","subject":"forged""#),
            BODY.replace(r#""platform":"web""#, r#""platform":"android""#),
        ] {
            assert!(parse_body(body.as_bytes()).is_none());
        }
    }
}
