use std::fmt;
use std::str::FromStr;

use uuid::Uuid;

use crate::error::{DbError, Result};

/// A tenant id that is known to be a real, canonical UUID.
///
/// There is deliberately no `Default`, no `From<Uuid>`, no `From<String>` and no public field:
/// the only constructors validate. The empty string (the reference's platform marker), the nil
/// UUID (the classic "no tenant" sentinel) and any non-UUID text cannot become a `TenantId`, so
/// they cannot reach `begin_tenant`.
///
/// The canonical text form (lower-case, hyphenated, 36 chars) matters: the RLS policy compares
/// `tenant_id::text` with the setting as **text**, so an upper-case binding would silently match
/// no row. `Display` always renders the canonical form, and that is what gets bound and stored.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TenantId(Uuid);

impl TenantId {
    /// Parses the 36-character hyphenated form (any case). Braced, URN and un-hyphenated forms
    /// are refused so one tenant has exactly one accepted spelling at the boundary.
    pub fn parse(value: &str) -> Result<Self> {
        let invalid = |reason| DbError::InvalidTenantId {
            value: value.to_owned(),
            reason,
        };
        if value.is_empty() {
            return Err(invalid("empty"));
        }
        if value.len() != 36 {
            return Err(invalid("not a 36-character hyphenated UUID"));
        }
        let uuid = Uuid::try_parse(value).map_err(|_| invalid("not a UUID"))?;
        Self::from_uuid(uuid)
    }

    /// Wraps an already-parsed UUID, refusing the nil UUID.
    pub fn from_uuid(uuid: Uuid) -> Result<Self> {
        if uuid.is_nil() {
            return Err(DbError::InvalidTenantId {
                value: uuid.to_string(),
                reason: "the nil UUID is not a tenant",
            });
        }
        Ok(Self(uuid))
    }

    /// A fresh random tenant id (tests, provisioning).
    pub fn new_random() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl fmt::Display for TenantId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.hyphenated(), f)
    }
}

impl fmt::Debug for TenantId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TenantId({})", self.0.hyphenated())
    }
}

impl FromStr for TenantId {
    type Err = DbError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_blank_nil_and_non_uuid() {
        for bad in [
            "",
            " ",
            "                                    ",
            "00000000-0000-0000-0000-000000000000",
            "not-a-uuid",
            "a0000000000000000000000000000001",
            "{a0000000-0000-0000-0000-000000000001}",
            "urn:uuid:a0000000-0000-0000-0000-000000000001",
            "a0000000-0000-0000-0000-00000000000g",
            "x'; RESET app.current_tenant_id; --",
            "a0000000-0000-0000-0000-00000000001'",
        ] {
            assert!(TenantId::parse(bad).is_err(), "{bad:?} must be rejected");
        }
        assert!(TenantId::from_uuid(Uuid::nil()).is_err());
    }

    #[test]
    fn canonicalizes_to_lower_case_hyphenated() {
        let id = TenantId::parse("A0B1C2D3-E4F5-4A6B-8C7D-9E0F1A2B3C4D").unwrap();
        assert_eq!(id.to_string(), "a0b1c2d3-e4f5-4a6b-8c7d-9e0f1a2b3c4d");
        assert!(
            id.to_string()
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase() || c == '-')
        );
    }

    #[test]
    fn the_reference_system_tenant_is_a_valid_tenant() {
        // 00000000-0000-0000-0000-000000000001 owns system collections in the reference; it is
        // a real tenant row, not a sentinel, so it must stay representable.
        assert!(TenantId::parse("00000000-0000-0000-0000-000000000001").is_ok());
    }
}
