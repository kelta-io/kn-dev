//! Spec p4/06 C18–C20: event streams, sockets, and streams ending with what admitted them.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::module_installs::route_calls as cases;

#[sqlx::test(migrations = false)]
async fn sse_is_unbuffered(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::sse_is_unbuffered(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn sse_ends_at_idle_max_cexp_and_revocation(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::sse_ends_at_idle_max_cexp_and_revocation(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn ws_handshake_is_signed_without_a_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::ws_handshake_is_signed_without_a_token(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn ws_refuses_a_bad_module_handshake(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::ws_refuses_a_bad_module_handshake(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn ws_relays_and_passes_close_codes(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::ws_relays_and_passes_close_codes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn ws_message_over_the_cap_closes_1009(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::ws_message_over_the_cap_closes_1009(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn ws_ends_4001_at_cexp_and_on_revocation(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::ws_ends_4001_at_cexp_and_on_revocation(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn disable_ends_open_streams_within_2s(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::disable_ends_open_streams_within_2s(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_upgrade_that_drops_a_route_ends_its_streams(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_upgrade_that_drops_a_route_ends_its_streams(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn losing_the_permission_ends_the_stream(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::losing_the_permission_ends_the_stream(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_unroutable_tenant_ends_its_streams(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_unroutable_tenant_ends_its_streams(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn reloaded_rechecks_every_stream(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::reloaded_rechecks_every_stream(pool, connect).await;
}
