//! The denial path end to end (kn-dev spec p2/11 → Edge reports, C6, R8): the pipeline's route
//! check, the reporter and a fake core.

#![allow(clippy::unwrap_used)]

use std::time::Duration;

use jiff::Timestamp;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::reporter::{DROPPED_CORE_UNAVAILABLE, ReportItem};
use crate::pipeline::{Decision, Edge, Phase, Reply};
use crate::settings;
use crate::testing::{self, EdgeBuilder};

const FORBID_ALL: &str = "forbid (principal, action == Action::\"route\", resource);";

fn reply(decision: Decision) -> Reply {
    match decision {
        Decision::Reply(reply) => reply,
        _ => panic!("not a reply"),
    }
}

async fn denied(builder: &EdgeBuilder) -> Edge {
    let edge = builder.build_loaded().await;
    builder.core.set_principal_permissions(builder.user, &[]);
    edge.tenant_policies().load_all().await.unwrap();
    edge
}

async fn sent(edge: &Edge, builder: &EdgeBuilder) -> Vec<ReportItem> {
    edge.reporter().shutdown(Instant::now() + Duration::from_secs(5)).await;
    builder
        .core
        .audit_reports()
        .into_iter()
        .flat_map(|report| report.events)
        .collect()
}

fn details(item: &ReportItem) -> Value {
    serde_json::from_str(item.payload.details.get()).unwrap()
}

fn phase(item: &ReportItem) -> String {
    details(item)["coalescing"]["phase"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_route_denial_is_reported_once_per_window() {
    let builder = EdgeBuilder::new();
    let edge = denied(&builder).await;
    let head = testing::authorized(
        &builder,
        "GET",
        "/acme/api/users",
        &[("user-agent", "agent/1"), ("x-forwarded-for", "198.51.100.77")],
    );
    let mut request_id = None;
    for _ in 0..3 {
        let answer = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(answer.status, 403);
        request_id.get_or_insert(answer.headers["x-request-id"].to_str().unwrap().to_owned());
    }
    assert_eq!(edge.reporter().buffered(), 1);
    assert_eq!(edge.reporter().open_windows(), 1);
    let items = sent(&edge, &builder).await;
    assert_eq!(items.iter().map(phase).collect::<Vec<_>>(), ["first", "closed"]);
    let first = &items[0];
    assert_eq!(first.tenant_id, builder.tenant);
    assert_eq!(first.correlation_id, request_id);
    assert_eq!(first.payload.user, Some(builder.user));
    assert_eq!(first.payload.actor.user_id, Some(builder.user));
    assert_eq!(first.payload.target.as_ref().unwrap().id, "core.api");
    let client = first.payload.client.as_ref().unwrap();
    assert_eq!(client.user_agent.as_deref(), Some("agent/1"));
    assert_eq!(
        client.ip.as_deref(),
        Some(testing::head("GET", "/", &[]).peer.ip().to_string().as_str()),
        "the address the edge resolved, not an untrusted header"
    );
    let first_details = details(first);
    assert_eq!(first_details["method"], "GET");
    assert_eq!(first_details["permission"], "API_ACCESS");
    assert_eq!(first_details["authMethod"], "jwt");
    assert_eq!(details(&items[1])["repeats"], 2);
}

#[tokio::test]
async fn a_pat_denial_names_its_auth_method() {
    let builder = EdgeBuilder::new();
    let (token, _, _) = builder.core.add_pat(
        builder.tenant,
        builder.user,
        Timestamp::now().checked_add(Duration::from_secs(3600)).unwrap(),
    );
    let edge = denied(&builder).await;
    let bearer = format!("Bearer {token}");
    let head = testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]);
    assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 403);
    let items = sent(&edge, &builder).await;
    assert_eq!(details(&items[0])["authMethod"], "pat");
}

/// A `forbid` policy has no permission to name, so the event's is `null` and the policy set
/// keys the window (spec p2/11 → Keys).
#[tokio::test]
async fn a_policy_denial_has_no_permission() {
    let builder = EdgeBuilder::new();
    builder.core.set_policies(1, FORBID_ALL);
    let edge = builder.build_loaded().await;
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    let answer = reply(edge.decide(&head, Phase::Ready).await);
    assert_eq!(answer.status, 403);
    let body: Value = serde_json::from_slice(&answer.body).unwrap();
    assert_eq!(body["errors"][0]["detail"], "Access denied");
    let items = sent(&edge, &builder).await;
    assert_eq!(details(&items[0])["permission"], json!(null));
}

/// Spec p2/11 → Producer proof: a check that could not decide is no route denial. It answers
/// `503` (spec p2/14 → Convergence window) and reports nothing.
#[tokio::test]
async fn a_closed_snapshot_is_not_a_denial() {
    let builder = EdgeBuilder::new();
    let edge = builder.build_loaded().await;
    edge.tenant_policies().set_test_connected(false);
    edge.invalidate_authorization();
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 503);
    assert_eq!(edge.reporter().buffered(), 0);
    assert_eq!(edge.reporter().open_windows(), 0);
}

/// Spec p2/14's confirm-before-deny: a deny on a snapshot behind core's head is no decision. The
/// request passes on the refreshed snapshot, and nothing is reported.
#[tokio::test]
async fn a_deny_a_refresh_turns_around_is_not_reported() {
    let builder = EdgeBuilder::new();
    let edge = denied(&builder).await;
    let installed = edge.tenant_policies().version(builder.tenant).unwrap().0;
    builder.core.set_principal_permissions(builder.user, &["API_ACCESS"]);
    builder.core.set_authz_head(builder.tenant, installed + 1);
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
    assert_eq!(edge.reporter().open_windows(), 0);
    assert_eq!(edge.reporter().buffered(), 0);
}

/// An inactive user is a refused credential (`401`), and an upstream's own `403` never reaches
/// the reporter: a forwarded request records nothing.
#[tokio::test]
async fn a_refused_user_and_a_forwarded_request_are_not_denials() {
    let builder = EdgeBuilder::new();
    let edge = builder.build_loaded().await;
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
    assert_eq!(edge.reporter().open_windows(), 0);
    let inactive = builder.core.add_principal(builder.tenant, "INACTIVE", &["API_ACCESS"]);
    let token = builder.token_with(|claims| claims["sub"] = json!(inactive.to_string()));
    let bearer = format!("Bearer {token}");
    let head = testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]);
    assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 401);
    assert_eq!(edge.reporter().open_windows(), 0);
}

/// C13, Q5: the report is best-effort. Losing it, whole batch included, changes nothing about the
/// denial already answered, or the next one's.
#[tokio::test]
async fn edge_report_loss_preserves_original_denial() {
    let builder = EdgeBuilder::new();
    let edge = denied(&builder).await;
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    let before = reply(edge.decide(&head, Phase::Ready).await);

    builder.core.fail_endpoint("audit-events", true);
    assert!(edge.reporter().send_next(None).await);
    assert_eq!(edge.reporter().dropped(DROPPED_CORE_UNAVAILABLE), 1);
    assert_eq!(builder.core.audit_calls().len(), 2);

    let after = reply(edge.decide(&head, Phase::Ready).await);
    assert_eq!(after.status, before.status);
    let body = |answer: &Reply| {
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        (body["errors"][0]["code"].clone(), body["errors"][0]["detail"].clone())
    };
    assert_eq!(body(&after), body(&before));
}

/// R8 through the pipeline: core's report path may be down for good; every denial still answers.
#[tokio::test]
async fn a_full_buffer_never_changes_an_answer() {
    let builder = EdgeBuilder::new();
    builder
        .layers
        .set_platform_value(settings::AUDIT_BUFFER_MAX, json!(100));
    let users: Vec<_> = (0..150)
        .map(|_| builder.core.add_principal(builder.tenant, "ACTIVE", &[]))
        .collect();
    let edge = denied(&builder).await;
    for user in users {
        let token = builder.token_with(|claims| claims["sub"] = json!(user.to_string()));
        let bearer = format!("Bearer {token}");
        let head = testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]);
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 403);
    }
    assert_eq!(edge.reporter().buffered(), 100);
    assert_eq!(edge.reporter().dropped(super::reporter::DROPPED_BUFFER_FULL), 50);
}

/// Rule 3: `edge.audit.*` reach the reporter through the settings the handler swapped, and a
/// value outside its schema reads as the default.
#[tokio::test]
async fn settings_reach_the_reporter() {
    let builder = EdgeBuilder::new();
    builder.layers.set_platform_value(settings::AUDIT_COALESCE, json!(10));
    let edge = denied(&builder).await;
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 403);
    edge.reporter()
        .close_windows(Timestamp::now().checked_add(Duration::from_secs(11)).unwrap(), false);
    assert_eq!(edge.reporter().open_windows(), 0, "closed at the setting's 10 s");

    let builder = EdgeBuilder::new();
    builder.layers.set_platform_value(settings::AUDIT_COALESCE, json!(1));
    let edge = denied(&builder).await;
    let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
    assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 403);
    edge.reporter()
        .close_windows(Timestamp::now().checked_add(Duration::from_secs(11)).unwrap(), false);
    assert_eq!(
        edge.reporter().open_windows(),
        1,
        "1 is below the schema: the default 300 s"
    );
}
