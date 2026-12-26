//! The credentials vault (spec p3/05). Pure: no database, no HTTP.
//!
//! - [`seal`]: the `KV` envelope (C5), its AAD, the binding of a secret to its destination (C7:
//!   normalization and the RFC 8785 digest) and the plaintext codec. The AEAD and the key domain
//!   are `core_protection::vault`'s, which keeps the masters.
//! - [`types`]: the `credential-types` catalog in memory (C1), built from the embedded package
//!   records: each type's binding properties, scopes and test flag, and the validation of a
//!   credential's `properties` and of a secret. A secret's error never carries its value, the
//!   schema's `pattern`, an `enum` or an example (C3).
//!
//! - [`capabilities`]: the verify-only capabilities (spec p3/14 C5), which take the material to
//!   check and answer [`capabilities::Verification`], never the secret.
//!
//! A secret crosses this crate only as a [`kn_config::Secret`], which has no `Serialize`.

pub mod api_key;
pub mod capabilities;
pub mod headers;
pub mod oauth2;
pub mod seal;
pub mod types;

pub use seal::{BindingDigest, Sealed, Slot, claimed_dek, open, open_cached, seal, seal_cached};
pub use types::{CredentialType, CredentialTypes, Scope, SecretError};

/// A credential's secret in the clear: a JSON object of strings that cannot be serialized or
/// printed.
pub type SecretValue = kn_config::Secret<serde_json::Value>;

/// Tenant Web Push VAPID bindings.
pub mod web_push;
