//! The connector capabilities (kn-dev spec p10/16 R6, R24, R38): `connectors.inbound` and its
//! self-test twin, which take a vendor message's headers and raw body and answer
//! [`Verification`] or a signature, never the key; and `connectors.oauth2`, the destination check
//! made before a client-credentials secret is opened. A security path.
//!
//! The key is opened into a zeroized buffer, used for one comparison and dropped. A
//! `connector-webhook-secret` holds `{key, previousKey?}`: both verify, so a rotation does not
//! drop a delivery (spec p3/14 D7). Every comparison is constant time and never stops early.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use core_flows::webhooks::signature::{self};
use core_protection::FieldKeys;
use hmac::{KeyInit, Mac};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::{Refusal, Verification};
use crate::seal::{self, Slot};

/// The verify-only capability of the inbound receiver (R24).
pub const CONNECTORS_INBOUND: &str = "connectors.inbound";
/// The self-test twin (R38): signs a message for the connector's own route.
pub const CONNECTORS_INBOUND_SELFTEST: &str = "connectors.inbound-selftest";
/// The OAuth 2.0 token capability (R6).
pub const CONNECTORS_OAUTH2: &str = "connectors.oauth2";
/// The consumer of all three.
pub const CONNECTORS_CONSUMER: &str = "kn-core";

/// The credential type of an inbound secret (R24).
pub const WEBHOOK_SECRET_TYPE: &str = "connector-webhook-secret";
/// The credential type of a client-credentials secret (R5).
pub const OAUTH2_TYPE: &str = "oauth2-client-credentials";

/// `signature-schemes` (R24): a closed catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Standard Webhooks v1 (spec p3/14 C8).
    StandardWebhooks,
    /// An HMAC-SHA256 of the raw body, or of `<timestamp>.<body>`, in one header.
    HmacSha256Header,
    /// One header equal to the secret.
    SharedSecretHeader,
}

impl Scheme {
    /// The catalog key.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StandardWebhooks => "standard-webhooks",
            Self::HmacSha256Header => "hmac-sha256-header",
            Self::SharedSecretHeader => "shared-secret-header",
        }
    }

    /// The scheme of a catalog key.
    pub fn parse(key: &str) -> Option<Self> {
        match key {
            "standard-webhooks" => Some(Self::StandardWebhooks),
            "hmac-sha256-header" => Some(Self::HmacSha256Header),
            "shared-secret-header" => Some(Self::SharedSecretHeader),
            _ => None,
        }
    }
}

/// How an HMAC tag is written in its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// Lower- or upper-case hexadecimal.
    Hex,
    /// Standard base64.
    Base64,
}

/// What an HMAC signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignedPayload {
    /// The raw body.
    Body,
    /// `<timestamp>.<body>`.
    TimestampBody,
}

/// The values of one header, as received (each header is read exactly once).
pub type Values<'a> = &'a [&'a [u8]];

/// What the receiver hands the capability: the headers the connector names and the raw body.
#[derive(Clone, Copy, Debug)]
pub struct Inbound<'a> {
    /// The scheme.
    pub scheme: Scheme,
    /// The tag's encoding (hmac scheme).
    pub encoding: Encoding,
    /// What is signed (hmac scheme).
    pub signed: SignedPayload,
    /// The signature header's values (`webhook-signature` for Standard Webhooks).
    pub signature: Values<'a>,
    /// The timestamp header's values (`webhook-timestamp` for Standard Webhooks).
    pub timestamp: Values<'a>,
    /// `webhook-id`'s values (Standard Webhooks only).
    pub id: Values<'a>,
    /// Now, Unix seconds.
    pub now: i64,
    /// The accepted clock difference, seconds.
    pub tolerance: u64,
    /// The raw body.
    pub body: &'a [u8],
}

#[derive(serde::Deserialize)]
struct Keys<'a> {
    #[serde(borrow)]
    key: &'a str,
    #[serde(borrow, default)]
    #[serde(rename = "previousKey")]
    previous: Option<&'a str>,
}

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

fn header_text(values: Values<'_>) -> Option<&str> {
    let [value] = values else { return None };
    let text = std::str::from_utf8(value).ok()?;
    text.bytes()
        .all(|b| (0x20..0x7f).contains(&b) || b == b'\t')
        .then(|| text.trim_matches([' ', '\t']))
}

fn timestamp_ok(values: Values<'_>, now: i64, tolerance: u64) -> Option<String> {
    let text = header_text(values)?;
    if text.is_empty() || text.len() > 12 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds: i64 = text.parse().ok()?;
    let tolerance = i64::try_from(tolerance).ok()?;
    (now.checked_sub(seconds)?.checked_abs()? <= tolerance).then(|| text.to_owned())
}

fn decode_tag(text: &str, encoding: Encoding) -> Option<Vec<u8>> {
    let text = text.strip_prefix("sha256=").unwrap_or(text);
    match encoding {
        Encoding::Hex => {
            if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            (0..32)
                .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok())
                .collect()
        }
        Encoding::Base64 => STANDARD.decode(text).ok().filter(|tag| tag.len() == 32),
    }
}

fn hmac_tag(key: &[u8], parts: &[&[u8]]) -> Option<[u8; 32]> {
    let mut mac = HmacSha256::new_from_slice(key).ok()?;
    for part in parts {
        mac.update(part);
    }
    Some(mac.finalize().into_bytes().into())
}

/// One key against the material: `true` when it verifies. Compared in full, constant time.
fn key_verifies(key: &str, input: &Inbound<'_>) -> bool {
    match input.scheme {
        Scheme::StandardWebhooks => {
            let Some(encoded) = key.strip_prefix("whsec_") else {
                return false;
            };
            let mut decoded = Zeroizing::new(vec![0u8; base64::decoded_len_estimate(encoded.len())]);
            let Ok(length) = STANDARD.decode_slice(encoded, &mut decoded[..]) else {
                return false;
            };
            let Ok(delivery) = signature::parse(input.id, input.timestamp, input.signature, input.now, input.tolerance)
            else {
                return false;
            };
            signature::verify(&decoded[..length], &delivery, input.body)
        }
        Scheme::HmacSha256Header => {
            let Some(text) = header_text(input.signature) else {
                return false;
            };
            let Some(sent) = decode_tag(text, input.encoding) else {
                return false;
            };
            let expected = match input.signed {
                SignedPayload::Body => hmac_tag(key.as_bytes(), &[input.body]),
                SignedPayload::TimestampBody => {
                    let Some(stamp) = timestamp_ok(input.timestamp, input.now, input.tolerance) else {
                        return false;
                    };
                    hmac_tag(key.as_bytes(), &[stamp.as_bytes(), b".", input.body])
                }
            };
            expected.is_some_and(|tag| bool::from(tag.ct_eq(sent.as_slice())))
        }
        Scheme::SharedSecretHeader => {
            let Some(text) = header_text(input.signature) else {
                return false;
            };
            // Equal lengths compare in constant time; a different length is a refusal at once,
            // which reveals only the length of a value the sender chose.
            text.len() == key.len() && bool::from(text.as_bytes().ct_eq(key.as_bytes()))
        }
    }
}

/// `connectors.inbound` (R24): opens `envelope` for `slot` (the connector's own bound
/// `connector-webhook-secret`), and answers [`Verification::Verified`] when the material verifies
/// under `key` or `previousKey`. The caller checked the credential row (type, `active`, that its
/// `connector` is the connector's name, which `slot`'s binding digest also seals).
pub async fn connectors_inbound(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    envelope: &[u8],
    input: &Inbound<'_>,
) -> Verification {
    let plaintext = match seal::open_zeroizing(keys, slot, envelope).await {
        Ok(plaintext) => plaintext,
        Err(failure) => return Verification::Refused(Refusal::Unavailable(failure.reason())),
    };
    let Ok(secret) = serde_json::from_slice::<Keys<'_>>(plaintext.expose()) else {
        return Verification::Refused(Refusal::Unavailable("the secret is not a connector-webhook-secret"));
    };
    // Both keys are always compared: the time taken does not tell which one matched.
    let current = key_verifies(secret.key, input);
    let previous = secret.previous.is_some_and(|key| key_verifies(key, input));
    if current | previous {
        Verification::Verified
    } else {
        Verification::Refused(Refusal::Signature)
    }
}

/// The headers of a message the self-test sends to the connector's own route: names are the
/// connector's, values are computed here. No key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfTestHeaders {
    /// `(name, value)` pairs for the signature, and the timestamp or id headers the scheme needs.
    pub headers: Vec<(String, String)>,
}

/// The connector's signature format.
#[derive(Clone, Copy, Debug)]
pub struct Format {
    /// The scheme.
    pub scheme: Scheme,
    /// The tag's encoding.
    pub encoding: Encoding,
    /// What is signed.
    pub signed: SignedPayload,
}

/// The names of the headers a self-test message carries.
#[derive(Clone, Copy, Debug)]
pub struct HeaderNames<'a> {
    /// The signature header.
    pub signature: &'a str,
    /// The timestamp header, when the scheme has one.
    pub timestamp: Option<&'a str>,
}

/// `connectors.inbound-selftest` (R38): signs `body` with the connector's own key so core can
/// send the connector's route a message of its scheme without the key leaving the vault. The
/// answer holds the signature headers only.
pub async fn connectors_inbound_selftest(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    envelope: &[u8],
    format: Format,
    names: HeaderNames<'_>,
    now: i64,
    body: &[u8],
) -> Result<SelfTestHeaders, Refusal> {
    let Format {
        scheme,
        encoding,
        signed,
    } = format;
    let plaintext = seal::open_zeroizing(keys, slot, envelope)
        .await
        .map_err(|failure| Refusal::Unavailable(failure.reason()))?;
    let secret = serde_json::from_slice::<Keys<'_>>(plaintext.expose())
        .map_err(|_| Refusal::Unavailable("the secret is not a connector-webhook-secret"))?;
    let stamp = now.to_string();
    let mut headers = Vec::new();
    match scheme {
        Scheme::StandardWebhooks => {
            let encoded = secret
                .key
                .strip_prefix("whsec_")
                .ok_or(Refusal::Unavailable("the key is not whsec_"))?;
            let mut decoded = Zeroizing::new(vec![0u8; base64::decoded_len_estimate(encoded.len())]);
            let length = STANDARD
                .decode_slice(encoded, &mut decoded[..])
                .map_err(|_| Refusal::Unavailable("the key is not base64"))?;
            let id = "msg_selftest";
            let tag = hmac_tag(&decoded[..length], &[id.as_bytes(), b".", stamp.as_bytes(), b".", body])
                .ok_or(Refusal::Unavailable("the key is not usable"))?;
            headers.push((signature::ID.to_owned(), id.to_owned()));
            headers.push((signature::TIMESTAMP.to_owned(), stamp));
            headers.push((signature::SIGNATURE.to_owned(), format!("v1,{}", STANDARD.encode(tag))));
        }
        Scheme::HmacSha256Header => {
            let tag = match signed {
                SignedPayload::Body => hmac_tag(secret.key.as_bytes(), &[body]),
                SignedPayload::TimestampBody => hmac_tag(secret.key.as_bytes(), &[stamp.as_bytes(), b".", body]),
            }
            .ok_or(Refusal::Unavailable("the key is not usable"))?;
            let text = match encoding {
                Encoding::Hex => tag.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                Encoding::Base64 => STANDARD.encode(tag),
            };
            headers.push((names.signature.to_owned(), text));
            if let Some(name) = names.timestamp {
                headers.push((name.to_owned(), stamp));
            }
        }
        Scheme::SharedSecretHeader => headers.push((names.signature.to_owned(), secret.key.to_owned())),
    }
    Ok(SelfTestHeaders { headers })
}
