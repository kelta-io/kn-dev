//! Just-in-time provisioning in the callback (kn-dev spec p5/07 → Test map, kn-identity rows):
//! the create branch, the `jit` link, the pending notice and the reapply, against the local HTTPS
//! test IdP of [`super::federation`] and a core stand-in for the federated-users route.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::Jar;
use super::federation::{Fed, SUBJECT, fed, refused_with, signed_in};
use crate::audit::it::named;
use crate::core_client::provisioning::{Mode, Outcome, ProvisionError, Provisioned, subject_sha256};
use crate::testing::provisioned_user;

/// The method's provider with `provisioning`.
fn provisioning(f: &Fed, provisioning: Value, profiles: Option<Value>) {
    f.set_method(|m| {
        m["oidc"]["provisioning"] = provisioning;
        if let Some(profiles) = profiles {
            m["profiles"] = profiles;
        }
    });
}

/// A user core holds in the database only: the stand-in's principal is removed, so the lookup
/// finds nobody (core's create answers it, as a created user).
async fn unknown_user(f: &Fed, email: &str) -> Uuid {
    let user = f.s.user(email).await;
    f.s.h.core.remove_principal(f.s.tenant, user.user_id);
    user.user_id
}

async fn details_of(f: &Fed, event: &str) -> Vec<Value> {
    named(&f.s, event)
        .await
        .into_iter()
        .map(|e| e["payload"]["details"].clone())
        .collect()
}

/// C6, C7: core's receipt answers a create whose link write was lost (`existing`, the same user):
/// the next callback writes the `jit` link, whatever the user's status, shows the pending notice,
/// and once an admin activates the user the sign-in is by the link alone.
#[sqlx::test(migrations = false)]
async fn a_lost_link_write_is_recovered_by_the_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    provisioning(&f, json!({"create": true, "reapply": false}), None);
    // A user core created at an earlier callback whose link was never written: pending, so the
    // email lookup does not find them.
    let ada = f.s.user("ada@example.test").await;
    f.s.h
        .core
        .change_principal(f.s.tenant, ada.user_id, |p| p.status = "PENDING_ACTIVATION".to_owned());
    let id = ada.user_id;
    f.s.h.core.answer_provisioning(Arc::new(move |_, request| {
        assert_eq!(request.mode, Mode::Create);
        Ok(Provisioned {
            org_node: None,
            assignment: None,
            outcome: Outcome::Existing,
            user: provisioned_user(id, "ada@example.test", "PENDING_ACTIVATION", None),
        })
    }));
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("id=\"federation-pending\""), "{}", answer.body);
    assert!(!answer.body.contains("id=\"federation-failed\""), "{}", answer.body);
    let refused = refused_with(&f, &answer).await;
    assert_eq!(refused["reason"], "pending-activation");
    let failed = named(&f.s, "sign-in.failed").await;
    assert_eq!(failed.last().unwrap()["payload"]["user"], json!(id), "{failed:?}");
    let linked = f.links_of(id).await;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].linked_via, "jit");
    let vias: Vec<Value> = details_of(&f, "federated-identity.linked")
        .await
        .into_iter()
        .map(|d| d["via"].clone())
        .collect();
    assert_eq!(vias, vec![json!("jit")]);
    // A second callback finds the link: the same notice, no second link.
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert!(answer.body.contains("id=\"federation-pending\""), "{}", answer.body);
    assert_eq!(f.links_of(id).await.len(), 1);
    let calls = f.s.h.core.provision_requests().len();
    assert_eq!(calls, 1, "a linked sign-in without reapply calls no provisioning");
    // Activated by an admin: signs in by the link.
    f.s.h
        .core
        .change_principal(f.s.tenant, id, |p| p.status = "ACTIVE".to_owned());
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    assert_eq!(f.s.h.core.provision_requests().len(), calls);
    let succeeded = details_of(&f, "sign-in.succeeded").await;
    assert!(succeeded.last().unwrap().get("provisioned").is_none(), "{succeeded:?}");
}

/// C5: kn-identity sends the SHA-256 of `sub`, never `sub`, and only the claims the provisioning
/// names; a created user's first sign-in is `provisioned: created` and linked `jit`.
#[sqlx::test(migrations = false)]
async fn sends_only_the_named_claims(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    provisioning(
        &f,
        json!({
            "create": true, "reapply": false, "status": "ACTIVE", "emailDomains": ["example.test"],
            "require": [{"claim": "/groups", "oneOf": ["kelta"]}],
            "profile": {"rules": [{"claim": "/org/dept", "oneOf": ["sales"], "profile": "Standard"}],
                        "default": null},
            "attributes": {"firstName": "/given_name"},
        }),
        Some(json!(["Standard"])),
    );
    let id = unknown_user(&f, "ada@example.test").await;
    f.s.h.core.answer_provisioning(Arc::new(move |_, _| {
        Ok(Provisioned {
            org_node: None,
            assignment: None,
            outcome: Outcome::Created,
            user: provisioned_user(id, "ada@example.test", "ACTIVE", Some("Standard")),
        })
    }));
    let mut jar = Jar::default();
    signed_in(
        &f.sign_in(&mut jar, |mut c| {
            c["groups"] = json!(["kelta", "other"]);
            c["org"] = json!({"dept": "sales"});
            c["given_name"] = json!("Ada");
            c["family_name"] = json!("Lovelace");
            c["phone_number"] = json!("+31 6 0000 0000");
            c
        })
        .await,
    );
    let requests = f.s.h.core.provision_requests();
    assert_eq!(requests.len(), 1);
    let (tenant, body) = &requests[0];
    assert_eq!(*tenant, f.s.tenant);
    assert_eq!(
        body["claims"],
        json!({"/groups": ["kelta", "other"], "/org/dept": "sales", "/given_name": "Ada"})
    );
    assert_eq!(body["subjectSha256"], json!(subject_sha256(SUBJECT)));
    assert_eq!(body["mode"], "create");
    assert_eq!(body["email"], "ada@example.test");
    assert!(body.get("userId").is_none());
    let text = body.to_string();
    assert!(!text.contains(SUBJECT), "{text}");
    assert!(!text.contains("Lovelace") && !text.contains("+31"), "{text}");
    let linked = f.links_of(id).await;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].linked_via, "jit");
    let succeeded = details_of(&f, "sign-in.succeeded").await;
    assert_eq!(succeeded.last().unwrap()["provisioned"], "created", "{succeeded:?}");
}

/// C8: the reapply runs on a linked sign-in after the user check and before the offer check, so
/// the offer check sees the profile the IdP now maps; a refusal writes nothing of the sign-in.
#[sqlx::test(migrations = false)]
async fn reapply_runs_before_the_offer_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    // A first sign-in links Ada by her verified email (no provisioning yet).
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    assert_eq!(f.links_of(ada.user_id).await.len(), 1);
    // The method is now offered to `Sales` only; Ada holds no profile, the IdP maps `Sales`.
    provisioning(
        &f,
        json!({"create": false, "reapply": true, "profile": {"rules": [{"claim": "/groups", "oneOf": ["sales"], "profile": "Sales"}]}}),
        Some(json!(["Sales"])),
    );
    let id = ada.user_id;
    f.s.h.core.answer_provisioning(Arc::new(move |_, request| {
        assert_eq!(request.mode, Mode::Reapply);
        assert_eq!(request.user_id, Some(id));
        if request.claims.get("/groups") == Some(&json!(["sales"])) {
            Ok(Provisioned {
                org_node: None,
                assignment: None,
                outcome: Outcome::Updated,
                user: provisioned_user(id, "ada@example.test", "ACTIVE", Some("Sales")),
            })
        } else {
            Err(ProvisionError::Refused {
                status: 409,
                code: "PROVISIONING_UNMAPPED".to_owned(),
                claim: None,
            })
        }
    }));
    let mut jar = Jar::default();
    signed_in(
        &f.sign_in(&mut jar, |mut c| {
            c["groups"] = json!(["sales"]);
            c
        })
        .await,
    );
    let body = &f.s.h.core.provision_requests()[0].1;
    assert_eq!(body["mode"], "reapply");
    assert!(body.get("email").is_none());
    let succeeded = details_of(&f, "sign-in.succeeded").await;
    assert_eq!(succeeded.last().unwrap()["provisioned"], "updated", "{succeeded:?}");
    // Claims that map no profile: refused, nothing of the sign-in written.
    let before = succeeded.len();
    let mut jar = Jar::default();
    let answer = f
        .sign_in(&mut jar, |mut c| {
            c["groups"] = json!(["support"]);
            c
        })
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("id=\"federation-failed\""), "{}", answer.body);
    assert_eq!(refused_with(&f, &answer).await["reason"], "profile-unmapped");
    assert_eq!(details_of(&f, "sign-in.succeeded").await.len(), before);
    assert_eq!(f.links_of(id).await.len(), 1);
}

/// C8, D4: the sign-in that links a user the provider did not create (rule `verified-email`)
/// reapplies too, before the offer check; a refused reapply writes no link.
#[sqlx::test(migrations = false)]
async fn a_verified_email_link_reapplies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    // Ada exists, unlinked and with no profile; the method is offered to `Sales` only.
    let ada = f.s.user("ada@example.test").await;
    provisioning(
        &f,
        json!({"create": false, "reapply": true, "profile": {"rules": [{"claim": "/groups", "oneOf": ["sales"], "profile": "Sales"}]}}),
        Some(json!(["Sales"])),
    );
    let id = ada.user_id;
    f.s.h.core.answer_provisioning(Arc::new(move |_, request| {
        assert_eq!(request.mode, Mode::Reapply);
        assert_eq!(request.user_id, Some(id));
        if request.claims.get("/groups") == Some(&json!(["sales"])) {
            Ok(Provisioned {
                org_node: None,
                assignment: None,
                outcome: Outcome::Updated,
                user: provisioned_user(id, "ada@example.test", "ACTIVE", Some("Sales")),
            })
        } else {
            Err(ProvisionError::Refused {
                status: 409,
                code: "PROVISIONING_UNMAPPED".to_owned(),
                claim: None,
            })
        }
    }));
    // Claims that map no profile: refused, no link.
    let mut jar = Jar::default();
    let answer = f
        .sign_in(&mut jar, |mut c| {
            c["groups"] = json!(["support"]);
            c
        })
        .await;
    assert!(answer.body.contains("id=\"federation-failed\""), "{}", answer.body);
    assert_eq!(refused_with(&f, &answer).await["reason"], "profile-unmapped");
    assert!(f.links_of(id).await.is_empty());
    // Claims that map `Sales`: reapplied, offered, linked by verified email.
    let mut jar = Jar::default();
    signed_in(
        &f.sign_in(&mut jar, |mut c| {
            c["groups"] = json!(["sales"]);
            c
        })
        .await,
    );
    let requests = f.s.h.core.provision_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].1["mode"], "reapply");
    let linked = f.links_of(id).await;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].linked_via, "verified-email");
    let succeeded = details_of(&f, "sign-in.succeeded").await;
    assert_eq!(succeeded.last().unwrap()["provisioned"], "updated", "{succeeded:?}");
}
