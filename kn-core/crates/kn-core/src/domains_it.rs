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
async fn removal_releases_then_deletes(pool: PgPoolOptions, connect: PgConnectOptions) {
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

// Kn-dev spec p9/10 R2, R5, R6, R8, R11–R14, R36, R37: the check, the job and the takeover over a
// loopback resolver. The bodies live in `crate::authz_it::domain_jobs`.

#[sqlx::test(migrations = false)]
async fn pending_rows_are_checked_on_schedule(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::pending_rows_are_checked_on_schedule(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_old_pending_row_expires(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::an_old_pending_row_expires(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_job_runs_one_tenant_tx_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::the_job_runs_one_tenant_tx_per_tenant(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn missing_proof_lapses_after_the_grace(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::missing_proof_lapses_after_the_grace(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn dns_errors_never_lapse(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::dns_errors_never_lapse(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_lapse_releases_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::a_lapse_releases_first(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_lapsed_row_returns_through_the_claim(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::a_lapsed_row_returns_through_the_claim(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_old_lapsed_row_expires(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::an_old_lapsed_row_expires(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_host_that_becomes_reserved_lapses(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::a_host_that_becomes_reserved_lapses(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn takeover_needs_a_confirming_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::takeover_needs_a_confirming_check(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_holders_proof_seen_again_clears_the_contender(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::the_holders_proof_seen_again_clears_the_contender(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn takeover_lapses_the_loser_in_its_own_tenant_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::takeover_lapses_the_loser_in_its_own_tenant_tx(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn status_is_reconciled_with_custom_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::status_is_reconciled_with_custom_host(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn concurrent_verifies_leave_one_holder(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::concurrent_verifies_leave_one_holder(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn only_the_history_size_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::only_the_history_size_is_kept(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn scheduled_checks_never_throttle_a_person(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::scheduled_checks_never_throttle_a_person(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn adds_per_day_count_deletes_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::adds_per_day_count_deletes_too(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_move_updates_custom_host_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::a_move_updates_custom_host_first(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_crash_between_release_and_delete_is_reconciled(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::a_crash_between_release_and_delete_is_reconciled(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn every_transition_audits_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::every_transition_audits_once(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn taken_over_is_audited_to_the_loser_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::taken_over_is_audited_to_the_loser_only(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_suspended_tenant_orders_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::a_suspended_tenant_orders_nothing(pool, connect).await;
}

// R37: a sandbox's decommission. The body lives beside the sandbox fixtures.

#[sqlx::test(migrations = false)]
async fn decommission_releases_and_deletes_before_nodes(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::sandboxes::decommission_releases_and_deletes_before_nodes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_activation_and_the_sweep_order_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::an_activation_and_the_sweep_order_once(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_turn_overtaken_by_another_orders_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::a_turn_overtaken_by_another_orders_nothing(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_worker_orders_for_an_activation(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::certificates::a_worker_orders_for_an_activation(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn activation_queues_the_certificate_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::domain_jobs::activation_queues_the_certificate_order(pool, connect).await;
}
