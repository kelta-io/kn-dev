//! The spike's tables: one business collection (`orders`), the outbox and the job queue.

use std::time::Duration;

use kn_db::queue::{self, QueueOrder, QueueTable, VacuumTuning};
use kn_db::{
    BypassPolicy, CollectionDef, Db, DbOptions, FieldDef, FieldType, begin_platform,
    create_collection,
};

use crate::error::Result;

pub const PLATFORM_ROLE: &str = "kn_platform";
pub const OUTBOX: &str = "outbox";
pub const JOBS: &str = "job";
pub const DEFAULT_PARTITIONS: i16 = 16;

pub fn orders() -> CollectionDef {
    CollectionDef::new(
        "orders",
        vec![
            FieldDef::new("amount", FieldType::Long).expect("static field"),
            FieldDef::new("note", FieldType::String).expect("static field"),
            FieldDef::new("version", FieldType::Long).expect("static field"),
        ],
    )
    .expect("static collection")
}

pub fn outbox_table(partitions: i16) -> Result<QueueTable> {
    Ok(QueueTable::new(OUTBOX, QueueOrder::Partitioned { partitions })?)
}

pub fn jobs_table() -> Result<QueueTable> {
    Ok(QueueTable::new(JOBS, QueueOrder::Scheduled)?)
}

/// Connects as the app role with the platform role configured (relay, setup, verifier).
pub async fn connect(url: &str, max_connections: u32, app: &str) -> Result<Db> {
    Ok(Db::connect(
        url,
        DbOptions {
            max_connections,
            platform_role: Some(PLATFORM_ROLE.to_owned()),
            statement_timeout: Some(Duration::from_secs(10)),
            idle_in_transaction_timeout: Some(Duration::from_secs(15)),
            application_name: Some(app.to_owned()),
            ..DbOptions::default()
        },
    )
    .await?)
}

/// Creates (or, with `reset`, drops and recreates) the spike's tables.
pub async fn setup(db: &Db, partitions: i16, vacuum: VacuumTuning, reset: bool) -> Result<()> {
    let mut tx = begin_platform(db).await?;
    if reset {
        kn_db::queue::drop_queue(&mut tx, &outbox_table(partitions)?).await?;
        kn_db::queue::drop_queue(&mut tx, &jobs_table()?).await?;
        kn_db::drop_collection(&mut tx, &orders()).await?;
    }
    create_collection(&mut tx, &orders(), BypassPolicy::PlatformRole).await?;
    queue::create_queue(&mut tx, &outbox_table(partitions)?, vacuum).await?;
    queue::create_queue(&mut tx, &jobs_table()?, VacuumTuning::Queue { dead_rows: 1000 }).await?;
    tx.commit().await?;
    Ok(())
}
