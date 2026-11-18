//! Kn-dev spec p5/17 C21, C22: a distribution platform module's package content and UI reach
//! every tenant.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::platform_modules as platform;

#[sqlx::test(migrations = false)]
async fn package_ui_reaches_every_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::package_ui_reaches_every_tenant(pool, connect).await;
}
