//! `core.quota-usage.retention` (spec p3/04 C13; spec p2/06): deletes `quota_usage` rows whose
//! period ended before `quota.retention.max-age-days` (at least 35). A period's length is its
//! quota's (`day`, or `month` for the keys [`QuotaUsage::new`] names; a key no quota defines any
//! more counts as a day). The current period of a key has not ended, so it is never selected.
//! Platform and tier scopes only: usage is the operator's evidence. The select goes through
//! `quota_usage_period`. Kn-dev spec p9/11 R26: the per-node rows of `org_node_period_usage` go by
//! the same rule, through `org_node_period_usage_period`.

use kn_settings::View;

use super::{Extra, Keys, Log, Table};

/// The type's key.
pub const KEY: &str = "core.quota-usage.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "quota.retention.max-age-days";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "quota.retention.dry-run";

/// Periods of `$table` that ended before the cutoff; `$6` the monthly keys.
macro_rules! select {
    ($table:literal) => {
        concat!("SELECT (extract(epoch FROM q.period_start) * 1000000)::bigint, q.id FROM ", $table, " q \
         WHERE q.tenant_id = $1 \
           AND q.period_start < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (q.period_start, q.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
           AND q.period_start + CASE WHEN q.key = ANY($6::text[]) THEN interval '1 month' ELSE interval '1 day' END \
               <= timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND q.period_start + CASE WHEN q.key = ANY($6::text[]) THEN interval '1 month' ELSE interval '1 day' END \
               <= now() \
         ORDER BY q.period_start, q.id LIMIT $5")
    };
}

const TABLES: &[Table] = &[
    Table {
        name: "quota_usage",
        select: select!("quota_usage"),
        select_locked: concat!(select!("quota_usage"), " FOR UPDATE OF q SKIP LOCKED"),
        delete: "DELETE FROM quota_usage WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
        extra: true,
    },
    Table {
        name: "org_node_period_usage",
        select: select!("org_node_period_usage"),
        select_locked: concat!(select!("org_node_period_usage"), " FOR UPDATE OF q SKIP LOCKED"),
        delete: "DELETE FROM org_node_period_usage WHERE tenant_id = $1 AND id = ANY($2) RETURNING id",
        extra: true,
    },
];

/// Ended quota periods.
#[derive(Clone, Debug, Default)]
pub struct QuotaUsage {
    monthly: Vec<String>,
}

impl QuotaUsage {
    /// The log, where `monthly` are the quota keys whose period is a month.
    pub fn new(monthly: Vec<String>) -> Self {
        Self { monthly }
    }
}

impl Log for QuotaUsage {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 400,
            max_age_min: 35,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }

    fn extra(&self, _view: &View) -> Extra {
        Extra::Texts(self.monthly.clone())
    }
}
