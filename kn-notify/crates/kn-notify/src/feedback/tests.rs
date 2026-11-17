#![allow(clippy::unwrap_used, clippy::expect_used)]
//! kn-dev spec p5/13 C19: what a notification suppresses.
use super::*;
use crate::api::tests::Stack;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::Ordering;

fn bounce(recipients: &[&str]) -> String {
    let list: Vec<Value> = recipients
        .iter()
        .map(|address| json!({"emailAddress": address}))
        .collect();
    json!({
        "notificationType": "Bounce",
        "bounce": {"bounceType": "Permanent", "bounceSubType": "General", "feedbackId": "f-1", "bouncedRecipients": list},
    })
    .to_string()
}

/// C19: at most 100 recipients are taken from one notification.
#[test]
fn recipients_capped_at_100() {
    let addresses: Vec<String> = (0..150).map(|n| format!("r{n}@example.com")).collect();
    let refs: Vec<&str> = addresses.iter().map(String::as_str).collect();
    let feedback = parse_event(&bounce(&refs)).unwrap().unwrap();
    assert_eq!(feedback.recipients.len(), MAX_RECIPIENTS);
    assert_eq!(feedback.recipients[99], "r99@example.com");
    assert_eq!(feedback.reason, Reason::Bounce);
    assert_eq!(feedback.feedback_id.as_deref(), Some("f-1"));
    assert_eq!(feedback.detail.as_deref(), Some("General"));
}

/// C19: an address that is not one is skipped; the rest are lower-cased.
#[test]
fn invalid_address_skipped() {
    let feedback = parse_event(&bounce(&[
        "not an address",
        "Upper@Example.COM",
        "a\r\nb@example.com",
        "",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(feedback.recipients, ["upper@example.com"]);
    // A transient bounce, a not-spam complaint and a delivery suppress nothing.
    for ignored in [
        json!({"notificationType": "Bounce", "bounce": {"bounceType": "Transient", "bouncedRecipients": [{"emailAddress": "a@example.com"}]}}),
        json!({"notificationType": "Complaint", "complaint": {"complaintFeedbackType": "not-spam", "complainedRecipients": [{"emailAddress": "a@example.com"}]}}),
        json!({"eventType": "Delivery"}),
    ] {
        assert!(parse_event(&ignored.to_string()).unwrap().is_none());
    }
    let complaint = json!({"eventType": "Complaint", "complaint": {"complainedRecipients": [{"emailAddress": "c@example.com"}]}});
    let feedback = parse_event(&complaint.to_string()).unwrap().unwrap();
    assert_eq!(feedback.reason, Reason::Complaint);
    assert!(parse_event("not json").is_err());
}

/// C19: a write core does not take is `503` with `Retry-After`, so SNS redelivers.
#[sqlx::test(migrations = false)]
async fn core_failure_is_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    let values = stack.api.tenant_values(tenant).await.unwrap();
    stack.core.records_down.store(true, Ordering::SeqCst);
    let message = bounce(&["b@example.com"]);
    let outcome = notification(&stack.api, tenant, &message, &values).await;
    assert_eq!(outcome, Outcome::Unavailable);
    let response = answer(outcome.status());
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    assert!(stack.core.suppressions.lock().unwrap().is_empty());
    stack.core.records_down.store(false, Ordering::SeqCst);
    assert_eq!(
        notification(&stack.api, tenant, &message, &values).await,
        Outcome::Suppressed
    );
    let upsert = stack.core.upserts.lock().unwrap()[0].clone();
    assert_eq!(upsert["create"]["reason"], "BOUNCE");
    assert_eq!(
        upsert["widen"]["when"]["in"],
        json!(["UNSUBSCRIBE", "COMPLAINT", "MANUAL"])
    );
    stack.stop().await;
}
