//! Custom-host certificates (kn-dev spec p9/10 R6, R15–R18, C5, C6): core issues, renews and
//! revokes each held host's certificate through ACME (RFC 8555) with `tls-alpn-01` (RFC 8737),
//! and serves kn-edge the challenge digest and the certificate.
//!
//! - The protocol is `core_tenancy::domains::acme` (pure: messages, JWS, CSR, the leaf's facts);
//!   here are the keys, the orders and their transactions ([`store`]), the transport
//!   ([`transport`]), the two jobs and the internal routes ([`routes`]).
//! - **Activation.** The transaction that turns a domain `ACTIVE` queues
//!   `core.custom-host-certificate` for it ([`enqueue_activated`]), so its order starts after
//!   `domains.acme.activation-delay-seconds` and not at the next run of the job below, which stays
//!   the fallback: retries, renewals and anything missed.
//! - **The jobs.** `core.domain-certificates` (per tenant, as R13): for each `ACTIVE` domain that
//!   holds its host, while ACME is configured, it orders, renews (ARI, RFC 9773, else
//!   `domains.acme.renew-before-days`) and mirrors the state onto the tenant row.
//!   `core.domain-certificate-revocation` (per tenant): the queued revocations of R6, retried to
//!   `domains.acme.revocation-attempts`, then audited `domain-certificate.revocation-failed`. A
//!   suspended tenant's runs order nothing (R37).
//! - **An order belongs to a generation** (R15): it starts under the host's claim lock with the
//!   generation it read, its key sealed in the same transaction; its certificate is stored only
//!   while `custom_host` still names that generation, else the chain is queued for revocation.
//!   A release or a takeover deletes the host's keys with its `custom_host` row and queues the
//!   open authorization's deactivation (`core_tenancy::domains::claim`).
//! - Every ACME HTTP call is bounded by `domains.acme.http-timeout-ms`, every order by
//!   `domains.acme.order-timeout-seconds` (rule 8). Every platform write runs in the labelled
//!   `PlatformTx` `custom-host certificate`; the route reads in `custom-host registry` (C18).

pub mod routes;
pub mod store;
pub mod transport;

use std::sync::Arc;
use std::time::Duration;

use core_events::ConfigChange;
use core_outbox::Emitter;
use core_protection::FieldKeys;
use core_tenancy::domains::acme::{self, AcmeError, Client, Transport, cert};
use core_tenancy::domains::claim::{self, Holding};
use core_tenancy::registry::TenantRegistry;
use jiff::{SignedDuration, Timestamp};
use kn_audit::details::{
    DomainCertificateFailed, DomainCertificateIssued, DomainCertificateRenewed, DomainCertificateRevocationFailed,
};
use kn_config::Secret;
use kn_db::{Db, NodeBinding, TenantScope, TenantTx};
use kn_jobs::{JobPolicy, JobQueue, NewJob, NodeContext};
use kn_jose::SigningKey;
use kn_service::assertion::AssertionKeys;
use kn_settings::{Settings, View};
use uuid::Uuid;

use store::Mirror;

/// The job type of R15, R16 (seeded in `records/job-types.json`, scheduled every five minutes).
pub const CERTIFICATES_TYPE: &str = "core.domain-certificates";
/// The queue kind an activation enqueues: one domain's first order (R15).
pub const ACTIVATED_KIND: &str = "core.custom-host-certificate";
/// What an activation's job may run past its order's own bound.
const ACTIVATED_MARGIN: Duration = Duration::from_secs(60);
/// The job type of R6's revocations.
pub const REVOCATION_TYPE: &str = "core.domain-certificate-revocation";
/// Revocations one run settles.
const REVOCATIONS_PER_RUN: i64 = 50;

/// The settings of spec §3 → Settings (R6, R15, R16).
pub mod keys {
    /// An `https` URL, or `null`: no issuance.
    pub const DIRECTORY_URL: &str = "domains.acme.directory-url";
    /// The CA's terms, agreed by the operator.
    pub const TERMS_AGREED: &str = "domains.acme.terms-of-service-agreed";
    /// The account's `mailto:` contacts.
    pub const CONTACT: &str = "domains.acme.contact";
    /// Each ACME HTTP call.
    pub const HTTP_TIMEOUT_MS: &str = "domains.acme.http-timeout-ms";
    /// Each order.
    pub const ORDER_TIMEOUT_SECONDS: &str = "domains.acme.order-timeout-seconds";
    /// How long after activation the first order starts: the edge learns the host first (R19).
    pub const ACTIVATION_DELAY_SECONDS: &str = "domains.acme.activation-delay-seconds";
    /// R16 without ARI.
    pub const RENEW_BEFORE_DAYS: &str = "domains.acme.renew-before-days";
    /// The platform-wide cap.
    pub const MAX_ORDERS_PER_HOUR: &str = "domains.acme.max-orders-per-hour";
    /// The first backoff.
    pub const BACKOFF_INITIAL_MINUTES: &str = "domains.acme.backoff-initial-minutes";
    /// The longest backoff.
    pub const BACKOFF_MAX_HOURS: &str = "domains.acme.backoff-max-hours";
    /// R6.
    pub const REVOCATION_ATTEMPTS: &str = "domains.acme.revocation-attempts";
}

/// `domains.acme.http-timeout-ms`, clamped to its schema's range.
pub(crate) fn http_timeout_ms(view: &View) -> u64 {
    view.u64_or(keys::HTTP_TIMEOUT_MS, 10_000).clamp(1000, 60_000)
}

/// The ACME settings now; `None` while ACME is not configured (R15: no directory, or the terms
/// not agreed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acme {
    /// The directory.
    pub directory: String,
    /// The account's contacts.
    pub contact: Vec<String>,
    /// Each HTTP call.
    pub http_timeout: Duration,
    /// Each order.
    pub order_timeout: Duration,
    /// R16's threshold.
    pub renew_before: SignedDuration,
    /// R15's cap.
    pub max_per_hour: i64,
    /// R15's first backoff.
    pub backoff_initial: SignedDuration,
    /// R15's longest backoff.
    pub backoff_max: SignedDuration,
    /// R6's attempts.
    pub revocation_attempts: i32,
}

impl Acme {
    /// The settings of `view`.
    pub fn of(view: &View) -> Option<Self> {
        let directory = view
            .get::<Option<String>>(keys::DIRECTORY_URL)
            .ok()
            .flatten()
            .filter(|url| url.starts_with("https://"))?;
        if !view.get::<bool>(keys::TERMS_AGREED).unwrap_or(false) {
            return None;
        }
        let secs = |key, default: u64, lo: u64, hi: u64| {
            SignedDuration::from_secs(i64::try_from(view.u64_or(key, default).clamp(lo, hi)).unwrap_or(0))
        };
        Some(Self {
            directory,
            contact: view.get(keys::CONTACT).unwrap_or_default(),
            http_timeout: Duration::from_millis(http_timeout_ms(view)),
            order_timeout: order_timeout(view),
            renew_before: secs(keys::RENEW_BEFORE_DAYS, 30, 1, 60) * 86_400,
            max_per_hour: i64::try_from(view.u64_or(keys::MAX_ORDERS_PER_HOUR, 50).min(1000)).unwrap_or(50),
            backoff_initial: secs(keys::BACKOFF_INITIAL_MINUTES, 60, 1, 1440) * 60,
            backoff_max: secs(keys::BACKOFF_MAX_HOURS, 24, 1, 168) * 3600,
            revocation_attempts: i32::try_from(view.u64_or(keys::REVOCATION_ATTEMPTS, 5).clamp(1, 20)).unwrap_or(5),
        })
    }

    /// The wait after the `failures`-th failure in a row (1-based): the initial backoff,
    /// doubling, at most the maximum.
    pub fn backoff(&self, failures: i32) -> SignedDuration {
        let mut wait = self.backoff_initial;
        for _ in 1..failures.max(1) {
            wait = wait.checked_mul(2).unwrap_or(self.backoff_max);
            if wait >= self.backoff_max {
                return self.backoff_max;
            }
        }
        wait.min(self.backoff_max)
    }
}

/// What a host's turn did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The first certificate of a holding.
    Issued,
    /// A renewal.
    Renewed,
    /// The order failed.
    Failed,
    /// Nothing to do now (not due, backing off, in flight, over the cap, or the order ended).
    Skipped,
}

/// One run's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// First certificates.
    pub issued: u64,
    /// Renewals.
    pub renewed: u64,
    /// Failed orders.
    pub failed: u64,
    /// Hosts left as they were.
    pub skipped: u64,
}

/// How an order ended without a certificate.
enum Ended {
    /// The CA, the transport or a timeout: backs off (R15).
    Acme(AcmeError),
    /// The order no longer belongs to the host's generation (a release or a takeover).
    Gone,
    /// The database.
    Db(String),
}

impl From<AcmeError> for Ended {
    fn from(error: AcmeError) -> Self {
        Self::Acme(error)
    }
}

impl From<kn_db::DbError> for Ended {
    fn from(error: kn_db::DbError) -> Self {
        Self::Db(error.to_string())
    }
}

type ConfigFn = dyn Fn() -> Option<Acme> + Send + Sync;

struct Inner {
    db: Db,
    tenants: TenantRegistry,
    keys: Arc<FieldKeys>,
    emitter: Emitter,
    transport: Arc<dyn Transport>,
    config: Box<ConfigFn>,
    edge: Option<AssertionKeys>,
    token: Secret<String>,
}

/// The certificates' state: the jobs' handlers and the internal routes' state.
#[derive(Clone)]
pub struct Certificates {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Certificates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Certificates").finish_non_exhaustive()
    }
}

/// What [`Certificates::new`] is built from.
pub struct Parts {
    /// The pool.
    pub db: Db,
    /// The tenants (R37's routable check).
    pub tenants: TenantRegistry,
    /// The vault's ring.
    pub keys: Arc<FieldKeys>,
    /// The outbox and the audit queue.
    pub emitter: Emitter,
    /// The ACME transport.
    pub transport: Arc<dyn Transport>,
    /// The edge's assertion keys, which sign R18's edge call.
    pub edge: Option<AssertionKeys>,
    /// `KN_INTERNAL_TOKEN`.
    pub token: Secret<String>,
}

impl Certificates {
    /// The serving process's: the ACME settings read live from `settings` at each use.
    pub fn new(parts: Parts, settings: Settings) -> Self {
        Self::with_config(parts, move || Acme::of(&settings.platform()))
    }

    /// With the ACME settings from `config` (tests).
    pub fn with_config(parts: Parts, config: impl Fn() -> Option<Acme> + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::new(Inner {
                db: parts.db,
                tenants: parts.tenants,
                keys: parts.keys,
                emitter: parts.emitter,
                transport: parts.transport,
                config: Box::new(config),
                edge: parts.edge,
                token: parts.token,
            }),
        }
    }

    fn routable(&self, tenant: kn_db::TenantId) -> bool {
        self.inner.tenants.get(tenant).is_some_and(|t| t.is_routable())
    }

    /// R15: the first order of `domain`, which has just turned `ACTIVE`. Nothing when ACME is
    /// not configured, the tenant is suspended or the domain no longer holds its host: the
    /// scheduled run mirrors and retries.
    pub async fn order_activated(
        &self,
        scope: &TenantScope,
        domain: Uuid,
        deadline: tokio::time::Instant,
    ) -> Result<(), String> {
        let Some(acme) = (self.inner.config)() else {
            return Ok(());
        };
        if !self.routable(scope.id()) {
            return Ok(());
        }
        let mut tx = self
            .inner
            .db
            .begin_platform(claim::REGISTRY)
            .await
            .map_err(|e| e.to_string())?;
        let holding = claim::held_by(&mut tx, scope.id(), domain)
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        if let Some(holding) = holding {
            self.host(scope, &holding, &acme, deadline).await?;
        }
        Ok(())
    }

    /// R15, R16: one tenant's run, starting no order whose timeout would pass `deadline`.
    pub async fn sweep(&self, scope: &TenantScope, deadline: tokio::time::Instant) -> Result<Summary, String> {
        let mut summary = Summary::default();
        // R37: a suspended tenant's jobs order nothing.
        if !self.routable(scope.id()) {
            return Ok(summary);
        }
        let db = &self.inner.db;
        let mut tx = db
            .begin_tenant(scope, NodeBinding::root("kn-core:certificates"))
            .await
            .map_err(|e| e.to_string())?;
        let domains = store::active_domains(&mut tx).await.map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        let Some(acme) = (self.inner.config)() else {
            // R15: `NONE` while ACME is not configured.
            for (domain, _) in &domains {
                self.mirror(scope, *domain, &Mirror::none(), None).await?;
            }
            summary.skipped += domains.len() as u64;
            return Ok(summary);
        };
        let mut tx = db.begin_platform(claim::REGISTRY).await.map_err(|e| e.to_string())?;
        let holdings = claim::holdings_of(&mut tx, scope.id())
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        for holding in holdings {
            if !domains
                .iter()
                .any(|(id, host)| *id == holding.domain_id && *host == holding.host)
            {
                continue;
            }
            match self.host(scope, &holding, &acme, deadline).await? {
                Outcome::Issued => summary.issued += 1,
                Outcome::Renewed => summary.renewed += 1,
                Outcome::Failed => summary.failed += 1,
                Outcome::Skipped => summary.skipped += 1,
            }
        }
        Ok(summary)
    }

    /// One host's turn (R15, R16).
    async fn host(
        &self,
        scope: &TenantScope,
        holding: &Holding,
        acme: &Acme,
        deadline: tokio::time::Instant,
    ) -> Result<Outcome, String> {
        let db = &self.inner.db;
        let now = Timestamp::now();
        let mut tx = db.begin_platform(claim::CERTIFICATE).await.map_err(|e| e.to_string())?;
        let row = store::cert(&mut tx, &holding.host).await.map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        let order_open = |row: &store::CertRow| {
            row.order_started_us.is_some_and(|started| {
                let timeout = i64::try_from(acme.order_timeout.as_micros()).unwrap_or(i64::MAX);
                now.as_microsecond() < started.saturating_add(timeout)
            })
        };
        let issued = row
            .as_ref()
            .filter(|r| r.status == "ISSUED" && r.generation == holding.generation && r.chain_pem.is_some());
        if let Some(row) = &row {
            if order_open(row) {
                return Ok(Outcome::Skipped);
            }
            if row.next_attempt_us.is_some_and(|next| now.as_microsecond() < next) {
                self.mirror(scope, holding.domain_id, &Mirror::of(row, issued.is_some()), None)
                    .await?;
                return Ok(Outcome::Skipped);
            }
        }
        let renewal = issued.is_some();
        if let Some(row) = issued
            && !self.renewal_due(row, acme, now).await
        {
            self.mirror(scope, holding.domain_id, &Mirror::of(row, true), None)
                .await?;
            return Ok(Outcome::Skipped);
        }
        if deadline.saturating_duration_since(tokio::time::Instant::now()) < acme.order_timeout {
            return Ok(Outcome::Skipped);
        }
        // Start: under the claim's lock, at the generation the holding names (R15).
        let seen_chain = row.as_ref().and_then(|r| r.chain_pem.clone());
        let pkcs8 = cert::new_key().map_err(|e| e.to_string())?;
        let mut tx = db.begin_platform(claim::CERTIFICATE).await.map_err(|e| e.to_string())?;
        store::lock_host(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?;
        if store::generation(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?
            != Some(holding.generation)
        {
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Ok(Outcome::Skipped);
        }
        // The activation's job and the scheduled run may both reach here: what the other did since
        // the read above (an open order, a stored chain, a backoff) ends this turn.
        if let Some(row) = store::cert(&mut tx, &holding.host).await.map_err(|e| e.to_string())?
            && (order_open(&row)
                || row.chain_pem != seen_chain
                || row.next_attempt_us.is_some_and(|next| now.as_microsecond() < next))
        {
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Ok(Outcome::Skipped);
        }
        if !store::take_order_slot(&mut tx, acme.max_per_hour)
            .await
            .map_err(|e| e.to_string())?
        {
            // R15: over the cap, the order waits for the next hour.
            tx.rollback().await.map_err(|e| e.to_string())?;
            return Ok(Outcome::Skipped);
        }
        let key = store::insert_key(&mut tx, &self.inner.keys, &holding.host, holding.generation, &pkcs8)
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        store::begin_order(&mut tx, &holding.host, holding.generation, key)
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        if !renewal {
            self.mirror(scope, holding.domain_id, &Mirror::pending(), None).await?;
        }
        let order = tokio::time::timeout(acme.order_timeout, self.order(holding, acme, &pkcs8)).await;
        let order = order.unwrap_or(Err(Ended::Acme(AcmeError::Timeout)));
        match order {
            Ok((chain, leaf)) => self.store(scope, holding, key, &chain, &leaf, renewal).await,
            Err(Ended::Gone) => Ok(Outcome::Skipped),
            Err(Ended::Db(e)) => Err(e),
            Err(Ended::Acme(error)) => self.failed(scope, holding, acme, &error).await,
        }
    }

    /// R16: whether an issued certificate is due: the CA's renewal window has opened, else less
    /// than `domains.acme.renew-before-days` remain.
    async fn renewal_due(&self, row: &store::CertRow, acme: &Acme, now: Timestamp) -> bool {
        let Some(leaf) = row.chain_pem.as_deref().and_then(|chain| cert::leaf(chain).ok()) else {
            return true;
        };
        if let Some(id) = &leaf.ari_id
            && let Ok(Some(window)) = self.renewal_window(acme, id).await
        {
            return now >= window.start;
        }
        now >= leaf.not_after - acme.renew_before
    }

    async fn renewal_window(&self, acme: &Acme, id: &str) -> Result<Option<acme::RenewalWindow>, Ended> {
        let account = self.account_key(acme).await?;
        let key = SigningKey::from_pkcs8(&account.pkcs8).map_err(|_| AcmeError::Key("the account key"))?;
        let client = Client::connect(self.inner.transport.as_ref(), &acme.directory, &key, acme.http_timeout).await?;
        Ok(client.renewal_info(id).await?)
    }

    async fn account_key(&self, acme: &Acme) -> Result<store::Account, Ended> {
        let mut tx = self.inner.db.begin_platform(claim::CERTIFICATE).await?;
        let account = store::account_or_create(&mut tx, &self.inner.keys, &acme.directory)
            .await?
            .map_err(|_| AcmeError::Key("the account key"))?;
        tx.commit().await?;
        Ok(account)
    }

    /// The platform's account on `client`'s directory: stored, or created once (R15).
    async fn connect<'a>(
        &'a self,
        acme: &Acme,
        account: &store::Account,
        key: &'a SigningKey,
    ) -> Result<Client<'a>, Ended> {
        let mut client =
            Client::connect(self.inner.transport.as_ref(), &acme.directory, key, acme.http_timeout).await?;
        match &account.url {
            Some(url) => client = client.with_account(url.clone())?,
            None => {
                let url = client.new_account(&acme.contact, true).await?;
                let mut tx = self.inner.db.begin_platform(claim::CERTIFICATE).await?;
                store::set_account_url(&mut tx, account.id, &url).await?;
                tx.commit().await?;
            }
        }
        Ok(client)
    }

    /// One order for exactly the host, `tls-alpn-01` only (R15, R17, C6).
    async fn order(
        &self,
        holding: &Holding,
        acme: &Acme,
        pkcs8: &Secret<Vec<u8>>,
    ) -> Result<(String, cert::Leaf), Ended> {
        let deadline = tokio::time::Instant::now() + acme.order_timeout;
        let account = self.account_key(acme).await?;
        let key = SigningKey::from_pkcs8(&account.pkcs8).map_err(|_| AcmeError::Key("the account key"))?;
        let mut client = self.connect(acme, &account, &key).await?;
        let (order_url, order) = client.new_order(&holding.host).await?;
        let authorization_url = order
            .authorizations
            .first()
            .cloned()
            .ok_or(AcmeError::Protocol("the order has no authorization"))?;
        let authz = client.authorization(&authorization_url).await?;
        if authz.status != "valid" {
            let challenge = authz
                .tls_alpn()
                .cloned()
                .ok_or(AcmeError::Protocol("the CA offers no tls-alpn-01 challenge"))?;
            let token = challenge
                .token
                .as_deref()
                .ok_or(AcmeError::Protocol("the challenge has no token"))?;
            let digest = acme::tls_alpn_digest(&acme::key_authorization(token, &key));
            // R17: stored, then read back as the route reads it, before the CA is told.
            let mut tx = self.inner.db.begin_platform(claim::CERTIFICATE).await?;
            store::lock_host(&mut tx, &holding.host).await?;
            let stored =
                store::set_challenge(&mut tx, &holding.host, holding.generation, &authorization_url, &digest).await?;
            tx.commit().await?;
            if !stored {
                return Err(Ended::Gone);
            }
            let mut tx = self.inner.db.begin_platform(claim::REGISTRY).await?;
            let served = store::open_challenge(&mut tx, &holding.host).await?;
            tx.commit().await?;
            if served != Some((holding.generation, digest)) {
                return Err(Ended::Gone);
            }
            client.respond(&challenge.url).await?;
            let authz = client.settle_authorization(&authorization_url, deadline).await?;
            if authz.status != "valid" {
                return Err(Ended::Acme(AcmeError::Problem {
                    status: 403,
                    problem: authz.problem().unwrap_or_default(),
                }));
            }
        }
        let order = client.settle_order(&order_url, true, deadline).await?;
        if order.status == "invalid" {
            return Err(Ended::Acme(AcmeError::Problem {
                status: 403,
                problem: order.error.unwrap_or_default(),
            }));
        }
        let csr = cert::csr(&holding.host, pkcs8)?;
        let mut order = client.finalize(&order.finalize, &csr).await?;
        if order.status != "valid" {
            order = client.settle_order(&order_url, false, deadline).await?;
        }
        let certificate = order
            .certificate
            .filter(|_| order.status == "valid")
            .ok_or_else(|| AcmeError::Problem {
                status: 403,
                problem: order.error.clone().unwrap_or_default(),
            })?;
        let chain = client.certificate(&certificate).await?;
        let leaf = cert::leaf(&chain)?;
        if leaf.names != [holding.host.clone()] {
            return Err(Ended::Acme(AcmeError::Protocol(
                "the certificate is not for exactly the host",
            )));
        }
        Ok((chain, leaf))
    }

    /// Stores an issued chain if its generation still holds the host (R15), else queues it for
    /// revocation; mirrors and audits.
    async fn store(
        &self,
        scope: &TenantScope,
        holding: &Holding,
        key: Uuid,
        chain: &str,
        leaf: &cert::Leaf,
        renewal: bool,
    ) -> Result<Outcome, String> {
        let db = &self.inner.db;
        let mut tx = db.begin_platform(claim::CERTIFICATE).await.map_err(|e| e.to_string())?;
        store::lock_host(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?;
        let current = store::generation(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?;
        let open = store::cert(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?
            .is_some_and(|row| row.order_generation == Some(holding.generation));
        if current != Some(holding.generation) || !open {
            // The order outlived its generation: its key goes and its chain is revoked (R15).
            store::delete_key(&mut tx, key).await.map_err(|e| e.to_string())?;
            store::enqueue_revocation(&mut tx, &holding.host, holding.tenant_id, holding.generation, chain)
                .await
                .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())?;
            return Ok(Outcome::Skipped);
        }
        let not_after = leaf.not_after.as_microsecond();
        if let Some(previous) = store::store_issued(&mut tx, &holding.host, holding.generation, chain, not_after, key)
            .await
            .map_err(|e| e.to_string())?
        {
            store::delete_key(&mut tx, previous).await.map_err(|e| e.to_string())?;
        }
        let change = if renewal {
            ConfigChange::Updated
        } else {
            ConfigChange::Created
        };
        let pending = crate::domains::changed(&self.inner.emitter, &mut tx, holding.domain_id, change).await?;
        self.inner
            .emitter
            .outbox()
            .commit_platform(tx, vec![pending])
            .await
            .map_err(|e| e.to_string())?;
        let mirror = Mirror {
            status: "ISSUED",
            not_after_us: Some(not_after),
            error_type: None,
            error_detail: None,
        };
        let when = leaf.not_after.to_string();
        let audit = if renewal {
            Audit::Renewed(DomainCertificateRenewed {
                host: holding.host.clone(),
                generation: holding.generation,
                not_after: when,
            })
        } else {
            Audit::Issued(DomainCertificateIssued {
                host: holding.host.clone(),
                generation: holding.generation,
                not_after: when,
            })
        };
        self.mirror(scope, holding.domain_id, &mirror, Some((&holding.host, audit)))
            .await?;
        Ok(if renewal { Outcome::Renewed } else { Outcome::Issued })
    }

    /// A failed order: its key goes, the row backs off (R15) and keeps a served chain (R16).
    async fn failed(
        &self,
        scope: &TenantScope,
        holding: &Holding,
        acme: &Acme,
        error: &AcmeError,
    ) -> Result<Outcome, String> {
        let db = &self.inner.db;
        let mut tx = db.begin_platform(claim::CERTIFICATE).await.map_err(|e| e.to_string())?;
        store::lock_host(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?;
        let attempts = store::cert(&mut tx, &holding.host)
            .await
            .map_err(|e| e.to_string())?
            .map_or(0, |row| row.attempts);
        let next = Timestamp::now() + acme.backoff(attempts + 1);
        let (kind, detail) = (error.error_type(), error.detail());
        let key = store::fail_order(
            &mut tx,
            &holding.host,
            holding.generation,
            &kind,
            &detail,
            next.as_microsecond(),
        )
        .await
        .map_err(|e| e.to_string())?;
        if let Some(key) = key {
            store::delete_key(&mut tx, key).await.map_err(|e| e.to_string())?;
        }
        let row = store::cert(&mut tx, &holding.host).await.map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        tracing::info!(host = %holding.host, error_type = %kind, "domains: a certificate order failed");
        let mirror = Mirror {
            status: "FAILED",
            not_after_us: row.and_then(|r| r.not_after_us),
            error_type: Some(kind.clone()),
            error_detail: Some(detail),
        };
        let audit = Audit::Failed(DomainCertificateFailed {
            host: holding.host.clone(),
            generation: holding.generation,
            error_type: kind,
        });
        self.mirror(scope, holding.domain_id, &mirror, Some((&holding.host, audit)))
            .await?;
        Ok(Outcome::Failed)
    }

    /// Mirrors onto the tenant row in its `TenantTx` (R15), with the audit when one is due.
    async fn mirror(
        &self,
        scope: &TenantScope,
        domain: Uuid,
        mirror: &Mirror,
        audit: Option<(&str, Audit)>,
    ) -> Result<(), String> {
        let mut tx = self
            .inner
            .db
            .begin_tenant(scope, NodeBinding::root("kn-core:certificates"))
            .await
            .map_err(|e| e.to_string())?;
        store::mirror(&mut tx, domain, mirror)
            .await
            .map_err(|e| e.to_string())?;
        let mut pending = Vec::new();
        if let Some((host, audit)) = audit {
            let emitter = &self.inner.emitter;
            let receipt = match &audit {
                Audit::Issued(d) => {
                    crate::domains::check::audit_event(emitter, &mut tx, "domain-certificate.issued", domain, host, d)
                        .await
                }
                Audit::Renewed(d) => {
                    crate::domains::check::audit_event(emitter, &mut tx, "domain-certificate.renewed", domain, host, d)
                        .await
                }
                Audit::Failed(d) => {
                    crate::domains::check::audit_event(emitter, &mut tx, "domain-certificate.failed", domain, host, d)
                        .await
                }
                Audit::RevocationFailed(d) => {
                    crate::domains::check::audit_event(
                        emitter,
                        &mut tx,
                        "domain-certificate.revocation-failed",
                        domain,
                        host,
                        d,
                    )
                    .await
                }
            };
            pending.push(receipt.map_err(|e| e.to_string())?);
        }
        self.inner
            .emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// R6: one tenant's due revocations. A chain is revoked with `cessationOfOperation`; an open
    /// authorization is deactivated, best effort. A failure retries with R15's backoff up to
    /// `domains.acme.revocation-attempts`, then is audited and dropped.
    pub async fn revoke_due(&self, scope: &TenantScope) -> Result<(u64, u64, u64), String> {
        let (mut revoked, mut retried, mut abandoned) = (0, 0, 0);
        let Some(acme) = (self.inner.config)() else {
            return Ok((0, 0, 0));
        };
        let db = &self.inner.db;
        for _ in 0..REVOCATIONS_PER_RUN {
            let mut tx = db.begin_platform(claim::CERTIFICATE).await.map_err(|e| e.to_string())?;
            let Some(due) = store::due_revocations(&mut tx, scope.id().as_uuid(), 1)
                .await
                .map_err(|e| e.to_string())?
                .pop()
            else {
                tx.rollback().await.map_err(|e| e.to_string())?;
                break;
            };
            let outcome = tokio::time::timeout(acme.order_timeout, self.revoke(&acme, &due)).await;
            match outcome {
                Ok(Ok(())) => {
                    store::revocation_done(&mut tx, due.id)
                        .await
                        .map_err(|e| e.to_string())?;
                    tx.commit().await.map_err(|e| e.to_string())?;
                    revoked += 1;
                }
                failed => {
                    let kind = match failed {
                        Ok(Err(Ended::Acme(e))) => e.error_type(),
                        Ok(Err(Ended::Db(e))) => return Err(e),
                        _ => "urn:kn:acme:timeout".to_owned(),
                    };
                    let attempts = due.attempts + 1;
                    tracing::info!(host = %due.host, error_type = %kind, attempts, "domains: a revocation failed");
                    if attempts >= acme.revocation_attempts {
                        store::revocation_done(&mut tx, due.id)
                            .await
                            .map_err(|e| e.to_string())?;
                        tx.commit().await.map_err(|e| e.to_string())?;
                        let audit = Audit::RevocationFailed(DomainCertificateRevocationFailed {
                            host: due.host.clone(),
                            generation: due.generation,
                            attempts: i64::from(attempts),
                        });
                        self.audit_only(scope, due.id, &due.host, audit).await?;
                        abandoned += 1;
                    } else {
                        let next = Timestamp::now() + acme.backoff(attempts);
                        store::revocation_retry(&mut tx, due.id, next.as_microsecond())
                            .await
                            .map_err(|e| e.to_string())?;
                        tx.commit().await.map_err(|e| e.to_string())?;
                        retried += 1;
                    }
                }
            }
        }
        Ok((revoked, retried, abandoned))
    }

    async fn revoke(&self, acme: &Acme, due: &store::Revocation) -> Result<(), Ended> {
        let account = self.account_key(acme).await?;
        let key = SigningKey::from_pkcs8(&account.pkcs8).map_err(|_| AcmeError::Key("the account key"))?;
        let mut client = self.connect(acme, &account, &key).await?;
        if let Some(url) = &due.authorization_url {
            // Best effort (R15): an expired or settled authorization is not a failure.
            let _ = client.deactivate(url).await;
        }
        if let Some(chain) = &due.chain_pem {
            let leaf = cert::leaf(chain)?;
            client.revoke(&leaf.der, acme::CESSATION_OF_OPERATION).await?;
        }
        Ok(())
    }

    async fn audit_only(&self, scope: &TenantScope, id: Uuid, host: &str, audit: Audit) -> Result<(), String> {
        let mut tx = self
            .inner
            .db
            .begin_tenant(scope, NodeBinding::root("kn-core:certificates"))
            .await
            .map_err(|e| e.to_string())?;
        let Audit::RevocationFailed(details) = audit else {
            return Ok(());
        };
        let receipt = crate::domains::check::audit_event(
            &self.inner.emitter,
            &mut tx,
            "domain-certificate.revocation-failed",
            id,
            host,
            &details,
        )
        .await
        .map_err(|e| e.to_string())?;
        self.inner
            .emitter
            .outbox()
            .commit(tx, vec![receipt])
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// The audit a mirror writes (R36).
enum Audit {
    Issued(DomainCertificateIssued),
    Renewed(DomainCertificateRenewed),
    Failed(DomainCertificateFailed),
    RevocationFailed(DomainCertificateRevocationFailed),
}

impl Mirror {
    /// ACME not configured.
    fn none() -> Self {
        Self {
            status: "NONE",
            not_after_us: None,
            error_type: None,
            error_detail: None,
        }
    }

    /// An order in flight, nothing issued.
    fn pending() -> Self {
        Self {
            status: "PENDING",
            not_after_us: None,
            error_type: None,
            error_detail: None,
        }
    }

    /// A row's state: `FAILED` while its last order failed, else `ISSUED` or `PENDING`.
    fn of(row: &store::CertRow, issued: bool) -> Self {
        let failed = row.last_error_us.is_some();
        Self {
            status: if failed {
                "FAILED"
            } else if issued {
                "ISSUED"
            } else {
                "PENDING"
            },
            not_after_us: row.not_after_us,
            error_type: row.error_type.clone().filter(|_| failed),
            error_detail: row.error_detail.clone().filter(|_| failed),
        }
    }
}

/// Queues `domain`'s first order in `tx`, the transaction that turns it `ACTIVE` (R15, rule 8):
/// the job exists exactly when the activation commits.
pub(crate) async fn enqueue_activated(tx: &mut TenantTx<'_>, view: &View, domain: Uuid) -> kn_jobs::Result<()> {
    // Kn-dev spec p9/06 R1: platform upkeep, a system context at the root.
    let system = NodeContext::system(tx.tenant(), "core.domains.activated");
    let delay = view.u64_or(keys::ACTIVATION_DELAY_SECONDS, 10).min(600);
    let mut job = NewJob::new(ACTIVATED_KIND, serde_json::json!({ "domainId": domain }));
    job.policy = JobPolicy {
        timeout: order_timeout(view) + ACTIVATED_MARGIN,
        ..JobPolicy::default()
    };
    JobQueue::core()
        .enqueue(tx, &system, job.after(Duration::from_secs(delay)))
        .await?;
    Ok(())
}

/// `domains.acme.order-timeout-seconds`, clamped to its schema's range.
fn order_timeout(view: &View) -> Duration {
    Duration::from_secs(view.u64_or(keys::ORDER_TIMEOUT_SECONDS, 300).clamp(30, 3600))
}

/// The job type handlers.
pub mod jobs {
    use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
    use futures::future::BoxFuture;
    use kn_db::TenantTx;
    use kn_jobs::{GiveUp, Handler, Job, Outcome};
    use serde_json::json;
    use uuid::Uuid;

    use super::Certificates;

    /// `core.custom-host-certificate`: an activation's order.
    pub struct Activated(pub Certificates);

    impl Handler for Activated {
        fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
            Box::pin(async move {
                let domain = job
                    .payload
                    .get("domainId")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok());
                let Some(domain) = domain else {
                    return Outcome::Done;
                };
                let deadline = tokio::time::Instant::now() + job.policy.timeout;
                match self.0.order_activated(&job.tenant, domain, deadline).await {
                    Ok(()) => Outcome::Done,
                    Err(error) => {
                        tracing::warn!(job = %job.id, error = %error, "custom-host certificate: an attempt failed");
                        Outcome::Retry("INTERNAL_ERROR".to_owned())
                    }
                }
            })
        }

        fn give_up<'a, 'db: 'a>(
            &'a self,
            job: &'a Job,
            _tx: &'a mut TenantTx<'db>,
            why: GiveUp,
        ) -> BoxFuture<'a, kn_jobs::Result<()>> {
            // The scheduled run orders what this job did not.
            Box::pin(async move {
                tracing::warn!(job = %job.id, why = ?why, "custom-host certificate: the queue gave up");
                Ok(())
            })
        }
    }

    /// `core.domain-certificates`.
    pub struct Issue(pub Certificates);

    impl TypeHandler for Issue {
        fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
            Box::pin(async move {
                let summary = self
                    .0
                    .sweep(run.tenant, run.deadline)
                    .await
                    .map_err(TypeFailure::Transient)?;
                Ok(TypeOutput {
                    output: json!({
                        "issued": summary.issued,
                        "renewed": summary.renewed,
                        "failed": summary.failed,
                        "skipped": summary.skipped,
                    }),
                    dry_run: None,
                })
            })
        }
    }

    /// `core.domain-certificate-revocation`.
    pub struct Revoke(pub Certificates);

    impl TypeHandler for Revoke {
        fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
            Box::pin(async move {
                let (revoked, retried, abandoned) =
                    self.0.revoke_due(run.tenant).await.map_err(TypeFailure::Transient)?;
                Ok(TypeOutput {
                    output: json!({ "revoked": revoked, "retried": retried, "abandoned": abandoned }),
                    dry_run: None,
                })
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acme() -> Acme {
        Acme {
            directory: "https://ca.test/directory".to_owned(),
            contact: Vec::new(),
            http_timeout: Duration::from_secs(10),
            order_timeout: Duration::from_secs(300),
            renew_before: SignedDuration::from_hours(24 * 30),
            max_per_hour: 50,
            backoff_initial: SignedDuration::from_mins(60),
            backoff_max: SignedDuration::from_hours(24),
            revocation_attempts: 5,
        }
    }

    #[test]
    fn backoff_doubles_to_the_maximum() {
        let acme = acme();
        assert_eq!(acme.backoff(1), SignedDuration::from_mins(60));
        assert_eq!(acme.backoff(2), SignedDuration::from_mins(120));
        assert_eq!(acme.backoff(5), SignedDuration::from_hours(16));
        assert_eq!(acme.backoff(6), SignedDuration::from_hours(24));
        assert_eq!(acme.backoff(60), SignedDuration::from_hours(24));
    }
}
