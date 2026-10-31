//! Resolves a provider config into what samael needs: the IdP `EntityDescriptor`
//! (imported from metadata, or built from today's inline columns) plus endpoints and certs.

use crate::config::ProviderConfig;
use crate::keys::cert_pem_to_der;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use samael::crypto::CertificateDer;
use samael::key_info::{KeyInfo, X509Data};
use samael::metadata::{
    Endpoint, EntityDescriptor, HTTP_POST_BINDING, HTTP_REDIRECT_BINDING, IdpSsoDescriptor,
    KeyDescriptor,
};
use std::time::Duration;

pub struct ResolvedProvider {
    pub cfg: ProviderConfig,
    pub reg: String,
    pub idp_entity_id: String,
    pub idp_metadata: EntityDescriptor,
    pub sso_redirect: Option<String>,
    pub sso_post: Option<String>,
    pub slo_redirect: Option<String>,
    pub slo_post: Option<String>,
    pub signing_certs: Vec<CertificateDer>,
    /// Where the IdP came from, for the report.
    pub source: String,
}

fn endpoint(eps: &[Endpoint], binding: &str) -> Option<String> {
    eps.iter().find(|e| e.binding == binding).map(|e| e.location.clone())
}

fn certs_of(desc: &IdpSsoDescriptor) -> Result<Vec<CertificateDer>, String> {
    let mut signing = Vec::new();
    let mut unspecified = Vec::new();
    for kd in &desc.key_descriptors {
        let target = match kd.key_use.as_deref() {
            Some("signing") => &mut signing,
            None | Some("") => &mut unspecified,
            _ => continue,
        };
        for c in kd.key_info.x509_data.iter().flat_map(|x| x.certificates.iter()) {
            let der = STANDARD
                .decode(c.split_whitespace().collect::<String>())
                .map_err(|e| format!("metadata cert base64: {e}"))?;
            target.push(CertificateDer::from(der));
        }
    }
    Ok(if signing.is_empty() { unspecified } else { signing })
}

pub fn parse_metadata(xml: &str) -> Result<EntityDescriptor, String> {
    crate::xml::peek(xml)?; // refuses a DOCTYPE before samael's parser sees the document
    xml.parse::<EntityDescriptor>().map_err(|e| format!("IdP metadata: {e}"))
}

pub async fn resolve(cfg: &ProviderConfig, http: &reqwest::Client) -> Result<ResolvedProvider, String> {
    let reg = cfg.registration_key();
    let (md, source) = if let Some(url) = &cfg.idp_metadata_url {
        let resp = http
            .get(url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| format!("fetch metadata {url}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("fetch metadata {url}: HTTP {}", resp.status()));
        }
        let body = resp.text().await.map_err(|e| e.to_string())?;
        (parse_metadata(&body)?, format!("metadata-url {url}"))
    } else if let Some(path) = &cfg.idp_metadata_file {
        let body = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        (parse_metadata(&body)?, format!("metadata-file {}", path.display()))
    } else {
        (inline_descriptor(cfg)?, "inline columns".to_string())
    };

    let desc = md
        .idp_sso_descriptors
        .as_ref()
        .and_then(|d| d.first())
        .ok_or("IdP metadata has no IDPSSODescriptor")?
        .clone();
    let idp_entity_id = md.entity_id.clone().ok_or("IdP metadata has no entityID")?;
    let mut signing_certs = certs_of(&desc)?;
    // Extra pinned certs from config are added to what metadata says (rollover overlap).
    if cfg.idp_metadata_url.is_some() || cfg.idp_metadata_file.is_some() {
        for pem in &cfg.idp_certificates {
            signing_certs.push(cert_pem_to_der(pem)?);
        }
    }
    // samael verifies nothing when the IdP has no signing certs: refuse such a provider.
    if signing_certs.is_empty() {
        return Err(format!("provider {reg} has no IdP signing certificate"));
    }
    Ok(ResolvedProvider {
        reg,
        idp_entity_id,
        sso_redirect: endpoint(&desc.single_sign_on_services, HTTP_REDIRECT_BINDING),
        sso_post: endpoint(&desc.single_sign_on_services, HTTP_POST_BINDING),
        slo_redirect: endpoint(&desc.single_logout_services, HTTP_REDIRECT_BINDING),
        slo_post: endpoint(&desc.single_logout_services, HTTP_POST_BINDING),
        signing_certs,
        idp_metadata: md,
        cfg: cfg.clone(),
        source,
    })
}

/// Today's shape: entity id + SSO URL + optional SLO URL + PEM certificate(s).
fn inline_descriptor(cfg: &ProviderConfig) -> Result<EntityDescriptor, String> {
    let entity_id = cfg.idp_entity_id.clone().ok_or("idp_entity_id missing")?;
    let sso = cfg.sso_url.clone().ok_or("sso_url missing")?;
    let mut key_descriptors = Vec::new();
    for pem in &cfg.idp_certificates {
        let der = cert_pem_to_der(pem)?;
        key_descriptors.push(KeyDescriptor {
            key_use: Some("signing".into()),
            key_info: KeyInfo {
                id: None,
                x509_data: Some(X509Data { certificates: vec![STANDARD.encode(der.der_data())] }),
            },
            encryption_methods: None,
        });
    }
    let mut sso_services = vec![Endpoint { binding: HTTP_REDIRECT_BINDING.into(), location: sso.clone(), response_location: None }];
    sso_services.push(Endpoint { binding: HTTP_POST_BINDING.into(), location: sso, response_location: None });
    let slo_services = cfg
        .slo_url
        .iter()
        .flat_map(|u| {
            [HTTP_REDIRECT_BINDING, HTTP_POST_BINDING]
                .map(|b| Endpoint { binding: b.into(), location: u.clone(), response_location: None })
        })
        .collect();
    Ok(EntityDescriptor {
        entity_id: Some(entity_id),
        // samael's IdpSsoDescriptor has no Default impl: every field is spelled out.
        idp_sso_descriptors: Some(vec![IdpSsoDescriptor {
            id: None,
            valid_until: None,
            cache_duration: None,
            protocol_support_enumeration: Some("urn:oasis:names:tc:SAML:2.0:protocol".into()),
            error_url: None,
            signature: None,
            key_descriptors,
            organization: None,
            contact_people: vec![],
            artifact_resolution_service: vec![],
            single_logout_services: slo_services,
            manage_name_id_services: vec![],
            name_id_formats: vec![],
            want_authn_requests_signed: None,
            single_sign_on_services: sso_services,
            name_id_mapping_services: vec![],
            assertion_id_request_services: vec![],
            attribute_profiles: vec![],
            attributes: vec![],
        }]),
        ..EntityDescriptor::default()
    })
}
