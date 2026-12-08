//! The authority's background work (spec p2/18 → Durability and recovery; technical closure →
//! approved unknown-clock recovery): sample the clock with or without finite traffic, close and
//! drain on an unknown clock, fence expired contexts and collect what is proved safe.
//!
//! Every pass runs under `rate_authority FOR UPDATE`, so replicas of Core take turns.

use std::time::Duration;

use kn_db::{Db, PlatformTx};
use sqlx::FromRow;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::clock::{SAMPLE, Sample};
use super::ledger;

/// How often the clock is sampled.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// The label of the pass's `PlatformTx`: labelled infrastructure across tenants, as the relay.
pub const LABEL: &str = "rate-admission-recovery";
/// The most heads one scan batch reads (technical closure, step 5).
pub const SCAN_BATCH: i64 = 512;
/// The most fenced contexts or idle heads one pass collects.
const COLLECT_BATCH: i64 = 64;
/// The longest old dispatch: `5000 ms / (1 - rho)` at the edge's `rho` of 0.001, rounded up.
pub const DISPATCH_HORIZON_NS: i64 = 5_005_005_006;

/// The authority row.
#[derive(Clone, Debug, FromRow)]
struct Authority {
    id: Uuid,
    state: String,
    clock_epoch: Uuid,
    domain_id: String,
    boot_id: String,
    authority_term: i64,
    last_tick: i64,
    guest_open: bool,
    anchor_tick: Option<i64>,
    guest_anchor_tick: Option<i64>,
    drift_ppm: Option<i64>,
    scan_complete: bool,
    scan_ip_cursor: Option<String>,
    scan_tenant_cursor: Option<Uuid>,
    scan_key_cursor: Option<String>,
    heads_scanned: i64,
    member_horizon_ns: i64,
    guest_horizon_ns: i64,
    recovery_generation: Option<Uuid>,
}

/// What elapsed proves: `(tick - anchor) / (1 + rho)`, rounded down, in nanoseconds.
pub fn proved_elapsed(tick: i64, anchor: i64, drift_ppm: i64) -> Option<i64> {
    let elapsed = i128::from(tick.checked_sub(anchor)?);
    if elapsed < 0 {
        return None;
    }
    i64::try_from(elapsed * 1_000_000 / (1_000_000 + i128::from(drift_ppm))).ok()
}

/// Whether `horizon` has drained from `anchor` to `tick`.
fn drained(tick: i64, anchor: i64, drift_ppm: i64, horizon: i64) -> bool {
    proved_elapsed(tick, anchor, drift_ppm).is_some_and(|elapsed| elapsed >= horizon && elapsed >= DISPATCH_HORIZON_NS)
}

/// Runs passes until `cancel`. A pass that fails only delays the next one: closure is what a
/// failure leaves, and no failure reopens anything.
pub async fn run(db: Db, cancel: CancellationToken) {
    let mut interval = tokio::time::interval(SAMPLE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            _ = interval.tick() => {}
        }
        if let Err(error) = pass(&db).await {
            tracing::warn!(%error, "rate admission pass");
        }
    }
}

async fn sample(tx: &mut PlatformTx<'_>) -> Option<Sample> {
    // A savepoint would hide nothing: a missing provider is the same fault as a bad sample, and
    // the transaction it aborts is restarted by `fault`.
    sqlx::query_as::<_, Sample>(SAMPLE).fetch_one(tx.conn()).await.ok()
}

/// One pass.
pub async fn pass(db: &Db) -> Result<(), kn_db::DbError> {
    let mut tx = db.begin_platform(LABEL).await?;
    let authority: Option<Authority> = sqlx::query_as("SELECT * FROM rate_authority FOR UPDATE")
        .fetch_optional(tx.conn())
        .await?;
    let Some(authority) = authority else {
        return tx.rollback().await;
    };
    let Some(sample) = sample(&mut tx).await else {
        drop(tx);
        return fault(db, None).await;
    };
    let continues = sample.continues(
        &authority.domain_id,
        &authority.boot_id,
        authority.authority_term,
        authority.last_tick,
    );
    match (authority.state.as_str(), continues) {
        ("ACTIVE", true) => active(tx, &authority, sample.tick_ns).await,
        ("ACTIVE", false) | ("RECOVERING", false) if authority.anchor_tick.is_some() || authority.state == "ACTIVE" => {
            tx.rollback().await?;
            fault(db, Some(&sample)).await
        }
        _ if !sample.usable() => tx.rollback().await,
        _ => recovering(tx, authority, &sample).await,
    }
}

async fn active(mut tx: PlatformTx<'_>, authority: &Authority, tick: i64) -> Result<(), kn_db::DbError> {
    let open_guests = !authority.guest_open
        && authority.guest_anchor_tick.is_some_and(|anchor| {
            drained(
                tick,
                anchor,
                authority.drift_ppm.unwrap_or(0),
                authority.guest_horizon_ns,
            )
        });
    sqlx::query(
        "UPDATE rate_authority SET last_tick = $2, guest_open = guest_open OR $3, \
         guest_horizon_ns = CASE WHEN $3 THEN 0 ELSE guest_horizon_ns END, updated_at = now() WHERE id = $1",
    )
    .bind(authority.id)
    .bind(tick)
    .bind(open_guests)
    .execute(tx.conn())
    .await?;
    if open_guests {
        tracing::info!(generation = ?authority.recovery_generation, "rate admission guest stage ended");
    }
    sqlx::query(
        "UPDATE rate_context SET state = 'FENCED', updated_at = now() \
         WHERE state = 'LIVE' AND (expires_tick <= $1 OR clock_epoch <> $2)",
    )
    .bind(tick)
    .bind(authority.clock_epoch)
    .execute(tx.conn())
    .await?;
    collect(&mut tx, tick, authority).await?;
    tx.commit().await
}

/// Collects the realms and receipts of fenced contexts no admission still holds, and heads past
/// refill and idle. A tombstone stays, so a replay is refused; an undischarged guest head stays,
/// so Hg cannot shrink.
async fn collect(tx: &mut PlatformTx<'_>, tick: i64, authority: &Authority) -> Result<(), kn_db::DbError> {
    let fenced: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT c.id FROM rate_context c WHERE c.state = 'FENCED' \
         AND (EXISTS (SELECT 1 FROM rate_ip_realm r WHERE r.context_id = c.id) \
              OR EXISTS (SELECT 1 FROM rate_tenant_realm r WHERE r.context_id = c.id)) \
         ORDER BY c.id LIMIT $1",
    )
    .bind(COLLECT_BATCH)
    .fetch_all(tx.conn())
    .await?;
    let mut realms: Vec<String> = Vec::new();
    for (context,) in fenced {
        let free: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(1802400353, rate_guard_key($1))")
            .bind(context)
            .fetch_one(tx.conn())
            .await?;
        if !free {
            continue;
        }
        let ip: Vec<String> =
            sqlx::query_scalar("DELETE FROM rate_ip_realm WHERE context_id = $1 RETURNING context_id::text || ':ip'")
                .bind(context)
                .fetch_all(tx.conn())
                .await?;
        sqlx::query("DELETE FROM rate_tenant_receipt WHERE context_id = $1")
            .bind(context)
            .execute(tx.conn())
            .await?;
        let tenant: Vec<String> = sqlx::query_scalar(
            "DELETE FROM rate_tenant_realm WHERE context_id = $1 RETURNING context_id::text || ':' || tenant_id::text",
        )
        .bind(context)
        .fetch_all(tx.conn())
        .await?;
        realms.extend(ip);
        realms.extend(tenant);
    }
    release(tx, ledger::RECEIPT_SLOTS, &realms, ledger::WINDOW_SLOTS).await?;
    reclaim(tx).await?;
    let idle_ns: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT (v.value #>> '{}')::bigint FROM setting_platform_value v \
                          WHERE v.scope = 'platform' AND v.key = 'edge.rate-limit.idle-seconds'), \
                         (SELECT (d.default_value #>> '{}')::bigint FROM setting_definition d \
                          WHERE d.key = 'edge.rate-limit.idle-seconds'), 86400) * 1000000000",
    )
    .fetch_one(tx.conn())
    .await?;
    let limit = tick.saturating_sub(idle_ns);
    let mut heads: Vec<String> = sqlx::query_scalar(
        "DELETE FROM rate_ip_head WHERE id IN (SELECT id FROM rate_ip_head \
         WHERE clock_epoch <> $1 OR COALESCE(tat_ns, 0) <= $2 ORDER BY id LIMIT $3) RETURNING key_hash",
    )
    .bind(authority.clock_epoch)
    .bind(limit)
    .bind(COLLECT_BATCH)
    .fetch_all(tx.conn())
    .await?;
    let tenant_heads: Vec<String> = sqlx::query_scalar(
        "DELETE FROM rate_tenant_head WHERE id IN (SELECT id FROM rate_tenant_head \
         WHERE (clock_epoch <> $1 OR COALESCE(tat_ns, 0) <= $2) \
           AND ($4 OR key_kind NOT IN ('guest-calls', 'guest-records')) ORDER BY id LIMIT $3) RETURNING key_hash",
    )
    .bind(authority.clock_epoch)
    .bind(limit)
    .bind(COLLECT_BATCH)
    .bind(authority.guest_open)
    .fetch_all(tx.conn())
    .await?;
    heads.extend(tenant_heads);
    release(tx, ledger::HEADS, &heads, 1).await
}

/// Gives back the capacity of what this pass deleted (migration 0125's `rate_capacity_release`).
async fn release(tx: &mut PlatformTx<'_>, kind: &str, stripe_keys: &[String], each: i64) -> Result<(), kn_db::DbError> {
    if stripe_keys.is_empty() {
        return Ok(());
    }
    sqlx::query("SELECT rate_capacity_release($1, $2, $3)")
        .bind(kind)
        .bind(stripe_keys)
        .bind(each)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Reclaims tombstones (spec p2/18 → Ledger capacity): a fenced context whose realms and receipts
/// are collected, created through a retired internal credential. No create through that credential
/// commits again (`ledger::create_context`), so no replay of the old create can find the incarnation
/// missing, and an admission naming the context finds no context and debits nothing. A context of
/// the current credential, or of none recorded, stays.
async fn reclaim(tx: &mut PlatformTx<'_>) -> Result<(), kn_db::DbError> {
    let retired: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT c.id FROM rate_context c JOIN rate_credential_generation g \
           ON g.generation = c.credential_generation AND g.state = 'RETIRED' \
         WHERE c.state = 'FENCED' \
           AND NOT EXISTS (SELECT 1 FROM rate_ip_realm r WHERE r.context_id = c.id) \
           AND NOT EXISTS (SELECT 1 FROM rate_tenant_realm r WHERE r.context_id = c.id) \
           AND NOT EXISTS (SELECT 1 FROM rate_tenant_receipt r WHERE r.context_id = c.id) \
         ORDER BY c.id LIMIT $1",
    )
    .bind(COLLECT_BATCH)
    .fetch_all(tx.conn())
    .await?;
    for (context,) in retired {
        let free: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(1802400353, rate_guard_key($1))")
            .bind(context)
            .fetch_one(tx.conn())
            .await?;
        if free {
            sqlx::query("DELETE FROM rate_context WHERE id = $1 AND state = 'FENCED'")
                .bind(context)
                .execute(tx.conn())
                .await?;
        }
    }
    Ok(())
}

/// Closes on a clock that does not continue: every context is fenced under the exclusive guard,
/// the anchor clears, and a new generation starts. From `ACTIVE` the member horizon is measured
/// again, while Hg stays as a frozen bound whenever guests have not reopened.
async fn fault(db: &Db, sample: Option<&Sample>) -> Result<(), kn_db::DbError> {
    let mut tx = db.begin_platform(LABEL).await?;
    sqlx::query("SET LOCAL lock_timeout = '500ms'")
        .execute(tx.conn())
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(1802400353, 1)")
        .execute(tx.conn())
        .await?;
    let authority: Option<Authority> = sqlx::query_as("SELECT * FROM rate_authority FOR UPDATE")
        .fetch_optional(tx.conn())
        .await?;
    let Some(authority) = authority else {
        return tx.rollback().await;
    };
    if authority.state == "RECOVERING" && authority.anchor_tick.is_none() {
        return tx.rollback().await;
    }
    let from_active = authority.state == "ACTIVE";
    let generation = Uuid::now_v7();
    sqlx::query("UPDATE rate_context SET state = 'FENCED', updated_at = now() WHERE state = 'LIVE'")
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "UPDATE rate_authority SET state = 'RECOVERING', recovery_generation = $2, \
         recovery_reason = 'unknown-clock-continuity', anchor_tick = NULL, guest_anchor_tick = NULL, \
         guest_open = false, \
         scan_complete = CASE WHEN $3 THEN false ELSE scan_complete END, \
         scan_ip_cursor = CASE WHEN $3 THEN NULL ELSE scan_ip_cursor END, \
         scan_tenant_cursor = CASE WHEN $3 THEN NULL ELSE scan_tenant_cursor END, \
         scan_key_cursor = CASE WHEN $3 THEN NULL ELSE scan_key_cursor END, \
         heads_scanned = CASE WHEN $3 THEN 0 ELSE heads_scanned END, \
         member_horizon_ns = CASE WHEN $3 THEN 0 ELSE member_horizon_ns END, \
         guest_horizon_ns = CASE WHEN $3 AND $4 THEN 0 ELSE guest_horizon_ns END, \
         updated_at = now() WHERE id = $1",
    )
    .bind(authority.id)
    .bind(generation)
    .bind(from_active)
    .bind(authority.guest_open)
    .execute(tx.conn())
    .await?;
    tracing::warn!(
        %generation,
        old_epoch = %authority.clock_epoch,
        provider = sample.is_some(),
        "rate admission closed: unknown clock continuity"
    );
    tx.commit().await
}

/// One scan batch of the frozen ledger. The heads of the old epoch alone hold undischarged debt:
/// an older member head was discharged, and an older guest head is inside the retained Hg.
async fn scan(tx: &mut PlatformTx<'_>, authority: &mut Authority) -> Result<(), kn_db::DbError> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT key_hash, GREATEST(0, COALESCE(tat_ns, 0) - last_tick) FROM rate_ip_head \
         WHERE clock_epoch = $1 AND ($2::text IS NULL OR key_hash > $2) ORDER BY key_hash LIMIT $3",
    )
    .bind(authority.clock_epoch)
    .bind(authority.scan_ip_cursor.as_deref())
    .bind(SCAN_BATCH)
    .fetch_all(tx.conn())
    .await?;
    let ip_done = i64::try_from(rows.len()).unwrap_or(i64::MAX) < SCAN_BATCH;
    for (hash, debt) in rows {
        authority.member_horizon_ns = authority.member_horizon_ns.max(debt);
        authority.heads_scanned += 1;
        authority.scan_ip_cursor = Some(hash);
    }
    if !ip_done {
        return Ok(());
    }
    let rows: Vec<(Uuid, String, String, i64)> = sqlx::query_as(
        "SELECT tenant_id, key_hash, key_kind, GREATEST(0, COALESCE(tat_ns, 0) - last_tick) FROM rate_tenant_head \
         WHERE clock_epoch = $1 AND ($2::uuid IS NULL OR (tenant_id, key_hash) > ($2, $3)) \
         ORDER BY tenant_id, key_hash LIMIT $4",
    )
    .bind(authority.clock_epoch)
    .bind(authority.scan_tenant_cursor)
    .bind(authority.scan_key_cursor.as_deref().unwrap_or_default())
    .bind(SCAN_BATCH)
    .fetch_all(tx.conn())
    .await?;
    authority.scan_complete = i64::try_from(rows.len()).unwrap_or(i64::MAX) < SCAN_BATCH;
    for (tenant, hash, kind, debt) in rows {
        if matches!(kind.as_str(), "guest-calls" | "guest-records") {
            authority.guest_horizon_ns = authority.guest_horizon_ns.max(debt);
        } else {
            authority.member_horizon_ns = authority.member_horizon_ns.max(debt);
        }
        authority.heads_scanned += 1;
        authority.scan_tenant_cursor = Some(tenant);
        authority.scan_key_cursor = Some(hash);
    }
    Ok(())
}

async fn recovering(mut tx: PlatformTx<'_>, mut authority: Authority, sample: &Sample) -> Result<(), kn_db::DbError> {
    let tick = sample.tick_ns;
    let anchor = *authority.anchor_tick.get_or_insert(tick);
    authority.domain_id.clone_from(&sample.domain_id);
    authority.boot_id.clone_from(&sample.boot_id);
    authority.authority_term = sample.authority_term;
    authority.drift_ppm = Some(sample.drift_ppm);
    if !authority.scan_complete {
        scan(&mut tx, &mut authority).await?;
    }
    let exit = authority.scan_complete && drained(tick, anchor, sample.drift_ppm, authority.member_horizon_ns);
    let epoch = if exit { Uuid::now_v7() } else { authority.clock_epoch };
    sqlx::query(
        "UPDATE rate_authority SET state = $2, clock_epoch = $3, domain_id = $4, boot_id = $5, authority_term = $6, \
         last_tick = $7, anchor_tick = $8, guest_anchor_tick = $8, drift_ppm = $9, scan_complete = $10, \
         scan_ip_cursor = $11, scan_tenant_cursor = $12, scan_key_cursor = $13, heads_scanned = $14, \
         member_horizon_ns = $15, guest_horizon_ns = $16, updated_at = now() WHERE id = $1",
    )
    .bind(authority.id)
    .bind(if exit { "ACTIVE" } else { "RECOVERING" })
    .bind(epoch)
    .bind(&authority.domain_id)
    .bind(&authority.boot_id)
    .bind(authority.authority_term)
    .bind(tick)
    .bind(anchor)
    .bind(sample.drift_ppm)
    .bind(authority.scan_complete)
    .bind(authority.scan_ip_cursor.as_deref())
    .bind(authority.scan_tenant_cursor)
    .bind(authority.scan_key_cursor.as_deref())
    .bind(authority.heads_scanned)
    .bind(authority.member_horizon_ns)
    .bind(authority.guest_horizon_ns)
    .execute(tx.conn())
    .await?;
    if exit {
        tracing::info!(
            generation = ?authority.recovery_generation,
            heads = authority.heads_scanned,
            member_horizon_ns = authority.member_horizon_ns,
            guest_horizon_ns = authority.guest_horizon_ns,
            "rate admission reopened"
        );
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_counts_down_by_the_drift_bound() {
        assert_eq!(proved_elapsed(1_001_000, 0, 1000), Some(1_000_000));
        assert_eq!(proved_elapsed(5, 10, 0), None);
    }

    #[test]
    fn the_drain_needs_the_horizon_and_the_dispatch_bound() {
        assert!(!drained(1_000_000_000, 0, 0, 0));
        assert!(drained(DISPATCH_HORIZON_NS, 0, 0, 1));
        assert!(!drained(DISPATCH_HORIZON_NS, 0, 0, DISPATCH_HORIZON_NS + 1));
    }
}
