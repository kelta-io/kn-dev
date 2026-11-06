#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use kn_audit::catalog;
use kn_audit::details::problems_for;

use super::*;

/// C1: every detail type kn-identity writes conforms to the kn-protocol schema of its entry.
#[test]
fn details_schemas_match_catalog() {
    assert_eq!(problems_for(PRODUCER), Vec::<String>::new());
}

/// B2: the subjects cover exactly this producer's entries.
#[test]
fn publish_subjects_cover_exactly_its_entries() {
    let prefixes: BTreeSet<String> = catalog::ENTRIES
        .iter()
        .filter(|e| e.produced_by(PRODUCER))
        .map(|e| {
            let (head, _) = e.name.split_once('.').unwrap();
            format!("kn.audit.*.{head}.>")
        })
        .collect();
    let granted: BTreeSet<String> = PUBLISH_SUBJECTS.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(prefixes, granted);
    assert!(!PUBLISH_SUBJECTS.contains(&"kn.audit.>"));
}

/// R7: API-token activity is never a sign-in: the entry's methods are the password's alone.
#[test]
fn service_api_token_has_no_sign_in_succeeded_event() {
    use crate::oidc::signin::{DIRECT_LOGIN, PASSWORD};
    assert_eq!([PASSWORD, DIRECT_LOGIN], ["password", "direct-login"]);
    let entries = kn_audit::catalog::file_entries().unwrap();
    let entry = entries
        .iter()
        .find(|entry| entry.event_type == "sign-in.succeeded")
        .unwrap();
    let schema = entry.details_schema.as_ref().unwrap();
    assert_eq!(
        schema["properties"]["method"]["enum"],
        serde_json::json!([PASSWORD, DIRECT_LOGIN])
    );
}

/// C11: a platform admin's ids stay out of the tenant's event, in the header only.
#[test]
fn platform_admin_actor_has_no_ids_in_tenant_event() {
    let (tenant, home, admin, user) = (
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
    );
    let acting = links::Acting::caller(tenant, (home, admin));
    let event = acting
        .on(events::claim_link_created(
            user,
            uuid::Uuid::now_v7(),
            "2026-11-07T00:00:00Z".to_owned(),
        ))
        .build()
        .unwrap();
    let payload = serde_json::to_value(event.payload()).unwrap();
    assert_eq!(payload["actor"]["type"], "platform-admin");
    assert!(!payload.to_string().contains(&admin.to_string()));
    assert!(!payload.to_string().contains(&home.to_string()));
}

/// R6: a caller of the event's tenant is a user.
#[test]
fn a_tenant_caller_is_a_user() {
    let (tenant, user) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let event = links::Acting::caller(tenant, (tenant, user))
        .on(events::claim_link_revoked(user, uuid::Uuid::now_v7(), "superseded"))
        .build()
        .unwrap();
    let payload = serde_json::to_value(event.payload()).unwrap();
    assert_eq!(payload["actor"]["type"], "user");
}
