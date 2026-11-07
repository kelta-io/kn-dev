//! The pipeline over a fake ledger (kn-dev spec p2/18 §6): what spends, what never calls, and how
//! each answer reaches the client.

#![allow(clippy::unwrap_used)]

use http::StatusCode;
use http::header::RETRY_AFTER;
use jiff::{Timestamp, ToSpan};
use kn_rate::policy::{API_CALLS_PER_DAY, AUTHORITY_INSTALLED, EXEMPT_CIDRS, IP_PATH_BUDGETS, PAT_LOOKUP_PER_MINUTE};
use kn_rate::wire::{Admission, LimitingKey};
use serde_json::{Value, json};

use crate::pipeline::{Decision, Edge, ForwardPlan, Phase, Reply};
use crate::testing::{self, EdgeBuilder, RateReply};

async fn ready(builder: &EdgeBuilder) -> Edge {
    let edge = builder.build_loaded().await;
    edge.admission().tick().await;
    edge
}

fn installed(builder: &EdgeBuilder) {
    builder.layers.set_platform_value(AUTHORITY_INSTALLED, json!(true));
}

fn finite(builder: &EdgeBuilder, per_day: Value) {
    installed(builder);
    builder
        .layers
        .set_tenant_value(builder.tenant, API_CALLS_PER_DAY, per_day);
}

fn address_rule(builder: &EdgeBuilder) {
    installed(builder);
    builder.layers.set_platform_value(
        IP_PATH_BUDGETS,
        json!([{"surface": "app", "pathPrefix": "/api", "requestsPerMinute": 60, "burst": 10}]),
    );
}

fn reply(decision: Decision) -> Reply {
    match decision {
        Decision::Reply(reply) => reply,
        other => panic!("not a reply: {other:?}"),
    }
}

fn plan(decision: Decision) -> ForwardPlan {
    match decision {
        Decision::Forward(plan) => *plan,
        other => panic!("not forwarded: {other:?}"),
    }
}

fn code(reply: &Reply) -> String {
    let body: Value = serde_json::from_slice(&reply.body).unwrap();
    body["errors"][0]["code"].as_str().unwrap().to_owned()
}

fn assert_closed(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(reply), "RATE_LIMIT_UNAVAILABLE");
    assert_eq!(reply.headers[RETRY_AFTER], "1");
}

async fn member(edge: &Edge, builder: &EdgeBuilder) -> Decision {
    let head = testing::authorized(builder, "GET", "/acme/api/users", &[]);
    edge.decide(&head, Phase::Ready).await
}

fn with_pat(token: &str) -> crate::pipeline::RequestHead {
    let authorization = format!("Bearer {token}");
    testing::head("GET", "/acme/api/users", &[("authorization", authorization.as_str())])
}

#[tokio::test]
async fn unlimited_path_makes_no_admission_call_or_context() {
    let builder = EdgeBuilder::new();
    let edge = ready(&builder).await;
    plan(member(&edge, &builder).await);
    assert!(builder.core.rate_admits().is_empty());
    assert_eq!(builder.core.rate_contexts(), 0);
}

#[tokio::test]
async fn installed_authority_creates_one_context_at_startup() {
    let builder = EdgeBuilder::new();
    installed(&builder);
    let edge = ready(&builder).await;
    edge.admission().tick().await;
    assert!(edge.admission().has_context());
    assert_eq!(builder.core.rate_contexts(), 1);
}

#[tokio::test]
async fn finite_limit_on_one_tenant_leaves_another_and_readiness_open() {
    let builder = EdgeBuilder::new();
    builder
        .layers
        .set_tenant_value(builder.tenant, API_CALLS_PER_DAY, json!(100));
    let edge = ready(&builder).await;
    assert_closed(&reply(member(&edge, &builder).await));
    let probe = testing::head("GET", "/actuator/health/readiness", &[]);
    assert!(matches!(edge.decide(&probe, Phase::Ready).await, Decision::Health));
}

#[tokio::test]
async fn unknown_limit_value_is_503_not_unlimited() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!("many"));
    let edge = ready(&builder).await;
    assert_closed(&reply(member(&edge, &builder).await));
    assert!(builder.core.rate_admits().is_empty());
}

#[tokio::test]
async fn tenant_null_overrides_finite_platform() {
    let builder = EdgeBuilder::new();
    installed(&builder);
    builder.layers.set_platform_value(API_CALLS_PER_DAY, json!(100));
    builder
        .layers
        .set_tenant_value(builder.tenant, API_CALLS_PER_DAY, Value::Null);
    let edge = ready(&builder).await;
    plan(member(&edge, &builder).await);
    assert!(builder.core.rate_admits().is_empty());
}

#[tokio::test]
async fn anonymous_tenant_view_spends_no_tenant_budget_even_at_zero() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(0));
    let edge = ready(&builder).await;
    let anonymous = testing::head("GET", "/acme/api/users", &[]);
    assert_eq!(
        reply(edge.decide(&anonymous, Phase::Ready).await).status,
        StatusCode::UNAUTHORIZED
    );
    assert!(builder.core.rate_admits().is_empty());
}

#[tokio::test]
async fn a_finite_member_is_admitted_and_sees_the_headers() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    let forwarded = plan(member(&edge, &builder).await);
    assert_eq!(forwarded.response.set["x-ratelimit-limit"], "100");
    assert_eq!(forwarded.response.set["x-ratelimit-remaining"], "99");
    assert!(forwarded.response.set.contains_key("x-ratelimit-reset"));
    let admits = builder.core.rate_admits();
    assert_eq!(admits.len(), 1);
    assert!(matches!(&admits[0], Admission::Postauth(body) if body.user_id == builder.user));
}

#[tokio::test]
async fn retry_after_rounding_and_zero_no_infinite_header() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::Tenant,
        burst: 5,
        retry_after_ms: Some(1500),
    });
    let denied = reply(member(&edge, &builder).await);
    assert_eq!(denied.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(code(&denied), "RATE_LIMIT_EXCEEDED");
    assert_eq!(denied.headers[RETRY_AFTER], "2");
    assert_eq!(denied.headers["x-ratelimit-limit"], "5");
    assert_eq!(denied.headers["x-ratelimit-remaining"], "0");
    edge.admission().clear_memo();
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::Tenant,
        burst: 0,
        retry_after_ms: None,
    });
    let zero = reply(member(&edge, &builder).await);
    assert_eq!(zero.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(zero.headers.get(RETRY_AFTER).is_none());
    assert!(zero.headers.get("x-ratelimit-reset").is_none());
}

#[tokio::test]
async fn a_denied_or_closed_request_is_not_counted_as_api_work() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::User,
        burst: 5,
        retry_after_ms: Some(50),
    });
    reply(member(&edge, &builder).await);
    builder.core.rate_reply(RateReply::Unavailable);
    assert_closed(&reply(member(&edge, &builder).await));
    assert_eq!(edge.api_calls().pending(), 0);
    plan(member(&edge, &builder).await);
    assert_eq!(edge.api_calls().pending(), 1);
}

#[tokio::test]
async fn late_reply_pause_never_forwards() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::WrongEcho);
    assert_closed(&reply(member(&edge, &builder).await));
}

#[tokio::test]
async fn preauth_answers_before_any_credential_work() {
    let builder = EdgeBuilder::new();
    address_rule(&builder);
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::GenericIp,
        burst: 10,
        retry_after_ms: Some(50),
    });
    let anonymous = testing::head("GET", "/acme/api/users", &[]);
    let denied = reply(edge.decide(&anonymous, Phase::Ready).await);
    assert_eq!(denied.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(matches!(&builder.core.rate_admits()[0], Admission::Preauth(_)));
    assert_eq!(
        reply(edge.decide(&anonymous, Phase::Ready).await).status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn exemption_skips_the_budget_but_never_authentication() {
    let builder = EdgeBuilder::new();
    address_rule(&builder);
    builder
        .layers
        .set_platform_value(EXEMPT_CIDRS, json!(["0.0.0.0/0", "::/0"]));
    let edge = ready(&builder).await;
    let anonymous = testing::head("GET", "/acme/api/users", &[]);
    assert_eq!(
        reply(edge.decide(&anonymous, Phase::Ready).await).status,
        StatusCode::UNAUTHORIZED
    );
    assert!(builder.core.rate_admits().is_empty());
}

#[tokio::test]
async fn an_exempt_address_omits_the_postauth_bundle_whole() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(0));
    builder
        .layers
        .set_platform_value(EXEMPT_CIDRS, json!(["0.0.0.0/0", "::/0"]));
    let edge = ready(&builder).await;
    let forwarded = plan(member(&edge, &builder).await);
    assert!(!forwarded.response.set.contains_key("x-ratelimit-limit"));
    assert!(builder.core.rate_admits().is_empty());
}

#[tokio::test]
async fn an_unreadable_exemption_list_closes_a_finite_tenant() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(100));
    builder
        .layers
        .set_platform_value(EXEMPT_CIDRS, json!(["not a network"]));
    let edge = ready(&builder).await;
    assert_closed(&reply(member(&edge, &builder).await));
}

#[tokio::test]
async fn probes_internal_preflight_do_not_spend_api_budget() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(0));
    let edge = ready(&builder).await;
    let probe = testing::head("GET", "/actuator/health/readiness", &[]);
    edge.decide(&probe, Phase::Ready).await;
    let preflight = testing::head(
        "OPTIONS",
        "/acme/api/users",
        &[
            ("origin", "https://app.example"),
            ("access-control-request-method", "GET"),
        ],
    );
    edge.decide(&preflight, Phase::Ready).await;
    assert!(builder.core.rate_admits().is_empty());
}

fn pat_budget(builder: &EdgeBuilder) -> String {
    installed(builder);
    builder.layers.set_platform_value(PAT_LOOKUP_PER_MINUTE, json!(5));
    let expires = Timestamp::now() + 1.hours();
    builder.core.add_pat(builder.tenant, builder.user, expires).0
}

#[tokio::test]
async fn cached_pat_spends_nothing_and_cold_pat_spends_once() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    let edge = ready(&builder).await;
    plan(edge.decide(&with_pat(&token), Phase::Ready).await);
    plan(edge.decide(&with_pat(&token), Phase::Ready).await);
    let admits = builder.core.rate_admits();
    assert_eq!(admits.len(), 1);
    assert!(matches!(&admits[0], Admission::Preauth(body) if body.pat_lookup));
    assert_eq!(builder.core.pat_calls(), 1);
}

#[tokio::test]
async fn a_refusal_without_a_lookup_spends_nothing() {
    let builder = EdgeBuilder::new();
    pat_budget(&builder);
    let edge = ready(&builder).await;
    assert_eq!(
        reply(edge.decide(&with_pat("not-a-token"), Phase::Ready).await).status,
        StatusCode::UNAUTHORIZED
    );
    assert!(builder.core.rate_admits().is_empty());
}

#[tokio::test]
async fn exhausted_pat_budget_makes_no_core_lookup() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::PatIp,
        burst: 5,
        retry_after_ms: Some(1000),
    });
    let denied = reply(edge.decide(&with_pat(&token), Phase::Ready).await);
    assert_eq!(denied.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(builder.core.pat_calls(), 0);
}

#[tokio::test]
async fn deny_memo_holds_only_long_waits_and_clears_on_policy_change() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::PatIp,
        burst: 5,
        retry_after_ms: Some(120_000),
    });
    let head = with_pat(&token);
    reply(edge.decide(&head, Phase::Ready).await);
    let held = reply(edge.decide(&head, Phase::Ready).await);
    assert_eq!(held.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(builder.core.rate_admits().len(), 1, "the memo answered");
    edge.admission().clear_memo();
    plan(edge.decide(&head, Phase::Ready).await);
    assert_eq!(builder.core.rate_admits().len(), 2);
}

#[tokio::test]
async fn a_short_wait_is_not_held() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::PatIp,
        burst: 5,
        retry_after_ms: Some(50),
    });
    let head = with_pat(&token);
    reply(edge.decide(&head, Phase::Ready).await);
    plan(edge.decide(&head, Phase::Ready).await);
    assert_eq!(builder.core.rate_admits().len(), 2);
}
