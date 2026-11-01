//! SP key material. Today's format (spike g row 32): X.509 PEM + PKCS#8 RSA PEM.

use openssl::pkey::{PKey, Private};
use openssl::x509::X509;
use samael::crypto::CertificateDer;

pub struct SpKeys {
    pub signing_cert: CertificateDer,
    pub signing_key: PKey<Private>,
    /// PKCS#1 DER of the signing key; samael's XML signer (xmlsec) takes DER.
    pub signing_key_der: Vec<u8>,
    pub encryption_cert: CertificateDer,
    pub encryption_key: PKey<Private>,
}

pub fn cert_pem_to_der(pem: &str) -> Result<CertificateDer, String> {
    let x = X509::from_pem(pem.as_bytes()).map_err(|e| format!("bad certificate PEM: {e}"))?;
    Ok(CertificateDer::from(x.to_der().map_err(|e| e.to_string())?))
}

fn read(path: &std::path::Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))
}

fn pkcs8_key(pem: &str) -> Result<PKey<Private>, String> {
    if !pem.contains("BEGIN PRIVATE KEY") {
        return Err("SP key must be PKCS#8 PEM (BEGIN PRIVATE KEY), like today's config".into());
    }
    PKey::private_key_from_pem(pem.as_bytes()).map_err(|e| format!("bad PKCS#8 key: {e}"))
}

impl SpKeys {
    pub fn load(cfg: &crate::config::BootstrapConfig) -> Result<Self, String> {
        let signing_key = pkcs8_key(&read(&cfg.sp_signing_key_pem)?)?;
        let signing_key_der = signing_key
            .rsa()
            .and_then(|r| r.private_key_to_der())
            .map_err(|e| format!("SP signing key must be RSA: {e}"))?;
        Ok(Self {
            signing_cert: cert_pem_to_der(&read(&cfg.sp_signing_cert_pem)?)?,
            signing_key,
            signing_key_der,
            encryption_cert: cert_pem_to_der(&read(&cfg.sp_encryption_cert_pem)?)?,
            encryption_key: pkcs8_key(&read(&cfg.sp_encryption_key_pem)?)?,
        })
    }
}
