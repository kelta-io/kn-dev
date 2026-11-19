//! kn-identity's schema writer (spec p1/02): the `identity` schema's migrations (history table
//! `_kn_migrations_identity`) and one step that provisions its KV buckets (spec 05 C15: a
//! module's streams are provisioned by its own migrate job). `kn migrate` runs both after
//! core's; `kn-identity migrate` runs them alone in a split install, after `kn-core migrate`.
//! `serve` never migrates: it checks the schema and the buckets and logs this command when
//! either is behind.

use std::process::ExitCode;
use std::time::Duration;

use kn_config::{DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap};
use kn_db::DbOptions;
use kn_db::migrate::{Failures, Migrations, Step};
use kn_nats::{Nats, NatsOptions};

use crate::config::VARS;
use crate::settings::Values;
use crate::store::kv::{self, Bucket};

/// The repo name of the migration set.
pub const REPO: &str = "identity";

/// The command a schema that is behind names in the split topology.
pub const MIGRATE_COMMAND: &str = "kn-identity migrate";

/// The step that creates or updates the KV buckets.
pub const PROVISION_BUCKETS: &str = "provision-identity-buckets";

const NATS_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const NATS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// The `identity` schema's migrations.
pub fn migrations() -> Migrations {
    Migrations::new(REPO, sqlx::migrate!("./migrations"))
}

/// The steps after the migrations, run by `binary`.
pub fn steps(nats: kn_config::Nats, binary: &'static str) -> Vec<Step> {
    vec![provision_buckets(nats, binary)]
}

/// Creates or updates the four buckets. Each bucket's `max_bytes` is the platform value of
/// `identity.stream.<slug>.max-bytes` (spec p1/09a §9 item 2): migrate runs before core serves the
/// settings API, so the step reads core's settings tables with core's job reader
/// (`core_settings::layers::job_registry`, the reader of core's own `provision-streams`), and a
/// key core does not hold answers the package default ([`Values::of_registry`]). A changed value
/// applies at the next migrate run.
pub fn provision_buckets(nats: kn_config::Nats, binary: &'static str) -> Step {
    Step::new(PROVISION_BUCKETS, move |db| {
        let nats = nats.clone();
        Box::pin(async move {
            let values = Values::of_registry(core_settings::layers::job_registry(db).await);
            provision_all(&nats, binary, |bucket| max_bytes(&values, bucket), values.delivery())
                .await
                .map_err(|e| failure(&e))
        })
    })
}

/// `bucket`'s `max_bytes` in `values`: `identity.stream.<slug>.max-bytes`.
pub fn max_bytes(values: &Values, bucket: Bucket) -> u64 {
    values.get::<u64>(&bucket.max_bytes_key())
}

/// `bucket`'s package default, for tests that provision without core's tables.
#[cfg(test)]
pub(crate) fn default_max_bytes(bucket: Bucket) -> u64 {
    max_bytes(
        &Values::of_registry(kn_settings::Registry::fallback(Vec::new())),
        bucket,
    )
}

/// Connects, provisions the buckets with `max_bytes` each, drains.
pub async fn provision(
    nats: &kn_config::Nats,
    binary: &'static str,
    max_bytes: impl Fn(Bucket) -> u64,
) -> Result<(), String> {
    let defaults = Values::of_registry(kn_settings::Registry::fallback(Vec::new()));
    provision_all(nats, binary, max_bytes, defaults.delivery()).await
}

async fn provision_all(
    nats: &kn_config::Nats,
    binary: &'static str,
    max_bytes: impl Fn(Bucket) -> u64,
    delivery: crate::settings::Delivery,
) -> Result<(), String> {
    let connection = Nats::connect(nats, binary, NatsOptions::default()).map_err(|e| e.to_string())?;
    connection
        .wait_connected(NATS_CONNECT_TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    let mut result = kv::provision(connection.jetstream(), max_bytes).await;
    // KN_REVOCATIONS, kn-nats's declaration (spec p1/09b X4): kn-identity's relay writes it and
    // serve is not ready without it. Provisioning is idempotent and the values are fixed in
    // code, so core's migrate and this one may both run it.
    if result.is_ok() {
        result = kn_nats::buckets::provision(&connection, &[kn_nats::buckets::KN_REVOCATIONS])
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    if result.is_ok() {
        result = crate::delivery::queue::provision(
            connection.jetstream(),
            u64::try_from(delivery.stream_max_bytes).map_err(|_| "invalid identity work queue bounds".to_owned())?,
        )
        .await
        .map_err(|e| e.to_string());
    }
    if result.is_ok() {
        result = crate::delivery::quarantine::provision(
            connection.jetstream(),
            delivery.quarantine_max_bytes,
            delivery.max_request_bytes,
        )
        .await
        .map_err(|e| e.to_string());
    }
    if let Err(error) = connection.drain(NATS_DRAIN_TIMEOUT).await {
        tracing::warn!(%error, "NATS drain failed");
    }
    result?;
    for bucket in Bucket::ALL {
        tracing::info!(bucket = bucket.name(), "bucket provisioned");
    }
    Ok(())
}

fn failure(error: &str) -> Failures {
    let mut failures = Failures::new();
    failures.push(error.to_owned());
    failures
}

/// `kn-identity migrate`: reads only the `DATABASE_*` and `NATS_*` values, and accepts the
/// variables of [`VARS`] next to them (one env file serves `serve` and `migrate`).
pub fn main() -> ExitCode {
    let nats = match NatsBootstrap::from_env() {
        Ok(bootstrap) => bootstrap.nats,
        Err(nats_errors) => {
            if let Err(database_errors) = DatabaseBootstrap::from_env_with(&[VARS]) {
                for line in database_errors.to_string().lines() {
                    eprintln!("config error: {line}");
                }
            }
            for line in nats_errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    kn_db::migrate::main_with_declared(
        crate::BUILD.name,
        crate::BUILD.version,
        vec![migrations()],
        steps(nats, crate::BUILD.name),
        Box::new(|_| Box::pin(async { DbOptions::default() })),
        &[VARS],
    )
}

#[cfg(test)]
mod tests {
    use kn_settings::Registry;
    use serde_json::json;

    use super::*;

    /// Spec p1/09a §9 item 2: a bucket's `max_bytes` is the platform value core holds, else the
    /// package default; a core registry without kn-identity's definitions answers the defaults.
    #[test]
    fn bucket_sizes_are_the_platform_values() {
        let without = Values::of_registry(Registry::fallback(Vec::new()));
        assert_eq!(max_bytes(&without, Bucket::Pending), 67_108_864);
        assert_eq!(max_bytes(&without, Bucket::Codes), 67_108_864);
        assert_eq!(max_bytes(&without, Bucket::Tickets), 67_108_864);
        assert_eq!(max_bytes(&without, Bucket::Challenges), 67_108_864);
        assert_eq!(max_bytes(&without, Bucket::Sessions), 268_435_456);
        let key = Bucket::Codes.max_bytes_key();
        let set = crate::settings::tests::values_with(&[(key.as_str(), json!(1_048_576))]);
        assert_eq!(max_bytes(&set, Bucket::Codes), 1_048_576);
        assert_eq!(max_bytes(&set, Bucket::Sessions), 268_435_456);
    }
}
