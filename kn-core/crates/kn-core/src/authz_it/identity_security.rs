//! Actual PostgreSQL semantic generations, rollback, early-guard enforcement and pool1.
use super::*;
use core_identity_data::security;
use kn_db::SchemaName;

/// `user`'s root assignment in `tenant`, the binding an admission's actor names (kn-dev spec p9/07
/// R24), read as the platform.
async fn root_assignment(h: &Harness, tenant: Uuid, user: Uuid) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1")
        .bind(tenant)
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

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
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'first@example.test','INTERNAL','ACTIVE',now())").bind(u).bind(t.as_uuid()).execute(tx.conn()).await.unwrap();
    sqlx::query("SELECT kn_test.root_profile($2, $1, $3)")
        .bind(u)
        .bind(t.as_uuid())
        .bind(p)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (tdb, db, TenantScope::new(t, SchemaName::parse(&schema).unwrap()), p, u)
}
async fn stamp(db: &Db, scope: &TenantScope, user: Uuid) -> String {
    let mut tx = db.begin_tenant(scope, kn_db::NodeBinding::root("test")).await.unwrap();
    tx.security_metadata_shared(scope.id()).await.unwrap();
    let p = security::target(&mut tx, user).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    p.subject_generation
}
#[sqlx::test(migrations = false)]
async fn subject_epochs_reject_aba_and_rollback_without_pool_nesting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (_tdb, db, scope, _p, u) = initialized(pool, connect).await;
    let before = stamp(&db, &scope, u).await;
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
    let committed = stamp(&db, &scope, u).await;
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE identity_user_security SET user_epoch=9223372036854775807 WHERE tenant_id=$1 AND user_id=$2")
        .bind(scope.id().as_uuid())
        .bind(u)
        .execute(tx.conn())
        .await
        .unwrap();
    let overflow = sqlx::query("UPDATE platform_user SET email='exhausted@example.test' WHERE tenant_id=$1 AND id=$2")
        .bind(scope.id().as_uuid())
        .bind(u)
        .execute(tx.conn())
        .await
        .unwrap_err();
    assert_eq!(
        overflow.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("22003")
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        committed,
        stamp(&db, &scope, u).await,
        "epoch exhaustion rolls back the source/counter transaction"
    );
    let mut tx = db
        .begin_platform("test: quiescent restore incarnation rotation")
        .await
        .unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE identity_tenant_security SET incarnation=$2,revision=revision+1 WHERE tenant_id=$1")
        .bind(scope.id().as_uuid())
        .bind(Uuid::now_v7())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_ne!(
        committed,
        stamp(&db, &scope, u).await,
        "restored capabilities cannot retain a rotated incarnation"
    );
}
#[sqlx::test(migrations = false)]
async fn profile_and_grant_epochs_are_transactional_and_unrelated_user_edits_do_not_expire_links(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (_tdb, db, scope, p, u) = initialized(pool, connect).await;
    let before = stamp(&db, &scope, u).await;
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    tx.security_metadata_exclusive(scope.id()).await.unwrap();
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'other@example.test','INTERNAL','ACTIVE',now())").bind(other).bind(scope.id().as_uuid()).execute(tx.conn()).await.unwrap();
    sqlx::query("SELECT kn_test.root_profile($2, $1, $3)")
        .bind(other)
        .bind(scope.id().as_uuid())
        .bind(p)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(before, stamp(&db, &scope, u).await);
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
    for suffix in [
        "admissions",
        "subjects",
        "creation-receipts",
        "automatic-policy",
        "password-policy",
    ] {
        let response = h
            .http
            .post(h.running.url(&format!("/internal/identity-security/{suffix}")))
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers().get("cache-control").unwrap(),
            "no-store",
            "auth failures must not be cached: {suffix}"
        );
    }
    let request_id = Uuid::now_v7();
    let bound = root_assignment(&h, h.a.uuid(), h.a.admin).await;
    let request = json!({"schemaVersion":1,"requestId":request_id,"actor":{"tenantId":h.a.uuid(),"userId":h.a.admin,"orgAssignmentId":bound,"credentialKind":"OIDC"},"action":"ADMIN_RESET","target":{"tenantId":h.b.uuid(),"resource":{"kind":"USER","userId":h.b.admin}}});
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
    for unexpected in [json!(Uuid::now_v7()), Value::Null] {
        let mut malformed = collection.clone();
        malformed["target"]["resource"]["workId"] = unexpected;
        assert_eq!(
            h.internal(
                Method::POST,
                "/internal/identity-security/admissions",
                Some(TOKEN),
                Some(malformed)
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "collection proof must reject unknown fields, including null"
        );
    }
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
    // Kn-dev spec p9/07 R24: a PAT is judged by its binding, as a session is.
    let mut pat = request.clone();
    pat["requestId"] = json!(Uuid::now_v7());
    pat["actor"]["credentialKind"] = json!("PAT");
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            Some(TOKEN),
            Some(pat),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // An actor without its bound assignment is malformed.
    let mut unbound = request;
    unbound["actor"].as_object_mut().unwrap().remove("orgAssignmentId");
    let (status, _) = h
        .internal(
            Method::POST,
            "/internal/identity-security/admissions",
            Some(TOKEN),
            Some(unbound),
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
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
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

/// kn-dev spec p5/04 C16: core answers the version asked for. An absent version is 1, which
/// carries none of version 2's keys; version 2 adds the depth, the refusal limit and the classes,
/// a tenant value with its source.
#[sqlx::test(migrations = false)]
async fn password_policy_observation_answers_the_asked_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let setting = Uuid::now_v7();
    sqlx::query("INSERT INTO setting_value(id,tenant_id,scope,key,value,updated_at) VALUES($1,$2,'tenant','identity.password.required-character-classes','[\"digit\"]',clock_timestamp())").bind(setting).bind(h.b.uuid()).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let ask = |version: Option<u8>| {
        let mut body = json!({"requestId":Uuid::now_v7(),"tenantId":h.b.uuid()});
        if let Some(v) = version {
            body["schemaVersion"] = json!(v);
        }
        h.internal(
            Method::POST,
            "/internal/identity-security/password-policy",
            Some(TOKEN),
            Some(body),
        )
    };
    for version in [None, Some(1)] {
        let (status, body) = ask(version).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["schemaVersion"], json!(1));
        assert_eq!(body["values"].as_object().unwrap().len(), 5);
        assert!(body["values"].get("identity.password.history-depth").is_none());
    }
    let (status, body) = ask(Some(2)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["schemaVersion"], json!(2));
    assert_eq!(body["values"]["identity.password.history-depth"], json!(3));
    assert_eq!(body["values"]["identity.password.history-refusal-limit"], json!(5));
    assert_eq!(
        body["values"]["identity.password.required-character-classes"],
        json!(["digit"])
    );
    assert_eq!(
        body["sources"]["identity.password.required-character-classes"]["kind"],
        json!("TENANT")
    );
    assert_eq!(
        body["sources"]["identity.password.required-character-classes"]["id"],
        json!(setting)
    );
    assert_eq!(
        body["sources"]["identity.password.history-depth"]["kind"],
        json!("PACKAGED_DEFAULT")
    );
    let (status, _) = ask(Some(3)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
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
    assert!(crate::testing::parse_any(work["id"].as_str().unwrap()).is_ok());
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
        json!(stamp(&h.db, &h.scope(&h.b).await, crate::testing::parse_any(user).unwrap()).await)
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
    let emitter = crate::testing::emitter_on(&db).await;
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
        org_node: None,
    };
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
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
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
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
    let profile = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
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
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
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
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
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

#[sqlx::test(migrations = false)]
async fn subjects_return_conservative_facts_for_ineligible_targets_and_missing_epochs_fail_closed(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
    let mut tx =
        h.db.begin_platform("test: current ineligible subject facts")
            .await
            .unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    // No profile: the root assignment goes (kn-dev spec p9/02 C2, the column is its projection).
    sqlx::query("DELETE FROM org_assignment WHERE tenant_id=$1 AND org_node_id=$1 AND user_id=$2")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("UPDATE platform_user SET status='INACTIVE',user_type='PORTAL' WHERE tenant_id=$1 AND id=$2")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("UPDATE tenant SET status='SUSPENDED' WHERE id=$1")
        .bind(h.b.uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let request = json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":h.b.uuid(),"userId":h.b.admin});
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/subjects",
            Some(TOKEN),
            Some(request.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["platformAdmin"],
        json!(true),
        "ineligibility cannot erase target protection"
    );
    assert!(security::generation_matches(
        body["subjectGeneration"].as_str().unwrap(),
        h.b.uuid(),
        h.b.admin
    ));
    for key in ["email", "firstName", "status", "userType"] {
        assert!(body.get(key).is_none());
    }
    let mut tx = h.db.begin_platform("test: missing semantic state").await.unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("DELETE FROM identity_user_security WHERE tenant_id=$1 AND user_id=$2")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/identity-security/subjects",
            Some(TOKEN),
            Some(request),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let mut admin = h.tdb.admin().await;
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity_user_security WHERE tenant_id=$1 AND user_id=$2")
            .bind(h.b.uuid())
            .bind(h.b.admin)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(remaining, 0, "an observation cannot manufacture missing security state");
}

#[sqlx::test(migrations = false)]
async fn malformed_creation_receipts_never_become_authoritative_observations(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    for attack in ["encoding", "foreign-target", "nil-initiator"] {
        let user = Uuid::now_v7();
        let operation = Uuid::now_v7();
        let generation = match attack {
            "encoding" => "A".repeat(130),
            "foreign-target" => {
                security::generation(Uuid::now_v7(), h.a.uuid(), user, 1, 1, Uuid::nil(), 0, 1).unwrap()
            }
            _ => security::generation(Uuid::now_v7(), h.b.uuid(), user, 1, 1, Uuid::nil(), 0, 1).unwrap(),
        };
        let actor = if attack == "nil-initiator" {
            Uuid::nil()
        } else {
            h.a.admin
        };
        let initiator = json!({"credentialKind":"OIDC","tenantId":h.a.uuid(),"userId":actor});
        let mut tx =
            h.db.begin_platform("test: malformed stored causal proof")
                .await
                .unwrap();
        sqlx::query("INSERT INTO identity_creation_receipt(id,tenant_id,user_id,subject_generation,origin,initiator) VALUES($1,$2,$3,$4,'RUNTIME_USER',$5::jsonb)").bind(operation).bind(h.b.uuid()).bind(user).bind(generation).bind(initiator.to_string()).execute(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        let(status,body)=h.internal(Method::POST,"/internal/identity-security/creation-receipts",Some(TOKEN),Some(json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":h.b.uuid(),"userId":user,"operationId":operation}))).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{attack}: {body}");
        assert!(body.get("subjectGeneration").is_none());
    }
}

#[sqlx::test(migrations = false)]
async fn subject_observation_waits_for_writer_then_reads_committed_rc_generation(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.b).await;
    let before = stamp(&h.db, &scope, h.b.admin).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE platform_user SET email='waited-subject@example.test' WHERE tenant_id=$1 AND id=$2")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .execute(writer.conn())
        .await
        .unwrap();
    let read = h.internal(
        Method::POST,
        "/internal/identity-security/subjects",
        Some(TOKEN),
        Some(json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":h.b.uuid(),"userId":h.b.admin})),
    );
    let release = async {
        let mut admin = h.tdb.admin().await;
        tokio::time::timeout(Duration::from_secs(5),async {
            loop {
                let waits:i64=sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=1802400621::oid AND objsubid=2 AND NOT granted AND database=(SELECT oid FROM pg_database WHERE datname=current_database())").fetch_one(&mut admin).await.unwrap();
                if waits>0 {break;} tokio::task::yield_now().await;
            }
        }).await.unwrap();
        writer.commit().await.unwrap();
    };
    let ((status, body), ()) = tokio::join!(read, release);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["subjectGeneration"], json!(before));
    assert_eq!(body["subjectGeneration"], json!(stamp(&h.db, &scope, h.b.admin).await));
}

#[sqlx::test(migrations = false)]
async fn warm_admission_denies_profile_reassignment_and_delayed_api_access_revocation(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let bound = root_assignment(&h, h.b.uuid(), h.b.admin).await;
    let request = json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"actor":{"tenantId":h.b.uuid(),"userId":h.b.admin,"orgAssignmentId":bound,"credentialKind":"OIDC"},"action":"ADMIN_RESET","target":{"tenantId":h.b.uuid(),"resource":{"kind":"USER","userId":Uuid::now_v7()}}});
    let path = "/internal/identity-security/admissions";
    assert_eq!(
        h.internal(Method::POST, path, Some(TOKEN), Some(request.clone()))
            .await
            .0,
        StatusCode::OK
    );
    let original = h.profile(&h.b, "System Administrator").await;
    let standard = h.profile(&h.b, "Standard User").await;
    let mut tx =
        h.db.begin_platform("test: principal cache remains warm across profile edit")
            .await
            .unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("SELECT kn_test.root_profile($1, $2, $3)")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .bind(standard)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        h.internal(Method::POST, path, Some(TOKEN), Some(request.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN,
        "current profile must override a warm principal/bundle"
    );
    let mut tx =
        h.db.begin_platform("test: restore current caller profile")
            .await
            .unwrap();
    tx.security_metadata_exclusive(h.b.id).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("SELECT kn_test.root_profile($1, $2, $3)")
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .bind(original)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        h.internal(Method::POST, path, Some(TOKEN), Some(request.clone()))
            .await
            .0,
        StatusCode::OK
    );
    // Hold actual relay partition rows: no fictitious public fault API or cached-policy fill.
    let mut relay =
        h.db.begin_platform("test: pause admission revocation notification")
            .await
            .unwrap();
    sqlx::query("SELECT partition FROM outbox_partition ORDER BY partition FOR UPDATE")
        .execute(relay.conn())
        .await
        .unwrap();
    let mut writer =
        h.db.begin_platform("test: committed API_ACCESS revoke before A")
            .await
            .unwrap();
    writer.security_metadata_exclusive(h.b.id).await.unwrap();
    let access:Uuid=sqlx::query_scalar("SELECT id FROM profile_system_permission WHERE tenant_id=$1 AND profile_id=$2 AND permission_name='API_ACCESS'").bind(h.b.uuid()).bind(original).fetch_one(writer.conn()).await.unwrap();
    let actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
    let write = h
        .pipeline
        .delete(
            &mut Tx::PlatformFor(&mut writer, h.b.id),
            &Request::testing(&actor, None, None),
            h.registry.get("profile-system-permissions").unwrap(),
            access,
            true,
        )
        .await
        .unwrap();
    h.emitter.outbox().commit_platform(writer, write.pending).await.unwrap();
    let (status, body) = h.internal(Method::POST, path, Some(TOKEN), Some(request)).await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "SQL head must fence locally usable old grants: {body}"
    );
    assert!(body.get("caller").is_none());
    relay.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn simultaneous_user_disable_and_grant_revoke_preserve_one_usable_administrator(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.grants.grant(&PLATFORM, None, h.b.uuid(), h.b.admin).await.unwrap();
    let grant = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM platform_admin WHERE grantee_tenant_id=$1 AND grantee_user_id=$2 AND revoked_at IS NULL",
        )
        .bind(h.b.uuid())
        .bind(h.b.admin)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    let mut barrier =
        h.db.begin_platform("test: hold last-admin serialization point")
            .await
            .unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(barrier.conn())
        .await
        .unwrap();
    let first_id = h.a.admin.to_string();
    let remove = h.patch(&h.a, h.a.admin, "users", &first_id, json!({"status":"INACTIVE"}));
    let revoke = h.grants.revoke(&PLATFORM, None, grant);
    let release = async {
        let mut admin = h.tdb.admin().await;
        tokio::time::timeout(Duration::from_secs(5),async{loop{
            let waits:i64=sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=1802395489::oid AND objid=1684892014::oid AND objsubid=1 AND NOT granted AND database=(SELECT oid FROM pg_database WHERE datname=current_database())").fetch_one(&mut admin).await.unwrap();
            if waits>=2{break;}tokio::task::yield_now().await;
        }}).await.unwrap();
        barrier.rollback().await.unwrap();
    };
    let (first, second, ()) = tokio::join!(remove, revoke, release);
    let outcomes = [
        first.0,
        second
            .as_ref()
            .map(|_| StatusCode::NO_CONTENT)
            .unwrap_or_else(|e| e.status()),
    ];
    assert_eq!(
        outcomes.iter().filter(|s| **s == StatusCode::CONFLICT).count(),
        1,
        "{first:?} {second:?}"
    );
    assert_eq!(
        outcomes.iter().filter(|s| s.is_success()).count(),
        1,
        "{first:?} {second:?}"
    );
    let mut admin = h.tdb.admin().await;
    let remaining:i64=sqlx::query_scalar("SELECT count(*) FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=p.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS')").fetch_one(&mut admin).await.unwrap();
    assert_eq!(remaining, 1);
}

#[sqlx::test(migrations = false)]
async fn public_pat_and_oidc_creations_preserve_verified_origin_for_user_and_first_admin(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    for amr in ["pat", "oidc"] {
        for first_admin in [false, true] {
            let (tenant, actor, path, document) = if first_admin {
                (
                    &h.a,
                    h.a.admin,
                    format!("/{}/api/admin/tenants", h.a.slug),
                    json!({"data":{"type":"tenants","attributes":{"slug":format!("origin-{amr}"),"name":"Origin proof","adminEmail":format!("first-{amr}@origin.example.test")}}}),
                )
            } else {
                (
                    &h.b,
                    h.b.admin,
                    format!("/{}/api/users", h.b.slug),
                    json!({"data":{"type":"users","attributes":{"email":format!("user-{amr}@origin.example.test")}}}),
                )
            };
            let now = jiff::Timestamp::now().as_second();
            let assertion=h.running.sign_bound(&json!({"iss":kn_service::assertion::ISSUER,"aud":crate::AUDIENCE,"iat":now,"exp":now+30,"tid":tenant.uuid(),"sub":actor,"amr":amr,"htm":"POST","htu":path}));
            let response = h
                .http
                .post(h.running.url(&path))
                .header(kn_service::assertion::HEADER, assertion)
                .header("content-type", "application/vnd.api+json")
                .body(document.to_string())
                .send()
                .await
                .unwrap();
            let (status, body) = read_exact(response).await;
            assert_eq!(status, StatusCode::CREATED, "{amr} firstAdmin={first_admin}: {body}");
            let (target, user, work) = if first_admin {
                (
                    body["data"]["id"].clone(),
                    body["meta"]["adminUserId"].clone(),
                    &body["meta"]["adminIdentityWork"],
                )
            } else {
                (
                    json!(h.b.uuid()),
                    body["data"]["id"].clone(),
                    &body["data"]["meta"]["identityWork"],
                )
            };
            let user = h.registry.prefixes().stored("users", user.as_str().unwrap()).unwrap();
            let target = crate::testing::parse_any(target.as_str().unwrap()).unwrap();
            let(status,receipt)=h.internal(Method::POST,"/internal/identity-security/creation-receipts",Some(TOKEN),Some(json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"tenantId":target,"userId":user,"operationId":work["id"]}))).await;
            assert_eq!(status, StatusCode::OK, "{receipt}");
            assert_eq!(receipt["initiator"]["credentialKind"], json!(amr.to_ascii_uppercase()));
            assert_eq!(receipt["initiator"]["tenantId"], json!(tenant.uuid()));
            assert_eq!(receipt["initiator"]["userId"], json!(actor));
            assert_eq!(
                receipt["origin"],
                json!(if first_admin {
                    "RUNTIME_FIRST_ADMIN"
                } else {
                    "RUNTIME_USER"
                })
            );
            assert_eq!(receipt["subjectGeneration"], work["subjectGeneration"]);
            let target_tenant = TenantId::from_uuid(target).unwrap();
            let target_user = user;
            let mut observation =
                h.db.begin_platform_read("test: final source generation after profile effects")
                    .await
                    .unwrap();
            observation.security_metadata_shared(target_tenant).await.unwrap();
            let current = security::target_in_platform(&mut observation, target_tenant, target_user)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                work["subjectGeneration"],
                json!(current.subject_generation),
                "all legitimate profile/package effects precede source generation"
            );
            observation.rollback().await.unwrap();
            assert!(receipt.get("email").is_none());
        }
    }
}

#[sqlx::test(migrations = false)]
async fn actual_prepared_user_write_rejects_late_footprint_and_rolls_back_prior_effects(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use core_api::Gate as _;
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.b).await;
    let before = stamp(&h.db, &scope, h.b.admin).await;
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let authorization = Arc::new(core_authz::runtime::TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    authorization.load_all().await.unwrap();
    let settings = crate::settings::over(&h.db, &tenants);
    let auth = core_authz::caller::Authenticator::new(
        kn_service::assertion::Verifier::new(h.running.signer.keys(), crate::AUDIENCE),
        tenants,
        h.db.clone(),
    )
    .with_authorization(authorization.clone());
    let gate = core_authz::RecordGate::new(auth, h.db.clone())
        .with_authorization(authorization, settings)
        .with_security_preparation(Arc::new(h.db.security_preparation_for_testing()));
    let target = h.b.admin.to_string();
    let path = format!("/{}/api/users/{target}", h.b.slug);
    let mut head = core_settings::api::RequestHead {
        method: Method::PATCH,
        uri: path.parse().unwrap(),
        headers: Default::default(),
    };
    head.headers.insert(
        kn_service::assertion::HEADER,
        h.running
            .assertion(h.b.uuid(), Some(h.b.admin), "PATCH", &path)
            .parse()
            .unwrap(),
    );
    let identity = gate.identify(&head).await.unwrap();
    let (mut tx, evidence) = gate
        .begin_write(
            &h.db,
            &identity,
            scope.clone(),
            "users",
            Some(&target),
            core_api::records::Operation::Update,
        )
        .await
        .unwrap();
    let pipeline = h.pipeline.with_user_authorization(evidence);
    let actor = Actor::User {
        tenant_id: h.b.id,
        user_id: h.b.admin,
        via: None,
        credential: Default::default(),
    };
    let request = Request::testing(&actor, None, None);
    pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            h.registry.get(USERS).unwrap(),
            h.b.admin,
            record(json!({"email":"must-rollback@example.test"})),
        )
        .await
        .unwrap();
    let late = pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            h.registry.get(USERS).unwrap(),
            Uuid::now_v7(),
            record(json!({"email":"unknown-footprint@example.test"})),
        )
        .await
        .unwrap_err();
    assert!(matches!(&late, WriteError::Internal(_)), "{late:?}");
    assert!(late.to_string().contains("expanded its prepared footprint"));
    tx.rollback().await.unwrap();
    assert_eq!(
        before,
        stamp(&h.db, &scope, h.b.admin).await,
        "late plan expansion rolls back prior source/counter effects"
    );
    let mut admin = h.tdb.admin().await;
    let changed:i64=sqlx::query_scalar("SELECT count(*) FROM platform_user WHERE tenant_id=$1 AND email IN ('must-rollback@example.test','unknown-footprint@example.test')").bind(h.b.uuid()).fetch_one(&mut admin).await.unwrap();
    assert_eq!(changed, 0);
}

#[sqlx::test(migrations = false)]
async fn package_cannot_invalidate_the_last_administrators_system_grants(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    for permission in ["API_ACCESS", "MANAGE_USERS"] {
        let before = stamp(&h.db, &h.scope(&h.a).await, h.a.admin).await;
        let mut files: Vec<(String, String)> = core_model::package::CORE_FILES
            .iter()
            .map(|(path, text)| ((*path).into(), (*text).into()))
            .collect();
        let permissions = files
            .iter_mut()
            .find(|(path, _)| path == "records/permissions.json")
            .unwrap();
        let mut records: Value = serde_json::from_str(&permissions.1).unwrap();
        records["records"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["name"] == permission)
            .unwrap()["platformOnly"] = json!(true);
        permissions.1 = records.to_string();
        let grants = files
            .iter_mut()
            .find(|(path, _)| path == "records/profile-system-permissions.json")
            .unwrap();
        let mut records: Value = serde_json::from_str(&grants.1).unwrap();
        records["records"]
            .as_array_mut()
            .unwrap()
            .retain(|row| row["permissionName"] != permission);
        grants.1 = records.to_string();
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        let package = core_model::Package::parse(
            &refs,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        let resources = h
            .registry
            .platform_resources()
            .map(|(resource, _)| resource.clone())
            .collect();
        let registry = SystemCollectionRegistry::build(
            package,
            resources,
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        let loader = Loader::new(Arc::new(registry), h.emitter.clone());
        let mut tx =
            h.db.begin_platform("test: package API_ACCESS catalogue restriction")
                .await
                .unwrap();
        let result = loader.install(&mut tx, h.a.id, &mut Vec::new()).await;
        assert!(
            result.is_err(),
            "accepted catalogue with retained ungrantable {permission} rows"
        );
        let error = result.unwrap_err();
        assert!(
            matches!(&error,WriteError::Conflict{code,..} if *code==LAST),
            "{error:?}"
        );
        tx.rollback().await.unwrap();
        assert_eq!(before, stamp(&h.db, &h.scope(&h.a).await, h.a.admin).await);
        let mut admin = h.tdb.admin().await;
        let restricted: bool =
            sqlx::query_scalar("SELECT platform_only FROM permission WHERE tenant_id=$1 AND name=$2")
                .bind(h.a.uuid())
                .bind(permission)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert!(
            !restricted,
            "catalogue/profile changes must not strand the final administrator"
        );
    }
}
#[sqlx::test(migrations = false)]
async fn creation_protection_proof_is_bound_to_generated_user_transaction_and_tenant(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use core_api::Gate as _;
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.a).await;
    let foreign = h.scope(&h.b).await;
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let authorization = Arc::new(core_authz::runtime::TenantAuthorization::new(
        h.db.clone(),
        (*h.registry).clone(),
        h.nats.clone(),
    ));
    authorization.load_all().await.unwrap();
    let settings = crate::settings::over(&h.db, &tenants);
    let auth = core_authz::caller::Authenticator::new(
        kn_service::assertion::Verifier::new(h.running.signer.keys(), crate::AUDIENCE),
        tenants,
        h.db.clone(),
    )
    .with_authorization(authorization.clone());
    let gate = core_authz::RecordGate::new(auth, h.db.clone())
        .with_authorization(authorization, settings)
        .with_security_preparation(Arc::new(h.db.security_preparation_for_testing()));
    let path = format!("/{}/api/users", h.a.slug);
    let mut head = core_settings::api::RequestHead {
        method: Method::POST,
        uri: path.parse().unwrap(),
        headers: Default::default(),
    };
    head.headers.insert(
        kn_service::assertion::HEADER,
        h.running
            .assertion(h.a.uuid(), Some(h.a.admin), "POST", &path)
            .parse()
            .unwrap(),
    );
    let identity = gate.identify(&head).await.unwrap();
    let (mut tx, evidence) = gate
        .begin_write(
            &h.db,
            &identity,
            scope.clone(),
            USERS,
            None,
            core_api::records::Operation::Create,
        )
        .await
        .unwrap();
    let pipeline = h.pipeline.with_user_authorization(evidence.clone());
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    let written = pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &Request::testing(&actor, None, None),
            h.registry.get(USERS).unwrap(),
            record(json!({"email":"bound-source@example.test"})),
        )
        .await
        .unwrap();
    let user = crate::testing::parse_any(written.record["id"].as_str().unwrap()).unwrap();
    let created = written.creation_identity().unwrap();
    assert!(gate.invitation_source_unprotected(&tx, evidence.as_deref(), created, user));
    assert!(
        !gate.invitation_source_unprotected(&tx, evidence.as_deref(), created, h.a.admin),
        "a protected existing user is not the source-generated target"
    );
    assert!(!gate.invitation_source_unprotected(&tx, None, created, user));
    let forbidden = sqlx::query("INSERT INTO platform_admin(id,grantee_tenant_id,grantee_user_id) VALUES($1,$2,$3)")
        .bind(Uuid::now_v7())
        .bind(h.a.uuid())
        .bind(user)
        .execute(tx.conn())
        .await
        .unwrap_err();
    assert_eq!(
        forbidden.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("42501"),
        "narrowed source cannot gain same-Tx platform protection"
    );
    tx.rollback().await.unwrap();
    let mut wrong_tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    wrong_tx.security_metadata_shared(scope.id()).await.unwrap();
    assert!(!gate.invitation_source_unprotected(&wrong_tx, evidence.as_deref(), created, user));
    wrong_tx.rollback().await.unwrap();
    let mut wrong_tenant =
        h.db.begin_tenant(&foreign, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    wrong_tenant.security_metadata_shared(foreign.id()).await.unwrap();
    assert!(!gate.invitation_source_unprotected(&wrong_tenant, evidence.as_deref(), created, user));
    wrong_tenant.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn guarded_target_projects_exact_current_lifecycle_timestamps_and_rejects_invalid_clocks(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (_tdb, db, scope, _profile, user) = initialized(pool, connect).await;
    let mut source = crate::testing::security_fixture_tx(&db, &[scope.id()]).await;
    sqlx::query("UPDATE platform_user SET status_changed_at='2001-02-03T04:05:06.123456Z'::timestamptz WHERE tenant_id=$1 AND id=$2").bind(scope.id().as_uuid()).bind(user).execute(source.conn()).await.unwrap();
    sqlx::query("UPDATE tenant SET status_changed_at='2000-02-03T04:05:06.654321Z'::timestamptz WHERE id=$1")
        .bind(scope.id().as_uuid())
        .execute(source.conn())
        .await
        .unwrap();
    source.commit().await.unwrap();
    let mut unguarded = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    assert!(security::target(&mut unguarded, user).await.is_err());
    unguarded.rollback().await.unwrap();
    let mut observation = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    observation.security_metadata_shared(scope.id()).await.unwrap();
    let before = security::target(&mut observation, user).await.unwrap().unwrap();
    assert_eq!(
        before.user_status_changed_at,
        "2001-02-03T04:05:06.123456Z".parse::<jiff::Timestamp>().unwrap()
    );
    assert_eq!(
        before.tenant_status_changed_at,
        "2000-02-03T04:05:06.654321Z".parse::<jiff::Timestamp>().unwrap()
    );
    assert_eq!(before.status, "ACTIVE");
    assert!(before.tenant_active);
    observation.rollback().await.unwrap();
    // Actual guarded away-and-back commits retain ACTIVE while advancing stored lifecycle
    // facts and generation. Identity must compare these fresh facts in its final B.
    for (user_status, tenant_status) in [("INACTIVE", "SUSPENDED"), ("ACTIVE", "ACTIVE")] {
        let mut writer = crate::testing::security_fixture_tx(&db, &[scope.id()]).await;
        sqlx::query("UPDATE platform_user SET status=$3 WHERE tenant_id=$1 AND id=$2")
            .bind(scope.id().as_uuid())
            .bind(user)
            .bind(user_status)
            .execute(writer.conn())
            .await
            .unwrap();
        sqlx::query("UPDATE tenant SET status=$2 WHERE id=$1")
            .bind(scope.id().as_uuid())
            .bind(tenant_status)
            .execute(writer.conn())
            .await
            .unwrap();
        writer.commit().await.unwrap();
    }
    let mut observation = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    observation.security_metadata_shared(scope.id()).await.unwrap();
    let current = security::target(&mut observation, user).await.unwrap().unwrap();
    assert_eq!(current.status, "ACTIVE");
    assert!(current.tenant_active);
    assert!(current.user_status_changed_at > before.user_status_changed_at);
    assert!(current.tenant_status_changed_at > before.tenant_status_changed_at);
    assert_ne!(current.subject_generation, before.subject_generation);
    observation.rollback().await.unwrap();
    for invalid in ["infinity", "-infinity", "10000-01-01T00:00:00Z"] {
        let mut fault = crate::testing::security_fixture_tx(&db, &[scope.id()]).await;
        sqlx::query("UPDATE platform_user SET status_changed_at=$3::timestamptz WHERE tenant_id=$1 AND id=$2")
            .bind(scope.id().as_uuid())
            .bind(user)
            .bind(invalid)
            .execute(fault.conn())
            .await
            .unwrap();
        assert!(
            security::target_in_platform(&mut fault, scope.id(), user)
                .await
                .is_err(),
            "invalid user timestamp must fail closed: {invalid}"
        );
        fault.rollback().await.unwrap();
        let mut fault = crate::testing::security_fixture_tx(&db, &[scope.id()]).await;
        sqlx::query("UPDATE tenant SET status_changed_at=$2::timestamptz WHERE id=$1")
            .bind(scope.id().as_uuid())
            .bind(invalid)
            .execute(fault.conn())
            .await
            .unwrap();
        assert!(
            security::target_in_platform(&mut fault, scope.id(), user)
                .await
                .is_err(),
            "invalid tenant timestamp must fail closed: {invalid}"
        );
        fault.rollback().await.unwrap();
    }
}

/// Spec p2/17 F06: a provision that fails at its receipt leaves no tenant, no receipt and no
/// trigger, so no work can ever appear; the same request then commits with its reference.
#[sqlx::test(migrations = false)]
async fn a_failed_provision_leaves_no_trigger_or_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let create = json!({"data": {"type": "tenants", "attributes": {
        "slug": "tenant-rollback", "name": "Rollback", "adminEmail": "admin@rollback.example.com"}}});
    let path = admin_path(&h.a, "tenants");
    let mut admin = h.tdb.admin().await;
    let triggers = "SELECT count(*) FROM public.outbox WHERE kind LIKE 'kn.identity.invitation-requested.%'";
    let before: i64 = sqlx::query_scalar(triggers).fetch_one(&mut admin).await.unwrap();
    sqlx::query("CREATE FUNCTION reject_receipt_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic receipt failure'; END $$")
        .execute(&mut admin).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_receipt_fixture AFTER INSERT ON identity_creation_receipt FOR EACH ROW EXECUTE FUNCTION reject_receipt_fixture()")
        .execute(&mut admin).await.unwrap();
    drop(admin);
    let (status, body) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(create.clone()))
        .await;
    assert!(status.is_server_error(), "{status} {body}");
    let mut admin = h.tdb.admin().await;
    let tenants: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant WHERE slug='tenant-rollback'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(tenants, 0);
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM identity_creation_receipt")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(receipts, 0);
    let after: i64 = sqlx::query_scalar(triggers).fetch_one(&mut admin).await.unwrap();
    assert_eq!(after, before, "no canonical trigger outlives the rollback");
    sqlx::query("DROP TRIGGER reject_receipt_fixture ON identity_creation_receipt")
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(create)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["meta"]["adminIdentityWork"]["id"].is_string());
}

/// Spec p2/17 F17: exact work admission binds the id without reading Identity's tables, and a
/// caller who cannot select the tenant is refused for a real or random id alike.
#[sqlx::test(migrations = false)]
async fn work_admission_binds_the_exact_id_and_refuses_foreign_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a_bound = root_assignment(&h, h.a.uuid(), h.a.admin).await;
    let b_bound = root_assignment(&h, h.b.uuid(), h.b.admin).await;
    let admission = |actor_tenant: Uuid, actor: Uuid, target: Uuid, resource: Value| json!({"schemaVersion":1,"requestId":Uuid::now_v7(),"actor":{"tenantId":actor_tenant,"userId":actor,"orgAssignmentId":if actor_tenant == h.a.uuid() { a_bound } else { b_bound },"credentialKind":"OIDC"},"action":"VIEW_DELIVERY_WORK","target":{"tenantId":target,"resource":resource}});
    let path = "/internal/identity-security/admissions";
    let work = Uuid::now_v7();
    let resource = json!({"kind":"DELIVERY_WORK","workId":work});
    let own = admission(h.a.uuid(), h.a.admin, h.a.uuid(), resource.clone());
    let (status, body) = h.internal(Method::POST, path, Some(TOKEN), Some(own)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["target"]["resource"], resource);
    let wrong = json!({"kind":"DELIVERY_WORK","userId":h.a.admin});
    let (status, _) = h
        .internal(
            Method::POST,
            path,
            Some(TOKEN),
            Some(admission(h.a.uuid(), h.a.admin, h.a.uuid(), wrong)),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a work resource never carries a user id"
    );
    let foreign = admission(h.b.uuid(), h.b.admin, h.a.uuid(), resource);
    let (status, body) = h.internal(Method::POST, path, Some(TOKEN), Some(foreign)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.get("caller").is_none(), "no facts on a refusal");
}
