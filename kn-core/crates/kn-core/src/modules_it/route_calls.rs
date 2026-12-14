//! Spec p4/06 C13–C17, C21: the route proxy's checks, the call, the answer, the limits; kn-dev
//! spec p5/01 C10, C13 and R2/R3: acting routes and their delegated tokens.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::module_installs::route_calls as cases;

#[sqlx::test(migrations = false)]
async fn checks_run_in_order_before_any_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::checks_run_in_order_before_any_call(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn caps_are_taken_before_the_read_and_the_body(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::caps_are_taken_before_the_read_and_the_body(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_declared_length_over_the_cap_is_413_before_reading(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_declared_length_over_the_cap_is_413_before_reading(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn buffered_bytes_past_the_budget_are_module_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::buffered_bytes_past_the_budget_are_module_busy(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_slow_body_is_408(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_slow_body_is_408(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_install_principal_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_service_principal_is_refused(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_app_principal_is_checked_for_the_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_app_principal_is_checked_for_the_permission(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_disable_committed_after_the_edge_matched_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_disable_committed_after_the_edge_matched_is_404(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn api_access_and_the_permission_are_checked_again(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::api_access_and_the_permission_are_checked_again(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn encoded_slashes_are_400(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::encoded_slashes_are_400(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn url_is_the_base_routes_rest_and_raw_query(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::url_is_the_base_routes_rest_and_raw_query(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn binary_body_is_sent_byte_for_byte(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::binary_body_is_sent_byte_for_byte(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_empty_answer_is_relayed_empty(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_empty_answer_is_relayed_empty(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn required_routes_forward_only_the_allowlist(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::required_routes_forward_only_the_allowlist(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn public_routes_forward_all_but_the_denylist(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::public_routes_forward_all_but_the_denylist(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn route_claim_url_and_client_only_on_public_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::route_claim_url_and_client_only_on_public_routes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn caller_only_on_required_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::caller_only_on_required_routes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn content_length_over_the_cap_is_502(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::content_length_over_the_cap_is_502(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_body_over_the_cap_is_cut(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_body_over_the_cap_is_cut(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_stream_passes_bytes_unbuffered(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_stream_passes_bytes_unbuffered(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_stream_needs_a_content_length_within_the_cap(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_stream_needs_a_content_length_within_the_cap(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_stream_aborts_when_short_or_idle(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_stream_aborts_when_short_or_idle(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn deadline_before_and_after_the_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::deadline_before_and_after_the_head(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn caps_answer_module_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::caps_answer_module_busy(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn public_calls_cannot_take_the_tenants_other_slots(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::public_calls_cannot_take_the_tenants_other_slots(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn unreachable_reasons(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::unreachable_reasons(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn no_error_names_the_module_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::no_error_names_the_module_address(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn metrics_carry_no_tenant_or_module_label(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::metrics_carry_no_tenant_or_module_label(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn metrics_record_each_calls_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::metrics_record_each_calls_values(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn spans_carry_no_query_body_or_header_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::spans_carry_no_query_body_or_header_value(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn no_token_on_ws(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::no_token_on_ws(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_open_breaker_refuses_before_any_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_open_breaker_refuses_before_any_call(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn an_acting_route_sends_the_delegated_token_not_the_principal_token(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    cases::an_acting_route_sends_the_delegated_token_not_the_principal_token(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn delegated_get_on_delegated_callers_carries_via_not_the_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::delegated_get_on_delegated_callers_carries_via_not_the_token(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn delegated_post_on_delegated_callers_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::delegated_post_on_delegated_callers_is_403(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn delegated_without_consent_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::delegated_without_consent_is_403(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_revoked_pat_source_is_401_before_any_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_revoked_pat_source_is_401_before_any_call(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_failed_delegation_is_503_and_nothing_is_sent(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_failed_delegation_is_503_and_nothing_is_sent(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_cache_is_keyed_by_install_caller_and_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_cache_is_keyed_by_install_caller_and_source(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_cache_drops_on_either_users_invalidation_and_on_the_source_marker(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    cases::the_cache_drops_on_either_users_invalidation_and_on_the_source_marker(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_cache_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_cache_is_bounded(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_pat_source_of_another_user_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_pat_source_of_another_user_is_401(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_cached_token_shorter_than_the_route_timeout_is_not_reused(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_cached_token_shorter_than_the_route_timeout_is_not_reused(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_delegated_token_is_redacted(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_delegated_token_is_redacted(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_pat_sse_stream_ends_on_its_pid_marker(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_pat_sse_stream_ends_on_its_pid_marker(pool, connect).await;
}

/// Kn-dev spec p8/07 C6.
#[sqlx::test(migrations = false)]
async fn an_app_source_with_rsrc_mints_a_delegated_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_app_source_with_rsrc_mints_a_delegated_token(pool, connect).await;
}

/// Kn-dev spec p8/07 C6.
#[sqlx::test(migrations = false)]
async fn an_app_source_without_rsrc_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_app_source_without_rsrc_is_403(pool, connect).await;
}

/// Kn-dev spec p8/07 C6.
#[sqlx::test(migrations = false)]
async fn rsrc_of_another_route_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::rsrc_of_another_route_is_403(pool, connect).await;
}

/// Kn-dev spec p8/07 C6.
#[sqlx::test(migrations = false)]
async fn an_app_source_on_an_unflagged_route_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::an_app_source_on_an_unflagged_route_is_403(pool, connect).await;
}

/// Kn-dev spec p8/07 C6.
#[sqlx::test(migrations = false)]
async fn the_grant_request_carries_the_resource(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_grant_request_carries_the_resource(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn caller_claim_names_the_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::caller_claim_names_the_binding(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_principal_route_sends_both_tokens_bound_by_ath_and_pth(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_principal_route_sends_both_tokens_bound_by_ath_and_pth(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn no_principal_token_without_the_declaration(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::no_principal_token_without_the_declaration(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn the_pair_is_cached_and_dropped_together(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::the_pair_is_cached_and_dropped_together(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_principal_token_too_short_for_the_route_is_not_sent(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_principal_token_too_short_for_the_route_is_not_sent(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_failed_principal_mint_is_503_and_nothing_is_sent(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_failed_principal_mint_is_503_and_nothing_is_sent(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_route_that_loses_principal_stops_carrying_it_with_a_cached_pair(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    cases::a_route_that_loses_principal_stops_carrying_it_with_a_cached_pair(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn kn_principal_token_is_reserved(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::kn_principal_token_is_reserved(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_module_answer_reflecting_a_token_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    cases::a_module_answer_reflecting_a_token_is_refused(pool, connect).await;
}
