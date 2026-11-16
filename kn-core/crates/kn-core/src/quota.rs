//! Quotas and tiers as settings (kn-dev spec p2/06): the wiring lives in [`crate::settings`]
//! (the catalog's handler and load) and `service_on` (the quota stage, the usage report route);
//! this module holds the slice's integration tests and spec p2/18's one-time seed step.

#[cfg(test)]
mod it;

use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use core_outbox::Emitter;
use kn_db::Db;
use kn_db::migrate::{Failures, Step};
use kn_nats::EventContext;
use kn_outbox::{EventScope, Outbox};
use kn_settings::SETTING_PLATFORM_VALUES;
use serde_json::{Value, json};
use uuid::Uuid;

/// The step's name, also its `migrate_once_step` row.
pub const REMOVE_API_CALL_TIER_SEEDS: &str = "remove-api-call-tier-seeds";

/// The setting whose tier seeds leave (spec p2/18 → Seed change in kn-core).
const API_CALLS: &str = "quota.api-calls-per-day";

/// What slice 06 seeded, by tier code. Only a row still holding its literal is removed.
fn seeded_literals() -> [(&'static str, Value); 4] {
    [
        ("FREE", json!(10_000)),
        ("PROFESSIONAL", json!(100_000)),
        ("ENTERPRISE", json!(1_000_000)),
        ("UNLIMITED", Value::Null),
    ]
}

/// The one exception to slice 06's rule that `migrate` never updates seed content (spec p2/18 →
/// Seed change in kn-core): an install's four seeded tier values of `quota.api-calls-per-day`
/// would each outrank a platform `null`. It runs once: a kept row keeps its `SEEDED` provenance
/// and a settings write leaves that untouched, so a second pass could delete a value an operator
/// set back to a seed literal.
pub fn remove_api_call_tier_seeds_step() -> Step {
    Step::new(REMOVE_API_CALL_TIER_SEEDS, |db| {
        Box::pin(async move { remove_api_call_tier_seeds(db).await.map_err(failure) })
    })
}

fn failure(error: Box<dyn std::error::Error + Send + Sync>) -> Failures {
    let mut failures = Failures::new();
    failures.push(error.to_string());
    failures
}

pub(crate) async fn remove_api_call_tier_seeds(db: &Db) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let emitter = Emitter::new(Outbox::connect(db).await?, || None);
    let mut tx = db.begin_platform(REMOVE_API_CALL_TIER_SEEDS).await?;
    let claimed = sqlx::query("INSERT INTO migrate_once_step (id, name) VALUES ($1, $2) ON CONFLICT (name) DO NOTHING")
        .bind(Uuid::now_v7())
        .bind(REMOVE_API_CALL_TIER_SEEDS)
        .execute(tx.conn())
        .await?
        .rows_affected();
    if claimed == 0 {
        tx.rollback().await?;
        return Ok(());
    }
    let rows: Vec<(Uuid, String, Value, Uuid)> = sqlx::query_as(
        "SELECT v.id, t.code, v.value, p.id \
         FROM setting_platform_value v \
         JOIN tier t ON t.id = v.tier_id \
         JOIN package_platform_resource p \
           ON p.resource_type = $1 AND p.resource_id = v.id AND p.state = 'SEEDED' \
         WHERE v.scope = 'tier' AND v.key = $2",
    )
    .bind(SETTING_PLATFORM_VALUES)
    .bind(API_CALLS)
    .fetch_all(tx.conn())
    .await?;
    let literals = seeded_literals();
    let mut pending = Vec::new();
    for (value_id, code, value, provenance) in rows {
        let seeded = literals
            .iter()
            .any(|(tier, literal)| *tier == code && *literal == value);
        if !seeded {
            tracing::info!(tier = %code, key = API_CALLS, "kept a changed tier value");
            continue;
        }
        sqlx::query("DELETE FROM package_platform_resource WHERE id = $1")
            .bind(provenance)
            .execute(tx.conn())
            .await?;
        sqlx::query("DELETE FROM setting_platform_value WHERE id = $1")
            .bind(value_id)
            .execute(tx.conn())
            .await?;
        let changed = ConfigChanged {
            collection: SETTING_PLATFORM_VALUES.to_owned(),
            record_id: value_id,
            change: ConfigChange::Deleted,
            version: None,
            changed_fields: Vec::new(),
            parents: std::collections::BTreeMap::new(),
        };
        let context = EventContext::default();
        pending.push(emit_platform_config_changed(&emitter, &mut tx, EventScope::Platform, &context, changed).await?);
        tracing::info!(tier = %code, key = API_CALLS, "removed a seeded tier value");
    }
    emitter.outbox().commit_platform(tx, pending).await?;
    Ok(())
}
