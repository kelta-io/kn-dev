//! Generates the Keycloak realm import and the SP config from one scenario table, so the
//! IdP client and the SP registration can never disagree.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const REALM: &str = "kn-spike";
pub const T1: &str = "00000000-0000-4000-8000-0000000000a1";
pub const T2: &str = "00000000-0000-4000-8000-0000000000a2";
pub const MOCK_ENTITY: &str = "urn:example:spike-f:mock-idp";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    MetadataUrl,
    MetadataFile,
    InlineAB,
    InlineA,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Enc {
    Off,
    /// aes128-gcm + rsa-oaep-mgf1p (SHA-1): what samael implements.
    Supported,
    /// Keycloak's defaults.
    Defaults,
}

pub struct Scenario {
    pub key: &'static str,
    pub provider_id: &'static str,
    pub sign_response: bool,
    pub sign_assertion: bool,
    pub enc: Enc,
    /// Keycloak `saml_name_id_format`: email | persistent | username (= unspecified)
    pub kc_name_id: &'static str,
    pub sp_name_id: Option<&'static str>,
    pub idp_init_name: Option<&'static str>,
    pub allow_idp_initiated: bool,
    pub source: Source,
}

pub const NAMEID_EMAIL: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress";
pub const NAMEID_PERSISTENT: &str = "urn:oasis:names:tc:SAML:2.0:nameid-format:persistent";
pub const NAMEID_UNSPECIFIED: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified";

const fn sc(key: &'static str, provider_id: &'static str) -> Scenario {
    Scenario {
        key,
        provider_id,
        sign_response: true,
        sign_assertion: true,
        enc: Enc::Off,
        kc_name_id: "email",
        sp_name_id: Some(NAMEID_EMAIL),
        idp_init_name: None,
        allow_idp_initiated: false,
        source: Source::MetadataUrl,
    }
}

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario { idp_init_name: Some("kn-main"), allow_idp_initiated: true, ..sc("main", "10000000-0000-4000-8000-000000000001") },
        Scenario { idp_init_name: Some("kn-noidp"), source: Source::InlineAB, ..sc("noidp", "10000000-0000-4000-8000-000000000002") },
        Scenario { enc: Enc::Supported, ..sc("enc", "10000000-0000-4000-8000-000000000003") },
        Scenario { enc: Enc::Defaults, ..sc("encdef", "10000000-0000-4000-8000-000000000004") },
        Scenario { enc: Enc::Supported, sign_response: false, ..sc("encaonly", "10000000-0000-4000-8000-000000000005") },
        Scenario { sign_response: false, ..sc("aonly", "10000000-0000-4000-8000-000000000006") },
        Scenario { sign_assertion: false, ..sc("ronly", "10000000-0000-4000-8000-000000000007") },
        Scenario { kc_name_id: "persistent", sp_name_id: Some(NAMEID_PERSISTENT), ..sc("persistent", "10000000-0000-4000-8000-000000000008") },
        Scenario { kc_name_id: "username", sp_name_id: Some(NAMEID_UNSPECIFIED), ..sc("unspec", "10000000-0000-4000-8000-000000000009") },
        Scenario { source: Source::MetadataFile, ..sc("xml", "10000000-0000-4000-8000-00000000000a") },
        Scenario { source: Source::InlineA, ..sc("pinned", "10000000-0000-4000-8000-00000000000b") },
    ]
}

pub const MOCK_PROVIDER_ID: &str = "20000000-0000-4000-8000-000000000001";

#[derive(Serialize, Deserialize, Clone)]
pub struct RunEnv {
    pub sp_base: String,
    pub kc_base: String,
    pub kc_admin_user: String,
    pub kc_admin_password: String,
    pub user_password: String,
    pub tmp: PathBuf,
    pub out: PathBuf,
}

impl RunEnv {
    pub fn reg(&self, key: &str) -> String {
        if key == "mock" {
            return format!("{T2}:{MOCK_PROVIDER_ID}");
        }
        let s = scenarios().into_iter().find(|s| s.key == key).expect("scenario");
        format!("{T1}:{}", s.provider_id)
    }
    pub fn entity(&self, key: &str) -> String {
        format!("{}/saml2/service-provider-metadata/{}", self.sp_base, self.reg(key))
    }
    pub fn acs(&self, key: &str) -> String {
        format!("{}/login/saml2/sso/{}", self.sp_base, self.reg(key))
    }
    pub fn kc_realm(&self) -> String {
        format!("{}/realms/{REALM}", self.kc_base)
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// base64 DER body of a PEM certificate (Keycloak's attribute format).
fn pem_body(pem: &str) -> String {
    pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>()
}

fn mapper(name: &str, user_attr: &str) -> Value {
    json!({"name": name, "protocol": "saml", "protocolMapper": "saml-user-property-mapper",
           "config": {"user.attribute": user_attr, "attribute.name": name, "friendly.name": name, "attribute.nameformat": "Basic"}})
}

fn kc_client(env: &RunEnv, s: &Scenario, sp_sign_cert: &str, sp_enc_cert: &str) -> Value {
    let reg = format!("{T1}:{}", s.provider_id);
    let acs = format!("{}/login/saml2/sso/{reg}", env.sp_base);
    let slo = format!("{}/logout/saml2/slo/{reg}", env.sp_base);
    let mut attrs = json!({
        "saml.server.signature": s.sign_response.to_string(),
        "saml.assertion.signature": s.sign_assertion.to_string(),
        "saml.signature.algorithm": "RSA_SHA256",
        "saml_signature_canonicalization_method": "http://www.w3.org/2001/10/xml-exc-c14n#",
        "saml.client.signature": "true",
        "saml.signing.certificate": pem_body(sp_sign_cert),
        "saml.encrypt": (s.enc != Enc::Off).to_string(),
        "saml.force.post.binding": "false",
        "saml_force_name_id_format": "true",
        "saml_name_id_format": s.kc_name_id,
        "saml.authnstatement": "true",
        "saml.server.signature.keyinfo.ext": "false",
        "saml_assertion_consumer_url_post": acs,
        "saml_single_logout_service_url_redirect": slo,
    });
    let a = attrs.as_object_mut().expect("object");
    if s.enc != Enc::Off {
        a.insert("saml.encryption.certificate".into(), json!(pem_body(sp_enc_cert)));
    }
    if s.enc == Enc::Supported {
        a.insert("saml.encryption.algorithm".into(), json!("http://www.w3.org/2009/xmlenc11#aes128-gcm"));
        a.insert("saml.encryption.keyAlgorithm".into(), json!("http://www.w3.org/2001/04/xmlenc#rsa-oaep-mgf1p"));
        a.insert("saml.encryption.digestMethod".into(), json!("http://www.w3.org/2000/09/xmldsig#sha1"));
    }
    if let Some(n) = s.idp_init_name {
        a.insert("saml_idp_initiated_sso_url_name".into(), json!(n));
    }
    json!({
        "clientId": format!("{}/saml2/service-provider-metadata/{reg}", env.sp_base),
        "name": format!("spike-f {}", s.key),
        "protocol": "saml",
        "enabled": true,
        "frontchannelLogout": true,
        "redirectUris": [acs, slo],
        "attributes": attrs,
        "protocolMappers": [
            mapper("email", "email"),
            mapper("firstName", "firstName"),
            mapper("lastName", "lastName"),
            {"name": "groups", "protocol": "saml", "protocolMapper": "saml-group-membership-mapper",
             "config": {"attribute.name": "groups", "friendly.name": "groups", "full.path": "false", "single": "false", "attribute.nameformat": "Basic"}}
        ]
    })
}

fn kc_key(name: &str, priority: u32, key: &str, cert: &str) -> Value {
    json!({"name": name, "providerId": "rsa", "subComponents": {},
           "config": {"priority": [priority.to_string()], "enabled": ["true"], "active": ["true"],
                      "algorithm": ["RS256"], "privateKey": [key], "certificate": [cert]}})
}

fn user(name: &str, email: &str, first: &str, last: &str, groups: &[&str], pw: &str) -> Value {
    json!({"username": name, "email": email, "firstName": first, "lastName": last, "enabled": true,
           "emailVerified": true, "groups": groups,
           "credentials": [{"type": "password", "value": pw, "temporary": false}]})
}

pub fn generate(env: &RunEnv, sp_listen: &str) {
    let k = env.tmp.join("keys");
    let sp_sign_cert = read(&k.join("sp-sign.crt.pem"));
    let sp_enc_cert = read(&k.join("sp-enc.crt.pem"));
    let kc_a_cert = read(&k.join("kc-a.crt.pem"));
    let kc_b_cert = read(&k.join("kc-b.crt.pem"));
    let realm = json!({
        "realm": REALM, "enabled": true, "sslRequired": "none",
        "groups": [{"name": "engineering"}, {"name": "admins"}],
        "users": [
            user("alice", "alice@example.test", "Alice", "Example", &["/engineering", "/admins"], &env.user_password),
            user("bob", "bob@example.test", "Bob", "Example", &["/engineering"], &env.user_password),
        ],
        "components": {"org.keycloak.keys.KeyProvider": [
            kc_key("kn-key-a", 200, &read(&k.join("kc-a.key.pem")), &kc_a_cert),
            kc_key("kn-key-b", 100, &read(&k.join("kc-b.key.pem")), &kc_b_cert),
        ]},
        "clients": scenarios().iter().map(|s| kc_client(env, s, &sp_sign_cert, &sp_enc_cert)).collect::<Vec<_>>(),
    });
    std::fs::create_dir_all(env.tmp.join("kc-import")).expect("mkdir");
    std::fs::write(env.tmp.join("kc-import/realm.json"), serde_json::to_vec_pretty(&realm).expect("json")).expect("write");

    let abs = |p: &str| std::fs::canonicalize(k.join(p)).expect("canonicalize").display().to_string();
    let realm_base = env.kc_realm();
    let mut providers: Vec<Value> = scenarios()
        .iter()
        .map(|s| {
            let mut p = json!({
                "tenant_id": T1, "provider_id": s.provider_id, "name": format!("Keycloak {}", s.key),
                "registration_id": s.key, "name_id_format": s.sp_name_id,
                "email_attribute": "email", "groups_attribute": "groups",
                "allow_idp_initiated": s.allow_idp_initiated,
                "want_encrypted_assertions": s.enc != Enc::Off,
            });
            let o = p.as_object_mut().expect("object");
            match s.source {
                Source::MetadataUrl => {
                    o.insert("idp_metadata_url".into(), json!(format!("{realm_base}/protocol/saml/descriptor")));
                }
                Source::MetadataFile => {
                    let f = std::path::absolute(env.tmp.join("kc-idp-metadata.xml")).expect("abs");
                    o.insert("idp_metadata_file".into(), json!(f.display().to_string()));
                }
                Source::InlineAB | Source::InlineA => {
                    o.insert("idp_entity_id".into(), json!(realm_base.clone()));
                    o.insert("sso_url".into(), json!(format!("{realm_base}/protocol/saml")));
                    o.insert("slo_url".into(), json!(format!("{realm_base}/protocol/saml")));
                    let certs = if s.source == Source::InlineAB { vec![kc_a_cert.clone(), kc_b_cert.clone()] } else { vec![kc_a_cert.clone()] };
                    o.insert("idp_certificates".into(), json!(certs));
                }
            }
            p
        })
        .collect();
    providers.push(json!({
        "tenant_id": T2, "provider_id": MOCK_PROVIDER_ID, "name": "Mock IdP", "registration_id": "mock",
        "idp_entity_id": MOCK_ENTITY, "sso_url": "http://127.0.0.1:9/sso",
        "idp_certificates": [read(&k.join("mock.crt.pem"))],
        "allow_idp_initiated": true, "clock_skew_seconds": 120, "max_issue_delay_seconds": 90,
    }));
    let sp = json!({
        "listen": sp_listen, "base_url": env.sp_base,
        "sp_signing_cert_pem": abs("sp-sign.crt.pem"), "sp_signing_key_pem": abs("sp-sign.key.pem"),
        "sp_encryption_cert_pem": abs("sp-enc.crt.pem"), "sp_encryption_key_pem": abs("sp-enc.key.pem"),
        "providers": providers,
    });
    std::fs::write(env.tmp.join("sp-config.json"), serde_json::to_vec_pretty(&sp).expect("json")).expect("write");
}
