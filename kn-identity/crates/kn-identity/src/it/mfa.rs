//! Kn-dev spec p9/02 R33: the MFA rule is judged on the picked assignment's profile.

use super::*;
use crate::testing::{SignInStub, root_assignment, seeded_sign_in};

/// R33: the rule asks a second factor for the "Sales" profile only. The sign-in that needs the
/// picker is judged on the user's root profile (no step); picking the root assignment gives a
/// code, picking "Sales" signs in again for it, and that sign-in runs the MFA step before any
/// code.
#[sqlx::test(migrations = false)]
async fn the_picked_profile_decides_mfa(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut data = seeded_sign_in();
    data["methods"][0]["mfa"] = json!({ "required": "profiles", "profiles": ["Sales"] });
    s.h.core.set_sign_in(SignInStub::Data(data));
    let (ada, team, _) = s.ada_with_two().await;

    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    let request = crate::it::picker::picker_of(&posted).expect("the picker, no MFA step yet");
    let root = s.pick(&mut jar, &request, root_assignment(s.tenant, ada.user_id)).await;
    assert!(root.location_query().contains_key("code"), "{}", root.location());

    let asked = s.authorize_with(&mut jar, &[("prompt", "select_account")]).await;
    let request = crate::it::picker::picker_of(&asked).unwrap();
    let step_up = s.pick(&mut jar, &request, team).await;
    assert_eq!(step_up.status, 303, "{}", step_up.body);
    assert!(
        !step_up.location_query().contains_key("code"),
        "no code before the step"
    );
    let login = step_up.location();
    assert!(login.contains("/login?auth_request="), "{login}");
    let auth_request = step_up.location_query()["auth_request"].clone();
    let page = s
        .form(
            &format!("/{SLUG}/login"),
            &jar,
            &[
                ("auth_request", &auth_request),
                ("authorize_url", &Stack::authorize_path(&[("prompt", "select_account")])),
                ("username", "ada@example.test"),
                ("password", PASSWORD),
            ],
        )
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("mfa_request"), "the MFA step: {}", page.body);
}
