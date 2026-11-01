//! Single Logout. samael has LogoutRequest/LogoutResponse structs and URL signing, but no
//! SLO processing. Its LogoutRequest writer also puts SessionIndex before NameID (schema
//! order is NameID, then SessionIndex), maps SessionIndex as an attribute when parsing, and
//! writes NameID text without escaping, so the spike writes both messages itself.

use crate::acs::AcsError;
use crate::xml::{deflate_b64, escape, inflate_b64, peek, random_id};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use openssl::pkey::{PKey, Private};
use samael::crypto::{AllowedSignatureAlgorithm, CertificateDer, Crypto, CryptoProvider, ReduceMode, UrlVerifier, sign_url};
use url::Url;

const SIG_RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
pub const STATUS_SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn logout_request_xml(
    sp_entity: &str,
    destination: &str,
    name_id: &str,
    name_id_format: Option<&str>,
    session_index: Option<&str>,
) -> (String, String) {
    let id = random_id();
    let fmt = name_id_format.map(|f| format!(r#" Format="{}""#, escape(f))).unwrap_or_default();
    let si = session_index
        .map(|s| format!("<samlp:SessionIndex>{}</samlp:SessionIndex>", escape(s)))
        .unwrap_or_default();
    let xml = format!(
        r#"<samlp:LogoutRequest xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="{id}" Version="2.0" IssueInstant="{}" Destination="{}"><saml:Issuer>{}</saml:Issuer><saml:NameID{fmt}>{}</saml:NameID>{si}</samlp:LogoutRequest>"#,
        now(),
        escape(destination),
        escape(sp_entity),
        escape(name_id)
    );
    (id, xml)
}

pub fn logout_response_xml(sp_entity: &str, destination: &str, in_response_to: &str, status: &str) -> String {
    format!(
        r#"<samlp:LogoutResponse xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="{}" Version="2.0" IssueInstant="{}" Destination="{}" InResponseTo="{}"><saml:Issuer>{}</saml:Issuer><samlp:Status><samlp:StatusCode Value="{}"/></samlp:Status></samlp:LogoutResponse>"#,
        random_id(),
        now(),
        escape(destination),
        escape(in_response_to),
        escape(sp_entity),
        escape(status)
    )
}

/// HTTP-Redirect binding with a query-string signature (samael's `sign_url`, RSA-SHA256).
pub fn signed_redirect(dest: &str, param: &str, xml: &str, relay_state: Option<&str>, key: &PKey<Private>) -> Result<Url, String> {
    let mut url = Url::parse(dest).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair(param, &deflate_b64(xml));
    if let Some(r) = relay_state.filter(|r| !r.is_empty()) {
        url.query_pairs_mut().append_pair("RelayState", r);
    }
    sign_url(url, key).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Request,
    Response,
}

impl Kind {
    pub fn param(self) -> &'static str {
        match self {
            Kind::Request => "SAMLRequest",
            Kind::Response => "SAMLResponse",
        }
    }
    fn root(self) -> &'static str {
        match self {
            Kind::Request => "LogoutRequest",
            Kind::Response => "LogoutResponse",
        }
    }
}

/// Verify an HTTP-Redirect message against the IdP certs; returns the inflated XML.
/// Pre-checks the parameters because samael's `UrlVerifier` indexes the query map (panics
/// on a missing `SigAlg` or `Signature`) and panics on a SigAlg it parses but does not
/// implement.
pub fn verify_redirect(raw_query: &str, certs: &[CertificateDer], kind: Kind) -> Result<String, AcsError> {
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(raw_query.as_bytes()).into_owned().collect();
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let msg = get(kind.param()).ok_or_else(|| AcsError::new("saml_malformed", "message parameter missing"))?;
    let sig_alg = get("SigAlg").ok_or_else(|| AcsError::new("saml_unsigned", "SigAlg missing"))?;
    get("Signature").ok_or_else(|| AcsError::new("saml_unsigned", "Signature missing"))?;
    if sig_alg != SIG_RSA_SHA256 {
        return Err(AcsError::new("saml_signature_invalid", format!("SigAlg {sig_alg} not allowed")));
    }
    let uri = format!("/slo?{raw_query}");
    let ok = certs.iter().any(|c| {
        UrlVerifier::from_x509(c)
            .and_then(|v| match kind {
                Kind::Request => v.verify_percent_encoded_request_uri_string(&uri),
                Kind::Response => v.verify_percent_encoded_response_uri_string(&uri),
            })
            .unwrap_or(false)
    });
    if !ok {
        return Err(AcsError::new("saml_signature_invalid", "redirect signature does not verify"));
    }
    let xml = inflate_b64(&msg).map_err(|e| AcsError::new("saml_bad_encoding", e))?;
    let p = peek(&xml).map_err(|e| AcsError::new("saml_malformed", e))?;
    if p.root_local != kind.root() {
        return Err(AcsError::new("saml_malformed", format!("root is {}", p.root_local)));
    }
    Ok(xml)
}

/// Verify an HTTP-POST message (enveloped XML signature) with samael's reduce-to-signed:
/// only signed content survives, and the signed root must be the expected message.
pub fn verify_post(b64: &str, certs: &[CertificateDer], kind: Kind) -> Result<String, AcsError> {
    let xml = crate::xml::decode_b64(b64).map_err(|e| AcsError::new("saml_bad_encoding", e))?;
    peek(&xml).map_err(|e| AcsError::new("saml_malformed", e))?;
    let reduced = Crypto::reduce_xml_to_signed_with_allowed_algorithms(
        &xml,
        certs,
        ReduceMode::default(),
        Some(&[AllowedSignatureAlgorithm::RsaSha256, AllowedSignatureAlgorithm::RsaSha512]),
    )
    .map_err(|e| AcsError::new("saml_signature_invalid", e.to_string()))?;
    let p = peek(&reduced).map_err(|e| AcsError::new("saml_malformed", e))?;
    if p.root_local != kind.root() {
        return Err(AcsError::new("saml_signature_invalid", format!("signed root is {}", p.root_local)));
    }
    Ok(reduced)
}

pub struct CommonChecks<'a> {
    pub idp_entity_id: &'a str,
    pub our_slo_url: &'a str,
    pub skew: Duration,
    pub max_age: Duration,
}

pub fn check_common(
    issuer: Option<&str>,
    destination: Option<&str>,
    issue_instant: Option<DateTime<Utc>>,
    c: &CommonChecks<'_>,
) -> Result<(), AcsError> {
    if issuer != Some(c.idp_entity_id) {
        return Err(AcsError::new("saml_issuer_mismatch", format!("{issuer:?}")));
    }
    if destination != Some(c.our_slo_url) {
        return Err(AcsError::new("saml_destination_mismatch", format!("{destination:?}")));
    }
    let ii = issue_instant.ok_or_else(|| AcsError::new("saml_malformed", "IssueInstant missing"))?;
    let now = Utc::now();
    if ii > now + c.skew || ii + c.max_age + c.skew < now {
        return Err(AcsError::new("saml_issue_instant_out_of_window", ii.to_rfc3339()));
    }
    Ok(())
}
