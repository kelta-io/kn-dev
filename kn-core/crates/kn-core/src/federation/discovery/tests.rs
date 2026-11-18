#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

const ISSUER: &str = "https://idp.example.com/realms/acme";

fn document() -> Map<String, Value> {
    let Value::Object(document) = json!({
        "issuer": ISSUER,
        "authorization_endpoint": "https://idp.example.com/realms/acme/auth",
        "token_endpoint": "https://idp.example.com/realms/acme/token",
        "jwks_uri": "https://idp.example.com/realms/acme/certs",
        "response_types_supported": ["code", "id_token"],
        "code_challenge_methods_supported": ["plain", "S256"],
        "id_token_signing_alg_values_supported": ["ES256", "HS256", "RS256"],
        "token_endpoint_auth_methods_supported": ["private_key_jwt", "client_secret_post", "client_secret_basic"],
        "authorization_response_iss_parameter_supported": true
    }) else {
        unreachable!()
    };
    document
}

fn with(name: &str, value: Value) -> Map<String, Value> {
    let mut document = document();
    document.insert(name.to_owned(), value);
    document
}

fn without(name: &str) -> Map<String, Value> {
    let mut document = document();
    document.remove(name);
    document
}

fn code(document: &Map<String, Value>) -> &'static str {
    judge(ISSUER, document).unwrap_err().code
}

#[test]
fn the_document_url_drops_one_trailing_slash() {
    assert_eq!(
        document_url(ISSUER).unwrap().as_str(),
        "https://idp.example.com/realms/acme/.well-known/openid-configuration"
    );
    assert_eq!(
        document_url("https://idp.example.com/").unwrap().as_str(),
        "https://idp.example.com/.well-known/openid-configuration"
    );
}

#[test]
fn a_good_document_is_judged_in_the_spec_order() {
    let discovered = judge(ISSUER, &document()).unwrap();
    assert_eq!(discovered.id_token_signing_algs, ["RS256", "ES256"]);
    assert_eq!(discovered.token_endpoint_auth_method, "client_secret_basic");
    assert!(discovered.iss_parameter_supported);
    assert_eq!(discovered.jwks_uri, "https://idp.example.com/realms/acme/certs");
    let attributes = discovered.attributes();
    assert_eq!(attributes["discoveryStatus"], "discovered");
    assert_eq!(attributes["discoveryError"], Value::Null);
}

#[test]
fn defaults_follow_oidc_discovery() {
    let mut document = without("token_endpoint_auth_methods_supported");
    document.remove("code_challenge_methods_supported");
    document.remove("authorization_response_iss_parameter_supported");
    let discovered = judge(ISSUER, &document).unwrap();
    assert_eq!(discovered.token_endpoint_auth_method, "client_secret_basic");
    assert!(!discovered.iss_parameter_supported);
    let post = judge(
        ISSUER,
        &with("token_endpoint_auth_methods_supported", json!(["client_secret_post"])),
    )
    .unwrap();
    assert_eq!(post.token_endpoint_auth_method, "client_secret_post");
}

#[test]
fn the_answer_is_a_200_json_object() {
    assert!(answer(StatusCode::OK, br#"{"issuer":"x"}"#).is_ok());
    let failure = |status, body: &[u8]| answer(status, body).unwrap_err();
    assert_eq!(failure(StatusCode::OK, b"[1]"), Failure::of("UNEXPECTED_ANSWER"));
    assert_eq!(failure(StatusCode::OK, b"not json"), Failure::of("UNEXPECTED_ANSWER"));
    assert_eq!(failure(StatusCode::FOUND, b"{}"), Failure::of("UNEXPECTED_ANSWER"));
    assert_eq!(failure(StatusCode::NOT_FOUND, b"{}"), Failure::of("UNEXPECTED_ANSWER"));
    assert_eq!(
        failure(StatusCode::SERVICE_UNAVAILABLE, b"{}"),
        Failure {
            code: "UNEXPECTED_ANSWER",
            retry: true
        }
    );
    assert!(Failure::fetch("UNREACHABLE").retry && Failure::fetch("TIMEOUT").retry);
    assert!(!Failure::fetch("TLS_FAILED").retry && !Failure::fetch("DESTINATION_BLOCKED").retry);
}

#[test]
fn each_check_has_its_code() {
    assert_eq!(code(&with("issuer", json!(format!("{ISSUER}/")))), "ISSUER_MISMATCH");
    assert_eq!(code(&without("issuer")), "ISSUER_MISMATCH");
    // The issuer check comes before the endpoints.
    let mut both = with("issuer", json!("https://other.example.com"));
    both.insert("jwks_uri".into(), json!("http://idp.example.com/certs"));
    assert_eq!(code(&both), "ISSUER_MISMATCH");
    for (name, value) in [
        ("authorization_endpoint", json!("http://idp.example.com/auth")),
        ("token_endpoint", json!("https://user:pw@idp.example.com/token")),
        ("jwks_uri", json!("https://idp.example.com/certs#frag")),
        (
            "jwks_uri",
            json!(format!("https://idp.example.com/{}", "a".repeat(500))),
        ),
        ("token_endpoint", json!("/token")),
        ("response_types_supported", json!(["id_token"])),
        ("code_challenge_methods_supported", json!(["plain"])),
        ("id_token_signing_alg_values_supported", json!(["HS256", "none"])),
        ("token_endpoint_auth_methods_supported", json!(["private_key_jwt"])),
        ("token_endpoint_auth_methods_supported", json!("client_secret_basic")),
    ] {
        assert_eq!(code(&with(name, value.clone())), "UNSUPPORTED", "{name}: {value}");
    }
    for name in [
        "authorization_endpoint",
        "token_endpoint",
        "jwks_uri",
        "response_types_supported",
        "id_token_signing_alg_values_supported",
    ] {
        assert_eq!(code(&without(name)), "UNSUPPORTED", "{name}");
    }
}
