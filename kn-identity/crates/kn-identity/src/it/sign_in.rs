//! Kn-dev spec p9/02 R33: a sign-in method's `profiles` are judged on the live assignments.

use super::*;
use crate::testing::{SignInStub, root_assignment, seeded_sign_in};

/// R33: the password method allows only "Sales": a user with a "Sales" assignment signs in and
/// is bound to it, the picker shows the root row disabled and refuses it; a user without one
/// fails as today.
#[sqlx::test(migrations = false)]
async fn the_method_is_judged_on_the_picked_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut data = seeded_sign_in();
    data["methods"][0]["profiles"] = json!(["Sales"]);
    s.h.core.set_sign_in(SignInStub::Data(data));
    let (ada, team, _) = s.ada_with_two().await;
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let code = posted.location_query()["code"].clone();
    let answer = s.redeem(&code).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(
        claims_of(answer.json()["access_token"].as_str().unwrap())["org_assignment"],
        json!(team)
    );

    let asked = s.authorize_with(&mut jar, &[("prompt", "select_account")]).await;
    let request = crate::it::picker::picker_of(&asked).unwrap();
    let page = s.picker_page(&jar, &request).await;
    let root = root_assignment(s.tenant, ada.user_id);
    assert!(
        page.body
            .contains(&format!("data-assignment=\"{root}\" data-allowed=\"false\"")),
        "{}",
        page.body
    );
    assert_eq!(s.pick(&mut jar, &request, root).await.status, 400);

    s.user_with_password("bob@example.test", PASSWORD).await;
    let bob = s.sign_in(&mut Jar::default(), "bob@example.test", PASSWORD).await;
    assert_ne!(bob.status, 303, "no live assignment the method allows");
}
