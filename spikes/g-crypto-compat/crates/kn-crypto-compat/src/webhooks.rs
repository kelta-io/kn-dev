//! Inbound webhook signatures today's Kelta verifies. None of them is persisted, but every
//! sender (Stripe, an inbound-mail relay, a flow webhook caller, AWS SNS) keeps signing the same
//! way after the cutover, so the Rust verifiers must accept exactly what the Java ones accept.

use hmac::{Hmac, Mac};
use rsa::RsaPublicKey;
use rsa::pkcs1v15::{Signature as RsaSignature, VerifyingKey as RsaVerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier;
use serde_json::Value;
use sha2::Sha256;
use x509_cert::Certificate;
use x509_cert::der::{Decode, Encode};

use crate::error::{CryptoError, Result};
use crate::java;

type HmacSha256 = Hmac<Sha256>;

fn hmac(secret: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

// ── Stripe (kelta-modules/billing StripeSignatureVerifier) ──────────────────────────────────

pub const STRIPE_DEFAULT_TOLERANCE_SECONDS: i64 = 300;

#[derive(Debug, PartialEq, Eq)]
pub struct StripeSignature {
    pub timestamp: i64,
    pub signatures: Vec<String>,
}

/// `t=<seconds>,v1=<hex>[,v1=<hex>…]`; unknown schemes (`v0`) are ignored; a bad `t` fails all.
pub fn stripe_parse(header: &str) -> Option<StripeSignature> {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in java::split_drop_trailing(header, ',') {
        let Some(eq) = part.find('=') else { continue };
        if eq == 0 {
            continue;
        }
        let key = java::trim(&part[..eq]);
        let value = java::trim(&part[eq + 1..]);
        if key == "t" {
            timestamp = Some(value.parse::<i64>().ok()?);
        } else if key == "v1" && !value.is_empty() {
            signatures.push(value.to_owned());
        }
    }
    Some(StripeSignature {
        timestamp: timestamp?,
        signatures,
    })
}

/// Signed payload `"<t as a canonical long>.<raw body>"`; any `v1` may match; `|now - t|` must
/// be within the tolerance (future-dated headers are rejected too).
pub fn stripe_verify(
    header: &str,
    raw_body: &str,
    signing_secret: &str,
    tolerance_seconds: i64,
    now: i64,
) -> bool {
    if header.trim().is_empty() || signing_secret.trim().is_empty() {
        return false;
    }
    let Some(parsed) = stripe_parse(header) else {
        return false;
    };
    if parsed.signatures.is_empty() {
        return false;
    }
    if (i128::from(now) - i128::from(parsed.timestamp)).abs() > i128::from(tolerance_seconds) {
        return false;
    }
    let expected = hmac(
        signing_secret.as_bytes(),
        format!("{}.{raw_body}", parsed.timestamp).as_bytes(),
    );
    parsed
        .signatures
        .iter()
        .filter_map(|candidate| hex::decode(candidate).ok())
        .any(|provided| java::ct_eq(&expected, &provided))
}

// ── Generic inbound mail (GenericHmacInboundAdapter) ────────────────────────────────────────

pub const GENERIC_SIGNATURE_HEADER: &str = "X-Kelta-Signature";
pub const GENERIC_MAX_SKEW_SECONDS: i64 = 300;

/// `X-Kelta-Signature: t=<seconds>,v1=<hex>`, HMAC over the **raw** `t` text + `.` + body, hex
/// compared case-insensitively. The current or the previous (rotation overlap) secret may match.
pub fn generic_hmac_verify(
    header: Option<&str>,
    raw_body: &[u8],
    current_secret: Option<&str>,
    previous_secret: Option<&str>,
    now: i64,
) -> bool {
    let Some(header) = header.filter(|h| !h.trim().is_empty()) else {
        return false;
    };
    let mut timestamp = None;
    let mut signature = None;
    for part in java::split_drop_trailing(header, ',') {
        let Some((k, v)) = java::trim(part).split_once('=') else {
            continue;
        };
        match k {
            "t" => timestamp = Some(v),
            "v1" => signature = Some(v),
            _ => {}
        }
    }
    let (Some(timestamp), Some(signature)) = (timestamp, signature) else {
        return false;
    };
    let Ok(ts) = timestamp.parse::<i64>() else {
        return false;
    };
    if (i128::from(now) - i128::from(ts)).abs() > i128::from(GENERIC_MAX_SKEW_SECONDS) {
        return false;
    }
    let mut payload = format!("{timestamp}.").into_bytes();
    payload.extend_from_slice(raw_body);
    let presented = java::trim(signature).to_lowercase();
    [current_secret, previous_secret]
        .into_iter()
        .flatten()
        .any(|secret| {
            !secret.trim().is_empty()
                && java::ct_eq(
                    hex::encode(hmac(secret.as_bytes(), &payload)).as_bytes(),
                    presented.as_bytes(),
                )
        })
}

// ── Flow webhooks (FlowWebhookPolicy) ───────────────────────────────────────────────────────

pub const FLOW_SECRET_HEADER: &str = "X-Kelta-Webhook-Secret";
pub const FLOW_SIGNATURE_PARAM: &str = "sig";

/// Ordered name → values (a `LinkedHashMap<String, List<String>>`).
pub type Params = Vec<(String, Vec<String>)>;

/// `decodeParameters`: split on `&` (empty pairs skipped), first `=` separates, both sides
/// `URLDecoder`-decoded; a malformed escape is an error.
pub fn decode_parameters(raw: &str) -> Result<Params> {
    let mut params: Params = Vec::new();
    for pair in java::split_drop_trailing(raw, '&') {
        if pair.is_empty() {
            continue;
        }
        let (name, value) = match pair.find('=') {
            Some(eq) => (
                java::url_decode(&pair[..eq])?,
                java::url_decode(&pair[eq + 1..])?,
            ),
            None => (java::url_decode(pair)?, String::new()),
        };
        match params.iter_mut().find(|(n, _)| *n == name) {
            Some((_, values)) => values.push(value),
            None => params.push((name, vec![value])),
        }
    }
    Ok(params)
}

/// Every decoded parameter except `sig` as `name=value`, ordered by name then value in Java
/// `String.compareTo` (UTF-16) order, joined with `&`. Values are not re-encoded.
pub fn canonical_query(params: &Params) -> String {
    let mut entries: Vec<(&str, &str)> = params
        .iter()
        .filter(|(name, _)| name != FLOW_SIGNATURE_PARAM)
        .flat_map(|(name, values)| values.iter().map(move |v| (name.as_str(), v.as_str())))
        .collect();
    entries.sort_by(|a, b| java::utf16_cmp(a.0, b.0).then_with(|| java::utf16_cmp(a.1, b.1)));
    entries
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Lowercase hex HMAC-SHA256.
pub fn flow_sign(secret: &str, message: &str) -> String {
    hex::encode(hmac(secret.as_bytes(), message.as_bytes()))
}

/// `authenticates`: no secret configured = open; else the header secret, or exactly one `sig`.
pub fn flow_authenticates(
    secret: Option<&str>,
    header_secret: Option<&str>,
    query: &Params,
) -> bool {
    let Some(secret) = secret else { return true };
    if header_secret.is_some_and(|h| java::ct_eq(secret.as_bytes(), h.as_bytes())) {
        return true;
    }
    let Some((_, sigs)) = query.iter().find(|(n, _)| n == FLOW_SIGNATURE_PARAM) else {
        return false;
    };
    if sigs.len() != 1 {
        return false;
    }
    let expected = flow_sign(secret, &canonical_query(query));
    java::ct_eq(expected.as_bytes(), sigs[0].to_lowercase().as_bytes())
}

// ── AWS SNS (SnsSignatureVerifier) ──────────────────────────────────────────────────────────

/// `isRealSnsCertUrl`: scheme exactly `https`, host `^sns\.[a-zA-Z0-9-]{1,20}\.amazonaws\.com$`.
pub fn is_real_sns_cert_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host_port.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host_port,
    };
    let Some(region) = host
        .strip_prefix("sns.")
        .and_then(|h| h.strip_suffix(".amazonaws.com"))
    else {
        return false;
    };
    (1..=20).contains(&region.len())
        && region
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Jackson `path(field).asText(default)`.
fn as_text(message: &Value, field: &str, default: &str) -> String {
    match message.get(field) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Object(_) | Value::Array(_)) => String::new(),
        Some(Value::Null) | None => default.to_owned(),
    }
}

/// The SNS string-to-sign: `Field\nvalue\n` per field, in AWS's fixed order.
pub fn sns_canonical(message: &Value) -> String {
    let notification = message.get("Type").and_then(Value::as_str) == Some("Notification");
    let fields: &[&str] = if notification {
        let has_subject = !matches!(message.get("Subject"), None | Some(Value::Null));
        if has_subject {
            &[
                "Message",
                "MessageId",
                "Subject",
                "Timestamp",
                "TopicArn",
                "Type",
            ]
        } else {
            &["Message", "MessageId", "Timestamp", "TopicArn", "Type"]
        }
    } else {
        &[
            "Message",
            "MessageId",
            "SubscribeURL",
            "Timestamp",
            "Token",
            "TopicArn",
            "Type",
        ]
    };
    let mut out = String::new();
    for f in fields {
        out.push_str(f);
        out.push('\n');
        out.push_str(&as_text(message, f, ""));
        out.push('\n');
    }
    out
}

/// The RSA public key from a PEM X.509 certificate (what `CertificateFactory` reads).
pub fn certificate_public_key(cert_pem: &str) -> Result<RsaPublicKey> {
    let der = certificate_der(cert_pem)?;
    let cert =
        Certificate::from_der(&der).map_err(|_| CryptoError::Format("not an X.509 certificate"))?;
    let spki = cert
        .tbs_certificate
        .subject_public_key_info
        .to_der()
        .map_err(|_| CryptoError::Format("certificate SPKI"))?;
    RsaPublicKey::from_public_key_der(&spki)
        .map_err(|_| CryptoError::Key("certificate key is not RSA"))
}

/// The first `CERTIFICATE` PEM block's DER, ignoring text around it.
pub fn certificate_der(pem: &str) -> Result<Vec<u8>> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let start = pem
        .find(BEGIN)
        .ok_or(CryptoError::Format("no CERTIFICATE PEM block"))?
        + BEGIN.len();
    let end = pem[start..]
        .find(END)
        .ok_or(CryptoError::Format("unterminated CERTIFICATE PEM block"))?
        + start;
    java::b64_decode(&java::strip_java_whitespace(&pem[start..end]))
}

/// `verify(message, expectedTopicArn)` with the signing certificate already fetched from a URL
/// that passed [`is_real_sns_cert_url`]. `SignatureVersion` `"2"` = SHA256withRSA, anything else
/// SHA1withRSA.
pub fn sns_verify(message_json: &str, cert_pem: &str, expected_topic_arn: Option<&str>) -> bool {
    let Ok(message) = serde_json::from_str::<Value>(message_json) else {
        return false;
    };
    if let Some(expected) = expected_topic_arn.filter(|t| !t.trim().is_empty())
        && message.get("TopicArn").and_then(Value::as_str) != Some(expected)
    {
        return false;
    }
    let text = |f: &str| {
        message
            .get(f)
            .filter(|v| !v.is_null())
            .map(|_| as_text(&message, f, ""))
    };
    let (Some(_type), Some(cert_url), Some(signature)) =
        (text("Type"), text("SigningCertURL"), text("Signature"))
    else {
        return false;
    };
    if !is_real_sns_cert_url(&cert_url) {
        return false;
    }
    let Ok(key) = certificate_public_key(cert_pem) else {
        return false;
    };
    let Ok(sig_bytes) = java::b64_decode(&signature) else {
        return false;
    };
    let Ok(sig) = RsaSignature::try_from(sig_bytes.as_slice()) else {
        return false;
    };
    let to_sign = sns_canonical(&message);
    if text("SignatureVersion").as_deref() == Some("2") {
        RsaVerifyingKey::<Sha256>::new(key)
            .verify(to_sign.as_bytes(), &sig)
            .is_ok()
    } else {
        RsaVerifyingKey::<sha1::Sha1>::new(key)
            .verify(to_sign.as_bytes(), &sig)
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sns_cert_host_check() {
        assert!(is_real_sns_cert_url(
            "https://sns.eu-west-1.amazonaws.com/x.pem"
        ));
        assert!(is_real_sns_cert_url(
            "https://sns.us-gov-west-1.amazonaws.com:443/x.pem"
        ));
        assert!(!is_real_sns_cert_url(
            "http://sns.eu-west-1.amazonaws.com/x.pem"
        ));
        assert!(!is_real_sns_cert_url(
            "https://sns.eu-west-1.amazonaws.com.evil.test/x.pem"
        ));
        assert!(!is_real_sns_cert_url(
            "https://evil.test/sns.eu-west-1.amazonaws.com"
        ));
        assert!(!is_real_sns_cert_url("https://sns..amazonaws.com/x.pem"));
    }

    #[test]
    fn stripe_bad_timestamp_fails_closed() {
        assert_eq!(stripe_parse("t=abc,v1=00"), None);
        assert_eq!(stripe_parse("v1=00"), None);
    }
}
