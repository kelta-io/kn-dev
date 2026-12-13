use serde_json::json;
use uuid::Uuid;

use super::*;

fn body(value: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}

fn valid() -> serde_json::Value {
    json!({"data": {
        "type": "org-node-invitations",
        "attributes": {"email": "  Some.One@Example.COM ", "firstName": "Some", "userType": "PORTAL"},
        "relationships": {
            "orgNode": {"data": {"type": "org-nodes", "id": "0195f0a0-0000-7000-8000-000000000001"}},
            "profile": {"data": {"type": "profiles", "id": "0195f0a0-0000-7000-8000-000000000002"}},
        },
    }})
}

/// Kn-dev spec p9/07 R20: the body's email is matched lower-cased; only the given names travel.
#[test]
fn parse_reads_the_create_document() {
    let parsed = parse(&body(valid())).unwrap();
    assert_eq!(parsed.email, "some.one@example.com");
    assert_eq!(parsed.user_type, "PORTAL");
    assert_eq!(parsed.given.get("firstName"), Some(&json!("Some")));
    assert_eq!(parsed.given.len(), 1);
    assert_eq!(parsed.org_node.to_string(), "0195f0a0-0000-7000-8000-000000000001");
}

#[test]
fn user_type_defaults_to_internal() {
    let mut doc = valid();
    doc["data"]["attributes"].as_object_mut().unwrap().remove("userType");
    assert_eq!(parse(&body(doc)).unwrap().user_type, "INTERNAL");
}

#[test]
fn parse_refuses_what_the_contract_does_not_take() {
    let mut cases = Vec::new();
    let mut d = valid();
    d["data"]["attributes"]["status"] = json!("ACTIVE");
    cases.push(("/data/attributes/status", d));
    let mut d = valid();
    d["data"]["attributes"]["email"] = json!("nobody");
    cases.push(("/data/attributes/email", d));
    let mut d = valid();
    d["data"]["attributes"]["userType"] = json!("SERVICE");
    cases.push(("/data/attributes/userType", d));
    let mut d = valid();
    d["data"]["relationships"]["profile"]["data"]["type"] = json!("users");
    cases.push(("/data/relationships/profile", d));
    let mut d = valid();
    d["data"]["relationships"]["user"] = json!({"data": {"type": "users", "id": Uuid::nil()}});
    cases.push(("/data/relationships/user", d));
    let mut d = valid();
    d["data"]["id"] = json!(Uuid::nil());
    cases.push(("/data/id", d));
    for (pointer, doc) in cases {
        let error = parse(&body(doc)).unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{pointer}");
        assert_eq!(error.errors()[0]["source"]["pointer"], json!(pointer));
    }
}

#[test]
fn a_wrong_type_is_a_conflict() {
    let mut doc = valid();
    doc["data"]["type"] = json!("users");
    assert_eq!(parse(&body(doc)).unwrap_err().status(), StatusCode::CONFLICT);
}

/// R21: the answer has one shape whether the email had a user.
#[test]
fn the_answer_names_the_user_and_the_assignment() {
    let (id, user, assignment) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let doc = answer(id, user, assignment);
    assert_eq!(doc["data"]["type"], "org-node-invitations");
    assert_eq!(doc["data"]["relationships"]["user"]["data"]["id"], user.to_string());
    assert_eq!(
        doc["data"]["relationships"]["orgAssignment"]["data"]["type"],
        "org-assignments"
    );
    assert!(doc["data"].get("attributes").is_none());
}

/// R23: the limit's answer is 429 with the wait.
#[test]
fn the_limit_answers_429_with_retry_after() {
    let error = limited(120);
    assert_eq!(error.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(error.code(), INVITATION_LIMIT_EXCEEDED);
    assert_eq!(error.retry_after_secs(), Some(120));
}
