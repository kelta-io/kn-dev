//! Kn-dev spec p9/09 R12, C12: node-bound rows and the config tree, under the names the spec's
//! test map gives. The bodies live in `crate::authz_it::config_export`.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::config_export as cases;

#[sqlx::test(migrations = false)]
async fn node_bound_rows_leave_the_config_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_bound_rows_leave_the_config_tree(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_node_with_a_provider_is_not_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_node_with_a_provider_is_not_deleted(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_node_bound_name_is_unique_across_config(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_node_bound_name_is_unique_across_config(pool, connect).await;
}
