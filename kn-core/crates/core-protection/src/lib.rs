//! Field protection (spec p2/21): what a protected value becomes at rest, and back.
//!
//! - [`keys`]: the ring ([`FieldKeys`]): `KELTA_ENCRYPTION_KEY` seals and opens, each previous key
//!   only opens, picked by key id, never by trial.
//! - [`envelope`]: the `KF` envelope and the AAD that binds a value to its slot ([`Slot`]).
//! - [`codec`]: a value as plaintext bytes, by storage type.
//! - [`legacy`]: the two named readers of today's Kelta formats. No record read reaches them.
//! - [`vault`]: the vault's key domain and AEAD (spec p3/05 C5); `core_vault::seal` builds its
//!   envelope and AAD.
//!
//! Plaintext crosses this crate's boundary only as [`Plain`], which has no `Serialize`:
//! ```compile_fail
//! fn serialize_plaintext(value: &core_protection::Plain) {
//!     let _ = serde_json::to_value(value);
//! }
//! ```
//! Erasing memory is best effort: [`kn_config::Secret`] does not zeroize.

pub mod codec;
pub mod envelope;
pub mod keys;
pub mod legacy;
pub mod vault;

pub use codec::StorageTag;
pub use envelope::{RewrapFailure, Slot, claimed_kid};
pub use keys::{FieldKeys, KeyId, KeyRingError, parse_key, parse_previous};
pub use vault::{VaultScope, VaultSealed};

/// A protected value in the clear: a [`serde_json::Value`] that cannot be serialized or printed.
pub type Plain = kn_config::Secret<serde_json::Value>;

/// Why a value did not open (spec p2/21 R3). It names a reason and holds no bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OpenFailure {
    /// Not an envelope of this version, or a payload its codec refuses.
    #[error("malformed")]
    Malformed,
    /// A key id outside the ring.
    #[error("unknown-key")]
    UnknownKey,
    /// The tag does not verify: an altered byte, the wrong slot or the wrong key.
    #[error("tag")]
    Tag,
}

impl OpenFailure {
    /// The `reason` of `kn_field_open_failures_total` and of the operator commands.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::UnknownKey => "unknown-key",
            Self::Tag => "tag",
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
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const SENTINEL: &str = "p221-sentinel-value";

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
        for failure in [OpenFailure::Malformed, OpenFailure::UnknownKey, OpenFailure::Tag] {
            assert!(!format!("{failure} {failure:?}").contains(SENTINEL));
        }
        for failure in [SealFailure::Value, SealFailure::TooLarge, SealFailure::Cipher] {
            assert!(!format!("{failure} {failure:?}").contains(SENTINEL));
        }
    }
}
