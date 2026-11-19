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
