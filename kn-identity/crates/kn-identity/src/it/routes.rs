//! Kn-dev spec p9/07 C9: until slice p9/07 has core judge the binding, the other-user branch of
//! kn-identity's per-user routes answers `403 ORG_NODE_NOT_ENFORCED` to a credential bound below
//! the tenant's root; the caller's own branch, and every branch at the root, are unchanged.

use super::*;
use crate::oidc::dpop::testing::DeviceKey;

/// The seeded rows of another user, Ada: a TOTP factor, a federated link and a native session.
struct Target {
    user: Principal,
    factor: Uuid,
    link: Uuid,
    session: Uuid,
}

async fn seed_target(s: &Stack) -> Target {
    let user = s.user_with_password("ada@example.test", PASSWORD).await;
    let factor = Uuid::now_v7();
    let link = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO identity.mfa_factor (id, tenant_id, user_id, kind, seed_sealed, key_id, last_step) \
         VALUES ($1, $2, $3, 'totp', $4, '0a1b2c3d', 0)",
    )
    .bind(factor)
    .bind(s.tenant)
    .bind(user.user_id)
    .bind(vec![7_u8; 44])
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO identity.federated_identity \
         (id, tenant_id, user_id, provider, issuer, subject, linked_via, email_at_link) \
         VALUES ($1, $2, $3, 'corp', 'https://idp.example.test', 'ada-subject', 'verified-email', $4)",
    )
    .bind(link)
    .bind(s.tenant)
    .bind(user.user_id)
    .bind(&user.email)
    .execute(&mut admin)
    .await
    .unwrap();
    let session = s.seed_native(&user, &DeviceKey::new(), None).await.grant;
    Target {
        user,
        factor,
        link,
        session,
    }
}

/// `(factors, links)` of `user` still stored.
async fn rows_of(s: &Stack, user: Uuid) -> (i64, i64) {
    let mut admin = s.tdb.admin().await;
    let factors = sqlx::query_scalar("SELECT count(*) FROM identity.mfa_factor WHERE user_id = $1")
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let links = sqlx::query_scalar("SELECT count(*) FROM identity.federated_identity WHERE user_id = $1")
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    (factors, links)
}

fn refused(answer: &Answer, what: &str) {
    assert_eq!(answer.status, 403, "{what}: {}", answer.body);
    assert_eq!(answer.json()["errors"][0]["code"], "ORG_NODE_NOT_ENFORCED", "{what}");
}

fn sign_out(user: Uuid) -> Option<Value> {
    Some(json!({"data": {"type": "user-sign-outs", "attributes": {"userId": user}}}))
}

/// C9: an admin bound at a customer node, whose node profile holds `MANAGE_USERS` and whose root
/// profile does too, is refused every other-user branch (`I/mfa-factors` list and reset,
/// `I/federated-identities` list and unlink, `I/device-sessions` list, get and end,
/// `I/user-sign-outs`), by an access token and by a PAT, for a known target and an unknown id
/// alike; nothing is removed or revoked. Its own branch still answers, and the same calls bound
/// at the root pass as before.
#[sqlx::test(migrations = false)]
async fn other_user_branch_refuses_a_non_root_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = seed_target(&s).await;
    let admin = s.admin_caller().await;
    s.h.core
        .enable_security_fixture(s.h.state.db.clone(), Duration::from_secs(30));
    let held = s.seed_grant(&admin, CLIENT, None).await;
    let node = s.h.core.add_node("Customer", None);
    let assignment =
        s.h.core
            .add_assignment(s.tenant, admin.user_id, node, "Admin", &[claim::MANAGE_USERS]);
    let at_node = json!({ "nid": node.to_string(), "aid": assignment.to_string() });
    let pat_at_node = json!({
        "nid": node.to_string(),
        "aid": assignment.to_string(),
        "amr": "pat",
        "cjti": null,
        "cpid": Uuid::now_v7().to_string(),
    });
    let send = |method: &'static str, path: String, extra: &Value, body: Option<Value>| {
        let extra = extra.clone();
        let s = &s;
        async move { s.send_claims(method, &path, admin.user_id, held.jti, extra, body).await }
    };
    let factors = |user: Uuid| format!("/{SLUG}/mfa-factors?filter%5Buser%5D={user}");
    let links = |user: Uuid| format!("/{SLUG}/federated-identities?filter%5Buser%5D={user}");
    let sessions = |user: Uuid| format!("/{SLUG}/device-sessions?filter%5Buser%5D={user}");
    let unknown = Uuid::now_v7();

    // Bound at the node: every other-user branch is refused, the unknown ids the same way.
    for extra in [&at_node, &pat_at_node] {
        refused(
            &send("GET", factors(ada.user.user_id), extra, None).await,
            "factor list",
        );
        refused(&send("GET", links(ada.user.user_id), extra, None).await, "link list");
    }
    for (method, path, body, what) in [
        ("GET", factors(ada.user.user_id), None, "factor list"),
        (
            "DELETE",
            format!("/{SLUG}/mfa-factors/{}", ada.factor),
            None,
            "factor reset",
        ),
        (
            "DELETE",
            format!("/{SLUG}/mfa-factors/{unknown}"),
            None,
            "unknown factor",
        ),
        ("GET", links(ada.user.user_id), None, "link list"),
        (
            "DELETE",
            format!("/{SLUG}/federated-identities/{}", ada.link),
            None,
            "unlink",
        ),
        (
            "DELETE",
            format!("/{SLUG}/federated-identities/{unknown}"),
            None,
            "unknown link",
        ),
        ("GET", sessions(ada.user.user_id), None, "session list"),
        (
            "GET",
            format!("/{SLUG}/device-sessions/{}", ada.session),
            None,
            "session",
        ),
        (
            "DELETE",
            format!("/{SLUG}/device-sessions/{}", ada.session),
            None,
            "session end",
        ),
        (
            "DELETE",
            format!("/{SLUG}/device-sessions/{unknown}"),
            None,
            "unknown session",
        ),
        (
            "POST",
            format!("/{SLUG}/user-sign-outs"),
            sign_out(ada.user.user_id),
            "sign-out",
        ),
    ] {
        refused(&send(method, path, &at_node, body).await, what);
    }
    assert_eq!(rows_of(&s, ada.user.user_id).await, (1, 1));
    assert_eq!(s.live_grants(ada.user.user_id).await, 1);
    assert!(s.revoke_reasons(ada.user.user_id).await.is_empty());

    // Bound at the node, the caller's own branch is unchanged.
    for path in [
        factors(admin.user_id),
        links(admin.user_id),
        format!("/{SLUG}/device-sessions"),
        sessions(admin.user_id),
    ] {
        let own = send("GET", path.clone(), &at_node, None).await;
        assert_eq!(own.status, 200, "{path}: {}", own.body);
    }
    let own = send("GET", factors(admin.user_id), &pat_at_node, None).await;
    assert_eq!(own.status, 200, "{}", own.body);
    let own = send(
        "POST",
        format!("/{SLUG}/user-sign-outs"),
        &at_node,
        sign_out(admin.user_id),
    )
    .await;
    assert_eq!(own.status, 201, "{}", own.body);

    // Bound at the root: the other-user branches answer as before.
    let root = json!({});
    let listed = send("GET", factors(ada.user.user_id), &root, None).await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1);
    let listed = send("GET", links(ada.user.user_id), &root, None).await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1);
    let listed = send("GET", sessions(ada.user.user_id), &root, None).await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1);
    let path = format!("/{SLUG}/device-sessions/{}", ada.session);
    assert_eq!(send("GET", path.clone(), &root, None).await.status, 200);
    let unknown_answer = send("DELETE", format!("/{SLUG}/federated-identities/{unknown}"), &root, None).await;
    assert_eq!(unknown_answer.status, 404, "{}", unknown_answer.body);
    let ended = send("DELETE", path, &root, None).await;
    assert_eq!(ended.status, 204, "{}", ended.body);
    let path = format!("/{SLUG}/federated-identities/{}", ada.link);
    let unlinked = send("DELETE", path, &root, None).await;
    assert_eq!(unlinked.status, 204, "{}", unlinked.body);
    let path = format!("/{SLUG}/mfa-factors/{}", ada.factor);
    let reset = send("DELETE", path, &root, None).await;
    assert_eq!(reset.status, 204, "{}", reset.body);
    assert_eq!(rows_of(&s, ada.user.user_id).await, (0, 0));
    let signed_out = send(
        "POST",
        format!("/{SLUG}/user-sign-outs"),
        &root,
        sign_out(ada.user.user_id),
    )
    .await;
    assert_eq!(signed_out.status, 201, "{}", signed_out.body);
}
