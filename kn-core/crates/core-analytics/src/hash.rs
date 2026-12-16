//! The keyed pseudonym of the `hash` redaction (kn-dev spec p10/17 R10). The key is derived from
//! the platform key ring for the domain [`crate::KEY_DOMAIN`], the tenant and the declaration's
//! name, and stored as the two padded halves of an HMAC-SHA-256 key so the database function
//! `kn_analytics_hash` needs no loop and no extension: `sha256(opad || sha256(ipad || value))`.

use sha2::{Digest as _, Sha256};

/// The block size of SHA-256.
const BLOCK: usize = 64;

/// The two padded key halves (`ipad`, `opad`), 64 bytes each.
pub fn pads(key: &[u8; 32]) -> ([u8; BLOCK], [u8; BLOCK]) {
    let mut ipad = [0x36_u8; BLOCK];
    let mut opad = [0x5c_u8; BLOCK];
    for (i, byte) in key.iter().enumerate() {
        ipad[i] ^= byte;
        opad[i] ^= byte;
    }
    (ipad, opad)
}

/// What the database function returns for `value` under the pads: lower-case hex.
pub fn hmac_hex(ipad: &[u8; BLOCK], opad: &[u8; BLOCK], value: &str) -> String {
    let inner = Sha256::new()
        .chain_update(ipad)
        .chain_update(value.as_bytes())
        .finalize();
    let outer = Sha256::new().chain_update(opad).chain_update(inner).finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231 test case 2 for HMAC-SHA-256, with the key zero-padded to 32 bytes: "Jefe" is
    /// shorter than a block, so the padded halves equal HMAC's own.
    #[test]
    fn pads_make_hmac_sha256() {
        let mut key = [0_u8; 32];
        key[..4].copy_from_slice(b"Jefe");
        let (ipad, opad) = pads(&key);
        assert_eq!(
            hmac_hex(&ipad, &opad, "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    /// Spec p10/17 R10: the key is not in the view text, so a different key gives a different
    /// pseudonym and the same key the same one.
    #[test]
    fn key_decides_the_pseudonym() {
        let (i1, o1) = pads(&[1; 32]);
        let (i2, o2) = pads(&[2; 32]);
        assert_eq!(hmac_hex(&i1, &o1, "x"), hmac_hex(&i1, &o1, "x"));
        assert_ne!(hmac_hex(&i1, &o1, "x"), hmac_hex(&i2, &o2, "x"));
    }
}
