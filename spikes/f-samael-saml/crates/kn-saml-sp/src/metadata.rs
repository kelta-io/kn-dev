//! SP metadata export. Built from samael's metadata types by hand: samael's own
//! `ServiceProvider::metadata()` hardcodes `AuthnRequestsSigned="false"`, marks the
//! encryption key `use="signing"`, offers only one certificate for both uses, offers only
//! the SLO POST binding and adds a 48 h `validUntil`.

use crate::keys::SpKeys;
use crate::provider::ResolvedProvider;
use crate::urls::SpUrls;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use samael::key_info::{KeyInfo, X509Data};
use samael::metadata::{
    EncryptionMethod, Endpoint, EntityDescriptor, HTTP_POST_BINDING, HTTP_REDIRECT_BINDING, IndexedEndpoint,
    KeyDescriptor, SpSsoDescriptor,
};
use samael::traits::ToXml;

fn key(use_: &str, der: &[u8], methods: Option<Vec<EncryptionMethod>>) -> KeyDescriptor {
    KeyDescriptor {
        key_use: Some(use_.into()),
        key_info: KeyInfo { id: None, x509_data: Some(X509Data { certificates: vec![STANDARD.encode(der)] }) },
        encryption_methods: methods,
    }
}

pub fn sp_metadata_xml(p: &ResolvedProvider, keys: &SpKeys, urls: &SpUrls) -> Result<String, String> {
    let slo = urls.slo(&p.reg);
    let methods = [
        "http://www.w3.org/2009/xmlenc11#aes128-gcm",
        "http://www.w3.org/2001/04/xmlenc#aes128-cbc",
        "http://www.w3.org/2001/04/xmlenc#rsa-oaep-mgf1p",
    ]
    .iter()
    .map(|a| EncryptionMethod { algorithm: (*a).into() })
    .collect();
    let sp = SpSsoDescriptor {
        protocol_support_enumeration: Some("urn:oasis:names:tc:SAML:2.0:protocol".into()),
        authn_requests_signed: Some(p.cfg.sign_authn_requests),
        want_assertions_signed: Some(true),
        key_descriptors: Some(vec![
            key("signing", keys.signing_cert.der_data(), None),
            key("encryption", keys.encryption_cert.der_data(), Some(methods)),
        ]),
        single_logout_services: Some(vec![
            Endpoint { binding: HTTP_REDIRECT_BINDING.into(), location: slo.clone(), response_location: None },
            Endpoint { binding: HTTP_POST_BINDING.into(), location: slo, response_location: None },
        ]),
        name_id_formats: p.cfg.name_id_format.clone().map(|f| vec![f]),
        assertion_consumer_services: vec![IndexedEndpoint {
            binding: HTTP_POST_BINDING.into(),
            location: urls.acs(&p.reg),
            response_location: None,
            index: 0,
            is_default: Some(true),
        }],
        ..SpSsoDescriptor::default()
    };
    let ed = EntityDescriptor {
        entity_id: Some(urls.entity_id(&p.reg)),
        sp_sso_descriptors: Some(vec![sp]),
        ..EntityDescriptor::default()
    };
    ed.to_string().map_err(|e| e.to_string())
}
