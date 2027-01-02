//! `core.flow-runs.retention` (spec p3/04 C9; spec p3/03 C17): deletes final root runs (no
//! parent) that ended before their window, each with its descendant runs and, by cascade, every
//! step row of each. The window is the flow's `retentionDays` when set, in either direction from
//! `flows.log-retention.max-age-days`, else the setting; a run whose flow was deleted uses the
//! setting. A child run never goes without its root, a root with a run still open below it stays,
//! and a waiting run is not final. `matched` and `deleted` count root runs. The select goes through
//! `flow_run_finished`.

use super::{Keys, Log, Table};

/// The type's key.
pub const KEY: &str = "core.flow-runs.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "flows.log-retention.max-age-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "flows.log-retention.dry-run";

/// Final root runs that ended before their flow's window (the setting's cutoff `$2` when the flow
/// sets none or was deleted), with no run below them still open.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM r.finished_at) * 1000000)::bigint, r.id FROM flow_run r \
         LEFT JOIN flow f ON f.tenant_id = r.tenant_id AND f.id = r.flow_id \
         WHERE r.tenant_id = $1 AND r.finished_at IS NOT NULL AND r.parent_run_id IS NULL \
           AND r.status IN ('SUCCEEDED', 'FAILED', 'CANCELLED') \
           AND r.finished_at < CASE WHEN f.retention_days IS NULL \
                 THEN timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
                 ELSE now() - make_interval(days => f.retention_days) END \
           AND (r.finished_at, r.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
           AND NOT EXISTS (SELECT 1 FROM flow_run c \
                           WHERE c.tenant_id = r.tenant_id AND c.root_run_id = r.id AND c.finished_at IS NULL) \
         ORDER BY r.finished_at, r.id LIMIT $5"
    };
}

const TABLES: &[Table] = &[Table {
    name: "flow_run",
    select: select!(),
    select_locked: concat!(select!(), " FOR UPDATE OF r SKIP LOCKED"),
    // The roots and their trees; one row per root deleted.
    delete: "WITH gone AS (DELETE FROM flow_run WHERE tenant_id = $1 AND (id = ANY($2) OR root_run_id = ANY($2)) \
             RETURNING id) SELECT id FROM gone WHERE id = ANY($2)",
    extra: false,
}];

/// The flow run log.
#[derive(Clone, Copy, Debug, Default)]
pub struct FlowRuns;

impl Log for FlowRuns {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 60,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
