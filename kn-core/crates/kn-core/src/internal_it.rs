//! Integration tests of core's internal routes under the names the specs' test maps give. The
//! bodies live with the install fixture (`crate::authz_it::module_installs::route_calls`).

#![allow(clippy::unwrap_used)]

/// Kn-dev spec p8/07 C11: kn-identity's read of a tenant's OAuth resource routes.
mod oauth_resources {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::module_installs::route_calls as cases;

    #[sqlx::test(migrations = false)]
    async fn answers_an_active_flagged_route(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::answers_an_active_flagged_route(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn unflagged_or_disabled_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::unflagged_or_disabled_is_404(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn caller_holds_follows_the_route_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::caller_holds_follows_the_route_permission(pool, connect).await;
    }
}

/// Kn-dev spec p9/08 R21: `GET /internal/settings/effective/{tenantId}`, the effective values at
/// a node. The bodies live with the node settings fixture (`crate::authz_it::node_settings`).
mod settings {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::node_settings as cases;

    #[sqlx::test(migrations = false)]
    async fn effective_at_a_node(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::effective_at_a_node(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn an_unknown_node_answers_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::effective_at_an_unknown_node(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn refuses_more_than_twenty_keys(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::effective_refuses_more_than_twenty_keys(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn refuses_a_key_without_the_org_node_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::effective_refuses_a_key_without_the_org_node_scope(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn reads_the_database_not_the_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::effective_reads_the_database_not_the_snapshot(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn combine_folds_the_path(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::effective_and_preview_combine(pool, connect).await;
    }
}

/// Kn-dev spec p9/08 R14: the sign-in data at a node.
mod sign_in {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::node_settings as cases;

    #[sqlx::test(migrations = false)]
    async fn resolves_at_the_node_without_profiles(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::sign_in_at_the_node(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn an_unknown_node_answers_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::sign_in_at_an_unknown_node(pool, connect).await;
    }
}

/// Kn-dev spec p9/08 R18: the template variants' brand at a node.
mod templates {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::node_settings as cases;

    #[sqlx::test(migrations = false)]
    async fn brand_at_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::template_brand_at_the_node(pool, connect).await;
    }
}

/// Kn-dev spec p9/10 R17, R18: kn-edge's challenge and certificate reads. The bodies live with the
/// certificate fixture (`crate::authz_it::certificates`).
mod custom_hosts {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::authz_it::certificates as cases;

    #[sqlx::test(migrations = false)]
    async fn the_challenge_is_served_while_open(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::the_challenge_is_served_while_open(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn an_old_generations_challenge_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::an_old_generations_challenge_is_404(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn certificate_needs_the_edges_system_call(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::certificate_needs_the_edges_system_call(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn certificate_is_no_store_and_never_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::certificate_is_no_store_and_never_logged(pool, connect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn certificate_read_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
        cases::certificate_read_is_audited(pool, connect).await;
    }
}

/// Kn-dev spec p9/07 R22: kn-identity's read of an org node invitation, its delivery's receipt.
mod org_node_invitations {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    #[sqlx::test(migrations = false)]
    async fn answers_the_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
        crate::authz_it::node_admin::internal_org_node_invitation_read(pool, connect).await;
    }
}
