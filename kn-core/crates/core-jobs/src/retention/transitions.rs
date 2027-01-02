//! `core.lifecycles.retention` (kn-dev spec p10/01 R27): deletes `record_transition` rows created
//! longer ago than `lifecycles.transition-retention-days`. The seeded window is `0`, which keeps
//! them: [`Log::keeps`] answers true and a run does nothing. A delete publishes no event and
//! writes no version; a transition record is never rewritten, so retention is the only deleter.
//! The select goes through `record_transition_age`.

use kn_settings::View;

use super::{Keys, Log, Table};

/// The type's key.
pub const KEY: &str = "core.lifecycles.retention";
/// The window, in days; `0` keeps every row.
pub const MAX_AGE_KEY: &str = "lifecycles.transition-retention-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "lifecycles.transition-retention.dry-run";

/// Transition records created before the cutoff.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM r.created_at) * 1000000)::bigint, r.id \
         FROM record_transition r \
         WHERE r.tenant_id = $1 \
           AND r.created_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (r.created_at, r.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY r.created_at, r.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "record_transition",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF r SKIP LOCKED"),
    delete: "DELETE FROM record_transition WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
    extra: false,
}];

/// Old stage-history rows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Transitions;

impl Log for Transitions {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 0,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }

    fn keeps(&self, view: &View) -> bool {
        view.u64_or(MAX_AGE_KEY, 0) == 0
    }
}
