//! Kn-dev spec p9/06 R56–R61: the audit log's node and the ancestor-read audit, under the names
//! the spec's test map gives. The bodies live in `crate::authz_it::ancestor_reads`, beside the
//! harness they drive. `flow_run_and_bulk_reads_count` comes with the slice's run and bulk
//! surfaces.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::ancestor_reads as cases;

/// R61.
#[sqlx::test(migrations = false)]
async fn file_read_audit_has_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::file_read_audit_has_the_node(pool, connect).await;
}

/// R57, R58.
mod ancestor_read {
    use super::*;

    #[sqlx::test(migrations = false)]
    async fn is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::ancestor_read_is_audited(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn down_and_up_ancestor_rows_do_not_count(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::down_and_up_ancestor_rows_do_not_count(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn include_counts(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::include_counts(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn node_list_is_capped(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::node_list_is_capped(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn closed_lane_fails_the_read(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::closed_lane_fails_the_read(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn member_limit_is_429(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::member_limit_is_429(pool, connect).await;
    }
}
