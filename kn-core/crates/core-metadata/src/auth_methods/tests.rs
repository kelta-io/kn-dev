#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn row(value: Value) -> Record {
    value.as_object().unwrap().clone()
}

fn seeded() -> Record {
    row(
        json!({"name": "password", "kind": "password", "position": 100, "enabled": true,
        "userTypes": ["INTERNAL", "PORTAL"], "mfa": {"required": "never"}}),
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

/// p5/02 C5, p5/05 C2: every value `auth-method-mfa.v1` accepts passes its shape and survives a
/// JSON round trip unchanged, and each is served; the schema refuses what it must.
#[test]
fn mfa_schema_round_trips_every_value() {
    let accepted = [
        json!({"required": "never"}),
        json!({"required": "always"}),
        json!({"required": "profiles", "profiles": ["Admins", "System Administrator"]}),
    ];
    for mfa in accepted {
        let text = serde_json::to_string(&mfa).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, mfa);
        assert!(crate::theme::shape("mfa", MFA_SCHEMA_ID, &back).is_empty(), "{back}");
        let mut record = seeded();
        record.insert("mfa".into(), back.clone());
        let found = codes(&record);
        assert!(found.is_empty(), "{found:?}");
    }
    let refused = [
        json!({}),
        json!({"required": "sometimes"}),
        json!({"required": "never", "profiles": ["Admins"]}),
        json!({"required": "profiles"}),
        json!({"required": "profiles", "profiles": []}),
        json!({"required": "profiles", "profiles": ["a", "a"]}),
        json!({"required": "never", "extra": true}),
        json!("never"),
    ];
    for mfa in refused {
        let mut record = seeded();
        record.insert("mfa".into(), mfa.clone());
        let found = codes(&record);
        assert!(!found.is_empty(), "{mfa} must be refused");
        assert!(
            found
                .iter()
                .all(|(field, code)| field.starts_with("mfa") && code != NOT_SERVED),
            "{mfa}: {found:?}"
        );
    }
}

#[test]
fn the_seeded_row_has_no_problem() {
    assert!(problems(&seeded()).is_empty());
}

#[test]
fn an_unserved_user_type_is_refused_at_its_index() {
    let mut record = seeded();
    record.insert("userTypes".into(), json!(["INTERNAL", "PORTAL", "ROBOT"]));
    assert_eq!(codes(&record), vec![("userTypes/2".to_owned(), NOT_SERVED.to_owned())]);
    record.insert("userTypes".into(), json!(["PORTAL"]));
    assert!(codes(&record).is_empty(), "PORTAL alone is served");
    record.insert("userTypes".into(), json!([]));
    assert_eq!(codes(&record), vec![("userTypes".to_owned(), "minItems".to_owned())]);
    record.insert("userTypes".into(), json!(["INTERNAL", "INTERNAL"]));
    assert_eq!(codes(&record), vec![("userTypes".to_owned(), "uniqueItems".to_owned())]);
}

#[test]
fn a_provider_on_a_password_method_is_refused() {
    let mut record = seeded();
    record.insert("provider".into(), json!("okta"));
    assert_eq!(
        codes(&record),
        vec![("provider".to_owned(), PROVIDER_UNEXPECTED.to_owned())]
    );
    record.insert("provider".into(), Value::Null);
    assert!(codes(&record).is_empty());
}

#[test]
fn locks_out_needs_an_enabled_internal_row() {
    let enabled = seeded();
    let mut disabled = seeded();
    disabled.insert("enabled".into(), json!(false));
    assert!(!locks_out([&enabled]));
    assert!(locks_out([&disabled]));
    assert!(locks_out(std::iter::empty()));
    assert!(!locks_out([&disabled, &enabled]));
    let mut portal = seeded();
    portal.insert("userTypes".into(), json!(["PORTAL"]));
    assert!(locks_out([&portal]), "a PORTAL-only method keeps no INTERNAL sign-in");
}

#[test]
fn the_lockout_error_names_the_user_type() {
    let error = lockout_error();
    assert_eq!(error.status(), 409);
    let WriteError::Conflict { code, meta, .. } = error else {
        panic!("a conflict");
    };
    assert_eq!(code, LOCKOUT);
    assert_eq!(meta["userType"], "INTERNAL");
}

/// kn-dev spec p5/10: `magic-link` serves `PORTAL` only (Q2), names no provider and serves only
/// the MFA rule `never`.
#[test]
fn a_magic_link_method_serves_portal_only() {
    let mut record = row(
        json!({"name": "magic-link", "kind": "magic-link", "position": 100, "enabled": true,
        "userTypes": ["PORTAL"], "mfa": {"required": "never"}}),
    );
    assert!(codes(&record).is_empty(), "{:?}", codes(&record));
    record.insert("userTypes".into(), json!(["PORTAL", "INTERNAL"]));
    assert_eq!(codes(&record), vec![("userTypes/1".to_owned(), NOT_SERVED.to_owned())]);
    record.insert("userTypes".into(), json!(["PORTAL"]));
    record.insert("provider".into(), json!("acc-none"));
    assert_eq!(
        codes(&record),
        vec![("provider".to_owned(), PROVIDER_UNEXPECTED.to_owned())]
    );
    record.remove("provider");
    record.insert("mfa".into(), json!({"required": "always"}));
    assert_eq!(codes(&record), vec![("mfa/required".to_owned(), NOT_SERVED.to_owned())]);
}

/// kn-dev spec p5/10: a `magic-link` row neither satisfies nor trips the planned lockout guard,
/// even with its `userTypes` left out (its default would read as `INTERNAL`).
#[test]
fn a_magic_link_row_never_counts_for_the_lockout_guard() {
    let magic = row(json!({"name": "magic-link", "kind": "magic-link", "enabled": true}));
    assert!(locks_out([&magic]));
    assert!(!locks_out([&magic, &seeded()]));
}

fn oidc(mfa: Value) -> Record {
    row(
        json!({"name": "idp-sign-in", "kind": "oidc", "provider": "idp", "position": 50,
        "userTypes": ["INTERNAL"], "mfa": mfa}),
    )
}

/// p5/05 C3, C2 step 4b: `acceptAmr` passes on an `oidc` method and is `AUTH_METHOD_NOT_SERVED`
/// at `mfa/acceptAmr` on any other kind; a single-factor value is the schema's refusal.
#[test]
fn accept_amr_is_served_only_on_oidc() {
    let mfa = json!({"required": "always", "acceptAmr": ["otp", "hwk"]});
    assert!(codes(&oidc(mfa.clone())).is_empty());
    let mut password = seeded();
    password.insert("mfa".into(), mfa);
    assert_eq!(
        codes(&password),
        vec![("mfa/acceptAmr".to_owned(), NOT_SERVED.to_owned())]
    );
    let found = codes(&oidc(json!({"required": "always", "acceptAmr": ["pwd"]})));
    assert!(
        !found.is_empty() && found.iter().all(|(f, c)| f.starts_with("mfa") && c != NOT_SERVED),
        "{found:?}"
    );
}

/// p10/14 R13: `acceptAcr` passes on an `oidc` method and is `AUTH_METHOD_NOT_SERVED` on a
/// `password` method; an empty list and a 256-character value are the schema's refusal.
#[test]
fn accept_acr_is_served_only_on_oidc() {
    let mfa = json!({"required": "always", "acceptAcr": ["urn:mfa", "loa3"], "acceptAmr": ["otp"]});
    assert!(codes(&oidc(mfa.clone())).is_empty());
    let mut password = seeded();
    password.insert("mfa".into(), json!({"required": "always", "acceptAcr": ["loa3"]}));
    assert_eq!(
        codes(&password),
        vec![("mfa/acceptAcr".to_owned(), NOT_SERVED.to_owned())]
    );
    for bad in [json!([]), json!(["a".repeat(256)])] {
        let found = codes(&oidc(json!({"required": "always", "acceptAcr": bad})));
        assert!(!found.is_empty() && found.iter().all(|(f, c)| f.starts_with("mfa") && c != NOT_SERVED));
    }
    let mut body = oidc(json!({"required": "always", "acceptAcr": ["b", "a"]}));
    sort_sets(&mut body);
    assert_eq!(body["mfa"]["acceptAcr"], json!(["a", "b"]));
}

/// p5/05 C3: `mfa.acceptAmr` and `mfa.profiles` are sorted on write.
#[test]
fn the_rule_sets_are_sorted_on_write() {
    let mut body =
        oidc(json!({"required": "profiles", "profiles": ["Ops", "Admins"], "acceptAmr": ["otp", "hwk", "mfa"]}));
    sort_sets(&mut body);
    assert_eq!(body["mfa"]["profiles"], json!(["Admins", "Ops"]));
    assert_eq!(body["mfa"]["acceptAmr"], json!(["hwk", "mfa", "otp"]));
}
