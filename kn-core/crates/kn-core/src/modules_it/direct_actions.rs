//! Kn-dev spec p5/16 C3–C5: direct module action calls, under the names the spec's test map
//! gives. The bodies live in `crate::authz_it::module_installs::direct_actions` (an install served
//! by the module stand-in) and `crate::authz_it::native_installs` (the native fixture).

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::module_installs::direct_actions as cases;

#[sqlx::test(migrations = false)]
async fn lists_only_callable_actions(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::lists_only_callable_actions(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_disabled_install_lists_none(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_disabled_install_lists_none(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn not_cached_across_calls(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::not_cached_across_calls(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn service_principal_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::service_principal_is_403(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn checks_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::checks_in_order(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn rate_is_first_and_per_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::rate_is_first_and_per_caller(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn unknown_and_non_direct_are_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::unknown_and_non_direct_are_404(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn without_permission_is_404_like_unknown(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::without_permission_is_404_like_unknown(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn inactive_install_is_409_only_to_a_permitted_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::inactive_install_is_409_only_to_a_permitted_caller(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn parameters_are_checked_before_the_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::parameters_are_checked_before_the_call(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_unreadable_record_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_unreadable_record_is_404(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn idempotency_key_keeps_the_call_id_per_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::idempotency_key_keeps_the_call_id_per_action(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn timeout_ms_bounds_the_deadline(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::timeout_ms_bounds_the_deadline(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn output_and_error_outcomes(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::output_and_error_outcomes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn timeout_is_504(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::timeout_is_504(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn call_is_audited_without_parameters(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::call_is_audited_without_parameters(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn breaker_counts_direct_failures(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::breaker_counts_direct_failures(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn native_install_is_called_natively(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::native_installs::direct_action_is_called_natively(pool, connect).await;
}
