//! Operator-only entry point.

#[tokio::main]
async fn main() -> std::process::ExitCode {
    kn_migrate_from_kelta::cli().await
}
