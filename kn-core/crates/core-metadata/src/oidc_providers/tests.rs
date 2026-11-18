#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn row(value: Value) -> Record {
    value.as_object().unwrap().clone()
}

fn provider() -> Record {
    row(
        json!({"name": "acme", "displayName": "Acme SSO", "issuer": "https://login.example.com/acme",
        "clientId": "kelta", "credential": "acme-sso", "scopes": ["email", "openid", "profile"],
        "linkRule": "confirm-password", "emailTrust": "claim"}),
    )
}

fn codes(record: &Record) -> Vec<(String, String)> {
    problems(record)
        .into_iter()
        .map(|e| {
            let code = e.code().to_owned();
            (e.field.unwrap_or_default(), code)
        })
        .collect()
}

/// §1: the issuer is an https URL with a host and no userinfo, query or fragment, kept as written.
#[test]
fn the_issuer_rules() {
    for good in [
        "https://login.example.com/acme",
        "https://login.example.com/acme/",
        "https://login.example.com:8443/realms/a",
        "https://login.example.com",
    ] {
        assert!(issuer_ok(good), "{good}");
    }
    for bad in [
        "http://login.example.com/acme",
        "https://user@login.example.com/acme",
        "https://login.example.com/acme?x=1",
        "https://login.example.com/acme?",
        "https://login.example.com/acme#frag",
        "https://login.example.com/acme#",
        "login.example.com",
        "https:///nohost",
        "https:nohost/acme",
        "https:\\\\login.example.com",
        "HTTPS://login.example.com",
        "",
    ] {
        assert!(!issuer_ok(bad), "{bad}");
        let mut record = provider();
        record.insert("issuer".into(), json!(bad));
        assert_eq!(codes(&record), vec![("issuer".to_owned(), ISSUER_INVALID.to_owned())]);
    }
    assert!(codes(&provider()).is_empty());
}

/// §1: the scopes' shape, then `openid`; the client id holds no control character.
#[test]
fn scopes_and_client_id() {
    let mut record = provider();
    record.insert("scopes".into(), json!(["email", "profile"]));
    assert_eq!(codes(&record), vec![("scopes".to_owned(), SCOPE_OPENID.to_owned())]);
    for bad in [
        json!([]),
        json!(["openid", "openid"]),
        json!(["open id"]),
        json!("openid"),
    ] {
        let mut record = provider();
        record.insert("scopes".into(), bad.clone());
        let found = codes(&record);
        assert!(
            !found.is_empty() && found.iter().all(|(_, c)| c != SCOPE_OPENID),
            "{bad}: {found:?}"
        );
    }
    let mut record = provider();
    record.insert("clientId".into(), json!("kel\nta"));
    assert_eq!(
        codes(&record),
        vec![("clientId".to_owned(), CLIENT_ID_INVALID.to_owned())]
    );
}

/// C4: an issuer change clears every discovered endpoint and sets `pending`; any other write, and a
/// create, leaves them alone.
#[test]
fn an_issuer_change_clears_the_endpoints() {
    let mut stored = provider();
    stored.insert("discoveryStatus".into(), json!("discovered"));
    assert!(issuer_changed(
        Some(&stored),
        &row(json!({"issuer": "https://login.example.com/other"}))
    ));
    assert!(!issuer_changed(
        Some(&stored),
        &row(json!({"issuer": "https://login.example.com/acme"}))
    ));
    assert!(!issuer_changed(Some(&stored), &row(json!({"displayName": "New"}))));
    assert!(!issuer_changed(None, &provider()));
    // Byte for byte: a trailing slash is another issuer.
    assert!(issuer_changed(
        Some(&stored),
        &row(json!({"issuer": "https://login.example.com/acme/"}))
    ));
}

/// Kn-dev spec p5/07: `provisioning`'s shape, and `emailDomains` when it creates users.
#[test]
fn the_provisioning_rules() {
    let good = json!({"create": true, "emailDomains": ["example.com"], "reapply": false,
        "profile": {"rules": [{"claim": "/groups", "oneOf": ["staff"], "profile": "Standard User"}],
        "default": null}});
    let mut record = provider();
    record.insert("provisioning".to_owned(), good.clone());
    assert_eq!(codes(&record), vec![]);
    record.insert("provisioning".to_owned(), Value::Null);
    assert_eq!(codes(&record), vec![]);
    let mut without = good.clone();
    without.as_object_mut().unwrap().remove("emailDomains");
    record.insert("provisioning".to_owned(), without.clone());
    assert_eq!(
        codes(&record),
        vec![("provisioning/emailDomains".to_owned(), PROVISIONING_DOMAINS.to_owned())]
    );
    without["create"] = json!(false);
    record.insert("provisioning".to_owned(), without);
    assert_eq!(codes(&record), vec![]);
    for bad in [
        json!({"emailDomains": ["*.example.com"]}),
        json!({"emailDomains": ["Example.COM"]}),
        json!({"status": "INACTIVE"}),
        json!({"require": [{"claim": "hd", "oneOf": ["example.com"]}]}),
        json!({"attributes": {"email": "/email"}}),
        json!({"attributes": {"userType": "/kind"}}),
    ] {
        let mut value = good.clone();
        for (k, v) in bad.as_object().unwrap() {
            value[k] = v.clone();
        }
        record.insert("provisioning".to_owned(), value);
        let found = codes(&record);
        assert!(!found.is_empty(), "{bad}");
        assert!(
            found.iter().all(|(at, _)| at.starts_with("provisioning")),
            "{bad}: {found:?}"
        );
    }
}

/// Kn-dev spec p5/07: the profiles a rule and the default name, with their pointers.
#[test]
fn provisioning_names_its_profiles() {
    let value = json!({"profile": {"rules": [{"claim": "/a", "oneOf": ["x"], "profile": "One"},
        {"claim": "/b", "oneOf": ["y"], "profile": "Two"}], "default": "Three"}});
    assert_eq!(
        provisioning_profiles(&value),
        vec![
            ("provisioning/profile/rules/0/profile".to_owned(), "One".to_owned()),
            ("provisioning/profile/rules/1/profile".to_owned(), "Two".to_owned()),
            ("provisioning/profile/default".to_owned(), "Three".to_owned()),
        ]
    );
    assert!(provisioning_profiles(&json!({"profile": {"default": null}})).is_empty());
}
