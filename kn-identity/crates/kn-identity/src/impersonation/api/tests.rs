#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn body(attributes: &Value, relationships: &Value) -> String {
    json!({"data": {"type": "impersonations", "attributes": attributes, "relationships": relationships}}).to_string()
}

fn user(id: Uuid) -> Value {
    json!({"user": {"data": {"type": "users", "id": id}}})
}

/// R39: the body's one valid shape, and its defaults.
#[test]
fn a_request_defaults_to_read_only() {
    let target = Uuid::now_v7();
    let request = parse(&body(
        &json!({"reason": "Ticket 4411, the user's invoice"}),
        &user(target),
    ))
    .unwrap();
    assert_eq!(
        request,
        Request {
            reason: "Ticket 4411, the user's invoice".to_owned(),
            mode: READ_ONLY,
            ttl: None,
            target,
            assignment: None,
        }
    );
}

/// R39: the reason is 10 to 500 characters of plain text, the mode one of two, the lifetime at
/// least 60, the user required, the assignment a resource identifier, nothing else allowed.
#[test]
fn the_body_is_refused_outside_its_bounds() {
    let target = Uuid::now_v7();
    let ok = json!({"reason": "Ticket 4411, the user's invoice"});
    let refused = |attributes: Value, relationships: Value| parse(&body(&attributes, &relationships)).unwrap_err();
    let pointer = |e: ErrorObject| format!("{:?}", e.source());
    assert_eq!(
        refused(json!({"reason": "short"}), user(target)).code(),
        "INVALID_PAYLOAD"
    );
    assert_eq!(
        refused(json!({"reason": "x".repeat(501)}), user(target)).code(),
        "INVALID_PAYLOAD"
    );
    assert_eq!(
        refused(json!({"reason": "a\u{7}bcdefghijk"}), user(target)).code(),
        "INVALID_PAYLOAD"
    );
    assert_eq!(refused(json!({}), user(target)).code(), "INVALID_PAYLOAD");
    let mut bad_mode = ok.clone();
    bad_mode["mode"] = json!("admin");
    assert!(pointer(refused(bad_mode, user(target))).contains("mode"));
    let mut short_ttl = ok.clone();
    short_ttl["ttlSeconds"] = json!(59);
    assert!(pointer(refused(short_ttl, user(target))).contains("ttlSeconds"));
    let mut extra = ok.clone();
    extra["token"] = json!("x");
    assert!(pointer(refused(extra, user(target))).contains("token"));
    assert!(pointer(refused(ok.clone(), json!({}))).contains("relationships/user"));
    let wrong_type = json!({"user": {"data": {"type": "orgs", "id": target}}});
    assert!(pointer(refused(ok.clone(), wrong_type)).contains("relationships/user"));
    let mut both = user(target);
    both["assignment"] = json!({"data": {"type": "org-assignments", "id": "not-a-uuid"}});
    assert!(pointer(refused(ok, both)).contains("relationships/assignment"));
}

/// R39: a write mode, a lifetime and an assignment parse as given.
#[test]
fn a_full_request_parses() {
    let (target, assignment) = (Uuid::now_v7(), Uuid::now_v7());
    let mut relationships = user(target);
    relationships["assignment"] = json!({"data": {"type": "org-assignments", "id": assignment}});
    let request = parse(&body(
        &json!({"reason": "Ticket 4411, the user's invoice", "mode": "read-write", "ttlSeconds": 120}),
        &relationships,
    ))
    .unwrap();
    assert_eq!(request.mode, READ_WRITE);
    assert_eq!(request.ttl, Some(120));
    assert_eq!(request.assignment, Some(assignment));
}

/// R39: the step-up window is inclusive, and a grant with no `auth_time` is never fresh.
#[test]
fn the_step_up_window() {
    let now = jiff::Timestamp::from_second(10_000).unwrap();
    let at = |ago: i64| Some(jiff::Timestamp::from_second(10_000 - ago).unwrap());
    assert!(fresh(now, at(300), 300));
    assert!(!fresh(now, at(301), 300));
    assert!(!fresh(now, None, 300));
}

/// R40: core's refusal keeps its status, its code and its `meta`.
#[test]
fn core_s_refusal_is_re_emitted() {
    let meta = json!({"reason": "permission-above-ceiling"});
    let object = core_refusal(403, "PROFILE_NOT_ASSIGNABLE", Some(&meta));
    assert_eq!(object.status(), StatusCode::FORBIDDEN);
    assert_eq!(object.code(), "PROFILE_NOT_ASSIGNABLE");
    assert_eq!(core_refusal(404, "NOT_FOUND", None).status(), StatusCode::NOT_FOUND);
    assert_eq!(
        core_refusal(409, "IMPERSONATION_DISABLED", None).status(),
        StatusCode::CONFLICT
    );
}
