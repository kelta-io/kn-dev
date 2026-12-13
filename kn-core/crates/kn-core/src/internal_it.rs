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

/// Kn-dev spec p9/07 R22: kn-identity's read of an org node invitation, its delivery's receipt.
mod org_node_invitations {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    #[sqlx::test(migrations = false)]
    async fn answers_the_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
        crate::authz_it::node_admin::internal_org_node_invitation_read(pool, connect).await;
    }
}
