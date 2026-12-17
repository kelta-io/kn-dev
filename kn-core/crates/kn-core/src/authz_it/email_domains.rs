//! Kn-dev spec p9/09 R4, R8–R10, R32, R33 against a real Postgres: the `org-node-email-domains`
//! API, the scheduled job's second walk and the decommission. The resolver is p9/10's loopback
//! [`FakeDns`](core_tenancy::domains::dns::testing::FakeDns) through `domain_jobs::World`, and the
//! clock is the rows' (a case moves a timestamp back). The test map's names are
//! `crate::email_domains_it`'s, which call these bodies.

use core_tenancy::domains::proof::{self, Outcome};
use kn_service::assertion::Binding;

use super::domain_jobs::World;
use super::*;

pub(super) const EMAIL_DOMAINS: &str = "org-node-email-domains";

fn body(domain: &str, node: Uuid) -> Value {
    json!({"data": {"type": EMAIL_DOMAINS,
        "attributes": {"domain": domain},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}})
}

/// `POST /api/org-node-email-domains` as `t`'s admin.
pub(super) async fn add(h: &Harness, t: &T, domain: &str, node: Uuid) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &api_path(t, EMAIL_DOMAINS),
        t,
        Some(t.admin),
        Some(body(domain, node)),
    )
    .await
}

/// An added `PENDING` email domain of `t` at its root.
pub(super) async fn added(h: &Harness, t: &T, domain: &str) -> Uuid {
    let (status, answer) = add(h, t, domain, t.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    crate::testing::parse_any(&resource_id(&answer)).unwrap()
}

impl World {
    /// One check of the email domain `id`, as the job runs it.
    async fn check_email(&self, t: &T, id: Uuid) -> Option<Outcome> {
        let domains = self.domains().await;
        crate::email_domains::check::run(&domains, &self.h.emitter, &self.h.scope(t).await, id, None)
            .await
            .unwrap()
            .map(|checked| checked.outcome)
    }

    /// DNS answers `id`'s proof at its record name.
    async fn publish_email(&self, id: Uuid) {
        let (name, token) = self.email_proof(id).await;
        self.dns.set(&name, &[proof::record_value(&token).as_str()]);
    }

    async fn email_proof(&self, id: Uuid) -> (String, String) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as("SELECT record_name, token FROM org_node_email_domain WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// `(status, lapsedReason, lastCheckResult)` of `id`; `None` when it is gone.
    async fn email_row(&self, id: Uuid) -> Option<(String, Option<String>, Option<String>)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as("SELECT status, lapsed_reason, last_check_result FROM org_node_email_domain WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
    }

    /// Moves `column` of the email domain `id` `interval` into the past.
    async fn email_ago(&self, id: Uuid, column: &str, interval: &str) {
        let sql = match column {
            "last_checked_at" => {
                "UPDATE org_node_email_domain SET last_checked_at = now() - $2::interval WHERE id = $1"
            }
            "proof_missing_since" => {
                "UPDATE org_node_email_domain SET proof_missing_since = now() - $2::interval WHERE id = $1"
            }
            "status_changed_at" => {
                "UPDATE org_node_email_domain SET status_changed_at = now() - $2::interval WHERE id = $1"
            }
            other => panic!("not a clock column: {other}"),
        };
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(sql)
            .bind(id)
            .bind(interval)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// An `ACTIVE` email domain of `t` through a real check.
    async fn active_email(&self, t: &T, domain: &str) -> Uuid {
        let id = added(&self.h, t, domain).await;
        self.publish_email(id).await;
        assert_eq!(self.check_email(t, id).await, Some(Outcome::Verified));
        assert_eq!(self.email_row(id).await.map(|r| r.0).as_deref(), Some("ACTIVE"));
        id
    }

    /// The audit details of `event_type` on `id` in `t`, once `expected` arrived; then a short
    /// wait so a duplicate would show.
    async fn email_audits(&self, t: &T, event_type: &str, id: Uuid, expected: usize) -> Vec<Value> {
        let read = || async {
            let mut admin = self.h.tdb.admin().await;
            sqlx::query_scalar::<_, Value>(
                "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 AND target_id = $3 \
                 ORDER BY occurred_at, id",
            )
            .bind(t.uuid())
            .bind(event_type)
            .bind(id.to_string())
            .fetch_all(&mut admin)
            .await
            .unwrap()
        };
        for _ in 0..150 {
            if read().await.len() >= expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        read().await
    }
}

// ---- R8 -----------------------------------------------------------------------------------------

/// R8: `quota.max-email-domains` counts the tenant's rows; the add past it is `409
/// QUOTA_EXCEEDED`, and another tenant's count is its own.
pub(crate) async fn max_email_domains_refuses_at_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("quota.max-email-domains", "2")]).await;
    let t = &h.b;
    added(&h, t, "one.example.com").await;
    added(&h, t, "two.example.com").await;
    let (status, body) = add(&h, t, "three.example.com", t.uuid()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "QUOTA_EXCEEDED", "{body}");
    let (status, body) = add(&h, &h.a, "three.example.com", h.a.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R8: each add consumes `quota.email-domain-adds-per-day`; a delete refunds nothing.
pub(crate) async fn adds_per_day_count_deletes_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("quota.email-domain-adds-per-day", "2")]).await;
    let t = &h.b;
    let first = added(&h, t, "one.example.com").await;
    let (status, body) = h.delete(t, t.admin, EMAIL_DOMAINS, &first.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    added(&h, t, "two.example.com").await;
    let (status, body) = add(&h, t, "three.example.com", t.uuid()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "QUOTA_EXCEEDED", "{body}");
    let (status, body) = add(&h, &h.a, "three.example.com", h.a.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "another tenant's day is its own: {body}");
}

// ---- R9 -----------------------------------------------------------------------------------------

/// R9: one run of `core.domain-checks` checks the tenant's custom domains and its email domains.
pub(crate) async fn the_job_checks_both_collections(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let host = w.add(t, "shop.example.com").await;
    let email = added(&w.h, t, "mail.example.com").await;
    w.publish_email(email).await;
    let (checked, _, _) = w.sweep(t).await;
    assert_eq!(checked, 2, "both rows were due");
    assert_eq!(w.status(host).await.as_deref(), Some("PENDING"));
    assert_eq!(
        w.email_row(email).await,
        Some(("ACTIVE".to_owned(), None, Some("VERIFIED".to_owned())))
    );
    assert_eq!(
        w.h.count(
            "SELECT count(*) FROM org_node_email_domain_check WHERE tenant_id = $1",
            t
        )
        .await,
        1
    );
}

/// R9 (p9/10 R14): an `ACTIVE` email domain whose proof is gone stays `ACTIVE` through the grace
/// and lapses `proof-missing` after it.
pub(crate) async fn missing_proof_lapses_after_the_grace(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active_email(t, "mail.example.com").await;
    w.dns.remove(&w.email_proof(id).await.0);
    w.email_ago(id, "last_checked_at", "25 hours").await;
    w.sweep(t).await;
    assert_eq!(
        w.email_row(id).await.map(|r| r.0).as_deref(),
        Some("ACTIVE"),
        "within the grace"
    );
    w.email_ago(id, "proof_missing_since", "71 hours").await;
    w.email_ago(id, "last_checked_at", "25 hours").await;
    w.sweep(t).await;
    assert_eq!(
        w.email_row(id).await.map(|r| r.0).as_deref(),
        Some("ACTIVE"),
        "71 hours < 72"
    );
    w.email_ago(id, "proof_missing_since", "73 hours").await;
    w.email_ago(id, "last_checked_at", "25 hours").await;
    w.sweep(t).await;
    let row = w.email_row(id).await.unwrap();
    assert_eq!((row.0.as_str(), row.1.as_deref()), ("LAPSED", Some("proof-missing")));
}

// ---- R10 ----------------------------------------------------------------------------------------

/// R10, C1: two tenants add the same domain and both become `ACTIVE`: an email domain is unique
/// per tenant only, and neither add or check answers anything about the other.
pub(crate) async fn two_tenants_are_both_active(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let b = w.active_email(&w.h.b, "shared.example.com").await;
    let a = w.active_email(&w.h.a, "shared.example.com").await;
    assert_ne!(a, b);
    assert_eq!(w.email_row(b).await.map(|r| r.0).as_deref(), Some("ACTIVE"));
    assert_eq!(w.email_row(a).await.map(|r| r.0).as_deref(), Some("ACTIVE"));
    let (status, body) =
        w.h.get(&format!("{}/{b}", api_path(&w.h.a, EMAIL_DOMAINS)), &w.h.a, w.h.a.admin)
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "R31: {body}");
}

// ---- R32 ----------------------------------------------------------------------------------------

/// R32: each transition audits exactly once: added, verified, moved, lapsed, expired; removed.
/// No entry holds an email.
pub(crate) async fn every_transition_audits_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active_email(t, "mail.example.com").await;
    assert_eq!(
        w.check_email(t, id).await,
        Some(Outcome::Verified),
        "a re-check audits nothing"
    );
    let north = w.h.region_node(t, "North").await;
    let moved = json!({"data": {"type": EMAIL_DOMAINS, "id": id,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": north}}}}});
    let path = format!("{}/{id}", api_path(t, EMAIL_DOMAINS));
    let (status, answer) = w.h.call(Method::PATCH, &path, t, Some(t.admin), Some(moved)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    w.dns.remove(&w.email_proof(id).await.0);
    w.email_ago(id, "proof_missing_since", "73 hours").await;
    w.email_ago(id, "last_checked_at", "25 hours").await;
    w.sweep(t).await;
    w.email_ago(id, "last_checked_at", "25 hours").await;
    w.sweep(t).await;
    w.email_ago(id, "status_changed_at", "31 days").await;
    w.email_ago(id, "last_checked_at", "25 hours").await;
    assert_eq!(w.sweep(t).await.1, 1, "the old lapsed row expires");
    for (event, reason) in [
        ("org-node-email-domain.added", None),
        ("org-node-email-domain.verified", None),
        ("org-node-email-domain.moved", None),
        ("org-node-email-domain.lapsed", Some("proof-missing")),
        ("org-node-email-domain.expired", None),
    ] {
        let audits = w.email_audits(t, event, id, 1).await;
        assert_eq!(audits.len(), 1, "{event}: {audits:?}");
        if let Some(reason) = reason {
            assert_eq!(audits[0]["reason"], reason, "{event}: {audits:?}");
        }
        assert!(!audits[0].to_string().contains('@'), "{event}: {audits:?}");
    }
    let removed = added(&w.h, t, "gone.example.com").await;
    let (status, body) = w.h.delete(t, t.admin, EMAIL_DOMAINS, &removed.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let audits = w.email_audits(t, "org-node-email-domain.removed", removed, 1).await;
    assert_eq!(audits.len(), 1, "{audits:?}");
}

// ---- R4 -----------------------------------------------------------------------------------------

/// R4: email domains are the root's: a binding below the root neither reads nor adds them
/// (`403 ORG_NODE_NOT_ENFORCED` from the tree gate), whatever its profile.
pub(crate) async fn email_domains_are_root_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    added(&h, t, "mail.example.com").await;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, member, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let binding = Binding {
        node: north,
        assignment: crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap(),
    };
    let path = api_path(t, EMAIL_DOMAINS);
    let (status, answer) = h.call_bound(binding, Method::GET, &path, t, member, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["errors"][0]["code"], "ORG_NODE_NOT_ENFORCED", "{answer}");
    let (status, answer) = h
        .call_bound(
            binding,
            Method::POST,
            &path,
            t,
            member,
            Some(body_of("other.example.com", north)),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["errors"][0]["code"], "ORG_NODE_NOT_ENFORCED", "{answer}");
}

fn body_of(domain: &str, node: Uuid) -> Value {
    body(domain, node)
}

// ---- R33 ----------------------------------------------------------------------------------------

/// R33: a sandbox's decommission deletes its email domains, its node setting values, its
/// node-bound methods and then its node-bound providers, so no `RESTRICT` reference keeps a node.
pub(crate) async fn decommission_deletes_before_nodes(pool: PgPoolOptions, connect: PgConnectOptions) {
    super::sandboxes::decommission_deletes_node_identity(pool, connect).await;
}
