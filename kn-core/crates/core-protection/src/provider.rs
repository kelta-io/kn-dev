//! The provider port (spec p10/18 R11, R12): the adapter core uses to reach a KEK. `local` is the
//! ring; `kms` (in kn-core) speaks the documented HTTP adapter protocol.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use kn_config::Secret;

use crate::dek::WrapContext;
use crate::keys::{KeyId, Ring, hkdf_into};

/// Why a provider call failed (R11). No variant holds key bytes or the wrapped value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    /// A timeout, a connection error, a 5xx, or an open breaker.
    #[error("the key provider is unavailable")]
    Unavailable,
    /// The KMS refuses this KEK for this caller: access revoked or key disabled.
    #[error("the key provider denies the key")]
    Denied,
    /// The KEK does not exist.
    #[error("the key provider has no such key")]
    NotFound,
    /// The context or the bytes do not verify.
    #[error("the wrapped key does not verify")]
    Invalid,
}

/// A new DEK: the plaintext once, and its wrapped form (R1). It has no `Serialize`:
/// ```compile_fail
/// fn serialize(generated: &core_protection::provider::Generated) {
///     let _ = serde_json::to_value(generated);
/// }
/// ```
pub struct Generated {
    /// The 32 random bytes.
    pub plaintext: Secret<[u8; 32]>,
    /// The wrapped form core stores.
    pub wrapped: Vec<u8>,
}

/// What `check` says about a KEK.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KekCheck {
    /// Whether core may use the KEK.
    pub usable: bool,
    /// A short reason when it may not.
    pub reason: String,
}

/// The four operations (R11), each with a deadline.
#[async_trait]
pub trait KeyProvider: Send + Sync {
    /// `local` or `kms`: the value a row's `provider` column holds.
    fn name(&self) -> &'static str;

    /// A new random DEK, wrapped under `kek_ref` and bound to `context`.
    async fn generate(
        &self,
        kek_ref: &str,
        context: &WrapContext,
        deadline: Duration,
    ) -> Result<Generated, ProviderError>;

    /// The DEK `wrapped` holds.
    async fn unwrap(
        &self,
        kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
        deadline: Duration,
    ) -> Result<Secret<[u8; 32]>, ProviderError>;

    /// `wrapped` moved from `old_kek_ref` to `new_kek_ref`.
    async fn rewrap(
        &self,
        old_kek_ref: &str,
        new_kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
        deadline: Duration,
    ) -> Result<Vec<u8>, ProviderError>;

    /// Whether core may use `kek_ref`.
    async fn check(&self, kek_ref: &str, deadline: Duration) -> Result<KekCheck, ProviderError>;
}

const KEK_SALT: &[u8] = b"kn-core/kek/v1";
const LOCAL_VERSION: u8 = 1;
const LOCAL_HEADER: usize = 1 + 8 + NONCE_LEN;

/// The `local` provider: the ring's masters are the KEKs (R12). The KEK of `kek_ref` is
/// `HKDF-SHA256(master, salt "kn-core/kek/v1", info kek_ref)`, so one master gives many refs.
#[derive(Clone)]
pub struct LocalProvider {
    ring: Arc<Ring>,
}

impl LocalProvider {
    /// A provider over `ring`.
    pub fn new(ring: Arc<Ring>) -> Self {
        Self { ring }
    }

    fn kek(&self, kid: KeyId, kek_ref: &str) -> Option<LessSafeKey> {
        let master = self.ring.master(kid)?;
        let mut key = [0_u8; 32];
        hkdf_into(master, KEK_SALT, &[kek_ref.as_bytes()], &mut key).then_some(())?;
        UnboundKey::new(&AES_256_GCM, &key).ok().map(LessSafeKey::new)
    }

    /// `dek` wrapped under the current master's KEK of `kek_ref`: `1 ‖ kid ‖ nonce ‖ ct ‖ tag`.
    pub fn wrap(&self, kek_ref: &str, context: &WrapContext, dek: &[u8; 32]) -> Result<Vec<u8>, ProviderError> {
        let kid = self.ring.current();
        let kek = self.kek(kid, kek_ref).ok_or(ProviderError::Invalid)?;
        let mut nonce = [0_u8; NONCE_LEN];
        rand::fill(&mut nonce).map_err(|_| ProviderError::Unavailable)?;
        let mut sealed = dek.to_vec();
        kek.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(context.aad()),
            &mut sealed,
        )
        .map_err(|_| ProviderError::Invalid)?;
        let mut out = Vec::with_capacity(LOCAL_HEADER + sealed.len());
        out.push(LOCAL_VERSION);
        out.extend_from_slice(&kid.0);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// The DEK `wrapped` holds, opened with the master its header names (picked by id, never by
    /// trial). A master outside the ring is [`ProviderError::NotFound`].
    pub fn unwrap_now(
        &self,
        kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
    ) -> Result<Secret<[u8; 32]>, ProviderError> {
        if wrapped.len() != LOCAL_HEADER + 32 + 16 || wrapped[0] != LOCAL_VERSION {
            return Err(ProviderError::Invalid);
        }
        let kid = KeyId(wrapped[1..9].try_into().map_err(|_| ProviderError::Invalid)?);
        if !self.ring.knows(kid) {
            return Err(ProviderError::NotFound);
        }
        let kek = self.kek(kid, kek_ref).ok_or(ProviderError::Invalid)?;
        let nonce = Nonce::try_assume_unique_for_key(&wrapped[9..LOCAL_HEADER]).map_err(|_| ProviderError::Invalid)?;
        let mut buffer = wrapped[LOCAL_HEADER..].to_vec();
        let plain = kek
            .open_in_place(nonce, Aad::from(context.aad()), &mut buffer)
            .map_err(|_| ProviderError::Invalid)?;
        let key: [u8; 32] = plain.try_into().map_err(|_| ProviderError::Invalid)?;
        Ok(Secret::new(key))
    }

    /// A new DEK, wrapped (synchronous: the local provider holds the masters in memory).
    pub fn generate_now(&self, kek_ref: &str, context: &WrapContext) -> Result<Generated, ProviderError> {
        let mut key = [0_u8; 32];
        rand::fill(&mut key).map_err(|_| ProviderError::Unavailable)?;
        let wrapped = self.wrap(kek_ref, context, &key)?;
        Ok(Generated {
            plaintext: Secret::new(key),
            wrapped,
        })
    }

    /// The master new wraps use.
    pub fn current_master(&self) -> KeyId {
        self.ring.current()
    }

    /// The id of the master that wrapped `wrapped`, for status output.
    pub fn master_of(wrapped: &[u8]) -> Option<KeyId> {
        (wrapped.len() >= 9 && wrapped[0] == LOCAL_VERSION)
            .then(|| wrapped[1..9].try_into().ok().map(KeyId))
            .flatten()
    }
}

#[async_trait]
impl KeyProvider for LocalProvider {
    fn name(&self) -> &'static str {
        "local"
    }

    async fn generate(&self, kek_ref: &str, context: &WrapContext, _: Duration) -> Result<Generated, ProviderError> {
        self.generate_now(kek_ref, context)
    }

    async fn unwrap(
        &self,
        kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
        _: Duration,
    ) -> Result<Secret<[u8; 32]>, ProviderError> {
        self.unwrap_now(kek_ref, wrapped, context)
    }

    async fn rewrap(
        &self,
        old_kek_ref: &str,
        new_kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
        _: Duration,
    ) -> Result<Vec<u8>, ProviderError> {
        let key = self.unwrap_now(old_kek_ref, wrapped, context)?;
        self.wrap(new_kek_ref, context, key.expose())
    }

    async fn check(&self, _: &str, _: Duration) -> Result<KekCheck, ProviderError> {
        Ok(KekCheck {
            usable: true,
            reason: String::new(),
        })
    }
}

#[cfg(test)]
mod tests;
