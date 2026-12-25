//! RFC 8291 single-record aes128gcm and RFC 8292 VAPID. All cryptographic primitives come
//! from the existing AWS-LC provider; the protocol-specific key derivation and framing are tested
//! against the RFC 8291 Appendix A published vector. No reusable content encryption key exists.
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::{
    aead, agreement, hkdf,
    rand::{SecureRandom, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use core_vault::web_push::{Properties, Subscription};
use kn_config::Secret;
use serde_json::json;
use zeroize::Zeroizing;

use super::{Error, MAX_PLAINTEXT};

const RECORD_SIZE: u32 = 4096;
const VAPID_LIFETIME: u64 = 3600;

struct Length(usize);
impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

fn expand(prk: &hkdf::Prk, info: &[&[u8]], bytes: &mut [u8]) -> Result<(), Error> {
    prk.expand(info, Length(bytes.len()))
        .and_then(|key| key.fill(bytes))
        .map_err(|_| Error::Crypto)
}

/// RFC 8291 §3.3, §3.4. Salt and server public key are the 86-byte RFC 8188 header. One
/// unpadded final record has the 0x02 delimiter, then the 16-byte GCM tag. The 4096-byte maximum
/// includes the header. No additional authenticated data is used by this content coding.
fn record(
    plaintext: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
    auth: &[u8],
    salt: [u8; 16],
    shared: &[u8],
) -> Result<Vec<u8>, Error> {
    if plaintext.len() > MAX_PLAINTEXT
        || ua_public.len() != 65
        || as_public.len() != 65
        || auth.len() != 16
        || shared.len() != 32
    {
        return Err(Error::Crypto);
    }
    let auth_prk = hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(shared);
    let mut ikm = Zeroizing::new([0u8; 32]);
    expand(
        &auth_prk,
        &[b"WebPush: info\0", ua_public, as_public],
        &mut *ikm,
    )?;
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(&*ikm);
    let mut cek = Zeroizing::new([0u8; 16]);
    let mut nonce = Zeroizing::new([0u8; 12]);
    expand(&prk, &[b"Content-Encoding: aes128gcm\0"], &mut *cek)?;
    expand(&prk, &[b"Content-Encoding: nonce\0"], &mut *nonce)?;
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_128_GCM, &*cek).map_err(|_| Error::Crypto)?,
    );
    let mut data = Zeroizing::new(plaintext.to_vec());
    data.push(2);
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(*nonce),
        aead::Aad::empty(),
        &mut *data,
    )
    .map_err(|_| Error::Crypto)?;
    let mut body = Vec::with_capacity(86 + data.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(65);
    body.extend_from_slice(as_public);
    body.extend_from_slice(&data);
    Ok(body)
}

/// Generate a fresh sender P-256 ECDH key and random salt for every attempt; the VAPID signing
/// key is never used for ECDH. The subscription has already been validated by core-vault.
pub(super) fn encrypt(plaintext: &[u8], subscription: &Subscription) -> Result<Vec<u8>, Error> {
    let ua_public = URL_SAFE_NO_PAD
        .decode(subscription.p256dh().expose())
        .map_err(|_| Error::Crypto)?;
    let auth = Zeroizing::new(
        URL_SAFE_NO_PAD
            .decode(subscription.auth().expose())
            .map_err(|_| Error::Crypto)?,
    );
    let rng = SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng)
        .map_err(|_| Error::Crypto)?;
    let public = private.compute_public_key().map_err(|_| Error::Crypto)?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &ua_public);
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| Error::Crypto)?;
    agreement::agree_ephemeral(private, peer, Error::Crypto, |shared| {
        record(plaintext, &ua_public, public.as_ref(), &auth, salt, shared)
    })
}

/// The VAPID JWT has the exact endpoint origin audience, the configured contact subject and a
/// one-hour expiry. The private scalar is validated against the enrolled public point, then
/// interpreted by the existing AWS-LC fixed-format P-256 signing implementation.
pub(super) fn vapid(
    key: &Properties,
    private_key: &Secret<String>,
    audience: &str,
    now: SystemTime,
) -> Result<Secret<String>, Error> {
    let properties = serde_json::to_value(key).map_err(|_| Error::Crypto)?;
    if Properties::parse(&properties).is_none() || !core_vault::web_push::origin(audience) {
        return Err(Error::Crypto);
    }
    let scalar = Zeroizing::new(
        URL_SAFE_NO_PAD
            .decode(private_key.expose())
            .map_err(|_| Error::Crypto)?,
    );
    if scalar.len() != 32 || URL_SAFE_NO_PAD.encode(&*scalar) != *private_key.expose() {
        return Err(Error::Crypto);
    }
    let public = URL_SAFE_NO_PAD
        .decode(&key.public_key)
        .map_err(|_| Error::Crypto)?;
    let signer = EcdsaKeyPair::from_private_key_and_public_key(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        &scalar,
        &public,
    )
    .map_err(|_| Error::Crypto)?;
    let expiry = now
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Crypto)?
        .as_secs()
        .checked_add(VAPID_LIFETIME)
        .ok_or(Error::Crypto)?;
    let claims = serde_json::to_vec(&json!({"aud":audience,"exp":expiry,"sub":key.contact}))
        .map_err(|_| Error::Crypto)?;
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(claims)
    );
    let signature = signer
        .sign(&SystemRandom::new(), signing_input.as_bytes())
        .map_err(|_| Error::Crypto)?;
    let token = format!(
        "{}.{}",
        signing_input,
        URL_SAFE_NO_PAD.encode(signature.as_ref())
    );
    Ok(Secret::new(format!(
        "vapid t={token}, k={}",
        key.public_key
    )))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    // RFC 8291 Appendix A public interoperability vector. The values are test material only.
    #[test]
    fn rfc8291_appendix_a() {
        let decode = |encoded: &str| URL_SAFE_NO_PAD.decode(encoded).unwrap();
        let ua = decode(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let server = decode(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        );
        let scalar = decode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw");
        let key = agreement::PrivateKey::from_private_key(&agreement::ECDH_P256, &scalar).unwrap();
        assert_eq!(key.compute_public_key().unwrap().as_ref(), server);
        let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &ua);
        let salt = decode("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let auth = decode("BTBZMqHH6r4Tts7J_aSIgg");
        let plaintext = decode("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24");
        let actual = agreement::agree(&key, peer, Error::Crypto, |shared| {
            record(&plaintext, &ua, &server, &auth, salt, shared)
        })
        .unwrap();
        let expected=[decode("DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"),decode("8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ")].concat();
        assert_eq!(actual, expected);
    }
}
