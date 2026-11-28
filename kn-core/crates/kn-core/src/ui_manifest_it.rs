//! Integration tests of the UI manifest under the names kn-dev spec p5/17's test map gives (C22).
//! The bodies live with the platform module fixture (`crate::authz_it::platform_modules`).

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::platform_modules as platform;

#[sqlx::test(migrations = false)]
async fn platform_module_ships_no_ui_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    platform::platform_module_ships_no_ui_code(pool, connect).await;
}
