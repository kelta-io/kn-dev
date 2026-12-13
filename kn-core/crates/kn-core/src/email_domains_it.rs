//! Kn-dev spec p9/09: verified email domains, under the names the spec's test map gives. The
//! bodies live in `crate::authz_it::email_domains`, beside the harness they drive.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::email_domains as cases;

/// R10: nothing in the email domains' code opens a `PlatformTx`: an email domain is unique per
/// tenant only, and every write is in the tenant's own transaction.
#[test]
fn no_platform_table_is_written() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("email_domains.rs")];
    for entry in std::fs::read_dir(root.join("email_domains")).unwrap() {
        files.push(entry.unwrap().path());
    }
    assert!(files.len() >= 6, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for word in ["PlatformTx", "begin_platform", "custom_host", "Tx::Platform"] {
            let code: String = text
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!code.contains(word), "{} names {word}", file.display());
        }
    }
}

#[sqlx::test(migrations = false)]
async fn max_email_domains_refuses_at_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::max_email_domains_refuses_at_the_limit(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn adds_per_day_count_deletes_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::adds_per_day_count_deletes_too(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_job_checks_both_collections(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_job_checks_both_collections(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn missing_proof_lapses_after_the_grace(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::missing_proof_lapses_after_the_grace(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn two_tenants_are_both_active(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::two_tenants_are_both_active(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn every_transition_audits_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::every_transition_audits_once(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn decommission_deletes_before_nodes(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::decommission_deletes_before_nodes(pool, connect).await;
}
