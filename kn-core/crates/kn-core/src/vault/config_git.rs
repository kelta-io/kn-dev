//! The `config.git` read capability (spec p3/15 C12): p3/05 C13's shape, in process, since its one
//! consumer is kn-core's git connector ([`crate::config_git`]). It opens a tenant's `github-token`:
//! the one a push copied (by id) or, for drift, the one `config.git.credential` names (by name,
//! the tenant setting, never a caller's choice). It refuses another type, an inactive credential,
//! a missing secret and an envelope that does not open, all `CREDENTIAL_UNAVAILABLE`.
//!
//! Its destination check is the credential's own binding: it answers the normalized
//! `apiBaseUrl` and `repository`, which the connector's client is bound to, and the token, a
//! [`Secret`] that nothing else in kn-core receives. A read sets `lastUsedAt` (at most once a
//! minute), counts `kn_vault_reads_total{capability="config.git",outcome}` and is audited
//! `vault-credential.read` through a coalescing window per credential, capability, consumer and
//! principal (p3/05 C19): the first read opens it, a later one past its deadline closes it, and
//! [`close_windows`] closes the rest, one `TenantTx` per tenant.

use std::sync::Arc;
use std::time::Duration;

use core_metadata::store::Tx;
use core_outbox::Emitter;
use core_protection::vault::VaultScope;
use core_tenancy::TenantRegistry;
use core_vault::Slot;
use kn_audit::details::{Coalescing, VaultCredentialRead};
use kn_audit::{AuditEvent, Target};
use kn_config::Secret;
use kn_db::{Db, TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::capability::{Metrics, READ_AUDIT_WINDOW, UNAVAILABLE};
use super::store::{self, Read, Window};

/// The capability's key.
pub const CONFIG_GIT: &str = "config.git";
/// Its consumer.
pub const CONSUMER: &str = "kn-core";
/// The one credential type it accepts.
pub const GITHUB_TOKEN: &str = "github-token";
/// The background closer's label.
pub const CLOSER: &str = "vault tenant read windows";
/// How often the closer walks the tenants.
const CLOSER_INTERVAL: Duration = Duration::from_secs(60);
/// Windows closed per transaction.
const CLOSE_BATCH: i64 = 100;

/// Who reads, for the window and its audit events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// A push's requester.
    User(Uuid),
    /// The drift run's platform writer.
    Drift,
}

impl Reader {
    fn principal(self) -> String {
        match self {
            Self::User(user) => format!("user:{user}"),
            Self::Drift => "system".to_owned(),
        }
    }
}

/// The audit actor a window's `principal` names.
pub(super) fn actor_of(principal: &str) -> kn_audit::Actor {
    principal
        .strip_prefix("user:")
        .and_then(|id| Uuid::parse_str(id).ok())
        .map_or_else(kn_audit::Actor::system, kn_audit::Actor::user)
}

/// Which credential to open.
#[derive(Clone, Copy, Debug)]
pub enum Which<'a> {
    /// A push's copy (C4): its id.
    Copied(Uuid),
    /// Drift (C9): the name `config.git.credential` holds now.
    Named(&'a str),
}

/// An opened `github-token`: its row, its normalized binding and its token.
pub struct Opened {
    /// The credential's id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// The normalized `apiBaseUrl`.
    pub api_base_url: String,
    /// The normalized `repository`, `owner/name`.
    pub repository: String,
    /// The token.
    pub token: Secret<String>,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("api_base_url", &self.api_base_url)
            .field("repository", &self.repository)
            .finish_non_exhaustive()
    }
}

/// A credential that cannot be opened: `CREDENTIAL_UNAVAILABLE`, and the reason for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unavailable(pub &'static str);

/// The capability's handle, wired once in `service()`.
#[derive(Clone)]
pub struct Capability {
    db: Db,
    emitter: Emitter,
    settings: Settings,
    keys: Arc<core_protection::FieldKeys>,
    metrics: Metrics,
}

impl std::fmt::Debug for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capability").finish_non_exhaustive()
    }
}

/// The tenant credential row the capability reads.
struct Row {
    id: Uuid,
    name: String,
    credential_type: String,
    active: bool,
    properties: Value,
}

const BY_ID: &str =
    "SELECT id, name, credential_type, active, properties FROM credential WHERE tenant_id = $1 AND id = $2";
const BY_NAME: &str =
    "SELECT id, name, credential_type, active, properties FROM credential WHERE tenant_id = $1 AND name = $2";

async fn row(tx: &mut TenantTx<'_>, which: Which<'_>) -> Result<Option<Row>, sqlx::Error> {
    let found: Option<(Uuid, String, String, bool, Value)> = match which {
        Which::Copied(id) => {
            sqlx::query_as(BY_ID)
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_optional(tx.conn())
                .await?
        }
        Which::Named(name) => {
            sqlx::query_as(BY_NAME)
                .bind(tx.tenant().as_uuid())
                .bind(name)
                .fetch_optional(tx.conn())
                .await?
        }
    };
    Ok(found.map(|(id, name, credential_type, active, properties)| Row {
        id,
        name,
        credential_type,
        active,
        properties,
    }))
}

/// The normalized binding of a `github-token`'s `properties`: `(apiBaseUrl, repository)`.
pub fn binding(properties: &Value) -> Option<(String, String)> {
    let kind = super::embedded_types().get(GITHUB_TOKEN)?;
    let mut values = kind.binding_values(properties)?;
    Some((values.remove("apiBaseUrl")?, values.remove("repository")?))
}

impl Capability {
    /// The capability over `db`, auditing through `emitter`, opening with `keys`.
    pub fn new(db: Db, emitter: Emitter, settings: Settings, keys: Arc<core_protection::FieldKeys>) -> Self {
        Self {
            db,
            emitter,
            settings,
            keys,
            metrics: Metrics::global(),
        }
    }

    /// Opens `which` of `tenant` for `reader`, in its own `TenantTx` (the read, `lastUsedAt` and
    /// the window's audit commit together).
    pub async fn open(
        &self,
        tenant: &TenantScope,
        which: Which<'_>,
        reader: Reader,
    ) -> Result<Result<Opened, Unavailable>, kn_service::BoxError> {
        let opened = self.open_in(tenant, which, reader).await;
        match &opened {
            Ok(Ok(_)) => self.metrics.count(CONFIG_GIT, "OK"),
            Ok(Err(Unavailable(reason))) => {
                self.metrics.count(CONFIG_GIT, UNAVAILABLE);
                tracing::info!(
                    capability = CONFIG_GIT,
                    code = UNAVAILABLE,
                    reason,
                    "a capability read was refused"
                );
            }
            Err(error) => {
                self.metrics.count(CONFIG_GIT, "ERROR");
                tracing::warn!(capability = CONFIG_GIT, %error, "a capability read failed");
            }
        }
        opened
    }

    async fn open_in(
        &self,
        tenant: &TenantScope,
        which: Which<'_>,
        reader: Reader,
    ) -> Result<Result<Opened, Unavailable>, kn_service::BoxError> {
        let seconds = self
            .settings
            .platform()
            .u64_or(READ_AUDIT_WINDOW, 3600)
            .clamp(60, 86_400);
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/config_git"))
            .await?;
        let Some(row) = row(&mut tx, which).await? else {
            return Ok(Err(Unavailable("the credential does not exist")));
        };
        if row.credential_type != GITHUB_TOKEN {
            return Ok(Err(Unavailable("the credential is not a github-token")));
        }
        if !row.active {
            return Ok(Err(Unavailable("the credential is inactive")));
        }
        let kind = super::embedded_types()
            .get(GITHUB_TOKEN)
            .ok_or("the github-token type is not embedded")?;
        let (Some(digest), Some((api_base_url, repository))) =
            (kind.binding_digest(&row.properties), binding(&row.properties))
        else {
            return Ok(Err(Unavailable("the credential's binding does not normalize")));
        };
        let mut owner = Tx::Tenant(&mut tx);
        let Some(envelope) = store::envelope(&mut owner, row.id).await? else {
            return Ok(Err(Unavailable("the credential has no secret")));
        };
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential: row.id,
            credential_type: GITHUB_TOKEN,
            binding: digest,
        };
        let Ok(secret) = core_vault::open(&self.keys, &slot, &envelope).await else {
            return Ok(Err(Unavailable("the credential's envelope does not open")));
        };
        let Some(token) = secret.expose().get("token").and_then(Value::as_str).map(str::to_owned) else {
            return Ok(Err(Unavailable("the credential's secret has no token")));
        };
        drop(secret);
        store::mark_used(&mut owner, row.id).await?;
        let principal = reader.principal();
        let (closed, read) =
            store::tenant_read_window(&mut tx, row.id, &row.name, CONFIG_GIT, CONSUMER, &principal, seconds).await?;
        let mut pending = Vec::new();
        if let Some(closed) = closed {
            pending.push(close(&self.emitter, &mut tx, &closed, &principal).await?);
        }
        if let Read::Opened(opened) = read {
            pending.push(open_event(&self.emitter, &mut tx, &opened, &principal).await?);
        }
        self.emitter.outbox().commit(tx, pending).await?;
        Ok(Ok(Opened {
            id: row.id,
            name: row.name,
            api_base_url,
            repository,
            token: Secret::new(token),
        }))
    }
}

pub(super) fn target(window: &Window) -> Option<Target> {
    Some(Target::new(
        "credential",
        window.credential.to_string(),
        Some(window.name.clone()),
    ))
}

pub(super) async fn enqueue(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    event: kn_audit::AuditEventBuilder,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let queue = emitter.audit().ok_or("the vault needs the audit queue")?;
    Ok(kn_audit::enqueue(queue, tx, event.build()?).await?)
}

/// The first event of `window`, with the id the window recorded.
pub(super) async fn open_event(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    window: &Window,
    principal: &str,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let details = VaultCredentialRead {
        capability: window.capability.clone(),
        consumer: window.consumer.clone(),
        tenant_module: None,
        module_id: None,
        purpose: None,
        coalescing: Coalescing::first(window.id, window.ends_at.clone(), false),
        repeats: None,
    };
    let event = AuditEvent::builder("vault-credential.read")
        .id(window.first_event)
        .actor(actor_of(principal))
        .target(target(window))
        .details(&details);
    enqueue(emitter, tx, event).await
}

/// The closed event of `window`: always written, `repeats` `0` included (spec p2/11). A module's
/// window (`modules.credential`, kn-dev spec p4/04 C24: consumer `module:<id>`) names its module;
/// the install and the purpose are on the window's first event only.
pub(super) async fn close(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    window: &Window,
    principal: &str,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let details = VaultCredentialRead {
        capability: window.capability.clone(),
        consumer: window.consumer.clone(),
        tenant_module: None,
        module_id: window.consumer.strip_prefix("module:").map(str::to_owned),
        purpose: None,
        coalescing: Coalescing::closed(window.id, window.ends_at.clone(), window.first_event, false),
        repeats: Some(u64::try_from(window.repeats).unwrap_or(0)),
    };
    let event = AuditEvent::builder("vault-credential.read")
        .actor(actor_of(principal))
        .target(target(window))
        .details(&details);
    enqueue(emitter, tx, event).await
}

/// Closes every window of `tenant` past its deadline; how many it closed.
pub(crate) async fn close_due(db: &Db, emitter: &Emitter, tenant: &TenantScope) -> Result<usize, kn_service::BoxError> {
    let mut closed = 0;
    loop {
        let mut tx = db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/config_git"))
            .await?;
        let due = store::tenant_due_windows(&mut tx, CLOSE_BATCH).await?;
        let mut pending = Vec::with_capacity(due.len());
        for (window, principal) in &due {
            pending.push(close(emitter, &mut tx, window, principal).await?);
        }
        emitter.outbox().commit(tx, pending).await?;
        closed += due.len();
        if i64::try_from(due.len()).unwrap_or(i64::MAX) < CLOSE_BATCH {
            return Ok(closed);
        }
    }
}

/// The background closer: every minute, each tenant's due windows in that tenant's own
/// `TenantTx` (rule 4: cross-tenant work loops tenants). A read that finds its window past its
/// deadline closes it at once, so a window is closed at most a minute late.
pub async fn close_windows(db: Db, emitter: Emitter, tenants: TenantRegistry, cancel: CancellationToken) {
    loop {
        let scopes: Vec<TenantScope> = tenants.snapshot().iter().map(|tenant| tenant.scope()).collect();
        for tenant in &scopes {
            if cancel.is_cancelled() {
                return;
            }
            if let Err(error) = close_due(&db, &emitter, tenant).await {
                tracing::warn!(tenant = %tenant.id(), %error, "closing a tenant's credential read windows failed");
            }
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(CLOSER_INTERVAL) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn the_binding_is_normalized() {
        let (base, repository) =
            binding(&json!({"apiBaseUrl": "https://API.example.test/", "repository": "acme/site"})).unwrap();
        assert_eq!(repository, "acme/site");
        assert!(base.starts_with("https://api.example.test"), "{base}");
        assert!(binding(&json!({"repository": "acme/site"})).is_none());
    }

    #[test]
    fn the_principal_names_the_audit_actor() {
        let user = Uuid::now_v7();
        assert_eq!(Reader::User(user).principal(), format!("user:{user}"));
        assert_eq!(Reader::Drift.principal(), "system");
        assert_eq!(actor_of(&Reader::User(user).principal()), kn_audit::Actor::user(user));
        assert_eq!(actor_of("system"), kn_audit::Actor::system());
    }
}
