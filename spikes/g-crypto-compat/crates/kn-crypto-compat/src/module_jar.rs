//! Module JAR detached signatures (`ModuleSignatureVerifier`) and the signing-key rows in
//! `tenant_module_signing_key` (`public_key_pem`, `algorithm`, `fingerprint`). The JAR SPI is
//! being removed in favour of external modules; this is here so the migrator can still read and
//! check the rows (`tenant_module.jar_signature` is base64 of the raw signature).

use p256::pkcs8::DecodePublicKey;
use rsa::RsaPublicKey;
use rsa::pkcs1v15::{Signature as RsaSignature, VerifyingKey as RsaVerifyingKey};
use rsa::signature::Verifier;
use sha2::Sha256;

use crate::digest;
use crate::error::{CryptoError, Result};
use crate::java;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JarAlgorithm {
    Ed25519,
    Sha256WithRsa,
    Sha256WithEcdsaP256,
}

impl JarAlgorithm {
    /// The JCA `Signature` names the reference stores. Java would accept any JCA name
    /// (`SHA512withRSA`, ECDSA on P-384, …); Kelta's UI and Makefile only produce these three.
    pub fn from_jca(name: &str) -> Result<Self> {
        match name.trim() {
            "Ed25519" | "EdDSA" => Ok(Self::Ed25519),
            "SHA256withRSA" => Ok(Self::Sha256WithRsa),
            "SHA256withECDSA" => Ok(Self::Sha256WithEcdsaP256),
            _ => Err(CryptoError::Unsupported("module signing algorithm")),
        }
    }
}

/// `der(publicKeyPem)`: strip the `PUBLIC KEY` markers and every `\s`, basic-base64 decode.
pub fn public_key_der(pem: &str) -> Result<Vec<u8>> {
    if pem.trim().is_empty() {
        return Err(CryptoError::Format("public key PEM is empty"));
    }
    java::pem_body(pem, &["PUBLIC KEY"])
}

/// `fingerprint(pem, algorithm)`: lowercase hex SHA-256 of the SPKI DER, after checking the key
/// parses for that algorithm.
pub fn fingerprint(pem: &str, algorithm: JarAlgorithm) -> Result<String> {
    let der = public_key_der(pem)?;
    parse_check(&der, algorithm)?;
    Ok(digest::sha256_hex_bytes(&der))
}

fn parse_check(der: &[u8], algorithm: JarAlgorithm) -> Result<()> {
    let ok = match algorithm {
        JarAlgorithm::Ed25519 => ed25519_dalek::VerifyingKey::from_public_key_der(der).is_ok(),
        JarAlgorithm::Sha256WithRsa => RsaPublicKey::from_public_key_der(der).is_ok(),
        JarAlgorithm::Sha256WithEcdsaP256 => p256::PublicKey::from_public_key_der(der).is_ok(),
    };
    if ok {
        Ok(())
    } else {
        Err(CryptoError::Key(
            "public key does not parse for its algorithm",
        ))
    }
}

/// Verifies a detached signature over the JAR bytes. Ed25519 = 64 raw bytes; RSA = PKCS#1 v1.5;
/// ECDSA = DER `SEQUENCE { r, s }` (JCA form, not JOSE).
pub fn verify(
    algorithm: JarAlgorithm,
    public_key_pem: &str,
    jar: &[u8],
    signature_b64: &str,
) -> Result<bool> {
    let der = public_key_der(public_key_pem)?;
    let sig = java::b64_decode(java::trim(signature_b64))?;
    Ok(match algorithm {
        JarAlgorithm::Ed25519 => {
            let key = ed25519_dalek::VerifyingKey::from_public_key_der(&der)
                .map_err(|_| CryptoError::Key("Ed25519"))?;
            ed25519_dalek::Signature::from_slice(&sig).is_ok_and(|s| key.verify(jar, &s).is_ok())
        }
        JarAlgorithm::Sha256WithRsa => {
            let key =
                RsaPublicKey::from_public_key_der(&der).map_err(|_| CryptoError::Key("RSA"))?;
            RsaSignature::try_from(sig.as_slice())
                .is_ok_and(|s| RsaVerifyingKey::<Sha256>::new(key).verify(jar, &s).is_ok())
        }
        JarAlgorithm::Sha256WithEcdsaP256 => {
            let key = p256::PublicKey::from_public_key_der(&der)
                .map_err(|_| CryptoError::Key("P-256"))?;
            p256::ecdsa::Signature::from_der(&sig).is_ok_and(|s| {
                p256::ecdsa::VerifyingKey::from(&key)
                    .verify(jar, &s)
                    .is_ok()
            })
        }
    })
}
