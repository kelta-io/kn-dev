//! Actual PostgreSQL semantic generations, rollback, early-guard enforcement and pool1.
use super::*;
use core_identity_data::security;
use kn_db::SchemaName;

async fn initialized(pool: PgPoolOptions, connect: PgConnectOptions) -> (TestDatabase, Db, TenantScope, Uuid, Uuid) {
    let tdb = migrated(pool, connect).await;
    let mut database = tdb.database();
    database.pool_max = 1;
    let db = tdb.db_for(&database);
    let t = TenantId::generate();
    let p = Uuid::now_v7();
    let u = Uuid::now_v7();
    let schema = format!("t_{}", t.as_uuid().simple());
    let mut tx = db.begin_platform("test: identity generation").await.unwrap();
    tx.security_metadata_exclusive(t).await.unwrap();
    sqlx::query("INSERT INTO tenant(id,slug,data_schema,name,edition,status,updated_at) VALUES($1,$2,$3,'T','PROFESSIONAL','ACTIVE',now())").bind(t.as_uuid()).bind(format!("t-{}",t.as_uuid().simple())).bind(&schema).execute(tx.conn()).await.unwrap();
    sqlx::query("INSERT INTO profile(id,tenant_id,name,is_system,updated_at) VALUES($1,$2,'User',false,now())")
        .bind(p)
        .bind(t.as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,profile_id,updated_at) VALUES($1,$2,'first@example.test','INTERNAL','ACTIVE',$3,now())").bind(u).bind(t.as_uuid()).bind(p).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    (tdb, db, TenantScope::new(t, SchemaName::parse(&schema).unwrap()), p, u)
}
async fn stamp(db: &Db, scope: &TenantScope, user: Uuid) -> String {
    let mut tx = db.begin_tenant(scope).await.unwrap();
    tx.security_metadata_shared(scope.id()).await.unwrap();
    let p = security::target(&mut tx, user).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    p.subject_generation
}
#[sqlx::test(migrations = false)]
async fn subject_epochs_reject_aba_and_rollback_without_pool_nesting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (_tdb, db, scope, _p, u) = initialized(pool, connect).await;
    let before = stamp(&db, &scope, u).await;
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE platform_user SET email='changed@example.test' WHERE tenant_id=$1 AND id=$2")
        .bind(scope.id().as_uuid())
        .bind(u)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(before, stamp(&db, &scope, u).await);
    for email in ["changed@example.test", "first@example.test"] {
        let mut tx = db.begin_tenant(&scope).await.unwrap();
        tx.security_metadata_exclusive(scope.id()).await.unwrap();
        sqlx::query("UPDATE platform_user SET email=$3 WHERE tenant_id=$1 AND id=$2")
            .bind(scope.id().as_uuid())
            .bind(u)
            .bind(email)
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    assert_ne!(
        before,
        stamp(&db, &scope, u).await,
        "away-and-back is a newer semantic identity"
    );
}
#[sqlx::test(migrations = false)]
async fn profile_and_grant_epochs_are_transactional_and_unrelated_user_edits_do_not_expire_links(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (_tdb, db, scope, p, u) = initialized(pool, connect).await;
    let before = stamp(&db, &scope, u).await;
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,profile_id,updated_at) VALUES($1,$2,'other@example.test','INTERNAL','ACTIVE',$3,now())").bind(Uuid::now_v7()).bind(scope.id().as_uuid()).bind(p).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(before, stamp(&db, &scope, u).await);
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("INSERT INTO profile_system_permission(id,tenant_id,profile_id,permission_name,updated_at) VALUES($1,$2,$3,'MANAGE_USERS',now())").bind(Uuid::now_v7()).bind(scope.id().as_uuid()).bind(p).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let changed = stamp(&db, &scope, u).await;
    assert_ne!(before, changed);
    let mut tx = db.begin_platform("test: grant epoch").await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform_admin(id,grantee_tenant_id,grantee_user_id) VALUES($1,$2,$3)")
        .bind(Uuid::now_v7())
        .bind(scope.id().as_uuid())
        .bind(u)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_ne!(changed, stamp(&db, &scope, u).await);
}
#[sqlx::test(migrations = false)]
async fn unguarded_security_writer_rolls_back_and_projection_cannot_acquire_late_guard(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (_tdb, db, scope, _p, u) = initialized(pool, connect).await;
    let before = stamp(&db, &scope, u).await;
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    assert!(security::target(&mut tx, u).await.is_err());
    assert!(
        sqlx::query("UPDATE platform_user SET email='unguarded@example.test' WHERE tenant_id=$1 AND id=$2")
            .bind(scope.id().as_uuid())
            .bind(u)
            .execute(tx.conn())
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(before, stamp(&db, &scope, u).await);
}

#[sqlx::test(migrations = false)]
async fn strict_admission_and_policy_rpcs_use_authoritative_current_sources(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let request_id = Uuid::now_v7();
    let request = json!({"schemaVersion":1,"requestId":request_id,"actor":{"tenantId":h.a.uuid(),"userId":h.a.admin,"credentialKind":"OIDC"},"action":"ADMIN_RESET","target":{"tenantId":h.b.uuid(),"resource":{"kind":"USER","userId":h.b.admin}}});
    let (status, _) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            None,
            Some(request.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            Some(TOKEN),
            Some(request.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["requestId"], json!(request_id));
    assert_eq!(body["caller"]["platformAdmin"], json!(true));
    let mut pat = request;
    pat["actor"]["credentialKind"] = json!("PAT");
    let (status, _) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            Some(TOKEN),
            Some(pat),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let automatic = json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":h.b.uuid(),"origin":"RUNTIME_USER"});
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/automatic-policy",
            Some(TOKEN),
            Some(automatic),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["value"], json!(true));
    assert_eq!(body["source"]["kind"], json!("PACKAGED_DEFAULT"));
    let mut tx = h.db.begin_tenant(&h.scope(&h.b).await).await.unwrap();
    let setting = Uuid::now_v7();
    sqlx::query("INSERT INTO setting_value(id,tenant_id,scope,key,value,updated_at) VALUES($1,$2,'tenant','identity.auto-invite-on-create','false',clock_timestamp())").bind(setting).bind(h.b.uuid()).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    for (origin, expected, source) in [
        ("RUNTIME_USER", false, "TENANT"),
        ("RUNTIME_FIRST_ADMIN", true, "FIRST_ADMIN_INDEPENDENT"),
    ] {
        let (status, body) = h
            .internal(
                Method::POST,
                "/internal/identity-security/automatic-policy",
                Some(TOKEN),
                Some(json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":h.b.uuid(),"origin":origin})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["value"], json!(expected));
        assert_eq!(body["source"]["kind"], json!(source));
        if !expected {
            assert_eq!(body["source"]["id"], json!(setting));
            assert!(body["source"]["etag"].as_str().unwrap().starts_with('"'));
        }
    }
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/password-policy",
            Some(TOKEN),
            Some(json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":h.b.uuid()})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["values"]["identity.password.dictionary-check"].is_boolean());
    assert_eq!(body["sources"].as_object().unwrap().len(), 5);
}

#[sqlx::test(migrations = false)]
async fn ordinary_runtime_user_creation_commits_canonical_id_only_trigger_with_final_generation(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(&h.b, h.b.admin, "users", json!({"email":"runtime-work@example.test"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = body["data"]["id"].as_str().unwrap();
    let work = &body["data"]["meta"]["identityWork"];
    assert!(Uuid::parse_str(work["id"].as_str().unwrap()).is_ok());
    assert!(!work["subjectGeneration"].as_str().unwrap().is_empty());
    let mut admin = h.tdb.admin().await;
    let queued:Vec<Value>=sqlx::query_scalar("SELECT convert_from(payload,'UTF8')::jsonb FROM outbox WHERE tenant_id=$1 AND kind LIKE 'kn.identity.invitation-requested.%'").bind(h.b.uuid()).fetch_all(&mut admin).await.unwrap();
    let event = queued
        .iter()
        .find(|e| e["payload"]["userId"] == json!(user))
        .unwrap_or_else(|| panic!("canonical creation trigger missing"));
    assert_eq!(event["payload"]["operationId"], work["id"]);
    assert_eq!(event["payload"]["subjectGeneration"], work["subjectGeneration"]);
    assert_eq!(event["payload"]["initiator"]["credentialKind"], json!("OIDC"));
    assert!(event["payload"].get("email").is_none());
}

#[sqlx::test(migrations = false)]
async fn causal_receipt_rolls_back_with_source_and_outlives_relay_without_mutable_provenance(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (tdb, db, scope, _p, user) = initialized(pool, connect).await;
    let emitter = Emitter::new(Outbox::connect(&db).await.unwrap(), || None);
    let work = core_events::invitations::WorkReference {
        id: Uuid::now_v7(),
        subject_generation: stamp(&db, &scope, user).await,
    };
    let initiator = core_events::invitations::Initiator::Pat {
        tenant_id: scope.id().as_uuid(),
        user_id: user,
    };
    let context = kn_nats::EventContext {
        correlation_id: None,
        user_id: Some(user),
    };
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    let _pending = core_events::invitations::emit(
        &emitter,
        &mut tx,
        &context,
        user,
        &work,
        core_events::invitations::Origin::RuntimeUser,
        &initiator,
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM identity_creation_receipt WHERE id=$1")
            .bind(work.id)
            .fetch_one(tx.conn())
            .await
            .unwrap(),
        0
    );
    let pending = core_events::invitations::emit(
        &emitter,
        &mut tx,
        &context,
        user,
        &work,
        core_events::invitations::Origin::RuntimeUser,
        &initiator,
    )
    .await
    .unwrap();
    emitter.outbox().commit(tx, vec![pending]).await.unwrap();
    let mut admin = tdb.admin().await;
    sqlx::query("DELETE FROM outbox WHERE tenant_id=$1")
        .bind(scope.id().as_uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let mut tx = db.begin_tenant(&scope).await.unwrap();
    let source:String=sqlx::query_scalar("SELECT initiator->>'credentialKind' FROM identity_creation_receipt WHERE tenant_id=$1 AND user_id=$2 AND id=$3").bind(scope.id().as_uuid()).bind(user).bind(work.id).fetch_one(tx.conn()).await.unwrap();
    assert_eq!(source, "PAT");
    assert!(
        sqlx::query("UPDATE identity_creation_receipt SET initiator='{\"credentialKind\":\"OIDC\"}' WHERE id=$1")
            .bind(work.id)
            .execute(tx.conn())
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
}
