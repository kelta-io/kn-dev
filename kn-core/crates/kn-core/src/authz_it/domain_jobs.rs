//! Kn-dev spec p9/10 R2, R5, R6, R8, R11–R14, R36, R37 against a real Postgres: the check
//! (`crate::domains::check::run`), the scheduled job's sweep (`DomainChecks::sweep`) and the
//! takeover's queue job, over a loopback resolver (`FakeDns`) the platform's
//! `domains.dns.resolvers` names. The clock is the rows': a case moves a row's timestamps back
//! (`ago`) instead of waiting, so every interval and grace is the seeded default. The test map's
//! names are `crate::domains_it`'s, which call these bodies.

use core_tenancy::domains::dns::testing::FakeDns;
use core_tenancy::domains::proof::{self, Outcome};
use core_tenancy::registry::TenantRegistry;

use super::domains::{DOMAINS, add, added, held, hold, platform_set};
use super::*;
use crate::certificates::ACTIVATED_KIND;
use crate::domains::Domains;
use crate::domains::jobs::{DomainChecks, RELEASED_KIND};

/// A harness whose platform resolvers are one [`FakeDns`], and the scheduled run of
/// `core.domain-checks` switched off so only a case's own sweeps run.
pub(crate) struct World {
    pub(crate) h: Harness,
    pub(crate) dns: FakeDns,
}

impl World {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, &[]).await
    }

    pub(crate) async fn with(pool: PgPoolOptions, connect: PgConnectOptions, more: &[(&str, &str)]) -> Self {
        let dns = FakeDns::start().await;
        let resolvers = json!([dns.addr().to_string()]).to_string();
        let mut settings = vec![("domains.dns.resolvers", resolvers.as_str())];
        settings.extend_from_slice(more);
        let h = Harness::with_settings(pool, connect, &settings).await;
        let mut admin = h.tdb.admin().await;
        sqlx::query("UPDATE scheduled_job SET active = false WHERE job_type = 'core.domain-checks'")
            .execute(&mut admin)
            .await
            .unwrap();
        Self { h, dns }
    }

    /// The domains' state as `serve` wires it, its settings read now.
    pub(crate) async fn domains(&self) -> Domains {
        let tenants = TenantRegistry::new(self.h.db.clone());
        tenants.load().await.unwrap();
        let settings = crate::settings::over(&self.h.db, &tenants);
        settings.load().await.unwrap();
        let quotas = core_settings::quota::Quotas::new(self.h.db.clone(), settings.clone());
        Domains::new(
            self.h.db.clone(),
            settings,
            core_settings::quota::QuotaMeter::new(quotas),
            None,
            tenants,
        )
    }

    /// One scheduled run in `t`: `(checked, expired, reconciled)`.
    pub(crate) async fn sweep(&self, t: &T) -> (u64, u64, u64) {
        let jobs = DomainChecks::new(self.domains().await, self.h.emitter.clone());
        jobs.sweep(&self.h.scope(t).await).await.unwrap()
    }

    /// One check of `id` (`None` when the row is gone), as the job runs it.
    pub(crate) async fn check(&self, t: &T, id: Uuid) -> Option<Outcome> {
        let domains = self.domains().await;
        crate::domains::check::run(&domains, &self.h.emitter, &self.h.scope(t).await, id, None)
            .await
            .unwrap()
            .map(|checked| checked.outcome)
    }

    /// `id`'s record name and the value its proof needs.
    async fn proof(&self, id: Uuid) -> (String, String) {
        let mut admin = self.h.tdb.admin().await;
        let (name, token): (String, String) =
            sqlx::query_as("SELECT record_name, token FROM org_node_domain WHERE id = $1")
                .bind(id)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        (name, proof::record_value(&token))
    }

    /// DNS answers exactly the proofs of `ids` at their (shared) record name.
    pub(crate) async fn publish(&self, ids: &[Uuid]) {
        let mut name = String::new();
        let mut values = Vec::new();
        for id in ids {
            let (n, v) = self.proof(*id).await;
            name = n;
            values.push(v);
        }
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        self.dns.set(&name, &values);
    }

    /// DNS answers `NXDOMAIN` for `id`'s record name.
    async fn unpublish(&self, id: Uuid) {
        self.dns.remove(&self.proof(id).await.0);
    }

    /// `(status, lapsedReason)` of `id`; `None` when it is gone.
    pub(crate) async fn row(&self, id: Uuid) -> Option<(String, Option<String>)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as("SELECT status, lapsed_reason FROM org_node_domain WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
    }

    pub(crate) async fn status(&self, id: Uuid) -> Option<String> {
        self.row(id).await.map(|(status, _)| status)
    }

    /// Moves `column` of `id`'s row `interval` into the past (the case's clock).
    pub(crate) async fn ago(&self, id: Uuid, column: &str, interval: &str) {
        let sql = match column {
            "created_at" => "UPDATE org_node_domain SET created_at = now() - $2::interval WHERE id = $1",
            "last_checked_at" => "UPDATE org_node_domain SET last_checked_at = now() - $2::interval WHERE id = $1",
            "proof_missing_since" => {
                "UPDATE org_node_domain SET proof_missing_since = now() - $2::interval WHERE id = $1"
            }
            "status_changed_at" => "UPDATE org_node_domain SET status_changed_at = now() - $2::interval WHERE id = $1",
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

    /// The domain that holds `host`, and its generation.
    pub(crate) async fn holder(&self, host: &str) -> Option<(Uuid, i64)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as("SELECT domain_id, generation FROM custom_host WHERE host = $1")
            .bind(host)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
    }

    /// An added `PENDING` domain of `t`.
    pub(crate) async fn add(&self, t: &T, host: &str) -> Uuid {
        crate::testing::parse_any(&added(&self.h, t, host).await).unwrap()
    }

    /// An `ACTIVE` domain of `t` that holds `host` through a real check.
    pub(crate) async fn active(&self, t: &T, host: &str) -> Uuid {
        let id = self.add(t, host).await;
        self.publish(&[id]).await;
        assert_eq!(self.check(t, id).await, Some(Outcome::Verified));
        assert_eq!(self.status(id).await.as_deref(), Some("ACTIVE"));
        id
    }

    /// The audit events of `event_type` on `id` in `t`, once at least `expected` arrived; then
    /// a short wait so a duplicate would show.
    async fn audits(&self, t: &T, event_type: &str, id: Uuid, expected: usize) -> Vec<Value> {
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

    /// Waits up to 30 s for `id`'s status.
    async fn eventually(&self, id: Uuid, status: &str) -> Option<(String, Option<String>)> {
        for _ in 0..300 {
            let row = self.row(id).await;
            if row.as_ref().is_some_and(|(s, _)| s == status) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{id} never became {status}: {:?}", self.row(id).await);
    }
}

/// A row whose `lastCheckedAt` is `interval` old, as if the last check ran then.
async fn checked_ago(w: &World, id: Uuid, interval: &str) {
    w.ago(id, "last_checked_at", interval).await;
}

// ---- R13 ----------------------------------------------------------------------------------------

/// R13: a `PENDING` row is checked once per `domains.check.pending-interval-minutes`, never more
/// often, and activates once its proof is published.
pub(crate) async fn pending_rows_are_checked_on_schedule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.add(t, "shop.example.com").await;
    assert_eq!(w.sweep(t).await, (1, 0, 0), "a new row is due");
    assert_eq!(w.status(id).await.as_deref(), Some("PENDING"));
    assert_eq!(w.sweep(t).await, (0, 0, 0), "checked within the interval");
    checked_ago(&w, id, "4 minutes").await;
    assert_eq!(w.sweep(t).await, (0, 0, 0), "still within five minutes");
    w.publish(&[id]).await;
    checked_ago(&w, id, "6 minutes").await;
    assert_eq!(w.sweep(t).await, (1, 0, 0));
    assert_eq!(w.status(id).await.as_deref(), Some("ACTIVE"));
    assert_eq!(w.holder("shop.example.com").await.map(|h| h.0), Some(id));
}

/// R13: a `PENDING` row older than `domains.pending-ttl-hours` is deleted (`expired`), audited.
pub(crate) async fn an_old_pending_row_expires(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let old = w.add(t, "old.example.com").await;
    let young = w.add(t, "young.example.com").await;
    w.ago(old, "created_at", "169 hours").await;
    let (_, expired, _) = w.sweep(t).await;
    assert_eq!(expired, 1);
    assert!(w.row(old).await.is_none(), "the old row is gone");
    assert!(w.row(young).await.is_some(), "a young row stays");
    let audits = w.audits(t, "org-node-domain.expired", old, 1).await;
    assert_eq!(audits.len(), 1, "{audits:?}");
    assert_eq!(audits[0]["status"], "PENDING", "{audits:?}");
}

/// R13: one run reads and writes one tenant's rows only: another tenant's due row stays
/// unchecked.
pub(crate) async fn the_job_runs_one_tenant_tx_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let mine = w.add(&w.h.b, "b.example.com").await;
    let theirs = w.add(&w.h.a, "a.example.com").await;
    assert_eq!(w.sweep(&w.h.b).await, (1, 0, 0));
    let mut admin = w.h.tdb.admin().await;
    let checked: Vec<(Uuid, Option<String>)> =
        sqlx::query_as("SELECT id, last_check_result FROM org_node_domain ORDER BY host")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(checked, vec![(theirs, None), (mine, Some("RECORD_MISSING".to_owned()))]);
    let checks: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node_domain_check WHERE tenant_id = $1")
        .bind(w.h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(checks, 0);
}

// ---- R14 ----------------------------------------------------------------------------------------

/// R14: an `ACTIVE` row whose proof is missing starts the clock, keeps its host through the
/// grace, then lapses `proof-missing` and releases it.
pub(crate) async fn missing_proof_lapses_after_the_grace(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    w.unpublish(id).await;
    checked_ago(&w, id, "25 hours").await;
    assert_eq!(w.sweep(t).await, (1, 0, 0));
    assert_eq!(w.status(id).await.as_deref(), Some("ACTIVE"), "within the grace");
    assert!(w.holder("shop.example.com").await.is_some());
    w.ago(id, "proof_missing_since", "71 hours").await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    assert_eq!(w.status(id).await.as_deref(), Some("ACTIVE"), "71 hours < 72");
    w.ago(id, "proof_missing_since", "73 hours").await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    assert_eq!(
        w.row(id).await,
        Some(("LAPSED".to_owned(), Some("proof-missing".to_owned())))
    );
    assert!(w.holder("shop.example.com").await.is_none(), "released");
}

/// R14, C3: a resolver failure never lapses a row, however long its proof has been missing.
pub(crate) async fn dns_errors_never_lapse(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    let (name, _) = w.proof(id).await;
    w.dns.fail(&name);
    w.ago(id, "proof_missing_since", "200 hours").await;
    checked_ago(&w, id, "25 hours").await;
    assert_eq!(w.sweep(t).await, (1, 0, 0));
    assert_eq!(w.status(id).await.as_deref(), Some("ACTIVE"));
    assert!(w.holder("shop.example.com").await.is_some());
    let mut admin = w.h.tdb.admin().await;
    let result: Option<String> = sqlx::query_scalar("SELECT last_check_result FROM org_node_domain WHERE id = $1")
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(result.as_deref(), Some("DNS_ERROR"));
}

/// R14: a lapse releases the host first: another tenant claims it on its next check.
pub(crate) async fn a_lapse_releases_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let mine = w.active(&w.h.b, "shop.example.com").await;
    let theirs = w.add(&w.h.a, "shop.example.com").await;
    w.publish(&[theirs]).await;
    w.ago(mine, "proof_missing_since", "73 hours").await;
    checked_ago(&w, mine, "25 hours").await;
    w.sweep(&w.h.b).await;
    assert_eq!(w.status(mine).await.as_deref(), Some("LAPSED"));
    assert!(w.holder("shop.example.com").await.is_none());
    assert_eq!(w.check(&w.h.a, theirs).await, Some(Outcome::Verified));
    assert_eq!(w.holder("shop.example.com").await.map(|h| h.0), Some(theirs));
}

/// R14: a `LAPSED` row is still checked; its proof back, it claims the host again with a new
/// generation.
pub(crate) async fn a_lapsed_row_returns_through_the_claim(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    let (_, first) = w.holder("shop.example.com").await.unwrap();
    w.unpublish(id).await;
    w.ago(id, "proof_missing_since", "73 hours").await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    assert_eq!(w.status(id).await.as_deref(), Some("LAPSED"));
    w.publish(&[id]).await;
    checked_ago(&w, id, "25 hours").await;
    assert_eq!(w.sweep(t).await, (1, 0, 0));
    assert_eq!(w.row(id).await, Some(("ACTIVE".to_owned(), None)));
    let (holder, generation) = w.holder("shop.example.com").await.unwrap();
    assert_eq!(holder, id);
    assert!(generation > first, "a new generation: {generation} after {first}");
}

/// R14: a `LAPSED` row past `domains.lapsed-retention-days` is deleted (`expired`).
pub(crate) async fn an_old_lapsed_row_expires(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    w.unpublish(id).await;
    w.ago(id, "proof_missing_since", "73 hours").await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    assert_eq!(w.status(id).await.as_deref(), Some("LAPSED"));
    w.ago(id, "status_changed_at", "29 days").await;
    checked_ago(&w, id, "1 minute").await;
    assert_eq!(w.sweep(t).await.1, 0, "within the retention");
    w.ago(id, "status_changed_at", "31 days").await;
    assert_eq!(w.sweep(t).await.1, 1);
    assert!(w.row(id).await.is_none());
}

/// R2: an `ACTIVE` host that becomes reserved lapses `reserved` at its next check, its proof
/// still published.
pub(crate) async fn a_host_that_becomes_reserved_lapses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    platform_set(&w.h, "domains.reserved-suffixes", json!(["shop.example.com"])).await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    assert_eq!(
        w.row(id).await,
        Some(("LAPSED".to_owned(), Some("reserved".to_owned())))
    );
    assert!(w.holder("shop.example.com").await.is_none());
}

// ---- R12 ----------------------------------------------------------------------------------------

/// Tenant B's `ACTIVE` domain and tenant A's pending one for the same host.
async fn contested(w: &World) -> (Uuid, Uuid) {
    let holder = w.active(&w.h.b, "shop.example.com").await;
    let contender = w.add(&w.h.a, "shop.example.com").await;
    (holder, contender)
}

async fn contender_of(w: &World, host: &str) -> Option<Uuid> {
    let mut admin = w.h.tdb.admin().await;
    sqlx::query_scalar("SELECT contender_domain_id FROM custom_host WHERE host = $1")
        .bind(host)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Moves the contender's first sighting `interval` back.
async fn contender_seen(w: &World, host: &str, interval: &str) {
    let mut admin = w.h.tdb.admin().await;
    sqlx::query("UPDATE custom_host SET contender_seen_at = now() - $2::interval WHERE host = $1")
        .bind(host)
        .bind(interval)
        .execute(&mut admin)
        .await
        .unwrap();
}

/// R12, C4: the DNS owner takes a host only after `domains.takeover.confirm-seconds` with the
/// holder's proof absent; until then the holder keeps it.
pub(crate) async fn takeover_needs_a_confirming_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (holder, contender) = contested(&w).await;
    w.publish(&[contender]).await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::TakeoverPending));
    assert_eq!(contender_of(&w, "shop.example.com").await, Some(contender));
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::TakeoverPending));
    contender_seen(&w, "shop.example.com", "299 seconds").await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::TakeoverPending));
    assert_eq!(w.holder("shop.example.com").await.map(|h| h.0), Some(holder));
    contender_seen(&w, "shop.example.com", "301 seconds").await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::Verified));
    assert_eq!(w.holder("shop.example.com").await.map(|h| h.0), Some(contender));
    assert_eq!(w.status(contender).await.as_deref(), Some("ACTIVE"));
}

/// R12: the holder's proof seen again ends the takeover: `IN_USE`, the contender cleared, so a
/// later absence starts the confirmation over.
pub(crate) async fn the_holders_proof_seen_again_clears_the_contender(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (holder, contender) = contested(&w).await;
    w.publish(&[contender]).await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::TakeoverPending));
    contender_seen(&w, "shop.example.com", "301 seconds").await;
    w.publish(&[holder, contender]).await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::InUse));
    assert_eq!(contender_of(&w, "shop.example.com").await, None);
    w.publish(&[contender]).await;
    assert_eq!(
        w.check(&w.h.a, contender).await,
        Some(Outcome::TakeoverPending),
        "the confirmation starts over"
    );
    assert_eq!(w.holder("shop.example.com").await.map(|h| h.0), Some(holder));
}

/// The domains whose activation queued a certificate order in `t` (R15), oldest first, and
/// whether each job waits its delay.
async fn queued_orders(w: &World, t: &T) -> Vec<(String, bool)> {
    let mut admin = w.h.tdb.admin().await;
    sqlx::query_as(
        "SELECT payload->>'domainId', run_at > now() FROM job_queue WHERE kind = $1 AND tenant_id = $2 ORDER BY id",
    )
    .bind(ACTIVATED_KIND)
    .bind(t.uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// R15: the check that turns a row `ACTIVE` queues its certificate order in that transaction, due
/// after the activation delay; a check that activates nothing queues none.
pub(crate) async fn activation_queues_the_certificate_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::with(pool, connect, &[("domains.acme.activation-delay-seconds", "600")]).await;
    let t = &w.h.b;
    let id = w.add(t, "shop.example.com").await;
    assert_eq!(w.check(t, id).await, Some(Outcome::RecordMissing));
    assert_eq!(queued_orders(&w, t).await, []);
    w.publish(&[id]).await;
    assert_eq!(w.check(t, id).await, Some(Outcome::Verified));
    assert_eq!(queued_orders(&w, t).await, [(id.to_string(), true)]);
    assert_eq!(w.check(t, id).await, Some(Outcome::Verified));
    assert_eq!(
        queued_orders(&w, t).await.len(),
        1,
        "an ACTIVE row queues no second one"
    );
}

/// R12: a takeover lapses the loser `taken-over` through `core.custom-host-released`, queued in
/// the loser's own tenant and run in its `TenantTx`.
pub(crate) async fn takeover_lapses_the_loser_in_its_own_tenant_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (holder, contender) = contested(&w).await;
    w.publish(&[contender]).await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::TakeoverPending));
    contender_seen(&w, "shop.example.com", "301 seconds").await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::Verified));
    let mut admin = w.h.tdb.admin().await;
    let lapsed = w.eventually(holder, "LAPSED").await;
    assert_eq!(lapsed, Some(("LAPSED".to_owned(), Some("taken-over".to_owned()))));
    let queued: Vec<Uuid> = sqlx::query_scalar(
        "SELECT tenant_id FROM job_queue WHERE kind = $1 UNION ALL SELECT tenant_id FROM job_queue_dead WHERE kind = $1",
    )
    .bind(RELEASED_KIND)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(
        queued.iter().all(|tenant| *tenant == w.h.b.uuid()),
        "only the loser's tenant queues it: {queued:?}"
    );
    assert_eq!(w.status(contender).await.as_deref(), Some("ACTIVE"));
}

/// R12, R13: a row's status follows `custom_host`: an `ACTIVE` row that holds nothing lapses
/// `taken-over`, a `PENDING` row that holds its host activates, and a holding on another node
/// follows the row's node.
pub(crate) async fn status_is_reconciled_with_custom_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let lost = w.active(t, "lost.example.com").await;
    let mut admin = w.h.tdb.admin().await;
    sqlx::query("DELETE FROM custom_host WHERE host = 'lost.example.com'")
        .execute(&mut admin)
        .await
        .unwrap();
    let won = w.add(t, "won.example.com").await;
    hold(&w.h, t, &won.to_string(), "won.example.com").await;
    let moved = w.active(t, "moved.example.com").await;
    let north = w.h.region_node(t, "North").await;
    sqlx::query("UPDATE custom_host SET org_node_id = $1 WHERE host = 'moved.example.com'")
        .bind(north)
        .execute(&mut admin)
        .await
        .unwrap();
    let (_, _, reconciled) = w.sweep(t).await;
    assert_eq!(reconciled, 3);
    let ordered: Vec<String> = queued_orders(&w, t).await.into_iter().map(|(id, _)| id).collect();
    assert!(
        ordered.contains(&won.to_string()),
        "the reconcile's activation queues the order: {ordered:?}"
    );
    assert_eq!(
        w.row(lost).await,
        Some(("LAPSED".to_owned(), Some("taken-over".to_owned())))
    );
    assert_eq!(w.status(won).await.as_deref(), Some("ACTIVE"));
    let node: Uuid = sqlx::query_scalar("SELECT org_node_id FROM custom_host WHERE domain_id = $1")
        .bind(moved)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(node, t.uuid(), "the holding follows the row's node");
}

/// R12, C18: two tenants proving one host at once leave exactly one holder; the other is
/// `IN_USE`.
pub(crate) async fn concurrent_verifies_leave_one_holder(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let a = w.add(&w.h.a, "shop.example.com").await;
    let b = w.add(&w.h.b, "shop.example.com").await;
    w.publish(&[a, b]).await;
    let (ra, rb) = tokio::join!(w.check(&w.h.a, a), w.check(&w.h.b, b));
    let mut outcomes = vec![ra.unwrap(), rb.unwrap()];
    outcomes.sort_by_key(|o| o.as_str());
    assert_eq!(outcomes, vec![Outcome::InUse, Outcome::Verified]);
    assert_eq!(held(&w.h, "shop.example.com").await, 1);
    let winner = w.holder("shop.example.com").await.unwrap().0;
    let active: Vec<Uuid> = [a, b].into_iter().filter(|id| *id == winner).collect();
    assert_eq!(active.len(), 1);
    let loser = if winner == a { b } else { a };
    assert_eq!(w.status(winner).await.as_deref(), Some("ACTIVE"));
    assert_eq!(w.status(loser).await.as_deref(), Some("PENDING"));
}

// ---- R11 ----------------------------------------------------------------------------------------

/// R11: only the last `domains.check.history-size` checks of a domain are kept.
pub(crate) async fn only_the_history_size_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::with(pool, connect, &[("domains.check.history-size", "3")]).await;
    let t = &w.h.b;
    let id = w.add(t, "shop.example.com").await;
    for _ in 0..5 {
        assert_eq!(w.check(t, id).await, Some(Outcome::RecordMissing));
    }
    assert_eq!(
        w.h.count("SELECT count(*) FROM org_node_domain_check WHERE tenant_id = $1", t)
            .await,
        3
    );
}

/// R11, R13: a scheduled check never takes a person's turn: right after the job checked a row,
/// a person's check still runs.
pub(crate) async fn scheduled_checks_never_throttle_a_person(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.add(t, "shop.example.com").await;
    assert_eq!(w.sweep(t).await.0, 1);
    let path = api_path(t, super::domains::CHECKS);
    let body = super::domains::check_body(Some(&id.to_string()));
    let (status, answer) =
        w.h.call(Method::POST, &path, t, Some(t.admin), Some(body.clone()))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let response = w.h.send(Method::POST, &path, t, Some(t.admin), Some(body)).await;
    assert_eq!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "a person's own checks are throttled"
    );
    checked_ago(&w, id, "6 minutes").await;
    assert_eq!(w.sweep(t).await.0, 1, "and never throttle the job");
}

// ---- R8 -----------------------------------------------------------------------------------------

/// R8: each add consumes `quota.custom-domain-adds-per-day`; a delete refunds nothing.
pub(crate) async fn adds_per_day_count_deletes_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::with(pool, connect, &[("quota.custom-domain-adds-per-day", "2")]).await;
    let t = &w.h.b;
    let first = w.add(t, "one.example.com").await;
    let (status, body) = w.h.delete(t, t.admin, DOMAINS, &first.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    w.add(t, "two.example.com").await;
    let (status, body) = add(&w.h, t, "three.example.com", t.uuid()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "QUOTA_EXCEEDED", "{body}");
    let (status, body) = add(&w.h, &w.h.a, "three.example.com", w.h.a.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "another tenant's day is its own: {body}");
}

// ---- R5, R6 -------------------------------------------------------------------------------------

/// R5: a move writes `custom_host` first, in its own `PlatformTx`, then the row.
pub(crate) async fn a_move_updates_custom_host_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    let north = w.h.region_node(t, "North").await;
    let body = json!({"data": {"type": DOMAINS, "id": id,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": north}}}}});
    let path = format!("{}/{id}", api_path(t, DOMAINS));
    let (status, answer) = w.h.call(Method::PATCH, &path, t, Some(t.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let mut admin = w.h.tdb.admin().await;
    let (holding, row): (Uuid, Uuid) = sqlx::query_as(
        "SELECT h.org_node_id, d.org_node_id FROM custom_host h JOIN org_node_domain d ON d.id = h.domain_id \
         WHERE h.host = 'shop.example.com'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((holding, row), (north, north));
    assert_eq!(w.holder("shop.example.com").await.map(|h| h.0), Some(id));
    let audits = w.audits(t, "org-node-domain.moved", id, 1).await;
    assert_eq!(audits.len(), 1, "{audits:?}");
}

/// R6: a crash after the release and before the delete leaves an `ACTIVE` row that holds
/// nothing: the job lapses it, and the retried delete removes it.
pub(crate) async fn a_crash_between_release_and_delete_is_reconciled(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    let mut admin = w.h.tdb.admin().await;
    sqlx::query("DELETE FROM custom_host WHERE domain_id = $1")
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    let (_, _, reconciled) = w.sweep(t).await;
    assert_eq!(reconciled, 1);
    assert_eq!(w.status(id).await.as_deref(), Some("LAPSED"));
    let (status, body) = w.h.delete(t, t.admin, DOMAINS, &id.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(w.row(id).await.is_none());
}

// ---- R36 ----------------------------------------------------------------------------------------

/// R36: each transition audits exactly once: added, verified, moved, lapsed, expired; removed.
pub(crate) async fn every_transition_audits_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let id = w.active(t, "shop.example.com").await;
    assert_eq!(
        w.check(t, id).await,
        Some(Outcome::Verified),
        "a re-check audits nothing"
    );
    let north = w.h.region_node(t, "North").await;
    let body = json!({"data": {"type": DOMAINS, "id": id,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": north}}}}});
    let path = format!("{}/{id}", api_path(t, DOMAINS));
    let (status, answer) = w.h.call(Method::PATCH, &path, t, Some(t.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    w.unpublish(id).await;
    w.ago(id, "proof_missing_since", "73 hours").await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    checked_ago(&w, id, "25 hours").await;
    w.sweep(t).await;
    w.ago(id, "status_changed_at", "31 days").await;
    assert_eq!(w.sweep(t).await.1, 1);
    for (event, details) in [
        ("org-node-domain.added", json!(null)),
        ("org-node-domain.verified", json!(null)),
        ("org-node-domain.moved", json!(null)),
        ("org-node-domain.lapsed", json!("proof-missing")),
        ("org-node-domain.expired", json!(null)),
    ] {
        let audits = w.audits(t, event, id, 1).await;
        assert_eq!(audits.len(), 1, "{event}: {audits:?}");
        if !details.is_null() {
            assert_eq!(audits[0]["reason"], details, "{event}: {audits:?}");
        }
    }
    let removed = w.add(t, "gone.example.com").await;
    let (status, body) = w.h.delete(t, t.admin, DOMAINS, &removed.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let audits = w.audits(t, "org-node-domain.removed", removed, 1).await;
    assert_eq!(audits.len(), 1, "{audits:?}");
}

/// R36: a takeover's `taken-over` lapse goes to the loser's log only, naming its own row and
/// host; the winner's log has its `verified`.
pub(crate) async fn taken_over_is_audited_to_the_loser_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (holder, contender) = contested(&w).await;
    w.publish(&[contender]).await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::TakeoverPending));
    contender_seen(&w, "shop.example.com", "301 seconds").await;
    assert_eq!(w.check(&w.h.a, contender).await, Some(Outcome::Verified));
    w.eventually(holder, "LAPSED").await;
    let lapsed = w.audits(&w.h.b, "org-node-domain.lapsed", holder, 1).await;
    assert_eq!(lapsed.len(), 1, "{lapsed:?}");
    assert_eq!(lapsed[0]["reason"], "taken-over", "{lapsed:?}");
    assert_eq!(lapsed[0]["host"], "shop.example.com", "{lapsed:?}");
    let text = lapsed[0].to_string();
    assert!(!text.contains(&contender.to_string()), "never the winner's row: {text}");
    assert!(
        !text.contains(&w.h.a.uuid().to_string()),
        "never the winner's tenant: {text}"
    );
    let mut admin = w.h.tdb.admin().await;
    let in_winner: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND event_type = 'org-node-domain.lapsed'",
    )
    .bind(w.h.a.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(in_winner, 0);
    let verified = w.audits(&w.h.a, "org-node-domain.verified", contender, 1).await;
    assert_eq!(verified.len(), 1, "{verified:?}");
}

// ---- R37 ----------------------------------------------------------------------------------------

/// R37: a suspended tenant's jobs check, expire, reconcile and order nothing.
pub(crate) async fn a_suspended_tenant_orders_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let held = super::certificates::holding(&w.h, t, "held.example.com").await;
    let due = w.add(t, "due.example.com").await;
    let old = w.add(t, "old.example.com").await;
    w.ago(old, "created_at", "169 hours").await;
    let mut admin = w.h.tdb.admin().await;
    sqlx::query("UPDATE tenant SET status = 'SUSPENDED' WHERE id = $1")
        .bind(t.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(w.sweep(t).await, (0, 0, 0));
    let checked: Option<String> = sqlx::query_scalar("SELECT last_check_result FROM org_node_domain WHERE id = $1")
        .bind(due)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(checked, None);
    assert!(w.row(old).await.is_some());
    let ca = core_tenancy::domains::acme::fake::FakeCa::new(false);
    let certificates =
        super::certificates::certificates(&w.h, Arc::new(ca.clone()), Some(super::certificates::acme())).await;
    let summary = certificates
        .sweep(&w.h.scope(t).await, super::certificates::far())
        .await
        .unwrap();
    assert_eq!(summary.issued, 0, "{summary:?}");
    assert_eq!(ca.seen().accounts_created, 0, "no ACME call");
    let mirrored: String = sqlx::query_scalar("SELECT certificate_status FROM org_node_domain WHERE id = $1")
        .bind(held)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(mirrored, "NONE");
}
