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

// ---- Kn-dev spec p5/17 C20, C23: a distribution platform module's routes ----

use crate::authz_it::platform_modules as platform;

#[sqlx::test(migrations = false)]
async fn platform_module_routes_serve_every_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::platform_module_routes_serve_every_tenant(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn platform_module_route_call_is_native_with_its_claims(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::platform_module_route_call_is_native_with_its_claims(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn platform_module_route_checks_the_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::platform_module_route_checks_the_permission(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn no_native_address_is_not_deployed(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::no_native_address_is_not_deployed(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn platform_module_routes_wait_for_the_seed(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::platform_module_routes_wait_for_the_seed(pool, connect).await;
}
