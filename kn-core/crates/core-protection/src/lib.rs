//! Field protection (spec p2/21): what a protected value becomes at rest, and back.
//!
//! - [`keys`]: the ring ([`Ring`]): `KELTA_ENCRYPTION_KEY` and its previous keys are the `local`
//!   provider's masters (spec p10/18 R12). A master wraps keys; it never seals a value.
//! - [`dek`]: the key hierarchy's vocabulary: DEK id, owner, purpose, state, wrap context.
//! - [`provider`]: the provider port and the `local` adapter (R11, R12).
//! - [`cache`]: the per-pod cache of unwrapped DEKs (R15, R18).
//! - [`directory`]: the port over the DEK rows, and an in-memory directory for tests.
//! - [`field_keys`]: [`FieldKeys`], what every seal and open site holds: synchronous seal and open
//!   over the cache, async `ensure_*` that fill it outside any row lock (R16).
//! - [`envelope`]: the version-2 `KF` envelope and the AAD that binds a value to its slot
//!   ([`Slot`]).
//! - [`codec`]: a value as plaintext bytes, by storage type.
//! - [`documents`]: the seal of form documents (kn-dev spec p6/17 R31).
//! - [`vault`]: the vault's AEAD (spec p3/05 C5); `core_vault::seal` builds its envelope and AAD.
//!
//! Plaintext crosses this crate's boundary only as [`Plain`], which has no `Serialize`:
//! ```compile_fail
//! fn serialize_plaintext(value: &core_protection::Plain) {
//!     let _ = serde_json::to_value(value);
//! }
//! ```
//! Erasing memory is best effort: [`kn_config::Secret`] does not zeroize.

pub mod cache;
pub mod codec;
pub mod dek;
pub mod directory;
pub mod documents;
pub mod envelope;
pub mod field_keys;
pub mod keys;
pub mod provider;
pub mod vault;

pub use codec::StorageTag;
pub use dek::{
    DekId, DekRecord, DekState, Owner, PURPOSE_DOCUMENTS, PURPOSE_FIELD, PURPOSE_VAULT, PURPOSES, WrapContext,
};
pub use directory::{DekDirectory, KeyError, MemoryDirectory};
pub use documents::{DocumentSlot, claimed_document_dek};
pub use envelope::{RewrapFailure, Slot, claimed_dek};
pub use field_keys::FieldKeys;
pub use keys::{KeyId, KeyRingError, Ring, parse_key, parse_previous};
pub use provider::{KekCheck, KeyProvider, LocalProvider, ProviderError};
pub use vault::{VaultScope, VaultSealed};

/// A protected value in the clear: a [`serde_json::Value`] that cannot be serialized or printed.
pub type Plain = kn_config::Secret<serde_json::Value>;

/// Why a value did not open (spec p2/21 R3). It names a reason and holds no bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OpenFailure {
    /// Not an envelope of this version, or a payload its codec refuses.
    #[error("malformed")]
    Malformed,
    /// A DEK id with no row.
    #[error("unknown-key")]
    UnknownKey,
    /// The tag does not verify: an altered byte, the wrong slot or the wrong key.
    #[error("tag")]
    Tag,
    /// The key provider did not answer and no key is held (spec p10/18 R9, R18).
    #[error("key-unavailable")]
    KeyUnavailable,
    /// The owner's key is revoked, or the provider denies it (R27, R29).
    #[error("key-revoked")]
    KeyRevoked,
    /// The key was destroyed (R30).
    #[error("key-destroyed")]
    KeyDestroyed,
}

impl OpenFailure {
    /// The `reason` of `kn_field_open_failures_total` and of the operator commands.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::UnknownKey => "unknown-key",
            Self::Tag => "tag",
            Self::KeyUnavailable => "key-unavailable",
            Self::KeyRevoked => "key-revoked",
            Self::KeyDestroyed => "key-destroyed",
        }
    }
}

/// Why a value was not sealed. A failed seal commits nothing (R3). It holds no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealFailure {
    /// The value is not the form the codec takes for its storage type.
    #[error("the value does not fit its storage type")]
    Value,
    /// The value's envelope would pass the largest one a read accepts.
    #[error("the value is too large to seal")]
    TooLarge,
    /// The AEAD or the random source failed.
    #[error("the cipher failed")]
    Cipher,
    /// No `ACTIVE` DEK is held and the provider did not answer (spec p10/18 R10: `503
    /// KEY_UNAVAILABLE`).
    #[error("the key is unavailable")]
    KeyUnavailable,
    /// The owner's key is revoked or destroyed (R10: `409 TENANT_KEY_REVOKED`).
    #[error("the key is revoked")]
    KeyRevoked,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const SENTINEL: &str = "p221-sentinel-value";

    /// Spec p10/18 R43: `.github/security-paths.yaml` lists this crate whole, the key module of
    /// kn-core, the migration, the adapter contract, the data-key contract and the stand-in, each
    /// with spec `p10/18`.
    #[test]
    fn security_paths_list_the_crate() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../.github/security-paths.yaml");
        let text = std::fs::read_to_string(file).unwrap();
        for path in [
            "/kn-core/crates/core-protection/",
            "/kn-core/crates/kn-core/src/protection/",
            "/kn-core/crates/kn-core/migrations/0312_data_keys.sql",
            "/kn-protocol/openapi/external/kms-adapter.v1.yaml",
            "/kn-protocol/openapi/core/data-keys.yaml",
            "/compose/kms-stand-in/",
        ] {
            let at = text
                .find(&format!("- path: {path}\n"))
                .unwrap_or_else(|| panic!("{path} is listed"));
            let entry = &text[at..];
            let entry = entry.split("\n  - path:").next().unwrap();
            assert!(entry.contains("spec: p10/18"), "{path}: {entry}");
        }
    }

    /// Spec p2/21 R5. `Plain`'s `Serialize` refusal is the `compile_fail` doctest at the crate's
    /// top; this holds the name the test map gives it and checks the bound at run time too.
    #[test]
    fn secret_has_no_serialize() {
        let plain = Plain::new(serde_json::json!(SENTINEL));
        assert_eq!(plain.expose(), &serde_json::json!(SENTINEL));
    }

    /// Spec p2/21 R5: neither `Debug` nor an error's text holds the value.
    #[test]
    fn debug_and_errors_hold_no_sentinel() {
        let plain = Plain::new(serde_json::json!(SENTINEL));
        assert!(!format!("{plain:?}").contains(SENTINEL));
        for failure in [
            OpenFailure::Malformed,
            OpenFailure::UnknownKey,
            OpenFailure::Tag,
            OpenFailure::KeyRevoked,
        ] {
            assert!(!format!("{failure} {failure:?}").contains(SENTINEL));
        }
        for failure in [
            SealFailure::Value,
            SealFailure::TooLarge,
            SealFailure::Cipher,
            SealFailure::KeyUnavailable,
        ] {
            assert!(!format!("{failure} {failure:?}").contains(SENTINEL));
        }
    }
}
