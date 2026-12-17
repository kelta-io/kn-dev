//! Kn-dev spec p9/07 R24, R25: the other-user branch of kn-identity's per-user routes asks core's
//! identity-security admission for the credential's binding, root or not, session or PAT; a
//! refused list is empty, a refused get or command `404`. The caller's own branch is unchanged.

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

/// A refused list: `200` and nothing in it (R25).
fn empty(answer: &Answer, what: &str) {
    assert_eq!(answer.status, 200, "{what}: {}", answer.body);
    assert!(
        answer.json()["data"].as_array().unwrap().is_empty(),
        "{what}: {}",
        answer.body
    );
}

/// A refused get or command: `404`, as for an unknown user (R25).
fn hidden(answer: &Answer, what: &str) {
    assert_eq!(answer.status, 404, "{what}: {}", answer.body);
}

fn sign_out(user: Uuid) -> Option<Value> {
    Some(
        json!({"data": {"type": "user-sign-outs", "attributes": {"userId": crate::wire::wire(crate::wire::USER, user)}}}),
    )
}

/// R24, R25: an admin bound at a customer node, whose node profile holds `MANAGE_USERS`, reaches
/// every other-user branch (`I/mfa-factors` list and reset, `I/federated-identities` list and
/// unlink, `I/device-sessions` list, get and end, `I/user-sign-outs`) through core's admission,
/// which names the binding and the credential kind. A user it does not own is an empty list or
/// `404`, nothing removed; without `MANAGE_USERS` on the bound profile a reset is `403`; a user
/// whose every assignment is below the node is reached. The own branch and the root are unchanged.
#[sqlx::test(migrations = false)]
async fn other_user_branches_ask_core(pool: PgPoolOptions, connect: PgConnectOptions) {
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
    let factors = |user: Uuid| {
        format!(
            "/{SLUG}/mfa-factors?filter%5Buser%5D={}",
            crate::wire::wire(crate::wire::USER, user)
        )
    };
    let links = |user: Uuid| {
        format!(
            "/{SLUG}/federated-identities?filter%5Buser%5D={}",
            crate::wire::wire(crate::wire::USER, user)
        )
    };
    let sessions = |user: Uuid| {
        format!(
            "/{SLUG}/device-sessions?filter%5Buser%5D={}",
            crate::wire::wire(crate::wire::USER, user)
        )
    };
    let unknown = Uuid::now_v7();
    let factor = format!("/{SLUG}/mfa-factors/{}", ada.factor);
    let link = format!("/{SLUG}/federated-identities/{}", ada.link);
    let session = format!(
        "/{SLUG}/device-sessions/{}",
        crate::wire::wire(crate::wire::DEVICE_SESSION, ada.session)
    );

    // Ada is not owned (her assignment is the root's): lists are empty, the rest `404`.
    let before = s.h.core.security_requests().len();
    for extra in [&at_node, &pat_at_node] {
        empty(
            &send("GET", factors(ada.user.user_id), extra, None).await,
            "factor list",
        );
        empty(&send("GET", links(ada.user.user_id), extra, None).await, "link list");
    }
    // Core was asked with the binding and the credential kind (R24).
    let asked = s.h.core.security_requests();
    assert_eq!(asked.len() - before, 4);
    for (request, kind) in asked[before..].iter().zip(["OIDC", "OIDC", "PAT", "PAT"]) {
        assert_eq!(request["actor"]["orgAssignmentId"], json!(assignment), "{request}");
        assert_eq!(request["actor"]["credentialKind"], kind, "{request}");
    }
    assert_eq!(asked[before]["action"], "MFA_RESET");
    assert_eq!(asked[before + 1]["action"], "FEDERATED_IDENTITY");
    for (method, path, body, what) in [
        ("DELETE", factor.clone(), None, "factor reset"),
        (
            "DELETE",
            format!("/{SLUG}/mfa-factors/{unknown}"),
            None,
            "unknown factor",
        ),
        ("DELETE", link.clone(), None, "unlink"),
        (
            "DELETE",
            format!("/{SLUG}/federated-identities/{unknown}"),
            None,
            "unknown link",
        ),
        ("GET", sessions(ada.user.user_id), None, "session list"),
        ("GET", session.clone(), None, "session"),
        ("DELETE", session.clone(), None, "session end"),
        (
            "DELETE",
            format!(
                "/{SLUG}/device-sessions/{}",
                crate::wire::wire(crate::wire::DEVICE_SESSION, unknown)
            ),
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
        hidden(&send(method, path, &at_node, body).await, what);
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

    // Bound at the root: the other-user branches answer as before.
    let root = json!({});
    for path in [
        factors(ada.user.user_id),
        links(ada.user.user_id),
        sessions(ada.user.user_id),
    ] {
        let listed = send("GET", path.clone(), &root, None).await;
        assert_eq!(listed.status, 200, "{path}: {}", listed.body);
        assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1, "{path}");
    }
    assert_eq!(send("GET", session.clone(), &root, None).await.status, 200);

    // Ada's every assignment below the node: the node admin owns her (R18).
    let team = s.h.core.add_node("Team", Some(node));
    s.h.core
        .change_assignment(crate::testing::root_assignment(s.tenant, ada.user.user_id), |a| {
            a.node = team;
        });
    // Without MANAGE_USERS on the bound profile, a reset is `403` (R24 (3)).
    s.h.core
        .change_assignment(assignment, |a| a.permissions = Some(Vec::new()));
    let refused = send("DELETE", factor.clone(), &at_node, None).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    empty(
        &send("GET", links(ada.user.user_id), &at_node, None).await,
        "no MANAGE_USERS",
    );
    s.h.core.change_assignment(assignment, |a| {
        a.permissions = Some(vec![claim::MANAGE_USERS.to_owned()]);
    });
    for path in [
        factors(ada.user.user_id),
        links(ada.user.user_id),
        sessions(ada.user.user_id),
    ] {
        let listed = send("GET", path.clone(), &at_node, None).await;
        assert_eq!(listed.status, 200, "{path}: {}", listed.body);
        assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1, "{path}");
    }
    let listed = send("GET", links(ada.user.user_id), &pat_at_node, None).await;
    assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1, "{}", listed.body);
    assert_eq!(send("GET", session.clone(), &at_node, None).await.status, 200);
    let ended = send("DELETE", session, &at_node, None).await;
    assert_eq!(ended.status, 204, "{}", ended.body);
    let unlinked = send("DELETE", link, &at_node, None).await;
    assert_eq!(unlinked.status, 204, "{}", unlinked.body);
    let reset = send("DELETE", factor, &at_node, None).await;
    assert_eq!(reset.status, 204, "{}", reset.body);
    assert_eq!(rows_of(&s, ada.user.user_id).await, (0, 0));
    let signed_out = send(
        "POST",
        format!("/{SLUG}/user-sign-outs"),
        &at_node,
        sign_out(ada.user.user_id),
    )
    .await;
    assert_eq!(signed_out.status, 201, "{}", signed_out.body);
}
