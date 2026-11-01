//! JetStream streams, as the reference provisions them (`JetStreamInitializer`): add-if-absent,
//! file storage, a 2-minute duplicate window clamped to the max age.

use std::time::Duration;

use async_nats::jetstream::{self, stream};

use crate::error::{Error, Result};

pub const RECORDS_STREAM: &str = "KELTA_RECORDS";

/// The reference's stream table (subset this spike publishes to, plus config for parity).
pub fn reference_streams(duplicate_window: Duration) -> Vec<stream::Config> {
    let mk = |name: &str, subjects: &[&str], max_age: Duration| stream::Config {
        name: name.to_owned(),
        subjects: subjects.iter().map(|s| (*s).to_owned()).collect(),
        max_age,
        duplicate_window: duplicate_window.min(max_age),
        storage: stream::StorageType::File,
        ..Default::default()
    };
    vec![
        mk(RECORDS_STREAM, &["kelta.record.changed.>"], Duration::from_secs(24 * 3600)),
        mk(
            "KELTA_CONFIG",
            &["kelta.config.>", "kelta.cerbos.>", "kelta.worker.>", "kelta.data.>"],
            Duration::from_secs(7 * 24 * 3600),
        ),
    ]
}

/// Creates each stream that does not exist yet; `reset` deletes them first.
pub async fn ensure_streams(js: &jetstream::Context, configs: Vec<stream::Config>, reset: bool) -> Result<()> {
    for config in configs {
        if reset {
            let _ = js.delete_stream(&config.name).await;
        }
        js.get_or_create_stream(config).await.map_err(Error::nats)?;
    }
    Ok(())
}
