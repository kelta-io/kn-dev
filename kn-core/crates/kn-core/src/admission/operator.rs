//! `kn rate-admission check|install|clear` (spec p2/18 §7): one-shot operator infrastructure
//! like `migrate`, on `DATABASE_*` alone. A platform or tier write runs in a `PlatformTx` labelled
//! [`LABEL`], a tenant write in that tenant's `TenantTx`. Each has `NULL` audit stamps, one
//! `security` log line and a `ConfigChanged` through the outbox in the same transaction.

use std::io::Write;

use core_events::{ConfigChange, ConfigChanged, emit_config_changed, emit_platform_config_changed};
use core_outbox::Emitter;
use core_settings::TenantScopes;
use kn_db::{Db, TenantId};
use kn_nats::EventContext;
use kn_outbox::{EventScope, Outbox};
use kn_rate::policy::{
    API_CALLS_PER_DAY, AUTHORITY_INSTALLED, GUEST_CALLS_PER_DAY, GUEST_RECORDS_PER_DAY, IP_PATH_BUDGETS,
    LOGIN_PAGE_PER_MINUTE, PAT_LOOKUP_PER_MINUTE, USER_SHARE,
};
use kn_service::BoxError;
use kn_settings::{SETTING_PLATFORM_VALUES, SETTING_VALUES};
use serde_json::{Value, json};
use uuid::Uuid;

use super::clock::{SAMPLE, Sample};
use super::ledger::MAX_TOMBSTONES;

/// The label of every operator `PlatformTx`.
pub const LABEL: &str = "rate-admission-operator";

/// Each budget and the scopes it has beside the platform.
const BUDGETS: [(&str, bool, bool); 7] = [
    (API_CALLS_PER_DAY, true, true),
    (USER_SHARE, false, true),
    (IP_PATH_BUDGETS, false, false),
    (LOGIN_PAGE_PER_MINUTE, false, false),
    (PAT_LOOKUP_PER_MINUTE, false, false),
    (GUEST_CALLS_PER_DAY, false, true),
    (GUEST_RECORDS_PER_DAY, false, true),
];

/// Where `clear` writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClearScope {
    /// The platform value.
    Platform,
    /// One tier, by code.
    Tier(String),
    /// One tenant.
    Tenant(Uuid),
}

/// How a command ended: the process exits with this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// `0`.
    Ok,
    /// `1`.
    Failed,
    /// `2`: nothing was written.
    Refused,
}

async fn provider(db: &Db) -> Option<Sample> {
    let mut tx = db.begin_platform_read(LABEL).await.ok()?;
    let sample = sqlx::query_as::<_, Sample>(SAMPLE).fetch_one(tx.conn()).await.ok();
    drop(tx);
    sample.filter(Sample::usable)
}

async fn platform_value(db: &Db, key: &str) -> Result<Option<Value>, BoxError> {
    let mut tx = db.begin_platform_read(LABEL).await?;
    let value = sqlx::query_scalar("SELECT value FROM setting_platform_value WHERE scope = 'platform' AND key = $1")
        .bind(key)
        .fetch_optional(tx.conn())
        .await?;
    tx.rollback().await?;
    Ok(value)
}

/// The stored values of `key` below the platform, as `(where, value)`.
async fn narrower(db: &Db, key: &str) -> Result<Vec<(String, Value)>, BoxError> {
    let mut tx = db.begin_platform_read(LABEL).await?;
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "SELECT 'tier ' || t.code, v.value FROM setting_platform_value v JOIN tier t ON t.id = v.tier_id \
         WHERE v.scope = 'tier' AND v.key = $1 \
         UNION ALL SELECT 'tenant ' || v.tenant_id, v.value FROM setting_value v WHERE v.key = $1 \
         ORDER BY 1",
    )
    .bind(key)
    .fetch_all(tx.conn())
    .await?;
    tx.rollback().await?;
    Ok(rows)
}

fn finite(value: &Value) -> bool {
    !value.is_null() && value.as_array().is_none_or(|rules| !rules.is_empty())
}

/// `check`: read-only. Exits `0` only when a finite path would be served; its listings never
/// change the exit code.
pub async fn check(db: &Db, out: &mut impl Write) -> Result<Exit, BoxError> {
    let mut healthy = true;
    let mut tx = db.begin_platform_read(LABEL).await?;
    let marker: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rate_install_marker)")
        .fetch_one(tx.conn())
        .await?;
    let authority: Option<String> = sqlx::query_scalar("SELECT state FROM rate_authority")
        .fetch_optional(tx.conn())
        .await?;
    let contexts: i64 = sqlx::query_scalar("SELECT count(*) FROM rate_context")
        .fetch_one(tx.conn())
        .await?;
    let lone: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT tenant_id, count(*) FROM setting_value WHERE key = ANY($1) AND value <> 'null'::jsonb \
         GROUP BY tenant_id HAVING count(*) = 1 ORDER BY tenant_id",
    )
    .bind(vec![GUEST_CALLS_PER_DAY.to_owned(), GUEST_RECORDS_PER_DAY.to_owned()])
    .fetch_all(tx.conn())
    .await?;
    tx.rollback().await?;

    if provider(db).await.is_none() {
        writeln!(out, "clock provider: missing or unhealthy")?;
        healthy = false;
    }
    match authority.as_deref() {
        Some("ACTIVE") => {}
        Some(state) => {
            writeln!(out, "authority: {state}")?;
            healthy = false;
        }
        None if marker => {
            writeln!(out, "authority: lost, the install marker stands")?;
            healthy = false;
        }
        None => {
            writeln!(out, "authority: not installed")?;
            healthy = false;
        }
    }
    if platform_value(db, AUTHORITY_INSTALLED).await? != Some(json!(true)) {
        writeln!(out, "{AUTHORITY_INSTALLED}: not true")?;
        healthy = false;
    }

    let mut any_budget = false;
    for (key, _, _) in BUDGETS {
        let stored = platform_value(db, key).await?;
        if let Some(value) = stored.filter(finite) {
            any_budget = true;
            writeln!(out, "finite: {key} at platform = {value}")?;
        }
        for (place, value) in narrower(db, key).await? {
            if value.is_null() {
                writeln!(out, "stored null: {key} at {place} outranks a platform value")?;
            } else {
                any_budget = any_budget || key != USER_SHARE;
                writeln!(out, "finite: {key} at {place} = {value}")?;
            }
        }
    }
    if any_budget && !healthy {
        writeln!(
            out,
            "the finite values above answer 503 until the authority serves them"
        )?;
    }
    let share_set = platform_value(db, USER_SHARE)
        .await?
        .is_some_and(|value| !value.is_null());
    let limit_set = platform_value(db, API_CALLS_PER_DAY)
        .await?
        .is_some_and(|value| !value.is_null())
        || narrower(db, API_CALLS_PER_DAY)
            .await?
            .iter()
            .any(|(_, value)| !value.is_null());
    if share_set && !limit_set {
        writeln!(out, "inert: {USER_SHARE} is finite with no finite {API_CALLS_PER_DAY}")?;
    }
    for (tenant, _) in lone {
        writeln!(out, "closed to guests: tenant {tenant} has one guest budget set")?;
    }
    if contexts.saturating_mul(5) >= MAX_TOMBSTONES.saturating_mul(4) {
        writeln!(out, "tombstones: {contexts} of {MAX_TOMBSTONES}")?;
    }
    Ok(if healthy { Exit::Ok } else { Exit::Failed })
}

/// Upserts one platform value with `NULL` stamps and enqueues its `ConfigChanged`.
async fn write_platform(
    emitter: &Emitter,
    tx: &mut kn_db::PlatformTx<'_>,
    tier: Option<Uuid>,
    key: &str,
    value: &Value,
) -> Result<kn_outbox::PendingReceipt, BoxError> {
    let scope = if tier.is_some() { "tier" } else { "platform" };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now()) \
         ON CONFLICT (scope, tier_id, key) DO UPDATE \
         SET value = EXCLUDED.value, updated_at = now(), updated_by = NULL RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(scope)
    .bind(tier)
    .bind(key)
    .bind(value)
    .fetch_one(tx.conn())
    .await?;
    let changed = ConfigChanged {
        collection: SETTING_PLATFORM_VALUES.to_owned(),
        record_id: id,
        change: ConfigChange::Updated,
        version: None,
        changed_fields: vec!["value".to_owned()],
        parents: std::collections::BTreeMap::new(),
    };
    Ok(emit_platform_config_changed(emitter, tx, EventScope::Platform, &EventContext::default(), changed).await?)
}

/// `install`: the first ledger generation, or a rerun on a whole state.
pub async fn install(db: &Db, out: &mut impl Write) -> Result<Exit, BoxError> {
    let Some(sample) = provider(db).await else {
        writeln!(out, "refused: the clock provider is missing or unhealthy")?;
        return Ok(Exit::Failed);
    };
    let emitter = Emitter::new(Outbox::connect(db).await?, || None);
    let mut tx = db.begin_platform(LABEL).await?;
    let authority: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rate_authority)")
        .fetch_one(tx.conn())
        .await?;
    if !authority {
        let history: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM rate_install_marker) OR EXISTS (SELECT 1 FROM rate_ip_head) \
             OR EXISTS (SELECT 1 FROM rate_tenant_head)",
        )
        .fetch_one(tx.conn())
        .await?;
        if history {
            tx.rollback().await?;
            writeln!(
                out,
                "refused: lost history: no authority row, and a marker or ledger head exists"
            )?;
            return Ok(Exit::Failed);
        }
        sqlx::query("INSERT INTO rate_install_marker (id) VALUES ($1)")
            .bind(Uuid::now_v7())
            .execute(tx.conn())
            .await?;
        sqlx::query(
            "INSERT INTO rate_authority (id, ledger_generation, state, clock_epoch, domain_id, boot_id, \
             authority_term, last_tick, drift_ppm) VALUES ($1, $2, 'ACTIVE', $3, $4, $5, $6, $7, $8)",
        )
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .bind(&sample.domain_id)
        .bind(&sample.boot_id)
        .bind(sample.authority_term)
        .bind(sample.tick_ns)
        .bind(sample.drift_ppm)
        .execute(tx.conn())
        .await?;
        tracing::info!(target: "security", "rate authority installed by the database credential's holder");
    }
    let stored: Option<Value> =
        sqlx::query_scalar("SELECT value FROM setting_platform_value WHERE scope = 'platform' AND key = $1")
            .bind(AUTHORITY_INSTALLED)
            .fetch_optional(tx.conn())
            .await?;
    let mut pending = Vec::new();
    if stored != Some(json!(true)) {
        pending.push(write_platform(&emitter, &mut tx, None, AUTHORITY_INSTALLED, &json!(true)).await?);
    }
    emitter.outbox().commit_platform(tx, pending).await?;
    Ok(Exit::Ok)
}

fn cleared(key: &str) -> Value {
    if key == IP_PATH_BUDGETS { json!([]) } else { Value::Null }
}

/// `clear`: writes `null` (`[]` for the rule list) at one scope, then names what still limits.
pub async fn clear(
    db: &Db,
    tenants: &dyn TenantScopes,
    key: &str,
    scope: &ClearScope,
    out: &mut impl Write,
) -> Result<Exit, BoxError> {
    let Some((_, has_tier, has_tenant)) = BUDGETS.iter().find(|(name, _, _)| *name == key) else {
        writeln!(out, "refused: {key} is not a budget")?;
        return Ok(Exit::Refused);
    };
    let guest = matches!(key, GUEST_CALLS_PER_DAY | GUEST_RECORDS_PER_DAY);
    let fits = match scope {
        ClearScope::Platform => !guest,
        ClearScope::Tier(_) => *has_tier,
        ClearScope::Tenant(_) => *has_tenant,
    };
    if !fits {
        writeln!(out, "refused: {key} has no such scope")?;
        return Ok(Exit::Refused);
    }
    let value = cleared(key);
    let emitter = Emitter::new(Outbox::connect(db).await?, || None);
    match scope {
        ClearScope::Platform => {
            let mut tx = db.begin_platform(LABEL).await?;
            let pending = write_platform(&emitter, &mut tx, None, key, &value).await?;
            emitter.outbox().commit_platform(tx, vec![pending]).await?;
        }
        ClearScope::Tier(code) => {
            let mut tx = db.begin_platform(LABEL).await?;
            let tier: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tier WHERE code = $1")
                .bind(code)
                .fetch_optional(tx.conn())
                .await?;
            let Some(tier) = tier else {
                tx.rollback().await?;
                writeln!(out, "refused: no tier {code}")?;
                return Ok(Exit::Refused);
            };
            let pending = write_platform(&emitter, &mut tx, Some(tier), key, &value).await?;
            emitter.outbox().commit_platform(tx, vec![pending]).await?;
        }
        ClearScope::Tenant(tenant) => {
            let id = TenantId::from_uuid(*tenant).map_err(|_| "not a tenant id")?;
            let Some(tenant_scope) = tenants.scope(id).await? else {
                writeln!(out, "refused: no tenant {tenant}")?;
                return Ok(Exit::Refused);
            };
            let mut tx = db.begin_tenant(&tenant_scope).await?;
            let record: Uuid = sqlx::query_scalar(
                "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
                 VALUES ($1, $2, 'tenant', $3, $4, now()) \
                 ON CONFLICT (tenant_id, scope, profile_id, user_id, key) DO UPDATE \
                 SET value = EXCLUDED.value, updated_at = now(), updated_by = NULL RETURNING id",
            )
            .bind(Uuid::now_v7())
            .bind(*tenant)
            .bind(key)
            .bind(&value)
            .fetch_one(tx.conn())
            .await?;
            let changed = ConfigChanged {
                collection: SETTING_VALUES.to_owned(),
                record_id: record,
                change: ConfigChange::Updated,
                version: None,
                changed_fields: vec!["value".to_owned()],
                parents: std::collections::BTreeMap::new(),
            };
            let pending = emit_config_changed(&emitter, &mut tx, &EventContext::default(), changed).await?;
            emitter.outbox().commit(tx, vec![pending]).await?;
        }
    }
    tracing::info!(target: "security", key, ?scope, "rate budget cleared by the database credential's holder");
    let mut open = Vec::new();
    if matches!(scope, ClearScope::Platform | ClearScope::Tier(_)) {
        for (place, stored) in narrower(db, key).await? {
            let below_tier = matches!(scope, ClearScope::Tier(_)) && !place.starts_with("tenant ");
            if finite(&stored) && !below_tier {
                open.push(format!("{key} at {place} = {stored}"));
            }
        }
    }
    for line in &open {
        writeln!(out, "still finite: {line}")?;
    }
    Ok(if open.is_empty() { Exit::Ok } else { Exit::Failed })
}
