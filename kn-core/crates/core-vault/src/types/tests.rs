#![allow(clippy::unwrap_used, clippy::expect_used)]

use kn_config::Secret;
use serde_json::json;

use super::*;

const CORE: &str = include_str!("../../../../metadata/system/records/credential-types.json");
const LIMIT: usize = 1_000_000;

/// A file of kn-notify's package document, read in place from kn-protocol (`kn-core/modules`; kn-notify
/// registers its own version, kn-dev spec p4/07 C27).
fn notify_file(path: &str) -> String {
    let document: serde_json::Value =
        serde_json::from_str(include_str!("../../../../modules/kn-notify/kn-package.json")).unwrap();
    document["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
        .and_then(|file| file["content"].as_str())
        .unwrap()
        .to_owned()
}

fn records(text: &str) -> Vec<Map<String, Value>> {
    let file: Value = serde_json::from_str(text).unwrap();
    file["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_object().unwrap().clone())
        .collect()
}

fn catalog() -> CredentialTypes {
    let all: Vec<Map<String, Value>> = records(CORE)
        .into_iter()
        .chain(records(&notify_file("records/credential-types.json")))
        .collect();
    CredentialTypes::from_records(all.iter(), LIMIT).unwrap()
}

/// Spec p3/05 C1, C7, §7: the embedded entries build the catalog: their scopes, tests and binding
/// properties.
#[test]
fn the_embedded_entries_build_the_catalog() {
    let catalog = catalog();
    let keys: Vec<&str> = catalog.iter().map(CredentialType::key).collect();
    assert_eq!(
        keys,
        [
            "api-key",
            "apns",
            "basic-auth",
            "bearer-token",
            "connector-webhook-secret",
            "fcm-service-account",
            "github-token",
            "oauth2-client-credentials",
            "smtp-login",
            "web-push-vapid",
            "webhook-secret"
        ]
    );
    let vapid = catalog.get("web-push-vapid").unwrap();
    assert_eq!(vapid.owner(), "module:kn-notify");
    assert!(vapid.allows(Scope::Tenant));
    assert!(!vapid.allows(Scope::Platform) && !vapid.testable());
    assert_eq!(
        vapid.binding_names(),
        BTreeSet::from(["appId", "origin", "keyVersion", "publicKey", "contact"])
    );
    // Kn-dev spec p10/16 R5, R24: the connector types bind their destination and connector.
    let oauth = catalog.get("oauth2-client-credentials").unwrap();
    assert!(oauth.testable() && oauth.allows(Scope::Tenant) && !oauth.allows(Scope::Platform));
    assert_eq!(oauth.binding_names(), BTreeSet::from(["apiBaseUrl", "tokenUrl"]));
    let inbound = catalog.get("connector-webhook-secret").unwrap();
    assert!(!inbound.testable());
    assert_eq!(inbound.binding_names(), BTreeSet::from(["connector"]));
    let github = catalog.get("github-token").unwrap();
    assert_eq!(github.owner(), "core");
    assert!(github.allows(Scope::Tenant) && !github.allows(Scope::Platform));
    assert!(github.testable());
    assert_eq!(github.binding_names(), BTreeSet::from(["apiBaseUrl", "repository"]));
    let smtp = catalog.get("smtp-login").unwrap();
    assert_eq!(smtp.owner(), "module:kn-notify");
    // Kn-dev spec p5/12 C2: a tenant stores its own relay login too.
    assert!(smtp.allows(Scope::Platform) && smtp.allows(Scope::Tenant));
    assert_eq!(smtp.binding_names(), BTreeSet::from(["host"]));
    assert_eq!(smtp.bindings()[0].normalization, Normalization::Hostname);
    // Spec p3/14 C2: a tenant secret bound to its flow, with no outbound test.
    let webhook = catalog.get("webhook-secret").unwrap();
    assert_eq!(webhook.owner(), "core");
    assert!(webhook.allows(Scope::Tenant) && !webhook.allows(Scope::Platform));
    assert!(!webhook.testable());
    assert_eq!(webhook.binding_names(), BTreeSet::from(["flow"]));
}

/// Spec p3/05 C7: binding values are compared normalized.
#[test]
fn a_binding_change_is_compared_normalized() {
    let catalog = catalog();
    let github = catalog.get("github-token").unwrap();
    let before = json!({"apiBaseUrl": "https://api.github.com", "repository": "example/config"});
    let respelled = json!({"apiBaseUrl": "https://API.github.com:443/", "repository": "example/config"});
    let moved = json!({"apiBaseUrl": "https://api.github.com", "repository": "example/Config"});
    assert!(!github.binding_changed(&before, &respelled));
    assert!(github.binding_changed(&before, &moved));
    assert_eq!(github.binding_digest(&before), github.binding_digest(&respelled));
    let smtp = catalog.get("smtp-login").unwrap();
    assert!(!smtp.binding_changed(
        &json!({"host": "smtp.example.com", "username": "a"}),
        &json!({"host": "SMTP.example.com.", "username": "b"})
    ));
}

/// Spec p3/05 C2: properties are checked by the type's schema, with pointers below
/// `properties`.
#[test]
fn properties_follow_the_type_schema() {
    let catalog = catalog();
    let github = catalog.get("github-token").unwrap();
    assert!(
        github
            .validate_properties(
                &json!({"apiBaseUrl": "https://api.github.com", "repository": "example/config"}),
                LIMIT
            )
            .is_empty()
    );
    let violations = github.validate_properties(
        &json!({"apiBaseUrl": "http://api.github.com", "repository": "a/..", "extra": 1}),
        LIMIT,
    );
    let mut found: Vec<(String, &str)> = violations.iter().map(|v| (v.path.clone(), v.code)).collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("/apiBaseUrl".to_owned(), "pattern"),
            ("/extra".to_owned(), "additionalProperties"),
            ("/repository".to_owned(), "pattern"),
        ]
    );
}

/// Spec p3/05 C3: a refused secret names the member and the constraint with a static detail:
/// never the value, the pattern, an enum, an example or a member name the type does not define.
#[test]
fn secret_errors_carry_no_value_or_schema_detail() {
    let catalog = catalog();
    let github = catalog.get("github-token").unwrap();
    let canary = "canary-secret-value-1234";
    let ok = Secret::new(json!({"token": canary}));
    assert!(github.validate_secret(&ok, 16384, LIMIT).is_empty());
    let cases = [
        (json!({"token": 12}), "/token", "type"),
        (json!({"token": ""}), "/token", "minLength"),
        (json!({"token": canary.repeat(20)}), "/token", "maxLength"),
        (json!({}), "/token", "required"),
        (json!({"token": canary, canary: canary}), "", "additionalProperties"),
        (json!(canary), "", "type"),
    ];
    for (secret, pointer, code) in cases {
        let errors = github.validate_secret(&Secret::new(secret), 16384, LIMIT);
        assert!(
            errors.iter().any(|e| e.pointer == pointer && e.code == code),
            "{pointer} {code}: {errors:?}"
        );
        let text = format!("{errors:?}");
        assert!(!text.contains("canary"), "{text}");
        assert!(!text.contains("[A-Za-z") && !text.contains('^'), "{text}");
    }
    // A pattern miss names no pattern (a type with a patterned secret member).
    let mut record = records(CORE).remove(0);
    record["secretSchema"]["properties"]["token"]["pattern"] = json!("^ghp_[a-z]+$");
    let patterned = CredentialTypes::from_records([&record], LIMIT).unwrap();
    let errors =
        patterned
            .get("github-token")
            .unwrap()
            .validate_secret(&Secret::new(json!({"token": canary})), 16384, LIMIT);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!((errors[0].pointer.as_str(), errors[0].code), ("/token", "pattern"));
    assert!(!format!("{errors:?}").contains("ghp_") && !format!("{errors:?}").contains("canary"));
    // Over `vault.secret.max-bytes`.
    let errors = github.validate_secret(&Secret::new(json!({"token": "x".repeat(250)})), 256, LIMIT);
    assert_eq!(errors.iter().map(|e| e.code).collect::<Vec<_>>(), ["maxBytes"]);
}

/// Spec p3/05 C1 (kn-protocol `credential-type-schema.v1`): an entry outside the contract is
/// refused, every problem named.
#[test]
fn an_entry_outside_the_contract_is_refused() {
    let good = records(CORE).remove(0);
    assert!(entry_problems(&good, LIMIT).is_empty());
    let mut bad = good.clone();
    bad.insert("scopes".into(), json!(["tenant", "galaxy"]));
    bad["secretSchema"]["properties"]["token"]
        .as_object_mut()
        .unwrap()
        .remove("writeOnly");
    bad["secretSchema"]["properties"]["token"]["x-kn-secret-binding"] = json!(true);
    bad["propertiesSchema"]["properties"]["repository"]["enum"] = json!(["a/b"]);
    bad["propertiesSchema"]["properties"]["apiBaseUrl"]["format"] = json!("email");
    let problems = entry_problems(&bad, LIMIT);
    for expected in [
        "scopes holds tenant and platform",
        "secretSchema: member token: a secret member is writeOnly",
        "secretSchema: member token: x-kn-secret-binding marks a property",
        "propertiesSchema: member repository: keyword enum is not allowed",
        "propertiesSchema: member apiBaseUrl: format \"email\" is not supported: a credential type's member uses uri or hostname",
    ] {
        assert!(
            problems.iter().any(|p| p.contains(expected)),
            "{expected}: {problems:?}"
        );
    }
    let twice = CredentialTypes::from_records([&good, &good], LIMIT).unwrap_err();
    assert_eq!(twice, ["credential type github-token: listed twice"]);
}

/// Spec p3/05 C1: a format outside the contract (`date-time`) is refused at its pointer, naming
/// the format, so no write stores a type the catalog cannot read.
#[test]
fn an_unsupported_format_is_refused_at_its_pointer() {
    let mut bad = records(CORE).remove(0);
    bad["propertiesSchema"]["properties"]["repository"]["format"] = json!("date-time");
    let findings = entry_findings(&bad, LIMIT);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].pointer, "/propertiesSchema/properties/repository/format");
    assert!(
        findings[0].detail.contains("\"date-time\" is not supported"),
        "{findings:?}"
    );
    assert!(CredentialTypes::from_records([&bad], LIMIT).is_err());
    // Every pointer names the member at fault.
    let mut worse = records(CORE).remove(0);
    worse.insert("scopes".into(), json!([]));
    worse["secretSchema"]["properties"]["token"]["default"] = json!("x");
    let pointers: Vec<String> = entry_findings(&worse, LIMIT).into_iter().map(|p| p.pointer).collect();
    assert!(pointers.contains(&"/scopes".to_owned()), "{pointers:?}");
    assert!(
        pointers.contains(&"/secretSchema/properties/token/default".to_owned()),
        "{pointers:?}"
    );
}

/// Spec p3/05 C1: the binding set of an installed entry never changes.
#[test]
fn a_changed_binding_set_is_refused() {
    let installed = records(CORE).remove(0);
    let mut described = installed.clone();
    described["propertiesSchema"]["properties"]["repository"]["description"] = json!("Another text.");
    assert_eq!(binding_set_change(&installed, &described), None);
    let mut unbound = installed.clone();
    unbound["propertiesSchema"]["properties"]["repository"]
        .as_object_mut()
        .unwrap()
        .remove(BINDING);
    let problem = binding_set_change(&installed, &unbound).unwrap();
    assert!(problem.contains("[apiBaseUrl, repository] → [apiBaseUrl]"), "{problem}");
}

fn secret_codes(kind: &CredentialType, secret: Value) -> Vec<&'static str> {
    kind.validate_secret(&Secret::new(secret), 65_536, LIMIT)
        .into_iter()
        .map(|e| e.code)
        .collect()
}

fn property_codes(kind: &CredentialType, properties: &Value) -> Vec<&'static str> {
    kind.validate_properties(properties, LIMIT)
        .into_iter()
        .map(|v| v.code)
        .collect()
}

const BASE: &str = "https://api.example.com/v1";

/// Kn-dev spec p6/10 C6: the three entries, tenant only, not testable; `basic-auth` refuses a `:`
/// in a user name (RFC 7617).
#[test]
fn api_key_basic_bearer_schemas() {
    let catalog = catalog();
    for key in ["api-key", "basic-auth", "bearer-token"] {
        let kind = catalog.get(key).unwrap();
        assert_eq!(kind.owner(), "core");
        assert!(kind.allows(Scope::Tenant) && !kind.allows(Scope::Platform), "{key}");
        assert!(!kind.testable(), "{key}");
    }
    let basic = catalog.get("basic-auth").unwrap();
    assert!(property_codes(basic, &json!({"baseUrl": BASE})).is_empty());
    assert!(property_codes(basic, &json!({"baseUrl": "http://api.example.com"})).contains(&"pattern"));
    assert!(property_codes(basic, &json!({"baseUrl": "https://u@api.example.com"})).contains(&"pattern"));
    assert!(secret_codes(basic, json!({"username": "svc", "password": "long-enough"})).is_empty());
    assert_eq!(
        secret_codes(basic, json!({"username": "svc:x", "password": "long-enough"})),
        ["pattern"]
    );
    let bearer = catalog.get("bearer-token").unwrap();
    assert!(secret_codes(bearer, json!({"token": "abcdefgh"})).is_empty());
    let api_key = catalog.get("api-key").unwrap();
    assert!(property_codes(api_key, &json!({"baseUrl": BASE, "in": "query", "name": "key"})).is_empty());
    assert!(property_codes(api_key, &json!({"baseUrl": BASE, "in": "body", "name": "key"})).contains(&"pattern"));
    assert!(secret_codes(api_key, json!({"value": "abcdefgh"})).is_empty());
}

/// C6: `baseUrl`, `in` and `name` of an `api-key` are bound to the key; only `baseUrl` of the
/// other two.
#[test]
fn api_key_in_and_name_are_binding() {
    let catalog = catalog();
    let api_key = catalog.get("api-key").unwrap();
    assert_eq!(api_key.binding_names(), BTreeSet::from(["baseUrl", "in", "name"]));
    let before = json!({"baseUrl": BASE, "in": "header", "name": "X-Api-Key"});
    assert!(api_key.binding_changed(&before, &json!({"baseUrl": BASE, "in": "query", "name": "X-Api-Key"})));
    assert!(api_key.binding_changed(&before, &json!({"baseUrl": BASE, "in": "header", "name": "X-Key"})));
    assert!(!api_key.binding_changed(
        &before,
        &json!({"baseUrl": BASE, "in": "header", "name": "X-Api-Key", "prefix": "Token "})
    ));
    for key in ["basic-auth", "bearer-token"] {
        assert_eq!(catalog.get(key).unwrap().binding_names(), BTreeSet::from(["baseUrl"]));
    }
}

/// C6: an `api-key` header name on C5's deny list is refused, in any case; a query name is not.
#[test]
fn api_key_name_on_the_deny_list_is_refused() {
    let catalog = catalog();
    let api_key = catalog.get("api-key").unwrap();
    for name in ["Authorization", "cookie", "X-Forwarded-For", "Sec-Token"] {
        let violations = api_key.validate_properties(&json!({"baseUrl": BASE, "in": "header", "name": name}), LIMIT);
        assert_eq!(violations.len(), 1, "{name}");
        assert_eq!(violations[0].code, HEADER_NOT_ALLOWED);
        assert_eq!(violations[0].path, "/name");
    }
    assert!(property_codes(api_key, &json!({"baseUrl": BASE, "in": "query", "name": "cookie"})).is_empty());
    assert!(property_codes(api_key, &json!({"baseUrl": BASE, "in": "header", "name": "X-Api-Key"})).is_empty());
}

/// C6: a key, a token or a password under 8 characters is refused.
#[test]
fn short_secrets_are_refused() {
    let catalog = catalog();
    assert_eq!(
        secret_codes(catalog.get("api-key").unwrap(), json!({"value": "short"})),
        ["minLength"]
    );
    assert_eq!(
        secret_codes(catalog.get("bearer-token").unwrap(), json!({"token": "1234567"})),
        ["minLength"]
    );
    assert_eq!(
        secret_codes(
            catalog.get("basic-auth").unwrap(),
            json!({"username": "svc", "password": "pw"})
        ),
        ["minLength"]
    );
}
