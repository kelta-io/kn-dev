//! Request-local evidence is gate-created, identity-bound, and never a trusted Actor.

use super::*;
use core_authz::records::{RecordCaller, RecordGate};
use core_metadata::UserAuthorization;
use core_query::CollectionSnapshotSource as _;
use kn_nats::{Nats, NatsOptions};

#[derive(Debug)]
struct Forged {
    tenant: TenantId,
    user: Uuid,
    version: core_model::AuthorizationVersion,
}
impl UserAuthorization for Forged {
    fn tenant(&self) -> TenantId {
        self.tenant
    }
    fn user(&self) -> core_metadata::AuthSubject {
        core_metadata::AuthSubject::User(self.user)
    }
    fn platform_admin(&self) -> bool {
        true
    }
    fn authorization_version(&self) -> core_model::AuthorizationVersion {
        self.version
    }
}

async fn evidence(h: &Harness, gate: &RecordGate, tenant: &T, user: Uuid) -> Arc<dyn UserAuthorization> {
    // Preserve the production one-connection order: effective grant before TenantTx.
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
    gate.authorization_for(
        &RecordCaller::User(Box::new(principal)),
        Some(kn_service::assertion::Amr::Oidc),
    )
    .unwrap()
}

async fn create_user(h: &Harness, pipeline: &Pipeline, actor: &Actor, email: &str) -> Result<(), WriteError> {
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let result = pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &Request::testing(actor, None, None),
            h.registry.get(USERS).unwrap(),
            record(json!({"email": email})),
        )
        .await;
    tx.rollback().await.unwrap();
    result.map(|_| ())
}

#[sqlx::test(migrations = false)]
async fn request_evidence_rejects_forgery_mismatch_and_concurrent_cross_user_reuse(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let nats = Nats::connect(&h._server.config(), "request-evidence", NatsOptions::default()).unwrap();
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
    let authenticator = core_authz::caller::Authenticator::new(
        kn_service::assertion::Verifier::new(h.running.signer.keys(), crate::AUDIENCE),
        tenants,
        h.db.clone(),
    );
    let gate = RecordGate::new(authenticator, h.db.clone()).with_authorization(authorization.clone(), settings.clone());
    let member = h.user(&h.b, "evidence-member@example.test", "Standard User").await;
    let admin_evidence = evidence(&h, &gate, &h.b, h.b.admin).await;
    let member_evidence = evidence(&h, &gate, &h.b, member).await;
    let platform_evidence = evidence(&h, &gate, &h.a, h.a.admin).await;
    let admin = Actor::User {
        tenant_id: h.b.id,
        user_id: h.b.admin,
        via: None,
        credential: Default::default(),
    };
    let ordinary = Actor::User {
        tenant_id: h.b.id,
        user_id: member,
        via: None,
        credential: Default::default(),
    };
    let forged: Arc<dyn UserAuthorization> = Arc::new(Forged {
        tenant: h.b.id,
        user: h.b.admin,
        version: authorization.snapshot(h.b.id).unwrap().version,
    });
    for (candidate, actor) in [
        (pipeline.clone(), admin),
        (pipeline.with_user_authorization(Some(forged)), admin),
        (pipeline.with_user_authorization(Some(platform_evidence.clone())), admin),
        (pipeline.with_user_authorization(Some(admin_evidence.clone())), ordinary),
        (pipeline.with_user_authorization(Some(member_evidence.clone())), admin),
    ] {
        assert!(
            matches!(
                create_user(&h, &candidate, &actor, "must-not-exist@example.test").await,
                Err(WriteError::Forbidden(_))
            ),
            "missing, forged or mismatched evidence must fail closed"
        );
    }
    let allowed = pipeline.with_user_authorization(Some(admin_evidence));
    let denied = pipeline.with_user_authorization(Some(member_evidence));
    // Both request clones exist before either runs; repeat with reversed scheduling. Shared
    // pipeline construction must not retain whichever caller last installed its evidence.
    for reverse in [false, true] {
        let allowed_write = create_user(&h, &allowed, &admin, "allowed@example.test");
        let denied_write = create_user(&h, &denied, &ordinary, "denied@example.test");
        let (yes, no) = if reverse {
            let (no, yes) = tokio::join!(denied_write, allowed_write);
            (yes, no)
        } else {
            tokio::join!(allowed_write, denied_write)
        };
        assert!(yes.is_ok(), "verified administrator request: {yes:?}");
        assert!(matches!(no, Err(WriteError::Forbidden(_))));
    }

    assert!(platform_evidence.platform_admin());
    let api = pipeline.with_user_authorization(Some(platform_evidence));
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    let mut read_only = h.registry.get(USERS).unwrap().clone();
    read_only.spec.read_only = true;
    let scope = h.scope(&h.a).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let result = api
        .create(
            &mut Tx::Tenant(&mut tx),
            &Request::testing(&actor, None, None),
            &read_only,
            record(json!({"email": "readonly@example.test"})),
        )
        .await;
    assert!(
        matches!(result, Err(WriteError::ReadOnly(_))),
        "verified fact cannot promote Actor::User"
    );
    tx.rollback().await.unwrap();
}
