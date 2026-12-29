//! Kn-dev spec p6/14: browser enrollment's refusals and races (amendment A1–A8) and the delivery
//! capability (R13), on the real identity, core and notify tables. DNS is a fixture, enrollment
//! makes no HTTP request, and no live push service is ever contacted.

use super::*;
use crate::vault::web_enrollment::{self as enrollment, Authority, Metrics};
use axum::http::{HeaderMap, HeaderValue};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use kn_service::assertion::{self, testing::TestSigner, web_enrollment as proof};
use std::net::IpAddr;
use std::time::Duration;

const POINT: &str = "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
/// A reviewed push service, by name only: [`Dns`] answers for it.
const ORIGIN: &str = "https://fcm.googleapis.com";
const DELIVERY: &str = "/internal/vault/capabilities/notify.web-push-delivery/reads";

/// What the push service's name resolves to; `None` is a resolver that does not answer.
struct Dns(Option<Vec<&'static str>>);

impl kn_egress::Lookup for Dns {
    fn lookup(&self, _: String, _: u16) -> futures::future::BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        let answer = self
            .0
            .as_ref()
            .map(|all| all.iter().map(|ip| ip.parse().unwrap()).collect())
            .ok_or_else(|| std::io::Error::other("no resolver"));
        Box::pin(async move { answer })
    }
}

fn egress(addresses: Option<Vec<&'static str>>) -> Arc<kn_egress::Egress> {
    Arc::new(
        kn_egress::Egress::new(&kn_egress::Roots::webpki())
            .unwrap()
            .with_lookup(Dns(addresses)),
    )
}

/// One member's live access token of one app.
#[derive(Clone)]
struct Session {
    tenant: T,
    app: String,
    user: Uuid,
    assignment: Uuid,
    grant: Uuid,
    jti: Uuid,
    cexp: i64,
}

struct Browser {
    h: Harness,
    authority: Authority,
    app: String,
    key: String,
}

impl Browser {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let h = Harness::new(pool, connect).await;
        kn_db::migrate::run(
            &h.tdb.database(),
            &[
                kn_db::migrate::Migrations::new(
                    "identity",
                    sqlx::migrate!("../../../kn-identity/crates/kn-identity/migrations"),
                ),
                kn_db::migrate::Migrations::new(
                    "notify",
                    sqlx::migrate!("../../../kn-notify/crates/kn-notify/migrations"),
                ),
            ],
            &[],
            &kn_db::DbOptions::default(),
        )
        .await
        .unwrap();
        let tenants = TenantRegistry::new(h.db.clone());
        tenants.load().await.unwrap();
        let authority = Authority {
            db: h.db.clone(),
            tenants,
            keys: crate::testing::test_field_keys_on(&h.db),
            emitter: h.emitter.clone(),
            token: kn_config::Secret::new(TOKEN.into()),
            assertion_keys: h.running.signer.keys(),
            egress: egress(Some(vec!["8.8.8.8"])),
            providers: core_vault::web_push::provider::Providers::reviewed(),
            metrics: Metrics::new(),
        };
        let (app, key) = web_app(&h, &h.a, "browser-one").await;
        Self { h, authority, app, key }
    }

    async fn session(&self, tenant: &T, app: &str, user: Uuid) -> Session {
        self.session_for(tenant, app, user, 300).await
    }

    /// A grant and an access token that expires in `seconds`.
    async fn session_for(&self, tenant: &T, app: &str, user: Uuid, seconds: i32) -> Session {
        let mut admin = self.h.tdb.admin().await;
        let assignment: Uuid =
            sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id=$1 AND user_id=$2 AND org_node_id=$1")
                .bind(tenant.uuid())
                .bind(user)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        let (grant, jti) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO identity.grant(id,tenant_id,user_id,client_id,scope,auth_time,expires_at,updated_at,grant_type,org_assignment_id,org_node_id) VALUES ($1,$2,$3,$4,ARRAY['openid'],clock_timestamp(),clock_timestamp()+interval '10 minutes',clock_timestamp(),'authorization_code',$5,$2)")
            .bind(grant).bind(tenant.uuid()).bind(user).bind(app).bind(assignment).execute(&mut admin).await.unwrap();
        let cexp: i64 = sqlx::query_scalar("INSERT INTO identity.grant_token(id,tenant_id,grant_id,generation,access_jti,access_expires_at) VALUES ($1,$2,$3,0,$4,clock_timestamp()+make_interval(secs=>$5)) RETURNING floor(extract(epoch FROM access_expires_at))::bigint")
            .bind(Uuid::now_v7()).bind(tenant.uuid()).bind(grant).bind(jti).bind(f64::from(seconds)).fetch_one(&mut admin).await.unwrap();
        Session {
            tenant: tenant.clone(),
            app: app.to_owned(),
            user,
            assignment,
            grant,
            jti,
            cexp,
        }
    }

    async fn sent(&self, headers: &HeaderMap, body: &[u8]) -> (StatusCode, Value) {
        sent(&self.authority, headers, body).await
    }

    /// A valid request of `session` for `endpoint`.
    async fn enroll(&self, session: &Session, endpoint: &str) -> (StatusCode, Value) {
        let raw = body(&session.app, "v1", endpoint);
        self.sent(&self.headers(&claims(session, &raw)), &raw).await
    }

    fn headers(&self, claims: &Value) -> HeaderMap {
        headers(&self.h.running.signer.sign_claims(claims))
    }

    /// Browser devices and enrollment receipts of every tenant.
    async fn stored(&self) -> (i64, i64) {
        sqlx::query_as("SELECT (SELECT count(*) FROM notify.push_device), (SELECT count(*) FROM notify.web_push_enrollment_receipt)")
            .fetch_one(&mut self.h.tdb.admin().await)
            .await
            .unwrap()
    }

    async fn run(&self, sql: &'static str, id: Uuid) {
        let changed = sqlx::query(sql)
            .bind(id)
            .execute(&mut self.h.tdb.admin().await)
            .await
            .unwrap()
            .rows_affected();
        assert_eq!(changed, 1, "{sql}");
    }

    /// `(device, revision)` of the one browser of `user`.
    async fn device(&self, user: Uuid) -> (Uuid, Uuid) {
        sqlx::query_as("SELECT id,web_revision FROM notify.push_device WHERE user_id=$1 AND platform='web'")
            .bind(user)
            .fetch_one(&mut self.h.tdb.admin().await)
            .await
            .unwrap()
    }

    async fn deliver(&self, tenant: Uuid, member: Uuid, (device, revision): (Uuid, Uuid)) -> (StatusCode, Value) {
        let request = json!({"tenantId": tenant, "memberId": member, "deviceId": device, "revision": revision});
        self.h
            .internal(Method::POST, DELIVERY, Some(TOKEN), Some(request))
            .await
    }
}

async fn sent(authority: &Authority, headers: &HeaderMap, body: &[u8]) -> (StatusCode, Value) {
    let response =
        enrollment::enroll_synthetic(authority, "fixture", headers, body, &[ORIGIN], &authority.egress).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 8192).await.unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        !text.contains("capability") && !text.contains(POINT),
        "an answer repeats no subscription: {text}"
    );
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// A public web app of `tenant` and its current VAPID key: `(client id, credential id)`.
async fn web_app(h: &Harness, tenant: &T, name: &str) -> (String, String) {
    let (status, app) = h.post(tenant, tenant.admin, "connected-apps", json!({"name": name, "clientType": "public", "grantTypes": ["authorization_code"], "scopes": ["openid"], "redirectUris": ["https://app.example.test/cb"]})).await;
    assert_eq!(status, StatusCode::CREATED, "{app}");
    let app = app["data"]["attributes"]["clientId"].as_str().unwrap().to_owned();
    let mut private = [0_u8; 32];
    private[31] = 1;
    let (status, key) = h.post(tenant, tenant.admin, "credentials", json!({"name": format!("{name}-key"), "credentialType": "web-push-vapid", "properties": key_properties(&app, "current"), "secret": {"privateKey": URL_SAFE_NO_PAD.encode(private)}})).await;
    assert_eq!(status, StatusCode::CREATED, "{}", code(&key));
    (app, resource_id(&key))
}

fn key_properties(app: &str, state: &str) -> Value {
    json!({"appId": app, "origin": "https://app.example.test", "keyVersion": "v1", "publicKey": POINT, "contact": "mailto:push@example.test", "state": state})
}

fn body(app: &str, version: &str, endpoint: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"data": {"type": "push-devices", "attributes": {"platform": "web", "appId": app, "keyVersion": version, "locale": "en-US", "subscription": {"endpoint": endpoint, "p256dh": POINT, "auth": URL_SAFE_NO_PAD.encode([9_u8; 16])}}}})).unwrap()
}

fn endpoint(name: &str) -> String {
    format!("{ORIGIN}/fcm/send/capability-{name}")
}

/// What the edge signs for `raw`, under a fresh nonce.
fn claims(session: &Session, raw: &[u8]) -> Value {
    let now = jiff::Timestamp::now().as_second();
    json!({
        "iss": assertion::ISSUER, "aud": proof::AUDIENCE, "iat": now, "exp": now + 30,
        "tid": session.tenant.uuid(), "sub": session.user, "amr": "app",
        "nid": session.tenant.uuid(), "aid": session.assignment, "capp": session.app,
        "cexp": session.cexp, "cjti": session.jti, "htm": "POST",
        "htu": format!("/{}/api/notify/push-devices", session.tenant.slug),
        "webEnrollment": proof::Proof::bind(*Uuid::new_v4().as_bytes(), raw),
    })
}

fn headers(assertion: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
    );
    headers.insert("content-type", HeaderValue::from_static("application/vnd.api+json"));
    headers.insert(proof::FORWARDED_HEADER, HeaderValue::from_str(assertion).unwrap());
    headers
}

/// A1–A3: the shared internal token is no authority without the edge's own assertion of this
/// request, and the assertion's caller must be a member signed in through the app.
#[sqlx::test(migrations = false)]
async fn web_enrollment_takes_only_the_edges_proof_of_an_app_member(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let session = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    let raw = body(&b.app, "v1", &endpoint("one"));
    let valid = claims(&session, &raw);

    let mut no_token = b.headers(&valid);
    no_token.remove("authorization");
    assert_eq!(b.sent(&no_token, &raw).await.0, StatusCode::UNAUTHORIZED);
    let mut no_assertion = b.headers(&valid);
    no_assertion.remove(proof::FORWARDED_HEADER);
    assert_eq!(b.sent(&no_assertion, &raw).await.0, StatusCode::UNAUTHORIZED);
    let forged = headers(&TestSigner::new().sign_claims(&valid));
    assert_eq!(b.sent(&forged, &raw).await.0, StatusCode::UNAUTHORIZED, "another key");

    let now = jiff::Timestamp::now().as_second();
    let slug = b.h.a.slug;
    let changes: Vec<(&str, Value)> = vec![
        ("issuer", json!({"iss": "https://edge.example.test"})),
        ("audience", json!({"aud": "kn-core"})),
        ("expired", json!({"iat": now - 200, "exp": now - 170})),
        ("future", json!({"iat": now + 200, "exp": now + 230})),
        ("lifetime", json!({"exp": now + 600})),
        ("method", json!({"htm": "GET"})),
        ("route", json!({"htu": format!("/{slug}/api/notify/push-messages")})),
        ("query", json!({"htu": format!("/{slug}/api/notify/push-devices?a=1")})),
        ("oidc", json!({"amr": "oidc", "capp": null})),
        (
            "pat",
            json!({"amr": "pat", "capp": null, "cjti": null, "cpid": Uuid::now_v7(), "cexp": now + 300}),
        ),
        (
            "service",
            json!({"amr": "service", "capp": null, "cexp": null, "cjti": null}),
        ),
        ("delegated", json!({"amr": "delegated", "act": Uuid::now_v7()})),
        ("impersonation", json!({"amr": "impersonation", "act": Uuid::now_v7()})),
        (
            "guest",
            json!({"sub": null, "amr": null, "nid": null, "aid": null, "capp": null, "cexp": null, "cjti": null}),
        ),
        ("no app", json!({"capp": null})),
        ("no credential", json!({"cexp": null, "cjti": null})),
        ("no binding", json!({"nid": null, "aid": null})),
        ("resource", json!({"rsrc": "https://app.example.test/x"})),
        ("no proof", json!({"webEnrollment": null})),
    ];
    for (name, change) in changes {
        let mut signed = claims(&session, &raw);
        for (key, value) in change.as_object().unwrap() {
            let signed = signed.as_object_mut().unwrap();
            if value.is_null() {
                signed.remove(key);
            } else {
                signed.insert(key.clone(), value.clone());
            }
        }
        let (status, _) = b.sent(&b.headers(&signed), &raw).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{name}");
    }

    // A signed caller the live tables do not confirm.
    for (name, change) in [
        ("another slug", json!({"htu": "/tenant-b/api/notify/push-devices"})),
        ("another member", json!({"sub": b.h.b.admin})),
        ("another assignment", json!({"aid": Uuid::now_v7()})),
        ("another node", json!({"nid": Uuid::now_v7()})),
        ("another token", json!({"cjti": Uuid::now_v7()})),
        ("another expiry", json!({"cexp": session.cexp + 1})),
    ] {
        let mut signed = claims(&session, &raw);
        for (key, value) in change.as_object().unwrap() {
            signed[key] = value.clone();
        }
        let (status, _) = b.sent(&b.headers(&signed), &raw).await;
        assert!(
            matches!(status, StatusCode::FORBIDDEN | StatusCode::SERVICE_UNAVAILABLE),
            "{name}: {status}"
        );
    }

    // The body the edge hashed is the only body: closed, one platform, the signed app.
    for changed in [
        body(&b.app, "v1", &endpoint("two")),
        body(&b.app, "v2", &endpoint("one")),
        [raw.as_slice(), b"\n"].concat(),
        raw[..raw.len() - 1].to_vec(),
    ] {
        assert_eq!(
            b.sent(&b.headers(&valid), &changed).await.0,
            StatusCode::UNAUTHORIZED,
            "changed bytes"
        );
    }
    let text = String::from_utf8(raw.clone()).unwrap();
    for closed in [
        text.replace("\"platform\":\"web\"", "\"platform\":\"web\",\"memberId\":\"x\""),
        text.replace("\"platform\":\"web\"", "\"platform\":\"apple\""),
        text.replace("\"platform\":\"web\"", "\"platform\":\"apple\",\"platform\":\"web\""),
        text.replace(&b.app, "kca_01jz0000000000000000000000"),
        text.replace(ORIGIN, "http://fcm.googleapis.com"),
        text.replace(ORIGIN, "https://user@fcm.googleapis.com"),
    ] {
        assert_ne!(closed, text);
        let raw = closed.as_bytes();
        let (status, answer) = b.sent(&b.headers(&claims(&session, raw)), raw).await;
        assert_eq!((status, code(&answer)), (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"));
    }
    let mut encoded = b.headers(&valid);
    encoded.insert("content-encoding", HeaderValue::from_static("gzip"));
    assert_eq!(b.sent(&encoded, &raw).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(b.stored().await, (0, 0));

    // The untouched request, and a portal member, enroll.
    assert_eq!(b.sent(&b.headers(&valid), &raw).await.0, StatusCode::CREATED);
    let portal = b.h.user(&b.h.a, "portal@tenant-a.example.com", "Standard User").await;
    b.run("UPDATE platform_user SET user_type='PORTAL' WHERE id=$1", portal)
        .await;
    let session = b.session(&b.h.a, &b.app, portal).await;
    assert_eq!(b.enroll(&session, &endpoint("portal")).await.0, StatusCode::CREATED);
    assert_eq!(b.stored().await, (2, 2));
}

/// A3, A6: the grant, the member and the app are read live in the enrollment's transaction.
#[sqlx::test(migrations = false)]
async fn web_enrollment_reads_the_live_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let member = b.h.user(&b.h.a, "member@tenant-a.example.com", "Standard User").await;
    for (what, sql) in [
        (
            "grant expired",
            "UPDATE identity.grant SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1",
        ),
        (
            "grant revoked",
            "UPDATE identity.grant SET revoked_at=clock_timestamp(),revoke_reason='sign-out' WHERE id=$1",
        ),
        (
            "another grant type",
            "UPDATE identity.grant SET grant_type='password' WHERE id=$1",
        ),
        (
            "resource grant",
            "UPDATE identity.grant SET resource='https://app.example.test/x' WHERE id=$1",
        ),
        (
            "token revoked",
            "UPDATE identity.grant_token SET revoked_at=clock_timestamp(),revoke_reason='assignment-switch' WHERE grant_id=$1",
        ),
        // Suspended and resumed: the grant is older than the member's status.
        (
            "status generation",
            "UPDATE platform_user SET status_changed_at=clock_timestamp() WHERE id=(SELECT user_id FROM identity.grant WHERE id=$1)",
        ),
    ] {
        let session = b.session(&b.h.a, &b.app, member).await;
        b.run(sql, session.grant).await;
        assert_eq!(
            b.enroll(&session, &endpoint("live")).await.0,
            StatusCode::FORBIDDEN,
            "{what}"
        );
    }
    let session = b.session(&b.h.a, &b.app, member).await;
    let app: Uuid = sqlx::query_scalar("SELECT id FROM connected_app WHERE client_id=$1")
        .bind(&b.app)
        .fetch_one(&mut b.h.tdb.admin().await)
        .await
        .unwrap();
    b.run("UPDATE connected_app SET active=false WHERE id=$1", app).await;
    assert_eq!(
        b.enroll(&session, &endpoint("live")).await.0,
        StatusCode::FORBIDDEN,
        "app"
    );
    b.run("UPDATE connected_app SET active=true WHERE id=$1", app).await;
    for (what, close, open) in [
        (
            "assignment",
            "UPDATE org_assignment SET status='SUSPENDED' WHERE user_id=$1",
            "UPDATE org_assignment SET status='ACTIVE' WHERE user_id=$1",
        ),
        (
            "member",
            "UPDATE platform_user SET status='INACTIVE' WHERE id=$1",
            "UPDATE platform_user SET status='ACTIVE' WHERE id=$1",
        ),
    ] {
        b.run(close, member).await;
        assert_eq!(
            b.enroll(&session, &endpoint("live")).await.0,
            StatusCode::FORBIDDEN,
            "{what}"
        );
        b.run(open, member).await;
    }
    assert_eq!(b.stored().await, (0, 0));
    // A suspension's cutoff is a whole second, and equality is refused.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let session = b.session(&b.h.a, &b.app, member).await;
    assert_eq!(b.enroll(&session, &endpoint("live")).await.0, StatusCode::CREATED);
}

/// A6: a revocation that holds the member's lock first wins, and a wait that outlives the access
/// token refuses.
#[sqlx::test(migrations = false)]
async fn web_enrollment_waits_for_the_member_lock_and_reads_again(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let lock = core_identity_data::browser_enrollment::user_lock_key(b.h.a.uuid(), b.h.a.admin);
    let revoked = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    let mut admin = b.h.tdb.admin().await;
    let mut tx = sqlx::Connection::begin(&mut admin).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock)
        .execute(&mut *tx)
        .await
        .unwrap();
    let revoke = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        sqlx::query("UPDATE identity.grant SET revoked_at=clock_timestamp(),revoke_reason='sign-out' WHERE id=$1")
            .bind(revoked.grant)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let url = endpoint("race");
    let ((status, _), ()) = tokio::join!(b.enroll(&revoked, &url), revoke);
    assert_eq!(status, StatusCode::FORBIDDEN, "the revocation came first");

    let short = b.session_for(&b.h.a, &b.app, b.h.a.admin, 2).await;
    let mut tx = sqlx::Connection::begin(&mut admin).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock)
        .execute(&mut *tx)
        .await
        .unwrap();
    let hold = async {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        tx.commit().await.unwrap();
    };
    let ((status, _), ()) = tokio::join!(b.enroll(&short, &url), hold);
    assert_eq!(status, StatusCode::FORBIDDEN, "the token expired during the wait");
    assert_eq!(b.stored().await, (0, 0));

    // The other order: an enrollment committed before the revocation stays, and no later one lands.
    let session = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    assert_eq!(b.enroll(&session, &url).await.0, StatusCode::CREATED);
    b.run(
        "UPDATE identity.grant SET revoked_at=clock_timestamp(),revoke_reason='sign-out' WHERE id=$1",
        session.grant,
    )
    .await;
    assert_eq!(b.enroll(&session, &url).await.0, StatusCode::FORBIDDEN);
    assert_eq!(b.stored().await, (1, 1));
}

/// R2, R5, R12: core checks the key, the push service and its addresses itself.
#[sqlx::test(migrations = false)]
async fn web_enrollment_checks_the_key_and_the_push_service(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut b = Browser::new(pool, connect).await;
    let session = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    let stale = body(&b.app, "v2", &endpoint("key"));
    let (status, answer) = b.sent(&b.headers(&claims(&session, &stale)), &stale).await;
    assert_eq!((status, code(&answer)), (StatusCode::CONFLICT, "PUSH_KEY_STALE"));
    for unlisted in [
        "https://push.example.test/capability-x",
        "https://other.googleapis.com/capability-x",
    ] {
        let (status, answer) = b.enroll(&session, unlisted).await;
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::UNPROCESSABLE_ENTITY, "PUSH_PROVIDER_UNSUPPORTED")
        );
    }
    for (what, addresses) in [
        ("private", Some(vec!["10.0.0.8"])),
        ("metadata", Some(vec!["169.254.169.254"])),
        ("loopback", Some(vec!["::1"])),
        ("mixed", Some(vec!["8.8.8.8", "192.168.1.2"])),
        ("no answer", None),
    ] {
        b.authority.egress = egress(addresses);
        let (status, _) = b.enroll(&session, &endpoint("dns")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{what}");
    }
    b.authority.egress = egress(Some(vec!["8.8.8.8"]));

    // The key retires while the enrollment waits for it.
    let mut admin = b.h.tdb.admin().await;
    let key = crate::testing::parse_any(&b.key).unwrap();
    let mut tx = sqlx::Connection::begin(&mut admin).await.unwrap();
    sqlx::query("UPDATE credential SET properties=jsonb_set(properties,'{state}','\"retiring\"') WHERE id=$1")
        .bind(key)
        .execute(&mut *tx)
        .await
        .unwrap();
    let url = endpoint("retiring");
    let retire = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        tx.commit().await.unwrap();
    };
    let ((status, _), ()) = tokio::join!(b.enroll(&session, &url), retire);
    assert_eq!(status, StatusCode::FORBIDDEN, "the key retired first");
    assert_eq!(b.enroll(&session, &url).await.0, StatusCode::FORBIDDEN, "retiring");
    assert_eq!(b.stored().await, (0, 0));
}

/// A7: one nonce is one enrollment, whoever sends it, however often and however it is signed.
#[sqlx::test(migrations = false)]
async fn web_enrollment_commits_a_nonce_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let session = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    let raw = body(&b.app, "v1", &endpoint("once"));
    let signed = claims(&session, &raw);
    // The test signer is deterministic: another issue time is another signature of the same proof.
    let mut again = signed.clone();
    again["iat"] = json!(signed["iat"].as_i64().unwrap() - 1);
    let (first, second) = (b.headers(&signed), b.headers(&again));
    assert_ne!(
        first[proof::FORWARDED_HEADER],
        second[proof::FORWARDED_HEADER],
        "two signatures of one proof"
    );
    let results = futures::future::join_all([&first, &second, &first, &second].map(|h| b.sent(h, &raw))).await;
    let created = results.iter().filter(|(s, _)| *s == StatusCode::CREATED).count();
    let replayed = results
        .iter()
        .filter(|(s, answer)| *s == StatusCode::CONFLICT && code(answer) == "PUSH_ENROLLMENT_REPLAY")
        .count();
    assert_eq!((created, replayed), (1, 3), "{results:?}");
    assert_eq!(b.stored().await, (1, 1));

    // Removing the device does not free its nonce, and neither does a restart.
    let mut admin = b.h.tdb.admin().await;
    sqlx::query("DELETE FROM notify.push_device")
        .execute(&mut admin)
        .await
        .unwrap();
    let restarted = Authority {
        keys: crate::testing::test_field_keys_on(&b.h.db),
        ..b.authority.clone()
    };
    assert_eq!(sent(&restarted, &first, &raw).await.0, StatusCode::CONFLICT);

    // The sweep deletes only what no assertion can still name.
    sqlx::query("INSERT INTO notify.web_push_enrollment_receipt(tenant_id,nonce,assertion_commitment,expires_at,retain_until) SELECT $1,decode(lpad(to_hex(n),32,'0'),'hex'),decode(repeat('00',32),'hex'),clock_timestamp()-interval '7 minutes',clock_timestamp()-interval '1 minute' FROM generate_series(1,1200) n")
        .bind(b.h.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let sweep = tokio::spawn(enrollment::cleanup_receipts(
        b.h.db.clone(),
        b.authority.tenants.clone(),
        cancel.clone(),
    ));
    for _ in 0..100 {
        if b.stored().await.1 == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cancel.cancel();
    sweep.await.unwrap();
    assert_eq!(b.stored().await, (0, 1), "the live receipt stays");
    assert_eq!(b.sent(&first, &raw).await.0, StatusCode::CONFLICT);

    // Without the receipt table nothing enrolls.
    sqlx::query("DROP TABLE notify.web_push_enrollment_receipt")
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        b.enroll(&session, &endpoint("once")).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let devices: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.push_device")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(devices, 0);
}

/// R3: one browser is one device per tenant and app, and moves only with a fresh registration.
#[sqlx::test(migrations = false)]
async fn web_enrollment_isolates_tenants_and_apps_and_moves_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let (second_app, _) = web_app(&b.h, &b.h.a, "browser-two").await;
    let (foreign_app, _) = web_app(&b.h, &b.h.b, "browser-one").await;
    let url = endpoint("shared");
    let raw = body(&b.app, "v1", &url);
    let mine = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    let old = b.headers(&claims(&mine, &raw));
    let (status, first) = b.sent(&old, &raw).await;
    assert_eq!(status, StatusCode::CREATED);
    for session in [
        b.session(&b.h.a, &second_app, b.h.a.admin).await,
        b.session(&b.h.b, &foreign_app, b.h.b.admin).await,
    ] {
        assert_eq!(b.enroll(&session, &url).await.0, StatusCode::CREATED, "its own device");
    }
    // An app of the other tenant is unknown here.
    let crossed = b.session(&b.h.a, &foreign_app, b.h.a.admin).await;
    assert_eq!(b.enroll(&crossed, &url).await.0, StatusCode::FORBIDDEN);
    assert_eq!(b.stored().await, (3, 3));

    let peer = b.h.user(&b.h.a, "peer@tenant-a.example.com", "Standard User").await;
    let theirs = b.session(&b.h.a, &b.app, peer).await;
    let (status, moved) = b.enroll(&theirs, &url).await;
    assert_eq!(
        (status, &moved["id"]),
        (StatusCode::OK, &first["id"]),
        "the browser moved"
    );
    let (status, answer) = b.sent(&old, &raw).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "PUSH_ENROLLMENT_REPLAY"),
        "a stale proof moves nothing back"
    );
    let owner: Uuid = sqlx::query_scalar("SELECT user_id FROM notify.push_device WHERE tenant_id=$1 AND app_id=$2")
        .bind(b.h.a.uuid())
        .bind(&b.app)
        .fetch_one(&mut b.h.tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(owner, peer);
}

/// R13: a delivery read names one enrollment exactly and gets that subscription and its key.
#[sqlx::test(migrations = false)]
async fn web_push_delivery_opens_only_the_named_revision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let session = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    assert_eq!(b.enroll(&session, &endpoint("one")).await.0, StatusCode::CREATED);
    let (tenant, member) = (b.h.a.uuid(), b.h.a.admin);
    let old = b.device(member).await;
    let (status, answer) = b.deliver(tenant, member, old).await;
    assert_eq!(status, StatusCode::OK, "{}", code(&answer));
    assert_eq!(answer["secret"]["subscription"]["endpoint"], endpoint("one"));
    assert_eq!(answer["secret"]["subscription"]["p256dh"], POINT);
    assert_eq!(answer["properties"]["keyVersion"], "v1");
    assert!(answer["secret"]["privateKey"].is_string());

    assert_eq!(b.enroll(&session, &endpoint("one")).await.0, StatusCode::OK);
    let new = b.device(member).await;
    assert_eq!(old.0, new.0);
    let peer = b.h.user(&b.h.a, "peer@tenant-a.example.com", "Standard User").await;
    for (what, tenant, member, device) in [
        ("the old revision", tenant, member, old),
        ("another member", tenant, peer, new),
        ("another device", tenant, member, (Uuid::now_v7(), new.1)),
        ("another tenant", b.h.b.uuid(), member, new),
        ("an unknown tenant", Uuid::now_v7(), member, new),
    ] {
        let (status, answer) = b.deliver(tenant, member, device).await;
        assert_eq!((status, code(&answer)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{what}");
        assert!(!answer.to_string().contains("capability-one"), "{what}");
    }
    assert_eq!(b.deliver(tenant, member, new).await.0, StatusCode::OK);
    b.run("UPDATE platform_user SET status='INACTIVE' WHERE id=$1", member)
        .await;
    assert_eq!(
        b.deliver(tenant, member, new).await.0,
        StatusCode::NOT_FOUND,
        "an inactive member"
    );
}

/// R7, R13: a retiring key still delivers to the browsers enrolled with it; a deactivated one does
/// not, and neither does a deactivated app.
#[sqlx::test(migrations = false)]
async fn web_push_delivery_refuses_a_deactivated_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let session = b.session(&b.h.a, &b.app, b.h.a.admin).await;
    assert_eq!(b.enroll(&session, &endpoint("one")).await.0, StatusCode::CREATED);
    let (tenant, member) = (b.h.a.uuid(), b.h.a.admin);
    let device = b.device(member).await;
    let change = async |attributes: Value| {
        let (status, body) = b.h.patch(&b.h.a, member, "credentials", &b.key, attributes).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    };
    change(json!({"properties": key_properties(&b.app, "retiring")})).await;
    assert_eq!(b.deliver(tenant, member, device).await.0, StatusCode::OK, "retiring");
    let key = crate::testing::parse_any(&b.key).unwrap();
    b.run("UPDATE credential SET active=false WHERE id=$1", key).await;
    assert_eq!(
        b.deliver(tenant, member, device).await.0,
        StatusCode::NOT_FOUND,
        "the key"
    );
    b.run("UPDATE credential SET active=true WHERE id=$1", key).await;
    assert_eq!(b.deliver(tenant, member, device).await.0, StatusCode::OK);
    let app: Uuid = sqlx::query_scalar("SELECT id FROM connected_app WHERE client_id=$1")
        .bind(&b.app)
        .fetch_one(&mut b.h.tdb.admin().await)
        .await
        .unwrap();
    b.run("UPDATE connected_app SET active=false WHERE id=$1", app).await;
    assert_eq!(
        b.deliver(tenant, member, device).await.0,
        StatusCode::NOT_FOUND,
        "the app"
    );
}

/// R13: the capability answers a private key, so only the internal token reaches it.
#[sqlx::test(migrations = false)]
async fn web_push_delivery_needs_the_internal_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let b = Browser::new(pool, connect).await;
    let request = json!({"tenantId": b.h.a.uuid(), "memberId": b.h.a.admin, "deviceId": Uuid::now_v7(), "revision": Uuid::now_v7()});
    for token in [None, Some("wrong")] {
        let (status, _) = b.h.internal(Method::POST, DELIVERY, token, Some(request.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = b.h.internal(Method::POST, DELIVERY, Some(TOKEN), Some(request)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) =
        b.h.internal(
            Method::POST,
            DELIVERY,
            Some(TOKEN),
            Some(json!({"tenantId": b.h.a.uuid()})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
