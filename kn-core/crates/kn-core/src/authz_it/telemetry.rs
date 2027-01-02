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

/// Kn-dev spec p8/45 R36: a preview's span carries its tenant, and no value, sample or source of the
/// template is on any span, whether it renders or not.
pub(crate) async fn a_mail_preview_leaves_nothing_in_a_span(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let path = format!("/{}/api/message-template-previews", h.a.slug);
    for (value, expected) in [
        ("kept private", StatusCode::CREATED),
        ("kept private\n", StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let body = json!({"data": {"type": "message-template-previews", "attributes": {
            "template": {
                "subject": "Secretly {{ item }}",
                "variables": {"type": "object", "properties": {"item": {"type": "string"},
                    "sampled": {"type": "string", "examples": ["example kept"]}}},
                "body": {"blocks": [{"type": "paragraph", "content": [
                    {"type": "text", "text": "Written by hand "}, {"type": "variable", "name": "sampled"}]}]},
            },
            "values": {"item": value},
        }}});
        let (status, answer) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
        assert_eq!(status, expected, "{answer}");
    }
    let a = h.a.uuid().to_string();
    assert_eq!(
        tenants_on(&traced, "/{slug}/api/message-template-previews"),
        vec![Some(a.clone()), Some(a)]
    );
    for span in traced.spans() {
        let written = format!("{:?} {:?}", span.attributes, span.events);
        for private in ["kept private", "example kept", "Secretly", "Written by hand"] {
            assert!(!written.contains(private), "{}: {written}", span.name);
        }
    }
}
