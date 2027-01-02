//! `core.atomic.idempotency.retention` (kn-dev spec p10/02 R19): deletes `idempotency_key` rows
//! created longer ago than `atomic.idempotency-ttl-hours` (default 24, at most 168), with their
//! stored answers. The window is in hours ([`Unit::Hours`]); its minimum, an hour, is the shortest
//! life a key has. A request never replays a row past its window whether or not this job has run
//! (the key row is replaced then), so the sweep only bounds the table. No table holds a foreign
//! key to a row. The select goes through `idempotency_key_created`.

use super::{Keys, Log, Table, Unit};

/// The type's key.
pub const KEY: &str = "core.atomic.idempotency.retention";
/// The window, in hours.
pub const MAX_AGE_KEY: &str = "atomic.idempotency-ttl-hours";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "atomic.idempotency-retention.dry-run";

/// Keys created before the cutoff.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM k.created_at) * 1000000)::bigint, k.id \
         FROM idempotency_key k \
         WHERE k.tenant_id = $1 \
           AND k.created_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (k.created_at, k.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY k.created_at, k.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "idempotency_key",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF k SKIP LOCKED"),
    delete: "DELETE FROM idempotency_key WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
    extra: false,
}];

/// Expired atomic-request idempotency keys.
#[derive(Clone, Copy, Debug, Default)]
pub struct Idempotency;

impl Log for Idempotency {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 24,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn unit(&self) -> Unit {
        Unit::Hours
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
