//! The relay's TLS trust: kn-egress's `Roots`, the webpki roots plus the optional bootstrap file
//! `KN_TLS_EXTRA_CA_FILE` (kn-dev spec p3/05 C14), read once at startup (rule 6). No setting
//! skips certificate or hostname verification.
pub use kn_egress::{Roots, RootsError};
use lettre::transport::smtp::client::{Certificate, CertificateStore, TlsParameters};

/// Verified TLS parameters for `host`: lettre's webpki roots plus `roots`' extra certificates,
/// hostname verification, rustls.
pub fn parameters(
    roots: &Roots,
    host: &str,
) -> Result<TlsParameters, lettre::transport::smtp::Error> {
    let mut builder =
        TlsParameters::builder(host.to_owned()).certificate_store(CertificateStore::WebpkiRoots);
    for der in roots.extra() {
        builder = builder.add_root_certificate(Certificate::from_der(der.as_ref().to_vec())?);
    }
    builder.build_rustls()
}

/// The roots of the bootstrap file at `path`, when set. A bad file refuses startup with a static
/// problem: the error names neither the path nor its content.
pub fn from_file(path: Option<&std::path::Path>) -> Result<Roots, &'static str> {
    let roots = Roots::from_file(path).map_err(|error| match error {
        RootsError::Read { .. } => "cannot be read",
        RootsError::Invalid { .. } => "holds no usable CA certificate",
    })?;
    parameters(&roots, "localhost").map_err(|_| "holds no usable CA certificate")?;
    Ok(roots)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::path::Path;
    const CA: &[u8] = include_bytes!("../tests/fixtures/ca.test-only.pem");
    const LEAF_KEY: &[u8] = include_bytes!("../tests/fixtures/localhost-key.test-only.pem");

    #[test]
    fn the_extra_file_adds_its_certificates_and_a_bad_one_refuses() {
        assert!(Roots::webpki().extra().is_empty());
        let roots = Roots::with_extra_pem(CA).unwrap();
        assert_eq!(roots.extra().len(), 1);
        assert!(parameters(&roots, "localhost").is_ok());
        assert!(Roots::with_extra_pem(b"not a pem").is_err());
        assert!(Roots::with_extra_pem(LEAF_KEY).is_err());
        assert_eq!(
            from_file(Some(Path::new("/nonexistent/kn-notify-ca.pem"))).err(),
            Some("cannot be read")
        );
        assert!(from_file(None).unwrap().extra().is_empty());
    }
}
