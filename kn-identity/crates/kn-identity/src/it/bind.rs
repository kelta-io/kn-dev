//! Kn-dev spec p9/02 R16: the binding is recorded with core after the commit.

use super::*;
use crate::testing::root_assignment;

/// R16: a code's redemption and a switch each record the bound assignment's use.
#[sqlx::test(migrations = false)]
async fn every_binding_records_the_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let root = root_assignment(s.tenant, ada.user_id);
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    assert_eq!(s.h.core.assignment_uses(), [(s.tenant, root)]);
    let node = s.h.core.add_node("Sales", None);
    let team = s.h.core.add_assignment(s.tenant, ada.user_id, node, "Sales", &[]);
    let switched = crate::it::switch::switch(&s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    assert_eq!(s.h.core.assignment_uses(), [(s.tenant, root), (s.tenant, team)]);
    // A plain refresh binds nothing new.
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    assert_eq!(s.h.core.assignment_uses().len(), 2);
}

/// R16: a failed record is logged and decides nothing: the tokens are issued.
#[sqlx::test(migrations = false)]
async fn a_failed_record_decides_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.h.core.fail_assignment_uses(true);
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    assert!(tokens["access_token"].is_string());
    assert!(s.h.core.assignment_uses().is_empty());
    assert_eq!(s.live_grants(ada.user_id).await, 1);
}
