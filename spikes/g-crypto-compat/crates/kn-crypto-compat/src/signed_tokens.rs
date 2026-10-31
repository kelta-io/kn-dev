//! HMAC-SHA256 tokens that today's Kelta puts in URLs and email headers. All four keys are env
//! strings used as their raw UTF-8 bytes — the Makefile generates them with
//! `openssl rand -base64 48`, but nothing base64-decodes them. Decoding them in Rust would change
//! every MAC.

use hmac::{Hmac, Mac};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::error::{CryptoError, Result};
use crate::java;

type HmacSha256 = Hmac<Sha256>;

/// An HMAC key taken from an env string exactly as the reference does (`secret.getBytes(UTF_8)`).
pub struct EnvHmacKey(Vec<u8>);

impl EnvHmacKey {
    pub fn from_env_value(value: &str) -> Result<Self> {
        if value.trim().is_empty() {
            return Err(CryptoError::Key("secret is blank"));
        }
        Ok(Self(value.as_bytes().to_vec()))
    }

    pub fn mac(&self, data: &[u8]) -> Vec<u8> {
        let mut m = HmacSha256::new_from_slice(&self.0).expect("HMAC accepts any key length");
        m.update(data);
        m.finalize().into_bytes().to_vec()
    }

    pub fn mac_hex(&self, data: &[u8]) -> String {
        hex::encode(self.mac(data))
    }
}

/// Splits `payload.mac` at the first dot, rejecting an empty side (both reference verifiers).
fn split_token(token: &str) -> Option<(&str, &str)> {
    if token.trim().is_empty() {
        return None;
    }
    let dot = token.find('.')?;
    if dot == 0 || dot == token.len() - 1 {
        return None;
    }
    Some((&token[..dot], &token[dot + 1..]))
}

// ── Campaign tracking + flow-mail unsubscribe (TrackingTokenService) ─────────────────────────

/// `CAMPAIGN_TRACKING_SECRET`: open-pixel, click-redirect and unsubscribe links.
pub struct TrackingTokens(EnvHmacKey);

pub const ADDRESS_DOMAIN: &str = "email-unsub:v1:";

impl TrackingTokens {
    pub fn new(secret: &str) -> Result<Self> {
        Ok(Self(EnvHmacKey::from_env_value(secret)?))
    }

    /// `base64url(recipientId) + "." + base64url(HMAC(recipientId))`.
    pub fn sign(&self, recipient_id: &str) -> String {
        format!(
            "{}.{}",
            java::b64url_encode(recipient_id.as_bytes()),
            java::b64url_encode(&self.0.mac(recipient_id.as_bytes()))
        )
    }

    pub fn verify(&self, token: &str) -> Option<String> {
        self.verify_payload(token, "")
    }

    /// Payload `tenantId \n lower(strip(email))`, MAC over `email-unsub:v1:` + payload.
    pub fn sign_address(&self, tenant_id: &str, email: &str) -> Result<String> {
        if tenant_id.trim().is_empty() || email.trim().is_empty() {
            return Err(CryptoError::Format("tenantId and email are required"));
        }
        if tenant_id.contains('\n') || email.contains('\n') {
            return Err(CryptoError::Format("line break in tenantId or email"));
        }
        // Java strip() trims Unicode whitespace; toLowerCase(Locale.ROOT).
        let payload = format!("{tenant_id}\n{}", email.trim().to_lowercase());
        Ok(format!(
            "{}.{}",
            java::b64url_encode(payload.as_bytes()),
            java::b64url_encode(&self.0.mac(format!("{ADDRESS_DOMAIN}{payload}").as_bytes()))
        ))
    }

    pub fn verify_address(&self, token: &str) -> Option<(String, String)> {
        let payload = self.verify_payload(token, ADDRESS_DOMAIN)?;
        let sep = payload.find('\n')?;
        if sep == 0 || sep == payload.len() - 1 {
            return None;
        }
        Some((payload[..sep].to_owned(), payload[sep + 1..].to_owned()))
    }

    fn verify_payload(&self, token: &str, domain: &str) -> Option<String> {
        let (p, m) = split_token(token)?;
        let payload = java::utf8_lossy(&java::b64url_decode(p).ok()?);
        let presented = java::b64url_decode(m).ok()?;
        let expected = self.0.mac(format!("{domain}{payload}").as_bytes());
        java::ct_eq(&expected, &presented).then_some(payload)
    }
}

// ── Telehealth visit links (VisitTokenService) ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisitClaim {
    pub tenant_id: String,
    pub appointment_id: String,
    pub portal_user_id: String,
    pub exp: i64,
}

/// `KELTA_TELEHEALTH_VISIT_SECRET`: `base64url(t|a|u|exp) + "." + base64url(HMAC(payload))`.
pub struct VisitTokens(EnvHmacKey);

impl VisitTokens {
    pub fn new(secret: &str) -> Result<Self> {
        Ok(Self(EnvHmacKey::from_env_value(secret)?))
    }

    pub fn sign(
        &self,
        tenant_id: &str,
        appointment_id: &str,
        portal_user_id: &str,
        exp: i64,
    ) -> String {
        let payload = format!("{tenant_id}|{appointment_id}|{portal_user_id}|{exp}");
        format!(
            "{}.{}",
            java::b64url_encode(payload.as_bytes()),
            java::b64url_encode(&self.0.mac(payload.as_bytes()))
        )
    }

    /// Signature, then shape, then expiry (`now > exp` is expired; `now == exp` is still valid).
    pub fn verify(&self, token: &str, now: i64) -> Option<VisitClaim> {
        let (p, m) = split_token(token)?;
        let payload = java::utf8_lossy(&java::b64url_decode(p).ok()?);
        let mac = java::b64url_decode(m).ok()?;
        if !java::ct_eq(&mac, &self.0.mac(payload.as_bytes())) {
            return None;
        }
        let parts = java::split_drop_trailing(&payload, '|');
        if parts.len() != 4 {
            return None;
        }
        let exp: i64 = parts[3].parse().ok()?;
        if now > exp {
            return None;
        }
        Some(VisitClaim {
            tenant_id: parts[0].to_owned(),
            appointment_id: parts[1].to_owned(),
            portal_user_id: parts[2].to_owned(),
            exp,
        })
    }
}

// ── Support-mailbox Reply-To thread tokens (MailboxVerpService) ─────────────────────────────

/// `KELTA_MAILBOX_VERP_SECRET`: `<local>+t<threadId>.<hmac8>@<domain>`, hmac8 = first 8 hex
/// chars of HMAC(lower(threadId)).
pub struct VerpTokens {
    key: EnvHmacKey,
    pattern: Regex,
}

impl VerpTokens {
    pub fn new(secret: &str) -> Result<Self> {
        Ok(Self {
            key: EnvHmacKey::from_env_value(secret)?,
            pattern: Regex::new(r"(?i)\+t([0-9a-f-]{36})\.([0-9a-f]{8})@").expect("static regex"),
        })
    }

    fn tag(&self, thread_id: &str) -> String {
        self.key.mac_hex(thread_id.to_lowercase().as_bytes())[..8].to_owned()
    }

    pub fn reply_to(&self, local_part: &str, verp_domain: &str, thread_id: &str) -> Option<String> {
        if verp_domain.trim().is_empty()
            || local_part.trim().is_empty()
            || thread_id.trim().is_empty()
        {
            return None;
        }
        Some(format!(
            "{local_part}+t{thread_id}.{}@{verp_domain}",
            self.tag(thread_id)
        ))
    }

    /// First token in the header whose tag verifies; a bad tag is skipped, not an error.
    pub fn thread_id_from(&self, recipients: &str) -> Option<String> {
        for caps in self.pattern.captures_iter(recipients) {
            let thread = caps[1].to_lowercase();
            let presented = caps[2].to_lowercase();
            if java::ct_eq(self.tag(&thread).as_bytes(), presented.as_bytes()) {
                return Some(thread);
            }
        }
        None
    }
}

// ── ALTCHA bot challenge (AltchaBotChallengeVerifier) ───────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AltchaResult {
    Valid,
    Invalid,
}

/// Verifies a client's base64 JSON solution. Replay protection (one claim per challenge across
/// the fleet) is the caller's: today a Redis `SETNX`, in Kelta Next a NATS KV create.
pub fn altcha_verify(hmac_key: &str, payload: &str, now: i64) -> AltchaResult {
    let Some(sol) = java::b64_decode(payload.trim())
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    else {
        return AltchaResult::Invalid;
    };
    let text = |k: &str| sol.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let (Some(alg), Some(challenge), Some(salt), Some(signature)) = (
        text("algorithm"),
        text("challenge"),
        text("salt"),
        text("signature"),
    ) else {
        return AltchaResult::Invalid;
    };
    // JsonNode.asLong() truncates a fractional number.
    let Some(number) = sol
        .get("number")
        .and_then(|n| n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)))
    else {
        return AltchaResult::Invalid;
    };
    if alg != "SHA-256" {
        return AltchaResult::Invalid;
    }
    let Ok(key) = EnvHmacKey::from_env_value(hmac_key) else {
        return AltchaResult::Invalid;
    };
    if !java::ct_eq(
        key.mac_hex(challenge.as_bytes()).as_bytes(),
        signature.as_bytes(),
    ) {
        return AltchaResult::Invalid;
    }
    let Some(marker) = salt.find("?expires=") else {
        return AltchaResult::Invalid;
    };
    let Ok(expires) = salt[marker + "?expires=".len()..].trim().parse::<i64>() else {
        return AltchaResult::Invalid;
    };
    if now > expires {
        return AltchaResult::Invalid;
    }
    let expected = hex::encode(Sha256::digest(format!("{salt}{number}").as_bytes()));
    if java::ct_eq(expected.as_bytes(), challenge.as_bytes()) {
        AltchaResult::Valid
    } else {
        AltchaResult::Invalid
    }
}
