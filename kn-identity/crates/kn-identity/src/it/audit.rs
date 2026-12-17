//! Kn-dev spec p8/03 R20–R24: the device-session routes' audit events over a migrated database
//! and the served routes.

use super::*;
use crate::oidc::dpop::testing::DeviceKey;

/// R22, R24: an admin with `MANAGE_USERS` ends another user's device session: the family is
/// revoked (`admin-revoke`) and `device-session.revoked` names the grant with reason `admin`.
#[sqlx::test(migrations = false)]
async fn device_session_revoked_by_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let native = s.seed_native(&ada, &key, Some("Kelta/1.0")).await;
    let admin = s.admin_caller().await;
    s.h.core
        .enable_security_fixture(s.h.state.db.clone(), Duration::from_secs(30));
    let held = s.seed_grant(&admin, CLIENT, None).await;

    let listed = s
        .send_as(
            "GET",
            &format!(
                "/{SLUG}/device-sessions?filter%5Buser%5D={}",
                crate::wire::wire(crate::wire::USER, ada.user_id)
            ),
            admin.user_id,
            held.jti,
            None,
        )
        .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let rows = listed.json()["data"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0]["id"],
        crate::wire::wire(crate::wire::DEVICE_SESSION, native.grant)
    );
    assert_eq!(rows[0]["attributes"]["current"], false);

    let deleted = s
        .send_as(
            "DELETE",
            &format!(
                "/{SLUG}/device-sessions/{}",
                crate::wire::wire(crate::wire::DEVICE_SESSION, native.grant)
            ),
            admin.user_id,
            held.jti,
            None,
        )
        .await;
    assert_eq!(deleted.status, 204, "{}", deleted.body);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["admin-revoke"]);
    assert_eq!(s.userinfo(&native.access).await.status, 401);
    let events = crate::audit::it::named(&s, "device-session.revoked").await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["payload"]["details"]["reason"], "admin");
    assert_eq!(events[0]["payload"]["details"]["clientId"], NATIVE);
    assert_eq!(events[0]["payload"]["target"]["id"], native.grant.to_string());
}

/// R21: without `MANAGE_USERS` another user's sessions are `404`, and nothing is revoked.
#[sqlx::test(migrations = false)]
async fn another_users_session_is_not_found(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    s.h.core
        .enable_security_fixture(s.h.state.db.clone(), Duration::from_secs(30));
    let native = s.seed_native(&ada, &DeviceKey::new(), None).await;
    let held = s.seed_grant(&bob, CLIENT, None).await;
    let refused = s
        .send_as(
            "DELETE",
            &format!(
                "/{SLUG}/device-sessions/{}",
                crate::wire::wire(crate::wire::DEVICE_SESSION, native.grant)
            ),
            bob.user_id,
            held.jti,
            None,
        )
        .await;
    assert_eq!(refused.status, 404, "{}", refused.body);
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
}

/// R24: no event of these flows holds a refresh or access token, a device or user code, or a
/// DPoP thumbprint or proof: a mismatch, a user's own session end, sign out everywhere, and a
/// device approval and denial.
#[sqlx::test(migrations = false)]
async fn no_event_holds_a_token_code_or_thumbprint(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![(crate::settings::UI_BASE_URL, json!("https://ui.test/"))],
        false,
    )
    .await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut secrets: Vec<String> = Vec::new();

    // A mismatch.
    let key = DeviceKey::new();
    let first = s.seed_native(&ada, &key, None).await;
    let other = DeviceKey::new();
    let proof = s.proof(&other);
    let refused = s
        .refresh_proved(NATIVE, first.refresh.as_deref().unwrap(), Some(&proof))
        .await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    secrets.extend([
        first.refresh.clone().unwrap(),
        first.access.clone(),
        key.jkt(),
        other.jkt(),
        proof,
    ]);

    // The user ends one session, then signs out everywhere but the current one.
    let held = s.seed_grant(&ada, CLIENT, None).await;
    let second = s.seed_native(&ada, &key, None).await;
    let ended = s
        .send_as(
            "DELETE",
            &format!(
                "/{SLUG}/device-sessions/{}",
                crate::wire::wire(crate::wire::DEVICE_SESSION, second.grant)
            ),
            ada.user_id,
            held.jti,
            None,
        )
        .await;
    assert_eq!(ended.status, 204, "{}", ended.body);
    let third = s.seed_native(&ada, &key, None).await;
    let everywhere = s
        .send_as(
            "POST",
            &format!("/{SLUG}/user-sign-outs"),
            ada.user_id,
            held.jti,
            Some(json!({"data": {"type": "user-sign-outs", "attributes": {"userId": crate::wire::wire(crate::wire::USER, ada.user_id)}}})),
        )
        .await;
    assert_eq!(everywhere.status, 201, "{}", everywhere.body);
    assert_eq!(everywhere.json()["data"]["attributes"]["grantsRevoked"], 1);
    assert_eq!(s.userinfo(&held.access).await.status, 200, "the current grant stays");
    for seeded in [&second, &third, &held] {
        secrets.push(seeded.access.clone());
        secrets.extend(seeded.refresh.clone());
    }

    // A device approval and a denial.
    for decision in ["approve", "deny"] {
        let jkt = key.jkt();
        let issued = s
            .form(
                &format!("/{SLUG}/oauth2/device_authorization"),
                &Jar::default(),
                &[("client_id", NATIVE), ("dpop_jkt", jkt.as_str())],
            )
            .await;
        assert_eq!(issued.status, 200, "{}", issued.body);
        let issued = issued.json();
        let user_code = issued["user_code"].as_str().unwrap().to_owned();
        let decided = s
            .send_as(
                "POST",
                &format!("/{SLUG}/device-approvals"),
                ada.user_id,
                held.jti,
                Some(json!({"data": {"type": "device-approvals", "attributes": {"userCode": user_code, "decision": decision}}})),
            )
            .await;
        assert_eq!(decided.status, 201, "{}", decided.body);
        secrets.push(issued["device_code"].as_str().unwrap().to_owned());
        secrets.push(user_code.chars().filter(char::is_ascii_alphabetic).collect());
        secrets.push(user_code);
    }

    let events = crate::audit::it::events(&s).await;
    let names: Vec<&str> = events.iter().filter_map(|e| e["eventType"].as_str()).collect();
    for name in [
        "token.dpop-mismatch",
        "device-session.revoked",
        "user.signed-out-everywhere",
        "device-authorization.approved",
        "device-authorization.denied",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
    let everything = Value::Array(events).to_string();
    for secret in &secrets {
        assert!(!everything.contains(secret.as_str()), "a secret in the audit events");
    }
}
