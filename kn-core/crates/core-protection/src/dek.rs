//! The key hierarchy's vocabulary (spec p10/18 R1–R4): a DEK id, its owner and purpose, its state,
//! its stored row, and the context a wrap is bound to.

use std::fmt;

use uuid::Uuid;

/// The purpose of a tenant's record-field DEK (spec p2/21).
pub const PURPOSE_FIELD: &str = "field";
/// The purpose of a vault DEK (spec p3/05): tenant credentials and, for the platform owner, the
/// module signing keys, the certificate keys and the audit signing key (R38).
pub const PURPOSE_VAULT: &str = "vault";
/// Form documents (kn-dev spec p6/17 R31): answers, content, evidence and PDFs.
pub const PURPOSE_DOCUMENTS: &str = "documents";
/// The purposes core seals under, in code (R5): a domain-separation label, not tenant data.
pub const PURPOSES: [&str; 3] = [PURPOSE_FIELD, PURPOSE_VAULT, PURPOSE_DOCUMENTS];

/// A DEK id: a UUIDv7, the 16 bytes an envelope's header carries (R7).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DekId(pub Uuid);

impl DekId {
    /// A new id.
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    /// The 16 header bytes.
    pub fn bytes(&self) -> [u8; 16] {
        *self.0.as_bytes()
    }

    /// The id the 16 header bytes name.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        Uuid::from_slice(bytes).ok().map(Self)
    }
}

impl Default for DekId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DekId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for DekId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DekId({})", self.0)
    }
}

/// Whose key it is: a tenant's, or the platform's (spec p10/18 R2).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Owner {
    /// A tenant (`data_key`).
    Tenant(Uuid),
    /// The platform (`platform_data_key`).
    Platform,
}

impl Owner {
    /// The owner's text in a wrap's context: the tenant UUID, or the literal `platform` (R4).
    pub fn context(&self) -> String {
        match self {
            Self::Tenant(tenant) => tenant.to_string(),
            Self::Platform => "platform".to_owned(),
        }
    }

    /// The tenant UUID, `None` for the platform.
    pub fn tenant(&self) -> Option<Uuid> {
        match self {
            Self::Tenant(tenant) => Some(*tenant),
            Self::Platform => None,
        }
    }
}

/// A DEK's state (R3).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DekState {
    /// Seals and opens.
    Active,
    /// Opens only (set by a rotation).
    DecryptOnly,
    /// Neither; reversible.
    Revoked,
    /// The wrapped bytes are gone; terminal.
    Destroyed,
}

impl DekState {
    /// The stored text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::DecryptOnly => "DECRYPT_ONLY",
            Self::Revoked => "REVOKED",
            Self::Destroyed => "DESTROYED",
        }
    }

    /// The state a stored text names.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "ACTIVE" => Self::Active,
            "DECRYPT_ONLY" => Self::DecryptOnly,
            "REVOKED" => Self::Revoked,
            "DESTROYED" => Self::Destroyed,
            _ => return None,
        })
    }

    /// Whether a value may be opened under a key in this state.
    pub fn opens(self) -> bool {
        matches!(self, Self::Active | Self::DecryptOnly)
    }
}

/// What a wrap is bound to: the KMS's encryption context and, for `local`, the AEAD's additional
/// data (R4). A wrapped key copied to another owner, purpose or id does not unwrap.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WrapContext {
    /// The owner.
    pub owner: Owner,
    /// The purpose.
    pub purpose: String,
    /// The DEK id.
    pub dek: DekId,
}

impl WrapContext {
    /// The context as the adapter protocol's flat string map (R13), in a fixed order.
    pub fn map(&self) -> [(&'static str, String); 3] {
        [
            ("owner", self.owner.context()),
            ("purpose", self.purpose.clone()),
            ("dek", self.dek.to_string()),
        ]
    }

    /// The context as AEAD additional data: `kn-dek/v1` and the members, NUL separated.
    pub fn aad(&self) -> Vec<u8> {
        let mut aad = b"kn-dek/v1".to_vec();
        for (name, value) in self.map() {
            aad.push(0);
            aad.extend_from_slice(name.as_bytes());
            aad.push(b'=');
            aad.extend_from_slice(value.as_bytes());
        }
        aad
    }
}

/// A DEK's stored row without its tenant bookkeeping (R2). The wrapped bytes are ciphertext of the
/// key, never the key; the type has no `Serialize` (R32).
#[derive(Clone, PartialEq, Eq)]
pub struct DekRecord {
    /// The DEK id.
    pub id: DekId,
    /// The owner.
    pub owner: Owner,
    /// The purpose.
    pub purpose: String,
    /// The state.
    pub state: DekState,
    /// The provider that wrapped it: `local` or `kms`.
    pub provider: String,
    /// The KEK that wrapped it.
    pub kek_ref: String,
    /// The wrapped key (empty once destroyed).
    pub wrapped: Vec<u8>,
}

impl DekRecord {
    /// The wrap's context.
    pub fn context(&self) -> WrapContext {
        WrapContext {
            owner: self.owner,
            purpose: self.purpose.clone(),
            dek: self.id,
        }
    }
}

impl fmt::Debug for DekRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DekRecord")
            .field("id", &self.id)
            .field("owner", &self.owner)
            .field("purpose", &self.purpose)
            .field("state", &self.state)
            .field("provider", &self.provider)
            .field("kek_ref", &self.kek_ref)
            .finish_non_exhaustive()
    }
}
