#![allow(clippy::unwrap_used)]
use super::*;
use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::rsa::{KeyPair, KeySize};

fn pem() -> Secret<String> {
    let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = pair.as_der().unwrap();
    Secret::new(format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(der.as_ref())
    ))
}

fn account() -> Account {
    Account::new(
        "demo-project".into(),
        "sender@demo-project.iam.example".into(),
        &pem(),
    )
    .unwrap()
}

/// R40, R41: the grant is an RS256 JWT-bearer with the project's scope and an hour's life; a key
/// that is not an RSA PKCS#8 PEM, or a property out of shape, is no account.
#[test]
fn the_grant_is_signed_and_a_bad_key_is_refused() {
    let grant = account()
        .grant("https://oauth.example/token", 1_700_000_000)
        .unwrap();
    let parts: Vec<&str> = grant.split('.').collect();
    assert_eq!(parts.len(), 3);
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert_eq!(claims["scope"], SCOPE);
    assert_eq!(claims["aud"], "https://oauth.example/token");
    assert_eq!(
        claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
        3600
    );
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(header["alg"], "RS256");
    let key = Secret::new(
        "-----BEGIN PRIVATE KEY-----\nbm90IGEga2V5\n-----END PRIVATE KEY-----".to_owned(),
    );
    assert!(Account::new("demo-project".into(), "a@b.example".into(), &key).is_none());
    assert!(Account::new("Bad Project".into(), "a@b.example".into(), &pem()).is_none());
    assert!(Account::new("demo-project".into(), "no-at-sign".into(), &pem()).is_none());
}

/// R41: `UNREGISTERED` and an `INVALID_ARGUMENT` naming the token delete the device; `429` and
/// `5xx` retry; `401` and `403` are a token problem; anything else is final.
#[test]
fn answers_map_to_outcomes() {
    let unregistered = br#"{"error":{"code":404,"status":"NOT_FOUND","details":[{"@type":"x","errorCode":"UNREGISTERED"}]}}"#;
    assert_eq!(outcome(404, unregistered), Outcome::Unregistered);
    let named = br#"{"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"fieldViolations":[{"field":"message.token"}]}]}}"#;
    assert_eq!(outcome(400, named), Outcome::Unregistered);
    let other = br#"{"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"fieldViolations":[{"field":"message.data"}]}]}}"#;
    assert_eq!(outcome(400, other), Outcome::Rejected);
    assert_eq!(outcome(200, b"{}"), Outcome::Delivered);
    for status in [429, 500, 503] {
        assert_eq!(outcome(status, b""), Outcome::Temporary);
    }
    for status in [401, 403] {
        assert_eq!(outcome(status, b""), Outcome::TokenRefused);
    }
    assert_eq!(outcome(418, b"not json"), Outcome::Rejected);
}

#[test]
fn retry_after_accepts_a_delay_or_http_date_and_caps_the_wait() {
    let now = httpdate::parse_http_date("Sun, 06 Nov 1994 08:49:00 GMT").unwrap();
    assert_eq!(retry_delay(" 37 ", now), Some(Duration::from_secs(37)));
    assert_eq!(
        retry_delay("Sun, 06 Nov 1994 08:49:37 GMT", now),
        Some(Duration::from_secs(37))
    );
    assert_eq!(retry_delay("86400", now), Some(Duration::from_secs(3600)));
    assert_eq!(
        retry_delay("Sun, 06 Nov 1994 08:48:59 GMT", now),
        Some(Duration::ZERO)
    );
    assert_eq!(retry_delay("invalid", now), None);
}

/// R42: notification, data and Android options only; no variable or record data; the collapse key
/// and the `tag` ride in `android`; the credential test asks for `validate_only`.
#[test]
fn payload_carries_no_record_data_and_the_route() {
    let id = uuid::Uuid::now_v7();
    let params = json!({"id": "0192"});
    let parts = Parts {
        title: "Case opened",
        body: "A case needs you",
        template_key: "case.opened",
        workspace: "https://app.example.test/acme",
        notification_id: id,
        route: "records.detail",
        params: &params,
        collapse_key: Some("case-1"),
    };
    let request = message(&parts, "tok", false);
    assert_eq!(
        request,
        json!({"message": {
            "token": "tok",
            "notification": {"title": "Case opened", "body": "A case needs you"},
            "data": {
                "workspace": "https://app.example.test/acme",
                "notificationId": id.to_string(),
                "route": "records.detail",
                "params": "{\"id\":\"0192\"}",
            },
            "android": {"collapse_key": "case-1", "notification": {"tag": "case.opened"}},
        }})
    );
    assert!(request.get("validate_only").is_none());
    let bare = Parts {
        collapse_key: None,
        ..parts
    };
    let validated = message(&bare, "tok", true);
    assert_eq!(validated["validate_only"], true);
    assert!(
        validated["message"]["android"]
            .get("collapse_key")
            .is_none()
    );
}

/// R41: the access token is cached in memory and dropped on demand.
#[test]
fn the_access_token_cache_is_in_memory_and_droppable() {
    let roots = kn_egress::Roots::webpki();
    let Some(client) = Client::new(&roots) else {
        return;
    };
    assert!(client.cached("io.example.app").is_none());
    client.tokens.lock().unwrap().insert(
        "io.example.app".into(),
        Arc::new(Cached {
            token: Secret::new("t".into()),
            until: Instant::now() + Duration::from_secs(30),
        }),
    );
    assert_eq!(client.cached("io.example.app").unwrap().expose(), "t");
    client.drop_token("io.example.app");
    assert!(client.cached("io.example.app").is_none());
}
