//! Kn-dev spec p9/09 R16, R17: provisioning at a node, under the names the spec's test map
//! gives. The bodies live in `crate::authz_it::node_federation`, beside the harness they drive.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::node_federation as cases;

#[sqlx::test(migrations = false)]
async fn node_create_places_at_the_domain_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_create_places_at_the_domain_node(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn node_create_refuses_an_unverified_domain(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_create_refuses_an_unverified_domain(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn node_create_refuses_a_profile_above_the_ceiling(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_create_refuses_a_profile_above_the_ceiling(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn no_profile_creates_pending_without_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::no_profile_creates_pending_without_assignment(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn node_reapply_writes_only_the_domain_node_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_reapply_writes_only_the_domain_node_assignment(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn node_reapply_judges_the_ceiling(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_reapply_judges_the_ceiling(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn node_reapply_creates_no_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_reapply_creates_no_assignment(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn node_reapply_skips_attributes_of_people_outside(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::node_reapply_skips_attributes_of_people_outside(pool, connect).await;
}
