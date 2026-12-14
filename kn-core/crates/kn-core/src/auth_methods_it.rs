//! Kn-dev spec p9/09 R13, R24: sign-in methods and nodes, under the names the spec's test map
//! gives. The bodies live in `crate::authz_it::node_federation`.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::node_federation as cases;

#[sqlx::test(migrations = false)]
async fn the_lockout_guard_ignores_node_bound_methods(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_lockout_guard_ignores_node_bound_methods(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_method_a_node_value_names_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_method_a_node_value_names_is_in_use(pool, connect).await;
}
