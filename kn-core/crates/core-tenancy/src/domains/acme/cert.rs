//! A certificate key, its CSR, and what core reads from an issued chain (R15, R16): the leaf's
//! `notAfter` and its ARI id (RFC 9773 §4.1). Keys are new ECDSA P-256 per order; their PKCS#8
//! stays a [`Secret`] and is sealed by the caller.

use kn_config::Secret;
use kn_jose::b64url;
use x509_parser::extensions::ParsedExtension;
use x509_parser::prelude::{FromDer, X509Certificate};

use super::AcmeError;

/// A new P-256 key's PKCS#8 document.
pub fn new_key() -> Result<Secret<Vec<u8>>, AcmeError> {
    kn_jose::SigningKey::generate()
        .map(|(_, pkcs8)| pkcs8)
        .map_err(|_| AcmeError::Key("a key could not be generated"))
}

fn key_pair(pkcs8: &Secret<Vec<u8>>) -> Result<rcgen::KeyPair, AcmeError> {
    rcgen::KeyPair::try_from(pkcs8.expose().as_slice()).map_err(|_| AcmeError::Key("not a P-256 PKCS#8 key"))
}

/// The key as PKCS#8 PEM, what the edge loads (R18's `keyPem`).
pub fn key_pem(pkcs8: &Secret<Vec<u8>>) -> Result<Secret<String>, AcmeError> {
    Ok(Secret::new(key_pair(pkcs8)?.serialize_pem()))
}

/// A DER CSR for exactly `host`, signed with the key.
pub fn csr(host: &str, pkcs8: &Secret<Vec<u8>>) -> Result<Vec<u8>, AcmeError> {
    let key = key_pair(pkcs8)?;
    let mut params = rcgen::CertificateParams::new(vec![host.to_owned()])
        .map_err(|_| AcmeError::Key("the host is not a DNS name"))?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    let request = params
        .serialize_request(&key)
        .map_err(|_| AcmeError::Key("the CSR could not be signed"))?;
    Ok(request.der().to_vec())
}

/// The DER of each certificate of a PEM chain, leaf first.
pub fn chain_der(chain_pem: &str) -> Vec<Vec<u8>> {
    x509_parser::pem::Pem::iter_from_buffer(chain_pem.as_bytes())
        .filter_map(Result::ok)
        .filter(|pem| pem.label == "CERTIFICATE")
        .map(|pem| pem.contents)
        .collect()
}

/// What core keeps of an issued leaf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    /// The leaf's DER (for a revocation).
    pub der: Vec<u8>,
    /// Its `notAfter`.
    pub not_after: jiff::Timestamp,
    /// RFC 9773's certificate identifier: base64url of the authority key identifier's
    /// `keyIdentifier`, `.`, base64url of the serial's DER content octets. `None` without an AKI.
    pub ari_id: Option<String>,
    /// The DNS names it names.
    pub names: Vec<String>,
}

/// The leaf of a PEM chain.
pub fn leaf(chain_pem: &str) -> Result<Leaf, AcmeError> {
    let der = chain_der(chain_pem)
        .into_iter()
        .next()
        .ok_or(AcmeError::Protocol("the chain holds no certificate"))?;
    leaf_of_der(der)
}

/// [`leaf`] of one DER certificate.
pub fn leaf_of_der(der: Vec<u8>) -> Result<Leaf, AcmeError> {
    let (_, cert) = X509Certificate::from_der(&der).map_err(|_| AcmeError::Protocol("the leaf does not parse"))?;
    let not_after = jiff::Timestamp::from_second(cert.validity().not_after.timestamp())
        .map_err(|_| AcmeError::Protocol("the leaf's notAfter"))?;
    let mut aki = None;
    let mut names = Vec::new();
    for extension in cert.extensions() {
        match extension.parsed_extension() {
            ParsedExtension::AuthorityKeyIdentifier(id) => {
                aki = id.key_identifier.as_ref().map(|k| k.0.to_vec());
            }
            ParsedExtension::SubjectAlternativeName(san) => {
                for name in &san.general_names {
                    if let x509_parser::extensions::GeneralName::DNSName(dns) = name {
                        names.push((*dns).to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    let serial = cert.tbs_certificate.raw_serial().to_vec();
    let ari_id = aki.map(|aki| format!("{}.{}", b64url(aki), b64url(serial)));
    Ok(Leaf {
        der: der.clone(),
        not_after,
        ari_id,
        names,
    })
}
