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

fn platform_changed() -> kn_nats::config::ConfigDelivery {
    kn_nats::testing::config_delivery(
        "setting-platform-values",
        None,
        uuid::Uuid::now_v7(),
        kn_nats::config::ConfigChange::Updated,
    )
}

fn preauths(builder: &EdgeBuilder) -> Vec<kn_rate::wire::Preauth> {
    builder
        .core
        .rate_admits()
        .into_iter()
        .filter_map(|admission| match admission {
            Admission::Preauth(body) => Some(body),
            _ => None,
        })
        .collect()
}

/// The keys Core recomputes from a preauth body, under the platform policy `builder` serves.
fn recomputed(edge: &Edge, body: &kn_rate::wire::Preauth) -> Vec<kn_rate::Key> {
    let platform = edge.settings().platform();
    let view = platform.view();
    let raw = |key: &str| view.effective(key).unwrap().value.clone();
    let [rules, exempt, login, lookups, burst] = kn_rate::policy::IP_KEYS.map(raw);
    let policy = kn_rate::IpPolicy::read(&rules, &exempt, &login, &lookups, &burst).unwrap();
    kn_rate::preauth_keys(
        &policy,
        &kn_rate::PreauthFacts {
            method: &body.method,
            surface: body.surface,
            path: &body.path,
            origin_path: &body.origin_path,
            client: body.client_ip.parse().unwrap(),
            login_get: body.login_get,
            pat_lookup: body.pat_lookup,
            url_client: body.url_client,
        },
    )
}

fn from(peer: &str, mut head: crate::pipeline::RequestHead) -> crate::pipeline::RequestHead {
    head.peer = peer.parse().unwrap();
    head
}

fn issuer_head(method: &str, host: &str, target: &str, extra: &[(&str, &str)]) -> crate::pipeline::RequestHead {
    let mut headers = vec![("host", host)];
    headers.extend_from_slice(extra);
    testing::head(method, target, &headers)
}

#[tokio::test]
async fn install_on_a_live_deployment_needs_no_edge_restart() {
    let builder = EdgeBuilder::new();
    builder
        .layers
        .set_tenant_value(builder.tenant, API_CALLS_PER_DAY, json!(1000));
    let edge = ready(&builder).await;
    assert_closed(&reply(member(&edge, &builder).await));
    assert_eq!(builder.core.rate_contexts(), 0);
    // `kn rate-admission install` writes the setting; its event reaches the running edge.
    installed(&builder);
    edge.settings().apply(&platform_changed()).await.unwrap();
    edge.admission().tick().await;
    assert!(edge.admission().has_context());
    plan(member(&edge, &builder).await);
    assert_eq!(builder.core.rate_admits().len(), 1);
}

#[tokio::test]
async fn false_setting_stops_new_contexts_only() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    assert_eq!(builder.core.rate_contexts(), 1);
    builder.layers.set_platform_value(AUTHORITY_INSTALLED, json!(false));
    edge.settings().apply(&platform_changed()).await.unwrap();
    edge.admission().tick().await;
    assert!(edge.admission().has_context(), "a live context is kept");
    plan(member(&edge, &builder).await);
    // Once the context is lost, `false` creates no other one.
    builder.core.rate_reply(RateReply::Refused("context"));
    assert_closed(&reply(member(&edge, &builder).await));
    for _ in 0..3 {
        edge.admission().tick().await;
    }
    assert!(!edge.admission().has_context());
    assert_eq!(builder.core.rate_contexts(), 1);
    let before = builder.core.rate_admits().len();
    assert_closed(&reply(member(&edge, &builder).await));
    assert_eq!(builder.core.rate_admits().len(), before, "no context, no call");
}

#[tokio::test]
async fn lost_context_recovers_without_restart() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Refused("context"));
    assert_closed(&reply(member(&edge, &builder).await));
    assert!(!edge.admission().has_context());
    edge.admission().tick().await;
    assert!(edge.admission().has_context());
    assert_eq!(builder.core.rate_contexts(), 2);
    plan(member(&edge, &builder).await);
}

#[tokio::test]
async fn no_context_is_503_and_never_a_third_call() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    address_rule(&builder);
    builder.core.fail_rate_contexts(true);
    let edge = ready(&builder).await;
    let attempts = builder.core.rate_contexts();
    assert!(!edge.admission().has_context());
    for _ in 0..3 {
        assert_closed(&reply(member(&edge, &builder).await));
    }
    assert!(
        builder.core.rate_admits().is_empty(),
        "no admission call without a context"
    );
    assert_eq!(
        builder.core.rate_contexts(),
        attempts,
        "a request never creates a context itself"
    );
}

#[tokio::test]
async fn exempt_address_keeps_pat_ip_and_drops_generic_ip_in_one_bundle() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    address_rule(&builder);
    builder.layers.set_platform_value(EXEMPT_CIDRS, json!(["127.0.0.0/8"]));
    let edge = ready(&builder).await;
    plan(edge.decide(&with_pat(&token), Phase::Ready).await);
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 1, "one bundle");
    assert!(sent[0].pat_lookup);
    let kinds: Vec<kn_rate::KeyKind> = recomputed(&edge, &sent[0]).iter().map(|key| key.kind).collect();
    assert_eq!(kinds, [kn_rate::KeyKind::PatIp]);
    // The same address with no PAT: every key is exempt, so nothing is sent.
    let anonymous = testing::head("GET", "/acme/api/users", &[]);
    reply(edge.decide(&anonymous, Phase::Ready).await);
    assert_eq!(preauths(&builder).len(), 1);
}

#[tokio::test]
async fn ipv4_mapped_v6_cidr_and_untrusted_forwarding_do_not_exempt() {
    let builder = EdgeBuilder::new();
    address_rule(&builder);
    builder
        .layers
        .set_platform_value(EXEMPT_CIDRS, json!(["::ffff:198.51.100.0/120"]));
    let edge = ready(&builder).await;
    let forged = testing::head("GET", "/acme/api/users", &[("x-forwarded-for", "198.51.100.7")]);
    // An untrusted peer's forwarding header is not the address.
    reply(edge.decide(&forged, Phase::Ready).await);
    // The mapped network is IPv4's only: an IPv6 peer is not in it.
    reply(
        edge.decide(&from("[2001:db8::7]:40000", forged.clone()), Phase::Ready)
            .await,
    );
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].client_ip, "127.0.0.1");
    assert_eq!(sent[1].client_ip, "2001:db8::7");
    // Through a trusted proxy the forwarded address is the client's, and the mapped CIDR holds it.
    builder
        .layers
        .set_platform_value(crate::settings::TRUSTED_PROXIES, json!(["127.0.0.0/8"]));
    edge.settings().apply(&platform_changed()).await.unwrap();
    reply(edge.decide(&forged, Phase::Ready).await);
    assert_eq!(preauths(&builder).len(), 2, "exempt: nothing sent");
}

#[tokio::test]
async fn encoded_paths_and_trusted_proxy_chain() {
    let builder = EdgeBuilder::new();
    address_rule(&builder);
    builder
        .layers
        .set_platform_value(crate::settings::TRUSTED_PROXIES, json!(["127.0.0.0/8", "10.0.0.0/8"]));
    let edge = ready(&builder).await;
    // An encoded unreserved character is refused by path hygiene before any budget.
    let encoded = testing::head("GET", "/acme/%61pi/users", &[]);
    assert_eq!(
        reply(edge.decide(&encoded, Phase::Ready).await).status,
        StatusCode::BAD_REQUEST
    );
    // An encoded slash is one segment: it neither matches the rule nor routes to the API.
    let slash = testing::head("GET", "/acme/api%2Fusers", &[]);
    assert_eq!(plan(edge.decide(&slash, Phase::Ready).await).route_id, "shell.pages");
    assert!(preauths(&builder).is_empty());
    // The query is not part of the path; the address is the first untrusted hop from the right.
    let chained = testing::head(
        "GET",
        "/acme/api/users?page=2",
        &[("x-forwarded-for", "192.0.2.1, 203.0.113.5, 10.1.1.1")],
    );
    reply(edge.decide(&chained, Phase::Ready).await);
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path, "/api/users");
    assert_eq!(sent[0].origin_path, "/acme/api/users");
    assert_eq!(sent[0].client_ip, "203.0.113.5");
}

#[tokio::test]
async fn preauth_runs_before_learn_and_preflight_skips_it() {
    let builder = EdgeBuilder::new();
    address_rule(&builder);
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::GenericIp,
        burst: 10,
        retry_after_ms: Some(50),
    });
    let lookups = builder.core.tenant_calls();
    let unknown = testing::head("GET", "/nobody/api/users", &[]);
    assert_eq!(
        reply(edge.decide(&unknown, Phase::Ready).await).status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        builder.core.tenant_calls(),
        lookups,
        "no by-slug lookup before the budget"
    );
    let preflight = testing::head(
        "OPTIONS",
        "/acme/api/users",
        &[
            ("origin", "https://app.example"),
            ("access-control-request-method", "GET"),
        ],
    );
    edge.decide(&preflight, Phase::Ready).await;
    assert_eq!(preauths(&builder).len(), 1, "a local preflight spends nothing");
}

#[tokio::test]
async fn concurrent_cold_requests_spend_once() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    let edge = ready(&builder).await;
    let (observed, release) = builder.core.pause_next_principal();
    let spawn = |edge: &Edge| {
        let edge = edge.clone();
        let head = with_pat(&token);
        tokio::spawn(async move { edge.decide(&head, Phase::Ready).await })
    };
    let first = spawn(&edge);
    observed.notified().await;
    let second = spawn(&edge);
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    release.notify_one();
    plan(first.await.unwrap());
    plan(second.await.unwrap());
    let sent = preauths(&builder);
    assert_eq!(sent.iter().filter(|body| body.pat_lookup).count(), 1);
    assert_eq!(sent.len(), 1, "the joiner adds no key, so it sends nothing");
    assert_eq!(builder.core.pat_calls(), 1);
}

#[tokio::test]
async fn pat_and_login_keys_never_share_a_bundle() {
    let builder = EdgeBuilder::new();
    let token = pat_budget(&builder);
    builder
        .layers
        .set_platform_value(kn_rate::policy::LOGIN_PAGE_PER_MINUTE, json!(60));
    let edge = ready(&builder).await;
    let authorization = format!("Bearer {token}");
    let login = issuer_head(
        "GET",
        "auth.example.test",
        "/acme/login",
        &[("authorization", authorization.as_str())],
    );
    edge.decide(&login, Phase::Ready).await;
    plan(edge.decide(&with_pat(&token), Phase::Ready).await);
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 2);
    assert!(sent[0].login_get && !sent[0].pat_lookup, "the sign-in page is public");
    assert!(sent[1].pat_lookup && !sent[1].login_get);
    for body in &sent {
        assert_eq!(recomputed(&edge, body).len(), 1, "{body:?}");
    }
}

#[tokio::test]
async fn post_only_issuer_rule_counts_attempts_not_pages() {
    let builder = EdgeBuilder::new();
    installed(&builder);
    builder.layers.set_platform_value(
        IP_PATH_BUDGETS,
        json!([{"surface": "issuer", "pathPrefix": "/login", "methods": ["POST"],
            "requestsPerMinute": 10, "burst": 5}]),
    );
    let edge = ready(&builder).await;
    for method in ["GET", "HEAD"] {
        edge.decide(
            &issuer_head(method, "auth.example.test", "/acme/login", &[]),
            Phase::Ready,
        )
        .await;
    }
    assert!(preauths(&builder).is_empty(), "a page load is not an attempt");
    edge.decide(
        &issuer_head("POST", "auth.example.test", "/acme/login", &[]),
        Phase::Ready,
    )
    .await;
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].surface, kn_rate::Surface::Issuer);
    assert_eq!(sent[0].path, "/login");
    assert!(!sent[0].login_get);
}

#[tokio::test]
async fn issuer_host_and_path_share_one_normalized_login_budget() {
    let mut bodies = Vec::new();
    for (base, host, prefix) in [
        ("https://auth.example.test", "auth.example.test", ""),
        ("https://app.example.test/auth", "app.example.test", "/auth"),
    ] {
        let builder = EdgeBuilder::new().issuer(base);
        builder.core.add_tenant("beta", "ACTIVE");
        installed(&builder);
        builder
            .layers
            .set_platform_value(kn_rate::policy::LOGIN_PAGE_PER_MINUTE, json!(60));
        let edge = ready(&builder).await;
        for (method, target) in [
            ("GET", format!("{prefix}/acme/login")),
            ("HEAD", format!("{prefix}/acme/login")),
            ("GET", format!("{prefix}/beta/login")),
            ("GET", format!("{prefix}/acme/login?next=%2Fhome")),
            ("GET", format!("{prefix}/acme/login/other")),
            ("POST", format!("{prefix}/acme/login")),
        ] {
            edge.decide(&issuer_head(method, host, &target, &[]), Phase::Ready)
                .await;
        }
        let sent = preauths(&builder);
        assert_eq!(
            sent.iter().map(|body| body.login_get).collect::<Vec<_>>(),
            [true, true, true, true],
            "{base}: only GET and HEAD of the page; a longer path or a POST adds no key"
        );
        bodies.extend(sent.iter().map(|body| recomputed(&edge, body)));
    }
    let first = &bodies[0];
    assert_eq!(first.len(), 1);
    assert!(
        bodies.iter().all(|keys| keys == first),
        "one key across tenants and issuer forms"
    );
}

#[tokio::test]
async fn a_method_miss_falls_through_to_a_shorter_prefix() {
    let builder = EdgeBuilder::new();
    installed(&builder);
    builder.layers.set_platform_value(
        IP_PATH_BUDGETS,
        json!([{"surface": "app", "pathPrefix": "/api/users", "methods": ["POST"],
            "requestsPerMinute": 6, "burst": 3}]),
    );
    let edge = ready(&builder).await;
    let get = testing::head("GET", "/acme/api/users", &[]);
    reply(edge.decide(&get, Phase::Ready).await);
    assert!(preauths(&builder).is_empty(), "the only rule's methods exclude GET");
    builder.layers.set_platform_value(
        IP_PATH_BUDGETS,
        json!([
            {"surface": "app", "pathPrefix": "/api/users", "methods": ["POST"],
                "requestsPerMinute": 6, "burst": 3},
            {"surface": "app", "pathPrefix": "/api", "requestsPerMinute": 60, "burst": 10},
        ]),
    );
    edge.settings().apply(&platform_changed()).await.unwrap();
    reply(edge.decide(&get, Phase::Ready).await);
    reply(
        edge.decide(&testing::head("POST", "/acme/api/users", &[]), Phase::Ready)
            .await,
    );
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 2);
    assert_eq!(
        recomputed(&edge, &sent[0])[0].rate.burst,
        10,
        "GET falls through to /api"
    );
    assert_eq!(
        recomputed(&edge, &sent[1])[0].rate.burst,
        3,
        "POST takes the longer prefix"
    );
}

#[tokio::test]
async fn only_forwarded_api_work_counts_once_even_upstream_error() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::Tenant,
        burst: 5,
        retry_after_ms: Some(50),
    });
    reply(member(&edge, &builder).await);
    builder.core.rate_reply(RateReply::WrongEcho);
    assert_closed(&reply(member(&edge, &builder).await));
    assert_eq!(edge.api_calls().pending(), 0, "refused and burned work is not usage");
    let forwarded = plan(member(&edge, &builder).await);
    assert_eq!(edge.api_calls().pending(), 1);
    // The count is taken once, at the decision: whatever the upstream answers, or a client that
    // leaves, adds nothing and takes nothing back.
    let mut upstream = http::HeaderMap::new();
    forwarded.response.apply(&mut upstream);
    drop(forwarded);
    assert_eq!(edge.api_calls().pending(), 1);
}

#[tokio::test]
async fn rate_headers_override_upstream_and_remain_cors_exposed() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    builder
        .layers
        .set_platform_value(crate::settings::CORS_ORIGINS, json!(["https://spa.example.test"]));
    let edge = ready(&builder).await;
    let head = testing::authorized(
        &builder,
        "GET",
        "/acme/api/users",
        &[("origin", "https://spa.example.test")],
    );
    let forwarded = plan(edge.decide(&head, Phase::Ready).await);
    let mut upstream = http::HeaderMap::new();
    upstream.insert("x-ratelimit-limit", http::HeaderValue::from_static("999999"));
    upstream.insert("x-ratelimit-remaining", http::HeaderValue::from_static("999999"));
    forwarded.response.apply(&mut upstream);
    assert_eq!(upstream.get_all("x-ratelimit-limit").iter().count(), 1);
    assert_eq!(upstream["x-ratelimit-limit"], "100");
    assert_eq!(upstream["x-ratelimit-remaining"], "99");
    let exposed = upstream["access-control-expose-headers"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    for header in [
        "x-ratelimit-limit",
        "x-ratelimit-remaining",
        "x-ratelimit-reset",
        "retry-after",
    ] {
        assert!(exposed.contains(header), "{exposed}");
    }
}

#[tokio::test]
async fn quota_result_never_reopens_authz14() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let edge = ready(&builder).await;
    edge.policies().invalidate();
    let refused = reply(member(&edge, &builder).await);
    assert!(refused.status.is_client_error() || refused.status.is_server_error());
    assert!(
        !builder
            .core
            .rate_admits()
            .iter()
            .any(|admission| matches!(admission, Admission::Postauth(_))),
        "the closed guard answers before the budget is asked"
    );
}

#[tokio::test]
async fn stale_null_ends_within_the_reload_bound() {
    let builder = EdgeBuilder::new();
    installed(&builder);
    let edge = ready(&builder).await;
    plan(member(&edge, &builder).await);
    // A limit written while its event was lost: the view still reads `null` and admits nothing.
    builder
        .layers
        .set_tenant_value(builder.tenant, API_CALLS_PER_DAY, json!(1000));
    plan(member(&edge, &builder).await);
    assert!(builder.core.rate_admits().is_empty());
    // The next `reloaded` delivery (reconnect or backstop) ends it.
    edge.settings()
        .apply(&kn_nats::testing::reloaded_delivery())
        .await
        .unwrap();
    plan(member(&edge, &builder).await);
    assert_eq!(builder.core.rate_admits().len(), 1);
}

#[tokio::test]
async fn edge_and_core_resolve_one_effective_limit() {
    // Core's half is kn-core `admission::it::edge_and_core_resolve_one_effective_limit`: the same
    // chain, a blank edition taking `tenancy.default-tier`'s tier value over a platform `null`.
    let builder = EdgeBuilder::new();
    installed(&builder);
    builder.layers.set_platform_value(API_CALLS_PER_DAY, Value::Null);
    builder
        .layers
        .set_tier_value("PROFESSIONAL", API_CALLS_PER_DAY, json!(86_400));
    let edge = ready(&builder).await;
    plan(member(&edge, &builder).await);
    let admits = builder.core.rate_admits();
    assert_eq!(admits.len(), 1, "the default tier's value is finite here too");
    let expected = kn_rate::TenantPolicy::read(builder.tenant, &json!(86_400), &Value::Null, &json!(10))
        .unwrap()
        .revision();
    assert_eq!(admits[0].policy_revision(), expected);
}

/// Kn-dev spec p8/07 C8, C17: an `ip-path-budgets` rule with `urlClient` spends a budget keyed by
/// the client's address on a URL client's authorization request only: a registered client's
/// authorize and the sign-in page spend nothing, a `POST` always counts, and two addresses are two
/// keys whatever the URL. No such rule is seeded (amendment 2026-12-02): the operator adds it once
/// the authority is installed, as here.
#[tokio::test]
async fn authorize_url_client_budget_keys_by_address() {
    let builder = EdgeBuilder::new();
    installed(&builder);
    builder.layers.set_platform_value(
        IP_PATH_BUDGETS,
        json!([{"surface": "issuer", "pathPrefix": "/oauth2/authorize", "urlClient": true,
            "requestsPerMinute": 30, "burst": 30}]),
    );
    let edge = ready(&builder).await;
    let authorize = |method: &str, query: &str| {
        issuer_head(
            method,
            "auth.example.test",
            &format!("/acme/oauth2/authorize?response_type=code&{query}"),
            &[],
        )
    };
    edge.decide(
        &authorize("GET", "client_id=kca_0123456789ABCDEFGHJKMNPQRS"),
        Phase::Ready,
    )
    .await;
    edge.decide(
        &issuer_head("GET", "auth.example.test", "/acme/login", &[]),
        Phase::Ready,
    )
    .await;
    assert!(preauths(&builder).is_empty(), "a registered client spends nothing");
    let url = "client_id=https%3A%2F%2Fclient.example.test%2Fa.json";
    edge.decide(&from("192.0.2.1:4000", authorize("GET", url)), Phase::Ready)
        .await;
    let other = "client_id=https%3A%2F%2Fclient.example.test%2Fb.json";
    edge.decide(&from("192.0.2.1:4001", authorize("GET", other)), Phase::Ready)
        .await;
    edge.decide(&from("198.51.100.7:4000", authorize("GET", url)), Phase::Ready)
        .await;
    edge.decide(&from("192.0.2.1:4002", authorize("POST", "")), Phase::Ready)
        .await;
    let sent = preauths(&builder);
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert!(
        sent.iter()
            .all(|body| body.url_client && body.surface == kn_rate::Surface::Issuer)
    );
    assert_eq!(sent[0].path, "/oauth2/authorize");
    let keys: Vec<Vec<kn_rate::Key>> = sent.iter().map(|body| recomputed(&edge, body)).collect();
    for set in &keys {
        assert_eq!(set.len(), 1, "{set:?}");
        assert_eq!(set[0].kind, kn_rate::KeyKind::GenericIp);
        assert_eq!(set[0].rate.burst, 30);
    }
    // One address is one key, whichever document URL it names; another address is another.
    assert_eq!(keys[0][0].hash, keys[1][0].hash);
    assert_eq!(keys[0][0].hash, keys[3][0].hash);
    assert_ne!(keys[0][0].hash, keys[2][0].hash);
}

/// A member bound at a node below the root (kn-dev spec p9/11 R21), and that node.
fn at_node(builder: &EdgeBuilder) -> (uuid::Uuid, crate::pipeline::RequestHead) {
    let node = uuid::Uuid::now_v7();
    let assignment = builder.core.add_assignment(builder.user, node);
    let bearer = format!(
        "Bearer {}",
        builder.token_at(kn_service::assertion::Binding { node, assignment })
    );
    let head = testing::head("GET", "/acme/api/accounts", &[("authorization", bearer.as_str())]);
    (node, head)
}

/// Kn-dev spec p9/11 R21: the postauth body names the credential's verified node, the root's id
/// for a root binding; the edge computes no node key itself.
#[tokio::test]
async fn postauth_body_carries_the_node() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let (node, head) = at_node(&builder);
    let edge = ready(&builder).await;
    plan(edge.decide(&head, Phase::Ready).await);
    plan(member(&edge, &builder).await);
    let nodes: Vec<Option<uuid::Uuid>> = builder
        .core
        .rate_admits()
        .iter()
        .map(|admission| match admission {
            Admission::Postauth(body) => body.org_node_id,
            other => panic!("not a postauth bundle: {other:?}"),
        })
        .collect();
    assert_eq!(nodes, [Some(node), Some(builder.tenant)]);
}

/// Kn-dev spec p9/11 R21: a denial on the node key answers `429` with that key's burst; the edge
/// holds no memo for a key it does not compute, so the next request asks core again.
#[tokio::test]
async fn node_share_denial_headers() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(1000));
    let (_, head) = at_node(&builder);
    let edge = ready(&builder).await;
    builder.core.rate_reply(RateReply::Deny {
        key: LimitingKey::Node,
        burst: 3,
        retry_after_ms: Some(1500),
    });
    let denied = reply(edge.decide(&head, Phase::Ready).await);
    assert_eq!(denied.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(code(&denied), "RATE_LIMIT_EXCEEDED");
    assert_eq!(denied.headers[RETRY_AFTER], "2");
    assert_eq!(denied.headers["x-ratelimit-limit"], "3");
    assert_eq!(denied.headers["x-ratelimit-remaining"], "0");
    plan(edge.decide(&head, Phase::Ready).await);
    assert_eq!(builder.core.rate_admits().len(), 2);
}

/// Kn-dev spec p9/11 R21: an exempt address omits the postauth bundle whole, the node key with
/// it (spec p2/18, Admission item 5).
#[tokio::test]
async fn exempt_drops_node_key() {
    let builder = EdgeBuilder::new();
    finite(&builder, json!(0));
    builder
        .layers
        .set_platform_value(EXEMPT_CIDRS, json!(["0.0.0.0/0", "::/0"]));
    let (_, head) = at_node(&builder);
    let edge = ready(&builder).await;
    let forwarded = plan(edge.decide(&head, Phase::Ready).await);
    assert!(!forwarded.response.set.contains_key("x-ratelimit-limit"));
    assert!(builder.core.rate_admits().is_empty());
}
