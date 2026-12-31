//! The wire ids kn-identity's JSON:API resources serve and take (kn-dev spec p10/09 R40). The
//! OAuth and OIDC endpoints keep UUIDs (§5 Q1): claims, `sub`, `org_node`, `tid` and the grants'
//! parameters never pass through here. The prefixes are the register's (`kn-protocol/ids.yaml`)
//! and the system collections'; the codec is `kn-wire-id`.

use kn_wire_id::{Prefix, decode_as, encode};
use uuid::Uuid;

/// `users`.
pub const USER: &str = "usr";
/// `tenants`.
pub const TENANT: &str = "tnt";
/// `claim-links`.
pub const CLAIM_LINK: &str = "cln";
/// `account-unlocks`.
pub const UNLOCK: &str = "aun";
/// `device-sessions`.
pub const DEVICE_SESSION: &str = "dss";
/// `user-sign-outs`.
pub const SIGN_OUT: &str = "uso";
/// `connected-apps`: the reference a secret, a grant and a consent carry (kn-dev spec p8/06 R18a).
pub const CONNECTED_APP: &str = "coa";
/// `password-changes`.
pub const PASSWORD_CHANGE: &str = "pwc";

/// `id` as the wire id of `prefix`.
#[must_use]
pub fn wire(prefix: &str, id: Uuid) -> String {
    match Prefix::parse(prefix) {
        Some(prefix) => encode(prefix, id),
        None => id.to_string(),
    }
}

/// The stored id of a wire id of `prefix`; `None` for a malformed, wrong-prefix or bare id.
#[must_use]
pub fn stored(prefix: &str, text: &str) -> Option<Uuid> {
    decode_as(Prefix::parse(prefix)?, text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R40: an id goes both ways; a bare UUID and another prefix are refused.
    #[test]
    fn ids_round_trip() {
        let id = Uuid::now_v7();
        let text = wire(USER, id);
        assert!(text.starts_with("usr_"));
        assert_eq!(stored(USER, &text), Some(id));
        assert_eq!(stored(USER, &id.to_string()), None);
        assert_eq!(stored(TENANT, &text), None);
    }
}
