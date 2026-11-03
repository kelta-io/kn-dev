//! Migration-owned private schema/work queue provisioning. Serve checks these resources and
//! never creates them; one-shot jobs use Core's existing settings reader before Core serves HTTP.
use crate::{queue, settings::Values};
use kn_db::migrate::{Failures, Migrations, Step};
use kn_nats::{Nats, NatsOptions};
use std::time::Duration;
/// Split command named by readiness failures.
pub const MIGRATE_COMMAND: &str = "kn-notify migrate";
/// Job step inventory name, stable across both deployment topologies.
pub const PROVISION_STREAM: &str = "provision-notify-stream";
/// Private schema migration set, applied after Core's schema.
pub fn migrations() -> Migrations {
    crate::store::migrations()
}
/// Post-migration stream provisioning; a module owns its resources in split and all-in-one.
pub fn steps(config: kn_config::Nats, binary: &'static str) -> Vec<Step> {
    vec![Step::new(PROVISION_STREAM, move |db| {
        let config = config.clone();
        Box::pin(async move {
            let values = Values::of_registry(core_settings::layers::job_registry(db).await);
            provision(&config, binary, values.stream_bytes())
                .await
                .map_err(failure)
        })
    })]
}
fn failure(text: &'static str) -> Failures {
    let mut errors = Failures::new();
    errors.push(text.to_owned());
    errors
}
/// Bounded migration connection/provisioning/drain, with no raw broker URLs or replies in errors.
pub async fn provision(
    config: &kn_config::Nats,
    binary: &'static str,
    max_bytes: u64,
) -> Result<(), &'static str> {
    let nats = Nats::connect(config, binary, NatsOptions::default())
        .map_err(|_| "Notification broker connection unavailable")?;
    let result = match nats.wait_connected(Duration::from_secs(30)).await {
        Ok(()) => tokio::time::timeout(
            Duration::from_secs(30),
            queue::provision(nats.jetstream(), max_bytes),
        )
        .await
        .map_err(|_| "Notification stream provisioning timed out")
        .and_then(|result| {
            result.map_err(
                |_| "Notification stream configuration unavailable; existing work was not deleted",
            )
        }),
        Err(_) => Err("Notification broker connection timed out"),
    };
    // Drain even after an unsuccessful provision; a failed migration must not leave a live
    // reconnection task or a partially published operation behind.
    let drain = nats
        .drain(Duration::from_secs(5))
        .await
        .map_err(|_| "Notification broker drain failed");
    result?;
    drain
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kn_nats::testing::NatsServer;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    #[sqlx::test(migrations = false)]
    async fn job_provisions_idempotently_before_core_http_and_serve_check_writes_nothing(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let stack = crate::store::tests::setup(pool, connect).await;
        let server = NatsServer::start();
        let config = server.config();
        let sets = [kn_core::schema::migrations(), migrations()];
        let steps = steps(config.clone(), "kn-notify-test");
        kn_db::migrate::run(
            &stack.tdb.database(),
            &sets,
            &steps,
            &kn_db::DbOptions::default(),
        )
        .await
        .unwrap();
        kn_db::migrate::run(
            &stack.tdb.database(),
            &sets,
            &steps,
            &kn_db::DbOptions::default(),
        )
        .await
        .unwrap();
        let nats = Nats::connect(&config, "kn-notify-check", NatsOptions::default()).unwrap();
        nats.wait_connected(Duration::from_secs(30)).await.unwrap();
        let defaults = Values::of_registry(kn_settings::Registry::fallback(Vec::new()));
        queue::check(nats.jetstream(), defaults.stream_bytes())
            .await
            .unwrap();
        assert!(queue::check(nats.jetstream(), 1_048_576).await.is_err());
        let stream = nats.jetstream().get_stream(queue::NAME).await.unwrap();
        assert_eq!(
            stream.cached_info().config.max_bytes,
            268435456,
            "serve check did not alter job-owned configuration"
        );
        nats.drain(Duration::from_secs(5)).await.unwrap();
        stack.db.close().await;
    }
}
