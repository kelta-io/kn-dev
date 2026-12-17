#![allow(clippy::unwrap_used)]

use jiff::Timestamp;
use uuid::Uuid;

use super::*;

fn row(reason: Option<&str>, source_live: bool) -> Impersonation {
    Impersonation {
        id: Uuid::now_v7(),
        user_id: Uuid::now_v7(),
        actor_user_id: Uuid::now_v7(),
        source_grant_id: Uuid::now_v7(),
        mode: READ_ONLY.to_owned(),
        reason: "A support ticket".to_owned(),
        assignment: Uuid::now_v7(),
        node: Uuid::now_v7(),
        created_at: Timestamp::UNIX_EPOCH,
        expires_at: Timestamp::UNIX_EPOCH,
        revoked_at: reason.map(|_| Timestamp::UNIX_EPOCH),
        revoke_reason: reason.map(str::to_owned),
        audited_at: None,
        source_assignment: None,
        source_node: None,
        source_live,
    }
}

/// R44, R49, R53: every way an impersonation ends has one `impersonation.ended` reason from the
/// catalog's list, and an unrevoked one that is past its `exp` is `expired`.
#[test]
fn every_ending_has_a_catalog_reason() {
    let active = EndContext { actor_active: true };
    let gone = EndContext { actor_active: false };
    let cases = [
        (None, true, active, "expired"),
        (Some("impersonation-ended"), true, active, "ended"),
        (Some("impersonation-superseded"), true, active, "superseded"),
        (Some("impersonation-disabled"), true, active, "disabled"),
        (Some("impersonation-permission-lost"), true, active, "permission-lost"),
        (Some("user-anonymized"), true, active, "user-anonymized"),
        (Some("user-inactive"), true, gone, "actor-inactive"),
        (Some("user-inactive"), true, active, "target-inactive"),
        (Some("sign-out"), false, active, "actor-session-ended"),
        (Some("password-change"), false, active, "actor-session-ended"),
        (Some("assignment-removed"), true, active, "target-inactive"),
        (Some("node-suspended"), true, active, "target-inactive"),
    ];
    for (reason, source_live, context, expected) in cases {
        assert_eq!(ended_reason(&row(reason, source_live), context), expected, "{reason:?}");
    }
}

/// R58: no outcome label is a user, an actor or free text.
#[test]
fn refusal_outcomes_are_a_closed_set() {
    assert_eq!(refusal_outcome("IMPERSONATION_DISABLED"), "disabled");
    assert_eq!(
        refusal_outcome("REAUTHENTICATION_REQUIRED"),
        "reauthentication-required"
    );
    assert_eq!(refusal_outcome("anything else"), "other");
}
