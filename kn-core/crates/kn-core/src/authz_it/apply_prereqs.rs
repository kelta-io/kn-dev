//! The authorization prerequisites of plan and apply (spec p2/31 R30, R37, R49, §7), through the
//! routes where a route exists, through `Pipeline` where only the coordinator reaches them.

use super::*;
use core_metadata::WriteError;
use core_metadata::apply::{ApplyContext, FrozenDefinitions, PublicDdl};
use core_metadata::config::PlatformRows;
use core_metadata::graph::NodeId;
use core_query::CollectionSnapshotSource as _;
use kn_nats::{Nats, NatsOptions};
use kn_service::assertion::Amr;
use kn_settings::{Layers, Registry};
use std::collections::BTreeMap;
use tokio::time::Instant;

const CONSENT: &str = "config.apply.destructive-by-pat";

/// A PAT's `amr`.
pub(super) const PAT: &str = "pat";

/// A service principal's `amr` (spec p4/02 C18, C23).
pub(super) const SERVICE: &str = "service";
const NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";

/// `path` called with a PAT's assertion.
pub(super) async fn pat(
    h: &Harness,
    method: Method,
    path: &str,
    tenant: &T,
    user: Uuid,
    body: Option<Value>,
) -> (StatusCode, Value) {
    with_amr(h, PAT, method, path, tenant, user, body).await
}

/// `path` called with an assertion whose `amr` is `amr` (`pat`, or a service principal's
/// `service`, spec p4/02 C18).
pub(super) async fn with_amr(
    h: &Harness,
    amr: &str,
    method: Method,
    path: &str,
    tenant: &T,
    user: Uuid,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let path = &crate::testing::wire_path(h.registry.prefixes(), path);
    let body = body.map(|body| crate::testing::wire_body(h.registry.prefixes(), &body));
    let now = jiff::Timestamp::now().as_second();
    let assertion = h.running.sign_bound(&json!({
        "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
        "tid": tenant.uuid(), "sub": user, "amr": amr, "htm": method.as_str(), "htu": path,
    }));
    let mut request = h
        .http
        .request(method, h.running.url(path))
        .header(kn_service::assertion::HEADER, assertion);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string());
    }
    read(request.send().await.unwrap()).await
}

fn setting(key: &str, value: Value) -> Value {
    json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": key, "value": value}}})
}

/// R49: a PAT is held away from removal and grants, on every route, until the tenant allows it;
/// a guard setting stays refused then too, and a session is never held.
#[sqlx::test(migrations = false)]
async fn pat_consent_holds_destructive_writes_on_the_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let refused = (StatusCode::FORBIDDEN, NEEDS_SESSION);

    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Consent Probe"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    let profiles = api_path(&h.b, "profiles");
    let grants = api_path(&h.b, "profile-system-permissions");
    let grant = create_body(
        "profile-system-permissions",
        json!({"profileId": profile, "permissionName": "API_ACCESS"}),
    );

    // A create that is no access change passes on a PAT.
    let probe = create_body("profiles", json!({"name": "Consent Probe Two"}));
    let (status, body) = pat(&h, Method::POST, &profiles, &h.b, admin, Some(probe)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // A grant write and a delete do not.
    let (status, body) = pat(&h, Method::POST, &grants, &h.b, admin, Some(grant.clone())).await;
    assert_eq!((status, code(&body)), refused, "{body}");
    let item = format!("{profiles}/{profile}");
    let (status, body) = pat(&h, Method::DELETE, &item, &h.b, admin, None).await;
    assert_eq!((status, code(&body)), refused, "{body}");

    // Guard settings: refused on the generic route and the settings route alike.
    let generic = api_path(&h.b, "setting-values");
    let route = format!("/{}/api/admin/setting-values", h.b.slug);
    for path in [&generic, &route] {
        let (status, body) = pat(&h, Method::POST, path, &h.b, admin, Some(setting(CONSENT, json!(true)))).await;
        assert_eq!((status, code(&body)), refused, "{path}: {body}");
    }

    // A session sets it, through the settings route: the hook passes it there.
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
    let stored = body["data"]["id"].as_str().unwrap().to_owned();

    // Now the PAT passes, except on the guard setting.
    let (status, body) = pat(&h, Method::POST, &grants, &h.b, admin, Some(grant)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let granted = body["data"]["id"].as_str().unwrap().to_owned();
    let revoke = format!("{grants}/{granted}");
    let (status, body) = pat(&h, Method::DELETE, &revoke, &h.b, admin, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = pat(&h, Method::DELETE, &format!("{route}/{stored}"), &h.b, admin, None).await;
    assert_eq!(
        (status, code(&body)),
        refused,
        "the key comes from the stored row: {body}"
    );
}

/// R49: checks 2 and 4 answer on the generic route as on the settings route.
#[sqlx::test(migrations = false)]
async fn setting_checks_run_on_the_generic_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = api_path(&h.b, "setting-values");
    let write =
        |key: &'static str, value: Value| h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(setting(key, value)));

    let (status, body) = write("db.tenant-tx.statement-timeout-ms", json!(20000)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "protected: {body}");
    let (hidden_status, hidden) = write("query.cascade.max-records", json!(100)).await;
    let (undefined_status, undefined) = write("no.such.setting", json!(100)).await;
    assert_eq!(hidden_status, StatusCode::BAD_REQUEST, "platform exposure: {hidden}");
    assert_eq!(undefined_status, StatusCode::BAD_REQUEST, "undefined: {undefined}");
    assert_eq!(
        hidden["errors"][0]["source"], undefined["errors"][0]["source"],
        "a hidden key answers as an undefined one"
    );
    assert_eq!(code(&hidden), code(&undefined), "{hidden} {undefined}");
}

/// R49: the platform routes are exempt from the hook, and refuse a guard key themselves.
#[sqlx::test(migrations = false)]
async fn platform_settings_routes_refuse_a_guard_key_to_a_pat(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let tenant = format!("/{}/api/admin/tenants/{}/setting-values", h.a.slug, h.b.uuid());
    let values = format!("/{}/api/admin/setting-values", h.a.slug);
    let platform = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "platform", "key": "pat.max-live-per-user", "value": 5}}});

    let (status, body) = pat(
        &h,
        Method::POST,
        &tenant,
        &h.a,
        admin,
        Some(setting(CONSENT, json!(true))),
    )
    .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, NEEDS_SESSION), "{body}");
    let (status, body) = pat(&h, Method::POST, &values, &h.a, admin, Some(platform.clone())).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, NEEDS_SESSION), "{body}");

    let (status, body) = h
        .call(
            Method::POST,
            &tenant,
            &h.a,
            Some(admin),
            Some(setting(CONSENT, json!(true))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "break-glass on a session: {body}");
    let (status, body) = h.call(Method::POST, &values, &h.a, Some(admin), Some(platform)).await;
    assert_eq!(status, StatusCode::CREATED, "break-glass on a session: {body}");
}

/// A pipeline wired as production.
struct Wired {
    pipeline: Pipeline,
    authorization: Arc<core_authz::runtime::TenantAuthorization>,
}

async fn wired(h: &Harness) -> Wired {
    let nats = Nats::connect(&h._server.config(), "apply-prereqs", NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let authorization = Arc::new(core_authz::runtime::TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        nats,
    ));
    authorization.load_all().await.unwrap();
    let tenants = TenantRegistry::new(h.db.clone());
    let settings = crate::settings::over(&h.db, &tenants);
    settings.load().await.unwrap();
    let hooks = crate::wiring::hooks_with_authorization(
        &h.registry,
        &settings,
        &h.grants,
        &authorization,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let pipeline = Pipeline::new(h.registry.clone(), Arc::new(hooks), h.emitter.clone());
    Wired {
        pipeline,
        authorization,
    }
}

async fn principal_of(h: &Harness, tenant: &T, user: Uuid) -> core_identity_data::me::Principal {
    let admin = core_authz::principal::grant_held(&h.db, tenant.id, user).await.unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope(tenant).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let principal = core_authz::principal::read(&mut tx, user, admin)
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    principal
}

fn context() -> Arc<ApplyContext> {
    Arc::new(ApplyContext::new(
        Uuid::now_v7(),
        [],
        BTreeMap::new(),
        PublicDdl::default(),
    ))
}

async fn create(
    h: &Harness,
    pipeline: &Pipeline,
    tx: &mut kn_db::TenantTx<'_>,
    actor: &Actor,
    collection: &str,
    body: Value,
) -> Result<(), WriteError> {
    pipeline
        .create(
            &mut Tx::Tenant(tx),
            &Request::testing(actor, None, None),
            h.registry.get(collection).unwrap(),
            record(body),
        )
        .await
        .map(|_| ())
}

/// R30, R37, R49: an apply decides on the principal pinned at admission, so it survives removing
/// its caller's own permission and its own revision bump, and a PAT passes the consent hooks; the
/// plan's footprint still bounds what it writes.
#[sqlx::test(migrations = false)]
async fn an_apply_decides_on_the_pinned_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Applier"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    let mut held = BTreeMap::new();
    for name in ["API_ACCESS", "MANAGE_USERS", "VIEW_SETUP"] {
        let grant = json!({"profileId": profile, "permissionName": name});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        held.insert(
            name,
            crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap(),
        );
    }
    let user = h.user(&h.b, "applier@example.test", "Applier").await;
    let w = wired(&h).await;
    let principal = principal_of(&h, &h.b, user).await;
    let version = w.authorization.snapshot(h.b.id).unwrap().version;
    let scope = h.scope(&h.b).await;
    let authority = h.db.security_preparation_for_testing();

    let mut preparing = authority
        .begin_apply(&scope, Duration::from_secs(5), Instant::now() + Duration::from_secs(30))
        .await
        .unwrap();
    let evidence = core_authz::records::testing_apply_evidence(
        &mut preparing,
        &principal,
        version,
        Some(Amr::Pat),
        vec!["profile-system-permissions".to_owned()],
        false,
    )
    .await
    .unwrap();
    assert_eq!(evidence.amr(), core_metadata::Amr::Pat);
    assert!(evidence.pinned_permissions().unwrap().contains("MANAGE_USERS"));
    let mut tx = preparing
        .narrow_for_apply(kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let permission = NodeId::new("permissions", "VIEW_ALL_DATA");
    let keys = ApplyContext::new(
        Uuid::now_v7(),
        [(permission, Uuid::now_v7())],
        BTreeMap::new(),
        PublicDdl::default(),
    );
    let apply = w
        .pipeline
        .with_user_authorization(Some(evidence))
        .with_apply(Arc::new(keys));
    let actor = Actor::User {
        tenant_id: h.b.id,
        user_id: user,
        via: None,
        credential: Default::default(),
    };

    // The step removes the permission this write needs; the next step still passes.
    apply
        .delete(
            &mut Tx::Tenant(&mut tx),
            &Request::testing(&actor, None, None),
            h.registry.get("profile-system-permissions").unwrap(),
            held["MANAGE_USERS"],
            true,
        )
        .await
        .unwrap();
    let grant = json!({"profileId": profile, "permissionName": "VIEW_ALL_DATA"});
    create(&h, &apply, &mut tx, &actor, "profile-system-permissions", grant)
        .await
        .unwrap();

    // The plan named one type: a write of another is refused.
    let outside = create(&h, &apply, &mut tx, &actor, "profiles", json!({"name": "Outside"})).await;
    assert!(outside.is_err(), "{outside:?}");
    apply.check_security_commit(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
}

/// §7, R22: the mixed plan judges the last administrator on the whole result, at the commit
/// check; a plan that writes users without the lock is refused before it starts.
#[sqlx::test(migrations = false)]
async fn a_mixed_plan_checks_the_last_administrator_at_commit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let w = wired(&h).await;
    let principal = principal_of(&h, &h.a, h.a.admin).await;
    let version = w.authorization.snapshot(h.a.id).unwrap().version;
    let scope = h.scope(&h.a).await;
    let authority = h.db.security_preparation_for_testing();
    let deadline = Instant::now() + Duration::from_secs(30);
    let touched = vec!["users".to_owned(), "collections".to_owned(), "fields".to_owned()];

    let mut preparing = authority
        .begin_apply(&scope, Duration::from_secs(5), deadline)
        .await
        .unwrap();
    let unlocked = core_authz::records::testing_apply_evidence(
        &mut preparing,
        &principal,
        version,
        Some(Amr::Oidc),
        touched.clone(),
        false,
    )
    .await;
    assert!(matches!(unlocked, Err(WriteError::Internal(_))), "{:?}", unlocked.err());

    let evidence = core_authz::records::testing_apply_evidence(
        &mut preparing,
        &principal,
        version,
        Some(Amr::Oidc),
        touched,
        true,
    )
    .await
    .unwrap();
    let mut tx = preparing
        .narrow_for_apply(kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let apply = w.pipeline.with_user_authorization(Some(evidence)).with_apply(context());
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    apply
        .update(
            &mut Tx::Tenant(&mut tx),
            &Request::testing(&actor, None, None),
            h.registry.get("users").unwrap(),
            h.a.admin,
            record(json!({"status": "INACTIVE"})),
        )
        .await
        .unwrap();
    let refused = apply.check_security_commit(&mut tx).await;
    assert!(
        matches!(&refused, Err(WriteError::Conflict { code, .. }) if *code == core_authz::grant::LAST_PLATFORM_ADMIN),
        "{refused:?}"
    );
    tx.rollback().await.unwrap();
}

#[derive(Debug)]
struct Frozen(Arc<Registry>);

impl PlatformRows for Frozen {
    fn row(&self, _resource: &str, _key: &str) -> Option<Value> {
        None
    }
}

impl FrozenDefinitions for Frozen {
    fn registry(&self) -> Arc<Registry> {
        self.0.clone()
    }
}

/// R30: under an apply a setting is judged on the frozen definitions, not the live registry.
#[sqlx::test(migrations = false)]
async fn an_apply_reads_the_frozen_definitions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let w = wired(&h).await;
    let principal = principal_of(&h, &h.b, h.b.admin).await;
    let version = w.authorization.snapshot(h.b.id).unwrap().version;
    let scope = h.scope(&h.b).await;
    let authority = h.db.security_preparation_for_testing();
    let mut preparing = authority
        .begin_apply(&scope, Duration::from_secs(5), Instant::now() + Duration::from_secs(30))
        .await
        .unwrap();
    let evidence = core_authz::records::testing_apply_evidence(
        &mut preparing,
        &principal,
        version,
        Some(Amr::Oidc),
        vec!["setting-values".to_owned()],
        false,
    )
    .await
    .unwrap();
    let mut tx = preparing
        .narrow_for_apply(kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let empty = Arc::new(Registry::from_layers(Layers::default()));
    let frozen = ApplyContext::new(Uuid::now_v7(), [], BTreeMap::new(), PublicDdl::default())
        .with_definitions(Arc::new(Frozen(empty)));
    let apply = w
        .pipeline
        .with_user_authorization(Some(evidence))
        .with_apply(Arc::new(frozen));
    let actor = Actor::User {
        tenant_id: h.b.id,
        user_id: h.b.admin,
        via: None,
        credential: Default::default(),
    };
    let body = json!({"scope": "tenant", "key": "ui.views.max-bytes", "value": 40});
    let refused = create(&h, &apply, &mut tx, &actor, "setting-values", body).await;
    assert!(matches!(refused, Err(WriteError::Validation(_))), "{refused:?}");
    tx.rollback().await.unwrap();
}
