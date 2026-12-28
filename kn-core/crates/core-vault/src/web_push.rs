//! Validated tenant Web Push VAPID bindings (kn-dev p6/14 R1, R7).
pub mod provider;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::elliptic_curve::sec1::ToSec1Point;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};
use zeroize::Zeroizing;

/// Tenant-only credential type.
pub const TYPE: &str = "web-push-vapid";

/// The public metadata bound to one application and key version.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Properties {
    /// Active connected app's immutable client id.
    pub app_id: String,
    /// Canonical approved HTTPS app origin.
    pub origin: String,
    /// Immutable key version selected when the subscription was enrolled.
    pub key_version: String,
    /// Unpadded base64url P-256 point in uncompressed SEC1 form.
    pub public_key: String,
    /// RFC 8292 contact URI.
    pub contact: String,
    /// Whether the key accepts new enrollment or only existing devices.
    pub state: KeyState,
}

/// A credential may be active yet retired from new enrollment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyState {
    /// Current key, new enrollment and existing delivery.
    Current,
    /// Existing delivery only.
    Retiring,
}

/// A connected app's client-id grammar, not the caller-supplied app name.
pub fn app_id(value: &str) -> bool {
    value.strip_prefix("kca_").is_some_and(|suffix| {
        suffix.len() == 26
            && suffix.bytes().all(|b| {
                b.is_ascii_digit()
                    || (b'a'..=b'h').contains(&b)
                    || matches!(b, b'j' | b'k' | b'm' | b'n' | b'p'..=b't' | b'v'..=b'z')
            })
    })
}

/// Key versions are bounded opaque, non-secret identifiers.
pub fn version(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// A canonical HTTPS origin with a DNS host and default port (no URL path or credentials).
pub fn origin(value: &str) -> bool {
    if value.len() > 255 {
        return false;
    }
    Url::parse(value).ok().is_some_and(|url| {
        url.scheme() == "https"
            && matches!(url.host(), Some(Host::Domain(_)))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.origin().ascii_serialization() == value
    })
}

/// A validated redirect belongs to the registered web app's exact origin.
pub fn redirect_matches(redirect: &str, wanted: &str) -> bool {
    origin(wanted)
        && Url::parse(redirect).ok().is_some_and(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && url.origin().ascii_serialization() == wanted
        })
}

/// An uncompressed P-256 point. Reject non-canonical base64url and off-curve points.
pub fn public_key(value: &str) -> Option<p256::PublicKey> {
    if value.len() != 87 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
    if bytes.len() != 65 || bytes[0] != 4 || URL_SAFE_NO_PAD.encode(&bytes) != value {
        return None;
    }
    p256::PublicKey::from_sec1_bytes(&bytes).ok()
}

fn contact(value: &str) -> bool {
    if value.len() > 255 || value.chars().any(char::is_control) {
        return false;
    }
    Url::parse(value).ok().is_some_and(|url| match url.scheme() {
        "mailto" => {
            url.path()
                .split_once('@')
                .is_some_and(|(left, right)| !left.is_empty() && !right.is_empty())
                && url.query().is_none()
                && url.fragment().is_none()
        }
        "https" => {
            matches!(url.host(), Some(Host::Domain(_)))
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        }
        _ => false,
    })
}

impl Properties {
    /// Refuse malformed bindings before opening any credential.
    pub fn parse(value: &Value) -> Option<Self> {
        let props: Self = serde_json::from_value(value.clone()).ok()?;
        (app_id(&props.app_id)
            && origin(&props.origin)
            && version(&props.key_version)
            && public_key(&props.public_key).is_some()
            && contact(&props.contact))
        .then_some(props)
    }

    /// The supplied private scalar must be on P-256 and match the exact public key. The scalar
    /// buffer is zeroized; neither a secret nor a key value appears in errors.
    pub fn matches_key(&self, secret: &Value) -> bool {
        let Some(value) = secret
            .as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.get("privateKey"))
            .and_then(Value::as_str)
        else {
            return false;
        };
        if value.len() != 43 {
            return false;
        }
        let Ok(bytes) = URL_SAFE_NO_PAD.decode(value).map(Zeroizing::new) else {
            return false;
        };
        if bytes.len() != 32 || URL_SAFE_NO_PAD.encode(&*bytes) != value {
            return false;
        }
        let Ok(private) = p256::SecretKey::from_slice(&bytes) else {
            return false;
        };
        URL_SAFE_NO_PAD.encode(private.public_key().to_sec1_point(false).as_bytes()) == self.public_key
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    fn valid() -> (Value, Value) {
        let bytes = [3; 32];
        let key = p256::SecretKey::from_slice(&bytes).unwrap();
        (
            json!({"appId":"kca_00000000000000000000000001","origin":"https://app.example.test","keyVersion":"2026-12-v1","publicKey":URL_SAFE_NO_PAD.encode(key.public_key().to_sec1_point(false).as_bytes()),"contact":"mailto:push@example.test","state":"current"}),
            json!({"privateKey":URL_SAFE_NO_PAD.encode(bytes)}),
        )
    }
    #[test]
    fn binding_is_exact_and_pair_matches() {
        let (properties, secret) = valid();
        let parsed = Properties::parse(&properties).unwrap();
        assert!(parsed.matches_key(&secret));
        assert!(!parsed.matches_key(&json!({"privateKey":URL_SAFE_NO_PAD.encode([4;32])})));
        assert!(!parsed.matches_key(&json!({"privateKey":URL_SAFE_NO_PAD.encode([0;32])})));
        for (field, value) in [
            ("origin", json!("https://app.example.test/")),
            ("origin", json!("https://app.example.test:8443")),
            ("publicKey", json!(URL_SAFE_NO_PAD.encode([4; 65]))),
            ("contact", json!("javascript:alert(1)")),
            ("appId", json!("other")),
            ("keyVersion", json!("")),
        ] {
            let mut invalid = properties.clone();
            invalid[field] = value;
            assert!(Properties::parse(&invalid).is_none(), "{field}");
        }
    }
    #[test]
    fn subscription_requires_exact_provider_and_canonical_curve_and_auth() {
        let (props, _) = valid();
        let point = props["publicKey"].as_str().unwrap();
        let auth = URL_SAFE_NO_PAD.encode([5; 16]);
        let allowed = vec!["https://push.example.test".into()];
        let endpoint = "https://push.example.test/subscription/private-token";
        assert!(Subscription::valid_format(endpoint, point, &auth));
        // Structural parsing never proves authorization: an unapproved but well-shaped origin
        // still cannot produce a Subscription usable by the registry or transport.
        assert!(Subscription::valid_format(
            "https://unapproved.example.test/t",
            point,
            &auth
        ));
        assert!(
            Subscription::checked(
                "https://unapproved.example.test/t".into(),
                point.into(),
                auth.clone(),
                &allowed
            )
            .is_none()
        );
        let valid = Subscription::checked(endpoint.into(), point.into(), auth.clone(), &allowed).unwrap();
        assert_eq!(valid.endpoint().expose(), endpoint);
        let normalized = Subscription::checked(
            "https://PUSH.EXAMPLE.TEST:443/subscription/private-token".into(),
            point.into(),
            auth.clone(),
            &allowed,
        )
        .unwrap();
        assert_eq!(normalized.endpoint().expose(), endpoint);
        for bad in [
            "http://push.example.test/t",
            "https://push.example.test.evil.test/t",
            "https://push.example.test:444/t",
            "https://push.example.test/t#frag",
            "https://@push.example.test/t",
            "https://127.0.0.1/t",
            "https://169.254.169.254/t",
            "https://2130706433/t",
        ] {
            assert!(Subscription::checked(bad.into(), point.into(), auth.clone(), &allowed).is_none());
        }
        assert!(Subscription::checked(endpoint.into(), point.into(), auth.clone(), &[]).is_none());
        assert!(
            Subscription::checked(endpoint.into(), URL_SAFE_NO_PAD.encode([4; 65]), auth.clone(), &allowed).is_none()
        );
        assert!(
            Subscription::checked(endpoint.into(), point.into(), URL_SAFE_NO_PAD.encode([5; 15]), &allowed).is_none()
        );
    }
    #[tokio::test]
    async fn enrolled_ciphertext_is_revision_tenant_member_app_and_key_bound() {
        use core_protection::{DekId, FieldKeys, Owner, PURPOSE_VAULT};
        use uuid::Uuid;
        let (props, _) = valid();
        let mut key = Properties::parse(&props).unwrap();
        let origins = vec!["https://push.example.test".into()];
        let subscription = Subscription::checked(
            "https://push.example.test/secret".into(),
            key.public_key.clone(),
            URL_SAFE_NO_PAD.encode([7; 16]),
            &origins,
        )
        .unwrap();
        let tenant = Uuid::from_u128(1);
        let member = Uuid::from_u128(2);
        let device = Uuid::from_u128(3);
        let revision = Uuid::from_u128(4);
        let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
        keys.install_dek(Owner::Tenant(tenant), PURPOSE_VAULT, DekId(Uuid::from_u128(5)), [3; 32]);
        keys.install_dek(
            Owner::Tenant(Uuid::from_u128(99)),
            PURPOSE_VAULT,
            DekId(Uuid::from_u128(6)),
            [4; 32],
        );
        let enrollment = Enrollment::new(tenant, member, device, revision, &key, &subscription).unwrap();
        let sealed = enrollment.seal(&keys, &subscription).await.unwrap();
        assert!(!String::from_utf8_lossy(&sealed.envelope).contains("push.example.test"));
        assert_eq!(
            enrollment
                .open(&keys, &sealed.envelope, &key, &origins)
                .await
                .unwrap()
                .endpoint()
                .expose(),
            subscription.endpoint().expose()
        );
        for mut changed in [enrollment.clone(), enrollment.clone(), enrollment.clone()]
            .into_iter()
            .enumerate()
            .map(|(i, mut e)| {
                match i {
                    0 => e.member = Uuid::from_u128(90),
                    1 => e.revision = Uuid::from_u128(91),
                    _ => e.tenant = Uuid::from_u128(99),
                };
                e
            })
        {
            assert!(changed.open(&keys, &sealed.envelope, &key, &origins).await.is_err());
            changed.app_id = "kca_00000000000000000000000002".into();
            assert!(changed.open(&keys, &sealed.envelope, &key, &origins).await.is_err());
        }
        key.state = KeyState::Retiring;
        assert!(enrollment.open(&keys, &sealed.envelope, &key, &origins).await.is_ok());
        assert!(Enrollment::new(tenant, member, device, revision, &key, &subscription).is_err());
        assert!(enrollment.open(&keys, &sealed.envelope, &key, &[]).await.is_err());
        key.key_version = "replacement".into();
        assert!(matches!(
            enrollment.open(&keys, &sealed.envelope, &key, &origins).await,
            Err(EnrollmentError::ReEnrollmentRequired)
        ));
    }
    #[test]
    fn only_registered_https_origin_matches() {
        let wanted = "https://app.example.test";
        assert!(redirect_matches("https://app.example.test/auth/callback", wanted));
        for bad in [
            "http://app.example.test/callback",
            "https://app.example.test.evil.test/callback",
            "https://app.example.test:444/callback",
            "https://user@app.example.test/callback",
            "https://app.example.test/callback#fragment",
        ] {
            assert!(!redirect_matches(bad, wanted));
        }
    }
}

/// A browser subscription that has passed structural and provider-origin checks. Its endpoint,
/// P-256 DH point and auth secret are sensitive. This type has deliberately no Debug or Serialize.
pub struct Subscription {
    endpoint: kn_config::Secret<String>,
    p256dh: kn_config::Secret<String>,
    auth: kn_config::Secret<String>,
}

impl Subscription {
    /// Validate a subscription against the platform's explicitly approved HTTPS origins. A
    /// delivery client must also resolve and pin allowed DNS addresses through kn-egress; origin
    /// validation alone grants no network permission.
    pub fn checked(endpoint: String, p256dh: String, auth: String, approved_origins: &[String]) -> Option<Self> {
        let endpoint = kn_config::Secret::new(endpoint);
        let p256dh = kn_config::Secret::new(p256dh);
        let auth = kn_config::Secret::new(auth);
        let url = Self::validated_url(endpoint.expose(), p256dh.expose(), auth.expose())?;
        if !approved_origins
            .iter()
            .any(|approved| origin(approved) && *approved == url.origin().ascii_serialization())
        {
            return None;
        }
        Some(Self {
            endpoint: kn_config::Secret::new(url.to_string()),
            p256dh,
            auth,
        })
    }
    /// Checks only the closed subscription format for API validation. This grants no provider
    /// approval or egress authorization and does not construct a usable subscription.
    pub fn valid_format(endpoint: &str, p256dh: &str, auth: &str) -> bool {
        Self::validated_url(endpoint, p256dh, auth).is_some()
    }

    fn validated_url(endpoint: &str, p256dh: &str, auth: &str) -> Option<Url> {
        if endpoint.len() > 2048 || endpoint.chars().any(char::is_control) || endpoint.contains('\\') {
            return None;
        }
        let (_, remainder) = endpoint.split_once("://")?;
        let authority = remainder.split(['/', '?', '#']).next()?;
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let url = Url::parse(endpoint).ok()?;
        if url.scheme() != "https"
            || !matches!(url.host(), Some(Host::Domain(_)))
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        public_key(p256dh)?;
        if auth.len() != 22 {
            return None;
        }
        let bytes = URL_SAFE_NO_PAD.decode(auth).ok().map(Zeroizing::new)?;
        if bytes.len() != 16 || URL_SAFE_NO_PAD.encode(&*bytes) != auth {
            return None;
        }
        Some(url)
    }

    /// The endpoint; only a validated, pinned egress transport may consume it.
    pub fn endpoint(&self) -> &kn_config::Secret<String> {
        &self.endpoint
    }
    /// Subscription P-256 DH public point, unpadded base64url.
    pub fn p256dh(&self) -> &kn_config::Secret<String> {
        &self.p256dh
    }
    /// Per-subscription authentication secret, unpadded base64url.
    pub fn auth(&self) -> &kn_config::Secret<String> {
        &self.auth
    }
}

/// The immutable identity of one enrollment revision. A DB-backed registry must take these
/// values from its tenant transaction, authenticated member, app, current validated key and row.
/// Re-enrollment issues a new revision and seals fresh browser material; never move ciphertext.
#[derive(Clone, PartialEq, Eq)]
pub struct Enrollment {
    tenant: uuid::Uuid,
    member: uuid::Uuid,
    device: uuid::Uuid,
    revision: uuid::Uuid,
    app_id: String,
    key_version: String,
    origin: String,
    public_key: String,
    endpoint_digest: String,
}

/// Non-secret, immutable row metadata needed to reconstruct the enrollment's vault slot.
/// Each field comes from a tenant-scoped persisted device, never an enrollment request.
pub struct StoredBinding {
    /// The transaction's tenant.
    pub tenant: uuid::Uuid,
    /// The enrolled member.
    pub member: uuid::Uuid,
    /// The device id.
    pub device: uuid::Uuid,
    /// The registration revision.
    pub revision: uuid::Uuid,
    /// The enrolled connected app.
    pub app_id: String,
    /// The VAPID key version.
    pub key_version: String,
    /// The registered application origin.
    pub origin: String,
    /// The enrolled VAPID public point.
    pub public_key: String,
    /// Tenant/app scoped canonical endpoint digest.
    pub endpoint_digest: String,
}

/// A registration failure contains no URL, point or secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EnrollmentError {
    /// The registration did not use the currently approved key or exact binding.
    #[error("the subscription requires re-enrollment")]
    ReEnrollmentRequired,
    /// The protected subscription could not be sealed.
    #[error("subscription protection unavailable")]
    Seal,
    /// The protected subscription did not open or no longer passes validation.
    #[error("subscription unavailable")]
    Open,
}

impl Enrollment {
    /// New device revision using the authenticated transaction's origin and active current key.
    pub fn new(
        tenant: uuid::Uuid,
        member: uuid::Uuid,
        device: uuid::Uuid,
        revision: uuid::Uuid,
        key: &Properties,
        subscription: &Subscription,
    ) -> Result<Self, EnrollmentError> {
        if key.state != KeyState::Current
            || Properties::parse(&serde_json::json!(key)).is_none()
            || [tenant, member, device, revision].iter().any(uuid::Uuid::is_nil)
        {
            return Err(EnrollmentError::ReEnrollmentRequired);
        }
        let endpoint_digest = Self::digest(tenant, &key.app_id, subscription);
        Ok(Self {
            tenant,
            member,
            device,
            revision,
            app_id: key.app_id.clone(),
            key_version: key.key_version.clone(),
            origin: key.origin.clone(),
            public_key: key.public_key.clone(),
            endpoint_digest,
        })
    }
    /// Restore exactly the slot bound to a persisted device revision.
    pub fn restore(binding: StoredBinding) -> Result<Self, EnrollmentError> {
        if [binding.tenant, binding.member, binding.device, binding.revision]
            .iter()
            .any(uuid::Uuid::is_nil)
            || !app_id(&binding.app_id)
            || !version(&binding.key_version)
            || !origin(&binding.origin)
            || public_key(&binding.public_key).is_none()
            || !URL_SAFE_NO_PAD
                .decode(&binding.endpoint_digest)
                .ok()
                .is_some_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(&bytes) == binding.endpoint_digest)
        {
            return Err(EnrollmentError::Open);
        }
        Ok(Self {
            tenant: binding.tenant,
            member: binding.member,
            device: binding.device,
            revision: binding.revision,
            app_id: binding.app_id,
            key_version: binding.key_version,
            origin: binding.origin,
            public_key: binding.public_key,
            endpoint_digest: binding.endpoint_digest,
        })
    }
    /// The tenant/app-qualified natural endpoint key before a device id is allocated.
    pub fn digest(tenant: uuid::Uuid, app_id: &str, subscription: &Subscription) -> String {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(b"KN-WEB-PUSH-ENDPOINT\0");
        digest.update(tenant.as_bytes());
        digest.update(app_id.as_bytes());
        digest.update(b"\0");
        digest.update(subscription.endpoint.expose().as_bytes());
        URL_SAFE_NO_PAD.encode(digest.finalize())
    }
    /// A tenant/app-qualified digest for the registry's natural endpoint key, never a raw URL.
    pub fn endpoint_digest(&self) -> &str {
        &self.endpoint_digest
    }
    fn slot(&self) -> crate::Slot<'_> {
        let binding = std::collections::BTreeMap::from([
            ("member".into(), self.member.to_string()),
            ("revision".into(), self.revision.to_string()),
            ("appId".into(), self.app_id.clone()),
            ("keyVersion".into(), self.key_version.clone()),
            ("origin".into(), self.origin.clone()),
            ("publicKey".into(), self.public_key.clone()),
            ("endpointDigest".into(), self.endpoint_digest.clone()),
        ]);
        crate::Slot {
            scope: core_protection::VaultScope::Tenant(self.tenant),
            credential: self.device,
            credential_type: "notify.web-push-device.v1",
            binding: crate::BindingDigest::of(&binding),
        }
    }
    /// Seal only the three sensitive browser values using the existing tenant vault AEAD and a
    /// separate, revision-bound slot. The caller must persist and rotate this envelope together
    /// with its exact binding before public enrollment is enabled.
    pub async fn seal(
        &self,
        keys: &core_protection::FieldKeys,
        subscription: &Subscription,
    ) -> Result<crate::Sealed, EnrollmentError> {
        if Self::digest(self.tenant, &self.app_id, subscription) != self.endpoint_digest {
            return Err(EnrollmentError::ReEnrollmentRequired);
        }
        let plaintext = kn_config::Secret::new(
            serde_json::json!({"endpoint":subscription.endpoint.expose(),"p256dh":subscription.p256dh.expose(),"auth":subscription.auth.expose()}),
        );
        crate::seal(keys, &self.slot(), &plaintext, 4096)
            .await
            .map_err(|_| EnrollmentError::Seal)
    }
    /// Seal a new enrollment with its already-prepared active vault DEK. The enrollment
    /// authority uses this under database fences so no provider call occurs inside the transaction.
    pub fn seal_cached(
        &self,
        keys: &core_protection::FieldKeys,
        subscription: &Subscription,
    ) -> Result<crate::Sealed, EnrollmentError> {
        if Self::digest(self.tenant, &self.app_id, subscription) != self.endpoint_digest {
            return Err(EnrollmentError::ReEnrollmentRequired);
        }
        let plaintext = kn_config::Secret::new(
            serde_json::json!({"endpoint":subscription.endpoint.expose(),"p256dh":subscription.p256dh.expose(),"auth":subscription.auth.expose()}),
        );
        crate::seal_cached(keys, &self.slot(), &plaintext, 4096).map_err(|_| EnrollmentError::Seal)
    }
    /// Open under the exact persisted slot, then reseal under the current vault DEK. Rotation
    /// preserves the exact plaintext and binding even when a VAPID key has been retired or the
    /// provider origin is no longer allowed. It cannot authorize delivery.
    pub async fn rewrap(
        &self,
        keys: &core_protection::FieldKeys,
        envelope: &[u8],
    ) -> Result<crate::Sealed, EnrollmentError> {
        let secret = crate::open(keys, &self.slot(), envelope)
            .await
            .map_err(|_| EnrollmentError::Open)?;
        crate::seal(keys, &self.slot(), &secret, 4096)
            .await
            .map_err(|_| EnrollmentError::Seal)
    }
    /// Open for delivery under the exact stored tenant/member/device/revision and VAPID key. An
    /// exact retiring key remains usable; a different public key, even with a repeated version,
    /// requires fresh browser consent. Re-check the current provider origin allowlist after open.
    pub async fn open(
        &self,
        keys: &core_protection::FieldKeys,
        envelope: &[u8],
        key: &Properties,
        approved_origins: &[String],
    ) -> Result<Subscription, EnrollmentError> {
        if self.app_id != key.app_id
            || self.key_version != key.key_version
            || self.origin != key.origin
            || self.public_key != key.public_key
            || Properties::parse(&serde_json::json!(key)).is_none()
        {
            return Err(EnrollmentError::ReEnrollmentRequired);
        }
        let plaintext = crate::open(keys, &self.slot(), envelope)
            .await
            .map_err(|_| EnrollmentError::Open)?;
        let object = plaintext
            .expose()
            .as_object()
            .filter(|o| o.len() == 3)
            .ok_or(EnrollmentError::Open)?;
        let text = |name: &str| {
            object
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or(EnrollmentError::Open)
        };
        let subscription = Subscription::checked(text("endpoint")?, text("p256dh")?, text("auth")?, approved_origins)
            .ok_or(EnrollmentError::Open)?;
        if Self::digest(self.tenant, &self.app_id, &subscription) != self.endpoint_digest {
            return Err(EnrollmentError::Open);
        }
        Ok(subscription)
    }
}
