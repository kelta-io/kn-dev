//! Kn-dev spec p9/10: custom domains, under the names the spec's test map gives. The bodies live
//! in `crate::authz_it::domains`, beside the harness they drive.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::domains as cases;

#[sqlx::test(migrations = false)]
async fn add_returns_the_proof(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::add_returns_the_proof(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn bad_hosts_are_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::bad_hosts_are_refused(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn one_row_per_host_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::one_row_per_host_per_tenant(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn server_attributes_are_read_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::server_attributes_are_read_only(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_node_with_a_domain_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_node_with_a_domain_is_kept(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_check_names_a_domain_and_is_throttled(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_check_names_a_domain_and_is_throttled(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_delete_releases_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_delete_releases_first(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_registry_lists_only_holders(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_registry_lists_only_holders(pool, connect).await;
}

// Kn-dev spec p9/10 R6, R15, R16: certificates. The bodies live in `crate::authz_it::certificates`.

#[sqlx::test(migrations = false)]
async fn the_keys_are_platform_credentials(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::the_keys_are_platform_credentials(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn one_account_under_concurrent_jobs(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::one_account_under_concurrent_jobs(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_order_of_an_old_generation_is_not_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::an_order_of_an_old_generation_is_not_stored(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_release_ends_the_open_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::a_release_ends_the_open_order(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_failed_order_backs_off(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::a_failed_order_backs_off(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn orders_respect_the_hourly_cap(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::orders_respect_the_hourly_cap(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_unconfigured_acme_issues_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::an_unconfigured_acme_issues_nothing(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn every_acme_call_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::every_acme_call_is_bounded(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn renews_in_the_ari_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::renews_in_the_ari_window(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn renews_before_the_threshold_without_ari(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::renews_before_the_threshold_without_ari(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_failed_renewal_keeps_the_old_certificate(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::a_failed_renewal_keeps_the_old_certificate(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn removal_deletes_the_key_and_enqueues_revocation(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::removal_deletes_the_key_and_enqueues_revocation(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn revocation_retries_then_audits_failure(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::revocation_retries_then_audits_failure(pool, connect).await;
}
