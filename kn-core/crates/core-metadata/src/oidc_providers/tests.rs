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

fn facts(name: &str, permissions: &[&str], assignable: &[&str]) -> crate::ceiling::ProfileFacts {
    crate::ceiling::ProfileFacts {
        id: Uuid::nil(),
        name: name.to_owned(),
        permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
        assignable: assignable.iter().map(|p| (*p).to_owned()).collect(),
        service: false,
    }
}

/// Kn-dev spec p9/09 R14: a node-bound provider names a ceiling and no `emailDomains`, a
/// tenant-wide one no ceiling; each named profile passes spec p9/07 R6 with the ceiling as the
/// granter, or is refused at its pointer.
#[test]
fn ceiling_checks_every_rule() {
    let node = "019a4b2c-3d4e-7f50-8a61-000000000d02";
    let provisioning = json!({"create": true, "reapply": true, "attributes": {},
        "profile": {"rules": [{"claim": "/groups", "oneOf": ["staff"], "profile": "Staff"}], "default": "Customer"}});
    // Node-bound without a ceiling, with emailDomains: both refused; no PROVISIONING_DOMAINS.
    let mut bound = provider();
    bound.insert("orgNodeId".into(), json!(node));
    let mut with_domains = provisioning.clone();
    with_domains["emailDomains"] = json!(["customer.example"]);
    bound.insert("provisioning".into(), with_domains);
    let found = codes(&bound);
    assert!(
        found.contains(&("provisioning/ceiling".into(), CEILING_REQUIRED.into())),
        "{found:?}"
    );
    assert!(
        found.contains(&("provisioning/emailDomains".into(), NOT_APPLICABLE.into())),
        "{found:?}"
    );
    assert!(!found.iter().any(|(_, c)| c == PROVISIONING_DOMAINS), "{found:?}");
    // Node-bound with a ceiling and no emailDomains: the shape passes.
    let mut ceilinged = provisioning.clone();
    ceilinged["ceiling"] = json!("Customer Admin");
    bound.insert("provisioning".into(), ceilinged.clone());
    assert_eq!(codes(&bound), Vec::<(String, String)>::new());
    // Tenant-wide with a ceiling: notApplicable.
    let mut wide = provider();
    let mut wide_provisioning = ceilinged.clone();
    wide_provisioning["emailDomains"] = json!(["customer.example"]);
    wide.insert("provisioning".into(), wide_provisioning);
    assert_eq!(
        codes(&wide),
        vec![("provisioning/ceiling".to_owned(), NOT_APPLICABLE.to_owned())]
    );
    // The judge: each named profile against the ceiling, at its pointer.
    let ceiling = facts(
        "Customer Admin",
        &["MANAGE_USERS", "API_ACCESS"],
        &["Staff", "Customer"],
    );
    let named = provisioning_profiles(&ceilinged);
    assert_eq!(
        named.iter().map(|(at, _)| at.as_str()).collect::<Vec<_>>(),
        ["provisioning/profile/rules/0/profile", "provisioning/profile/default"]
    );
    let passing = vec![
        (named[0].0.clone(), Some(facts("Staff", &["API_ACCESS"], &[]))),
        (named[1].0.clone(), Some(facts("Customer", &[], &[]))),
        // A name that is no profile is the reference guard's.
        ("provisioning/profile/rules/1/profile".to_owned(), None),
    ];
    assert!(ceiling_problems(&ceiling, &passing).is_empty());
    let refused = vec![
        (named[0].0.clone(), Some(facts("Staff", &["MODIFY_ALL_DATA"], &[]))),
        (named[1].0.clone(), Some(facts("Root Admin", &[], &[]))),
    ];
    let errors = ceiling_problems(&ceiling, &refused);
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0].field.as_deref(), Some("provisioning/profile/rules/0/profile"));
    assert_eq!(errors[0].code(), PROFILE_ABOVE_CEILING);
    assert_eq!(errors[0].meta["reason"], json!("exceeds-permissions"));
    assert_eq!(errors[0].meta["permissions"], json!(["MODIFY_ALL_DATA"]));
    assert_eq!(errors[1].field.as_deref(), Some("provisioning/profile/default"));
    assert_eq!(errors[1].meta["reason"], json!("not-listed"));
}

/// Kn-dev spec p9/09 R14: `meta.reason` is the first of `not-listed`, `exceeds-permissions`,
/// `exceeds-ceiling`.
#[test]
fn reason_order() {
    let ceiling = facts("Customer Admin", &["API_ACCESS"], &["Staff"]);
    let reason = |target: crate::ceiling::ProfileFacts| {
        ceiling_problems(&ceiling, &[("at".to_owned(), Some(target))])
            .first()
            .map(|e| e.meta["reason"].clone())
    };
    // All three fail: not-listed first.
    assert_eq!(
        reason(facts("Other", &["MANAGE_USERS"], &["Root"])),
        Some(json!("not-listed"))
    );
    // Listed, both others fail: exceeds-permissions.
    assert_eq!(
        reason(facts("Staff", &["MANAGE_USERS"], &["Root"])),
        Some(json!("exceeds-permissions"))
    );
    // Listed, permissions held: exceeds-ceiling, naming the wider profiles.
    let wider = ceiling_problems(
        &ceiling,
        &[("at".to_owned(), Some(facts("Staff", &["API_ACCESS"], &["Root"])))],
    );
    assert_eq!(wider[0].meta["reason"], json!("exceeds-ceiling"));
    assert_eq!(wider[0].meta["profiles"], json!(["Root"]));
    // A service or delegation profile is never granted.
    let mut service = facts("Staff", &[], &[]);
    service.service = true;
    assert_eq!(reason(service), Some(json!("not-listed")));
    assert_eq!(reason(facts("Staff", &[], &[])), None);
}

/// Kn-dev spec p10/14 R1: `activatePending` needs `linkRule: verified-email`.
#[test]
fn activate_pending_needs_verified_email() {
    let mut record = provider();
    record.insert("activatePending".into(), json!(true));
    assert_eq!(
        codes(&record),
        vec![("activatePending".to_owned(), ACTIVATE_NEEDS_VERIFIED_EMAIL.to_owned())]
    );
    record.insert("linkRule".into(), json!("verified-email"));
    assert_eq!(codes(&record), vec![]);
    record.insert("activatePending".into(), json!(false));
    record.insert("linkRule".into(), json!("never"));
    assert_eq!(codes(&record), vec![]);
}

/// Kn-dev spec p10/14 R15: `acrValues` holds at most 5 unique strings of 1-255 characters.
#[test]
fn acr_values_shape() {
    let mut record = provider();
    for good in [json!([]), json!(["a", "b"]), json!(["1", "2", "3", "4", "5"])] {
        record.insert("acrValues".into(), good);
        assert_eq!(codes(&record), vec![]);
    }
    for bad in [
        json!(["a", "a"]),
        json!(["1", "2", "3", "4", "5", "6"]),
        json!([""]),
        json!([1]),
        json!("a"),
    ] {
        record.insert("acrValues".into(), bad);
        assert_eq!(codes(&record).len(), 1);
    }
    record.insert("acrValues".into(), json!(["x".repeat(256)]));
    assert_eq!(codes(&record).len(), 1);
}

/// Kn-dev spec p10/14 R5, R7: `placement` is refused on a node-bound provider; a placed
/// tenant-wide provider names a ceiling; `claim` goes with `by: claim` only.
#[test]
fn placement_rules() {
    let base = json!({"create": false, "reapply": true, "profile": {"default": "Standard User"}});
    let with = |extra: Value| {
        let mut value = base.clone();
        for (k, v) in extra.as_object().unwrap() {
            value[k] = v.clone();
        }
        let mut record = provider();
        record.insert("provisioning".to_owned(), value);
        codes(&record)
    };
    assert_eq!(with(json!({})), vec![]);
    assert_eq!(with(json!({"placement": {"by": "root"}})), vec![]);
    assert_eq!(
        with(json!({"placement": {"by": "claim", "claim": "/org"}})),
        vec![("provisioning/ceiling".to_owned(), CEILING_REQUIRED.to_owned())]
    );
    assert_eq!(
        with(json!({"placement": {"by": "emailDomain"}})),
        vec![("provisioning/ceiling".to_owned(), CEILING_REQUIRED.to_owned())]
    );
    assert_eq!(
        with(json!({"placement": {"by": "claim", "claim": "/org"}, "ceiling": "System Administrator"})),
        vec![]
    );
    // `claim` is required with `by: claim` and refused otherwise.
    assert!(!with(json!({"placement": {"by": "claim"}, "ceiling": "Ops"})).is_empty());
    assert!(!with(json!({"placement": {"by": "emailDomain", "claim": "/org"}, "ceiling": "Ops"})).is_empty());
    // Node-bound: refused.
    let mut bound = provider();
    bound.insert(
        "provisioning".to_owned(),
        json!({"create": false, "reapply": true, "profile": {"default": "Standard User"},
            "ceiling": "Ops", "placement": {"by": "claim", "claim": "/org"}}),
    );
    let found = node_problems(true, &bound["provisioning"]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].field.as_deref(), Some("provisioning/placement"));
}
