//! Custom domains to a node (kn-dev spec p9/10): the `org-node-domains` collection's hooks and
//! computed attributes, the check route (`POST /{slug}/api/org-node-domain-checks`, R11), the
//! internal registry routes kn-edge and kn-identity read (R18), and the jobs `core.domain-checks`
//! (R13, R14) and `core.custom-host-released` (R12).
//!
//! The parts that hold no tenant data live in `core_tenancy::domains`: the host rules (R1, R2),
//! the DNS client and the check's state machine (R9, R10, R14), and the platform table
//! `custom_host` with its labelled `PlatformTx`s (R12). Here are the tenant rows: written by the
//! record pipeline for `host` and `orgNode`, and by [`store`] for every server-written column
//! (the log collections' pattern), always in the tenant's own `TenantTx` (rule 4).
//!
//! **Order across the two kinds of transaction.** A change of `custom_host` commits first, in its
//! labelled `PlatformTx` with its `ConfigChanged` (interfaces §2), and the tenant row follows. A
//! crash between the two leaves a row whose `status` differs from `custom_host`; the scheduled
//! job reconciles it (R12, R13).

pub mod api;
pub mod check;
pub mod extension;
pub mod hooks;
pub mod internal;
pub mod jobs;
pub(crate) mod store;

use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use core_outbox::Emitter;
use core_settings::quota::QuotaMeter;
use core_tenancy::domains::claim::{self, Holding, Released};
use core_tenancy::domains::host::{Reserved, host_of_url};
use core_tenancy::domains::proof::{Clocks, Lookup};
use core_tenancy::registry::TenantRegistry;
use jiff::SignedDuration;
use kn_db::{Db, DbError, PlatformTx, TenantId, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use kn_settings::{Settings, View};
use uuid::Uuid;

/// The domains' collection (C1).
pub const DOMAINS: &str = "org-node-domains";
/// The checks' collection (R11).
pub const CHECKS: &str = "org-node-domain-checks";
/// The platform resource of the registry's `ConfigChanged` (interfaces §2).
pub const RESOURCE: &str = "custom-hosts";
/// The permission every write needs (R4).
pub const MANAGE_DOMAINS: &str = "MANAGE_DOMAINS";
/// The audit target type (R36).
pub const TARGET: &str = "org-node-domain";

/// `quota.max-custom-domains` (R8): a `count` quota the write stage enforces.
pub const MAX_DOMAINS: &str = "quota.max-custom-domains";
/// `quota.custom-domain-adds-per-day` (R8): a `period` quota consumed by each add.
pub const ADDS_PER_DAY: &str = "quota.custom-domain-adds-per-day";

/// The platform settings of spec §3 → Settings.
pub mod keys {
    /// R9.
    pub const LABEL: &str = "domains.challenge.label";
    /// R10.
    pub const RESOLVERS: &str = "domains.dns.resolvers";
    /// R10.
    pub const TIMEOUT_MS: &str = "domains.dns.timeout-ms";
    /// R10.
    pub const ATTEMPTS: &str = "domains.dns.attempts";
    /// R11, R13.
    pub const MIN_INTERVAL: &str = "domains.check.min-interval-seconds";
    /// R10.
    pub const DEADLINE_MS: &str = "domains.check.deadline-ms";
    /// R11.
    pub const HISTORY: &str = "domains.check.history-size";
    /// R12.
    pub const CONFIRM: &str = "domains.takeover.confirm-seconds";
    /// R13.
    pub const PENDING_INTERVAL: &str = "domains.check.pending-interval-minutes";
    /// R13.
    pub const PENDING_TTL: &str = "domains.pending-ttl-hours";
    /// R14.
    pub const RECHECK: &str = "domains.recheck-interval-hours";
    /// R14.
    pub const LAPSE_AFTER: &str = "domains.lapse-after-hours";
    /// R14.
    pub const LAPSED_RETENTION: &str = "domains.lapsed-retention-days";
    /// R2.
    pub const RESERVED_SUFFIXES: &str = "domains.reserved-suffixes";
    /// R2, R3.
    pub const ROUTING_TARGET: &str = "domains.routing-target";
    /// R2: the platform's own hosts.
    pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
    /// R2: the platform's own hosts.
    pub const UI_BASE_URL: &str = "platform.ui-base-url";
}

/// What the domains' hooks, routes and jobs share.
#[derive(Clone)]
pub struct Domains {
    db: Option<Db>,
    settings: Settings,
    meter: Option<QuotaMeter>,
    issuer_base: Option<String>,
    tenants: Option<TenantRegistry>,
}

impl std::fmt::Debug for Domains {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Domains").finish_non_exhaustive()
    }
}

impl Domains {
    /// The serving process's: `db` for the labelled `PlatformTx`s, `meter` for R8's daily adds,
    /// `issuer_base` for R2's reserved hosts.
    pub fn new(
        db: Db,
        settings: Settings,
        meter: QuotaMeter,
        issuer_base: Option<String>,
        tenants: TenantRegistry,
    ) -> Self {
        Self {
            db: Some(db),
            settings,
            meter: Some(meter),
            issuer_base,
            tenants: Some(tenants),
        }
    }

    /// The hooks' state where nothing reaches `custom_host` (`kn migrate`, unit tests): the host
    /// rules still apply; a change that would touch a held host is refused as internal.
    pub fn detached(settings: Settings) -> Self {
        Self {
            db: None,
            settings,
            meter: None,
            issuer_base: None,
            tenants: None,
        }
    }

    pub(crate) fn db(&self) -> Option<&Db> {
        self.db.as_ref()
    }

    /// The scope of `tenant` (R12: the loser's own `TenantTx`), whatever its status.
    pub(crate) fn scope_of(&self, tenant: Uuid) -> Option<kn_db::TenantScope> {
        let id = TenantId::from_uuid(tenant).ok()?;
        self.tenants.as_ref()?.get(id).map(|t| t.scope())
    }

    /// Whether `tenant` answers requests (R37: a suspended tenant's jobs order nothing).
    pub(crate) fn routable(&self, tenant: TenantId) -> bool {
        self.tenants
            .as_ref()
            .and_then(|tenants| tenants.get(tenant))
            .is_some_and(|t| t.is_routable())
    }

    pub(crate) fn meter(&self) -> Option<&QuotaMeter> {
        self.meter.as_ref()
    }

    /// R2's reserved hosts now: the platform's own hosts and the routing target with every host
    /// under them, `domains.reserved-suffixes`; [`Reserved::refuses`] adds the special-use names
    /// and the Public Suffix List.
    pub(crate) fn reserved(&self) -> Reserved {
        let view = self.settings.platform();
        let mut entries: Vec<String> = view.get::<Vec<String>>(keys::RESERVED_SUFFIXES).unwrap_or_default();
        for key in [keys::PUBLIC_BASE_URL, keys::UI_BASE_URL] {
            if let Some(host) = view.get::<String>(key).ok().as_deref().and_then(host_of_url) {
                entries.push(host);
            }
        }
        if let Some(target) = routing_target(&view) {
            entries.push(target);
        }
        if let Some(host) = self.issuer_base.as_deref().and_then(host_of_url) {
            entries.push(host);
        }
        Reserved::new(entries)
    }

    /// R10's lookup now; `Err` when `domains.dns.resolvers` names nothing usable.
    pub(crate) fn lookup(&self) -> Result<Lookup, &'static str> {
        let view = self.settings.platform();
        let entries: Vec<String> = view.get(keys::RESOLVERS).unwrap_or_default();
        let resolvers = Lookup::resolvers(&entries)?;
        Ok(Lookup {
            resolvers,
            timeout: std::time::Duration::from_millis(view.u64_or(keys::TIMEOUT_MS, 2000).clamp(100, 10_000)),
            attempts: u32::try_from(view.u64_or(keys::ATTEMPTS, 2).clamp(1, 3)).unwrap_or(2),
            deadline: std::time::Duration::from_millis(view.u64_or(keys::DEADLINE_MS, 10_000).clamp(1000, 25_000)),
        })
    }

    /// R11–R14's clocks now.
    pub(crate) fn clocks(&self) -> Clocks {
        let view = self.settings.platform();
        let secs = |key, default: u64| SignedDuration::from_secs(i64::try_from(view.u64_or(key, default)).unwrap_or(0));
        Clocks {
            min_interval: secs(keys::MIN_INTERVAL, 10),
            pending_interval: secs(keys::PENDING_INTERVAL, 5) * 60,
            recheck_interval: secs(keys::RECHECK, 24) * 3600,
            pending_ttl: secs(keys::PENDING_TTL, 168) * 3600,
            lapse_after: secs(keys::LAPSE_AFTER, 72) * 3600,
            lapsed_retention: secs(keys::LAPSED_RETENTION, 30) * 86_400,
        }
    }

    /// R12's confirmation delay.
    pub(crate) fn confirm(&self) -> SignedDuration {
        let view = self.settings.platform();
        SignedDuration::from_secs(i64::try_from(view.u64_or(keys::CONFIRM, 300)).unwrap_or(300))
    }

    /// R15: queues the certificate order of the domain `tx` turns `ACTIVE`.
    pub(crate) async fn order_certificate(&self, tx: &mut TenantTx<'_>, domain: Uuid) -> kn_jobs::Result<()> {
        crate::certificates::enqueue_activated(tx, &self.settings.platform(), domain).await
    }

    /// R11's history size.
    pub(crate) fn history(&self) -> i64 {
        i64::try_from(self.settings.platform().u64_or(keys::HISTORY, 20).clamp(1, 100)).unwrap_or(20)
    }

    /// R9's label for a new row.
    pub(crate) fn label(&self) -> String {
        self.settings
            .platform()
            .get::<String>(keys::LABEL)
            .unwrap_or_else(|_| "_kn-challenge".to_owned())
    }

    /// `routing.cnameTarget` (R3).
    pub(crate) fn routing_target(&self) -> Option<String> {
        routing_target(&self.settings.platform())
    }
}

fn routing_target(view: &View) -> Option<String> {
    view.get::<Option<String>>(keys::ROUTING_TARGET)
        .ok()
        .flatten()
        .filter(|t| !t.is_empty())
}

/// One registry `ConfigChanged` (interfaces §2), in the `PlatformTx` that changed the holding.
pub(crate) async fn changed(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    domain: Uuid,
    change: ConfigChange,
) -> Result<PendingReceipt, String> {
    let changed = ConfigChanged {
        collection: RESOURCE.to_owned(),
        record_id: domain,
        change,
        version: None,
        changed_fields: Vec::new(),
        parents: Default::default(),
    };
    let context = EventContext {
        correlation_id: None,
        user_id: None,
        org_node: None,
    };
    emit_platform_config_changed(emitter, tx, EventScope::Platform, &context, changed)
        .await
        .map_err(|e| e.to_string())
}

/// Why a release failed.
#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    /// The database.
    #[error(transparent)]
    Db(#[from] DbError),
    /// The event.
    #[error("{0}")]
    Event(String),
}

/// Releases `domain`'s host (R6, R14, R37) in its own labelled `PlatformTx` (`custom-host
/// release`): the `custom_host` row, its certificate (the chain queued for revocation) and the
/// certificate key's vault entry, with one `ConfigChanged`. `None` when it held nothing. The
/// ACME slice extends [`retire_key`] as its key store needs.
pub async fn release(
    db: &Db,
    emitter: &Emitter,
    tenant: TenantId,
    domain: Uuid,
) -> Result<Option<Released>, ReleaseError> {
    let mut tx = db.begin_platform(claim::RELEASE).await?;
    let Some(released) = claim::release(&mut tx, tenant, domain).await? else {
        tx.rollback().await?;
        return Ok(None);
    };
    if let Some(key) = released.key_ref {
        retire_key(&mut tx, key).await?;
    }
    let pending = changed(emitter, &mut tx, domain, ConfigChange::Deleted)
        .await
        .map_err(ReleaseError::Event)?;
    emitter
        .outbox()
        .commit_platform(tx, vec![pending])
        .await
        .map_err(|e| ReleaseError::Event(e.to_string()))?;
    Ok(Some(released))
}

/// Deletes a released certificate's key from the vault (R6: "the key leaves the vault in the same
/// transaction"). The key is a platform credential sealed in `custom_host_key` (R15,
/// [`crate::certificates`]); the host's other keys (an open order's) go with its `custom_host`
/// row in the same transaction.
pub async fn retire_key(tx: &mut PlatformTx<'_>, key: Uuid) -> Result<(), DbError> {
    crate::certificates::store::delete_key(tx, key).await
}

/// Moves `domain`'s holding to `node` (R5) in its labelled `PlatformTx` (`custom-host move`),
/// with one `ConfigChanged`. `None` when it held nothing.
pub async fn move_holding(
    db: &Db,
    emitter: &Emitter,
    tenant: TenantId,
    domain: Uuid,
    node: Uuid,
) -> Result<Option<Holding>, ReleaseError> {
    let mut tx = db.begin_platform(claim::MOVE).await?;
    let Some(holding) = claim::move_to(&mut tx, tenant, domain, node).await? else {
        tx.rollback().await?;
        return Ok(None);
    };
    let pending = changed(emitter, &mut tx, domain, ConfigChange::Updated)
        .await
        .map_err(ReleaseError::Event)?;
    emitter
        .outbox()
        .commit_platform(tx, vec![pending])
        .await
        .map_err(|e| ReleaseError::Event(e.to_string()))?;
    Ok(Some(holding))
}
