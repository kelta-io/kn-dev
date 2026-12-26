//! Spec p2/01 (personal access tokens) on the core process as `serve` wires it: the self-service
//! and admin API, the store's rules, the revocation marker, the deactivation stage, the internal
//! lookup and last-use routes, and the `security` lines (§6 test map, kn-core rows).

use core_identity_data::pats::{self, Limits, MarkerTx, PatError, RevokeReason};
use futures::StreamExt as _;
use kn_nats::{Nats, NatsOptions};
use sha2::{Digest as _, Sha256};

use super::*;

fn own_tokens(tenant: &T) -> String {
    format!("/{}/api/me/tokens", tenant.slug)
}

fn user_tokens(tenant: &T, user: Uuid) -> String {
    format!("/{}/api/admin/users/{user}/tokens", tenant.slug)
}

fn in_days(days: i64) -> String {
    (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * days)).to_string()
}

fn mint_body(name: &str) -> Value {
    json!({"data": {"type": "personal-access-tokens", "attributes": {"name": name, "expiresAt": in_days(1)}}})
}

fn attributes(name: &str) -> serde_json::Map<String, Value> {
    mint_body(name)["data"]["attributes"].as_object().unwrap().clone()
}

fn sha256_hex(token: &str) -> String {
    kn_revocation::sha256_hex(&Sha256::digest(token.as_bytes()).into())
}

impl Harness {
    /// A minted token's id and the token, through the API as `user`.
    async fn mint(&self, path: &str, tenant: &T, user: Uuid, name: &str) -> (Uuid, String) {
        let (status, body) = self
            .call(Method::POST, path, tenant, Some(user), Some(mint_body(name)))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
        (id, body["data"]["attributes"]["token"].as_str().unwrap().to_owned())
    }

    /// The marker key `pat.<sha256>` of `token` in `KN_REVOCATIONS`, waited for up to 10 s.
    async fn marker(&self, token: &str) -> Option<Value> {
        self.marker_key(format!("pat.{}", sha256_hex(token))).await
    }

    /// The marker key `pid.<id>` of the token `id` (kn-dev spec p5/01 C15), waited for up to 10 s.
    async fn pid_marker(&self, id: Uuid) -> Option<Value> {
        self.marker_key(kn_revocation::pat_id_key(&id.to_string())).await
    }

    async fn marker_key(&self, key: String) -> Option<Value> {
        let client = Nats::connect(&self._server.config(), "pat-marker", NatsOptions::default()).unwrap();
        client.wait_connected(Duration::from_secs(10)).await.unwrap();
        let kv = client.jetstream().get_key_value("KN_REVOCATIONS").await.unwrap();
        for _ in 0..100 {
            if let Some(value) = kv.get(&key).await.unwrap() {
                return Some(serde_json::from_slice(&value).unwrap());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        None
    }
}

fn audit_of(h: &Harness) -> pats::Audit<'_> {
    pats::Audit {
        queue: h.emitter.audit().unwrap(),
        correlation_id: None,
        client: None,
    }
}

/// R2, C1, C8, C9: a mint answers the token once as a `personal-access-tokens` resource
/// (`no-store`, `Location`, `createdBy` a relationship); only the hash is stored; the list never
/// holds the token; a revoke is `204`, keeps the row and writes the marker.
#[sqlx::test(migrations = false)]
async fn only_the_hash_is_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = own_tokens(&h.a);
    let response = h
        .send(Method::POST, &path, &h.a, Some(h.a.admin), Some(mint_body("nightly")))
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["content-type"], "application/vnd.api+json");
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let (_, body) = read_exact(response).await;
    let data = &body["data"];
    assert_eq!(data["type"], "personal-access-tokens");
    assert_eq!(body["jsonapi"]["version"], "1.1");
    assert_eq!(data["links"]["self"], location.as_str());
    assert_eq!(location, format!("{path}/{}", data["id"].as_str().unwrap()));
    assert_eq!(
        data["relationships"]["createdBy"]["data"],
        json!({"type": "users", "id": h.registry.prefixes().wire("users", &h.a.admin.to_string())})
    );
    let token = data["attributes"]["token"].as_str().unwrap().to_owned();
    assert!(pats::is_token_shape(&token));
    assert_eq!(data["attributes"]["tokenPrefix"], &token[..8]);
    assert!(data["attributes"]["lastUsedAt"].is_null());
    let wire_id = data["id"].as_str().unwrap();
    assert!(wire_id.starts_with("pat_"));
    let id = crate::testing::parse_any(wire_id).unwrap();

    // The row holds the hash (32 bytes) and nothing else of the token (C9).
    let mut admin = h.tdb.admin().await;
    let (hash, row): (Vec<u8>, String) =
        sqlx::query_as("SELECT token_hash, row_to_json(t)::text FROM personal_access_token t WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(hash, Sha256::digest(token.as_bytes()).to_vec());
    assert!(!row.contains(&token[8..]), "the stored row holds no token");

    // The list and the read never hold the token.
    let (status, list) = read_exact(h.send_exact(Method::GET, &path, &h.a, Some(h.a.admin), None).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    assert_eq!(list["data"][0]["id"], wire_id);
    assert!(!list.to_string().contains(&token));
    let (status, one) = read_exact(h.send_exact(Method::GET, &location, &h.a, Some(h.a.admin), None).await).await;
    assert_eq!(status, StatusCode::OK);
    assert!(one["data"]["attributes"].get("token").is_none());
    assert_eq!(one["data"]["id"], wire_id);
    for (invalid, reason) in [
        (id.to_string(), "bareUuid"),
        (h.registry.prefixes().wire("users", &id.to_string()), "wrongIdPrefix"),
        ("bad-id".into(), "malformed"),
    ] {
        let target = format!("{path}/{invalid}");
        for method in [Method::GET, Method::DELETE] {
            let (status, bad) = read(h.send_exact(method, &target, &h.a, Some(h.a.admin), None).await).await;
            assert_eq!((status, code(&bad)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
            assert_eq!(bad["errors"][0]["meta"]["reason"], reason);
            assert_eq!(bad["errors"][0]["meta"]["expectedPrefix"], "pat");
        }
    }

    // A revoke keeps the row (C8) and writes the marker (C6).
    let (status, body) = h.call(Method::DELETE, &location, &h.a, Some(h.a.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (revoked_at, revoked_by): (Option<i64>, Option<Uuid>) = sqlx::query_as(
        "SELECT (extract(epoch FROM revoked_at))::bigint, revoked_by FROM personal_access_token WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(revoked_at.is_some());
    assert_eq!(revoked_by, Some(h.a.admin));
    let marker = h.marker(&token).await.expect("the marker reaches KN_REVOCATIONS");
    assert!(marker["revokedAtMs"].as_i64().is_some());
    let (_, list) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(list["data"], json!([]));
    let (status, body) = read_exact(
        h.send_exact(Method::DELETE, &location, &h.a, Some(h.a.admin), None)
            .await,
    )
    .await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
    assert_eq!(detail(&body), format!("Personal access token '{wire_id}' not found"));
}

/// R8: another user's token, an unknown id and a malformed id are `404`; mint step 1's codes.
#[sqlx::test(migrations = false)]
async fn revoke_and_document_refusals(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = own_tokens(&h.a);
    let other = h.user(&h.a, "other@tenant-a.example.com", "Standard User").await;
    let (id, _) = h.mint(&path, &h.a, h.a.admin, "mine").await;
    for target in [id.to_string(), Uuid::now_v7().to_string(), "not-a-uuid".into()] {
        let (status, body) = h
            .call(Method::DELETE, &format!("{path}/{target}"), &h.a, Some(other), None)
            .await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{target}");
    }
    let wrong_type = json!({"data": {"type": "users", "attributes": {}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(other), Some(wrong_type)).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "TYPE_CONFLICT"));
    let with_id = json!({"data": {"type": "personal-access-tokens", "id": "x", "attributes": {}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(other), Some(with_id)).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "CLIENT_ID_UNSUPPORTED"));
    let today = json!({"name": "x", "expiresInDays": 1});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(other), Some(today)).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"));
    // Every field error at once, with the record API's title and pointers.
    let empty = json!({"data": {"type": "personal-access-tokens", "attributes": {}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(other), Some(empty)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let pointers: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"]["pointer"].as_str().unwrap())
        .collect();
    assert_eq!(pointers, ["/data/attributes/name", "/data/attributes/expiresAt"]);
    assert!(
        body["errors"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["title"] == "Validation Error")
    );
    // The name is unique among live tokens only (C3).
    let (status, body) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(mint_body("mine")))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "unique"));
    let (status, _) = h
        .call(Method::DELETE, &format!("{path}/{id}"), &h.a, Some(h.a.admin), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    h.mint(&path, &h.a, h.a.admin, "mine").await;
}

/// R5: concurrent mints for one user are serialized by the owner's row lock, so the cap holds.
#[sqlx::test(migrations = false)]
async fn concurrent_mints_respect_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.a).await;
    let limits = Limits {
        max_live: 3,
        max_lifetime_days: 365,
    };
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    let h = &h;
    let results = futures::stream::iter(0..8)
        .map(|i| {
            let (db, scope, actor) = (h.db.clone(), scope.clone(), actor);
            async move {
                let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
                let minted = pats::mint(
                    &mut tx,
                    &audit_of(h),
                    h.a.admin,
                    &actor,
                    &attributes(&format!("t{i}")),
                    limits,
                    core_identity_data::pats::MintBinding::Root,
                )
                .await;
                if minted.is_ok() {
                    tx.commit().await.unwrap();
                }
                minted.map(|_| ())
            }
        })
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let over = results
        .iter()
        .filter(|r| matches!(r, Err(PatError::TooMany(3))))
        .count();
    assert_eq!((ok, over), (3, 5));
}

/// R10: a `SERVICE` user cannot hold a token (fixture row: no `SERVICE` user before Phase 4).
#[sqlx::test(migrations = false)]
async fn service_user_cannot_hold_a_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // A module install's service principal (kn-dev spec p4/02 C18).
    let user = h
        .principal(
            &h.a,
            Uuid::now_v7(),
            "svc",
            &core_modules::principals::Grants::default(),
        )
        .await
        .user_id;
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.a).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
    let refused = pats::mint(
        &mut tx,
        &audit_of(&h),
        user,
        &actor,
        &attributes("svc"),
        Limits::default(),
        core_identity_data::pats::MintBinding::Root,
    )
    .await;
    assert!(matches!(refused, Err(PatError::Service)), "{refused:?}");
}

/// R11, C12: the admin routes need `MANAGE_USERS`, a user of the URL's tenant, an `ACTIVE`
/// target, and a platform admin for a grant holder's tokens.
#[sqlx::test(migrations = false)]
async fn platform_admin_mints_for_a_grant_holder(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let standard = h.user(&h.a, "std@tenant-a.example.com", "Standard User").await;
    let tenant_admin = h.user(&h.a, "ta@tenant-a.example.com", "System Administrator").await;
    let holder = h.user(&h.a, "holder@tenant-a.example.com", "Standard User").await;

    let (status, body) = h.get(&user_tokens(&h.a, holder), &h.a, standard).await;
    assert_eq!(
        (status, detail(&body)),
        (StatusCode::FORBIDDEN, "Insufficient permissions: MANAGE_USERS required")
    );
    for target in [Uuid::now_v7().to_string(), "nope".into(), h.b.admin.to_string()] {
        let (status, body) = h
            .get(
                &format!("/{}/api/admin/users/{target}/tokens", h.a.slug),
                &h.a,
                tenant_admin,
            )
            .await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{target}");
    }

    // A tenant admin mints for a plain user; createdBy is the admin.
    let (status, body) = read_exact(
        h.send(
            Method::POST,
            &user_tokens(&h.a, standard),
            &h.a,
            Some(tenant_admin),
            Some(mint_body("ci")),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["createdBy"]["data"]["id"],
        h.registry.prefixes().wire("users", &tenant_admin.to_string())
    );
    let owner_wire = h.registry.prefixes().wire("users", &standard.to_string());
    let token_wire = body["data"]["id"].as_str().unwrap();
    assert!(token_wire.starts_with("pat_"));
    assert_eq!(
        body["data"]["links"]["self"],
        format!("/{}/api/admin/users/{owner_wire}/tokens/{token_wire}", h.a.slug)
    );
    for (invalid, reason) in [
        (standard.to_string(), "bareUuid"),
        (
            h.registry
                .prefixes()
                .wire("personal-access-tokens", &standard.to_string()),
            "wrongIdPrefix",
        ),
        ("bad-id".into(), "malformed"),
    ] {
        let path = format!("/{}/api/admin/users/{invalid}/tokens", h.a.slug);
        let (status, bad) = read(h.send_exact(Method::GET, &path, &h.a, Some(tenant_admin), None).await).await;
        assert_eq!((status, code(&bad)), (StatusCode::NOT_FOUND, "NOT_FOUND"));
        assert_eq!(bad["errors"][0]["meta"]["reason"], reason);
        assert_eq!(bad["errors"][0]["meta"]["expectedPrefix"], "usr");
    }

    // A grant holder: only a platform admin mints or revokes; the list is allowed.
    let mut tx = h.db.begin_platform("test-grant").await.unwrap();
    let granted = grant_platform_admin(&h.emitter, &mut tx, h.a.id, holder).await.unwrap();
    h.emitter.outbox().commit_platform(tx, granted.pending).await.unwrap();
    let (status, body) = h
        .call(
            Method::POST,
            &user_tokens(&h.a, holder),
            &h.a,
            Some(tenant_admin),
            Some(mint_body("x")),
        )
        .await;
    assert_eq!(
        (status, detail(&body)),
        (StatusCode::FORBIDDEN, "Platform admins are managed by platform admins")
    );
    let (status, _) = h.get(&user_tokens(&h.a, holder), &h.a, tenant_admin).await;
    assert_eq!(status, StatusCode::OK);
    let (id, _) = h.mint(&user_tokens(&h.a, holder), &h.a, h.a.admin, "x").await;
    let (status, _) = h
        .call(
            Method::DELETE,
            &format!("{}/{id}", user_tokens(&h.a, holder)),
            &h.a,
            Some(tenant_admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .call(
            Method::DELETE,
            &format!("{}/{id}", user_tokens(&h.a, holder)),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // An inactive user gets no token.
    h.write_user(&h.a, &PLATFORM, Some(standard), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    let (status, body) = h
        .call(
            Method::POST,
            &user_tokens(&h.a, standard),
            &h.a,
            Some(tenant_admin),
            Some(mint_body("y")),
        )
        .await;
    assert_eq!(
        (status, code(&body), detail(&body)),
        (StatusCode::CONFLICT, "CONFLICT", "The user is not active")
    );
}

/// C7, R12: a write that moves a user out of `ACTIVE` revokes every token in its transaction
/// (rows and markers); a refused write revokes nothing; reactivation restores none.
#[sqlx::test(migrations = false)]
async fn deactivation_revokes_tokens_in_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let user = h.user(&h.a, "leaver@tenant-a.example.com", "Standard User").await;
    let (_, first) = h.mint(&user_tokens(&h.a, user), &h.a, h.a.admin, "one").await;
    let (_, second) = h.mint(&user_tokens(&h.a, user), &h.a, h.a.admin, "two").await;
    let live = || async {
        let (_, list) = h.get(&user_tokens(&h.a, user), &h.a, h.a.admin).await;
        list["data"].as_array().unwrap().len()
    };

    // A refused write (a caller may not set ANONYMIZED) revokes nothing.
    let caller = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    let refused = h
        .write_user(&h.a, &caller, Some(user), json!({"status": "ANONYMIZED"}))
        .await;
    assert!(refused.is_err());
    assert_eq!(live().await, 2);

    h.write_user(&h.a, &caller, Some(user), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    assert_eq!(live().await, 0);
    let mut admin = h.tdb.admin().await;
    let revoked_by: Vec<Option<Uuid>> =
        sqlx::query_scalar("SELECT revoked_by FROM personal_access_token WHERE user_id = $1")
            .bind(user)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(revoked_by, [Some(h.a.admin), Some(h.a.admin)]);
    assert!(h.marker(&first).await.is_some());
    assert!(h.marker(&second).await.is_some());

    h.write_user(&h.a, &caller, Some(user), json!({"status": "ACTIVE"}))
        .await
        .unwrap();
    assert_eq!(live().await, 0, "reactivation restores no token");
}

/// Kn-dev spec p5/01 C15: every revoke path (self, admin, a deactivating users write) writes the
/// token's `pid.<id>` marker beside `pat.<sha256>`, with the same expiry.
#[sqlx::test(migrations = false)]
async fn every_revoke_writes_pid_and_pat_markers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let user = h.user(&h.a, "pid-markers@tenant-a.example.com", "Standard User").await;
    let (own, own_token) = h.mint(&own_tokens(&h.a), &h.a, h.a.admin, "self").await;
    let (admin, admin_token) = h.mint(&user_tokens(&h.a, user), &h.a, h.a.admin, "admin").await;
    let (left, left_token) = h.mint(&user_tokens(&h.a, user), &h.a, h.a.admin, "leaver").await;
    let (status, _) = h
        .call(
            Method::DELETE,
            &format!("{}/{own}", own_tokens(&h.a)),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = h
        .call(
            Method::DELETE,
            &format!("{}/{admin}", user_tokens(&h.a, user)),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let caller = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    h.write_user(&h.a, &caller, Some(user), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    for (id, token) in [(own, own_token), (admin, admin_token), (left, left_token)] {
        let pat = h.marker(&token).await.expect("the pat. marker");
        let pid = h.pid_marker(id).await.expect("the pid. marker");
        assert_eq!(pat["expiresAtMs"], pid["expiresAtMs"], "one expiry for both markers");
    }
}

/// C6: the marker is enqueued in the revoking transaction: a rolled-back revoke leaves no
/// message and the token live.
#[sqlx::test(migrations = false)]
async fn revoke_enqueues_the_marker_in_its_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, token) = h.mint(&own_tokens(&h.a), &h.a, h.a.admin, "kept").await;
    let scope = h.scope(&h.a).await;
    let actor = Actor::User {
        tenant_id: h.a.id,
        user_id: h.a.admin,
        via: None,
        credential: Default::default(),
    };
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    {
        let mut marker_tx = MarkerTx::Tenant(&mut tx);
        let _rolled_back = pats::revoke(
            &mut marker_tx,
            h.emitter.outbox(),
            &audit_of(&h),
            h.a.admin,
            &id.to_string(),
            &actor,
            RevokeReason::SelfService,
        )
        .await
        .unwrap();
    }
    tx.rollback().await.unwrap();
    let mut admin = h.tdb.admin().await;
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbox WHERE headers::text LIKE '%KN_REVOCATIONS.pat.%'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(queued, 0);
    let (_, list) = h.get(&own_tokens(&h.a), &h.a, h.a.admin).await;
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let client = Nats::connect(&h._server.config(), "pat-marker", NatsOptions::default()).unwrap();
    client.wait_connected(Duration::from_secs(10)).await.unwrap();
    let kv = client.jetstream().get_key_value("KN_REVOCATIONS").await.unwrap();
    assert!(kv.get(format!("pat.{}", sha256_hex(&token))).await.unwrap().is_none());
}

/// C5: the internal lookup reads only the named tenant; anything else is `404`; no token `401`.
#[sqlx::test(migrations = false)]
async fn pat_lookup_reads_only_the_named_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, token) = h.mint(&own_tokens(&h.a), &h.a, h.a.admin, "edge").await;
    let hash = sha256_hex(&token);
    let lookup = |tenant: Uuid, hash: &str| format!("/internal/pats/{tenant}/{hash}");
    let (status, body) = h
        .internal(Method::GET, &lookup(h.a.uuid(), &hash), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], id.to_string());
    assert_eq!(body["userId"], h.a.admin.to_string());
    assert!(body["expiresAt"].as_str().is_some());
    for (tenant, hash) in [
        (h.b.uuid(), hash.clone()),
        (Uuid::now_v7(), hash.clone()),
        (h.a.uuid(), hash.to_uppercase()),
        (h.a.uuid(), "00".repeat(32)),
    ] {
        let (status, _) = h.internal(Method::GET, &lookup(tenant, &hash), Some(TOKEN), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{tenant} {hash}");
    }
    let (status, _) = h.internal(Method::GET, &lookup(h.a.uuid(), &hash), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h
        .internal(Method::GET, &lookup(h.a.uuid(), &hash), Some("wrong"), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Under predicate_only_tx (RLS off) the store's statements still name their tenant.
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    assert!(pats::lookup(&mut tx, &digest).await.unwrap().is_none());
    assert!(pats::list(&mut tx, h.a.admin).await.unwrap().is_empty());
    assert!(pats::get(&mut tx, h.a.admin, id).await.unwrap().is_none());
    let at = jiff::Timestamp::now();
    assert_eq!(pats::stamp_last_used(&mut tx, at, &[digest]).await.unwrap(), 0);
    let mut marker_tx = MarkerTx::Tenant(&mut tx);
    let actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
    let other = pats::revoke(
        &mut marker_tx,
        h.emitter.outbox(),
        &audit_of(&h),
        h.a.admin,
        &id.to_string(),
        &actor,
        RevokeReason::Admin,
    )
    .await;
    assert!(matches!(other, Err(PatError::NotFound(_))));
    let none = pats::revoke_all(&mut marker_tx, h.emitter.outbox(), &audit_of(&h), h.a.admin, &actor)
        .await
        .unwrap();
    assert!(none.is_empty());
    tx.rollback().await.unwrap();
}

/// R14: `last_used_at` = LEAST(at, now()), never moved back; unknown tenants are skipped.
#[sqlx::test(migrations = false)]
async fn last_used_never_goes_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, token) = h.mint(&own_tokens(&h.a), &h.a, h.a.admin, "used").await;
    let hash = sha256_hex(&token);
    let report = |at: String| {
        json!({"at": at, "tokens": [
            {"tenantId": h.a.uuid(), "sha256": hash},
            {"tenantId": Uuid::now_v7(), "sha256": hash},
        ]})
    };
    let last_used = || async {
        let (_, list) = h.get(&own_tokens(&h.a), &h.a, h.a.admin).await;
        list["data"][0]["attributes"]["lastUsedAt"]
            .as_str()
            .map(|s| s.parse::<jiff::Timestamp>().unwrap())
    };
    let now = jiff::Timestamp::now();
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/pats/last-used",
            Some(TOKEN),
            Some(report(now.to_string())),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let first = last_used().await.unwrap();
    assert!(first.as_second() == now.as_second() || first <= now);
    let earlier = now - jiff::SignedDuration::from_hours(1);
    h.internal(
        Method::POST,
        "/internal/pats/last-used",
        Some(TOKEN),
        Some(report(earlier.to_string())),
    )
    .await;
    assert_eq!(last_used().await, Some(first), "never moved back");
    let future = now + jiff::SignedDuration::from_hours(24);
    h.internal(
        Method::POST,
        "/internal/pats/last-used",
        Some(TOKEN),
        Some(report(future.to_string())),
    )
    .await;
    let clamped = last_used().await.unwrap();
    assert!(
        clamped >= first && clamped <= jiff::Timestamp::now(),
        "clamped to now()"
    );
    for bad in [
        json!({"at": "x", "tokens": []}),
        json!({"at": now.to_string(), "tokens": []}),
    ] {
        let (status, _) = h
            .internal(Method::POST, "/internal/pats/last-used", Some(TOKEN), Some(bad))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

/// One `security` event's fields, as strings.
type Line = Vec<(String, String)>;

/// Every `security` event.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<Line>>>);

impl<S: tracing::Subscriber> Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Fields(Vec<(String, String)>);
        impl Visit for Fields {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                self.0.push((field.name().to_owned(), format!("{value:?}")));
            }
        }
        if event.metadata().target() != "security" {
            return;
        }
        let mut fields = Fields(Vec::new());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
}

/// R16: a mint and a revoke write one `security` line each, with the token's id and never the
/// token or its hash.
#[sqlx::test(migrations = false)]
async fn mint_and_revoke_write_one_security_line(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    lines.0.lock().unwrap().clear();
    let (id, token) = h.mint(&own_tokens(&h.a), &h.a, h.a.admin, "logged").await;
    let (status, _) = h
        .call(
            Method::DELETE,
            &format!("{}/{id}", own_tokens(&h.a)),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let lines = lines.0.lock().unwrap().clone();
    let field = |line: &[(String, String)], name: &str| {
        line.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.trim_matches('"').to_owned())
    };
    let actions: Vec<String> = lines.iter().filter_map(|l| field(l, "action")).collect();
    assert_eq!(actions, ["pat.created", "pat.revoked"]);
    let hash = sha256_hex(&token);
    for line in &lines {
        assert_eq!(field(line, "token_id"), Some(id.to_string()));
        let text = format!("{line:?}");
        assert!(
            !text.contains(&token[4..]) && !text.contains(&hash),
            "no token or hash in a line"
        );
    }
    assert!(field(&lines[1], "reason").unwrap().contains("self"));
}
