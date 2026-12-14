//! Kn-dev spec p9/09 → Test map, the kn-identity DB rows of R26 and R27: a node's sign-in policy
//! (`allowedMethods`, `mfaRequired`) as core's lookup answers it on each live assignment.

use std::time::Duration;

use super::*;
use crate::core_client::SignInPolicy;
use crate::testing::root_assignment;

/// `email` with a password and one live assignment, at `node`, and no root one.
pub(crate) async fn at_node(s: &Stack, node: Uuid, email: &str) -> Principal {
    let user = s.user_with_password(email, PASSWORD).await;
    s.h.core.remove_assignment(root_assignment(s.tenant, user.user_id));
    s.h.core.add_assignment(s.tenant, user.user_id, node, "Standard", &[]);
    user
}

/// The node policy allowing only `methods`.
pub(crate) fn only(methods: &[&str]) -> SignInPolicy {
    SignInPolicy {
        allowed_methods: Some(methods.iter().map(|m| (*m).to_owned()).collect()),
        ..SignInPolicy::default()
    }
}

/// The node policy requiring a second factor.
pub(crate) fn mfa_required() -> SignInPolicy {
    SignInPolicy {
        mfa_required: true,
        ..SignInPolicy::default()
    }
}

/// R26: a person whose only assignment is at a node that does not allow the password fails like
/// a wrong password: the same page, after the failure floor (the equal work: both hashes), the
/// reason `method-not-allowed`, and the attempt never counted toward the lockout.
#[sqlx::test(migrations = false)]
async fn a_method_refusal_is_a_wrong_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, crate::audit::it::fast(), false).await;
    let node = s.h.core.add_node("Customer", None);
    s.h.core.set_node_policy(node, only(&["corp-sso"]));
    let ada = at_node(&s, node, "ada@example.test").await;
    let started = std::time::Instant::now();
    let refused = s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD).await;
    assert!(started.elapsed() >= Duration::from_millis(400), "the failure floor");
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let wrong = s
        .sign_in(&mut Jar::default(), "bob@example.test", "a wrong passphrase 7")
        .await;
    assert_eq!(refused.status, wrong.status);
    for page in [&refused, &wrong] {
        assert!(page.body.contains(r#"class="alert-error""#), "{}", page.body);
        assert!(page.body.contains("Invalid email or password."), "{}", page.body);
    }
    assert_eq!(
        s.credential(ada.user_id).await.unwrap().failed_attempts,
        0,
        "never counted"
    );
    assert_eq!(s.credential(bob.user_id).await.unwrap().failed_attempts, 1);
    let failed = crate::audit::it::named(&s, "sign-in.failed").await;
    let reasons: Vec<Value> = failed
        .iter()
        .map(|e| e["payload"]["details"]["reason"].clone())
        .collect();
    assert_eq!(reasons, vec![json!("method-not-allowed"), json!("wrong-password")]);
    // The node allowing it again: the same person signs in.
    s.h.core.set_node_policy(node, only(&["corp-sso", "password"]));
    assert_eq!(
        s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD)
            .await
            .status,
        303
    );
}

/// R27: binding an assignment at a node that requires a factor runs the MFA step, though the
/// method's own rule is `never`; a child's `false` does not loosen its parent's `true` (core
/// combines them `any`).
#[sqlx::test(migrations = false)]
async fn node_mfa_runs_the_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let parent = s.h.core.add_node("Reseller", None);
    let child = s.h.core.add_node("Customer", Some(parent));
    s.h.core.set_node_policy(parent, mfa_required());
    s.h.core.set_node_policy(child, SignInPolicy::default());
    at_node(&s, child, "ada@example.test").await;
    let page = s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD).await;
    assert!(crate::mfa::it::is_enrol_page(&page), "{}", page.body);
    // The root's people are not asked.
    s.user_with_password("bob@example.test", PASSWORD).await;
    let posted = s.sign_in(&mut Jar::default(), "bob@example.test", PASSWORD).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
}

/// R27: a federated method's `acceptAmr` satisfies a node's requirement as it satisfies the
/// method's own rule.
#[sqlx::test(migrations = false)]
async fn accept_amr_satisfies_node_mfa(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::federation::{fed, signed_in};
    let f = fed(pool, connect).await;
    let node = f.s.h.core.add_node("Customer", None);
    f.s.h.core.set_node_policy(node, mfa_required());
    let ada = f.s.user("ada@example.test").await;
    f.s.h.core.remove_assignment(root_assignment(f.s.tenant, ada.user_id));
    f.s.h
        .core
        .add_assignment(f.s.tenant, ada.user_id, node, "Standard", &[]);
    f.set_method(|m| m["mfa"] = json!({"required": "never", "acceptAmr": ["mfa"]}));
    let page = f.sign_in(&mut Jar::default(), |c| c).await;
    assert!(crate::mfa::it::is_enrol_page(&page), "no amr: the step: {}", page.body);
    signed_in(
        &f.sign_in(&mut Jar::default(), |mut c| {
            c["amr"] = json!(["mfa", "pwd"]);
            c
        })
        .await,
    );
    let succeeded = crate::audit::it::named(&f.s, "sign-in.succeeded").await;
    assert_eq!(succeeded.last().unwrap()["payload"]["details"]["secondFactor"], "idp");
}
