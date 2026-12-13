//! Kn-dev spec p9/02 R17: redemption re-reads the code's assignment under the user lock.

use super::*;
use crate::testing::root_assignment;

/// R17, R34: an assignment suspended after the code was issued: the redemption answers
/// `invalid_grant` and issues nothing; a resume does not bring the code back.
#[sqlx::test(migrations = false)]
async fn redemption_refuses_an_assignment_suspended_after_the_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    let root = root_assignment(s.tenant, ada.user_id);
    s.h.core.suspend_assignment(root, Timestamp::now());
    let refused = s.redeem(&code).await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");
    assert_eq!(s.live_grants(ada.user_id).await, 0);

    // A resumed assignment keeps its cutoff: a code picked at or before it stays dead.
    s.h.core.resume_assignment(root);
    let code = s.code(&mut Jar::default(), "ada@example.test").await;
    s.h.core.change_assignment(root, |a| {
        a.cutoff = Some(Timestamp::now() + jiff::SignedDuration::from_secs(5))
    });
    let cut = s.redeem(&code).await;
    assert_eq!(cut.status, 400, "picked before the cutoff: {}", cut.body);
}
