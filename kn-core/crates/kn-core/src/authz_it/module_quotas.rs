//! Kn-dev spec p6/08 C16 on the core process as `serve` wires it: a registered version's
//! `quotas[]` derive platform `period` quota definitions, a tenant admin's fetch may declare
//! none, and an install's principal consumes its own quota with
//! `POST /api/module-quota-consumptions`.

use super::module_installs::{Fixture, Version};
use super::*;

const MODULE: &str = "acc-mailer";
const OTHER: &str = "acc-other";
const KEY: &str = "emails-per-day";
const SETTING: &str = "acc-mailer.quota.emails-per-day";
const CONSUMPTIONS: &str = "module-quota-consumptions";

fn version(id: &'static str, version: &'static str) -> Version<'static> {
    Version {
        id,
        version,
        files: Vec::new(),
        permissions: json!({}),
    }
}

fn quotas(default: Value) -> Value {
    json!({ "quotas": [{
        "key": KEY, "period": "day", "default": default, "title": "Emails a day",
        "description": "The mail a tenant sends in one UTC day."
    }] })
}

/// `POST` the registration of `url` as tenant a's admin, a platform admin.
async fn register(f: &Fixture, url: &str) -> (StatusCode, Value) {
    let body = json!({ "data": { "type": "module-versions", "attributes": { "url": url } } });
    f.h.call(
        Method::POST,
        &format!("/{}/api/admin/module-versions", f.h.a.slug),
        &f.h.a,
        Some(f.h.a.admin),
        Some(body),
    )
    .await
}

async fn registered(f: &Fixture, served: &Version<'_>, extra: &Value) -> String {
    let (status, body) = register(f, &f.serve_with(served, extra)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The derived definition's row: `(owner, default, quota, protected, exposure, allowed scopes)`.
async fn definition(h: &Harness, key: &str) -> Option<(String, Value, Value, bool, String, Value)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT owner, default_value, quota, protected, exposure, allowed_scopes FROM setting_definition WHERE key = $1",
    )
    .bind(key)
    .fetch_optional(&mut admin)
    .await
    .unwrap()
}

/// `POST /api/module-quota-consumptions` as `user` on tenant b, with `amr`.
async fn consume(f: &Fixture, user: Uuid, amr: &str, quota: &str, amount: i64) -> (StatusCode, Value) {
    let path = api_path(&f.h.b, CONSUMPTIONS);
    let body = json!({ "data": { "type": CONSUMPTIONS, "attributes": { "quota": quota, "amount": amount } } });
    // The definition reaches this process's quota catalog through its `ConfigChanged`: a `503`
    // before it does is retried, as a module would.
    let (mut status, mut answer) = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..100 {
        let now = jiff::Timestamp::now().as_second();
        let assertion = f.h.running.signer.sign_claims(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": f.h.b.uuid(), "sub": user, "amr": amr, "htm": "POST", "htu": path,
        }));
        let response =
            f.h.http
                .post(f.h.running.url(&path))
                .header(kn_service::assertion::HEADER, assertion)
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string())
                .send()
                .await
                .unwrap();
        (status, answer) = read(response).await;
        if status != StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    (status, answer)
}

/// Installs the registry version `id` in tenant b; its principal once `active`.
async fn principal(f: &Fixture, id: &str) -> Uuid {
    let (install, _) = f.install(id).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");
    row.principal
}

/// C16: the registration upserts `<moduleId>.quota.<key>`, owned by the module, a protected
/// `period` quota of the platform, tier and tenant scopes (its `ConfigChanged` is what the consume
/// cases wait on); a later version moves its default. The install plan's consent lists the quota.
#[sqlx::test(migrations = false)]
async fn registering_a_version_derives_the_definition(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let first = registered(&f, &version(MODULE, "1.0.0"), &quotas(json!(500))).await;
    let (owner, default, quota, protected, exposure, scopes) = definition(&f.h, SETTING).await.unwrap();
    assert_eq!(owner, format!("module:{MODULE}"));
    assert_eq!(default, json!(500));
    assert_eq!(quota, json!({"counter": "period", "period": "day"}));
    assert!(protected);
    assert_eq!(exposure, "admin");
    assert_eq!(scopes, json!(["platform", "tier", "tenant"]));
    let (status, plan) = f.plan(&super::module_installs::install_of(&first)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["data"]["attributes"]["consent"]["quotas"],
        json!([{"key": KEY, "setting": SETTING, "period": "day", "title": "Emails a day", "default": 500}]),
        "{plan}"
    );

    registered(&f, &version(MODULE, "1.1.0"), &quotas(Value::Null)).await;
    let (_, default, ..) = definition(&f.h, SETTING).await.unwrap();
    assert_eq!(default, Value::Null, "the latest registration's default holds");

    // A key whose definition fails the settings' checks is refused before anything is stored.
    let bad = json!({ "quotas": [{"key": "retry-timeout", "period": "day", "default": 1, "title": "Bad"}] });
    let (status, body) = register(&f, &f.serve_with(&version(MODULE, "1.2.0"), &bad)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["meta"]["pointer"], json!("/quotas/0/key"), "{body}");
    assert!(definition(&f.h, "acc-mailer.quota.retry-timeout").await.is_none());
}

/// C16: a tenant admin's fetch of a version that declares quotas is `422 INVALID_MANIFEST` at
/// `/quotas`, `quotasNeedRegistry`, and derives nothing.
#[sqlx::test(migrations = false)]
async fn a_tenant_fetched_version_with_quotas_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let url = f.serve_with(&version(MODULE, "1.0.0"), &quotas(json!(10)));
    let request = json!({ "data": { "type": "module-versions", "attributes": { "url": url } } });
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, "module-versions"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(request),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "INVALID_MANIFEST", "{body}");
    assert_eq!(body["errors"][0]["meta"]["pointer"], json!("/quotas"), "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["constraint"],
        json!("quotasNeedRegistry"),
        "{body}"
    );
    assert!(definition(&f.h, SETTING).await.is_none());
}

/// C16: only an active install's principal consumes, and only a quota its installed version
/// declares: a user is `403`, another module's principal and an undeclared key are `404`.
#[sqlx::test(migrations = false)]
async fn consume_refuses_another_install_and_an_undeclared_quota(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mailer = registered(&f, &version(MODULE, "1.0.0"), &quotas(json!(100))).await;
    let other = registered(&f, &version(OTHER, "1.0.0"), &json!({})).await;
    let mailer = principal(&f, &mailer).await;
    let other = principal(&f, &other).await;

    let (status, body) = consume(&f, f.h.b.admin, "oidc", KEY, 1).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = consume(&f, other, "service", KEY, 1).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = consume(&f, mailer, "service", "something-else", 1).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = consume(&f, mailer, "service", KEY, 0).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = consume(&f, mailer, "service", KEY, 3).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["quota"], json!(KEY), "{body}");
    assert_eq!(attributes["used"], json!(3), "{body}");
    assert_eq!(attributes["limit"], json!(100), "{body}");
}

/// C16: past the limit the consume is `409 QUOTA_EXCEEDED` with `meta.limit`, `meta.used` and
/// `meta.kind: tenant`, and nothing is consumed: what is left can still be taken.
#[sqlx::test(migrations = false)]
async fn consume_over_the_limit_is_409_and_consumes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mailer = registered(&f, &version(MODULE, "1.0.0"), &quotas(json!(10))).await;
    let mailer = principal(&f, &mailer).await;

    let (status, body) = consume(&f, mailer, "service", KEY, 7).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = consume(&f, mailer, "service", KEY, 5).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "QUOTA_EXCEEDED", "{body}");
    let meta = &body["errors"][0]["meta"];
    assert_eq!(meta["quota"], json!(SETTING), "{body}");
    assert_eq!(meta["limit"], json!(10), "{body}");
    assert_eq!(meta["used"], json!(7), "{body}");
    assert_eq!(meta["kind"], json!("tenant"), "{body}");
    let (status, body) = consume(&f, mailer, "service", KEY, 3).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["used"], json!(10), "{body}");
}
