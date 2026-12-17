#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use kn_jose::SigningKey;
use kn_jose::call::Caller;

const ISSUER: &str = "https://platform.test/api/modules";
const NOW: i64 = 1_800_000_000;
const TENANT: &str = "0190f1d2-0000-7000-8000-000000000001";
const USER: &str = "0190f1d2-0000-7000-8000-0000000000aa";
const NODE: &str = "0190f1d2-0000-7000-8000-0000000000bb";
const ASSIGNMENT: &str = "0190f1d2-0000-7000-8000-0000000000cc";

fn key() -> SigningKey {
    SigningKey::generate().unwrap().0
}

fn keys(key: &SigningKey) -> KeySet {
    KeySet::new(vec![key.public_key().clone()])
}

fn caller(user_type: &str) -> Caller {
    Caller {
        sub: USER.to_owned(),
        user_type: user_type.to_owned(),
        source: None,
        via: None,
        nid: Some(NODE.to_owned()),
        aid: Some(ASSIGNMENT.to_owned()),
    }
}

fn claims(path: &str, caller: Option<Caller>) -> CallClaims {
    CallClaims {
        iss: ISSUER.to_owned(),
        aud: "kn-native://kn-files".to_owned(),
        sub: "kn-files".to_owned(),
        tenant_id: Some(TENANT.to_owned()),
        tenant_slug: Some("a".to_owned()),
        kpv: PROTOCOL_VERSION,
        htm: "POST".to_owned(),
        htu: format!("kn-native://kn-files{path}"),
        body_sha256: "x".to_owned(),
        hct: None,
        idk: None,
        ath: None,
        pth: None,
        iat: NOW - 1,
        exp: NOW + 29,
        jti: "j".to_owned(),
        caller,
        route: None,
        scope: None,
    }
}

fn signed(key: &SigningKey, claims: &CallClaims) -> String {
    key.sign(CALL_TYP, claims).unwrap()
}

fn route() -> CallClaims {
    claims("/routes/attachments", Some(caller("INTERNAL")))
}

#[test]
fn caller_and_tenant_come_from_the_assertion() {
    let key = key();
    let forwarded = verify(&signed(&key, &route()), &keys(&key), ISSUER, NOW).unwrap();
    assert_eq!(forwarded.tenant, TenantId::parse(TENANT).unwrap());
    assert_eq!(
        forwarded.principal,
        Principal::User(crate::testing::parse_any(USER).unwrap())
    );
    assert_eq!(forwarded.module_id, "kn-files");
    // A body naming a tenant or a user is refused before anything else.
    for extra in [r#","tenant":"x""#, r#","user":"x""#, r#","tenantId":"x""#] {
        let body = format!(r#"{{"assertion":"a","collection":"c","records":["r"],"action":"read"{extra}}}"#);
        let error = parse(body.as_bytes()).err().unwrap();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    }
    let ok = parse(br#"{"assertion":"a","collection":"c","records":["r"],"action":"exists"}"#).unwrap();
    assert_eq!(ok.action, Action::Exists);
    assert!(parse(br#"{"assertion":"a","collection":"c","records":[],"action":"read"}"#).is_err());
    let many = format!(
        r#"{{"assertion":"a","collection":"c","records":[{}],"action":"read"}}"#,
        vec!["\"r\""; MAX_RECORDS + 1].join(",")
    );
    assert!(parse(many.as_bytes()).is_err());
}

#[test]
fn a_forged_expired_or_foreign_audience_assertion_is_401() {
    let key = key();
    let set = keys(&key);
    let unauthorized = |token: &str| matches!(verify(token, &set, ISSUER, NOW), Err(Refusal::Unauthorized(_)));
    // Forged: signed by another key, or tampered.
    assert!(unauthorized(&signed(&self::key(), &route())));
    let token = signed(&key, &route());
    let mut parts: Vec<&str> = token.split('.').collect();
    let other = signed(&key, &claims("/routes/x", Some(caller("PORTAL"))));
    let other_claims = other.split('.').nth(1).unwrap();
    parts[1] = other_claims;
    let tampered = format!("{}.{}.{}", parts[0], parts[1], token.split('.').nth(2).unwrap());
    // `other` has the same header; swapping claims under the first signature fails it.
    assert!(unauthorized(&tampered));
    assert!(unauthorized("not.a.jws"));
    // Expired: at `exp` already, and an `iat` past the skew.
    let mut expired = route();
    expired.exp = NOW;
    expired.iat = NOW - 30;
    assert!(unauthorized(&signed(&key, &expired)));
    let mut future = route();
    future.iat = NOW + MAX_SKEW_SECONDS + 1;
    future.exp = future.iat + 30;
    assert!(unauthorized(&signed(&key, &future)));
    let mut long = route();
    long.exp = long.iat + MAX_LIFETIME_SECONDS + 1;
    assert!(unauthorized(&signed(&key, &long)));
    // Foreign: another issuer, another protocol version, a non-native audience, an install's
    // native call, a platform-scope call, no tenant.
    assert!(matches!(
        verify(&token, &set, "https://other.test/api/modules", NOW),
        Err(Refusal::Unauthorized(_))
    ));
    let mut kpv = route();
    kpv.kpv = 1;
    assert!(unauthorized(&signed(&key, &kpv)));
    let mut http = route();
    http.aud = "https://module.test".to_owned();
    http.htu = "https://module.test/routes/attachments".to_owned();
    assert!(unauthorized(&signed(&key, &http)));
    let mut install = route();
    install.sub = "0190f1d2-0000-7000-8000-0000000000bb".to_owned();
    assert!(unauthorized(&signed(&key, &install)));
    let mut platform = route();
    platform.scope = Some(call::PLATFORM_SCOPE.to_owned());
    assert!(unauthorized(&signed(&key, &platform)));
    let mut tenantless = route();
    tenantless.tenant_id = None;
    assert!(unauthorized(&signed(&key, &tenantless)));
    // A withdrawn version or a module without the capability: the manifest check.
    assert!(declares_record_access(Some(&json!({"recordAccess": true}))));
    assert!(!declares_record_access(Some(&json!({"recordAccess": "true"}))));
    assert!(!declares_record_access(Some(&json!({}))));
    assert!(!declares_record_access(None));
}

#[test]
fn the_same_assertion_may_ask_twice_within_its_lifetime() {
    let key = key();
    let set = keys(&key);
    let token = signed(&key, &route());
    let first = verify(&token, &set, ISSUER, NOW).unwrap();
    let second = verify(&token, &set, ISSUER, NOW + 20).unwrap();
    assert_eq!(first, second);
    // Never past `exp`.
    assert!(verify(&token, &set, ISSUER, NOW + 29).is_err());
}

#[test]
fn the_principal_follows_the_call_kind() {
    let key = key();
    let set = keys(&key);
    let user = crate::testing::parse_any(USER).unwrap();
    let portal = verify(
        &signed(&key, &claims("/routes", Some(caller("PORTAL")))),
        &set,
        ISSUER,
        NOW,
    )
    .unwrap();
    assert_eq!(portal.principal, Principal::User(user));
    let mut service = caller("SERVICE");
    service.source = Some(call::SOURCE_PORT.to_owned());
    let port = verify(
        &signed(&key, &claims("/ports/kn-files.attachments/create", Some(service))),
        &set,
        ISSUER,
        NOW,
    )
    .unwrap();
    // The signed `caller.sub`, never a body member.
    assert_eq!(port.principal, Principal::Service(user));
    let job = verify(&signed(&key, &claims("/jobs/sweep", None)), &set, ISSUER, NOW).unwrap();
    assert_eq!(job.principal, Principal::Job);
}

#[test]
fn refusals_are_403() {
    let key = key();
    let set = keys(&key);
    let forbidden = |claims: &CallClaims| {
        matches!(
            verify(&signed(&key, claims), &set, ISSUER, NOW),
            Err(Refusal::Forbidden(_))
        )
    };
    // A SYSTEM caller, on a route or a port.
    assert!(forbidden(&claims("/routes/x", Some(caller("SYSTEM")))));
    assert!(forbidden(&claims("/ports/p/op", Some(caller("SYSTEM")))));
    // A user on a port, an install on a route, no caller.
    assert!(forbidden(&claims("/ports/p/op", Some(caller("INTERNAL")))));
    assert!(forbidden(&claims("/routes/x", Some(caller("SERVICE")))));
    assert!(forbidden(&claims("/routes/x", None)));
    // Another path.
    assert!(forbidden(&claims("/actions/a", Some(caller("INTERNAL")))));
    assert!(forbidden(&claims("/lifecycle", None)));
    assert!(forbidden(&claims("/routesx", Some(caller("INTERNAL")))));
    // `exists` on a route or a port.
    let user = Principal::User(Uuid::nil());
    let service = Principal::Service(Uuid::nil());
    assert!(!may_ask(user, Action::Exists));
    assert!(!may_ask(service, Action::Exists));
    assert!(may_ask(user, Action::Read) && may_ask(service, Action::Update));
}

#[test]
fn a_job_assertion_may_only_ask_exists() {
    assert!(may_ask(Principal::Job, Action::Exists));
    assert!(!may_ask(Principal::Job, Action::Read));
    assert!(!may_ask(Principal::Job, Action::Update));
}

/// Kn-dev spec p9/03 R39: a user's route call carries the binding of the request it serves; one
/// without it is refused, and a port call's install has none.
#[test]
fn a_route_call_names_the_callers_binding() {
    let key = key();
    let forwarded = verify(&signed(&key, &route()), &keys(&key), ISSUER, NOW).unwrap();
    let binding = forwarded.binding.unwrap();
    assert_eq!(binding.node, crate::testing::parse_any(NODE).unwrap());
    assert_eq!(binding.assignment, crate::testing::parse_any(ASSIGNMENT).unwrap());
    for strip in [true, false] {
        let mut unbound = caller("INTERNAL");
        if strip {
            unbound.nid = None;
        } else {
            unbound.aid = Some("not-a-uuid".to_owned());
        }
        let refused = verify(
            &signed(&key, &claims("/routes/x", Some(unbound))),
            &keys(&key),
            ISSUER,
            NOW,
        );
        assert_eq!(
            refused.unwrap_err(),
            Refusal::Forbidden("a route call without the caller's org binding")
        );
    }
    let mut service = caller("SERVICE");
    service.source = Some(kn_jose::call::SOURCE_PORT.to_owned());
    let port = verify(
        &signed(&key, &claims("/ports/p/op", Some(service))),
        &keys(&key),
        ISSUER,
        NOW,
    )
    .unwrap();
    assert!(port.binding.is_none());
}

/// Kn-dev spec p9/12 R36: a purged record in a live export's ledger `exists`; it is `read` by its
/// requester at the requesting assignment only (not through a delegation, not by another user,
/// an install or at another assignment), and never `update`d. An id not in the ledger keeps
/// the decision's answer.
#[test]
fn purged_record_answers_from_the_ledger() {
    let purged = Uuid::now_v7();
    let other_id = Uuid::now_v7();
    let prefix = kn_wire_id::Prefix::parse("doc").unwrap();
    let purged_id = kn_wire_id::encode(prefix, purged);
    let other_wire_id = kn_wire_id::encode(prefix, other_id);
    let requester = crate::testing::parse_any(USER).unwrap();
    let assignment = crate::testing::parse_any(ASSIGNMENT).unwrap();
    let node = crate::testing::parse_any(NODE).unwrap();
    let held = [(purged, requester, assignment)];
    let forwarded = |principal: Principal, via: Option<Uuid>, assignment: Uuid| Forwarded {
        module_id: "kn-files".to_owned(),
        tenant: TenantId::parse(TENANT).unwrap(),
        principal,
        via,
        binding: Some(kn_service::assertion::Binding { node, assignment }),
    };
    let decided = || json!({"records": [{"id": purged_id, "allowed": false}, {"id": other_wire_id, "allowed": true}]});
    let answer = |action: Action, f: &Forwarded| {
        let mut body = decided();
        apply_ledger(&mut body, &held, action, f);
        (
            body["records"][0]["allowed"].clone(),
            body["records"][1]["allowed"].clone(),
        )
    };
    let own = forwarded(Principal::User(requester), None, assignment);
    assert_eq!(answer(Action::Read, &own), (json!(true), json!(true)));
    assert_eq!(answer(Action::Update, &own), (json!(false), json!(true)));
    let elsewhere = forwarded(Principal::User(requester), None, Uuid::now_v7());
    assert_eq!(answer(Action::Read, &elsewhere).0, json!(false));
    let delegated = forwarded(Principal::User(requester), Some(Uuid::now_v7()), assignment);
    assert_eq!(answer(Action::Read, &delegated).0, json!(false));
    let someone = forwarded(Principal::User(Uuid::now_v7()), None, assignment);
    assert_eq!(answer(Action::Read, &someone).0, json!(false));
    let install = forwarded(Principal::Service(Uuid::now_v7()), None, assignment);
    assert_eq!(answer(Action::Read, &install).0, json!(false));
    // A job's `exists`.
    let mut body = json!({"collectionExists": false, "records": [{"id": purged_id, "exists": false}, {"id": other_wire_id, "exists": false}]});
    apply_ledger(
        &mut body,
        &held,
        Action::Exists,
        &forwarded(Principal::Job, None, assignment),
    );
    assert_eq!(body["collectionExists"], json!(true));
    assert_eq!(body["records"][0]["exists"], json!(true));
    assert_eq!(body["records"][1]["exists"], json!(false));
}
