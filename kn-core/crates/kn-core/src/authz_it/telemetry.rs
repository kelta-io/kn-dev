//! Kn-dev spec p5/17 C5 on the core process: an `/internal/**` call that names a tenant stamps
//! its handler's span only after its own check passed. The body is here; `telemetry_it` names it
//! as the spec's test map does.

use kn_telemetry::testing::Traced;

use super::*;

/// The exported tenant of each finished request span on `route`, in the order they ended.
fn tenants_on(traced: &Traced, route: &str) -> Vec<Option<String>> {
    traced
        .spans()
        .into_iter()
        .filter(|span| span.name == "http.request")
        .filter(|span| {
            span.attributes
                .iter()
                .any(|kv| kv.key.as_str() == "http.route" && kv.value.as_str() == route)
        })
        .map(|span| {
            span.attributes
                .iter()
                .find(|kv| kv.key.as_str() == kn_telemetry::tenant::ATTRIBUTE)
                .map(|kv| kv.value.to_string())
        })
        .collect()
}

/// No token, then an unknown tenant: neither span carries a tenant. The token and a routable
/// tenant: the span carries that tenant, and the other tenant's never.
pub(crate) async fn internal_call_naming_a_tenant_is_stamped_after_its_check(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let route = "/internal/principals/{tenantId}/{userId}";
    let path = |tenant: Uuid, user: Uuid| format!("/internal/principals/{tenant}/{user}");

    let (status, _) = h.internal(Method::GET, &path(h.a.uuid(), h.a.admin), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h
        .internal(Method::GET, &path(Uuid::now_v7(), h.a.admin), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = h
        .internal(Method::GET, &path(h.a.uuid(), h.a.admin), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let a = h.a.uuid().to_string();
    assert_eq!(tenants_on(&traced, route), vec![None, None, Some(a)]);
}
