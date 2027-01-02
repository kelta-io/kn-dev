//! Kn-dev spec p3/06 C2, C3 and C12 on the real record gate: the run identity, the record entry
//! inside a borrowed transaction, and flow access.

use std::collections::BTreeSet;

use axum::body::Bytes;
use core_api::records::ViewDecision;
use core_api::records::{ToolCall, ToolOperation, tool_call, tool_ready};
use core_api::{ApiError, Gate as _, Operation, RecordsState};
use core_authz::records::{RecordCaller, RecordGate};
use core_metadata::Amr;

use super::*;

/// The record routes' state as `service()` wires it, on `h`'s database.
pub(super) async fn state(h: &Harness) -> (RecordsState<RecordGate>, RecordGate) {
    let nats = kn_nats::Nats::connect(&h._server.config(), "run-identity", kn_nats::NatsOptions::default()).unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let authorization = Arc::new(core_authz::runtime::TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        nats,
    ));
    authorization.load_all().await.unwrap();
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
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
    // As the process: the record lock of kn-dev spec p3/11 C11 checks every tool write.
    let pipeline = Pipeline::new(h.registry.clone(), Arc::new(hooks), h.emitter.clone())
        .with_record_lock(core_approvals::record_lock());
    let users = core_storage::UserCollections::new(h.db.clone(), Arc::new(crate::collections::Scopes(tenants.clone())));
    users.load().await.unwrap();
    let engine = core_query::Engine::new(pipeline, users.clone())
        .with_metadata_source(authorization.clone())
        .with_cascade_authority(Arc::new(core_authz::records::BundleCascadeAuthority(
            authorization.clone(),
        )));
    let auth = core_authz::caller::Authenticator::new(
        kn_service::assertion::Verifier::new(h.running.signer.keys(), crate::AUDIENCE),
        tenants.clone(),
        h.db.clone(),
    )
    .with_authorization(authorization.clone())
    .with_settings(settings.clone());
    let gate = RecordGate::new(auth, h.db.clone()).with_authorization(authorization, settings.clone());
    let dispatcher = crate::settings::dispatcher(&settings, &tenants, &users);
    (
        RecordsState::new(gate.clone(), engine, h.db.clone(), settings, dispatcher),
        gate,
    )
}

/// `widgets` in tenant b, with `label` and history.
async fn widgets(h: &Harness) {
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "collections",
            json!({"name": "widgets", "displayName": "Widgets", "trackHistory": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = body["data"]["id"].as_str().unwrap().to_owned();
    let field = json!({"data": {"type": "fields", "attributes": {"name": "label", "fieldType": "STRING"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "fields"),
            &h.b,
            Some(h.b.admin),
            Some(field),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn create(collection: &str, attributes: Value) -> ToolOperation {
    ToolOperation::Create(Bytes::from(
        json!({"data": {"type": collection, "attributes": attributes}}).to_string(),
    ))
}

fn call<'a>(
    slug: &'a str,
    collection: &'a str,
    operation: ToolOperation,
    literal: &'a BTreeSet<String>,
) -> ToolCall<'a> {
    ToolCall {
        slug,
        collection,
        operation,
        run: Uuid::now_v7(),
        correlation_id: Uuid::now_v7(),
        literal,
        module_read: false,
    }
}

/// C2: a run's Cedar principal is its actor's, never a platform admin's: no `MANAGE_TENANTS`, no
/// `amr` (a PAT), no client, no prepared slot or view ceilings, no view, and no security
/// preparation; an actor that is no user of the tenant is refused, and an unknown tenant has no
/// run identity.
#[sqlx::test(migrations = false)]
async fn cedar_principal_is_never_platform_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, gate) = state(&h).await;
    assert!(gate.run_identity(TenantId::generate(), h.a.admin, None).is_none());
    // `a`'s admin holds the platform-admin grant.
    assert!(
        core_authz::principal::grant_held(&h.db, h.a.id, h.a.admin)
            .await
            .unwrap()
    );
    let identity = gate.run_identity(h.a.id, h.a.admin, None).unwrap();
    assert!(!gate.is_guest(&identity));
    assert_eq!(gate.subject(&identity), Some(h.a.admin));
    assert!(gate.credential(&identity).is_none());
    assert!(gate.client_ip(&identity).is_none());
    let refreshed = gate.refresh_identity(&identity).await.unwrap().unwrap();
    let mut tx =
        h.db.begin_tenant(&gate.scope(&refreshed), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let caller = gate.caller(&refreshed, &mut tx).await.unwrap();
    let RecordCaller::User(principal) = &caller else {
        panic!("a run's caller is its user");
    };
    assert!(!principal.platform_admin);
    assert!(!principal.system_permissions.contains_key("MANAGE_TENANTS"));
    let evidence = gate.authorization(&refreshed, &caller).unwrap();
    assert!(!evidence.platform_admin());
    assert_eq!(evidence.amr(), Amr::Pat);
    assert!(evidence.view_ceilings().is_none());
    tx.rollback().await.unwrap();

    let refused = gate
        .begin_write(
            &h.db,
            &identity,
            gate.scope(&identity),
            "users",
            None,
            Operation::Update,
        )
        .await
        .map(|_| ())
        .unwrap_err();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(matches!(
        gate.admit_view(&identity, "kn.record-detail").await,
        ViewDecision::Reauthenticate
    ));

    let stranger = gate.run_identity(h.a.id, Uuid::now_v7(), None).unwrap();
    let mut tx =
        h.db.begin_tenant(&gate.scope(&stranger), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = gate.caller(&stranger, &mut tx).await.unwrap_err();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    tx.rollback().await.unwrap();
}

/// C3, C5, C11: a tool's call runs the route's stages inside the step's transaction and commits
/// nothing; the step's commit writes the record and its version, which names the run.
#[sqlx::test(migrations = false)]
async fn a_tool_call_writes_only_in_the_step_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let (state, gate) = state(&h).await;
    let identity = gate.run_identity(h.b.id, h.b.admin, None).unwrap();
    let ready = tool_ready(&state, &identity).await.unwrap();
    let scope = h.scope(&h.b).await;
    let literal = BTreeSet::new();
    let count = "SELECT count(*) FROM data_record_version WHERE tenant_id = $1";

    let rolled_back = call(h.b.slug, "widgets", create("widgets", json!({"label": "a"})), &literal);
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let answer = tool_call(&state, &identity, &ready, &mut tx, &rolled_back)
        .await
        .unwrap();
    assert_eq!(answer.document.unwrap()["data"]["attributes"]["label"], "a");
    assert!(!answer.pending.is_empty());
    assert_eq!(h.count(count, &h.b).await, 0, "nothing committed");
    tx.rollback().await.unwrap();
    assert_eq!(h.count(count, &h.b).await, 0);

    let committed = call(h.b.slug, "widgets", create("widgets", json!({"label": "b"})), &literal);
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let answer = tool_call(&state, &identity, &ready, &mut tx, &committed).await.unwrap();
    h.emitter.outbox().commit(tx, answer.pending).await.unwrap();
    let mut admin = h.tdb.admin().await;
    let row: (String, Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT change_source, changed_by, flow_run FROM data_record_version WHERE tenant_id = $1")
            .bind(h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(row, ("WORKFLOW".to_owned(), Some(h.b.admin), Some(committed.run)));

    let listed = call(h.b.slug, "widgets", ToolOperation::List(Vec::new()), &literal);
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let answer = tool_call(&state, &identity, &ready, &mut tx, &listed).await.unwrap();
    assert!(answer.pending.is_empty());
    let data = answer.document.unwrap()["data"].clone();
    assert_eq!(data.as_array().unwrap().len(), 1, "{data}");
    tx.rollback().await.unwrap();
}

/// One record tool call as `b`'s admin in a transaction of its own, rolled back.
async fn attempt(h: &Harness, collection: &str, operation: ToolOperation) -> Result<(), ApiError> {
    let (state, gate) = state(h).await;
    let identity = gate.run_identity(h.b.id, h.b.admin, None).unwrap();
    let ready = tool_ready(&state, &identity).await?;
    let literal = BTreeSet::new();
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let result = tool_call(
        &state,
        &identity,
        &ready,
        &mut tx,
        &call(h.b.slug, collection, operation, &literal),
    )
    .await;
    tx.rollback().await.unwrap();
    result.map(|_| ())
}

fn denied(result: Result<(), ApiError>, what: &str) {
    let error = result.unwrap_err();
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::FORBIDDEN, "FLOW_ACCESS_DENIED"),
        "{what}"
    );
}

/// C12: the three write tools need `write`, the two read tools `read` or `write`: `users` is
/// `read`, a system collection `none`, a user collection `write` until its tenant lowers it. A
/// tool's read includes nothing, so no include target escapes its flow access.
#[sqlx::test(migrations = false)]
async fn flow_access_is_data(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    attempt(&h, "users", ToolOperation::List(Vec::new())).await.unwrap();
    denied(
        attempt(
            &h,
            "users",
            create("users", json!({"email": "flow@tenant-b.example.com"})),
        )
        .await,
        "users is read",
    );
    denied(
        attempt(&h, "profiles", ToolOperation::List(Vec::new())).await,
        "profiles is none",
    );
    denied(
        attempt(&h, "collections", ToolOperation::List(Vec::new())).await,
        "collections is none",
    );
    attempt(&h, "widgets", create("widgets", json!({"label": "a"})))
        .await
        .unwrap();

    let (_, body) = h
        .get(&api_path(&h.b, "collections?filter[name][eq]=widgets"), &h.b, h.b.admin)
        .await;
    let id = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, "collections", &id, json!({"flowAccess": "read"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A new state: these tests feed no `ConfigChanged` to a state's authorization.
    denied(
        attempt(&h, "widgets", create("widgets", json!({"label": "b"}))).await,
        "lowered to read",
    );
    attempt(&h, "widgets", ToolOperation::List(Vec::new())).await.unwrap();

    // An include target would read past its flow access: a tool sends none.
    let included = ToolOperation::List(vec![("include".to_owned(), "createdBy".to_owned())]);
    let error = attempt(&h, "widgets", included).await.unwrap_err();
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY")
    );
}

/// C3: a tool never waits for its tenant's bundle: authorization behind the durable head is
/// `503 DATABASE_BUSY` at once.
#[sqlx::test(migrations = false)]
async fn unconverged_authorization_is_busy_without_sleeping(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (state, gate) = state(&h).await;
    let identity = gate.run_identity(h.b.id, h.b.admin, None).unwrap();
    tool_ready(&state, &identity).await.unwrap();
    h.tdb
        .run_as_platform(&format!(
            "UPDATE authz_revision SET revision = revision + 1 WHERE tenant_id = '{}'",
            h.b.uuid()
        ))
        .await;
    let started = std::time::Instant::now();
    let refused = tool_ready(&state, &identity).await.unwrap_err();
    assert_eq!(
        (refused.status(), refused.code()),
        (StatusCode::SERVICE_UNAVAILABLE, "DATABASE_BUSY")
    );
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
}
