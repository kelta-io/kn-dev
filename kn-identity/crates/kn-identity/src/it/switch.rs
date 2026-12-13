//! Kn-dev spec p9/02 R19 to R22: the switch, the refresh grant with `org_assignment`.

use super::*;
use crate::testing::{BODY_CLIENT, root_assignment};

fn error_of(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap_or_default().to_owned()
}

/// A refresh with the cookie in `refresh` and `org_assignment=target`.
pub(crate) async fn switch(s: &Stack, refresh: &mut Jar, target: &str) -> Answer {
    let answer = s
        .form(
            &format!("/{SLUG}/oauth2/token"),
            refresh,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", CLIENT),
                ("org_assignment", target),
            ],
        )
        .await;
    refresh.take(&answer);
    answer
}

/// Ada, signed in at her root assignment, and a second live assignment at a team node.
async fn ada_with_team(s: &Stack) -> (Principal, Uuid, Value, Jar) {
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, ada.user_id, node, "Sales", &[]);
    (ada, team, tokens, refresh)
}

/// The grant's binding, as its row stores it.
async fn bound(s: &Stack, grant: Uuid) -> (Uuid, Uuid) {
    let mut admin = s.tdb.admin().await;
    sqlx::query_as("SELECT org_assignment_id, org_node_id FROM identity.grant WHERE id = $1")
        .bind(grant)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// R19: a switch runs every check of the refresh grant: a switch from a client that is not
/// first-party is `invalid_request`, a spent token is reuse, an inactive user ends the grant.
#[sqlx::test(migrations = false)]
async fn runs_every_refresh_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let clients = vec![(crate::settings::CLIENTS, crate::testing::test_clients())];
    let s = stack_with(pool, connect, clients, false).await;
    let (ada, team, _, mut refresh) = ada_with_team(&s).await;
    let spent = Jar(refresh.0.clone());

    let switched = switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    let access = claims_of(switched.json()["access_token"].as_str().unwrap());
    assert_eq!(access["org_assignment"], json!(team));
    assert_eq!(access["profile_name"], "Sales");

    // The spent cookie, switched again: reuse ends the family.
    let mut spent = spent;
    let reused = switch(&s, &mut spent, &team.to_string()).await;
    assert_eq!(error_of(&reused), "invalid_grant", "{}", reused.body);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["refresh-reuse"]);

    // A client that is not first-party may not switch; nothing is spent.
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&bob, BODY_CLIENT, None).await;
    let refused = s
        .form(
            &format!("/{SLUG}/oauth2/token"),
            &Jar::default(),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", BODY_CLIENT),
                ("refresh_token", seeded.refresh.as_deref().unwrap()),
                ("org_assignment", &root_assignment(s.tenant, bob.user_id).to_string()),
            ],
        )
        .await;
    assert_eq!(refused.status, 400);
    assert_eq!(error_of(&refused), "invalid_request", "{}", refused.body);
    assert_eq!(
        s.refresh_body(BODY_CLIENT, seeded.refresh.as_deref().unwrap(), None)
            .await
            .status,
        200
    );

    // The user check: an inactive user ends the grant.
    let cy = s.user_with_password("cy@example.test", PASSWORD).await;
    let (_, mut cy_refresh) = s.tokens(&mut Jar::default(), "cy@example.test").await;
    s.h.core
        .change_principal(s.tenant, cy.user_id, |p| p.status = "INACTIVE".into());
    let ended = switch(&s, &mut cy_refresh, &root_assignment(s.tenant, cy.user_id).to_string()).await;
    assert_eq!(error_of(&ended), "invalid_grant", "{}", ended.body);
    assert_eq!(s.revoke_reasons(cy.user_id).await, ["user-inactive"]);
}

/// R19: a grant without a refresh family cannot switch: its client re-authorizes.
#[sqlx::test(migrations = false)]
async fn a_grant_without_refresh_cannot_switch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let clients = vec![(crate::settings::CLIENTS, crate::testing::test_clients())];
    let s = stack_with(pool, connect, clients, false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, crate::testing::NO_REFRESH_CLIENT, None).await;
    assert!(seeded.refresh.is_none());
    let answer = s
        .form(
            &format!("/{SLUG}/oauth2/token"),
            &Jar::default(),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", crate::testing::NO_REFRESH_CLIENT),
                ("refresh_token", "anything"),
                ("org_assignment", &root_assignment(s.tenant, ada.user_id).to_string()),
            ],
        )
        .await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert_eq!(s.live_grants(ada.user_id).await, 1, "nothing is revoked");
}

/// R19 with spec p8/03: a bound family's switch needs its DPoP proof; without one nothing is
/// spent, with it the grant switches.
#[sqlx::test(migrations = false)]
async fn dpop_bound_grant_needs_a_proof(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = crate::oidc::dpop::testing::DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, None).await;
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, ada.user_id, node, "Sales", &[]);
    let token = seeded.refresh.clone().unwrap();
    let pairs = |team: &str| {
        vec![
            ("grant_type".to_owned(), "refresh_token".to_owned()),
            ("client_id".to_owned(), "kelta-native".to_owned()),
            ("refresh_token".to_owned(), token.clone()),
            ("org_assignment".to_owned(), team.to_owned()),
        ]
    };
    let body = |team: &str| {
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs(team))
            .finish()
    };
    let path = format!("/{SLUG}/oauth2/token");
    let unproved = s
        .send(
            "POST",
            &path,
            None,
            &[],
            Some(("application/x-www-form-urlencoded", body(&team.to_string()))),
        )
        .await;
    assert_eq!(unproved.status, 400, "{}", unproved.body);
    assert_eq!(bound(&s, seeded.grant).await.0, root_assignment(s.tenant, ada.user_id));
    let proved = s
        .send(
            "POST",
            &path,
            None,
            &[("dpop", s.proof(&key))],
            Some(("application/x-www-form-urlencoded", body(&team.to_string()))),
        )
        .await;
    assert_eq!(proved.status, 200, "{}", proved.body);
    assert_eq!(bound(&s, seeded.grant).await, (team, node));
}

/// R20, R33: a target whose profile the grant's sign-in method does not allow answers
/// `insufficient_user_authentication`; another user's assignment and a stranger id answer
/// `invalid_target` with one description. Neither spends anything.
#[sqlx::test(migrations = false)]
async fn a_target_the_sign_in_does_not_satisfy_needs_step_up(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (ada, team, _, mut refresh) = ada_with_team(&s).await;
    let grant = s.grant_of(ada.user_id).await;
    let mut data = crate::testing::seeded_sign_in();
    data["methods"][0]["profiles"] = json!([crate::testing::DEFAULT_PROFILE]);
    s.h.core.set_sign_in(crate::testing::SignInStub::Data(data));

    let step_up = switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(step_up.status, 400, "{}", step_up.body);
    assert_eq!(error_of(&step_up), "insufficient_user_authentication");

    let bob = s.user("bob@example.test").await;
    let bobs = root_assignment(s.tenant, bob.user_id).to_string();
    let foreign = switch(&s, &mut refresh, &bobs).await;
    let stranger = switch(&s, &mut refresh, &Uuid::now_v7().to_string()).await;
    let not_an_id = switch(&s, &mut refresh, "root").await;
    for answer in [&foreign, &stranger, &not_an_id] {
        assert_eq!(error_of(answer), "invalid_target", "{}", answer.body);
    }
    assert_eq!(foreign.json(), stranger.json());
    // Nothing spent: the same cookie still refreshes at the old binding.
    let refreshed = s.refresh(&mut refresh).await;
    assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    assert_eq!(bound(&s, grant).await.0, root_assignment(s.tenant, ada.user_id));
}

/// R21: the old access tokens are revoked by token, a `j.` marker each; the grant lives on at the
/// target, the old token no longer reads userinfo.
#[sqlx::test(migrations = false)]
async fn revokes_the_old_access_tokens_by_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (ada, team, tokens, mut refresh) = ada_with_team(&s).await;
    let grant = s.grant_of(ada.user_id).await;
    let old = access_of(&tokens);
    let old_jti = claims_of(&old)["jti"].as_str().unwrap().to_owned();
    assert_eq!(s.userinfo(&old).await.status, 200);

    let switched = switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    assert_eq!(s.live_grants(ada.user_id).await, 1, "the same grant");
    assert_eq!(bound(&s, grant).await.0, team);
    let mut admin = s.tdb.admin().await;
    let reason: Option<String> =
        sqlx::query_scalar("SELECT revoke_reason FROM identity.grant_token WHERE access_jti = $1::uuid")
            .bind(&old_jti)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(reason.as_deref(), Some("assignment-switch"));
    assert!(
        s.marker_subjects()
            .await
            .iter()
            .any(|m| m.ends_with(&format!("j.{old_jti}"))),
        "{:?}",
        s.marker_subjects().await
    );
    assert_eq!(s.userinfo(&old).await.status, 401);
    let new = switched.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(s.userinfo(&new).await.status, 200);
    assert_eq!(s.h.core.assignment_uses().last().map(|u| u.1), Some(team));
}

/// R21: a delegated grant sourced from a revoked access token ends with it.
#[sqlx::test(migrations = false)]
async fn cascades_to_delegated_grants_of_those_tokens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (ada, team, tokens, mut refresh) = ada_with_team(&s).await;
    let old_jti: Uuid = claims_of(&access_of(&tokens))["jti"].as_str().unwrap().parse().unwrap();
    let actor = s.service_user().await;
    let delegated = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
         updated_at, grant_type, actor_user_id, source_type, source_ref, org_assignment_id, org_node_id, \
         bound_at) VALUES ($1, $2, $3, 'kn-module-host', '{}', now(), now() + interval '1 hour', now(), \
         'jwt-bearer', $4, 'access-token', $5, $6, $2, now())",
    )
    .bind(delegated)
    .bind(s.tenant)
    .bind(ada.user_id)
    .bind(actor)
    .bind(old_jti.to_string())
    .bind(root_assignment(s.tenant, ada.user_id))
    .execute(&mut admin)
    .await
    .unwrap();
    let switched = switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    let reason: Option<String> = sqlx::query_scalar("SELECT revoke_reason FROM identity.grant WHERE id = $1")
        .bind(delegated)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(reason.as_deref(), Some("assignment-switch"));
}

/// R22: `session.assignment-switched` names the grant, the client and both assignments.
#[sqlx::test(migrations = false)]
async fn audits_the_switch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (ada, team, _, mut refresh) = ada_with_team(&s).await;
    let grant = s.grant_of(ada.user_id).await;
    let switched = switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    let events = crate::audit::it::named(&s, "session.assignment-switched").await;
    assert_eq!(events.len(), 1, "{events:?}");
    let event = &events[0]["payload"];
    assert_eq!(event["target"]["id"], json!(grant.to_string()));
    assert_eq!(event["details"]["clientId"], CLIENT);
    assert_eq!(
        event["details"]["fromAssignment"],
        json!(root_assignment(s.tenant, ada.user_id))
    );
    assert_eq!(event["details"]["toAssignment"], json!(team));
}
