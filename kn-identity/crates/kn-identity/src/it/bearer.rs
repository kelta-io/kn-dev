//! Kn-dev spec p9/02 R25: kn-identity's own bearer routes refuse a token without its binding.

use super::*;

/// R25: `verify_bearer` refuses an access token without `org_node` and `org_assignment`
/// (userinfo and the password change answer `401`); the bound token passes.
#[sqlx::test(migrations = false)]
async fn verify_bearer_refuses_an_unbound_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, CLIENT, None).await;
    let issuer = format!("{ISSUER_BASE}/{SLUG}");
    let now = Timestamp::now();
    assert!(crate::oidc::userinfo::verify_bearer(&s.h.state.keys, &issuer, &seeded.access, now).is_ok());
    assert_eq!(s.userinfo(&seeded.access).await.status, 200);

    let client = s.h.state.settings.platform().client(CLIENT).unwrap();
    let scope = vec!["openid".to_owned(), "email".to_owned()];
    let subject = crate::oidc::claims::Subject {
        user_id: ada.user_id,
        email: ada.email.clone(),
        profile_id: None,
        profile_name: None,
        user_type: "INTERNAL".to_owned(),
        display_name: "Ada".to_owned(),
        email_verified: false,
        binding: None,
    };
    let unbound = crate::oidc::claims::issue(
        &s.h.state.keys,
        &crate::oidc::claims::Issue {
            issuer: &issuer,
            tenant_id: s.tenant,
            client: &client,
            scope: &scope,
            subject: &subject,
            auth_time: now,
            nonce: None,
            sid: None,
            acr: None,
            amr: &[],
            issued_at: now,
        },
    );
    let claims = claims_of(&unbound.access_token);
    assert!(claims.get("org_node").is_none() && claims.get("org_assignment").is_none());
    assert!(crate::oidc::userinfo::verify_bearer(&s.h.state.keys, &issuer, &unbound.access_token, now).is_err());
    assert_eq!(s.userinfo(&unbound.access_token).await.status, 401);
    let change = s.change(Some(&unbound.access_token), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(change.status, 401, "{}", change.body);
}
