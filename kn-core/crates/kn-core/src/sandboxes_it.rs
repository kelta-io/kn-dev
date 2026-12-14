//! Kn-dev spec p9/09 R33: a sandbox copy, under the name the spec's test map gives. The body
//! lives in `crate::authz_it::sandboxes`, beside the sandbox fixtures.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[sqlx::test(migrations = false)]
async fn a_copy_carries_no_node_bound_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::sandboxes::a_copy_carries_no_node_bound_row(pool, connect).await;
}
