//! Kn-dev spec p8/06 R9–R14: operation plans, under the names the spec's test map gives. The
//! bodies live in `crate::authz_it::operation_plans`, beside the harness they drive.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::operation_plans as cases;

#[sqlx::test(migrations = false)]
async fn create_stores_and_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::create_stores_and_changes_nothing(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn not_plannable_operation_is_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::not_plannable_operation_is_422(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn never_operation_is_not_plannable(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::never_operation_is_not_plannable(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_body_against_the_schema(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_body_against_the_schema(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn cross_tenant_plan_is_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::cross_tenant_plan_is_422(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn too_many_pending_is_429(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::too_many_pending_is_429(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn gate_counts_read_only_for_drafting(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::gate_counts_read_only_for_drafting(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn digest_is_canonical(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::digest_is_canonical(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_delegated_caller_reads_only_its_plans(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_delegated_caller_reads_only_its_plans(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn view_setup_session_reads_all(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::view_setup_session_reads_all(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn withdraw_only_pending(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::withdraw_only_pending(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn states_move_forward_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::states_move_forward_only(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn basis_required_for_config_and_module_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::basis_required_for_config_and_module_applies(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_success_is_applied_with_its_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_success_is_applied_with_its_outcome(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_failure_is_failed_never_pending(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_failure_is_failed_never_pending(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn mismatch_reasons(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::mismatch_reasons(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn expiry_runs_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::expiry_runs_per_tenant(pool, connect).await;
}

/// R12's reservations: the race and the abandoned reservation.
mod reservation {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::operation_plans as cases;

    #[sqlx::test(migrations = false)]
    async fn one_wins_a_race(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::one_wins_a_race(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn unknown_after_reservation_seconds(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::unknown_after_reservation_seconds(pool, connect).await;
    }
}

/// Kn-dev spec p9/06 R33.
#[sqlx::test(migrations = false)]
async fn another_binding_is_plan_mismatch(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::another_binding_is_plan_mismatch(pool, connect).await;
}

/// Kn-dev spec p9/06 R33.
#[sqlx::test(migrations = false)]
async fn node_binding_lists_only_own_plans(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_binding_lists_only_own_plans(pool, connect).await;
}
