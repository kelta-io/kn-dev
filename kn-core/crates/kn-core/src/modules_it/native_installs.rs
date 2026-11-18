//! Kn-dev spec p5/14 C1, C2, C10: an installed tenant-tier native version (the generic fixture
//! `testing::tenant_native_module`), under the names the spec's test map gives. The bodies live in
//! `crate::authz_it::native_installs`.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::native_installs as cases;

#[sqlx::test(migrations = false)]
async fn installs_with_no_notice(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::installs_with_no_notice(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn active_at_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::active_at_apply(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn no_health_probe(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::no_health_probe(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_withdrawn_installed_version_keeps_serving(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_withdrawn_installed_version_keeps_serving(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_newer_version_reaches_an_install_only_by_upgrade(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_newer_version_reaches_an_install_only_by_upgrade(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn route_call_reaches_the_native_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::route_call_reaches_the_native_address(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn acting_route_carries_the_delegated_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::acting_route_carries_the_delegated_token(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn not_deployed_is_502(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::not_deployed_is_502(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_delegated_bearer_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_delegated_bearer_is_403(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn without_kn_mcp_use_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::without_kn_mcp_use_is_403(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_uninstalled_install_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_uninstalled_install_is_404(pool, connect).await;
}
