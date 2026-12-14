#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn parsed(value: Value) -> Rules {
    serde_json::from_value(value).unwrap()
}

fn claims(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// C5: the first rule that holds names the profile; a list holds when it has one of the values;
/// an absent claim fails; no rule gives the default.
#[test]
fn rules_hold_in_order() {
    let rules = parsed(json!({"create": true, "reapply": true, "emailDomains": ["example.com"],
        "require": [{"claim": "/hd", "oneOf": ["example.com"]}],
        "profile": {"rules": [
            {"claim": "/groups", "oneOf": ["readers"], "profile": "Read Only"},
            {"claim": "/groups", "oneOf": ["staff", "other"], "profile": "Standard User"}],
        "default": "Minimum Access"}}));
    let both = claims(json!({"/groups": ["staff", "readers"]}));
    assert_eq!(rules.profile(&both), Some("Read Only"));
    let staff = claims(json!({"/groups": "other"}));
    assert_eq!(rules.profile(&staff), Some("Standard User"));
    assert_eq!(rules.profile(&claims(json!({}))), Some("Minimum Access"));
    assert_eq!(rules.failed_condition(&claims(json!({}))), Some("/hd"));
    assert_eq!(rules.failed_condition(&claims(json!({"/hd": "example.com"}))), None);
    assert_eq!(
        rules.failed_condition(&claims(json!({"/hd": "example.org"}))),
        Some("/hd")
    );
    assert!(rules.domain_allowed("ada@example.com"));
    assert!(!rules.domain_allowed("ada@sub.example.com"));
    assert!(!rules.domain_allowed("ada@example.org"));
}

/// C10: the default attributes, an invalid value skipped, an absent one neither written nor
/// skipped; email and status are never mapped.
#[test]
fn attributes_map_the_closed_set() {
    let rules = parsed(json!({"create": true, "reapply": false, "profile": {"default": null},
        "attributes": {"firstName": "/given_name", "locale": "/locale", "timezone": "/zoneinfo"}}));
    let (values, skipped) = rules.attributes(&claims(json!({"/given_name": "Ada", "/locale": "not a locale",
        "/email": "x@example.com"})));
    assert_eq!(values, claims(json!({"firstName": "Ada"})));
    assert_eq!(skipped, ["locale"]);
    let (values, skipped) = rules.attributes(&claims(json!({"/zoneinfo": "Europe/Amsterdam", "/locale": "en-US"})));
    assert_eq!(
        values,
        claims(json!({"locale": "en-US", "timezone": "Europe/Amsterdam"}))
    );
    assert!(skipped.is_empty());
    let defaults = parsed(json!({"create": true, "reapply": false, "profile": {"default": null}}));
    let (values, _) = defaults.attributes(&claims(json!({"/given_name": "Ada", "/family_name": "Lovelace"})));
    assert_eq!(values, claims(json!({"firstName": "Ada", "lastName": "Lovelace"})));
    assert!(!attribute_ok("timezone", "Mars/Olympus"));
    assert!(!attribute_ok("firstName", &"a".repeat(101)));
}

/// The body: the request schema's members and forms, each mode's own member.
#[test]
fn the_body_is_checked() {
    let good = json!({"mode": "create", "provider": "acme", "issuer": "https://login.example.com/acme",
        "subjectSha256": "a".repeat(64), "email": "ada@example.com", "claims": {"/groups": ["x"]}});
    assert!(parse(good.to_string().as_bytes()).is_ok());
    for (member, value) in [
        ("subjectSha256", json!("A".repeat(64))),
        ("provider", json!("Acme")),
        ("claims", json!({"groups": "x"})),
        ("userId", json!(Uuid::nil())),
        ("extra", json!(true)),
    ] {
        let mut body = good.clone();
        body[member] = value;
        let error = parse(body.to_string().as_bytes()).unwrap_err();
        assert_eq!(error.code(), INVALID_PAYLOAD, "{member}");
    }
    // A value outside the claim forms is absent, not a refusal.
    let mut odd = good.clone();
    odd["claims"] = json!({"/groups": 1, "/a": [], "/b": "x".repeat(1025), "/c": "kept"});
    assert_eq!(
        parse(odd.to_string().as_bytes()).unwrap().claims,
        claims(json!({"/c": "kept"}))
    );
    let mut reapply = good.clone();
    reapply["mode"] = json!("reapply");
    assert!(parse(reapply.to_string().as_bytes()).is_err());
    reapply.as_object_mut().unwrap().remove("email");
    reapply["userId"] = json!(Uuid::nil());
    assert!(parse(reapply.to_string().as_bytes()).is_ok());
}

/// C14: neither entry ever holds a claim value, the email, the subject's hash or a name.
#[test]
fn audit_entries_hold_no_claim_or_subject() {
    let provisioned = Provisioned {
        provider: "acme",
        status: "ACTIVE",
        profile: Some("Standard User"),
        skipped: vec!["locale"],
        org_node: None,
        assignment: None,
    };
    let remapped = Remapped {
        provider: "acme",
        changed: vec!["profileId", "firstName"],
        from_profile: Some(None),
        to_profile: Some("Standard User"),
        skipped: vec![],
        org_node: None,
        assignment: None,
    };
    // Kn-dev spec p9/09 R16, R17: a node-bound provider's entries also name the node and the
    // assignment, and nothing else.
    let node = Uuid::from_u128(7);
    let node_provisioned = Provisioned {
        provider: "acme",
        status: "PENDING_ACTIVATION",
        profile: None,
        skipped: vec![],
        org_node: Some(node),
        assignment: Some(None),
    };
    let node_remapped = Remapped {
        provider: "acme",
        changed: vec!["profileId"],
        from_profile: Some(Some("Customer")),
        to_profile: Some("Customer Admin"),
        skipped: vec![],
        org_node: Some(node),
        assignment: Some(Some(Uuid::from_u128(8))),
    };
    assert_eq!(
        serde_json::to_value(&node_provisioned).unwrap(),
        json!({"provider": "acme", "status": "PENDING_ACTIVATION", "profile": null, "skipped": [],
            "orgNode": node, "assignment": null})
    );
    let entries = [
        serde_json::to_value(&provisioned).unwrap(),
        serde_json::to_value(&remapped).unwrap(),
        serde_json::to_value(&node_provisioned).unwrap(),
        serde_json::to_value(&node_remapped).unwrap(),
    ];
    assert_eq!(
        entries[0],
        json!({"provider": "acme", "status": "ACTIVE", "profile": "Standard User", "skipped": ["locale"]})
    );
    assert_eq!(
        entries[1],
        json!({"provider": "acme", "changed": ["profileId", "firstName"], "fromProfile": null,
            "toProfile": "Standard User", "skipped": []})
    );
    let catalog = kn_audit::catalog::file_entries().unwrap();
    for (event, entry) in [
        (PROVISIONED_EVENT, &entries[0]),
        (REMAPPED_EVENT, &entries[1]),
        (PROVISIONED_EVENT, &entries[2]),
        (REMAPPED_EVENT, &entries[3]),
    ] {
        let schema = catalog
            .iter()
            .find(|e| e.event_type == event)
            .and_then(|e| e.details_schema.clone())
            .unwrap();
        let members: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        for key in entry.as_object().unwrap().keys() {
            assert!(members.contains(&key), "{event}: {key}");
        }
        for forbidden in [
            "email",
            "subject",
            "subjectSha256",
            "claims",
            "firstName",
            "lastName",
            "name",
        ] {
            assert!(!members.iter().any(|m| m.as_str() == forbidden), "{event}: {forbidden}");
        }
    }
}
