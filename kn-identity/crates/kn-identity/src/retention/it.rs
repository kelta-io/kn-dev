//! kn-dev spec p5/08 C24 over a migrated database: the grant retention sweep and its signed
//! native job call.
#![allow(clippy::unwrap_used)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt as _;
use uuid::Uuid;

use super::*;
use crate::it::{SLUG, Stack, stack_with};
use crate::settings::{GRANT_RETENTION_DRY_RUN, GRANT_RETENTION_MAX_AGE_DAYS, PUBLIC_BASE_URL};

const BASE: &str = "https://kelta.test";

async fn retention_stack(pool: PgPoolOptions, connect: PgConnectOptions, dry_run: bool, batches: (u64, u64)) -> Stack {
    stack_with(
        pool,
        connect,
        vec![
            (GRANT_RETENTION_MAX_AGE_DAYS, json!(30)),
            (GRANT_RETENTION_DRY_RUN, json!(dry_run)),
            (PUBLIC_BASE_URL, json!(BASE)),
            ("retention.batch-size", json!(batches.0)),
            ("retention.max-batches", json!(batches.1)),
        ],
        false,
    )
    .await
}

impl Stack {
    /// `count` grants of `user` that end `days` from now (negative: in the past), revoked when
    /// `revoked`; answers their ids.
    async fn grants_ending(&self, user: Uuid, days: i32, count: i32, revoked: bool) -> Vec<Uuid> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
             created_at, updated_at, grant_type, revoked_at, revoke_reason, org_assignment_id, org_node_id) \
             SELECT gen_random_uuid(), $1, $2, 'kelta-platform', ARRAY['openid'], now() - interval '400 days', \
             now() + make_interval(days => $3), now() - interval '400 days', now(), 'authorization_code', \
             CASE WHEN $5 THEN now() - interval '1 day' END, CASE WHEN $5 THEN 'sign-out' END, \
             gen_random_uuid(), $1 \
             FROM generate_series(1, $4) RETURNING id",
        )
        .bind(self.tenant)
        .bind(user)
        .bind(days)
        .bind(count)
        .bind(revoked)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn grant_count(&self) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM identity.grant WHERE tenant_id = $1")
            .bind(self.tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn bounds(&self) -> Bounds {
        let values = self.h.state.settings.tenant(self.tenant_id()).await.unwrap();
        Bounds::of(&values, &self.h.state.settings.platform())
    }

    async fn sweep_now(&self) -> Summary {
        sweep(
            &self.h.state.db,
            &crate::store::scope(self.tenant_id()),
            self.bounds().await,
        )
        .await
        .unwrap()
    }
}

/// C24: only grants whose `expires_at` is before now less the window go, revoked or not; their
/// tokens go with them.
#[sqlx::test(migrations = false)]
async fn deletes_only_grants_past_the_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = retention_stack(pool, connect, false, (1000, 20)).await;
    let user = s.user("ada@example.test").await;
    let old = s.grants_ending(user.user_id, -100, 2, false).await;
    let old_revoked = s.grants_ending(user.user_id, -31, 1, true).await;
    let recent = s.grants_ending(user.user_id, -29, 1, true).await;
    let seeded = s.seed_grant(&user, "kelta-platform", None).await;
    let summary = s.sweep_now().await;
    assert_eq!((summary.matched, summary.deleted, summary.remaining), (3, 3, false));
    assert!(!summary.bounds.dry_run);
    let mut admin = s.tdb.admin().await;
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM identity.grant WHERE tenant_id = $1")
        .bind(s.tenant)
        .fetch_all(&mut admin)
        .await
        .unwrap();
    for gone in old.iter().chain(&old_revoked) {
        assert!(!left.contains(gone));
    }
    assert!(left.contains(&recent[0]));
    assert!(left.contains(&seeded.grant));
    let output = summary.output();
    assert_eq!(output["dryRun"], false);
    assert_eq!(output["matched"], 3);
    assert!(output["cutoff"].as_str().unwrap().parse::<jiff::Timestamp>().is_ok());
}

/// C24, spec p1/09b finding 20: a grant that has not expired stays, whatever its age, revoked or
/// not, so a live refresh family and its rotated rows survive.
#[sqlx::test(migrations = false)]
async fn never_a_live_family(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = retention_stack(pool, connect, false, (1000, 20)).await;
    let user = s.user("ada@example.test").await;
    let seeded = s.seed_grant(&user, "kelta-platform", None).await;
    s.grants_ending(user.user_id, 5, 2, true).await;
    let before = s.grant_count().await;
    let tokens_before = s.token_rows(seeded.grant).await.len();
    let summary = s.sweep_now().await;
    assert_eq!((summary.matched, summary.deleted), (0, 0));
    assert_eq!(s.grant_count().await, before);
    assert_eq!(s.token_rows(seeded.grant).await.len(), tokens_before);
}

/// C24: dry-run selects the same grants and deletes nothing.
#[sqlx::test(migrations = false)]
async fn dry_run_deletes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = retention_stack(pool, connect, true, (1000, 20)).await;
    let user = s.user("ada@example.test").await;
    s.grants_ending(user.user_id, -100, 3, false).await;
    let summary = s.sweep_now().await;
    assert_eq!((summary.matched, summary.deleted), (3, 0));
    assert_eq!(summary.output()["dryRun"], true);
    assert_eq!(s.grant_count().await, 3);
}

/// Spec p3/04 C4: at most `retention.max-batches` batches of `retention.batch-size`, oldest
/// first; `remaining` says the bound was reached.
#[sqlx::test(migrations = false)]
async fn batches_are_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = retention_stack(pool, connect, false, (100, 1)).await;
    let user = s.user("ada@example.test").await;
    let oldest = s.grants_ending(user.user_id, -300, 60, false).await;
    s.grants_ending(user.user_id, -100, 90, false).await;
    let summary = s.sweep_now().await;
    assert_eq!((summary.matched, summary.deleted, summary.remaining), (100, 100, true));
    let mut admin = s.tdb.admin().await;
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM identity.grant WHERE tenant_id = $1")
        .bind(s.tenant)
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(left.len(), 50);
    assert!(oldest.iter().all(|id| !left.contains(id)), "oldest first");
    let next = s.sweep_now().await;
    assert_eq!((next.deleted, next.remaining), (50, false));
}

fn signed_call(s: &Stack, key: &kn_jose::jws::SigningKey, body: &str, run: Uuid, slug: &str) -> String {
    let outgoing = kn_jose::call::OutgoingCall {
        method: "POST",
        base_url: NATIVE_BASE,
        path: "/jobs/authorization.retention",
        query: None,
        body: body.as_bytes(),
        content_type: Some("application/json"),
        idempotency_key: Some(&run.to_string()),
        access_token: None,
        principal_token: None,
    };
    kn_jose::call::CallClaims::bind(
        kn_jose::call::CallSubject {
            issuer: &format!("{BASE}/api/modules"),
            install_id: "kn-identity",
            tenant_id: &s.tenant.to_string(),
            tenant_slug: slug,
            caller: None,
            route: None,
        },
        &outgoing,
        s.h.state.clock.now().as_second(),
        30,
        Uuid::new_v4().to_string(),
    )
    .sign(key)
    .unwrap()
}

async fn post(s: &Stack, token: Option<&str>, body: &str, run: Uuid) -> (StatusCode, Value) {
    let mut request = Request::post(JOB_PATH)
        .header("content-type", "application/json")
        .header("idempotency-key", run.to_string());
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = crate::internal::router(s.h.state.clone())
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// C24: an unsigned call, a token core never signed and a call for another tenant's slug are
/// `401` before the body is read; core's signed call runs the sweep and answers the output.
#[sqlx::test(migrations = false)]
async fn an_unsigned_job_call_is_refused_before_the_body(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = retention_stack(pool, connect, false, (1000, 20)).await;
    let user = s.user("ada@example.test").await;
    s.grants_ending(user.user_id, -100, 1, false).await;
    let (key, _) = kn_jose::jws::SigningKey::generate().unwrap();
    let (stranger, _) = kn_jose::jws::SigningKey::generate().unwrap();
    s.h.core.serve_module_call_keys(&[&key]);
    let run = Uuid::now_v7();
    let body = json!({"runId": run, "job": JOB_KEY, "parameters": {}, "timeoutMs": 60000}).to_string();

    assert_eq!(post(&s, None, &body, run).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        post(&s, Some("not.a.jws"), &body, run).await.0,
        StatusCode::UNAUTHORIZED
    );
    let forged = signed_call(&s, &stranger, &body, run, SLUG);
    assert_eq!(post(&s, Some(&forged), &body, run).await.0, StatusCode::UNAUTHORIZED);
    let wrong_slug = signed_call(&s, &key, &body, run, "other");
    assert_eq!(
        post(&s, Some(&wrong_slug), &body, run).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(s.grant_count().await, 1, "a refused call deletes nothing");

    let bad = json!({"runId": run, "job": JOB_KEY, "parameters": {"x": 1}, "timeoutMs": 60000}).to_string();
    let token = signed_call(&s, &key, &bad, run, SLUG);
    let (status, answer) = post(&s, Some(&token), &bad, run).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["errors"][0]["code"], "PARAMETERS_INVALID");

    let token = signed_call(&s, &key, &body, run, SLUG);
    let (status, answer) = post(&s, Some(&token), &body, run).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["output"]["deleted"], 1);
    assert_eq!(answer["output"]["dryRun"], false);
    assert_eq!(s.grant_count().await, 0);
    let (replayed, _) = post(&s, Some(&token), &body, run).await;
    assert_eq!(replayed, StatusCode::UNAUTHORIZED, "a replayed call is refused");
}
