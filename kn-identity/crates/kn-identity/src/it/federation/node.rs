//! Kn-dev spec p9/09 → Test map, the kn-identity DB rows of R15, R18, R19, R32, R33 and R35: a
//! provider and its method bound to a customer's node, against the local HTTPS test IdP of
//! [`super`].
//!
//! The fixture: the method [`METHOD`] bound to the node "Customer" under the root, its email
//! domain `example.test` `ACTIVE` at that node, and the people of the customer holding one
//! assignment there (no root assignment).

use std::sync::Arc;

use super::*;
use crate::core_client::provisioning::{Mode, Outcome, Provisioned};
use crate::testing::{provisioned_user, root_assignment};

/// The customer's domain.
const DOMAIN: &str = "example.test";

/// The method bound to `node`, then `change`.
fn bind(f: &Fed, node: Uuid, change: impl FnOnce(&mut Value)) {
    f.set_method(|m| {
        m["orgNodeId"] = json!(node);
        change(m);
    });
}

/// The fixture: the stack, the customer's node, its domain [`DOMAIN`] `ACTIVE` naming the method.
async fn customer_fed(pool: PgPoolOptions, connect: PgConnectOptions) -> (Fed, Uuid) {
    let f = fed(pool, connect).await;
    let node = f.s.h.core.add_node("Customer", None);
    bind(&f, node, |_| {});
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, node, Some(METHOD), true);
    (f, node)
}

/// A person of the customer: `email` with one live assignment, at `node`, and no root one.
async fn person(f: &Fed, node: Uuid, email: &str) -> Uuid {
    let user = f.s.user(email).await.user_id;
    f.s.h.core.remove_assignment(root_assignment(f.s.tenant, user));
    f.s.h.core.add_assignment(f.s.tenant, user, node, "Standard", &[]);
    user
}

/// [`person`] with the password [`PASSWORD`].
async fn person_with_password(f: &Fed, node: Uuid, email: &str) -> Uuid {
    let user = f.s.user_with_password(email, PASSWORD).await.user_id;
    f.s.h.core.remove_assignment(root_assignment(f.s.tenant, user));
    f.s.h.core.add_assignment(f.s.tenant, user, node, "Standard", &[]);
    user
}

/// Each link's id, node and provider.
async fn link_rows(f: &Fed, user: Uuid) -> Vec<(Uuid, Option<Uuid>, String)> {
    f.links_of(user)
        .await
        .into_iter()
        .map(|l| (l.id, l.org_node_id, l.provider))
        .collect()
}

/// The answer is the client's redirect with `error=access_denied`.
fn access_denied(answer: &Answer) {
    assert!(matches!(answer.status, 302 | 303), "{}", answer.body);
    assert!(answer.location().starts_with(REDIRECT), "{}", answer.location());
    assert_eq!(
        answer.location_query()["error"],
        "access_denied",
        "{}",
        answer.location()
    );
}

/// The second provider `corp-idp-2` of the same issuer: a whole sign-in through it.
async fn second_provider(f: &Fed) -> Answer {
    let issuer = f.idp.issuer.clone();
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    assert!(started.query["redirect_uri"].ends_with("/federation/callback/corp-idp-2"));
    let code = Uuid::now_v7().to_string();
    f.issue(&started, &code, None);
    f.callback_at(
        &mut jar,
        "corp-idp-2",
        &[("code", &code), ("state", &started.query["state"]), ("iss", &issuer)],
    )
    .await
}

/// A sign-in of `subject` with the verified `email`.
async fn sign_in_as(f: &Fed, subject: &str, email: &str) -> Answer {
    let (subject, email) = (subject.to_owned(), email.to_owned());
    f.sign_in(&mut Jar::default(), move |mut c| {
        c["sub"] = json!(subject);
        c["email"] = json!(email);
        c
    })
    .await
}

/// The refusal's reason.
async fn reason_of(f: &Fed, answer: &Answer) -> Value {
    refused_with(f, answer).await["reason"].clone()
}

/// A provisioning stand-in that answers `user` for every call (a create: `Created`).
fn answers(f: &Fed, user: Uuid, email: &'static str) {
    f.s.h.core.answer_provisioning(Arc::new(move |_, request| {
        Ok(Provisioned {
            org_node: None,
            assignment: None,
            outcome: if request.mode == Mode::Create {
                Outcome::Created
            } else {
                Outcome::Updated
            },
            user: provisioned_user(user, email, "ACTIVE", Some("Standard")),
        })
    }));
}

/// R15: the domain rule on every callback outcome, before anything is written: a link by
/// `verified-email`, a `confirm-password` link (its page and its post), a linked sign-in, a JIT
/// create and a reapply. Each refusal is `email-domain-not-verified` on the failure page; the
/// same person at the verified domain signs in.
#[sqlx::test(migrations = false)]
async fn the_domain_rule_on_every_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;

    // A `verified-email` link: the ID token's email.
    let ada = person(&f, node, "ada@other.test").await;
    let answer = sign_in_as(&f, "ada-subject", "ada@other.test").await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert!(f.links_of(ada).await.is_empty());
    let bob = person(&f, node, "bob@example.test").await;
    signed_in(&sign_in_as(&f, "bob-subject", "bob@example.test").await);
    assert_eq!(f.links_of(bob).await.len(), 1);

    // A linked sign-in: the user's current email, not the ID token's.
    f.s.h
        .core
        .change_principal(f.s.tenant, bob, |p| p.email = Some("bob@other.test".to_owned()));
    let answer = sign_in_as(&f, "bob-subject", "bob@example.test").await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    f.s.h
        .core
        .change_principal(f.s.tenant, bob, |p| p.email = Some("bob@example.test".to_owned()));

    // A reapply: refused before core's route is called.
    answers(&f, bob, "bob@example.test");
    bind(&f, node, |m| {
        m["oidc"]["provisioning"] = json!({"create": false, "reapply": true})
    });
    signed_in(&sign_in_as(&f, "bob-subject", "bob@example.test").await);
    let calls = f.s.h.core.provision_requests().len();
    assert_eq!(calls, 1, "the allowed reapply called core");
    f.s.h
        .core
        .change_principal(f.s.tenant, bob, |p| p.email = Some("bob@other.test".to_owned()));
    let answer = sign_in_as(&f, "bob-subject", "bob@example.test").await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert_eq!(f.s.h.core.provision_requests().len(), calls, "no reapply");

    // A JIT create: refused before core's route is called.
    bind(&f, node, |m| {
        m["oidc"]["provisioning"] = json!({"create": true, "reapply": false})
    });
    let answer = sign_in_as(&f, "new-subject", "new@other.test").await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert_eq!(f.s.h.core.provision_requests().len(), calls, "no create");

    // A `confirm-password` link: no confirmation page for another domain.
    bind(&f, node, |m| m["oidc"]["linkRule"] = json!("confirm-password"));
    person_with_password(&f, node, "carol@other.test").await;
    let answer = sign_in_as(&f, "carol-subject", "carol@other.test").await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert!(!answer.body.contains(r#"name="link_request""#), "{}", answer.body);
    // Its post: the domain lapsed after the page was shown.
    let dan = person_with_password(&f, node, "dan@example.test").await;
    let mut jar = Jar::default();
    let page = f
        .sign_in(&mut jar, |mut c| {
            c["sub"] = json!("dan-subject");
            c["email"] = json!("dan@example.test");
            c
        })
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    let request = super::link_request_of(&page);
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, node, Some(METHOD), false);
    let answer = super::confirm(&f, &mut jar, &request, PASSWORD).await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert!(f.links_of(dan).await.is_empty());
    assert_eq!(
        f.s.credential(dan).await.unwrap().failed_attempts,
        0,
        "the password was never checked"
    );
}

/// R15: a domain removed after the link refuses the next sign-in; the link stays.
#[sqlx::test(migrations = false)]
async fn a_removed_domain_refuses_the_next_sign_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    let ada = person(&f, node, "ada@example.test").await;
    signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);
    f.s.h.core.remove_email_domain(f.s.tenant, DOMAIN);
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert!(jar.session().is_none());
    assert_eq!(f.links_of(ada).await.len(), 1, "the link stays");
}

/// R15: a lapsed domain, and a domain moved to a sibling (out of the provider's subtree), refuse;
/// a domain at a node below the provider's speaks for it.
#[sqlx::test(migrations = false)]
async fn a_lapsed_or_moved_domain_refuses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    person(&f, node, "ada@example.test").await;
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, node, Some(METHOD), false);
    let answer = f.sign_in(&mut Jar::default(), |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    let sibling = f.s.h.core.add_node("Sibling", None);
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, sibling, Some(METHOD), true);
    let answer = f.sign_in(&mut Jar::default(), |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    let child = f.s.h.core.add_node("Subsidiary", Some(node));
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, child, Some(METHOD), true);
    signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);
}

/// R15: a refusal writes nothing: no link, no provisioning call, no session, no
/// `federated-identity.linked` and no `sign-in.succeeded`.
#[sqlx::test(migrations = false)]
async fn a_refusal_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    let ada = person(&f, node, "ada@other.test").await;
    answers(&f, ada, "ada@other.test");
    bind(&f, node, |m| {
        m["oidc"]["provisioning"] = json!({"create": true, "reapply": true})
    });
    let mut jar = Jar::default();
    let answer = f
        .sign_in(&mut jar, |mut c| {
            c["email"] = json!("ada@other.test");
            c
        })
        .await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    assert!(answer.body.contains("id=\"federation-failed\""), "{}", answer.body);
    assert!(jar.session().is_none());
    assert!(f.links_of(ada).await.is_empty());
    assert!(f.s.h.core.provision_requests().is_empty());
    assert!(named(&f.s, "federated-identity.linked").await.is_empty());
    assert!(named(&f.s, "sign-in.succeeded").await.is_empty());
    assert_eq!(f.s.live_grants(ada).await, 0);
}

/// R18: a node-bound method allows none of a person's live assignments (the root only, or a
/// sibling's): `method-not-allowed` before any link or reapply write. A person with no live
/// assignment at all is `access_denied` after the sign-in.
#[sqlx::test(migrations = false)]
async fn no_allowed_assignment_writes_no_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await.user_id;
    answers(&f, ada, "ada@example.test");
    bind(&f, node, |m| {
        m["oidc"]["provisioning"] = json!({"create": false, "reapply": true})
    });
    let answer = f.sign_in(&mut Jar::default(), |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "method-not-allowed");
    assert!(f.links_of(ada).await.is_empty());
    assert!(f.s.h.core.provision_requests().is_empty(), "no reapply");

    let sibling = f.s.h.core.add_node("Sibling", None);
    f.s.h.core.remove_assignment(root_assignment(f.s.tenant, ada));
    let held = f.s.h.core.add_assignment(f.s.tenant, ada, sibling, "Standard", &[]);
    let answer = f.sign_in(&mut Jar::default(), |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "method-not-allowed");
    assert!(f.links_of(ada).await.is_empty());
    assert!(f.s.h.core.provision_requests().is_empty(), "no reapply");

    // No live assignment: authenticated, then 02 R13's `access_denied` (no reapply here: the
    // stand-in's reapply gives the user back a root assignment).
    f.s.h.core.remove_assignment(held);
    bind(&f, node, |_| {});
    access_denied(&f.sign_in(&mut Jar::default(), |c| c).await);
}

/// R19: a grant holder never signs in through a node-bound method, even holding an assignment at
/// the customer's node that the method allows (the grant goes with the root assignment, which the
/// method does not allow).
#[sqlx::test(migrations = false)]
async fn a_grant_holder_never_signs_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await.user_id;
    f.s.h.core.add_assignment(f.s.tenant, ada, node, "Standard", &[]);
    f.s.h
        .core
        .change_principal(f.s.tenant, ada, |p| p.platform_admin = true);
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "grant-holder");
    assert!(jar.session().is_none());
    assert!(f.links_of(ada).await.is_empty());
}

/// R32: `email-domain-not-verified`, `method-not-allowed` and `link-node-mismatch` are written on
/// `sign-in.failed` with no email, domain or claim value in the event.
#[sqlx::test(migrations = false)]
async fn refusal_is_audited_without_the_email(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    person(&f, node, "ada@other.test").await;
    let answer = sign_in_as(&f, "ada-subject", "ada@other.test").await;
    assert_eq!(reason_of(&f, &answer).await, "email-domain-not-verified");
    f.s.user("bob@example.test").await;
    let answer = sign_in_as(&f, "bob-subject", "bob@example.test").await;
    assert_eq!(reason_of(&f, &answer).await, "method-not-allowed");
    let carol = person(&f, node, "carol@example.test").await;
    signed_in(&sign_in_as(&f, "carol-subject", "carol@example.test").await);
    f.set_method(|_| {});
    let answer = sign_in_as(&f, "carol-subject", "carol@example.test").await;
    assert_eq!(reason_of(&f, &answer).await, "link-node-mismatch");
    assert_eq!(f.links_of(carol).await.len(), 1);
    let failed = named(&f.s, "sign-in.failed").await;
    let reasons: Vec<Value> = failed
        .iter()
        .map(|e| e["payload"]["details"]["reason"].clone())
        .collect();
    assert_eq!(
        reasons,
        vec![
            json!("email-domain-not-verified"),
            json!("method-not-allowed"),
            json!("link-node-mismatch")
        ]
    );
    for event in failed {
        let text = event.to_string();
        for secret in ["other.test", "example.test", "ada@", "bob@", "carol@", "-subject"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}

/// R33: a person whose node is suspended has no live assignment: the sign-in through the node's
/// provider ends in `access_denied` "No active assignment".
#[sqlx::test(migrations = false)]
async fn a_suspended_node_is_access_denied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    person(&f, node, "ada@example.test").await;
    signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);
    f.s.h.core.suspend_node(node, true, f.s.h.state.clock.now());
    let answer = f.sign_in(&mut Jar::default(), |c| c).await;
    access_denied(&answer);
    assert_eq!(answer.location_query()["error_description"], "No active assignment");
}

/// R35: a link carries its provider's node and is used only there: re-created tenant-wide or at a
/// sibling, the provider's sign-in is `link-node-mismatch` and the link stays; a tenant-wide link
/// is not used by a node-bound provider either.
#[sqlx::test(migrations = false)]
async fn a_link_at_another_node_refuses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    let ada = person(&f, node, "ada@example.test").await;
    signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);
    let linked = link_rows(&f, ada).await;
    assert_eq!(linked[0].1, Some(node));

    // Tenant-wide now.
    f.set_method(|_| {});
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "link-node-mismatch");
    assert!(jar.session().is_none());
    // At a sibling.
    let sibling = f.s.h.core.add_node("Sibling", None);
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, sibling, Some(METHOD), true);
    f.s.h.core.add_assignment(f.s.tenant, ada, sibling, "Standard", &[]);
    bind(&f, sibling, |_| {});
    let answer = f.sign_in(&mut Jar::default(), |c| c).await;
    assert_eq!(reason_of(&f, &answer).await, "link-node-mismatch");
    assert_eq!(link_rows(&f, ada).await, linked, "the link stays as it was");

    // A tenant-wide link, then the provider bound to a node.
    let bob = f.s.user("bob@example.test").await.user_id;
    f.set_method(|_| {});
    signed_in(&sign_in_as(&f, "bob-subject", "bob@example.test").await);
    assert_eq!(f.links_of(bob).await[0].org_node_id, None);
    f.s.h.core.add_assignment(f.s.tenant, bob, node, "Standard", &[]);
    bind(&f, node, |_| {});
    let answer = sign_in_as(&f, "bob-subject", "bob@example.test").await;
    assert_eq!(reason_of(&f, &answer).await, "link-node-mismatch");
}

/// R35, p5/06 N6: a new provider of the same issuer adopts the links only at the same node.
#[sqlx::test(migrations = false)]
async fn adoption_only_at_the_same_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, node) = customer_fed(pool, connect).await;
    let ada = person(&f, node, "ada@example.test").await;
    signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);
    let before = link_rows(&f, ada).await;
    f.s.h.core.put_oidc_secret(f.s.tenant, "corp-idp-2", SECRET);
    // Re-created at another node: adopts nothing.
    let other = f.s.h.core.add_node("Elsewhere", None);
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, other, Some(METHOD), true);
    f.s.h.core.add_assignment(f.s.tenant, ada, other, "Standard", &[]);
    bind(&f, other, |m| m["provider"] = json!("corp-idp-2"));
    let answer = second_provider(&f).await;
    assert_eq!(reason_of(&f, &answer).await, "link-node-mismatch");
    assert_eq!(link_rows(&f, ada).await, before);
    // Re-created at the same node: adopts the link.
    f.s.h
        .core
        .put_email_domain(f.s.tenant, DOMAIN, node, Some(METHOD), true);
    bind(&f, node, |m| m["provider"] = json!("corp-idp-2"));
    signed_in(&second_provider(&f).await);
    let after = link_rows(&f, ada).await;
    assert_eq!(after, vec![(before[0].0, Some(node), "corp-idp-2".to_owned())]);
}
