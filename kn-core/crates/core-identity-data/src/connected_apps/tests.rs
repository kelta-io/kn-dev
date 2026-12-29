use serde_json::{Value, json};

use super::*;

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    }
}

fn machine() -> Value {
    json!({
        "name": "billing-sync",
        "clientType": "confidential",
        "grantTypes": ["client_credentials"],
        "redirectUris": [],
        "scopes": ["api"],
        "accessTokenTtlSeconds": 900,
        "active": true,
        "permissions": {},
    })
}

fn with(mut base: Value, name: &str, value: Value) -> Record {
    base[name] = value;
    record(base)
}

fn codes(record: &Record) -> Vec<(String, String)> {
    problems(record)
        .iter()
        .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
        .collect()
}

/// kn-dev spec p5/08 C2: `kca_` and 26 lower-case Crockford base32 characters, a fresh 128 bits
/// each time.
#[test]
fn client_id_shape_and_uniqueness() {
    let mut seen = BTreeSet::new();
    for _ in 0..1000 {
        let id = new_client_id().unwrap();
        assert!(is_client_id(&id), "{id}");
        assert_eq!(id.len(), 30);
        assert!(seen.insert(id));
    }
    assert_eq!(client_id_of(0), "kca_00000000000000000000000000");
    assert_eq!(client_id_of(u128::MAX), "kca_7zzzzzzzzzzzzzzzzzzzzzzzzz");
    for bad in [
        "kca_0000000000000000000000000",
        "kca_0000000000000000000000000i",
        "KCA_00000000000000000000000000",
        "kn-module-host",
    ] {
        assert!(!is_client_id(bad), "{bad}");
    }
}

/// kn-dev spec p5/08 C3: one refusal per code, at its pointer.
#[test]
fn validator_refusals() {
    assert_eq!(codes(&record(machine())), Vec::new());
    let code_app = json!({
        "name": "portal", "clientType": "public", "grantTypes": ["authorization_code", "refresh_token"],
        "redirectUris": ["http://127.0.0.1:8080/cb", "com.example.app:/cb"], "scopes": ["openid", "email", "api"],
        "permissions": {},
    });
    assert_eq!(codes(&record(code_app.clone())), Vec::new());
    let cases: Vec<(Record, &str, &str)> = vec![
        (
            with(machine(), "clientType", json!("public")),
            "grantTypes",
            PUBLIC_CLIENT_CREDENTIALS,
        ),
        (
            with(machine(), "grantTypes", json!(["refresh_token"])),
            "grantTypes",
            REFRESH_NEEDS_CODE,
        ),
        (
            with(code_app.clone(), "redirectUris", json!([])),
            "redirectUris",
            REDIRECT_URIS,
        ),
        (
            with(machine(), "redirectUris", json!(["https://app.example.com/cb"])),
            "redirectUris",
            REDIRECT_URIS,
        ),
        (
            with(
                code_app.clone(),
                "redirectUris",
                json!(["https://app.example.com/cb#x"]),
            ),
            "redirectUris/0",
            REDIRECT_URIS,
        ),
        (
            with(machine(), "scopes", json!(["openid"])),
            "scopes",
            MACHINE_NEEDS_API,
        ),
        (
            with(machine(), "scopes", json!(["api", "email"])),
            "scopes",
            OIDC_SCOPE_NEEDS_CODE,
        ),
        (
            with(code_app.clone(), "permissions", json!({"system": ["VIEW_SETUP"]})),
            "permissions",
            PERMISSIONS_NEED_MACHINE,
        ),
        (
            with(machine(), "permissions", json!({"system": ["API_ACCESS"]})),
            "permissions/system/0",
            API_ACCESS_IMPLIED,
        ),
        (
            with(
                machine(),
                "permissions",
                json!({"objects": [{"collection": "a", "actions": ["read"]}, {"collection": "a", "actions": ["edit"]}]}),
            ),
            "permissions/objects/1/collection",
            "unique",
        ),
        (with(machine(), "scopes", json!(["api", "admin"])), "scopes/1", "enum"),
        (with(machine(), "grantTypes", json!([])), "grantTypes", "minItems"),
        (
            with(machine(), "permissions", json!({"system": ["*"]})),
            "permissions/system/0",
            "pattern",
        ),
        (
            with(machine(), "permissions", json!({"roles": []})),
            "permissions/roles",
            "additionalProperties",
        ),
    ];
    for (record, pointer, code) in cases {
        let found = codes(&record);
        assert!(
            found.iter().any(|(p, c)| p == pointer && c == code),
            "{code} at {pointer} in {found:?}"
        );
    }
}

/// kn-dev spec p5/08 C3: kn-protocol's shared vectors, which kn-identity's registry passes too.
#[test]
fn redirect_uris_match_identitys_vectors() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../schemas/identity/connected-app-redirect-uri-vectors.json"
    ))
    .unwrap();
    let vectors = vectors["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 20);
    for vector in vectors {
        let uri = vector["uri"].as_str().unwrap();
        let public = vector["type"] == "public";
        let valid = vector["valid"].as_bool().unwrap();
        assert_eq!(
            redirect_problem(uri, public).is_none(),
            valid,
            "{uri} ({})",
            vector["type"]
        );
    }
}

/// kn-dev spec p5/09 C1: `requireConsent` is a required boolean that defaults to `true` in the
/// collection and in the column, and the validator never refuses it, on a machine app either.
#[test]
fn require_consent_defaults_true() {
    let collection: Value = serde_json::from_str(include_str!(
        "../../../../metadata/system/collections/connected-apps.json"
    ))
    .unwrap_or(Value::Null);
    let field = collection["fields"]
        .as_array()
        .and_then(|fields| fields.iter().find(|f| f["name"] == "requireConsent"))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(field["type"], "BOOLEAN");
    assert_eq!(field["required"], true);
    assert_eq!(field["default"], true);
    let migration = include_str!("../../../kn-core/migrations/0102_connected_app_consent.sql");
    assert!(
        migration.contains("require_consent boolean NOT NULL DEFAULT true"),
        "{migration}"
    );
    for value in [true, false] {
        assert!(
            codes(&with(machine(), "requireConsent", json!(value))).is_empty(),
            "{value}"
        );
    }
}

fn portal() -> Value {
    json!({
        "name": "portal",
        "clientType": "public",
        "grantTypes": ["authorization_code"],
        "redirectUris": ["https://portal.example.com/cb"],
        "scopes": ["openid"],
        "accessTokenTtlSeconds": 900,
        "active": true,
        "permissions": {},
        "signInLinks": true,
        "selfSignup": true,
    })
}

/// Kn-dev spec p5/11: the portal fields' refusals, one per code, at its pointer; a valid portal
/// app has none.
#[test]
fn portal_field_refusals() {
    assert!(codes(&record(portal())).is_empty(), "{:?}", codes(&record(portal())));
    let pair = |field: &str, code: &str| vec![(field.to_owned(), code.to_owned())];

    let mut machine_links = machine();
    machine_links["signInLinks"] = json!(true);
    assert_eq!(
        codes(&record(machine_links)),
        pair("signInLinks", SIGN_IN_LINKS_NEED_CODE)
    );

    let native = with(portal(), "redirectUris", json!(["com.example.app:/cb"]));
    assert_eq!(codes(&native), pair("signInLinks", SIGN_IN_LINKS_NEED_WEB_REDIRECT));
    let loopback = with(portal(), "redirectUris", json!(["http://127.0.0.1:8080/cb"]));
    assert!(codes(&loopback).is_empty(), "{:?}", codes(&loopback));
    let answer = with(
        portal(),
        "redirectUris",
        json!(["https://portal.example.com/cb?state=x"]),
    );
    assert_eq!(codes(&answer), pair("signInLinks", SIGN_IN_LINKS_NEED_WEB_REDIRECT));

    let mut no_links = portal();
    no_links["signInLinks"] = json!(false);
    assert_eq!(codes(&record(no_links)), pair("selfSignup", SIGNUP_NEEDS_SIGN_IN_LINKS));

    let mut profile_alone = portal();
    profile_alone["selfSignup"] = json!(false);
    profile_alone["signupProfile"] = json!("Portal User");
    assert_eq!(
        codes(&record(profile_alone)),
        pair("signupProfile", SIGNUP_PROFILE_NEEDS_SIGNUP)
    );

    let foreign = with(portal(), "initiateLoginUri", json!("https://other.example.com/login"));
    assert_eq!(codes(&foreign), pair("initiateLoginUri", INITIATE_LOGIN_URI));
    let own = with(portal(), "initiateLoginUri", json!("https://portal.example.com/login"));
    assert!(codes(&own).is_empty(), "{:?}", codes(&own));
}

fn customer_app() -> Value {
    json!({
        "name": "mobile",
        "clientType": "public",
        "grantTypes": ["authorization_code", "refresh_token"],
        "redirectUris": ["com.example.app:/cb"],
        "scopes": ["openid", "api"],
        "accessTokenTtlSeconds": 900,
        "active": true,
        "permissions": {},
    })
}

/// Kn-dev spec p10/15 R1, R2, R3, R11: the customer-app members, one refusal per code at its
/// pointer; a valid first-party, DPoP-bound, realtime app has none.
#[test]
fn first_party_validation() {
    let pair = |field: &str, code: &str| vec![(field.to_owned(), code.to_owned())];
    let mut ok = customer_app();
    ok["firstParty"] = json!(true);
    ok["requireDpop"] = json!(true);
    ok["browserSessionBound"] = json!(false);
    ok["realtime"] = json!(true);
    ok["signsDocuments"] = json!(true);
    ok["rateLimitPerMinute"] = json!(600);
    assert!(codes(&record(ok)).is_empty());

    // R1: a confidential or machine-only app is no first-party app.
    let mut machine_first = machine();
    machine_first["firstParty"] = json!(true);
    assert_eq!(
        codes(&record(machine_first)),
        pair("firstParty", FIRST_PARTY_NEEDS_PUBLIC_CODE)
    );
    // R2: DPoP needs the public refresh grant.
    let no_refresh = with(customer_app(), "grantTypes", json!(["authorization_code"]));
    let mut no_refresh = no_refresh;
    no_refresh.insert("requireDpop".into(), json!(true));
    assert_eq!(
        codes(&no_refresh),
        pair("requireDpop", REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH)
    );
    // R3: an unbound session needs DPoP.
    assert_eq!(
        codes(&with(customer_app(), "browserSessionBound", json!(false))),
        pair("browserSessionBound", SESSION_UNBOUND_NEEDS_DPOP)
    );
    assert!(codes(&with(customer_app(), "browserSessionBound", json!(true))).is_empty());
    // R11: realtime needs firstParty.
    assert_eq!(
        codes(&with(customer_app(), "realtime", json!(true))),
        pair("realtime", REALTIME_NEEDS_FIRST_PARTY)
    );
    // Kn-dev spec p6/17 R18: signing needs firstParty.
    assert_eq!(
        codes(&with(customer_app(), "signsDocuments", json!(true))),
        pair("signsDocuments", SIGNS_DOCUMENTS_NEEDS_FIRST_PARTY)
    );
}

/// Kn-dev spec p5/11: `initiateLoginUri` is `https` (or loopback `http`), without fragment or
/// userinfo, at a redirect URI's origin, at most 2000 characters.
#[test]
fn initiate_login_uri_rules() {
    let uris = ["https://portal.example.com/cb", "http://127.0.0.1:8080/cb"];
    for good in [
        "https://portal.example.com/login",
        "https://portal.example.com:443/start?x=1",
        "http://127.0.0.1:8080/login",
    ] {
        assert_eq!(initiate_login_problem(good, &uris), None, "{good}");
    }
    let long = format!("https://portal.example.com/{}", "a".repeat(2000));
    for bad in [
        "https://portal.example.com/login#x",
        "http://portal.example.com/login",
        "http://localhost:8080/login",
        "https://user@portal.example.com/login",
        "https://portal.example.com:8443/login",
        "https://other.example.com/login",
        "/login",
        long.as_str(),
    ] {
        assert!(initiate_login_problem(bad, &uris).is_some(), "{bad}");
    }
}
