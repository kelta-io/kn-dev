//! Migration-owned private schema/work queue provisioning. Serve checks these resources and
//! never creates them; one-shot jobs use Core's existing settings reader before Core serves HTTP.
use crate::{queue, settings::Values};
use kn_db::migrate::{Failures, Migrations, Step};
use kn_nats::{Nats, NatsOptions};
use std::{sync::Arc, time::Duration};
/// Split command named by readiness failures.
pub const MIGRATE_COMMAND: &str = "kn-notify migrate";
/// Job step inventory name, stable across both deployment topologies.
pub const PROVISION_STREAM: &str = "provision-notify-stream";
/// The step that registers kn-notify's own module version (kn-dev spec p4/07 C27).
pub const SEED_MODULE: &str = "seed-notify-module";
/// Private schema migration set, applied after Core's schema.
pub fn migrations() -> Migrations {
    crate::store::migrations()
}
/// Post-migration steps, a module's own in split and all-in-one: the work stream
/// ([`PROVISION_STREAM`]), then [`SEED_MODULE`]: kn-core's `module_seed::seeder_step` over this
/// build's version ([`crate::package`]), which runs spec p4/01 C22's checks, writes the package's
/// platform content (setting definitions, edge routes, platform records) and last the
/// `module_version` row (`origin: distribution`), each change with its config event through
/// core's outbox, and withdraws kn-notify's other distribution versions (an earlier core seeded
/// `1.0.0`). Its report goes to stdout as the loader's JSON lines.
pub fn steps(config: kn_config::Nats, binary: &'static str) -> Vec<Step> {
    vec![provision_step(config, binary), seed_step()]
}
/// [`SEED_MODULE`].
pub fn seed_step() -> Step {
    kn_core::module_seed::seeder_step(
        SEED_MODULE,
        Arc::new(|| Ok(vec![crate::package::seed_module()?])),
        Arc::new(print_line),
    )
}
/// One report line on stdout.
fn print_line(line: &str) {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
}
fn provision_step(config: kn_config::Nats, binary: &'static str) -> Step {
    Step::new(PROVISION_STREAM, move |db| {
        let config = config.clone();
        Box::pin(async move {
            let values = Values::of_registry(core_settings::layers::job_registry(db).await);
            provision(&config, binary, values.stream_bytes())
                .await
                .map_err(failure)
        })
    })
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
    /// C27: `seed-notify-module` registers this build's version (`origin: distribution`) with its
    /// files; a rerun changes nothing; serve's startup check passes only once it is stored.
    #[sqlx::test(migrations = false)]
    async fn registers_its_version_and_content(pool: PgPoolOptions, connect: PgConnectOptions) {
        let stack = crate::store::tests::setup(pool, connect).await;
        let sets = [kn_core::schema::migrations(), migrations()];
        let seed = [seed_step()];
        let module = crate::package::seed_module().unwrap();
        let behind = kn_core::module_seed::check_versions(&stack.db, &[module], MIGRATE_COMMAND)
            .await
            .unwrap_err()
            .to_string();
        assert!(behind.contains("run `kn-notify migrate`"), "{behind}");
        for _ in 0..2 {
            kn_db::migrate::run(
                &stack.tdb.database(),
                &sets,
                &seed,
                &kn_db::DbOptions::default(),
            )
            .await
            .unwrap();
        }
        let mut admin = stack.tdb.admin().await;
        let rows: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT version, origin, withdrawn FROM public.module_version WHERE module_id = 'kn-notify' ORDER BY version",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![(crate::package::version(), "distribution".to_owned(), false)]
        );
        let files: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM public.module_version_file f JOIN public.module_version v ON v.id = f.version_id WHERE v.module_id = 'kn-notify'",
        )
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert!(files >= 2, "{files}");
        serve_waits_for_its_version(&stack.db).await;
        stack.db.close().await;
    }

    /// C27: serve's startup task is done once this build's version is stored.
    async fn serve_waits_for_its_version(db: &kn_db::Db) {
        let module = crate::package::seed_module().unwrap();
        kn_core::module_seed::check_versions(db, &[module], MIGRATE_COMMAND)
            .await
            .unwrap();
    }
}
