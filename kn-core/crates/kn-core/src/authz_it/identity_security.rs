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
    // Coarse collection admission permits only authenticated 404 handling: no
    // fabricated UUID or resource lookup is needed for a malformed work ID.
    let mut collection = request.clone();
    collection["action"] = json!("VIEW_DELIVERY_WORK");
    collection["target"]["resource"] = json!({"kind":"DELIVERY_WORK_COLLECTION"});
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            Some(TOKEN),
            Some(collection.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["target"]["resource"], collection["target"]["resource"]);
    collection["action"] = json!("ADMIN_RESET");
    let (status, _) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            Some(TOKEN),
            Some(collection),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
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
    drop(admin);
    assert_eq!(
        work["subjectGeneration"],
        json!(stamp(&h.db, &h.scope(&h.b).await, Uuid::parse_str(user).unwrap()).await)
    );
    let request_id = Uuid::now_v7();
    let mut receipt =
        json!({"schemaVersion":1,"requestId":request_id,"tenantId":h.b.uuid(),"userId":user,"operationId":work["id"]});
    let (status, observed) = h
        .internal(
            Method::POST,
            "/internal/identity-security/creation-receipts",
            Some(TOKEN),
            Some(receipt.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{observed}");
    assert_eq!(observed["requestId"], json!(request_id));
    assert_eq!(observed["subjectGeneration"], work["subjectGeneration"]);
    assert_eq!(observed["origin"], json!("RUNTIME_USER"));
    receipt["userId"] = json!(h.b.admin);
    assert_eq!(
        h.internal(
            Method::POST,
            "/internal/identity-security/creation-receipts",
            Some(TOKEN),
            Some(receipt)
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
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

#[sqlx::test(migrations = false)]
async fn production_user_preparation_and_grant_holder_hook_complete_with_one_shared_pool_connection(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::with_pool_limit(pool, connect, Some(1)).await;
    let (status, body) = h
        .post(&h.b, h.b.admin, "users", json!({"email":"pool-one@example.test"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = body["data"]["id"].as_str().unwrap();
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "users",
            user,
            json!({"email":"pool-one-updated@example.test"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            "users",
            &h.a.admin.to_string(),
            json!({"status":"INACTIVE"}),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST));
}

#[sqlx::test(migrations = false)]
async fn two_of_two_concurrent_production_user_disables_keep_one_effective_administrator(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, h.b.uuid(), h.b.admin).await.unwrap();
    let a = h.a.admin.to_string();
    let b = h.b.admin.to_string();
    let (first, second) = tokio::join!(
        h.patch(&h.a, h.a.admin, "users", &a, json!({"status":"INACTIVE"})),
        h.patch(&h.b, h.b.admin, "users", &b, json!({"status":"INACTIVE"}))
    );
    let outcomes = [first.0, second.0];
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::OK).count(),
        1,
        "{first:?} {second:?}"
    );
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::CONFLICT).count(),
        1,
        "{first:?} {second:?}"
    );
    let mut admin = h.tdb.admin().await;
    let remaining:i64=sqlx::query_scalar("SELECT count(*) FROM platform_admin g JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN tenant t ON t.id=g.grantee_tenant_id WHERE g.revoked_at IS NULL AND u.status='ACTIVE' AND t.status='ACTIVE'").fetch_one(&mut admin).await.unwrap();
    assert_eq!(remaining, 1);
}

async fn custom_administrator_profile(h: &Harness, t: &T, name: &str) -> (Uuid, String) {
    let (status, body) = h.post(t, t.admin, "profiles", json!({"name":name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = Uuid::parse_str(body["data"]["id"].as_str().unwrap()).unwrap();
    let mut api = String::new();
    for permission in ["API_ACCESS", "MANAGE_USERS", "CUSTOMIZE_APPLICATION"] {
        let (status, body) = h
            .post(
                t,
                t.admin,
                "profile-system-permissions",
                json!({"profileId":profile,"permissionName":permission}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        if permission == "API_ACCESS" {
            api = body["data"]["id"].as_str().unwrap().into();
        }
    }
    (profile, api)
}
#[sqlx::test(migrations = false)]
async fn sole_usable_administrator_cannot_drop_profile_or_revoke_own_api_access_and_rollback_preserves_generation(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let (profile, access) = custom_administrator_profile(&h, &h.a, "Sole usable").await;
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            "users",
            &h.a.admin.to_string(),
            json!({"profileId":profile}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let scope = h.scope(&h.a).await;
    let before = stamp(&h.db, &scope, h.a.admin).await;
    let (status, body) = h.delete(&h.a, h.a.admin, "profile-system-permissions", &access).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST));
    assert_eq!(before, stamp(&h.db, &scope, h.a.admin).await);
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            "users",
            &h.a.admin.to_string(),
            json!({"profileId":null}),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST));
    assert_eq!(before, stamp(&h.db, &scope, h.a.admin).await);
}
#[sqlx::test(migrations = false)]
async fn parallel_two_of_two_api_access_revocations_leave_one_usable_administrator(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, h.b.uuid(), h.b.admin).await.unwrap();
    let (a, aa) = custom_administrator_profile(&h, &h.a, "A usable").await;
    let (b, bb) = custom_administrator_profile(&h, &h.b, "B usable").await;
    assert_eq!(
        h.patch(&h.a, h.a.admin, "users", &h.a.admin.to_string(), json!({"profileId":a}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        h.patch(&h.b, h.b.admin, "users", &h.b.admin.to_string(), json!({"profileId":b}))
            .await
            .0,
        StatusCode::OK
    );
    let (first, second) = tokio::join!(
        h.delete(&h.a, h.a.admin, "profile-system-permissions", &aa),
        h.delete(&h.b, h.b.admin, "profile-system-permissions", &bb)
    );
    let outcomes = [first.0, second.0];
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::NO_CONTENT).count(),
        1,
        "{first:?} {second:?}"
    );
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::CONFLICT).count(),
        1,
        "{first:?} {second:?}"
    );
    let mut admin = h.tdb.admin().await;
    let remaining:i64=sqlx::query_scalar("SELECT count(*) FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=p.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS')").fetch_one(&mut admin).await.unwrap();
    assert_eq!(remaining, 1);
}

#[sqlx::test(migrations = false)]
async fn parallel_two_of_two_profile_removals_leave_one_usable_administrator(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, h.b.uuid(), h.b.admin).await.unwrap();
    let first_id = h.a.admin.to_string();
    let second_id = h.b.admin.to_string();
    let (first, second) = tokio::join!(
        h.patch(&h.a, h.a.admin, "users", &first_id, json!({"profileId":null})),
        h.patch(&h.b, h.b.admin, "users", &second_id, json!({"profileId":null}))
    );
    let outcomes = [first.0, second.0];
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::OK).count(),
        1,
        "{first:?} {second:?}"
    );
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::CONFLICT).count(),
        1,
        "{first:?} {second:?}"
    );
    let mut admin = h.tdb.admin().await;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=p.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS')").fetch_one(&mut admin).await.unwrap();
    assert_eq!(remaining, 1);
}
