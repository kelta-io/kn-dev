//! Mock IdP for ordinary validation checks (times, audience, recipient, destination,
//! issuer, missing signature). Responses are built from samael's own schema types and
//! signed with samael's signer, using a key the SP trusts for the `mock` registration.

use crate::setup::{MOCK_ENTITY, RunEnv};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{Duration, Utc};
use samael::attribute::{Attribute, AttributeValue};
use samael::crypto::{CertificateDer, Crypto, CryptoProvider};
use samael::schema::{
    Assertion, AttributeStatement, AudienceRestriction, AuthnContext, AuthnContextClassRef, AuthnStatement, Conditions,
    Issuer, Response, Status, StatusCode, Subject, SubjectConfirmation, SubjectConfirmationData, SubjectNameID,
};
use samael::signature::Signature;
use samael::traits::ToXml;

pub struct Mock {
    pub audience: String,
    pub recipient: String,
    pub destination: String,
    pub issuer: String,
    pub issue_offset: i64,
    pub not_before_offset: i64,
    pub not_on_or_after_offset: i64,
    pub sign: bool,
}

impl Mock {
    pub fn baseline(env: &RunEnv) -> Self {
        Self {
            audience: env.entity("mock"),
            recipient: env.acs("mock"),
            destination: env.acs("mock"),
            issuer: MOCK_ENTITY.into(),
            issue_offset: 0,
            not_before_offset: -5,
            not_on_or_after_offset: 300,
            sign: true,
        }
    }
}

fn rand_id() -> String {
    let b: [u8; 16] = rand::random();
    format!("_m{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

pub fn response_b64(env: &RunEnv, m: &Mock) -> Result<String, String> {
    let keys = env.tmp.join("keys");
    let key_pem = std::fs::read(keys.join("mock.key.pem")).map_err(|e| e.to_string())?;
    let cert_pem = std::fs::read(keys.join("mock.crt.pem")).map_err(|e| e.to_string())?;
    let key = openssl::pkey::PKey::private_key_from_pem(&key_pem).map_err(|e| e.to_string())?;
    let key_der = key.rsa().and_then(|r| r.private_key_to_der()).map_err(|e| e.to_string())?;
    let cert = openssl::x509::X509::from_pem(&cert_pem).map_err(|e| e.to_string())?;
    let cert_der = CertificateDer::from(cert.to_der().map_err(|e| e.to_string())?);

    let now = Utc::now();
    let t = |o: i64| now + Duration::seconds(o);
    let issuer = Issuer { value: Some(m.issuer.clone()), ..Default::default() };
    let rid = rand_id();
    let aid = rand_id();
    let assertion = Assertion {
        id: aid.clone(),
        issue_instant: t(m.issue_offset),
        version: "2.0".into(),
        issuer: issuer.clone(),
        signature: None,
        subject: Some(Subject {
            name_id: Some(SubjectNameID {
                format: Some("urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress".into()),
                value: "carol@example.test".into(),
            }),
            subject_confirmations: Some(vec![SubjectConfirmation {
                method: Some("urn:oasis:names:tc:SAML:2.0:cm:bearer".into()),
                name_id: None,
                subject_confirmation_data: Some(SubjectConfirmationData {
                    not_before: None,
                    not_on_or_after: Some(t(m.not_on_or_after_offset)),
                    recipient: Some(m.recipient.clone()),
                    in_response_to: None,
                    address: None,
                    content: None,
                }),
            }]),
        }),
        conditions: Some(Conditions {
            not_before: Some(t(m.not_before_offset)),
            not_on_or_after: Some(t(m.not_on_or_after_offset)),
            audience_restrictions: Some(vec![AudienceRestriction { audience: vec![m.audience.clone()] }]),
            one_time_use: None,
            proxy_restriction: None,
        }),
        authn_statements: Some(vec![AuthnStatement {
            authn_instant: Some(now),
            session_index: Some(aid.clone()),
            session_not_on_or_after: None,
            subject_locality: None,
            authn_context: Some(AuthnContext {
                value: Some(AuthnContextClassRef {
                    value: Some("urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport".into()),
                }),
            }),
        }]),
        attribute_statements: Some(vec![AttributeStatement {
            attributes: vec![Attribute {
                friendly_name: None,
                name: Some("email".into()),
                name_format: None,
                values: vec![AttributeValue { attribute_type: Some("xs:string".into()), value: Some("carol@example.test".into()) }],
            }],
        }]),
    };
    let response = Response {
        id: rid.clone(),
        in_response_to: None,
        version: "2.0".into(),
        issue_instant: t(m.issue_offset),
        destination: Some(m.destination.clone()),
        consent: None,
        issuer: Some(issuer),
        signature: m.sign.then(|| {
            let mut s = Signature::template(&rid, &cert_der);
            s.signed_info.reference[0].digest_method.algorithm = samael::signature::DigestAlgorithm::Sha256;
            s
        }),
        status: Some(Status {
            status_code: StatusCode { value: Some("urn:oasis:names:tc:SAML:2.0:status:Success".into()) },
            status_message: None,
            status_detail: None,
        }),
        encrypted_assertion: None,
        assertion: Some(assertion),
    };
    let xml = response.to_string().map_err(|e| e.to_string())?;
    let out = if m.sign { Crypto::sign_xml(xml, &key_der).map_err(|e| e.to_string())? } else { xml };
    Ok(STANDARD.encode(out))
}
