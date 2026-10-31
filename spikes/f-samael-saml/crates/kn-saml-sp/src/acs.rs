//! Assertion consumer: wraps `samael::ServiceProvider::parse_xml_response` with the policy
//! samael leaves to the caller (solicited vs unsolicited, request binding, replay, encryption
//! requirement, error codes).

use crate::keys::SpKeys;
use crate::provider::ResolvedProvider;
use crate::urls::SpUrls;
use chrono::{DateTime, Duration, Utc};
use samael::crypto::AllowedSignatureAlgorithm;
use samael::schema::Assertion;
use samael::service_provider::{Error as SpError, ServiceProvider};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcsError {
    pub code: &'static str,
    pub detail: String,
}

impl AcsError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedLogin {
    pub in_response_to: Option<String>,
    pub assertion_id: String,
    pub name_id: String,
    pub name_id_format: Option<String>,
    pub session_index: Option<String>,
    /// (attribute name, friendly name, values)
    pub attributes: Vec<(String, Option<String>, Vec<String>)>,
    /// Replay-cache expiry: latest NotOnOrAfter + skew.
    pub replay_until: DateTime<Utc>,
    pub encrypted: bool,
}

pub fn build_sp(p: &ResolvedProvider, keys: &SpKeys, urls: &SpUrls, allow_unsolicited: bool) -> ServiceProvider {
    ServiceProvider {
        entity_id: Some(urls.entity_id(&p.reg)),
        key: Some(keys.encryption_key.clone()),
        certificate: Some(keys.signing_cert.clone()),
        metadata_url: Some(urls.metadata(&p.reg)),
        acs_url: Some(urls.acs(&p.reg)),
        slo_url: Some(urls.slo(&p.reg)),
        idp_metadata: p.idp_metadata.clone(),
        authn_name_id_format: p.cfg.name_id_format.clone(),
        allow_idp_initiated: allow_unsolicited,
        max_issue_delay: Duration::seconds(p.cfg.max_issue_delay_seconds),
        max_clock_skew: Duration::seconds(p.cfg.clock_skew_seconds),
        allowed_signature_algorithms: Some(vec![
            AllowedSignatureAlgorithm::RsaSha256,
            AllowedSignatureAlgorithm::RsaSha384,
            AllowedSignatureAlgorithm::RsaSha512,
        ]),
        ..ServiceProvider::default()
    }
}

fn map_sp_error(e: &SpError) -> &'static str {
    match e {
        SpError::FailedToValidateSignature => "saml_signature_invalid",
        SpError::ResponseInResponseToInvalid { .. } | SpError::AssertionInResponseToInvalid { .. } => {
            "saml_in_response_to_invalid"
        }
        SpError::AssertionConditionAudienceRestrictionFailed { .. } => "saml_audience_mismatch",
        SpError::AssertionRecipientMismatch { .. } => "saml_recipient_mismatch",
        SpError::DestinationValidationError { .. } => "saml_destination_mismatch",
        SpError::AssertionExpired { .. } | SpError::ResponseExpired { .. } => "saml_issue_instant_too_old",
        SpError::AssertionConditionExpired { .. } | SpError::AssertionSubjectConfirmationExpired { .. } => {
            "saml_expired"
        }
        SpError::AssertionConditionExpiredBefore { .. }
        | SpError::AssertionSubjectConfirmationExpiredBefore { .. } => "saml_not_yet_valid",
        SpError::AssertionIssuerMismatch { .. } | SpError::ResponseIssuerMismatch { .. } => "saml_issuer_mismatch",
        SpError::ResponseBadStatusCode { .. } => "saml_status_not_success",
        SpError::AssertionBearerSubjectConfirmationMissing | SpError::AssertionSubjectConfirmationMissing => {
            "saml_subject_confirmation_missing"
        }
        SpError::MissingPrivateKeySP
        | SpError::MissingEncryptedKeyInfo
        | SpError::MissingEncryptedValueInfo
        | SpError::EncryptedAssertionKeyMethodUnsupported { .. }
        | SpError::EncryptedAssertionValueMethodUnsupported { .. }
        | SpError::EncryptedAssertionInvalid
        | SpError::FailedToDecryptAssertion => "saml_decrypt_failed",
        _ => "saml_invalid_response",
    }
}

/// `pending_ids`: AuthnRequest ids this browser started for this registration (from the
/// request store, already filtered by the browser-binding cookie).
pub fn validate(
    p: &ResolvedProvider,
    keys: &SpKeys,
    urls: &SpUrls,
    saml_response_b64: &str,
    pending_ids: &[String],
) -> Result<ValidatedLogin, AcsError> {
    let xml = crate::xml::decode_b64(saml_response_b64).map_err(|e| AcsError::new("saml_bad_encoding", e))?;
    let peek = crate::xml::peek(&xml).map_err(|e| AcsError::new("saml_malformed", e))?;
    if peek.root_local != "Response" {
        return Err(AcsError::new("saml_malformed", format!("root is {}", peek.root_local)));
    }
    let encrypted = peek.local_names.iter().any(|n| n == "EncryptedAssertion");
    if p.cfg.want_encrypted_assertions && !encrypted {
        return Err(AcsError::new("saml_plaintext_assertion", "provider requires encrypted assertions"));
    }
    // samael has one switch that turns every InResponseTo check off. Use it only when the
    // response claims to be unsolicited (no InResponseTo) and the tenant allows that; a
    // response that names a request must match one this browser started.
    let solicited = peek.root_attrs.contains_key("InResponseTo");
    if !solicited && !p.cfg.allow_idp_initiated {
        return Err(AcsError::new("saml_unsolicited_not_allowed", "IdP-initiated SSO is off for this provider"));
    }
    if solicited && pending_ids.is_empty() {
        return Err(AcsError::new("saml_no_matching_request", "no pending AuthnRequest in this browser"));
    }
    let sp = build_sp(p, keys, urls, !solicited);
    let ids: Vec<&str> = pending_ids.iter().map(String::as_str).collect();
    let assertion: Assertion = sp
        .parse_xml_response(&xml, if solicited { Some(&ids) } else { None })
        .map_err(|e| {
            let mut detail = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                detail.push_str(&format!(": {s}"));
                src = s.source();
            }
            let code = match (&e, encrypted) {
                (SpError::CryptoProviderError(_), true) => "saml_decrypt_failed",
                _ => map_sp_error(&e),
            };
            AcsError::new(code, detail)
        })?;

    // samael checks the Response's InResponseTo only on its own reduced copy; read the
    // verified value back from the assertion's SubjectConfirmationData.
    let in_response_to = assertion
        .subject
        .as_ref()
        .and_then(|s| s.subject_confirmations.as_ref())
        .and_then(|c| c.iter().find_map(|c| c.subject_confirmation_data.as_ref()?.in_response_to.clone()));
    if solicited && in_response_to.as_ref().is_none_or(|id| !pending_ids.contains(id)) {
        return Err(AcsError::new("saml_in_response_to_invalid", "assertion not bound to a pending request"));
    }

    let subject_name = assertion.subject.as_ref().and_then(|s| s.name_id.as_ref());
    let name_id = subject_name
        .map(|n| n.value.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AcsError::new("saml_no_name_id", "assertion has no NameID"))?;
    let name_id_format = subject_name.and_then(|n| n.format.clone());
    let session_index = assertion
        .authn_statements
        .as_ref()
        .and_then(|s| s.iter().find_map(|a| a.session_index.clone()));
    let mut attributes = Vec::new();
    for st in assertion.attribute_statements.iter().flatten() {
        for a in &st.attributes {
            let values = a.values.iter().filter_map(|v| v.value.clone()).collect();
            attributes.push((a.name.clone().unwrap_or_default(), a.friendly_name.clone(), values));
        }
    }
    let skew = Duration::seconds(p.cfg.clock_skew_seconds);
    let latest = assertion
        .subject
        .iter()
        .flat_map(|s| s.subject_confirmations.iter().flatten())
        .filter_map(|c| c.subject_confirmation_data.as_ref()?.not_on_or_after)
        .chain(assertion.conditions.as_ref().and_then(|c| c.not_on_or_after))
        .max()
        .unwrap_or_else(|| Utc::now() + Duration::minutes(10));
    Ok(ValidatedLogin {
        in_response_to,
        assertion_id: assertion.id.clone(),
        name_id,
        name_id_format,
        session_index,
        attributes,
        replay_until: latest + skew,
        encrypted,
    })
}
