//! Kn-dev spec p9/02 R15: direct login takes the default rule.

use super::*;
use crate::testing::root_assignment;

async fn direct(s: &Stack) -> Answer {
    let body = json!({ "username": "ada@example.test", "password": PASSWORD }).to_string();
    s.send(
        "POST",
        &format!("/{SLUG}/auth/direct-login"),
        None,
        &[],
        Some(("application/json", body)),
    )
    .await
}

/// R15: without a picker: the one used last, else the only one, else the first created; none
/// live is `403` `access_denied`.
#[sqlx::test(migrations = false)]
async fn direct_login_takes_the_default_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        true,
    )
    .await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let root = root_assignment(s.tenant, ada.user_id);
    let bound = |answer: &Answer| claims_of(answer.json()["access_token"].as_str().unwrap())["org_assignment"].clone();
    // Two live, none used: the first created (the root).
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, ada.user_id, node, "Sales", &[]);
    let first = direct(&s).await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(bound(&first), json!(root));
    // The one used last.
    s.h.core.change_assignment(root, |a| a.last_used_at = None);
    s.h.core
        .change_assignment(team, |a| a.last_used_at = Some(Timestamp::now()));
    assert_eq!(bound(&direct(&s).await), json!(team));
    // None live.
    s.h.core.remove_assignment(team);
    s.h.core.suspend_assignment(root, Timestamp::now());
    let refused = direct(&s).await;
    assert_ne!(refused.status, 200, "{}", refused.body);
}
