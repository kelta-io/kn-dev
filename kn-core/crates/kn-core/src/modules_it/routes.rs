//! Spec p4/06 C5, C7: the routes contributor's rows and the served set.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::module_installs::routes as cases;

#[sqlx::test(migrations = false)]
async fn install_upgrade_uninstall_write_the_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::install_upgrade_uninstall_write_the_rows(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn disable_and_enable_write_no_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::disable_and_enable_write_no_rows(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn check_set_runs_in_the_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::check_set_runs_in_the_apply(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn rls_scopes_rows_to_their_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::rls_scopes_rows_to_their_tenant(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn served_set_is_active_installs_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::served_set_is_active_installs_only(pool, connect).await;
}
