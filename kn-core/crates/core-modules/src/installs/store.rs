//! The install tables (kn-dev spec p4/03 C1, C3, C22; migration `0070_tenant_modules.sql`), each
//! read and written in the tenant's `TenantTx`. Rows are written here, never through the
//! pipeline: `tenant-modules` and `tenant-module-applies` are read-only system collections whose
//! only writers are the plan's apply, the `enabled` route and the notice settle.

use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

/// One `tenant_module` row.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub struct Install {
    /// The install's id.
    pub id: Uuid,
    /// The module id.
    pub module_id: String,
    /// The tenant's own version, or none.
    #[sqlx(rename = "tenant_module_version_id")]
    pub tenant_version_id: Option<Uuid>,
    /// The registry's version, or none.
    #[sqlx(rename = "module_version_id")]
    pub registry_version_id: Option<Uuid>,
    /// The installed version's name.
    pub name: String,
    /// The installed version.
    pub version: String,
    /// `tenant` or `platform`.
    pub source: String,
    /// The version's origin.
    pub origin: String,
    /// The version's manifest URL.
    pub url: Option<String>,
    /// The version's base URL.
    pub base_url: Option<String>,
    /// Enabled.
    pub enabled: bool,
    /// The service principal (spec p4/02 C16).
    pub principal_id: Uuid,
    /// The principal's grants, `API_ACCESS` included.
    pub grants: Value,
    /// The version the module acknowledged.
    pub acknowledged_version: Option<String>,
    /// `{code, detail, at}`.
    pub last_error: Option<Value>,
    /// The last notice's sequence.
    pub notice_sequence: i32,
    /// The last settled notice's sequence.
    pub delivered_sequence: i32,
    /// C21's expression.
    pub status: String,
    /// The last apply.
    pub last_apply_id: Option<Uuid>,
    /// The install's own setting values by key (kn-dev spec p4/04 C20).
    pub settings: Value,
    /// Each setting definition's default of the installed version (spec p4/04 C21).
    pub setting_defaults: Value,
    /// What the module may use for a caller, `API_ACCESS` included (kn-dev spec p5/01 C4); `None`
    /// for a version that declares none and has no acting route.
    pub delegated_grants: Option<Value>,
    /// The install's delegation profile (kn-dev spec p5/01 C6), once one was written.
    pub delegation_profile_id: Option<Uuid>,
}

impl Install {
    /// The installed version's id, whichever store holds it.
    pub fn version_id(&self) -> Uuid {
        self.tenant_version_id.or(self.registry_version_id).unwrap_or_default()
    }
}

macro_rules! select {
    ($where:literal, $suffix:literal) => {
        concat!(
            "SELECT id, module_id, tenant_module_version_id, module_version_id, name, version, source, origin, ",
            "url, base_url, enabled, principal_id, grants, acknowledged_version, last_error, notice_sequence, ",
            "delivered_sequence, status, last_apply_id, settings, setting_defaults, delegated_grants, ",
            "delegation_profile_id FROM tenant_module ",
            "WHERE tenant_id = $1 AND ",
            $where,
            $suffix
        )
    };
}

const GET: &str = select!("id = $2", "");
const LOCK: &str = select!("id = $2", " FOR UPDATE");
const BY_MODULE: &str = select!("module_id = $2", "");
const LOCK_BY_MODULE: &str = select!("module_id = $2", " FOR UPDATE");
const ENABLED: &str = select!("enabled", " ORDER BY module_id");
const ALL: &str = select!("true", " ORDER BY module_id");
const COUNT: &str = "SELECT count(*) FROM tenant_module WHERE tenant_id = $1";
const BY_PRINCIPAL: &str = select!("principal_id = $2", "");
const CONSENT: &str = "SELECT egress, credentials, requires FROM tenant_module_apply \
     WHERE tenant_id = $1 AND id = $2 AND tenant_module_id = $3";
const USING_TENANT_VERSION: &str =
    "SELECT id FROM tenant_module WHERE tenant_id = $1 AND tenant_module_version_id = $2 LIMIT 1";
const INSERT: &str = "INSERT INTO tenant_module (id, tenant_id, module_id, tenant_module_version_id, module_version_id, \
     name, version, tier, source, origin, url, base_url, enabled, principal_id, grants, notice_sequence, \
     installed_by, last_apply_id, created_by, updated_by) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, 'tenant', $8, $9, $10, $11, true, $12, $13, $14, $15, $16, $15, $15)";
const UPGRADE: &str = "UPDATE tenant_module SET tenant_module_version_id = $3, module_version_id = $4, name = $5, \
     version = $6, source = $7, origin = $8, url = $9, base_url = $10, grants = $11, notice_sequence = $12, \
     upgraded_at = now(), last_apply_id = $13, last_error = NULL, updated_at = now(), updated_by = $14 \
     WHERE tenant_id = $1 AND id = $2";
const SET_ENABLED: &str = "UPDATE tenant_module SET enabled = $3, notice_sequence = $4, \
     last_error = CASE WHEN $3 THEN NULL ELSE last_error END, updated_at = now(), updated_by = $5 \
     WHERE tenant_id = $1 AND id = $2";
const FAIL: &str = "UPDATE tenant_module SET last_error = $3, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND version = $4";
const ACKNOWLEDGE: &str = "UPDATE tenant_module SET acknowledged_version = $3, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND version = $3 AND acknowledged_version IS DISTINCT FROM $3";
const DELIVERED: &str = "UPDATE tenant_module SET delivered_sequence = GREATEST(delivered_sequence, $3), \
     updated_at = now() WHERE tenant_id = $1 AND id = $2";
const DELETE: &str = "DELETE FROM tenant_module WHERE tenant_id = $1 AND id = $2";
macro_rules! take_budget {
    ($count:literal, $started:literal) => {
        concat!(
            "INSERT INTO tenant_module_budget (tenant_id, tenant_module_id, ",
            $count,
            ") VALUES ($1, $2, 1) ON CONFLICT (tenant_id, tenant_module_id) DO UPDATE SET ",
            $count,
            " = CASE WHEN tenant_module_budget.",
            $started,
            " <= now() - interval '60 seconds' THEN 1 ELSE tenant_module_budget.",
            $count,
            " + 1 END, ",
            $started,
            " = CASE WHEN tenant_module_budget.",
            $started,
            " <= now() - interval '60 seconds' THEN now() ELSE tenant_module_budget.",
            $started,
            " END RETURNING ",
            $count,
            ", EXTRACT(EPOCH FROM (now() - ",
            $started,
            "))::float8"
        )
    };
}

const TAKE_HEALTH_CHECK: &str = take_budget!("health_checks", "health_checks_started_at");
const TAKE_CREDENTIAL_READ: &str = take_budget!("credential_reads", "credential_reads_started_at");
const TAKE_EVENT_PUBLISH: &str = take_budget!("events_published", "events_published_started_at");
const TAKE_PORT_CALL: &str = take_budget!("port_calls", "port_calls_started_at");
const TAKE_DIRECT_CALL: &str = take_budget!("direct_calls", "direct_calls_started_at");
/// Kn-dev spec p5/16 C4 (2): one row per install and caller, counted as the install budgets are.
const TAKE_CALLER_DIRECT_CALL: &str = "INSERT INTO tenant_module_caller_budget \
     (tenant_id, tenant_module_id, caller_id, direct_calls) VALUES ($1, $2, $3, 1) \
     ON CONFLICT (tenant_id, tenant_module_id, caller_id) DO UPDATE SET \
     direct_calls = CASE WHEN tenant_module_caller_budget.direct_calls_started_at <= now() - interval '60 seconds' \
     THEN 1 ELSE tenant_module_caller_budget.direct_calls + 1 END, \
     direct_calls_started_at = CASE WHEN tenant_module_caller_budget.direct_calls_started_at \
     <= now() - interval '60 seconds' THEN now() ELSE tenant_module_caller_budget.direct_calls_started_at END \
     RETURNING direct_calls, EXTRACT(EPOCH FROM (now() - direct_calls_started_at))::float8";
const SET_SETTINGS: &str = "UPDATE tenant_module SET settings = $3, updated_at = now(), updated_by = $4 \
     WHERE tenant_id = $1 AND id = $2";
const SET_DEFINITIONS: &str = "UPDATE tenant_module SET setting_defaults = $3, settings = $4, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2";

/// The install `id`; with `lock`, `FOR UPDATE`.
///
/// # Errors
/// The query's.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<Option<Install>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<Install> = sqlx::query_as(if lock { LOCK } else { GET })
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row)
}

/// One of an install's per-minute budgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Budget {
    /// Health checks on demand (`modules.health.checks-per-minute`).
    HealthCheck,
    /// Credential reads (`modules.credential-reads.max-per-minute`).
    CredentialRead,
    /// Published events (`modules.events.publish-max-per-minute`, kn-dev spec p4/05 C22).
    EventPublish,
    /// Port calls (`modules.ports.max-calls-per-minute`, kn-dev spec p4/07 C8).
    PortCall,
    /// Direct action calls of all callers (`modules.actions.max-direct-calls-per-minute-per-install`,
    /// kn-dev spec p5/16 C4 (2)).
    DirectCall,
}

/// Takes one request of the install's `kind` budget, `max` per minute (kn-dev spec p4/04 C24, C32);
/// `Err(seconds)` until the window ends when it is spent. One statement, so two replicas share
/// the count.
///
/// # Errors
/// The query's.
pub async fn take_budget(
    tx: &mut TenantTx<'_>,
    install: Uuid,
    kind: Budget,
    max: u64,
) -> Result<Result<(), u32>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = match kind {
        Budget::HealthCheck => TAKE_HEALTH_CHECK,
        Budget::CredentialRead => TAKE_CREDENTIAL_READ,
        Budget::EventPublish => TAKE_EVENT_PUBLISH,
        Budget::PortCall => TAKE_PORT_CALL,
        Budget::DirectCall => TAKE_DIRECT_CALL,
    };
    let (count, elapsed): (i32, f64) = sqlx::query_as(sql)
        .bind(tenant)
        .bind(install)
        .fetch_one(tx.conn())
        .await?;
    Ok(spent(count, elapsed, max))
}

/// Takes one direct action call of `caller`'s budget at `install`, `max` per minute (kn-dev spec
/// p5/16 C4 (2)); `Err(seconds)` until the window ends when it is spent. One statement, so two
/// replicas share the count.
///
/// # Errors
/// The query's.
pub async fn take_caller_budget(
    tx: &mut TenantTx<'_>,
    install: Uuid,
    caller: Uuid,
    max: u64,
) -> Result<Result<(), u32>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (count, elapsed): (i32, f64) = sqlx::query_as(TAKE_CALLER_DIRECT_CALL)
        .bind(tenant)
        .bind(install)
        .bind(caller)
        .fetch_one(tx.conn())
        .await?;
    Ok(spent(count, elapsed, max))
}

fn spent(count: i32, elapsed: f64, max: u64) -> Result<(), u32> {
    if u64::try_from(count).unwrap_or(u64::MAX) <= max {
        return Ok(());
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1..=60
    let left = (60.0 - elapsed).ceil().clamp(1.0, 60.0) as u32;
    Err(left)
}

/// Replaces the install's own setting values (kn-dev spec p4/04 C20).
///
/// # Errors
/// The query's.
pub async fn set_settings(tx: &mut TenantTx<'_>, id: Uuid, settings: &Value, actor: Uuid) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(SET_SETTINGS)
        .bind(tenant)
        .bind(id)
        .bind(settings)
        .bind(actor)
        .execute(tx.conn())
        .await
        .map(|_| ())
}

/// Writes the installed version's setting defaults and the values it keeps: an apply's write
/// (kn-dev spec p4/04 C20, C21).
///
/// # Errors
/// The query's.
pub async fn set_definitions(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    defaults: &Value,
    settings: &Value,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(SET_DEFINITIONS)
        .bind(tenant)
        .bind(id)
        .bind(defaults)
        .bind(settings)
        .execute(tx.conn())
        .await
        .map(|_| ())
}

/// The install of `module_id`; with `lock`, `FOR UPDATE`.
///
/// # Errors
/// The query's.
pub async fn by_module(tx: &mut TenantTx<'_>, module_id: &str, lock: bool) -> Result<Option<Install>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<Install> = sqlx::query_as(if lock { LOCK_BY_MODULE } else { BY_MODULE })
        .bind(tenant)
        .bind(module_id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row)
}

/// The tenant's enabled installs, by module id.
///
/// # Errors
/// The query's.
pub async fn enabled(tx: &mut TenantTx<'_>) -> Result<Vec<Install>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Install> = sqlx::query_as(ENABLED).bind(tenant).fetch_all(tx.conn()).await?;
    Ok(rows)
}

/// Every install of the tenant, enabled or not, by module id (kn-dev spec p4/13 C3: the one-writer
/// rule counts a disabled install too).
///
/// # Errors
/// The query's.
pub async fn all(tx: &mut TenantTx<'_>) -> Result<Vec<Install>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Install> = sqlx::query_as(ALL).bind(tenant).fetch_all(tx.conn()).await?;
    Ok(rows)
}

/// How many installs the tenant has (C20's counter).
///
/// # Errors
/// The query's.
pub async fn count(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let n: i64 = sqlx::query_scalar(COUNT).bind(tenant).fetch_one(tx.conn()).await?;
    Ok(u64::try_from(n).unwrap_or(0))
}

/// An install of the tenant's own version `version`, if any (C26).
///
/// # Errors
/// The query's.
pub async fn using_tenant_version(tx: &mut TenantTx<'_>, version: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(USING_TENANT_VERSION)
        .bind(tenant)
        .bind(version)
        .fetch_optional(tx.conn())
        .await
}

/// The version an install row names.
#[derive(Clone, Debug)]
pub struct Installed<'a> {
    /// The tenant's own version, or none.
    pub tenant_version_id: Option<Uuid>,
    /// The registry's version, or none.
    pub registry_version_id: Option<Uuid>,
    /// Its name.
    pub name: &'a str,
    /// Its version.
    pub version: &'a str,
    /// `tenant` or `platform`.
    pub source: &'a str,
    /// Its origin.
    pub origin: &'a str,
    /// Its manifest URL.
    pub url: Option<&'a str>,
    /// Its base URL.
    pub base_url: Option<&'a str>,
}

/// A new install row (C14 (6)).
#[derive(Clone, Debug)]
pub struct NewInstall<'a> {
    /// The pre-assigned id (C1).
    pub id: Uuid,
    /// The module id.
    pub module_id: &'a str,
    /// The version.
    pub version: Installed<'a>,
    /// The principal.
    pub principal_id: Uuid,
    /// The principal's grants.
    pub grants: &'a Value,
    /// The notice sequence after this apply's notice (0 without a base URL).
    pub notice_sequence: i32,
    /// The consenting admin.
    pub actor: Uuid,
    /// The apply.
    pub apply_id: Uuid,
}

/// Inserts `row`.
///
/// # Errors
/// The query's: a unique violation is a concurrent install of the module (C30).
pub async fn insert(tx: &mut TenantTx<'_>, row: &NewInstall<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(INSERT)
        .bind(row.id)
        .bind(tenant)
        .bind(row.module_id)
        .bind(row.version.tenant_version_id)
        .bind(row.version.registry_version_id)
        .bind(row.version.name)
        .bind(row.version.version)
        .bind(row.version.source)
        .bind(row.version.origin)
        .bind(row.version.url)
        .bind(row.version.base_url)
        .bind(row.principal_id)
        .bind(row.grants)
        .bind(row.notice_sequence)
        .bind(row.actor)
        .bind(row.apply_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

const SET_DELEGATION: &str = "UPDATE tenant_module SET delegated_grants = $3, delegation_profile_id = $4, \
     updated_at = now() WHERE tenant_id = $1 AND id = $2";

/// Sets install `id`'s delegated grants and its delegation profile (kn-dev spec p5/01 C4, C6), in
/// the apply's transaction.
///
/// # Errors
/// The query's.
pub async fn set_delegation(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    delegated_grants: Option<&Value>,
    profile: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(SET_DELEGATION)
        .bind(tenant)
        .bind(id)
        .bind(delegated_grants)
        .bind(profile)
        .execute(tx.conn())
        .await?;
    Ok(())
}

const SET_DIRECT_ACTIONS: &str = "UPDATE tenant_module SET direct_actions = $3 WHERE tenant_id = $1 AND id = $2";

/// Records install `id`'s direct actions, the installed version's tool keys
/// ([`crate::direct::tool_keys`]), in the apply's transaction (kn-dev spec p6/06 C15): what a
/// view's `module` invoke is checked against on the tenant's own transaction, since a registered
/// version's manifest is a platform row.
///
/// # Errors
/// The query's.
pub async fn set_direct_actions(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    direct_actions: &std::collections::BTreeSet<String>,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let keys: Vec<&str> = direct_actions.iter().map(String::as_str).collect();
    sqlx::query(SET_DIRECT_ACTIONS)
        .bind(tenant)
        .bind(id)
        .bind(keys)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Moves install `id` to `version` with `grants` (C24): `lastError` is cleared, since the upgrade
/// is a new consent; `acknowledgedVersion` stays the module's.
///
/// # Errors
/// The query's.
pub async fn upgrade(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    version: &Installed<'_>,
    grants: &Value,
    notice_sequence: i32,
    apply_id: Uuid,
    actor: Uuid,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(UPGRADE)
        .bind(tenant)
        .bind(id)
        .bind(version.tenant_version_id)
        .bind(version.registry_version_id)
        .bind(version.name)
        .bind(version.version)
        .bind(version.source)
        .bind(version.origin)
        .bind(version.url)
        .bind(version.base_url)
        .bind(grants)
        .bind(notice_sequence)
        .bind(apply_id)
        .bind(actor)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Sets `enabled` (C23); enabling clears `lastError` (the retry, R9).
///
/// # Errors
/// The query's.
pub async fn set_enabled(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    enabled: bool,
    notice_sequence: i32,
    actor: Uuid,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(SET_ENABLED)
        .bind(tenant)
        .bind(id)
        .bind(enabled)
        .bind(notice_sequence)
        .bind(actor)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Sets `lastError` while the install still runs `version` (C22's failed settle); whether a row
/// changed.
///
/// # Errors
/// The query's.
pub async fn fail(tx: &mut TenantTx<'_>, id: Uuid, version: &str, error: &Value) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(FAIL)
        .bind(tenant)
        .bind(id)
        .bind(error)
        .bind(version)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// C22's compare-and-set: `acknowledgedVersion` becomes `version` when the install still runs it;
/// whether a row changed. `enabled` is never touched.
///
/// # Errors
/// The query's.
pub async fn acknowledge(tx: &mut TenantTx<'_>, id: Uuid, version: &str) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(ACKNOWLEDGE)
        .bind(tenant)
        .bind(id)
        .bind(version)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Records that notice `sequence` settled.
///
/// # Errors
/// The query's.
pub async fn delivered(tx: &mut TenantTx<'_>, id: Uuid, sequence: i32) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(DELIVERED)
        .bind(tenant)
        .bind(id)
        .bind(sequence)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Deletes install `id` (C29).
///
/// # Errors
/// The query's.
pub async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(DELETE).bind(tenant).bind(id).execute(tx.conn()).await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The consent record (C3).

/// One `tenant_module_apply` row.
#[derive(Clone, Debug)]
pub struct ApplyRow<'a> {
    /// Its id (UUIDv7, the history rows' `apply_id`).
    pub id: Uuid,
    /// `install`, `upgrade` or `uninstall`.
    pub operation: &'a str,
    /// The module id.
    pub module_id: &'a str,
    /// The install.
    pub tenant_module_id: Uuid,
    /// The target version, or the removed one.
    pub module_version_id: Uuid,
    /// The installed version before, none for an install.
    pub from_version: Option<&'a str>,
    /// The version after, none for an uninstall.
    pub to_version: Option<&'a str>,
    /// The version's manifest digest.
    pub manifest_sha256: &'a str,
    /// The version's package digest.
    pub package_sha256: &'a str,
    /// The plan's digest.
    pub plan_digest: &'a str,
    /// Annex B's `widened`.
    pub widened: &'a Value,
    /// C28.
    pub remove_data: bool,
    /// The apply's consent to destructive steps.
    pub allow_destructive: bool,
    /// The consented grants.
    pub grants: &'a Value,
    /// The consented delegated grants (kn-dev spec p5/01 C4).
    pub delegated_grants: Option<&'a Value>,
    /// The consented egress hosts.
    pub egress: &'a Value,
    /// The consented credential reads.
    pub credentials: &'a Value,
    /// The capabilities, each `{kind, key}`.
    pub capabilities: &'a Value,
    /// The required ports, each `{port, version, optional}` (kn-dev spec p4/07 C8).
    pub requires: &'a Value,
    /// The package counts.
    pub counts: &'a Value,
    /// The consenting admin.
    pub actor: Uuid,
    /// The request.
    pub request_id: Option<&'a str>,
}

const INSERT_APPLY: &str = "INSERT INTO tenant_module_apply (id, tenant_id, operation, module_id, tenant_module_id, \
     module_version_id, from_version, to_version, manifest_sha256, package_sha256, plan_digest, widened, \
     remove_data, allow_destructive, grants, egress, credentials, capabilities, counts, actor_id, request_id, \
     requires, delegated_grants, created_by, updated_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, \
     $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $20, $20)";

/// Inserts the consent record `row`.
///
/// # Errors
/// The query's.
pub async fn insert_apply(tx: &mut TenantTx<'_>, row: &ApplyRow<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(INSERT_APPLY)
        .bind(row.id)
        .bind(tenant)
        .bind(row.operation)
        .bind(row.module_id)
        .bind(row.tenant_module_id)
        .bind(row.module_version_id)
        .bind(row.from_version)
        .bind(row.to_version)
        .bind(row.manifest_sha256)
        .bind(row.package_sha256)
        .bind(row.plan_digest)
        .bind(row.widened)
        .bind(row.remove_data)
        .bind(row.allow_destructive)
        .bind(row.grants)
        .bind(row.egress)
        .bind(row.credentials)
        .bind(row.capabilities)
        .bind(row.counts)
        .bind(row.actor)
        .bind(row.request_id)
        .bind(row.requires)
        .bind(row.delegated_grants)
        .execute(tx.conn())
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Lifecycle notices (C22).

/// One `tenant_module_notice` row.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    /// Its id: the call's `Idempotency-Key`.
    pub id: Uuid,
    /// The install (no foreign key: an `uninstalled` notice outlives it).
    pub tenant_module_id: Uuid,
    /// Its place in the install's order.
    pub sequence: i32,
    /// `installed`, `upgraded`, `enabled`, `disabled` or `uninstalled`.
    pub event: String,
    /// What the call needs.
    pub payload: Value,
    /// `pending` or `superseded`.
    pub state: String,
}

const INSERT_NOTICE: &str = "INSERT INTO tenant_module_notice (id, tenant_id, tenant_module_id, sequence, event, payload) \
     VALUES ($1, $2, $3, $4, $5, $6)";
const NOTICE: &str = "SELECT id, tenant_module_id, sequence, event, payload, state FROM tenant_module_notice \
     WHERE tenant_id = $1 AND id = $2";
const NEXT_NOTICE: &str = "SELECT id, tenant_module_id, sequence, event, payload, state FROM tenant_module_notice \
     WHERE tenant_id = $1 AND tenant_module_id = $2 ORDER BY sequence LIMIT 1";
const AHEAD: &str = "SELECT EXISTS (SELECT 1 FROM tenant_module_notice \
     WHERE tenant_id = $1 AND tenant_module_id = $2 AND sequence < $3)";
const DELETE_NOTICE: &str = "DELETE FROM tenant_module_notice WHERE tenant_id = $1 AND id = $2";
const SUPERSEDE: &str = "UPDATE tenant_module_notice SET state = 'superseded' \
     WHERE tenant_id = $1 AND tenant_module_id = $2 AND state = 'pending'";

type NoticeRow = (Uuid, Uuid, i32, String, Value, String);

fn notice((id, tenant_module_id, sequence, event, payload, state): NoticeRow) -> Notice {
    Notice {
        id,
        tenant_module_id,
        sequence,
        event,
        payload,
        state,
    }
}

/// Inserts `row`; whether a notice of the install is unsettled ahead of it.
///
/// # Errors
/// The query's.
pub async fn insert_notice(tx: &mut TenantTx<'_>, row: &Notice) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let ahead: bool = sqlx::query_scalar(AHEAD)
        .bind(tenant)
        .bind(row.tenant_module_id)
        .bind(row.sequence)
        .fetch_one(tx.conn())
        .await?;
    sqlx::query(INSERT_NOTICE)
        .bind(row.id)
        .bind(tenant)
        .bind(row.tenant_module_id)
        .bind(row.sequence)
        .bind(&row.event)
        .bind(&row.payload)
        .execute(tx.conn())
        .await?;
    Ok(ahead)
}

/// The notice `id`.
///
/// # Errors
/// The query's.
pub async fn notice_of(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Notice>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<NoticeRow> = sqlx::query_as(NOTICE)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(notice))
}

/// The install's first unsettled notice.
///
/// # Errors
/// The query's.
pub async fn next_notice(tx: &mut TenantTx<'_>, install: Uuid) -> Result<Option<Notice>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<NoticeRow> = sqlx::query_as(NEXT_NOTICE)
        .bind(tenant)
        .bind(install)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(notice))
}

/// Deletes the settled notice `id`; whether it was there.
///
/// # Errors
/// The query's.
pub async fn delete_notice(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(DELETE_NOTICE)
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Marks every pending notice of the install `superseded` (C22's uninstall).
///
/// # Errors
/// The query's.
pub async fn supersede(tx: &mut TenantTx<'_>, install: Uuid) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(SUPERSEDE)
        .bind(tenant)
        .bind(install)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The names of the tenant's vault credentials, to show which a manifest's `credentials` lack
/// (C11). Names only: no secret is read.
///
/// # Errors
/// The query's.
pub async fn credential_names(tx: &mut TenantTx<'_>) -> Result<std::collections::BTreeSet<String>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM credential WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    Ok(names.into_iter().collect())
}

/// The install whose service principal is `principal` (kn-dev spec p4/04 C24): a principal is
/// one install's (`UNIQUE (principal_id)`).
///
/// # Errors
/// The query's.
pub async fn by_principal(tx: &mut TenantTx<'_>, principal: Uuid) -> Result<Option<Install>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<Install> = sqlx::query_as(BY_PRINCIPAL)
        .bind(tenant)
        .bind(principal)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row)
}

/// What the admin consented to in one apply, as the apply stored it (kn-dev spec p4/04 C24, C25).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Consent {
    /// The consented egress entries, `host:port`, the base URL's first.
    pub egress: Vec<String>,
    /// The consented credentials: each `key` and the `type` it was consented as.
    pub credentials: Vec<(String, String)>,
    /// The consented required ports: each `port` and the `version` it was consented at (kn-dev
    /// spec p4/07 C8).
    pub requires: Vec<(String, u64)>,
}

impl Consent {
    /// The type the credential `key` was consented as.
    pub fn credential_type(&self, key: &str) -> Option<&str> {
        self.credentials
            .iter()
            .find(|(listed, _)| listed == key)
            .map(|(_, kind)| kind.as_str())
    }
}

/// The consent record of the apply `apply` of the install `install`: its `egress`, `credentials`
/// and `requires`. `None` when the install has no such apply. An entry that is not of the stored
/// shape is left out, so it consents to nothing.
///
/// # Errors
/// The query's.
pub async fn consent(tx: &mut TenantTx<'_>, install: Uuid, apply: Uuid) -> Result<Option<Consent>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Value, Value, Value)> = sqlx::query_as(CONSENT)
        .bind(tenant)
        .bind(apply)
        .bind(install)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(|(egress, credentials, requires)| Consent {
        egress: egress
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|host| host.as_str().map(str::to_owned))
            .collect(),
        credentials: credentials
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                Some((
                    entry.get("key")?.as_str()?.to_owned(),
                    entry.get("type")?.as_str()?.to_owned(),
                ))
            })
            .collect(),
        requires: requires
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| Some((entry.get("port")?.as_str()?.to_owned(), entry.get("version")?.as_u64()?)))
            .collect(),
    }))
}
