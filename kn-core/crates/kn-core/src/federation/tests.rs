#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn record(value: Value) -> Record {
    value.as_object().unwrap().clone()
}

#[test]
fn a_create_or_an_issuer_change_wants_a_discovery() {
    let before = record(json!({"id": "x", "issuer": "https://idp.example.com/a", "displayName": "A"}));
    assert!(wants_discovery(None, &before));
    assert!(!wants_discovery(
        Some(&before),
        &record(json!({"id": "x", "issuer": "https://idp.example.com/a", "displayName": "B"}))
    ));
    assert!(wants_discovery(
        Some(&before),
        &record(json!({"id": "x", "issuer": "https://idp.example.com/a/"}))
    ));
}

#[test]
fn the_redirect_uri_is_the_tenants_callback() {
    assert_eq!(
        redirect_uri("http://localhost:8080/auth", "acme", "corp"),
        "http://localhost:8080/auth/acme/federation/callback/corp"
    );
    assert_eq!(
        redirect_uri("https://auth.example.com", "acme", "corp"),
        "https://auth.example.com/acme/federation/callback/corp"
    );
}

#[test]
fn the_request_names_one_provider() {
    let id = Uuid::now_v7();
    let body = |value: Value| value.to_string().into_bytes();
    let good = json!({"data": {"type": OIDC_PROVIDER_DISCOVERIES,
        "relationships": {"provider": {"data": {"type": OIDC_PROVIDERS, "id": id}}}}});
    assert_eq!(parse(&body(good)).unwrap(), id);
    let status = |value: Value| parse(&body(value)).unwrap_err().status();
    assert_eq!(
        status(json!({"data": {"type": "credential-tests",
            "relationships": {"provider": {"data": {"type": OIDC_PROVIDERS, "id": id}}}}})),
        StatusCode::CONFLICT
    );
    for bad in [
        json!({}),
        json!({"data": {"type": OIDC_PROVIDER_DISCOVERIES}}),
        json!({"data": {"type": OIDC_PROVIDER_DISCOVERIES, "attributes": {"issuer": "x"},
            "relationships": {"provider": {"data": {"type": OIDC_PROVIDERS, "id": id}}}}}),
        json!({"data": {"type": OIDC_PROVIDER_DISCOVERIES,
            "relationships": {"provider": {"data": {"type": "credentials", "id": id}}}}}),
        json!({"data": {"type": OIDC_PROVIDER_DISCOVERIES,
            "relationships": {"provider": {"data": {"type": OIDC_PROVIDERS, "id": "acme"}}}}}),
    ] {
        assert_eq!(status(bad.clone()), StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[test]
fn the_job_retries_twice() {
    let policy = policy();
    assert_eq!(policy.max_attempts, 3);
    assert!(policy.timeout > Duration::from_secs(30));
}
