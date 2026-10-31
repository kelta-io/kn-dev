//! SAML keys (kelta-auth `SamlCertificates`): the SP signing certificate + PKCS#8 RSA key come
//! from env (`KELTA_SAML_SP_SIGNING_CERT` / `_KEY`), each IdP's certificate is PEM text in
//! `saml_provider.idp_certificate`. XML-DSig itself is the SAML library's job; this checks the
//! key material reads and signs identically (RSA-SHA256, the SAML signature algorithm in use).

use rsa::{RsaPrivateKey, RsaPublicKey};
use x509_cert::Certificate;
use x509_cert::der::Decode;

use crate::error::{CryptoError, Result};
use crate::{jose, webhooks};

pub fn parse_certificate(pem: &str) -> Result<Certificate> {
    if pem.trim().is_empty() {
        return Err(CryptoError::Format("certificate PEM is blank"));
    }
    Certificate::from_der(&webhooks::certificate_der(pem)?)
        .map_err(|_| CryptoError::Format("not an X.509 certificate"))
}

pub fn certificate_rsa_key(pem: &str) -> Result<RsaPublicKey> {
    webhooks::certificate_public_key(pem)
}

/// `parsePrivateKey`: PKCS#8 only (a PKCS#1 `RSA PRIVATE KEY` fails in Java as well).
pub fn parse_private_key(pem: &str) -> Result<RsaPrivateKey> {
    if pem.trim().is_empty() {
        return Err(CryptoError::Format("private key PEM is blank"));
    }
    jose::rsa_key_from_pkcs8_pem(pem)
}

pub fn sign_rsa_sha256(key: &RsaPrivateKey, msg: &[u8]) -> Vec<u8> {
    jose::rs256_sign(key, msg)
}
