//! `kn-observability migrate` (kn-dev spec p5/17 C28): no schema of its own; its one step
//! [`SEED_MODULE`] registers this build's module version, as kn-notify's does (spec p4/07 C27).
use kn_db::migrate::Step;
use std::sync::Arc;

/// The split command named by readiness failures.
pub const MIGRATE_COMMAND: &str = "kn-observability migrate";
/// The step that registers kn-observability's own module version.
pub const SEED_MODULE: &str = "seed-module";

/// The migrate steps: [`seed_step`] alone.
pub fn steps() -> Vec<Step> {
    vec![seed_step()]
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
