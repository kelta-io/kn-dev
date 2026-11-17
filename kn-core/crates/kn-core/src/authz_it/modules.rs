//! Spec p4/02 (service principals and signed calls) on the core process as `serve` wires it: what
//! a module's service principal cannot do, whatever its grants (C18).

use super::apply_prereqs::{PAT, SERVICE, with_amr};
use super::*;

const CONSENT: &str = "config.apply.destructive-by-pat";
const NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";
/// An app's user token (kn-dev spec p5/08 C17).
const APP: &str = "app";

fn setting(key: &str, value: Value) -> Value {
    json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": key, "value": value}}})
}

fn mint_body(name: &str) -> Value {
    let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    json!({"data": {"type": "personal-access-tokens", "attributes": {"name": name, "expiresAt": expires.to_string()}}})
}

/// C18: every rule that refuses or limits `amr` `pat` binds `service` too, and the tenant's PAT
/// opt-in never extends to it: guard settings (spec p2/31 R49) on the tenant and platform routes,
/// the write pipeline's PAT consent, and both PAT mint routes (core checks `amr == oidc` itself).
#[sqlx::test(migrations = false)]
async fn amr_service_is_bound_by_every_pat_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    bound_by_every_pat_rule(Harness::new(pool, connect).await, SERVICE).await;
}

/// Kn-dev spec p5/08 C17: an app's user token (`amr` `app`) is bound by every rule that binds a
/// service principal's: no guard setting, no destructive config by consent, no PAT mint.
#[sqlx::test(migrations = false)]
async fn amr_app_is_bound_by_every_pat_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    bound_by_every_pat_rule(Harness::new(pool, connect).await, APP).await;
}

async fn bound_by_every_pat_rule(h: Harness, amr_under_test: &str) {
    let admin = h.b.admin;
    let refused = (StatusCode::FORBIDDEN, NEEDS_SESSION);

    // Guard settings: refused on the generic route, the settings route and the platform route.
    let generic = api_path(&h.b, "setting-values");
    let route = format!("/{}/api/admin/setting-values", h.b.slug);
    for path in [&generic, &route] {
        let body = Some(setting(CONSENT, json!(true)));
        let (status, body) = with_amr(&h, amr_under_test, Method::POST, path, &h.b, admin, body).await;
        assert_eq!((status, code(&body)), refused, "{path}: {body}");
    }
    let platform = format!("/{}/api/admin/tenants/{}/setting-values", h.a.slug, h.b.uuid());
    let body = Some(setting(CONSENT, json!(true)));
    let (status, body) = with_amr(&h, amr_under_test, Method::POST, &platform, &h.a, h.a.admin, body).await;
    assert_eq!((status, code(&body)), refused, "{body}");

    // A session opts the tenant in: a PAT's grant write passes, a service token's does not.
    let (status, body) = h
        .call(
            Method::POST,
            &route,
            &h.b,
            Some(admin),
            Some(setting(CONSENT, json!(true))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Service Probe"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    let grants = api_path(&h.b, "profile-system-permissions");
    let grant = create_body(
        "profile-system-permissions",
        json!({"profileId": profile, "permissionName": "API_ACCESS"}),
    );
    let (status, body) = with_amr(
        &h,
        amr_under_test,
        Method::POST,
        &grants,
        &h.b,
        admin,
        Some(grant.clone()),
    )
    .await;
    assert_eq!((status, code(&body)), refused, "{body}");
    let item = format!("{}/{profile}", api_path(&h.b, "profiles"));
    let (status, body) = with_amr(&h, amr_under_test, Method::DELETE, &item, &h.b, admin, None).await;
    assert_eq!((status, code(&body)), refused, "{body}");
    let (status, body) = with_amr(&h, PAT, Method::POST, &grants, &h.b, admin, Some(grant)).await;
    assert_eq!(status, StatusCode::CREATED, "the opt-in serves a PAT: {body}");

    // Neither PAT mint route issues a credential to anything but a session.
    let own = format!("/{}/api/me/tokens", h.b.slug);
    let other = format!("/{}/api/admin/users/{admin}/tokens", h.b.slug);
    for (path, name) in [(&own, "session-own"), (&other, "session-other")] {
        for amr in [amr_under_test, PAT] {
            let (status, body) = with_amr(&h, amr, Method::POST, path, &h.b, admin, Some(mint_body("probe"))).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{amr} {path}: {body}");
            assert_eq!(
                body["errors"][0]["detail"],
                core_authz::pats::MINT_NEEDS_SESSION_DETAIL,
                "{amr} {path}: {body}"
            );
        }
        let (status, body) = h
            .call(Method::POST, path, &h.b, Some(admin), Some(mint_body(name)))
            .await;
        assert_eq!(status, StatusCode::CREATED, "a session mints: {path}: {body}");
    }
}
