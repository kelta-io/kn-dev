//! Kn-dev spec p9/09 R25 (C11): the node facts core answers kn-identity, under the names the
//! spec's test map gives. The bodies live in `crate::authz_it::node_identity`.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::node_identity as cases;

#[sqlx::test(migrations = false)]
async fn lookup_answers_path_and_policy_per_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::lookup_answers_path_and_policy_per_assignment(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn policy_ignores_profile_and_user_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::policy_ignores_profile_and_user_values(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn sign_in_data_lists_active_domains_of_the_subtree(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::sign_in_data_lists_active_domains_of_the_subtree(pool, connect).await;
}
