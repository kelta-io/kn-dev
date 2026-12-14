//! Kn-dev spec p5/01 C24, C28: the acting principal grant request. The refusals before the mint
//! run on a lazy pool (a request that passed them answers `503`); the mint's cases run on a
//! migrated database.

use kn_jose::grant::Acting as ActingClaim;

use super::*;
use crate::audit::coalesce::{ACTING_PRINCIPAL_TOKEN_ISSUED, SERVICE_TOKEN_ISSUED, close_due};
use crate::audit::it::named;
use crate::settings::DELEGATED_TOKEN_TTL;

/// The install whose principal `g` asks for.
fn install(h: &Harness, g: &Grantor) -> Uuid {
    h.core.principal_of(g.tenant, g.principal).tenant_module_id.unwrap()
}

/// Claims for an acting route call of `caller` on route `checkout`, `max_exp` `seconds` ahead.
fn acting_claims(h: &Harness, g: &Grantor, caller: Uuid, seconds: i64) -> GrantClaims {
    let now = g.now();
    g.claims().acting(ActingClaim {
        caller: caller.to_string(),
        tenant_module_id: install(h, g).to_string(),
        route: "checkout".to_owned(),
        max_exp: now + seconds,
    })
}

/// The refusal the grant answers, with its reason: what the `security` line names.
async fn refusal(h: &Harness, assertion: &str) -> Result<ServiceIssued, Refusal> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {INTERNAL_TOKEN}")).unwrap(),
    );
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(FORM));
    let body = form_of(&[("grant_type", JWT_BEARER), ("assertion", assertion)]);
    grant(&h.state, &headers, Body::from(body), &mut Seen::default()).await
}

#[track_caller]
fn assert_reason(result: &Result<ServiceIssued, Refusal>, reason: &str, case: &str) {
    match result {
        Err(refusal) => {
            assert_eq!(refusal.code(), "invalid_grant", "{case}");
            assert_eq!(refusal.reason(), reason, "{case}");
        }
        Ok(_) => panic!("{case}: minted"),
    }
}

/// A lazy harness with a person caller.
async fn lazy_caller() -> (Harness, Grantor, Uuid) {
    let (h, g) = lazy().await;
    let caller = h.core.add_user(g.tenant, "ada@example.test").user_id;
    (h, g, caller)
}

/// C24 (a): `sub` is the principal of `acting.tenant_module_id`.
#[tokio::test]
async fn refuses_a_principal_of_another_install() {
    let (h, g, caller) = lazy_caller().await;
    let mut claims = acting_claims(&h, &g, caller, 300);
    claims.acting.as_mut().unwrap().tenant_module_id = Uuid::now_v7().to_string();
    let assertion = claims.sign(&g.key).unwrap();
    assert_refused(&request(&h.state, &assertion).await, "invalid_grant", "another install");
    let mut claims = acting_claims(&h, &g, caller, 300);
    claims.acting.as_mut().unwrap().tenant_module_id = "an-install".to_owned();
    assert_reason(
        &refusal(&h, &claims.sign(&g.key).unwrap()).await,
        "acting-wrong-install",
        "not an id",
    );
    let mut claims = acting_claims(&h, &g, caller, 300);
    claims.acting.as_mut().unwrap().tenant_module_id = Uuid::now_v7().to_string();
    assert_reason(
        &refusal(&h, &claims.sign(&g.key).unwrap()).await,
        "acting-wrong-install",
        "another install",
    );
    assert_unavailable(
        &request(&h.state, &acting_claims(&h, &g, caller, 300).sign(&g.key).unwrap()).await,
        "the lazy pool: the install's own principal passed",
    );
}

/// C24 (b): the caller is an `ACTIVE` `INTERNAL` or `PORTAL` user of this tenant (review finding
/// 11: a caller of another tenant too); a `PORTAL` caller passes.
#[tokio::test]
async fn refuses_an_inactive_suspended_or_service_caller() {
    let (h, g, caller) = lazy_caller().await;
    let cases: [(&str, PrincipalChange); 5] = [
        ("inactive", Box::new(|p| p.status = "INACTIVE".to_owned())),
        ("locked", Box::new(|p| p.status = "LOCKED".to_owned())),
        ("service", Box::new(|p| p.user_type = "SERVICE".to_owned())),
        ("another type", Box::new(|p| p.user_type = "PLATFORM".to_owned())),
        ("another tenant's answer", Box::new(|p| p.tenant_id = Uuid::now_v7())),
    ];
    for (case, change) in cases {
        h.core.put_user(g.tenant, caller, "ada@example.test");
        h.core.change_principal(g.tenant, caller, change);
        let assertion = acting_claims(&h, &g, caller, 300).sign(&g.key).unwrap();
        assert_refused(&request(&h.state, &assertion).await, "invalid_grant", case);
        assert_reason(&refusal(&h, &assertion).await, "acting-caller-inactive", case);
    }
    h.core.remove_principal(g.tenant, caller);
    let assertion = acting_claims(&h, &g, caller, 300).sign(&g.key).unwrap();
    assert_reason(&refusal(&h, &assertion).await, "acting-caller-inactive", "unknown");
    // A live user of another tenant.
    let other = h.tenant("t2").await;
    let stranger = h.core.add_user(other, "eve@example.test").user_id;
    let assertion = acting_claims(&h, &g, stranger, 300).sign(&g.key).unwrap();
    assert_reason(
        &refusal(&h, &assertion).await,
        "acting-caller-inactive",
        "a caller of another tenant",
    );
    // A portal caller passes (to the mint, which the lazy pool cannot reach).
    h.core.put_user(g.tenant, caller, "ada@example.test");
    h.core
        .change_principal(g.tenant, caller, |p| p.user_type = "PORTAL".to_owned());
    let assertion = acting_claims(&h, &g, caller, 300).sign(&g.key).unwrap();
    assert_unavailable(&request(&h.state, &assertion).await, "a portal caller passed");
}

/// C24 (b): the caller is not `sub`.
#[tokio::test]
async fn refuses_a_caller_equal_to_sub() {
    let (h, g, _) = lazy_caller().await;
    let assertion = acting_claims(&h, &g, g.principal, 300).sign(&g.key).unwrap();
    assert_reason(&refusal(&h, &assertion).await, "acting-caller-inactive", "caller = sub");
}

/// C24 (c): `max_exp` after `iat`.
#[tokio::test]
async fn refuses_max_exp_not_after_iat() {
    let (h, g, caller) = lazy_caller().await;
    for seconds in [0, -1, -600] {
        let assertion = acting_claims(&h, &g, caller, seconds).sign(&g.key).unwrap();
        assert_reason(
            &refusal(&h, &assertion).await,
            "acting-max-exp",
            &format!("max_exp = iat {seconds:+}"),
        );
    }
}

/// C24 (c), review finding 6: `max_exp` at most `iat + identity.delegated-tokens.ttl-seconds` plus
/// the request's skew; exactly the cap passes.
#[tokio::test]
async fn refuses_max_exp_beyond_the_delegated_ttl() {
    let (h, g) = lazy_with(vec![(DELEGATED_TOKEN_TTL, json!(300))]).await;
    let caller = h.core.add_user(g.tenant, "ada@example.test").user_id;
    let skew = kn_jose::grant::MAX_GRANT_IAT_AHEAD_SECONDS;
    let assertion = acting_claims(&h, &g, caller, 300 + skew + 1).sign(&g.key).unwrap();
    assert_reason(
        &refusal(&h, &assertion).await,
        "acting-max-exp",
        "one second past the cap",
    );
    let assertion = acting_claims(&h, &g, caller, 3600).sign(&g.key).unwrap();
    assert_reason(&refusal(&h, &assertion).await, "acting-max-exp", "an hour");
    let assertion = acting_claims(&h, &g, caller, 300 + skew).sign(&g.key).unwrap();
    assert_unavailable(&request(&h.state, &assertion).await, "exactly the cap passed");
    assert!(max_exp_admitted(100, 400, Duration::from_secs(300)));
    assert!(!max_exp_admitted(100, 100, Duration::from_secs(300)));
    assert!(!max_exp_admitted(100, 406, Duration::from_secs(300)));
}

/// C24: the token is an ordinary principal token: the principal's claims, `auth_method`
/// `service`, no claim naming the caller or the route; its `exp` is the earlier of the service
/// TTL and `max_exp`; its row belongs to the principal's one live grant.
#[sqlx::test(migrations = false)]
async fn exp_is_capped_by_max_exp_and_claims_are_an_ordinary_principal_tokens(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (s, g) = db(
        pool,
        connect,
        vec![(SERVICE_TOKEN_TTL, json!(600)), (DELEGATED_TOKEN_TTL, json!(900))],
    )
    .await;
    let caller = s.user("ada@example.test").await.user_id;
    let plain = request(&s.h.state, &g.assertion()).await;
    assert_eq!(plain.status, StatusCode::OK, "{:?}", plain.body);
    let answer = request(&s.h.state, &acting_claims(&s.h, &g, caller, 120).sign(&g.key).unwrap()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let claims = token_claims(&s.h, &answer);
    let lifetime = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
    assert!((115..=120).contains(&lifetime), "capped by max_exp: {lifetime}");
    assert!(answer.body["expires_in"].as_i64().unwrap() <= 120);
    let ordinary = token_claims(&s.h, &plain);
    let names = |c: &Value| c.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        names(&claims),
        names(&ordinary),
        "the same claims as any principal token"
    );
    assert_eq!(claims["sub"], g.principal.to_string());
    assert_eq!(claims["auth_method"], "service");
    assert_eq!(claims["user_type"], "SERVICE");
    let text = claims.to_string();
    assert!(!text.contains(&caller.to_string()), "names no caller");
    assert!(!text.contains("checkout"), "names no route");
    // Without a cap below the TTL, the TTL.
    let long = request(&s.h.state, &acting_claims(&s.h, &g, caller, 900).sign(&g.key).unwrap()).await;
    let long = token_claims(&s.h, &long);
    assert_eq!(long["exp"].as_i64().unwrap() - long["iat"].as_i64().unwrap(), 600);
    // One live grant for every token of the principal, acting or not.
    let live: Vec<_> = grants(&s, g.principal)
        .await
        .into_iter()
        .filter(|(_, revoked, _)| !revoked)
        .collect();
    assert_eq!(live.len(), 1, "the principal's one live grant");
    assert_eq!(tokens(&s, live[0].0).await.len(), 3);
}

/// C24 (d): a mint that waited for a suspend's revoke of the caller or the principal is refused
/// and mints nothing.
#[sqlx::test(migrations = false)]
async fn a_mint_racing_a_suspend_of_either_user_never_outlives_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let tenant = s.tenant_id();
    let caller = s.user("ada@example.test").await.user_id;
    for (case, user) in [("caller", caller), ("principal", g.principal)] {
        let before = token_count(&s).await;
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&crate::store::scope(tenant), kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user).await.unwrap();
        let mint = {
            let (state, assertion) = (
                s.h.state.clone(),
                acting_claims(&s.h, &g, caller, 300).sign(&g.key).unwrap(),
            );
            tokio::spawn(async move { request(&state, &assertion).await })
        };
        s.wait_for_lock_waiters(1).await;
        s.h.core
            .change_principal(s.tenant, user, |p| p.status = "INACTIVE".to_owned());
        let mut revocations = Revocations::new();
        revocations
            .revoke(&s.h.state.outbox, &mut tx, &lock, Selector::User, Reason::UserInactive)
            .await
            .unwrap();
        revocations.commit(&s.h.state.outbox, tx).await.unwrap();
        assert_refused(
            &mint.await.unwrap(),
            "invalid_grant",
            &format!("{case}: a mint that waited for a revoke"),
        );
        assert_eq!(token_count(&s).await, before, "{case}: it minted nothing");
        s.h.core
            .change_principal(s.tenant, user, |p| p.status = "ACTIVE".to_owned());
    }
}

/// C28: `acting-principal-token.issued`, coalesced per caller, principal and route, with the
/// caller as the actor `via` the principal; never `service-token.issued`, never a token.
#[sqlx::test(migrations = false)]
async fn issues_are_audited_once_per_window_caller_principal_and_route_with_repeats(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (s, g) = db(pool, connect, Vec::new()).await;
    let caller = s.user("ada@example.test").await.user_id;
    let bob = s.user("bob@example.test").await.user_id;
    let mut tokens_seen = Vec::new();
    for _ in 0..3 {
        let answer = request(&s.h.state, &acting_claims(&s.h, &g, caller, 300).sign(&g.key).unwrap()).await;
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        tokens_seen.push(answer.access_token().to_owned());
    }
    let mut other_route = acting_claims(&s.h, &g, caller, 300);
    other_route.acting.as_mut().unwrap().route = "refund".to_owned();
    assert_eq!(
        request(&s.h.state, &other_route.sign(&g.key).unwrap()).await.status,
        StatusCode::OK
    );
    let answer = request(&s.h.state, &acting_claims(&s.h, &g, bob, 300).sign(&g.key).unwrap()).await;
    assert_eq!(answer.status, StatusCode::OK);

    assert!(
        named(&s, SERVICE_TOKEN_ISSUED).await.is_empty(),
        "no service-token.issued"
    );
    let events = named(&s, ACTING_PRINCIPAL_TOKEN_ISSUED).await;
    assert_eq!(events.len(), 3, "one window per caller, principal and route");
    let first = events
        .iter()
        .find(|e| {
            e["payload"]["actor"]["userId"] == caller.to_string() && e["payload"]["details"]["route"] == "checkout"
        })
        .unwrap();
    let payload = &first["payload"];
    assert_eq!(payload["actor"]["type"], "user");
    assert_eq!(
        payload["actor"]["via"],
        json!({ "type": "module", "userId": g.principal.to_string() })
    );
    let grant = grants(&s, g.principal).await[0].0;
    assert_eq!(
        payload["target"],
        json!({ "type": "grant", "id": grant.to_string(), "name": null })
    );
    assert_eq!(payload["details"]["tenantModule"], install(&s.h, &g).to_string());
    assert_eq!(payload["details"]["coalescing"]["phase"], "first");
    for event in &events {
        for token in &tokens_seen {
            assert!(!event.to_string().contains(token.as_str()), "no token");
        }
    }

    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.audit_window SET ends_at = now() - interval '1 second'")
        .execute(&mut admin)
        .await
        .unwrap();
    close_due(&s.h.state).await;
    let events = named(&s, ACTING_PRINCIPAL_TOKEN_ISSUED).await;
    assert_eq!(events.len(), 6, "each window closed");
    let closed = events
        .iter()
        .find(|e| {
            e["payload"]["details"]["coalescing"]["phase"] == "closed"
                && e["payload"]["actor"]["userId"] == caller.to_string()
                && e["payload"]["details"]["route"] == "checkout"
        })
        .unwrap();
    assert_eq!(closed["payload"]["details"]["repeats"], 2);
}

/// C24: a request without `acting` is unchanged: `service-token.issued`, the service TTL.
#[sqlx::test(migrations = false)]
async fn without_acting_nothing_changes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, g) = db(pool, connect, vec![(SERVICE_TOKEN_TTL, json!(300))]).await;
    let answer = request(&s.h.state, &g.assertion()).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["expires_in"], 300);
    assert_eq!(named(&s, SERVICE_TOKEN_ISSUED).await.len(), 1);
    assert!(named(&s, ACTING_PRINCIPAL_TOKEN_ISSUED).await.is_empty());
}
