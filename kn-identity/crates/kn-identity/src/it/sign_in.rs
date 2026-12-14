//! Kn-dev spec p9/02 R33: a sign-in method's `profiles` are judged on the live assignments.
//! Kn-dev spec p9/12 R50: an anonymized user's login is an unknown login.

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

/// Kn-dev spec p9/12 R50: after core anonymized a user and the user rule erased its credentials,
/// a sign-in with its old login and password answers exactly as an unknown login, with the same
/// work (one argon2id and one bcrypt verification, R11's equal work).
#[sqlx::test(migrations = false)]
async fn anonymized_user_is_an_unknown_login(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    assert!(matches!(s.check("ada@example.test", PASSWORD).await, Check::Ok));
    s.h.core.change_principal(s.tenant, ada.user_id, |p| {
        p.status = crate::sweeps::ANONYMIZED.to_owned();
        p.email = None;
    });
    crate::sweeps::user_rule(&s.h.state, s.tenant_id(), ada.user_id)
        .await
        .unwrap();

    let counts = || (s.h.state.hasher.counts().argon2(), s.h.state.hasher.counts().bcrypt());
    for login in ["ada@example.test", "nobody@example.test"] {
        let before = counts();
        assert!(matches!(s.check(login, PASSWORD).await, Check::Failed), "{login}");
        let after = counts();
        assert_eq!((after.0 - before.0, after.1 - before.1), (1, 1), "{login}");
    }
    let answer = |login: &'static str| {
        let s = &s;
        async move {
            let answer = s.sign_in(&mut Jar::default(), login, PASSWORD).await;
            // The form's own request id is per request; everything else must match.
            let marker = "name=\"auth_request\" value=\"";
            let id = answer.body.split(marker).nth(1).and_then(|r| r.split('"').next());
            let body = answer.body.replace(id.unwrap_or(marker), "<request>");
            (answer.status, body.replace(login, "<login>"))
        }
    };
    let anonymized = answer("ada@example.test").await;
    let unknown = answer("nobody@example.test").await;
    assert_ne!(anonymized.0, 303, "no sign-in");
    assert_eq!(anonymized, unknown);
}
