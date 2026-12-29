//! Kn-dev spec p4/02 C1, C3–C6, C20, C25: the module signing rings on the core process as `serve`
//! wires it.

use super::apply_prereqs::{PAT, SERVICE, with_amr};
use super::vault::{Lines, messages_holding_any, tables_holding_any};
use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use core_modules::keys::{self, RingError, RotateRequest, Trigger};
use core_modules::ring::{self, Purpose, State};
use core_modules::signing::{LoadError, Rings};

use crate::module_signing::{Metrics, RotateError};

const JWKS: &str = "/api/modules/.well-known/jwks.json";
const GRANT_JWKS: &str = "/internal/modules/principal-grant-jwks";
const MODULE_CALL_JWKS: &str = "/internal/modules/module-call-jwks";

fn admin_path(tenant: &T, resource: &str) -> String {
    format!("/{}/api/admin/{resource}", tenant.slug)
}

fn rotation_body(attributes: Value) -> Value {
    json!({"data": {"type": "module-signing-key-rotations", "attributes": attributes}})
}

/// The `kid`s of a JWK Set, in order.
fn kids(set: &Value) -> Vec<String> {
    set["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key["kid"].as_str().unwrap().to_owned())
        .collect()
}

/// `(purpose, state, kid)` of every stored key.
async fn stored(h: &Harness) -> Vec<(String, String, String)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT purpose, state, kid FROM module_signing_key ORDER BY purpose, state")
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

fn kid_of(rows: &[(String, String, String)], purpose: &str, state: &str) -> Option<String> {
    rows.iter()
        .find(|(p, s, _)| p == purpose && s == state)
        .map(|(_, _, kid)| kid.clone())
}

/// A response's JSON body.
async fn json_of(response: reqwest::Response) -> Value {
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

async fn jwks(h: &Harness) -> reqwest::Response {
    h.http.get(h.running.url(JWKS)).send().await.unwrap()
}

/// The module JWKS once it lists `expected` (the replica reloads in its `ConfigChanged` handler).
async fn jwks_until(h: &Harness, expected: &[String]) -> Value {
    let mut body = Value::Null;
    for _ in 0..100 {
        body = json_of(jwks(h).await).await;
        if kids(&body) == expected {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the JWKS never listed {expected:?}: {body}");
}

/// A rotation through the admin route.
async fn rotate_by_route(h: &Harness, attributes: Value) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &admin_path(&h.a, "module-signing-key-rotations"),
        &h.a,
        Some(h.a.admin),
        Some(rotation_body(attributes)),
    )
    .await
}

/// A rotation as the background task or the command runs one.
async fn rotate(
    h: &Harness,
    purpose: Purpose,
    emergency: bool,
    trigger: Trigger,
) -> Result<keys::Rotation, RotateError> {
    let request = RotateRequest {
        purpose,
        emergency,
        reason: None,
        trigger,
        rotated_by: None,
        min_interval_seconds: 60,
    };
    let field_keys = crate::testing::test_field_keys_on(&h.db);
    crate::testing::warm_platform(&field_keys).await;
    crate::module_signing::rotate(&h.db, &h.emitter, &field_keys, &request, None, None).await
}

/// A replica's rings on the harness's database, loaded, not following any broadcast.
async fn loaded(h: &Harness) -> Rings {
    let rings = Rings::new(h.db.clone(), crate::testing::test_field_keys_on(&h.db));
    rings.load().await.unwrap();
    rings
}

/// The `kid` a replica signs `module-call` assertions with.
fn signing_kid(rings: &Rings) -> String {
    rings.ring(Purpose::ModuleCall).unwrap().current().kid().to_owned()
}

/// The platform audit entries of `event`, once there are `n`.
async fn platform_audit(h: &Harness, event: &str, n: usize) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    let mut rows: Vec<Value> = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_scalar(
            "SELECT details FROM platform_audit_event WHERE event_type = $1 ORDER BY occurred_at, id",
        )
        .bind(event)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if rows.len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

// ---- C6: the module JWKS ----

/// C6, C20: the startup task filled both rings; the JWKS publishes the `module-call` ring
/// (`next`, then `current`), each key the seven members only, its `kid` the RFC 7638 thumbprint,
/// with RFC 7517's media type and the max-age setting. The `principal-grant` ring is only on the
/// internal route.
#[sqlx::test(migrations = false)]
async fn answers_public_members_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let rows = stored(&h).await;
    assert_eq!(rows.len(), 4, "a current and a next per purpose: {rows:?}");
    let next = kid_of(&rows, "module-call", "next").unwrap();
    let current = kid_of(&rows, "module-call", "current").unwrap();

    let response = jwks(&h).await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert_eq!(headers["content-type"], "application/jwk-set+json");
    assert_eq!(headers["cache-control"], "public, max-age=300");
    let body: Value = json_of(response).await;
    assert_eq!(kids(&body), [next, current]);
    for key in body["keys"].as_array().unwrap() {
        let mut members: Vec<&str> = key.as_object().unwrap().keys().map(String::as_str).collect();
        members.sort_unstable();
        assert_eq!(members, ["alg", "crv", "kid", "kty", "use", "x", "y"], "{key}");
        assert_eq!((key["kty"].as_str(), key["crv"].as_str()), (Some("EC"), Some("P-256")));
        assert_eq!((key["use"].as_str(), key["alg"].as_str()), (Some("sig"), Some("ES256")));
        let public = kn_jose::PublicKey::from_jwk(key).unwrap();
        assert_eq!(public.thumbprint(), key["kid"].as_str().unwrap());
    }

    // The principal-grant ring: never in the module JWKS, only behind the internal token.
    let grant = [
        kid_of(&rows, "principal-grant", "next").unwrap(),
        kid_of(&rows, "principal-grant", "current").unwrap(),
    ];
    assert!(kids(&body).iter().all(|kid| !grant.contains(kid)));
    let (status, _) = h.internal(Method::GET, GRANT_JWKS, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h.internal(Method::GET, GRANT_JWKS, Some("wrong"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, set) = h.internal(Method::GET, GRANT_JWKS, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(kids(&set), grant);
}

/// Kn-dev spec p4/07 C18: a native module reads the `module-call` ring on the internal listener,
/// behind the internal token, `no-store`, with the same keys as the public set.
#[sqlx::test(migrations = false)]
async fn module_call_jwks_is_internal_and_the_module_call_ring(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let rows = stored(&h).await;
    let ring = [
        kid_of(&rows, "module-call", "next").unwrap(),
        kid_of(&rows, "module-call", "current").unwrap(),
    ];
    for token in [None, Some("wrong")] {
        let (status, _) = h.internal(Method::GET, MODULE_CALL_JWKS, token, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let response = h
        .http
        .get(h.running.url(MODULE_CALL_JWKS))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let set: Value = json_of(response).await;
    assert_eq!(kids(&set), ring);
    assert_eq!(kids(&json_of(jwks(&h).await).await), ring);
}

/// C6: a strong `ETag`; a matching `If-None-Match` (weak comparison, `*` too) answers `304` with
/// the same `ETag`, and another tag the whole set.
#[sqlx::test(migrations = false)]
async fn etag_and_304(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let response = jwks(&h).await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "a strong ETag: {etag}");
    for tag in [
        etag.clone(),
        format!("W/{etag}"),
        "*".to_owned(),
        format!("\"other\", {etag}"),
    ] {
        let again = h
            .http
            .get(h.running.url(JWKS))
            .header("if-none-match", &tag)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED, "{tag}");
        assert_eq!(again.headers()["etag"].to_str().unwrap(), etag);
        assert!(again.bytes().await.unwrap().is_empty());
    }
    let other = h
        .http
        .get(h.running.url(JWKS))
        .header("if-none-match", "\"other\"")
        .send()
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::OK);
}

/// C6: `HEAD` answers the headers of `GET`, without a body.
#[sqlx::test(migrations = false)]
async fn head_answers_the_same_headers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let get = jwks(&h).await;
    let head = h.http.head(h.running.url(JWKS)).send().await.unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    for name in ["content-type", "cache-control", "etag"] {
        assert_eq!(head.headers()[name], get.headers()[name], "{name}");
    }
    assert!(head.bytes().await.unwrap().is_empty());
}

/// C4, C6: the JWKS is served from the replica's memory: with the key table out of reach it still
/// answers the same set.
#[sqlx::test(migrations = false)]
async fn no_database_read_per_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before: Value = json_of(jwks(&h).await).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("ALTER TABLE module_signing_key RENAME TO module_signing_key_away")
        .execute(&mut admin)
        .await
        .unwrap();
    let response = jwks(&h).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, before);
    let (status, set) = h.internal(Method::GET, GRANT_JWKS, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    sqlx::query("ALTER TABLE module_signing_key_away RENAME TO module_signing_key")
        .execute(&mut admin)
        .await
        .unwrap();
}

// ---- C5: the admin routes ----

/// C5: only a platform admin on a session reads the keys; a PAT and a service token are
/// refused whatever their grants, as is a tenant admin. No answer carries a private member or
/// the envelope.
#[sqlx::test(migrations = false)]
async fn only_a_platform_admin_on_a_session_reads_the_keys(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let keys_path = admin_path(&h.a, "module-signing-keys");
    let rotations = admin_path(&h.a, "module-signing-key-rotations");
    for amr in [PAT, SERVICE] {
        for (method, path, body) in [
            (Method::GET, &keys_path, None),
            (Method::GET, &rotations, None),
            (
                Method::POST,
                &rotations,
                Some(rotation_body(json!({"purpose": "module-call"}))),
            ),
        ] {
            let (status, answer) = with_amr(&h, amr, method.clone(), path, &h.a, h.a.admin, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{amr} {method} {path}: {answer}");
            assert_eq!(
                answer["errors"][0]["detail"],
                crate::module_signing::SESSION_REQUIRED,
                "{amr}: {answer}"
            );
        }
    }
    let (status, body) = h.get(&admin_path(&h.b, "module-signing-keys"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a tenant admin: {body}");

    let (status, body) = h.get(&keys_path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = body["data"].as_array().unwrap();
    assert_eq!(data.len(), 4, "{body}");
    let text = body.to_string();
    for private in ["\"d\"", "envelope", "pkcs8"] {
        assert!(!text.contains(private), "{private} in {text}");
    }
    let first = &data[0];
    assert_eq!(first["type"], "module-signing-keys");
    let mut attributes: Vec<&str> = first["attributes"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    attributes.sort_unstable();
    assert_eq!(
        attributes,
        [
            "activatedAt",
            "createdAt",
            "kid",
            "publicJwk",
            "purpose",
            "retiredAt",
            "state"
        ]
    );
    let id = first["id"].as_str().unwrap();
    let (status, one) = h.get(&format!("{keys_path}/{id}"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"], first["attributes"]);
    let (status, _) = h.get(&format!("{keys_path}/{}", Uuid::now_v7()), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// C5: a rotation body takes `purpose`, `emergency` and `reason` only.
#[sqlx::test(migrations = false)]
async fn a_rotation_body_is_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for attributes in [
        json!({}),
        json!({"purpose": "other"}),
        json!({"purpose": "module-call", "kid": "chosen"}),
        json!({"purpose": "module-call", "emergency": "yes"}),
        json!({"purpose": "module-call", "reason": "x".repeat(501)}),
    ] {
        let (status, body) = rotate_by_route(&h, attributes.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{attributes}: {body}");
    }
    assert_eq!(stored(&h).await.len(), 4, "nothing rotated");
}

// ---- C3, C25: rotation ----

/// C3, C5, C6: a rotation moves the ring one step (`next` signs, `current` stays published as
/// `previous`, a fresh `next`), answers `201` with `Location` and reaches the replica through
/// `ConfigChanged`. The other ring is untouched.
#[sqlx::test(migrations = false)]
async fn rotation_moves_next_current_previous(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before = stored(&h).await;
    let (old_next, old_current) = (
        kid_of(&before, "module-call", "next").unwrap(),
        kid_of(&before, "module-call", "current").unwrap(),
    );
    let response = h
        .send(
            Method::POST,
            &admin_path(&h.a, "module-signing-key-rotations"),
            &h.a,
            Some(h.a.admin),
            Some(rotation_body(
                json!({"purpose": "module-call", "reason": "scheduled drill"}),
            )),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let created: Value = json_of(response).await;
    let attributes = &created["data"]["attributes"];
    assert_eq!(attributes["purpose"], json!("module-call"));
    assert_eq!(attributes["activatedKid"], json!(old_next));
    assert_eq!(attributes["retiredKid"], json!(old_current));
    assert_eq!(attributes["discardedKids"], json!([]));
    assert_eq!(attributes["emergency"], json!(false));
    assert_eq!(attributes["trigger"], json!("admin"));
    assert_eq!(attributes["reason"], json!("scheduled drill"));
    assert_eq!(attributes["rotatedBy"], json!(h.a.admin.to_string()));
    assert!(attributes["rotatedAt"].is_string(), "{created}");
    let fresh = attributes["nextKid"].as_str().unwrap().to_owned();
    let id = created["data"]["id"].as_str().unwrap();
    assert!(location.ends_with(id), "{location}");
    let (status, one) = h.get(&location, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"], *attributes);

    let after = stored(&h).await;
    assert_eq!(kid_of(&after, "module-call", "current"), Some(old_next.clone()));
    assert_eq!(kid_of(&after, "module-call", "previous"), Some(old_current.clone()));
    assert_eq!(kid_of(&after, "module-call", "next"), Some(fresh.clone()));
    for state in ["next", "current"] {
        assert_eq!(
            kid_of(&after, "principal-grant", state),
            kid_of(&before, "principal-grant", state)
        );
    }
    jwks_until(&h, &[fresh, old_next, old_current]).await;
}

/// C3: a normal rotation less than `modules.signing.min-rotation-interval-seconds` after the
/// ring's last rotation is `409 ROTATION_TOO_SOON` and changes nothing; an emergency is not
/// refused; the other ring is not limited by it.
#[sqlx::test(migrations = false)]
async fn a_rotation_too_soon_is_refused_unless_emergency(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = rotate_by_route(&h, json!({"purpose": "module-call"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let rows = stored(&h).await;
    let (status, refused) = rotate_by_route(&h, json!({"purpose": "module-call"})).await;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::CONFLICT, crate::module_signing::ROTATION_TOO_SOON),
        "{refused}"
    );
    assert_eq!(stored(&h).await, rows, "nothing changed");
    assert!(matches!(
        rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await,
        Err(RotateError::Ring(RingError::TooSoon))
    ));
    let (status, body) = rotate_by_route(&h, json!({"purpose": "principal-grant"})).await;
    assert_eq!(status, StatusCode::CREATED, "another ring: {body}");
    let (status, body) = rotate_by_route(&h, json!({"purpose": "module-call", "emergency": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C3: an emergency rotation deletes every stored key of the ring and generates a fresh
/// `current` and `next`; no `previous` is kept, and the JWKS drops the old keys.
#[sqlx::test(migrations = false)]
async fn emergency_rotation_generates_fresh_current_and_next(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await.unwrap();
    let before = stored(&h).await;
    let mut old: Vec<String> = ["next", "current", "previous"]
        .iter()
        .map(|state| kid_of(&before, "module-call", state).unwrap())
        .collect();
    let (status, emergency) = rotate_by_route(
        &h,
        json!({"purpose": "module-call", "emergency": true, "reason": "incident"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{emergency}");
    let attributes = &emergency["data"]["attributes"];
    assert_eq!(attributes["emergency"], json!(true));
    assert_eq!(attributes["retiredKid"], Value::Null);
    let mut discarded: Vec<String> = serde_json::from_value(attributes["discardedKids"].clone()).unwrap();
    discarded.sort_unstable();
    old.sort_unstable();
    assert_eq!(discarded, old, "an emergency discards every stored key");
    let (activated, next) = (
        attributes["activatedKid"].as_str().unwrap().to_owned(),
        attributes["nextKid"].as_str().unwrap().to_owned(),
    );
    assert!(!old.contains(&activated) && !old.contains(&next), "fresh keys");
    let after = stored(&h).await;
    assert_eq!(kid_of(&after, "module-call", "current"), Some(activated.clone()));
    assert_eq!(kid_of(&after, "module-call", "next"), Some(next.clone()));
    assert_eq!(kid_of(&after, "module-call", "previous"), None);
    jwks_until(&h, &[next, activated]).await;
}

/// C3: two replicas rotating at once take the ring's lock in turn: one rotation happens, the
/// other is too soon.
#[sqlx::test(migrations = false)]
async fn concurrent_rotations_rotate_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before = stored(&h).await;
    let (one, two) = tokio::join!(
        rotate(&h, Purpose::ModuleCall, false, Trigger::Schedule),
        rotate(&h, Purpose::ModuleCall, false, Trigger::Schedule),
    );
    let results = [one, two];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{results:?}");
    assert!(
        results
            .iter()
            .any(|r| matches!(r, Err(RotateError::Ring(RingError::TooSoon)))),
        "{results:?}"
    );
    let after = stored(&h).await;
    assert_eq!(
        kid_of(&after, "module-call", "current"),
        kid_of(&before, "module-call", "next"),
        "one step"
    );
    let mut admin = h.tdb.admin().await;
    let rotations: i64 = sqlx::query_scalar("SELECT count(*) FROM module_signing_key_rotation")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rotations, 1);
}

/// C3 (a): the scheduled look rotates a ring only when `current`, read again under the lock,
/// became `current` more than `modules.signing.rotation-days` ago; a replica without the lock
/// does nothing.
#[sqlx::test(migrations = false)]
async fn the_schedule_rotates_only_an_old_current(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let settings = crate::settings::over(&h.db, &TenantRegistry::new(h.db.clone()));
    settings.load().await.unwrap();
    let field_keys = crate::testing::test_field_keys_on(&h.db);
    crate::testing::warm_platform(&field_keys).await;
    let metrics = Metrics::global();
    let look = |purpose| crate::module_signing::scheduled(&h.db, &h.emitter, &field_keys, &settings, &metrics, purpose);
    assert!(!look(Purpose::ModuleCall).await.unwrap(), "a fresh current stays");

    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE module_signing_key SET activated_at = now() - interval '31 days' \
         WHERE purpose = 'module-call' AND state = 'current'",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    // Another replica holds the lock: this one does nothing.
    let mut holder = h.db.begin_platform("test: another replica").await.unwrap();
    keys::lock(&mut holder, Purpose::ModuleCall).await.unwrap();
    assert!(!look(Purpose::ModuleCall).await.unwrap(), "no lock, no rotation");
    holder.rollback().await.unwrap();

    let before = stored(&h).await;
    assert!(look(Purpose::ModuleCall).await.unwrap(), "an old current rotates");
    assert!(!look(Purpose::PrincipalGrant).await.unwrap(), "the other ring is fresh");
    let after = stored(&h).await;
    assert_eq!(
        kid_of(&after, "module-call", "current"),
        kid_of(&before, "module-call", "next")
    );
    assert!(!look(Purpose::ModuleCall).await.unwrap(), "the new current is fresh");
    let audited = platform_audit(&h, "module-signing-key.rotated", 1).await;
    assert_eq!(audited.len(), 1, "{audited:?}");
    assert_eq!(audited[0]["trigger"], json!("schedule"));
}

/// C3, C4: a rotation fills a missing state first, so a ring without `next` still rotates.
#[sqlx::test(migrations = false)]
async fn a_missing_state_is_filled_before_rotating(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before = stored(&h).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM module_signing_key WHERE purpose = 'module-call' AND state = 'next'")
        .execute(&mut admin)
        .await
        .unwrap();
    let rotation = rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await.unwrap();
    let after = stored(&h).await;
    assert_eq!(rotation.retired_kid, kid_of(&before, "module-call", "current"));
    assert_ne!(
        Some(rotation.activated_kid.clone()),
        kid_of(&before, "module-call", "next")
    );
    assert_eq!(kid_of(&after, "module-call", "current"), Some(rotation.activated_kid));
    assert_eq!(kid_of(&after, "module-call", "next"), Some(rotation.next_kid));
    assert_eq!(
        kid_of(&after, "module-call", "previous"),
        kid_of(&before, "module-call", "current")
    );
}

/// C3, C25: every rotation is audited `module-signing-key.rotated` with its trigger and kids,
/// and no entry holds a key.
#[sqlx::test(migrations = false)]
async fn rotation_is_audited_with_its_trigger(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = rotate_by_route(&h, json!({"purpose": "module-call", "reason": "drill"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let command = rotate(&h, Purpose::PrincipalGrant, false, Trigger::Command)
        .await
        .unwrap();
    let emergency = rotate(&h, Purpose::PrincipalGrant, true, Trigger::Schedule)
        .await
        .unwrap();
    let audited = platform_audit(&h, "module-signing-key.rotated", 3).await;
    assert_eq!(audited.len(), 3, "{audited:?}");
    let admin = &audited[0];
    assert_eq!(admin["trigger"], json!("admin"));
    assert_eq!(admin["purpose"], json!("module-call"));
    assert_eq!(admin["reason"], json!("drill"));
    assert_eq!(admin["activatedKid"], body["data"]["attributes"]["activatedKid"]);
    assert_eq!(audited[1]["trigger"], json!("command"));
    assert_eq!(audited[1]["nextKid"], json!(command.next_kid));
    assert_eq!(audited[2]["emergency"], json!(true));
    assert_eq!(audited[2]["discardedKids"], json!(emergency.discarded_kids));
    let mut db = h.tdb.admin().await;
    let actors: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT actor_type, actor_user_id FROM platform_audit_event \
         WHERE event_type = 'module-signing-key.rotated' ORDER BY occurred_at, id",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(
        actors,
        [
            ("platform-admin".to_owned(), Some(h.a.admin)),
            ("operator".to_owned(), None),
            ("system".to_owned(), None)
        ]
    );
}

/// C3, C5: the rotation rows are kept: no edit, no delete.
#[sqlx::test(migrations = false)]
async fn rotation_rows_refuse_edits_and_deletes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await.unwrap();
    let mut admin = h.tdb.admin().await;
    for statement in [
        "UPDATE module_signing_key_rotation SET reason = 'edited'",
        "DELETE FROM module_signing_key_rotation",
        "TRUNCATE module_signing_key_rotation",
    ] {
        let error = sqlx::query(statement).execute(&mut admin).await.unwrap_err();
        assert!(error.to_string().contains("append-only"), "{statement}: {error}");
    }
    let (status, listed) = h
        .get(&admin_path(&h.a, "module-signing-key-rotations"), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["data"].as_array().unwrap().len(), 1, "{listed}");
}

// ---- C1: keys in memory and nowhere else ----

/// C1: a load opens `current` and `next` and keeps only `current`; `previous` is never opened,
/// so an envelope of `previous` that no longer opens does not stop a load, while one of `next`
/// does.
#[sqlx::test(migrations = false)]
async fn only_current_stays_in_memory(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await.unwrap();
    let rows = stored(&h).await;
    let mut admin = h.tdb.admin().await;
    const SPOIL: &str = "UPDATE module_signing_key SET envelope = overlay(envelope placing '\\x00'::bytea \
         from octet_length(envelope) for 1) WHERE purpose = 'module-call' AND state = $1";
    sqlx::query(SPOIL).bind("previous").execute(&mut admin).await.unwrap();
    let rings = loaded(&h).await;
    let ring = rings.ring(Purpose::ModuleCall).unwrap();
    assert_eq!(
        Some(ring.current().kid().to_owned()),
        kid_of(&rows, "module-call", "current")
    );
    let published: Vec<String> = ring.keys().keys().iter().map(|key| key.kid().to_owned()).collect();
    assert_eq!(
        published,
        ["next", "current", "previous"]
            .iter()
            .map(|state| kid_of(&rows, "module-call", state).unwrap())
            .collect::<Vec<_>>(),
        "previous is published from its public half"
    );

    sqlx::query(SPOIL).bind("next").execute(&mut admin).await.unwrap();
    let fresh = Rings::new(h.db.clone(), crate::testing::test_field_keys_on(&h.db));
    match fresh.load().await {
        Err(LoadError::Refused { purpose, kid, .. }) => {
            assert_eq!(
                (purpose, Some(kid)),
                (Purpose::ModuleCall, kid_of(&rows, "module-call", "next"))
            );
        }
        other => panic!("next is opened at load: {other:?}"),
    }
}

/// The private key material of every stored key, in the encodings a leak would show.
async fn private_canaries(h: &Harness) -> Vec<String> {
    let field_keys = crate::testing::test_field_keys_on(&h.db);
    crate::testing::warm_platform(&field_keys).await;
    let mut tx = h.db.begin_platform("test: canaries").await.unwrap();
    let rows = keys::all(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    let mut canaries = Vec::new();
    for row in &rows {
        let der = ring::open_secret(&field_keys, row.stored()).unwrap();
        let der = der.expose();
        // PKCS#8 of a P-256 key: the private scalar follows `02 01 01 04 20`.
        let at = der.windows(5).position(|w| w == [2, 1, 1, 4, 32]).unwrap() + 5;
        let scalar = &der[at..at + 32];
        canaries.push(URL_SAFE_NO_PAD.encode(scalar));
        canaries.push(scalar.iter().map(|b| format!("{b:02x}")).collect());
        canaries.push(URL_SAFE_NO_PAD.encode(der));
        canaries.push(STANDARD.encode(der));
    }
    canaries
}

/// C1, C25: no answer, table, message, log line or span carries a private key, through a fill,
/// rotations, the admin routes and both key sets.
#[sqlx::test(migrations = false)]
async fn no_answer_log_or_span_carries_a_private_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    let mut answers: Vec<String> = Vec::new();
    let (status, body) = rotate_by_route(&h, json!({"purpose": "module-call"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    answers.push(body.to_string());
    rotate(&h, Purpose::PrincipalGrant, false, Trigger::Command)
        .await
        .unwrap();
    // The keys every state has held: before the emergency discards them.
    let mut canaries = private_canaries(&h).await;
    let (status, body) = rotate_by_route(&h, json!({"purpose": "module-call", "emergency": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    answers.push(body.to_string());
    canaries.extend(private_canaries(&h).await);
    for resource in ["module-signing-keys", "module-signing-key-rotations"] {
        let (status, body) = h.get(&admin_path(&h.a, resource), &h.a, h.a.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        answers.push(body.to_string());
    }
    answers.push(String::from_utf8(jwks(&h).await.bytes().await.unwrap().to_vec()).unwrap());
    let (_, set) = h.internal(Method::GET, GRANT_JWKS, Some(TOKEN), None).await;
    answers.push(set.to_string());
    platform_audit(&h, "module-signing-key.rotated", 3).await;

    let looked_for: Vec<&str> = canaries.iter().map(String::as_str).collect();
    assert_eq!(tables_holding_any(&h, &looked_for).await, Vec::<String>::new());
    assert_eq!(messages_holding_any(&h, &looked_for).await, Vec::<String>::new());
    for canary in &canaries {
        assert!(answers.iter().all(|answer| !answer.contains(canary.as_str())));
        let lines = lines.0.lock().unwrap();
        assert!(lines.iter().all(|line| !line.contains(canary.as_str())));
    }
    let lines = lines.0.lock().unwrap();
    assert!(
        lines.iter().any(|line| line.contains("module_signing.rotated")),
        "the security lines were captured"
    );
}

/// C1, C4: a row whose public half differs from its sealed private key is refused: a fresh
/// load fails and names the row, and a reload keeps the rings the replica has.
#[sqlx::test(migrations = false)]
async fn a_key_whose_public_half_differs_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let before: Value = json_of(jwks(&h).await).await;
    let mut admin = h.tdb.admin().await;
    // Another key's public half on `module-call`'s current row.
    let (id, other): (Uuid, String) = sqlx::query_as(
        "SELECT c.id, g.public_jwk::text FROM module_signing_key c, module_signing_key g \
         WHERE c.purpose = 'module-call' AND c.state = 'current' \
         AND g.purpose = 'principal-grant' AND g.state = 'current'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    sqlx::query("UPDATE module_signing_key SET public_jwk = $2::jsonb WHERE id = $1")
        .bind(id)
        .bind(&other)
        .execute(&mut admin)
        .await
        .unwrap();

    let fresh = Rings::new(h.db.clone(), crate::testing::test_field_keys_on(&h.db));
    match fresh.load().await {
        Err(LoadError::Refused {
            id: refused, purpose, ..
        }) => {
            assert_eq!((refused, purpose), (id, Purpose::ModuleCall));
        }
        other => panic!("expected a refused row, got {other:?}"),
    }
    assert!(!fresh.is_loaded());

    // A broadcast reload (a rotation of the other ring) keeps what the replica has.
    let (status, body) = rotate_by_route(&h, json!({"purpose": "principal-grant"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after: Value = json_of(jwks(&h).await).await;
    assert_eq!(after, before, "the replica keeps its rings");
}

// ---- C4: every replica ----

/// C4: a second replica following `ConfigChanged` on `module-signing-keys` signs with the new
/// `current` after a rotation another replica made.
#[sqlx::test(migrations = false)]
async fn every_replica_signs_with_current_after_the_broadcast(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let replica = Rings::new(h.db.clone(), crate::testing::test_field_keys_on(&h.db));
    let cancel = tokio_util::sync::CancellationToken::new();
    let subscription = replica
        .follow(core_events::ConfigDispatcher::new())
        .subscribe(
            &h.nats,
            "test-module-signing-replica",
            kn_nats::BroadcastSettings::default(),
            &cancel,
        )
        .await
        .unwrap();
    replica.load().await.unwrap();
    let follower = tokio::spawn(subscription.run(cancel.clone()));
    let before = signing_kid(&replica);

    let rotation = rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await.unwrap();
    assert_eq!(rotation.retired_kid.as_deref(), Some(before.as_str()));
    let mut kid = before.clone();
    for _ in 0..100 {
        kid = signing_kid(&replica);
        if kid == rotation.activated_kid {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(kid, rotation.activated_kid, "the replica reloaded on the broadcast");
    // The serving replica too: its JWKS lists the new ring.
    jwks_until(&h, &[rotation.next_kid.clone(), rotation.activated_kid.clone(), before]).await;
    // What it signs verifies with the published key.
    let token = replica
        .ring(Purpose::ModuleCall)
        .unwrap()
        .current()
        .sign("kn-module-call+jwt", &json!({"probe": true}))
        .unwrap();
    let decoded = kn_jose::jws::decode(&token, 16_384).unwrap();
    let published = json_of(jwks(&h).await).await;
    let key = published["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|key| key["kid"] == json!(rotation.activated_kid))
        .unwrap();
    assert!(decoded.verifies_with(&kn_jose::PublicKey::from_jwk(key).unwrap()));
    cancel.cancel();
    follower.await.unwrap();
}

/// C4: a replica that has not reloaded after a normal rotation signs with the key that became
/// `previous`, which the JWKS still publishes.
#[sqlx::test(migrations = false)]
async fn a_replica_that_missed_a_rotation_signs_with_a_still_published_key(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let stale = loaded(&h).await;
    let signing = signing_kid(&stale);
    let rotation = rotate(&h, Purpose::ModuleCall, false, Trigger::Command).await.unwrap();
    assert_eq!(signing_kid(&stale), signing, "no broadcast reached it");
    assert_eq!(rotation.retired_kid.as_deref(), Some(signing.as_str()));
    let published = jwks_until(&h, &[rotation.next_kid, rotation.activated_kid, signing.clone()]).await;
    assert!(kids(&published).contains(&signing));
}

/// C4: serve is not ready while a ring does not load, and its JWKS answers `503`; once the row
/// opens again, the startup task's retry loads it and serve becomes ready.
#[sqlx::test(migrations = false)]
async fn serve_is_not_ready_without_both_rings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let (id, envelope): (Uuid, Vec<u8>) = sqlx::query_as(
        "SELECT id, envelope FROM module_signing_key WHERE purpose = 'principal-grant' AND state = 'current'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE module_signing_key SET envelope = overlay(envelope placing '\\x00'::bytea \
         from octet_length(envelope) for 1) WHERE id = $1",
    )
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();

    let second = Running::start(h.db.clone(), h.nats.clone()).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !second.readiness.is_ready(),
        "a ring that does not load keeps serve unready"
    );
    let answer = h.http.get(second.url(JWKS)).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);

    sqlx::query("UPDATE module_signing_key SET envelope = $2 WHERE id = $1")
        .bind(id)
        .bind(&envelope)
        .execute(&mut admin)
        .await
        .unwrap();
    second.wait_ready().await;
    let answer = h.http.get(second.url(JWKS)).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C4: the startup task fills an empty ring once, under the lock, however many replicas start
/// at once; every replica then signs with the same `current`.
#[sqlx::test(migrations = false)]
async fn the_startup_task_fills_rings_idempotently_under_the_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    // The harness's rotation task rotates a ring with no `current` at its first tick, which may come
    // after the delete. A ring that rotated just now is one it skips.
    sqlx::query(
        "INSERT INTO module_signing_key_rotation \
         (id, purpose, emergency, trigger, activated_kid, retired_kid, discarded_kids, next_kid) \
         SELECT gen_random_uuid(), purpose, false, 'schedule', 'a', 'b', '{}', 'c' \
         FROM unnest(ARRAY['module-call', 'principal-grant']) AS purpose",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("DELETE FROM module_signing_key")
        .execute(&mut admin)
        .await
        .unwrap();
    let replicas: Vec<Rings> = (0..3)
        .map(|_| Rings::new(h.db.clone(), crate::testing::test_field_keys_on(&h.db)))
        .collect();
    let loads = futures::future::join_all(replicas.iter().map(Rings::load)).await;
    assert!(loads.iter().all(Result::is_ok), "{loads:?}");
    let rows = stored(&h).await;
    assert_eq!(rows.len(), 4, "one current and one next per ring: {rows:?}");
    let current = kid_of(&rows, "module-call", "current").unwrap();
    for replica in &replicas {
        assert_eq!(signing_kid(replica), current);
    }
    // A second start adds nothing.
    loaded(&h).await;
    assert_eq!(stored(&h).await, rows);
}

/// C4: `kn migrate` writes no key: it holds no field key. Serve's startup task is the first
/// writer.
#[sqlx::test(migrations = false)]
async fn migrate_writes_no_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = crate::testing::migrated(pool, connect).await;
    let mut admin = tdb.admin().await;
    let keys: i64 = sqlx::query_scalar("SELECT count(*) FROM module_signing_key")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let rotations: i64 = sqlx::query_scalar("SELECT count(*) FROM module_signing_key_rotation")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!((keys, rotations), (0, 0));
}

/// C2, C4: the fill step adds a missing `current` and `next` under the purpose's lock, sealed
/// for their own row: a key opens only under its own purpose and `kid`.
#[sqlx::test(migrations = false)]
async fn the_fill_step_restores_a_ring(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let field_keys = crate::testing::test_field_keys_on(&h.db);
    crate::testing::warm_platform(&field_keys).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM module_signing_key WHERE purpose = 'principal-grant'")
        .execute(&mut admin)
        .await
        .unwrap();
    let mut tx = h.db.begin_platform("test: fill").await.unwrap();
    let added = keys::fill(&mut tx, &field_keys, Purpose::PrincipalGrant).await.unwrap();
    assert_eq!(added.len(), 2, "a current and a next");
    let again = keys::fill(&mut tx, &field_keys, Purpose::PrincipalGrant).await.unwrap();
    assert!(again.is_empty(), "a whole ring is left alone");
    let rows = keys::ring(&mut tx, Purpose::PrincipalGrant).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        rows.iter().map(|row| row.state).collect::<Vec<_>>(),
        [State::Next, State::Current]
    );
    for row in &rows {
        let opened = ring::open(&field_keys, row.stored()).unwrap();
        assert_eq!(opened.kid(), row.kid);
        let moved = ring::Stored {
            purpose: Purpose::ModuleCall,
            ..row.stored()
        };
        assert!(ring::open(&field_keys, moved).is_err(), "another purpose's slot");
    }
}
