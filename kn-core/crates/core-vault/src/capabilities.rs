//! Verify-only capabilities (spec p3/14 C5, amending spec p3/05 C13): a capability that takes the
//! material to check and answers [`Verification`], never the secret. The secret is opened into a
//! buffer zeroized when dropped ([`crate::seal`]'s `open_zeroizing`), its key decoded into
//! another, and both are gone when the function returns: no public function of this crate
//! returns a key (`the_key_never_leaves_the_vault`).
//!
//! kn-core's receiver chooses the credential (the one the flow's own `trigger.config.secret`
//! names), checks its type, `active` and destination, and records a [`Verification::Verified`]
//! (`lastUsedAt`, the counter, the audit window); a refusal records nothing.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use core_flows::webhooks::signature::{self, Delivery};
use core_protection::FieldKeys;
use zeroize::Zeroizing;

use crate::seal::{self, Slot};

mod connectors;
pub use connectors::*;

/// The webhook receiver's capability.
pub const FLOWS_WEBHOOK: &str = "flows.webhook";
/// Its consumer.
pub const FLOWS_WEBHOOK_CONSUMER: &str = "kn-core";

/// The prefix of a Standard Webhooks secret.
const PREFIX: &str = "whsec_";
/// The shortest and longest key a `webhook-secret` holds, in bytes (spec p3/14 C2).
const KEY_BYTES: std::ops::RangeInclusive<usize> = 24..=64;

/// What a verify-only capability answers: nothing of the secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verification {
    /// The material verifies under the secret.
    Verified,
    /// It does not.
    Refused(Refusal),
}

/// Why a verification was refused, for the receiver's counter and its warning. It holds no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The secret opened, and no signature matched.
    Signature,
    /// The secret did not open, or is not a key this capability takes: the reason.
    Unavailable(&'static str),
}

/// The `webhook-secret` secret's one member, borrowed from the opened plaintext (no copy).
#[derive(serde::Deserialize)]
struct WebhookSecret<'a> {
    #[serde(borrow)]
    key: &'a str,
}

/// `flows.webhook` (spec p3/14 C5, C8 d): opens `envelope` for `slot` (the flow's own bound
/// credential of type `webhook-secret`), decodes its key and checks `delivery`'s `v1` entries
/// against `body`. The caller checked the credential row: its type, `active`, and that its
/// normalized `flow` is the flow's name, which `slot`'s binding digest also seals.
pub async fn flows_webhook(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    envelope: &[u8],
    delivery: &Delivery,
    body: &[u8],
) -> Verification {
    let plaintext = match seal::open_zeroizing(keys, slot, envelope).await {
        Ok(plaintext) => plaintext,
        Err(failure) => return Verification::Refused(Refusal::Unavailable(failure.reason())),
    };
    let Ok(secret) = serde_json::from_slice::<WebhookSecret<'_>>(plaintext.expose()) else {
        return Verification::Refused(Refusal::Unavailable("the secret is not a webhook-secret"));
    };
    let Some(encoded) = secret.key.strip_prefix(PREFIX) else {
        return Verification::Refused(Refusal::Unavailable("the key is not whsec_"));
    };
    let mut decoded = Zeroizing::new(vec![0u8; base64::decoded_len_estimate(encoded.len())]);
    let length = match STANDARD.decode_slice(encoded, &mut decoded[..]) {
        Ok(length) if KEY_BYTES.contains(&length) => length,
        _ => return Verification::Refused(Refusal::Unavailable("the key is not base64 of 24 to 64 bytes")),
    };
    let key = &decoded[..length];
    if signature::verify(key, delivery, body) {
        Verification::Verified
    } else {
        Verification::Refused(Refusal::Signature)
    }
}

/// Whether `key` is a `webhook-secret` key the capability takes: `whsec_` and the strict base64
/// of 24 to 64 bytes (spec p3/14 C2). The save checks it, so a stored secret can verify; the
/// answer is a yes or no, never the key.
pub fn is_webhook_key(key: &kn_config::Secret<String>) -> bool {
    let Some(encoded) = key.expose().strip_prefix(PREFIX) else {
        return false;
    };
    let mut decoded = Zeroizing::new(vec![0u8; base64::decoded_len_estimate(encoded.len())]);
    STANDARD
        .decode_slice(encoded, &mut decoded[..])
        .is_ok_and(|length| KEY_BYTES.contains(&length))
}

/// The flow engine's api tool capability (kn-dev spec p6/10 C6).
pub const FLOWS_API_OPERATION: &str = "flows.api-operation";
/// Its consumer.
pub const FLOWS_API_OPERATION_CONSUMER: &str = "kn-core";
/// The credential types an `apis` item may name.
pub const API_CREDENTIAL_TYPES: [&str; 3] = ["api-key", "basic-auth", "bearer-token"];

/// The credential row `flows.api-operation` checks before its secret is opened: no value.
#[derive(Clone, Copy, Debug)]
pub struct ApiCredential<'a> {
    /// Its type key.
    pub credential_type: &'a str,
    /// `active`.
    pub active: bool,
    /// Whether a secret is sealed.
    pub secret_set: bool,
    /// Its normalized `baseUrl` property.
    pub base_url: Option<&'a str>,
}

/// The capability that opens the credential of an `llm-models` item for one model call (kn-dev
/// spec p10/12 R12, C8).
pub const FLOWS_LLM: &str = "flows.llm";
/// The credential types `flows.llm` opens (R1): a model takes a key or a bearer token only.
pub const LLM_CREDENTIAL_TYPES: [&str; 2] = ["api-key", "bearer-token"];

/// `flows.llm`'s checks (kn-dev spec p10/12 R12): the credential the model's own `credential`
/// names, of type `api-key` or `bearer-token`, active, with a secret, bound to the model's
/// normalized `base_url`. Never a credential a flow names.
pub fn flows_llm(credential: Option<&ApiCredential<'_>>, base_url: &str) -> Result<(), Refusal> {
    if let Some(c) = credential
        && !LLM_CREDENTIAL_TYPES.contains(&c.credential_type)
    {
        return Err(Refusal::Unavailable("wrong-type"));
    }
    flows_api_operation(credential, base_url)
}

/// `flows.api-operation`'s checks (kn-dev spec p6/10 C6), on the credential the `apis` item's own
/// `credential` names (`None`: it does not exist): one of the three types, active, with a secret,
/// and bound to the API's normalized `base_url`. A refusal's reason is the error's `cause`.
pub fn flows_api_operation(credential: Option<&ApiCredential<'_>>, base_url: &str) -> Result<(), Refusal> {
    let refused = |reason| Err(Refusal::Unavailable(reason));
    let Some(credential) = credential else {
        return refused("missing");
    };
    if !API_CREDENTIAL_TYPES.contains(&credential.credential_type) {
        return refused("wrong-type");
    }
    if !credential.active {
        return refused("inactive");
    }
    if credential.base_url != Some(base_url) {
        return refused("binding-mismatch");
    }
    if !credential.secret_set {
        return refused("no-secret");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::BTreeMap;

    use core_protection::VaultScope;
    use kn_config::Secret;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::BindingDigest;

    const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    const ID: &str = "msg_p5jXN8AQM9LWM0D4loKWxJek";
    const TS: &str = "1614265330";
    const BODY: &[u8] = br#"{"test": 2432232314}"#;
    const SIGNATURE: &str = "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=";

    /// One ephemeral set per process: a DEK made by one test's seal opens in another's open.
    fn keys() -> &'static FieldKeys {
        static KEYS: std::sync::OnceLock<FieldKeys> = std::sync::OnceLock::new();
        KEYS.get_or_init(|| FieldKeys::ephemeral([3; 32], Vec::new()).unwrap())
    }

    fn binding(flow: &str) -> BindingDigest {
        BindingDigest::of(&BTreeMap::from([("flow".to_owned(), flow.to_owned())]))
    }

    fn slot<'a>(tenant: Uuid, credential: Uuid, kind: &'a str, flow: &str) -> Slot<'a> {
        Slot {
            scope: VaultScope::Tenant(tenant),
            credential,
            credential_type: kind,
            binding: binding(flow),
        }
    }

    fn delivery(signature: &str) -> Delivery {
        signature::parse(
            &[ID.as_bytes()],
            &[TS.as_bytes()],
            &[signature.as_bytes()],
            1_614_265_330,
            300,
        )
        .unwrap()
    }

    async fn sealed(keys: &FieldKeys, slot: &Slot<'_>, key: &str) -> Vec<u8> {
        seal::seal(keys, slot, &Secret::new(json!({ "key": key })), 4096)
            .await
            .unwrap()
            .envelope
    }

    #[tokio::test]
    async fn flows_webhook_verifies_only_with_the_flows_own_bound_secret() {
        let (tenant, credential) = (Uuid::now_v7(), Uuid::now_v7());
        let own = slot(tenant, credential, "webhook-secret", "orders");
        let keys = keys();
        let envelope = sealed(keys, &own, SECRET).await;
        assert_eq!(
            flows_webhook(keys, &own, &envelope, &delivery(SIGNATURE), BODY).await,
            Verification::Verified
        );
        // The signature of another body, or none that matches.
        assert_eq!(
            flows_webhook(keys, &own, &envelope, &delivery(SIGNATURE), b"{}").await,
            Verification::Refused(Refusal::Signature)
        );
        // The secret bound to another flow, another credential, another type, another tenant:
        // the envelope does not open for the flow's slot.
        let unavailable = Verification::Refused(Refusal::Unavailable("tag"));
        for other in [
            slot(tenant, credential, "webhook-secret", "invoices"),
            slot(tenant, Uuid::now_v7(), "webhook-secret", "orders"),
            slot(tenant, credential, "github-token", "orders"),
        ] {
            assert_eq!(
                flows_webhook(keys, &other, &envelope, &delivery(SIGNATURE), BODY).await,
                unavailable
            );
        }
        // Another tenant holds no DEK with this id.
        assert_eq!(
            flows_webhook(
                keys,
                &slot(Uuid::now_v7(), credential, "webhook-secret", "orders"),
                &envelope,
                &delivery(SIGNATURE),
                BODY
            )
            .await,
            Verification::Refused(Refusal::Unavailable("unknown-key"))
        );
        // A stored value that is not a webhook key never verifies.
        for bad in ["MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw", "whsec_AAAA", "whsec_not base64!"] {
            let envelope = sealed(keys, &own, bad).await;
            assert!(matches!(
                flows_webhook(keys, &own, &envelope, &delivery(SIGNATURE), BODY).await,
                Verification::Refused(Refusal::Unavailable(_))
            ));
        }
        let envelope = seal::seal(keys, &own, &Secret::new(json!({"token": SECRET})), 4096)
            .await
            .unwrap()
            .envelope;
        assert!(matches!(
            flows_webhook(keys, &own, &envelope, &delivery(SIGNATURE), BODY).await,
            Verification::Refused(Refusal::Unavailable(_))
        ));
    }

    #[test]
    fn webhook_keys_decode_to_24_to_64_bytes() {
        let key = |bytes: usize| Secret::new(format!("whsec_{}", STANDARD.encode(vec![5u8; bytes])));
        assert!(is_webhook_key(&Secret::new(SECRET.to_owned())));
        assert!(is_webhook_key(&key(24)));
        assert!(is_webhook_key(&key(32)));
        assert!(is_webhook_key(&key(64)));
        assert!(!is_webhook_key(&key(23)));
        assert!(!is_webhook_key(&key(65)));
        assert!(!is_webhook_key(&Secret::new(
            "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaS".to_owned()
        )));
        assert!(!is_webhook_key(&Secret::new(STANDARD.encode([5u8; 32]))));
    }

    fn api(kind: &'static str, active: bool, set: bool, base: Option<&'static str>) -> ApiCredential<'static> {
        ApiCredential {
            credential_type: kind,
            active,
            secret_set: set,
            base_url: base,
        }
    }

    const BASE: &str = "https://api.example.com/v1";

    /// Kn-dev spec p6/10 C6: only the three types, and only the item's own credential.
    #[test]
    fn api_operation_opens_only_the_apis_credential() {
        for kind in API_CREDENTIAL_TYPES {
            assert_eq!(
                flows_api_operation(Some(&api(kind, true, true, Some(BASE))), BASE),
                Ok(())
            );
        }
        for kind in ["webhook-secret", "github-token", "smtp-login", "oidc-client"] {
            assert_eq!(
                flows_api_operation(Some(&api(kind, true, true, Some(BASE))), BASE),
                Err(Refusal::Unavailable("wrong-type"))
            );
        }
        assert_eq!(flows_api_operation(None, BASE), Err(Refusal::Unavailable("missing")));
    }

    /// C6: the destination check, on the normalized base URLs.
    #[test]
    fn binding_mismatch_is_refused() {
        for other in [
            "https://api.example.com",
            "https://api.example.com/v2",
            "https://other.example.com/v1",
        ] {
            assert_eq!(
                flows_api_operation(Some(&api("bearer-token", true, true, Some(other))), BASE),
                Err(Refusal::Unavailable("binding-mismatch"))
            );
        }
        assert_eq!(
            flows_api_operation(Some(&api("bearer-token", true, true, None)), BASE),
            Err(Refusal::Unavailable("binding-mismatch"))
        );
    }

    /// C6: an inactive credential and one without a secret are unavailable.
    #[test]
    fn inactive_and_unset_are_unavailable() {
        assert_eq!(
            flows_api_operation(Some(&api("api-key", false, true, Some(BASE))), BASE),
            Err(Refusal::Unavailable("inactive"))
        );
        assert_eq!(
            flows_api_operation(Some(&api("api-key", true, false, Some(BASE))), BASE),
            Err(Refusal::Unavailable("no-secret"))
        );
    }

    /// No public function of this crate returns key material: every `pub fn` of this module
    /// answers a [`Verification`] or a `bool`, the zeroizing open is crate-private, and the
    /// answer types hold no bytes.
    #[test]
    fn the_key_never_leaves_the_vault() {
        let source = include_str!("capabilities.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        let mut public = 0;
        // A signature runs from `pub fn ` to its body's `{`, over as many lines as rustfmt
        // wraps it to.
        for start in production
            .match_indices("\npub fn ")
            .chain(production.match_indices("\npub async fn "))
            .map(|(at, _)| at + 1)
        {
            public += 1;
            let rest = &production[start..];
            let signature = rest[..rest.find('{').expect("a body")].trim_end();
            assert!(
                signature.ends_with("-> Verification")
                    || signature.ends_with("-> bool")
                    || signature.ends_with("-> Result<(), Refusal>"),
                "a public function that may return a value: {signature}"
            );
        }
        assert_eq!(public, 3);
        let seal_source = include_str!("seal.rs");
        assert!(seal_source.contains("pub(crate) async fn open_zeroizing("));
        assert!(!seal_source.contains("pub async fn open_zeroizing("));
        // The answer types are field-free enums of static reasons.
        assert!(
            production
                .contains("pub enum Verification {\n    /// The material verifies under the secret.\n    Verified,")
        );
        assert!(production.contains("Unavailable(&'static str),"));
        assert!(!production.contains("Serialize"));
        let shown = format!("{:?}", Verification::Refused(Refusal::Signature));
        assert_eq!(shown, "Refused(Signature)");
    }

    // --- spec p10/16 R24: connectors.inbound ---

    fn connector_slot(tenant: Uuid, credential: Uuid, connector: &str) -> Slot<'static> {
        Slot {
            scope: VaultScope::Tenant(tenant),
            credential,
            credential_type: WEBHOOK_SECRET_TYPE,
            binding: BindingDigest::of(&BTreeMap::from([("connector".to_owned(), connector.to_owned())])),
        }
    }

    async fn connector_envelope(slot: &Slot<'_>, secret: serde_json::Value) -> Vec<u8> {
        seal::seal(keys(), slot, &Secret::new(secret), 4096)
            .await
            .unwrap()
            .envelope
    }

    fn hmac_hex(key: &str, parts: &[&[u8]]) -> String {
        use hmac::{KeyInit, Mac};
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        for part in parts {
            mac.update(part);
        }
        mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn input<'a>(scheme: Scheme, signature: Values<'a>, timestamp: Values<'a>, body: &'a [u8]) -> Inbound<'a> {
        Inbound {
            scheme,
            encoding: Encoding::Hex,
            signed: SignedPayload::TimestampBody,
            signature,
            timestamp,
            id: &[],
            now: 1_700_000_000,
            tolerance: 300,
            body,
        }
    }

    /// R24: each scheme verifies, the wrong key is refused, and a rotated key verifies with both.
    #[tokio::test]
    async fn each_scheme_verifies_and_a_rotation_verifies_with_both() {
        let (tenant, credential) = (Uuid::now_v7(), Uuid::now_v7());
        let slot = connector_slot(tenant, credential, "screening");
        let keys = keys();
        let body = br#"{"id":"e1"}"#;
        let stamp = b"1700000000";
        let good = hmac_hex("current-key-0001", &[stamp, b".", body]);
        let old = hmac_hex("previous-key-001", &[stamp, b".", body]);
        let wrong = hmac_hex("some-other-key-1", &[stamp, b".", body]);
        let envelope = connector_envelope(
            &slot,
            json!({"key": "current-key-0001", "previousKey": "previous-key-001"}),
        )
        .await;
        for tag in [&good, &old] {
            let sig = [tag.as_bytes()];
            let ts = [&stamp[..]];
            assert_eq!(
                connectors_inbound(
                    keys,
                    &slot,
                    &envelope,
                    &input(Scheme::HmacSha256Header, &sig, &ts, body)
                )
                .await,
                Verification::Verified
            );
        }
        let sig = [wrong.as_bytes()];
        let ts = [&stamp[..]];
        assert_eq!(
            connectors_inbound(
                keys,
                &slot,
                &envelope,
                &input(Scheme::HmacSha256Header, &sig, &ts, body)
            )
            .await,
            Verification::Refused(Refusal::Signature)
        );
        // A stale timestamp under the hmac-over-timestamp scheme is refused.
        let mut stale = input(Scheme::HmacSha256Header, &sig, &ts, body);
        stale.now += 10_000;
        let sig = [good.as_bytes()];
        stale.signature = &sig;
        assert_eq!(
            connectors_inbound(keys, &slot, &envelope, &stale).await,
            Verification::Refused(Refusal::Signature)
        );
        // The body signed alone, base64.
        let mut plain = input(Scheme::HmacSha256Header, &[], &[], body);
        plain.signed = SignedPayload::Body;
        plain.encoding = Encoding::Base64;
        let tag = {
            let hex = hmac_hex("current-key-0001", &[body]);
            let raw: Vec<u8> = (0..32)
                .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
                .collect();
            STANDARD.encode(raw)
        };
        let sig = [tag.as_bytes()];
        plain.signature = &sig;
        assert_eq!(
            connectors_inbound(keys, &slot, &envelope, &plain).await,
            Verification::Verified
        );
        // The shared secret header.
        let shared = [&b"current-key-0001"[..]];
        assert_eq!(
            connectors_inbound(
                keys,
                &slot,
                &envelope,
                &input(Scheme::SharedSecretHeader, &shared, &[], body)
            )
            .await,
            Verification::Verified
        );
        let bad = [&b"current-key-0002"[..]];
        assert_eq!(
            connectors_inbound(
                keys,
                &slot,
                &envelope,
                &input(Scheme::SharedSecretHeader, &bad, &[], body)
            )
            .await,
            Verification::Refused(Refusal::Signature)
        );
        // Each header exactly once.
        let twice = [&b"current-key-0001"[..], &b"current-key-0001"[..]];
        assert_eq!(
            connectors_inbound(
                keys,
                &slot,
                &envelope,
                &input(Scheme::SharedSecretHeader, &twice, &[], body)
            )
            .await,
            Verification::Refused(Refusal::Signature)
        );
    }

    /// R24: Standard Webhooks, as p3/14 C8 with the connector's own secret.
    #[tokio::test]
    async fn standard_webhooks_verifies_with_the_connectors_secret() {
        let slot = connector_slot(Uuid::now_v7(), Uuid::now_v7(), "screening");
        let envelope = connector_envelope(&slot, json!({"key": SECRET})).await;
        let (id, ts, sig) = ([ID.as_bytes()], [TS.as_bytes()], [SIGNATURE.as_bytes()]);
        let mut message = input(Scheme::StandardWebhooks, &sig, &ts, BODY);
        message.id = &id;
        message.now = 1_614_265_330;
        assert_eq!(
            connectors_inbound(keys(), &slot, &envelope, &message).await,
            Verification::Verified
        );
        message.body = b"{}";
        assert_eq!(
            connectors_inbound(keys(), &slot, &envelope, &message).await,
            Verification::Refused(Refusal::Signature)
        );
    }

    /// R24: the secret binds to one connector (and one credential, tenant and type).
    #[tokio::test]
    async fn the_secret_binds_to_one_connector() {
        let (tenant, credential) = (Uuid::now_v7(), Uuid::now_v7());
        let own = connector_slot(tenant, credential, "screening");
        let envelope = connector_envelope(&own, json!({"key": "current-key-0001"})).await;
        let shared = [&b"current-key-0001"[..]];
        let message = input(Scheme::SharedSecretHeader, &shared, &[], b"{}");
        assert_eq!(
            connectors_inbound(keys(), &own, &envelope, &message).await,
            Verification::Verified
        );
        let unavailable = Verification::Refused(Refusal::Unavailable("tag"));
        for other in [
            connector_slot(tenant, credential, "payments"),
            connector_slot(tenant, Uuid::now_v7(), "screening"),
        ] {
            assert_eq!(
                connectors_inbound(keys(), &other, &envelope, &message).await,
                unavailable
            );
        }
        // Another tenant holds no DEK with this id.
        assert_eq!(
            connectors_inbound(
                keys(),
                &connector_slot(Uuid::now_v7(), credential, "screening"),
                &envelope,
                &message
            )
            .await,
            Verification::Refused(Refusal::Unavailable("unknown-key"))
        );
    }

    /// R24, R38: no capability answers the key; the self-test answers headers only, and the
    /// route accepts what it signed.
    #[tokio::test]
    async fn connectors_inbound_never_returns_the_key() {
        let source = include_str!("capabilities/connectors.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        for start in production
            .match_indices("\npub fn ")
            .chain(production.match_indices("\npub async fn "))
            .map(|(at, _)| at + 1)
        {
            let rest = &production[start..];
            let signature = rest[..rest.find('{').expect("a body")].trim_end();
            assert!(
                signature.ends_with("-> Verification") || signature.ends_with("-> Result<SelfTestHeaders, Refusal>"),
                "a public function that may return a value: {signature}"
            );
        }
        let slot = connector_slot(Uuid::now_v7(), Uuid::now_v7(), "screening");
        let envelope = connector_envelope(&slot, json!({"key": "current-key-0001"})).await;
        let names = HeaderNames {
            signature: "x-signature",
            timestamp: Some("x-timestamp"),
        };
        let signed = connectors_inbound_selftest(
            keys(),
            &slot,
            &envelope,
            Format {
                scheme: Scheme::HmacSha256Header,
                encoding: Encoding::Hex,
                signed: SignedPayload::TimestampBody,
            },
            names,
            1_700_000_000,
            b"{}",
        )
        .await
        .unwrap();
        assert!(signed.headers.iter().all(|(_, v)| !v.contains("current-key-0001")));
        let sig = [signed.headers[0].1.as_bytes()];
        let ts = [signed.headers[1].1.as_bytes()];
        assert_eq!(
            connectors_inbound(
                keys(),
                &slot,
                &envelope,
                &input(Scheme::HmacSha256Header, &sig, &ts, b"{}")
            )
            .await,
            Verification::Verified
        );
    }

    /// R24: the comparison is `subtle`'s, in full, for both keys.
    #[tokio::test]
    async fn compares_in_constant_time() {
        let source = include_str!("capabilities/connectors.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        assert!(production.contains("ct_eq"));
        assert!(production.contains("current | previous"));
        assert!(!production.contains("current || previous"));
        assert!(!production.contains(" == sent"));
    }

    #[test]
    fn flows_llm_opens_only_the_models_credential() {
        let api = |kind, base| ApiCredential {
            credential_type: kind,
            active: true,
            secret_set: true,
            base_url: base,
        };
        const BASE: &str = "https://models.example.com";
        assert_eq!(flows_llm(Some(&api("bearer-token", Some(BASE))), BASE), Ok(()));
        assert_eq!(flows_llm(Some(&api("api-key", Some(BASE))), BASE), Ok(()));
        assert_eq!(
            flows_llm(Some(&api("basic-auth", Some(BASE))), BASE),
            Err(Refusal::Unavailable("wrong-type"))
        );
        assert_eq!(flows_llm(None, BASE), Err(Refusal::Unavailable("missing")));
        assert_eq!(
            flows_llm(Some(&api("bearer-token", Some("https://other.example.com"))), BASE),
            Err(Refusal::Unavailable("binding-mismatch"))
        );
    }
}
