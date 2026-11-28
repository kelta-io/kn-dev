//! `kn-files migrate` (kn-dev spec p6/04 C1): the schema `files` ([`migrations`]), the durable
//! consumer of record deletes ([`PROVISION_CONSUMER`], C11), then [`SEED_MODULE`], which
//! registers this build's module version as kn-notify's step does (spec p4/07 C27), then
//! kn-core's `retire-module-ui` (kn-dev spec p4/16 C7, C8): kn-files' migrate is the last of every
//! topology's (`kn migrate`'s steps, the split stacks' one-shots), so every seeder has registered
//! its version and installed its package before module UI placements are rewritten. `serve`
//! creates none of them.
use kn_db::migrate::{Failures, Migrations, Step};
use kn_nats::{Nats, NatsOptions};
use std::sync::Arc;
use std::time::Duration;

/// The split command named by readiness failures.
pub const MIGRATE_COMMAND: &str = "kn-files migrate";
/// The step that creates the durable consumer `kn-files-record-deletes`.
pub const PROVISION_CONSUMER: &str = "provision-files-consumer";
/// The step that registers kn-files' own module version.
pub const SEED_MODULE: &str = "seed-files-module";

/// The schema `files`, applied after core's (history `_kn_migrations_files`).
pub fn migrations() -> Migrations {
    Migrations::new("files", sqlx::migrate!("./migrations"))
}

/// The migrate steps: [`PROVISION_CONSUMER`], then [`SEED_MODULE`], then kn-core's
/// [`kn_core::migrate::RETIRE_MODULE_UI`].
pub fn steps(nats: kn_config::Nats, binary: &'static str) -> Vec<Step> {
    vec![
        consumer_step(nats, binary),
        seed_step(),
        kn_core::migrate::retire_module_ui_step(Arc::new(print_line)),
    ]
}

/// [`SEED_MODULE`]: kn-core's `module_seed::seeder_step` over this build's version
/// ([`crate::package::seed_module`]): spec p4/01 C22's checks, the package's platform content,
/// then the `module_version` row (`origin: distribution`), each change with its config event.
pub fn seed_step() -> Step {
    kn_core::module_seed::seeder_step(
        SEED_MODULE,
        Arc::new(|| Ok(vec![crate::package::seed_module()?])),
        Arc::new(print_line),
    )
}

fn print_line(line: &str) {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
}

fn consumer_step(config: kn_config::Nats, binary: &'static str) -> Step {
    Step::new(PROVISION_CONSUMER, move |_db| {
        let config = config.clone();
        Box::pin(async move {
            provision(&config, binary).await.map_err(|text| {
                let mut errors = Failures::new();
                errors.push(text.to_owned());
                errors
            })
        })
    })
}

/// Creates (or updates) the durable consumer of C11 on `KELTA_RECORDS`, which core's migrate
/// provisions first. Bounded: 30 s to connect, 30 s to provision, 5 s to drain.
///
/// # Errors
/// A static line: no broker URL or reply in it.
pub async fn provision(config: &kn_config::Nats, binary: &'static str) -> Result<(), &'static str> {
    let nats = Nats::connect(config, binary, NatsOptions::default())
        .map_err(|_| "kn-files: broker connection unavailable")?;
    let result = match nats.wait_connected(Duration::from_secs(30)).await {
        Ok(()) => tokio::time::timeout(Duration::from_secs(30), crate::consumer::durable(&nats))
            .await
            .map_err(|_| "kn-files: consumer provisioning timed out")
            .and_then(|result| {
                result.map_err(|_| "kn-files: the consumer kn-files-record-deletes could not be provisioned on KELTA_RECORDS (run core's migrate first)")
            }),
        Err(_) => Err("kn-files: broker connection timed out"),
    };
    let drain = nats
        .drain(Duration::from_secs(5))
        .await
        .map_err(|_| "kn-files: broker drain failed");
    result?;
    drain
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    /// C1: the version kn-files registers is the one it serves, and it passes core's seed checks.
    #[test]
    fn registers_its_version() {
        let seed = crate::package::seed_module().unwrap_or_else(|problems| panic!("{problems:?}"));
        assert_eq!(seed.id, crate::package::MODULE_ID);
        assert_eq!(crate::package::version(), env!("CARGO_PKG_VERSION"));
        let nats = kn_config::Nats {
            servers: Vec::new(),
            credentials_file: None,
        };
        let names: Vec<&str> = super::steps(nats, "t")
            .iter()
            .map(kn_db::migrate::Step::name)
            .collect();
        assert_eq!(
            names,
            [
                super::PROVISION_CONSUMER,
                super::SEED_MODULE,
                kn_core::migrate::RETIRE_MODULE_UI
            ]
        );
    }
}
