//! The unsubscribe token (kn-dev spec p5/13 C7, a security path): the only authenticator of the
//! one-click route. Sealed, not only signed: the URL travels through mail scanners, proxies and
//! access logs, so no part of it shows the address.
//!
//! Plaintext `version (1) ‖ tenant (16) ‖ message (16) ‖ lower-cased address (UTF-8, ≤ 254)`,
//! sealed with AES-256-GCM-SIV under a random 12-byte nonce and the associated data
//! [`AAD`]; the key is the field-key ring's unsubscribe domain (core-protection
//! `FieldKeys::unsubscribe_token_key`, spec p2/21 Annex A). The token is
//! `base64url(version ‖ key id (8) ‖ nonce (12) ‖ ciphertext ‖ tag (16))`, no padding. Any failure
//! to open is one outcome, [`open`]'s `None`.
//!
//! Version 2 (kn-dev spec p11/06 R19) stops one report schedule for one recipient and no other mail:
//! `2 ‖ tenant (16) ‖ schedule (16) ‖ user (16, nil for an address of nobody here) ‖ address`, under
//! the same key and its own associated data [`STOP_AAD`], so neither kind ever opens as the other.
use aws_lc_rs::aead::{AES_256_GCM_SIV, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use base64::Engine as _;
use core_protection::{FieldKeys, KeyId};
use kn_config::Secret;
use uuid::Uuid;

/// The token's format version.
pub const VERSION: u8 = 1;
/// The version of a token that stops one report schedule.
pub const STOP_VERSION: u8 = 2;
/// The associated data every token is sealed with.
pub const AAD: &[u8] = b"kn-notify/unsubscribe/v1";
/// The associated data of a token that stops one report schedule.
pub const STOP_AAD: &[u8] = b"kn-notify/stop/v2";
/// The longest address a token carries (an addr-spec's bound).
pub const MAX_ADDRESS: usize = 254;
const TAG_LEN: usize = 16;
const HEADER: usize = 1 + 8 + NONCE_LEN;
const PLAIN_FIXED: usize = 1 + 16 + 16;
const STOP_FIXED: usize = PLAIN_FIXED + 16;
/// The longest token: base64url of the largest sealed value.
pub const MAX_LEN: usize = (HEADER + STOP_FIXED + MAX_ADDRESS + TAG_LEN).div_ceil(3) * 4;

/// What a valid token names. The address never reaches a log: it is a [`Secret`].
pub struct Claims {
    /// The tenant the mail was sent in.
    pub tenant: Uuid,
    /// The `email-messages` id of the mail.
    pub message: Uuid,
    /// The recipient, lower-cased.
    pub address: Secret<String>,
}

/// What a valid token that stops a report schedule names.
pub struct StopClaims {
    /// The tenant the mail was sent in.
    pub tenant: Uuid,
    /// The schedule.
    pub schedule: Uuid,
    /// The user it stops for, or `None`: it stops for the address.
    pub user: Option<Uuid>,
    /// The address the mail went to, lower-cased.
    pub address: Secret<String>,
}

/// What a valid token does.
pub enum Opened {
    /// It stops the tenant's optional mail to the address.
    Unsubscribe(Claims),
    /// It stops one report schedule for one recipient.
    Stop(StopClaims),
}

impl Opened {
    /// The tenant the mail was sent in.
    pub fn tenant(&self) -> Uuid {
        match self {
            Self::Unsubscribe(claims) => claims.tenant,
            Self::Stop(claims) => claims.tenant,
        }
    }
}

fn key(keys: &FieldKeys, id: KeyId) -> Option<LessSafeKey> {
    let bytes = keys.unsubscribe_token_key(id)?;
    UnboundKey::new(&AES_256_GCM_SIV, bytes.expose())
        .ok()
        .map(LessSafeKey::new)
}

/// Mints a token for `address` (lower-cased here) under the ring's current key. `None` only when
/// the address is longer than [`MAX_ADDRESS`] or the system's random source failed.
pub fn seal(keys: &FieldKeys, tenant: Uuid, message: Uuid, address: &str) -> Option<String> {
    sealed(keys, VERSION, AAD, &[tenant, message], address)
}

/// Mints a token that stops `schedule` for `user`, or for `address` when it is nobody's here. As
/// [`seal`] in everything else.
pub fn seal_stop(
    keys: &FieldKeys,
    tenant: Uuid,
    schedule: Uuid,
    user: Option<Uuid>,
    address: &str,
) -> Option<String> {
    let user = user.unwrap_or(Uuid::nil());
    sealed(
        keys,
        STOP_VERSION,
        STOP_AAD,
        &[tenant, schedule, user],
        address,
    )
}

fn sealed(
    keys: &FieldKeys,
    version: u8,
    aad: &[u8],
    ids: &[Uuid],
    address: &str,
) -> Option<String> {
    let address = address.to_ascii_lowercase();
    if address.is_empty() || address.len() > MAX_ADDRESS {
        return None;
    }
    let id = keys.current();
    let key = key(keys, id)?;
    let mut nonce = [0_u8; NONCE_LEN];
    aws_lc_rs::rand::fill(&mut nonce).ok()?;
    let mut sealed = Vec::with_capacity(1 + ids.len() * 16 + address.len() + TAG_LEN);
    sealed.push(version);
    for id in ids {
        sealed.extend_from_slice(id.as_bytes());
    }
    sealed.extend_from_slice(address.as_bytes());
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut sealed,
    )
    .ok()?;
    let mut token = Vec::with_capacity(HEADER + sealed.len());
    token.push(version);
    token.extend_from_slice(&id.0);
    token.extend_from_slice(&nonce);
    token.extend_from_slice(&sealed);
    Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token))
}

/// Opens `token` with the ring's current or a previous key, picked by the token's key id.
/// Anything else (unknown version or key, bad length or base64url, a failed open, a plaintext
/// that is not this shape) is `None`, with no reason.
pub fn open(keys: &FieldKeys, token: &str) -> Option<Opened> {
    if token.is_empty() || token.len() > MAX_LEN {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token)
        .ok()?;
    let (aad, fixed) = match *bytes.first()? {
        VERSION => (AAD, PLAIN_FIXED),
        STOP_VERSION => (STOP_AAD, STOP_FIXED),
        _ => return None,
    };
    if bytes.len() < HEADER + fixed + 1 + TAG_LEN {
        return None;
    }
    let id = KeyId(bytes[1..9].try_into().ok()?);
    let nonce: [u8; NONCE_LEN] = bytes[9..HEADER].try_into().ok()?;
    let key = key(keys, id)?;
    let mut sealed = bytes[HEADER..].to_vec();
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut sealed,
        )
        .ok()?;
    if plain.len() <= fixed || plain[0] != bytes[0] {
        return None;
    }
    let tenant = Uuid::from_slice(&plain[1..17]).ok()?;
    let second = Uuid::from_slice(&plain[17..33]).ok()?;
    let address = std::str::from_utf8(&plain[fixed..]).ok()?;
    if address.len() > MAX_ADDRESS || address.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let address = Secret::new(address.to_owned());
    Some(if plain[0] == STOP_VERSION {
        let user = Uuid::from_slice(&plain[33..49]).ok()?;
        Opened::Stop(StopClaims {
            tenant,
            schedule: second,
            user: (!user.is_nil()).then_some(user),
            address,
        })
    } else {
        Opened::Unsubscribe(Claims {
            tenant,
            message: second,
            address,
        })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn ring(current: u8, previous: &[u8]) -> FieldKeys {
        FieldKeys::new([current; 32], previous.iter().map(|b| [*b; 32]).collect()).unwrap()
    }

    fn unsubscribe(keys: &FieldKeys, token: &str) -> Option<Claims> {
        match open(keys, token)? {
            Opened::Unsubscribe(claims) => Some(claims),
            Opened::Stop(_) => None,
        }
    }

    /// Spec p11/06 R19: the token names one schedule and one recipient, and the two kinds never open
    /// as each other, whatever the first byte says.
    #[test]
    fn a_stop_token_round_trips_and_is_no_unsubscribe() {
        let keys = ring(1, &[]);
        let (tenant, schedule, user) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        for user in [Some(user), None] {
            let token = seal_stop(&keys, tenant, schedule, user, "Someone@Example.com").unwrap();
            let Some(Opened::Stop(claims)) = open(&keys, &token) else {
                panic!("not a stop");
            };
            assert_eq!((claims.tenant, claims.schedule), (tenant, schedule));
            assert_eq!(claims.user, user);
            assert_eq!(claims.address.expose(), "someone@example.com");
            let mut bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(&token)
                .unwrap();
            bytes[0] = VERSION;
            let changed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
            assert!(open(&keys, &changed).is_none());
        }
        let longest = format!("{}@example.com", "a".repeat(MAX_ADDRESS - 12));
        let token = seal_stop(&keys, tenant, schedule, Some(user), &longest).unwrap();
        assert!(token.len() <= MAX_LEN);
        assert!(open(&keys, &token).is_some());
    }

    #[test]
    fn round_trip() {
        let keys = ring(1, &[]);
        let (tenant, message) = (Uuid::now_v7(), Uuid::now_v7());
        let token = seal(&keys, tenant, message, "Someone@Example.com").unwrap();
        let claims = unsubscribe(&keys, &token).unwrap();
        assert_eq!(claims.tenant, tenant);
        assert_eq!(claims.message, message);
        assert_eq!(claims.address.expose(), "someone@example.com");
        // A fresh nonce each time: two tokens of one mail differ.
        assert_ne!(
            token,
            seal(&keys, tenant, message, "someone@example.com").unwrap()
        );
    }

    #[test]
    fn previous_key_verifies() {
        let old = ring(1, &[]);
        let token = seal(&old, Uuid::now_v7(), Uuid::now_v7(), "a@example.com").unwrap();
        let rotated = ring(2, &[1]);
        assert!(open(&rotated, &token).is_some());
    }

    #[test]
    fn retired_key_is_invalid() {
        let old = ring(1, &[]);
        let token = seal(&old, Uuid::now_v7(), Uuid::now_v7(), "a@example.com").unwrap();
        assert!(open(&ring(2, &[]), &token).is_none());
        assert!(open(&ring(3, &[2]), &token).is_none());
    }

    #[test]
    fn unknown_version_is_invalid() {
        let keys = ring(1, &[]);
        let token = seal(&keys, Uuid::now_v7(), Uuid::now_v7(), "a@example.com").unwrap();
        let mut bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&token)
            .unwrap();
        bytes[0] = 2;
        let changed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        assert!(open(&keys, &changed).is_none());
    }

    #[test]
    fn any_bit_flip_is_invalid() {
        let keys = ring(1, &[]);
        let token = seal(&keys, Uuid::now_v7(), Uuid::now_v7(), "a@example.com").unwrap();
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&token)
            .unwrap();
        for index in 0..bytes.len() {
            for bit in 0..8 {
                let mut flipped = bytes.clone();
                flipped[index] ^= 1 << bit;
                let changed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(flipped);
                assert!(open(&keys, &changed).is_none(), "byte {index} bit {bit}");
            }
        }
        // Truncation, padding, a character outside base64url and the empty token.
        assert!(open(&keys, &token[..token.len() - 1]).is_none());
        assert!(open(&keys, &format!("{token}=")).is_none());
        assert!(open(&keys, &format!("{token}+")).is_none());
        assert!(open(&keys, "").is_none());
    }

    #[test]
    fn address_not_in_the_clear() {
        let keys = ring(1, &[]);
        let address = "visible.person@example.com";
        let token = seal(&keys, Uuid::now_v7(), Uuid::now_v7(), address).unwrap();
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&token)
            .unwrap();
        assert!(!token.to_ascii_lowercase().contains("visible"));
        assert!(!bytes.windows(7).any(|w| w == b"visible"));
        assert!(!bytes.windows(11).any(|w| w == b"example.com"));
    }

    #[test]
    fn length_bound() {
        let keys = ring(1, &[]);
        let longest = format!("{}@example.com", "a".repeat(MAX_ADDRESS - 12));
        assert_eq!(longest.len(), MAX_ADDRESS);
        let token = seal(&keys, Uuid::now_v7(), Uuid::now_v7(), &longest).unwrap();
        assert!(token.len() <= MAX_LEN);
        const { assert!(MAX_LEN <= 460) };
        assert!(open(&keys, &token).is_some());
        assert!(
            seal(
                &keys,
                Uuid::now_v7(),
                Uuid::now_v7(),
                &format!("a{longest}")
            )
            .is_none()
        );
        assert!(open(&keys, &"A".repeat(MAX_LEN + 1)).is_none());
    }

    /// Spec p2/21 Annex A: the key is HKDF-SHA256 of the master with the salt
    /// `kn-notify/unsubscribe/v1` and the info `token-key`; a token sealed with that key by hand
    /// opens.
    #[test]
    fn key_domain_vector() {
        use aws_lc_rs::hkdf;
        struct Len;
        impl hkdf::KeyType for Len {
            fn len(&self) -> usize {
                32
            }
        }
        let master = [5_u8; 32];
        let keys = FieldKeys::new(master, Vec::new()).unwrap();
        let mut derived = [0_u8; 32];
        hkdf::Salt::new(hkdf::HKDF_SHA256, b"kn-notify/unsubscribe/v1")
            .extract(&master)
            .expand(&[b"token-key".as_slice()], Len)
            .unwrap()
            .fill(&mut derived)
            .unwrap();
        assert_eq!(
            *keys.unsubscribe_token_key(keys.current()).unwrap().expose(),
            derived
        );
        let by_hand = LessSafeKey::new(UnboundKey::new(&AES_256_GCM_SIV, &derived).unwrap());
        let (tenant, message) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut plain = vec![VERSION];
        plain.extend_from_slice(tenant.as_bytes());
        plain.extend_from_slice(message.as_bytes());
        plain.extend_from_slice(b"a@example.com");
        let nonce = [7_u8; NONCE_LEN];
        by_hand
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(AAD),
                &mut plain,
            )
            .unwrap();
        let mut token = vec![VERSION];
        token.extend_from_slice(&keys.current().0);
        token.extend_from_slice(&nonce);
        token.extend_from_slice(&plain);
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
        let claims = unsubscribe(&keys, &token).unwrap();
        assert_eq!((claims.tenant, claims.message), (tenant, message));
        assert_eq!(claims.address.expose(), "a@example.com");
    }
}
