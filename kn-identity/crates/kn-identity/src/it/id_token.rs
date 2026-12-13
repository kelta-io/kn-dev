//! Kn-dev spec p9/02 R18: the ID token's binding claims.

use super::*;
use crate::settings::CLIENTS;
use crate::testing::{root_assignment, test_clients};

/// R18: an ID token carries `org_node` and `org_assignment` only when the client's
/// `idTokenClaims` lists them; discovery's `claims_supported` names both.
#[sqlx::test(migrations = false)]
async fn carries_the_binding_when_listed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut clients = test_clients();
    for client in clients.as_array_mut().unwrap() {
        if client["clientId"] == CLIENT {
            client["idTokenClaims"]
                .as_array_mut()
                .unwrap()
                .extend([json!("org_node"), json!("org_assignment")]);
        }
    }
    let s = stack_with(pool, connect, vec![(CLIENTS, clients)], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let id = claims_of(tokens["id_token"].as_str().unwrap());
    assert_eq!(id["org_assignment"], json!(root_assignment(s.tenant, ada.user_id)));
    assert_eq!(id["org_node"], json!(s.tenant));
    let access = claims_of(tokens["access_token"].as_str().unwrap());
    assert_eq!(access["org_assignment"], id["org_assignment"]);

    // An unlisted client's ID token has neither; its access token has both.
    let seeded = s.seed_grant(&bob, crate::testing::BODY_CLIENT, None).await;
    let id = claims_of(&seeded.id_token);
    assert!(id.get("org_node").is_none() && id.get("org_assignment").is_none());
    assert_eq!(
        claims_of(&seeded.access)["org_assignment"],
        json!(root_assignment(s.tenant, bob.user_id))
    );

    let discovery = s
        .send(
            "GET",
            &format!("/{SLUG}/.well-known/openid-configuration"),
            None,
            &[],
            None,
        )
        .await;
    let supported = discovery.json()["claims_supported"].clone();
    assert!(supported.as_array().unwrap().contains(&json!("org_node")));
    assert!(supported.as_array().unwrap().contains(&json!("org_assignment")));
}
