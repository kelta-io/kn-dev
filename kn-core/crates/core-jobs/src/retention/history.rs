//! `core.history.retention` (spec p3/04 C11; spec p2/30): deletes config versions
//! (`record_version`, spec p1/03) and record versions (`data_record_version`, spec p2/30) created
//! before `history.retention.max-age-days`, and, when `history.retention.max-versions-per-record`
//! is above `0`, a record's versions beyond its newest that many. A record's newest version is
//! never deleted (spec p1/03 Q7), so `_history` always shows the current state. Each table has two
//! passes sharing its batches: by age, then by cap. The selects go through `record_version_by_time`
//! and `data_record_version_created`; the cap's subqueries through each table's
//! `(tenant_id, collection_id, record_id, version_number)` key. The cap pass reads every version
//! from the cutoff on: a cap is opt-in, and its bound is still the batches.

use core_metadata::store::Tx;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, TenantScope};
use kn_settings::{Settings, View};
use uuid::Uuid;

use super::{Extra, Held, Keys, Log, SweepError, Table};

/// The type's key.
pub const KEY: &str = "core.history.retention";
/// The window.
pub const MAX_AGE_KEY: &str = "history.retention.max-age-days";
/// The per-record cap; `0` is none.
pub const MAX_VERSIONS_KEY: &str = "history.retention.max-versions-per-record";
/// Dry-run.
pub const DRY_RUN_KEY: &str = "history.retention.dry-run";

/// The newest version of `v`'s record is newer than `v`.
macro_rules! not_newest {
    ($table:literal) => {
        concat!(
            " AND EXISTS (SELECT 1 FROM ",
            $table,
            " n WHERE n.tenant_id = v.tenant_id AND n.collection_id = v.collection_id \
               AND n.record_id = v.record_id AND n.version_number > v.version_number)"
        )
    };
}

/// A held record's versions stay (kn-dev spec p10/08 R33): `$7` the held record ids, `$8` the held
/// collections' ids.
/// The age pass (`$held` is the clause that keeps a held record's versions, kn-dev spec p10/08 R33:
/// the held record ids and the held collections' ids: `$6` and `$7` on the age pass, which takes no `$6` of its own, `$7` and `$8` on the cap pass; empty for the config table): versions of `$table` created before the cutoff, never a record's newest; the
/// cutoff bounds the index range.
macro_rules! by_age {
    ($table:literal, $held:literal) => {
        concat!(
            "SELECT (extract(epoch FROM v.created_at) * 1000000)::bigint, v.id FROM ",
            $table,
            " v WHERE v.tenant_id = $1 \
               AND v.created_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
               AND (v.created_at, v.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4)",
            not_newest!($table),
            $held,
            " ORDER BY v.created_at, v.id LIMIT $5"
        )
    };
}

/// The cap pass, when `$6` is above `0`: versions of `$table` from the cutoff on that are beyond
/// the newest `$6` of their record. The age pass took the older ones, so the two never count a
/// row twice. `$6 = 0` is a one-time filter: the pass reads nothing.
macro_rules! by_cap {
    ($table:literal, $held:literal) => {
        concat!(
            "SELECT (extract(epoch FROM v.created_at) * 1000000)::bigint, v.id FROM ",
            $table,
            " v WHERE v.tenant_id = $1 AND $6::integer > 0 \
               AND v.created_at >= timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
               AND (v.created_at, v.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
               AND v.version_number <= (SELECT max(m.version_number) FROM ",
            $table,
            " m WHERE m.tenant_id = v.tenant_id AND m.collection_id = v.collection_id \
                    AND m.record_id = v.record_id) - $6::integer",
            not_newest!($table),
            $held,
            " ORDER BY v.created_at, v.id LIMIT $5"
        )
    };
}

macro_rules! tables {
    ($table:literal, $age_held:literal, $cap_held:literal) => {
        [
            Table {
                name: $table,
                select: by_age!($table, $age_held),
                select_locked: concat!(by_age!($table, $age_held), " FOR UPDATE OF v SKIP LOCKED"),
                delete: concat!(
                    "DELETE FROM ",
                    $table,
                    " WHERE tenant_id = $1 AND id = ANY($2) RETURNING id"
                ),
                extra: false,
            },
            Table {
                name: $table,
                select: by_cap!($table, $cap_held),
                select_locked: concat!(by_cap!($table, $cap_held), " FOR UPDATE OF v SKIP LOCKED"),
                delete: concat!(
                    "DELETE FROM ",
                    $table,
                    " WHERE tenant_id = $1 AND id = ANY($2) RETURNING id"
                ),
                extra: true,
            },
        ]
    };
}

const TABLES: &[Table] = &{
    let [config_age, config_cap] = tables!("record_version", "", "");
    let [record_age, record_cap] = tables!(
        "data_record_version",
        " AND NOT (v.record_id = ANY($6::uuid[]) OR v.collection_id = ANY($7::uuid[]))",
        " AND NOT (v.record_id = ANY($7::uuid[]) OR v.collection_id = ANY($8::uuid[]))"
    );
    [config_age, config_cap, record_age, record_cap]
};

/// Config and record versions.
#[derive(Clone, Copy, Debug, Default)]
pub struct History;

impl Log for History {
    fn key(&self) -> &'static str {
        KEY
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: MAX_AGE_KEY,
            max_age_default: 365,
            max_age_min: 1,
            dry_run: Some(DRY_RUN_KEY),
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }

    fn extra(&self, view: &View) -> Extra {
        Extra::Int(i64::try_from(view.u64_or(MAX_VERSIONS_KEY, 0).min(100_000)).unwrap_or(0))
    }

    /// The versions a legal hold keeps (kn-dev spec p10/08 R33): the held records and collections.
    fn held<'a>(
        &'a self,
        db: &'a Db,
        settings: &'a Settings,
        tenant: &'a TenantScope,
    ) -> BoxFuture<'a, Result<Option<Held>, SweepError>> {
        async move {
            let mut tx = db
                .begin_tenant(tenant, kn_db::NodeBinding::root("core-jobs:retention"))
                .await?;
            let set = core_metadata::erasure::held_set(&mut Tx::Tenant(&mut tx), settings)
                .await
                .map_err(|e| SweepError::Finish(e.to_string()))?;
            let collections: Vec<Uuid> = if set.collections.is_empty() {
                Vec::new()
            } else {
                sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = ANY($2)")
                    .bind(tenant.id().as_uuid())
                    .bind(&set.collections)
                    .fetch_all(tx.conn())
                    .await?
            };
            tx.commit().await?;
            Ok(Some(Held {
                records: set.records,
                collections,
            }))
        }
        .boxed()
    }
}
