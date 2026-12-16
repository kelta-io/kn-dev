//! `core.analytics.index` (kn-dev spec p10/17 R20): the cursor index of a table over
//! `analytics.index.sync-rows` rows is not built by the apply (the DDL session is one transaction,
//! and `CREATE INDEX CONCURRENTLY` cannot run in one). The apply leaves the declaration
//! `applying`; this job builds each index concurrently, outside any transaction and without
//! blocking writers, then applies the declaration again (the index is ready, so it is no longer
//! deferred) and so returns it to `active` or `deprecated`.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_analytics::apply::{self, Item};
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, NodeBinding, TenantScope};
use kn_settings::Settings;
use serde_json::json;

/// The job type.
pub const INDEX_TYPE: &str = "core.analytics.index";

/// The handler.
pub(crate) struct Index {
    db: Db,
    settings: Settings,
    registry: Arc<core_model::SystemCollectionRegistry>,
}

impl Index {
    pub(crate) fn new(db: Db, settings: Settings, registry: Arc<core_model::SystemCollectionRegistry>) -> Arc<Self> {
        Arc::new(Self { db, settings, registry })
    }

    async fn run_tenant(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("analytics index: {e}"));
        let limits = apply::limits(&self.settings, tenant.id())
            .await
            .map_err(|e| transient(&e))?;
        let none = TypeOutput {
            output: json!({"indexed": 0, "completed": 0}),
            dry_run: Some(true),
        };
        if !limits.enabled {
            return Ok(none);
        }
        let label = NodeBinding::root("kn-core:analytics/index");
        let lock = crate::settings::ddl_lock_timeout(&self.settings).get();

        // The declarations the apply deferred, and the tables they still need.
        let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
        let waiting: Vec<Item> = apply::published_items(&mut tx)
            .await
            .map_err(|e| transient(&e))?
            .into_iter()
            .filter(|i| i.status == "applying")
            .collect();
        let mut work: Vec<(Item, BTreeSet<String>)> = Vec::new();
        for item in waiting {
            let previous = apply::previous_contract(&mut tx, &item.name, item.version)
                .await
                .map_err(|e| transient(&e))?;
            match apply::plan_item(&mut tx, &self.registry, &item, &limits, previous.as_ref()).await {
                Ok((_, planned)) => {
                    let tables = planned
                        .views
                        .iter()
                        .filter(|v| !v.public)
                        .map(|v| v.table.clone())
                        .collect();
                    work.push((item, tables));
                }
                Err(_) => tracing::warn!(declaration = %item.name, "analytics index: the declaration no longer plans"),
            }
        }
        tx.rollback().await.map_err(|e| transient(&e))?;
        if work.is_empty() {
            return Ok(none);
        }

        // Each index once, concurrently built, in no transaction.
        let tables: BTreeSet<String> = work.iter().flat_map(|(_, tables)| tables.iter().cloned()).collect();
        for table in &tables {
            self.db
                .build_analytics_cursor_index(tenant, table)
                .await
                .map_err(|e| transient(&e))?;
        }

        // The declarations render again, now that nothing defers.
        let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
        let mut completed = 0_u64;
        for (mut item, _) in work {
            item.status = apply::resting_status(&item).to_owned();
            apply::apply(&mut tx, &self.registry, lock, &limits, &item, None)
                .await
                .map_err(|e| transient(&e))?;
            completed += 1;
        }
        tx.commit().await.map_err(|e| transient(&e))?;
        Ok(TypeOutput {
            output: json!({"indexed": tables.len(), "completed": completed}),
            dry_run: Some(false),
        })
    }
}

impl TypeHandler for Index {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.run_tenant(run.tenant).await }.boxed()
    }
}
