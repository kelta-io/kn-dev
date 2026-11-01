//! Web Push payload encryption (`WebPushCrypto`, RFC 8291 + RFC 8188 `aes128gcm`, one record).
//! Not persisted; the subscription's `p256dh` / `auth` (base64url) are, in `push_device`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use hkdf::Hkdf;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use sha2::Sha256;

use crate::error::{CryptoError, Result};

const CEK_INFO: &[u8] = b"Content-Encoding: aes128gcm\0";
const NONCE_INFO: &[u8] = b"Content-Encoding: nonce\0";
const WEB_PUSH_INFO: &[u8] = b"WebPush: info\0";
pub const DEFAULT_RECORD_SIZE: u32 = 4096;

fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut okm = vec![0u8; len];
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, &mut okm)
        .expect("len <= 32 is a valid HKDF-SHA256 length");
    okm
}

fn keys(
    shared: &[u8],
    auth: &[u8],
    ua_point: &[u8],
    as_point: &[u8],
    salt: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let key_info = [WEB_PUSH_INFO, ua_point, as_point].concat();
    let ikm = hkdf(auth, shared, &key_info, 32);
    (
        hkdf(salt, &ikm, CEK_INFO, 16),
        hkdf(salt, &ikm, NONCE_INFO, 12),
    )
}

fn nonce12(n: &[u8]) -> Nonce<aes_gcm::aead::consts::U12> {
    Nonce::from(<[u8; 12]>::try_from(n).expect("HKDF output is 12 bytes"))
}

fn ecdh(secret: &SecretKey, peer: &PublicKey) -> Vec<u8> {
    p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine())
        .raw_secret_bytes()
        .to_vec()
}

/// `WebPushCrypto.encrypt` with caller-chosen ephemeral key and salt (byte-exact with Java).
pub fn encrypt_with(
    plaintext: &[u8],
    ua_public: &[u8],
    auth_secret: &[u8],
    salt: &[u8],
    ephemeral: &SecretKey,
    record_size: u32,
) -> Result<Vec<u8>> {
    if ua_public.len() != 65 {
        return Err(CryptoError::Key(
            "p256dh must be a 65-byte uncompressed P-256 point",
        ));
    }
    if auth_secret.len() != 16 || salt.len() != 16 {
        return Err(CryptoError::Key("auth secret and salt must be 16 bytes"));
    }
    let ua = PublicKey::from_sec1_bytes(ua_public)
        .map_err(|_| CryptoError::Key("p256dh is not on P-256"))?;
    let as_point = ephemeral.public_key().to_encoded_point(false);
    let (cek, nonce) = keys(
        &ecdh(ephemeral, &ua),
        auth_secret,
        ua_public,
        as_point.as_bytes(),
        salt,
    );
    let mut padded = plaintext.to_vec();
    padded.push(0x02);
    let ct = Aes128Gcm::new_from_slice(&cek)
        .expect("16-byte key")
        .encrypt(&nonce12(&nonce), padded.as_slice())
        .map_err(|_| CryptoError::Auth)?;
    let mut body = salt.to_vec();
    body.extend_from_slice(&record_size.to_be_bytes());
    body.push(65);
    body.extend_from_slice(as_point.as_bytes());
    body.extend_from_slice(&ct);
    Ok(body)
}

pub fn encrypt(plaintext: &[u8], ua_public: &[u8], auth_secret: &[u8]) -> Result<Vec<u8>> {
    let mut salt = [0u8; 16];
    getrandom(&mut salt)?;
    let ephemeral = SecretKey::random(&mut aes_gcm::aead::OsRng);
    encrypt_with(
        plaintext,
        ua_public,
        auth_secret,
        &salt,
        &ephemeral,
        DEFAULT_RECORD_SIZE,
    )
}

fn getrandom(buf: &mut [u8]) -> Result<()> {
    use aes_gcm::aead::rand_core::RngCore;
    aes_gcm::aead::OsRng
        .try_fill_bytes(buf)
        .map_err(|_| CryptoError::Key("OS RNG"))
}

/// The user-agent side (what a browser does), for round-trip tests.
pub fn decrypt(body: &[u8], ua_secret: &SecretKey, auth_secret: &[u8]) -> Result<Vec<u8>> {
    if body.len() < 16 + 4 + 1 {
        return Err(CryptoError::Format("aes128gcm header truncated"));
    }
    let salt = &body[..16];
    let id_len = body[20] as usize;
    let as_point = body
        .get(21..21 + id_len)
        .ok_or(CryptoError::Format("aes128gcm keyid truncated"))?;
    let ct = &body[21 + id_len..];
    let as_public = PublicKey::from_sec1_bytes(as_point)
        .map_err(|_| CryptoError::Key("keyid is not a P-256 point"))?;
    let ua_point = ua_secret.public_key().to_encoded_point(false);
    let (cek, nonce) = keys(
        &ecdh(ua_secret, &as_public),
        auth_secret,
        ua_point.as_bytes(),
        as_point,
        salt,
    );
    let mut plain = Aes128Gcm::new_from_slice(&cek)
        .expect("16-byte key")
        .decrypt(&nonce12(&nonce), ct)
        .map_err(|_| CryptoError::Auth)?;
    match plain.iter().rposition(|b| *b != 0) {
        Some(i) if plain[i] == 0x02 => {
            plain.truncate(i);
            Ok(plain)
        }
        _ => Err(CryptoError::Format("missing last-record padding delimiter")),
    }
}
