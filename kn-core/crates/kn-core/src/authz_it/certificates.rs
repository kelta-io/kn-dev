//! Kn-dev spec p9/10 R6, R15–R18: custom-host certificates against a real Postgres, an in-process
//! fake ACME CA (`core_tenancy::domains::acme::fake`, which verifies every JWS and signs each CSR
//! with a real CA key) and the core process's internal routes. The test map's names are
//! `crate::domains_it`'s and `crate::internal_it::custom_hosts`', which call these bodies.

use core_tenancy::domains::acme::fake::{self, FakeCa, Fault, Step};
use core_tenancy::domains::acme::{HttpRequest, HttpResponse, Transport, TransportError};
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};

use super::*;
use crate::certificates::{ACTIVATED_KIND, Acme, Certificates, Parts, Summary};

const DOMAINS: &str = "org-node-domains";

pub(super) fn acme() -> Acme {
    Acme {
        directory: fake::DIRECTORY.to_owned(),
        contact: vec!["mailto:ops@example.com".to_owned()],
        http_timeout: Duration::from_secs(5),
        order_timeout: Duration::from_secs(60),
        renew_before: SignedDuration::from_hours(24 * 30),
        max_per_hour: 50,
        backoff_initial: SignedDuration::from_mins(60),
        backoff_max: SignedDuration::from_hours(24),
        revocation_attempts: 5,
    }
}

/// The certificates job of a test's own, over `transport`. The process's scheduled one has no ACME
/// configured and would mirror `NONE` onto the domains, so it is taken off the clock.
pub(super) async fn certificates(h: &Harness, transport: Arc<dyn Transport>, acme: Option<Acme>) -> Certificates {
    h.off_the_clock(&["domain-certificates"]).await;
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let keys = crate::testing::test_field_keys_on(&h.db);
    crate::testing::warm_platform(&keys).await;
    Certificates::with_config(
        Parts {
            db: h.db.clone(),
            tenants,
            keys,
            emitter: h.emitter.clone(),
            transport,
            edge: None,
            token: kn_config::Secret::new(TOKEN.to_owned()),
        },
        move || acme.clone(),
    )
}

pub(super) fn far() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(3600)
}

/// An `ACTIVE` domain of `t` that holds `host`, as a verified claim leaves it; answers its id.
pub(super) async fn holding(h: &Harness, t: &T, host: &str) -> Uuid {
    let body = json!({"data": {"type": DOMAINS, "attributes": {"host": host},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": t.uuid()}}}}});
    let (status, body) = h
        .call(Method::POST, &api_path(t, DOMAINS), t, Some(t.admin), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = crate::testing::parse_any(&resource_id(&body)).unwrap();
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE org_node_domain SET status = 'ACTIVE' WHERE id = $1")
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO custom_host (host, tenant_id, domain_id, org_node_id, generation, record_name, record_value) \
         VALUES ($1, $2, $3, $2, nextval('custom_host_generation'), '_kn-challenge.' || $1, 'kn-v1=test')",
    )
    .bind(host)
    .bind(t.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    id
}

async fn scalar_i64(h: &Harness, sql: &'static str, host: &str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(sql).bind(host).fetch_one(&mut admin).await.unwrap()
}

async fn cert_row(h: &Harness, host: &str) -> Option<(String, Option<String>, i32)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT status, chain_pem, attempts FROM custom_host_certificate WHERE host = $1")
        .bind(host)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
}

async fn mirrored(h: &Harness, domain: Uuid) -> (String, Option<String>) {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT certificate_status, certificate_error_type FROM org_node_domain WHERE id = $1")
        .bind(domain)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn sweep(h: &Harness, c: &Certificates, t: &T) -> Summary {
    c.sweep(&h.scope(t).await, far()).await.unwrap()
}

async fn audited(h: &Harness, t: &T, event_type: &str, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(t.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if last.len() >= expected {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{event_type}: {} of {expected}: {last:?}", last.len());
}

/// A transport that runs `then` once, before the first request whose URL contains `at`.
struct Interrupt {
    ca: FakeCa,
    at: &'static str,
    then: Mutex<Option<BoxFuture<'static, ()>>>,
}

impl Transport for Interrupt {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            if request.url.contains(self.at) {
                let then = self.then.lock().unwrap().take();
                if let Some(then) = then {
                    then.await;
                }
            }
            self.ca.send(request).await
        })
    }
}

/// R15: the activation's job and the scheduled run at once order one certificate, and neither
/// orders again.
pub(crate) async fn an_activation_and_the_sweep_order_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let domain = holding(&h, &h.b, "once.example.com").await;
    let scope = h.scope(&h.b).await;
    let (job, run) = tokio::join!(c.order_activated(&scope, domain, far()), c.sweep(&scope, far()));
    job.unwrap();
    run.unwrap();
    c.order_activated(&scope, domain, far()).await.unwrap();
    assert_eq!(sweep(&h, &c, &h.b).await.skipped, 1);
    assert_eq!(ca.seen().orders.len(), 1);
    assert_eq!(mirrored(&h, domain).await, ("ISSUED".to_owned(), None));
}

/// R15, R16: a turn that read the row before another turn renewed it orders nothing.
pub(crate) async fn a_turn_overtaken_by_another_orders_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(true);
    let now = Timestamp::now();
    ca.set_ari(now - SignedDuration::from_hours(1), now + SignedDuration::from_hours(1));
    let first = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let domain = holding(&h, &h.b, "raced.example.com").await;
    assert_eq!(sweep(&h, &first, &h.b).await.issued, 1);
    // The second turn reads the row, asks for the renewal window, and is overtaken there.
    let scope = h.scope(&h.b).await;
    let (other, other_scope) = (first.clone(), scope.clone());
    let overtake: BoxFuture<'static, ()> = Box::pin(async move {
        other.order_activated(&other_scope, domain, far()).await.unwrap();
    });
    let transport = Interrupt {
        ca: ca.clone(),
        at: "/renewal-info/",
        then: Mutex::new(Some(overtake)),
    };
    let second = certificates(&h, Arc::new(transport), Some(acme())).await;
    let summary = sweep(&h, &second, &h.b).await;
    assert_eq!((summary.renewed, summary.skipped), (0, 1), "{summary:?}");
    assert_eq!(ca.seen().orders.len(), 2, "the first order and one renewal");
}

/// R15: a queue worker runs the activation's job and the certificate is issued.
pub(crate) async fn a_worker_orders_for_an_activation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let domain = holding(&h, &h.b, "queued.example.com").await;
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let settings = crate::settings::over(&h.db, &tenants);
    settings.load().await.unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    crate::certificates::enqueue_activated(&mut tx, &settings.platform(), domain)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE kind = $1")
        .bind(ACTIVATED_KIND)
        .execute(&mut admin)
        .await
        .unwrap();
    let workers = core_jobs::engine::workers(
        h.db.clone(),
        tenants,
        settings,
        core_jobs::engine::Engines {
            audit_queue: crate::testing::audit_queue_on(&h.db).await,
            monthly_quotas: core_settings::quota::monthly_keys(),
            module_jobs: None,
            types: Vec::new(),
            handlers: vec![(ACTIVATED_KIND, Arc::new(crate::certificates::jobs::Activated(c)))],
            work: Vec::new(),
        },
    );
    while workers.run_once().await.unwrap() {}
    assert_eq!(ca.seen().orders.len(), 1);
    assert_eq!(mirrored(&h, domain).await, ("ISSUED".to_owned(), None));
}

/// R15: the account key and each certificate key are sealed in the vault's platform envelope, in
/// core's own platform tables, never a credential row; the certificate is issued and mirrored.
pub(crate) async fn the_keys_are_platform_credentials(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let domain = holding(&h, &h.b, "shop.example.com").await;
    let summary = sweep(&h, &c, &h.b).await;
    assert_eq!(summary.issued, 1, "{summary:?}");
    let (status, chain, _) = cert_row(&h, "shop.example.com").await.unwrap();
    assert_eq!(status, "ISSUED");
    assert!(chain.unwrap().starts_with("-----BEGIN CERTIFICATE-----"));
    assert_eq!(mirrored(&h, domain).await, ("ISSUED".to_owned(), None));
    let mut admin = h.tdb.admin().await;
    let envelopes: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT envelope FROM custom_host_key UNION ALL SELECT envelope FROM acme_account")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(envelopes.len(), 2, "one certificate key, one account key");
    for envelope in &envelopes {
        assert!(envelope.starts_with(b"KV"), "a vault envelope");
        assert!(!String::from_utf8_lossy(envelope).contains("PRIVATE KEY"));
    }
    let credentials: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM platform_credential) + (SELECT count(*) FROM credential)")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(credentials, 0, "no credential row holds them");
    audited(&h, &h.b, "domain-certificate.issued", 1).await;
}

/// R15: two jobs at once create one account.
pub(crate) async fn one_account_under_concurrent_jobs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    holding(&h, &h.a, "a.example.com").await;
    holding(&h, &h.b, "b.example.com").await;
    let (sa, sb) = (h.scope(&h.a).await, h.scope(&h.b).await);
    let (ra, rb) = tokio::join!(c.sweep(&sa, far()), c.sweep(&sb, far()));
    assert_eq!(ra.unwrap().issued + rb.unwrap().issued, 2);
    assert_eq!(ca.seen().accounts_created, 1, "one newAccount");
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM acme_account WHERE directory_url = $1",
            fake::DIRECTORY
        )
        .await,
        1
    );
}

/// R15: an order whose generation ended while it ran is not stored: its key goes and its chain is
/// queued for revocation.
pub(crate) async fn an_order_of_an_old_generation_is_not_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let db = h.tdb.db();
    let bump: BoxFuture<'static, ()> = Box::pin(async move {
        let mut tx = db.begin_platform("test-bump").await.unwrap();
        sqlx::query("UPDATE custom_host SET generation = nextval('custom_host_generation') WHERE host = $1")
            .bind("old.example.com")
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    });
    let ca = FakeCa::new(false);
    let transport = Interrupt {
        ca: ca.clone(),
        at: "/finalize",
        then: Mutex::new(Some(bump)),
    };
    let c = certificates(&h, Arc::new(transport), Some(acme())).await;
    holding(&h, &h.b, "old.example.com").await;
    let summary = sweep(&h, &c, &h.b).await;
    assert_eq!(summary.issued, 0, "{summary:?}");
    let host = "old.example.com";
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM custom_host_key WHERE host = $1", host).await,
        0
    );
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM custom_host_revocation WHERE host = $1 AND chain_pem IS NOT NULL",
            host
        )
        .await,
        1
    );
    let (_, chain, _) = cert_row(&h, host).await.unwrap();
    assert!(chain.is_none(), "nothing stored");
}

/// R6, R15: a release during an order ends it: the host's keys go with its row, the open
/// authorization and the late chain are queued, and nothing is stored.
pub(crate) async fn a_release_ends_the_open_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let host = "gone.example.com";
    let domain = holding(&h, &h.b, host).await;
    let (db, emitter, tenant) = (h.tdb.db(), h.emitter.clone(), h.b.id);
    let release: BoxFuture<'static, ()> = Box::pin(async move {
        crate::domains::release(&db, &emitter, tenant, domain).await.unwrap();
    });
    let ca = FakeCa::new(false);
    let transport = Interrupt {
        ca: ca.clone(),
        at: "/finalize",
        then: Mutex::new(Some(release)),
    };
    let c = certificates(&h, Arc::new(transport), Some(acme())).await;
    let summary = sweep(&h, &c, &h.b).await;
    assert_eq!(summary.issued, 0, "{summary:?}");
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM custom_host_key WHERE host = $1", host).await,
        0
    );
    assert!(cert_row(&h, host).await.is_none());
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM custom_host_revocation WHERE host = $1 AND authorization_url IS NOT NULL",
            host
        )
        .await,
        1,
        "the open authorization is queued"
    );
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM custom_host_revocation WHERE host = $1 AND chain_pem IS NOT NULL",
            host
        )
        .await,
        1,
        "the late chain is queued"
    );
    // The revocation job deactivates the authorization and revokes the chain.
    let (revoked, _, _) = c.revoke_due(&h.scope(&h.b).await).await.unwrap();
    assert_eq!(revoked, 2);
    assert_eq!(ca.seen().deactivated.len(), 1);
    assert_eq!(ca.seen().revoked.len(), 1);
}

/// R15: a failed order backs off, is mirrored `FAILED` with its problem and audited; past the
/// backoff the next run issues.
pub(crate) async fn a_failed_order_backs_off(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    ca.fault(Step::Challenge, Fault::InvalidChallenge);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let host = "late.example.com";
    let domain = holding(&h, &h.b, host).await;
    assert_eq!(sweep(&h, &c, &h.b).await.failed, 1);
    let (status, _, attempts) = cert_row(&h, host).await.unwrap();
    assert_eq!((status.as_str(), attempts), ("FAILED", 1));
    let (mirror, error_type) = mirrored(&h, domain).await;
    assert_eq!(mirror, "FAILED");
    assert!(error_type.unwrap().starts_with("urn:"), "the problem type is mirrored");
    let next = scalar_i64(
        &h,
        "SELECT (EXTRACT(EPOCH FROM next_attempt_at - now()))::bigint FROM custom_host_certificate WHERE host = $1",
        host,
    )
    .await;
    assert!((3500..=3600).contains(&next), "the initial backoff: {next}");
    assert_eq!(
        sweep(&h, &c, &h.b).await.skipped,
        1,
        "inside the backoff nothing is ordered"
    );
    assert_eq!(ca.seen().orders.len(), 1);
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE custom_host_certificate SET next_attempt_at = now() - interval '1 second'")
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(sweep(&h, &c, &h.b).await.issued, 1);
    assert_eq!(mirrored(&h, domain).await, ("ISSUED".to_owned(), None));
    audited(&h, &h.b, "domain-certificate.failed", 1).await;
}

/// R15: past `domains.acme.max-orders-per-hour` no order starts.
pub(crate) async fn orders_respect_the_hourly_cap(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(
        &h,
        Arc::new(ca.clone()),
        Some(Acme {
            max_per_hour: 1,
            ..acme()
        }),
    )
    .await;
    holding(&h, &h.b, "one.example.com").await;
    holding(&h, &h.b, "two.example.com").await;
    let summary = sweep(&h, &c, &h.b).await;
    assert_eq!((summary.issued, summary.skipped), (1, 1), "{summary:?}");
    assert_eq!(ca.seen().orders.len(), 1);
}

/// R15: without a directory or the terms agreed, nothing is ordered and the rows show `NONE`.
pub(crate) async fn an_unconfigured_acme_issues_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), None).await;
    let domain = holding(&h, &h.b, "quiet.example.com").await;
    sweep(&h, &c, &h.b).await;
    assert!(ca.seen().urls.is_empty(), "no ACME call");
    assert!(cert_row(&h, "quiet.example.com").await.is_none());
    assert_eq!(mirrored(&h, domain).await, ("NONE".to_owned(), None));
    // The settings: no directory by default; a directory without the terms is not configured.
    let settings = crate::settings::over(&h.db, &TenantRegistry::new(h.db.clone()));
    settings.load().await.unwrap();
    assert!(Acme::of(&settings.platform()).is_none());
}

/// Rule 8, R15: a call that never answers ends at `domains.acme.http-timeout-ms` and fails the
/// order as a timeout.
pub(crate) async fn every_acme_call_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    ca.fault(Step::NewOrder, Fault::Hang);
    let c = certificates(
        &h,
        Arc::new(ca.clone()),
        Some(Acme {
            http_timeout: Duration::from_millis(300),
            ..acme()
        }),
    )
    .await;
    let domain = holding(&h, &h.b, "slow.example.com").await;
    let started = std::time::Instant::now();
    assert_eq!(sweep(&h, &c, &h.b).await.failed, 1);
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "bounded: {:?}",
        started.elapsed()
    );
    assert_eq!(mirrored(&h, domain).await.1.as_deref(), Some("urn:kn:acme:timeout"));
}

/// R16: a renewal starts when the CA's renewal window opens (ARI, RFC 9773).
pub(crate) async fn renews_in_the_ari_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(true);
    let now = Timestamp::now();
    ca.set_ari(
        now + SignedDuration::from_hours(240),
        now + SignedDuration::from_hours(260),
    );
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let domain = holding(&h, &h.b, "ari.example.com").await;
    assert_eq!(sweep(&h, &c, &h.b).await.issued, 1);
    assert_eq!(sweep(&h, &c, &h.b).await.skipped, 1, "before the window");
    ca.set_ari(now - SignedDuration::from_hours(1), now + SignedDuration::from_hours(1));
    assert_eq!(sweep(&h, &c, &h.b).await.renewed, 1, "inside the window");
    assert_eq!(ca.seen().orders.len(), 2);
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM custom_host_key WHERE host = $1",
            "ari.example.com"
        )
        .await,
        1,
        "the old key goes with the renewal"
    );
    assert_eq!(mirrored(&h, domain).await.0, "ISSUED");
    audited(&h, &h.b, "domain-certificate.renewed", 1).await;
}

/// R16: without ARI a renewal starts `domains.acme.renew-before-days` before `notAfter`.
pub(crate) async fn renews_before_the_threshold_without_ari(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    holding(&h, &h.b, "plain.example.com").await;
    assert_eq!(sweep(&h, &c, &h.b).await.issued, 1);
    assert_eq!(sweep(&h, &c, &h.b).await.skipped, 1, "90 days left");
    ca.set_validity(Duration::from_secs(10 * 86_400));
    let short = certificates(
        &h,
        Arc::new(ca.clone()),
        Some(Acme {
            renew_before: SignedDuration::from_hours(24 * 100),
            ..acme()
        }),
    )
    .await;
    assert_eq!(sweep(&h, &short, &h.b).await.renewed, 1, "inside the threshold");
}

/// R16: a failed renewal keeps serving the old certificate; the row shows `FAILED`.
pub(crate) async fn a_failed_renewal_keeps_the_old_certificate(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let host = "keep.example.com";
    let domain = holding(&h, &h.b, host).await;
    assert_eq!(sweep(&h, &c, &h.b).await.issued, 1);
    let (_, before, _) = cert_row(&h, host).await.unwrap();
    ca.fault(Step::Finalize, Fault::Problem("serverInternal".into()));
    let due = certificates(
        &h,
        Arc::new(ca.clone()),
        Some(Acme {
            renew_before: SignedDuration::from_hours(24 * 100),
            ..acme()
        }),
    )
    .await;
    assert_eq!(sweep(&h, &due, &h.b).await.failed, 1);
    let (status, after, _) = cert_row(&h, host).await.unwrap();
    assert_eq!((status.as_str(), &after), ("ISSUED", &before), "the chain stays served");
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM custom_host_key WHERE host = $1", host).await,
        1
    );
    let (mirror, error_type) = mirrored(&h, domain).await;
    assert_eq!(mirror, "FAILED");
    assert_eq!(error_type.as_deref(), Some("urn:ietf:params:acme:error:serverInternal"));
}

/// R6: a release deletes the key at once and queues the chain's revocation, which the job revokes
/// with reason `cessationOfOperation`.
pub(crate) async fn removal_deletes_the_key_and_enqueues_revocation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(&h, Arc::new(ca.clone()), Some(acme())).await;
    let host = "bye.example.com";
    let domain = holding(&h, &h.b, host).await;
    assert_eq!(sweep(&h, &c, &h.b).await.issued, 1);
    crate::domains::release(&h.db, &h.emitter, h.b.id, domain)
        .await
        .unwrap();
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM custom_host_key WHERE host = $1", host).await,
        0
    );
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM custom_host_revocation WHERE host = $1 AND chain_pem IS NOT NULL",
            host
        )
        .await,
        1
    );
    let (revoked, _, _) = c.revoke_due(&h.scope(&h.b).await).await.unwrap();
    assert_eq!(revoked, 1);
    let seen = ca.seen();
    assert_eq!(seen.revoked.len(), 1);
    assert_eq!(seen.revoked[0].1, 5, "cessationOfOperation");
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM custom_host_revocation WHERE host = $1", host).await,
        0
    );
}

/// R6: a revocation retries with backoff, and after `domains.acme.revocation-attempts` it is
/// audited `domain-certificate.revocation-failed` and dropped.
pub(crate) async fn revocation_retries_then_audits_failure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ca = FakeCa::new(false);
    let c = certificates(
        &h,
        Arc::new(ca.clone()),
        Some(Acme {
            revocation_attempts: 2,
            ..acme()
        }),
    )
    .await;
    let host = "stuck.example.com";
    let domain = holding(&h, &h.b, host).await;
    assert_eq!(sweep(&h, &c, &h.b).await.issued, 1);
    crate::domains::release(&h.db, &h.emitter, h.b.id, domain)
        .await
        .unwrap();
    for _ in 0..2 {
        ca.fault(Step::Revoke, Fault::Problem("serverInternal".into()));
    }
    let scope = h.scope(&h.b).await;
    assert_eq!(
        c.revoke_due(&scope).await.unwrap(),
        (0, 1, 0),
        "the first failure retries"
    );
    assert_eq!(c.revoke_due(&scope).await.unwrap(), (0, 0, 0), "inside the backoff");
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE custom_host_revocation SET next_attempt_at = now() - interval '1 second'")
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        c.revoke_due(&scope).await.unwrap(),
        (0, 0, 1),
        "the last attempt gives up"
    );
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM custom_host_revocation WHERE host = $1", host).await,
        0
    );
    let details = audited(&h, &h.b, "domain-certificate.revocation-failed", 1).await;
    assert_eq!(details[0]["attempts"], 2, "{details:?}");
}

// --- The internal routes (R17, R18) ---

async fn edge_get(h: &Harness, path: &str, call: Option<String>) -> reqwest::Response {
    let mut request = h.http.get(h.running.url(path)).bearer_auth(TOKEN);
    if let Some(call) = call {
        request = request.header(kn_service::assertion::EDGE_CALL_HEADER, call);
    }
    request.send().await.unwrap()
}

async fn open_order(h: &Harness, host: &str, digest: &str) -> i64 {
    let mut tx =
        h.db.begin_platform(core_tenancy::domains::claim::CERTIFICATE)
            .await
            .unwrap();
    let generation = crate::certificates::store::generation(&mut tx, host)
        .await
        .unwrap()
        .unwrap();
    let pkcs8 = core_tenancy::domains::acme::cert::new_key().unwrap();
    let keys = crate::testing::test_field_keys_on(&h.db);
    crate::testing::warm_platform(&keys).await;
    let key = crate::certificates::store::insert_key(&mut tx, &keys, host, generation, &pkcs8)
        .await
        .unwrap()
        .unwrap();
    crate::certificates::store::begin_order(&mut tx, host, generation, key)
        .await
        .unwrap();
    assert!(
        crate::certificates::store::set_challenge(&mut tx, host, generation, "https://ca.test/authz/1", digest)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    generation
}

const DIGEST: &str = "n4bQgYhMfWWaL-qgxVrQFaO_TxsrC4Is0V1sFbDwCgg";

/// R17: the open challenge of the host's current generation is served behind the token.
pub(crate) async fn the_challenge_is_served_while_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let host = "alpn.example.com";
    holding(&h, &h.b, host).await;
    let path = format!("/internal/custom-hosts/{host}/acme-challenge");
    assert_eq!(
        edge_get(&h, &path, None).await.status(),
        StatusCode::NOT_FOUND,
        "no order"
    );
    let generation = open_order(&h, host, DIGEST).await;
    let response = edge_get(&h, &path, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(body, json!({"host": host, "generation": generation, "digest": DIGEST}));
    let (status, _) = h.internal(Method::GET, &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// R17: an order of an earlier generation is not served.
pub(crate) async fn an_old_generations_challenge_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let host = "moved.example.com";
    holding(&h, &h.b, host).await;
    open_order(&h, host, DIGEST).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE custom_host SET generation = nextval('custom_host_generation') WHERE host = $1")
        .bind(host)
        .execute(&mut admin)
        .await
        .unwrap();
    let path = format!("/internal/custom-hosts/{host}/acme-challenge");
    assert_eq!(edge_get(&h, &path, None).await.status(), StatusCode::NOT_FOUND);
}

async fn issued(h: &Harness, host: &str) -> Uuid {
    let ca = FakeCa::new(false);
    let c = certificates(h, Arc::new(ca), Some(acme())).await;
    let domain = holding(h, &h.b, host).await;
    assert_eq!(sweep(h, &c, &h.b).await.issued, 1);
    domain
}

/// R18: the certificate needs the internal token and kn-edge's `Kn-System-Call` for this path;
/// the token alone, a call for another path, an expired one or an assertion is `403`.
pub(crate) async fn certificate_needs_the_edges_system_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let host = "edge.example.com";
    issued(&h, host).await;
    let path = format!("/internal/custom-hosts/{host}/certificate");
    let now = Timestamp::now().as_second();
    let signer = &h.running.signer;
    let (status, _) = h.internal(Method::GET, &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no token");
    assert_eq!(
        edge_get(&h, &path, None).await.status(),
        StatusCode::FORBIDDEN,
        "the token alone"
    );
    let other = signer.edge_call("/internal/custom-hosts/other.example.com/certificate", now);
    assert_eq!(
        edge_get(&h, &path, Some(other)).await.status(),
        StatusCode::FORBIDDEN,
        "another path"
    );
    let stale = signer.edge_call(&path, now - 600);
    assert_eq!(
        edge_get(&h, &path, Some(stale)).await.status(),
        StatusCode::FORBIDDEN,
        "expired"
    );
    let assertion = h.running.assertion(h.b.uuid(), None, "GET", &path);
    assert_eq!(
        edge_get(&h, &path, Some(assertion)).await.status(),
        StatusCode::FORBIDDEN,
        "an assertion"
    );
    let other_key = kn_service::assertion::testing::TestSigner::new().edge_call(&path, now);
    assert_eq!(
        edge_get(&h, &path, Some(other_key)).await.status(),
        StatusCode::FORBIDDEN,
        "another key"
    );
    let response = edge_get(&h, &path, Some(signer.edge_call(&path, now))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(body["host"], host);
    assert!(
        body["chainPem"]
            .as_str()
            .unwrap()
            .starts_with("-----BEGIN CERTIFICATE-----")
    );
    assert!(
        body["keyPem"]
            .as_str()
            .unwrap()
            .starts_with("-----BEGIN PRIVATE KEY-----")
    );
    assert!(body["notAfter"].as_str().unwrap().ends_with('Z'));
    let unheld = "/internal/custom-hosts/none.example.com/certificate";
    let response = edge_get(&h, unheld, Some(signer.edge_call(unheld, now))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// Every event's fields, as `name=value`.
#[derive(Clone, Default)]
struct AllLines(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for AllLines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Fields(Vec<String>);
        impl Visit for Fields {
            fn record_str(&mut self, field: &Field, value: &str) {
                self.0.push(format!("{}={value}", field.name()));
            }
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                self.0.push(format!("{}={value:?}", field.name()));
            }
        }
        let mut fields = Fields(Vec::new());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0.join(" "));
    }
}

/// R18: the answer is `no-store`, and no log line carries the key or the chain.
pub(crate) async fn certificate_is_no_store_and_never_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = AllLines::default();
    // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    let host = "quiet-key.example.com";
    issued(&h, host).await;
    let path = format!("/internal/custom-hosts/{host}/certificate");
    let call = h.running.signer.edge_call(&path, Timestamp::now().as_second());
    let response = edge_get(&h, &path, Some(call)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    let key = body["keyPem"].as_str().unwrap();
    let key_line = key.lines().nth(1).unwrap();
    let chain_line = body["chainPem"].as_str().unwrap().lines().nth(1).unwrap();
    let logged = lines.0.lock().unwrap().join("\n");
    assert!(!logged.contains(key_line), "the key is never logged");
    assert!(!logged.contains(chain_line), "the body is never logged");
}

/// R18, R36: each read is audited `domain-certificate.key-read` with the host, the generation
/// and the edge call's `jti`.
pub(crate) async fn certificate_read_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let host = "seen.example.com";
    issued(&h, host).await;
    let path = format!("/internal/custom-hosts/{host}/certificate");
    let call = h.running.signer.edge_call(&path, Timestamp::now().as_second());
    let payload = call.split('.').nth(1).unwrap();
    use base64::Engine as _;
    let claims: Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap();
    let response = edge_get(&h, &path, Some(call)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    let details = audited(&h, &h.b, "domain-certificate.key-read", 1).await;
    assert_eq!(
        details[0],
        json!({"host": host, "generation": body["generation"], "jti": claims["jti"]})
    );
}
