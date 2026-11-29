//! Kn-dev spec p8/03 R16–R18: the device authorization grant over a migrated database and the
//! served routes: what the KV store keeps, the approval by a code-flow token and the one-time
//! redemption.

use super::*;
use crate::oidc::device::DEVICE_CODE_GRANT;
use crate::oidc::dpop::testing::DeviceKey;
use crate::settings::UI_BASE_URL;
use crate::store::kv::Bucket;

async fn device_stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    stack_with(pool, connect, vec![(UI_BASE_URL, json!("https://ui.test/"))], false).await
}

impl Stack {
    /// `POST I/oauth2/device_authorization` for the native client bound to `key`.
    async fn device_authorization(&self, key: &DeviceKey) -> Answer {
        let jkt = key.jkt();
        self.form(
            &format!("/{SLUG}/oauth2/device_authorization"),
            &Jar::default(),
            &[("client_id", NATIVE), ("dpop_jkt", jkt.as_str())],
        )
        .await
    }

    /// The device grant's poll with a proof by `key`.
    async fn poll_device(&self, device_code: &str, key: &DeviceKey) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", DEVICE_CODE_GRANT),
                ("client_id", NATIVE),
                ("device_code", device_code),
            ])
            .finish();
        self.send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &[("dpop", self.proof(key)), ("user-agent", "Kelta Watch/1.0".to_owned())],
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    /// `POST I/device-approvals` by `user` holding `jti`.
    async fn decide_device(&self, user: Uuid, jti: Uuid, user_code: &str, decision: &str) -> Answer {
        self.send_as(
            "POST",
            &format!("/{SLUG}/device-approvals"),
            user,
            jti,
            Some(json!({"data": {"type": "device-approvals", "attributes": {"userCode": user_code, "decision": decision}}})),
        )
        .await
    }
}

fn error_of(answer: &Answer) -> String {
    answer.json()["error"].as_str().unwrap_or_default().to_owned()
}

/// R16: neither the device code nor the user code is a KV key or inside a stored value; the
/// keys are `dc.` and `uc.` with a SHA-256 hex digest.
#[sqlx::test(migrations = false)]
async fn codes_are_stored_only_as_hashes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = device_stack(pool, connect).await;
    let key = DeviceKey::new();
    let answer = s.device_authorization(&key).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let body = answer.json();
    let device_code = body["device_code"].as_str().unwrap().to_owned();
    let shown = body["user_code"].as_str().unwrap().to_owned();
    let user_code: String = shown.chars().filter(char::is_ascii_alphabetic).collect();
    assert_eq!(user_code.len(), 8, "{shown}");

    let stored = s.h.kv.dump(Bucket::Pending);
    assert_eq!(
        stored.len(),
        2,
        "{:?}",
        stored.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
    for (stored_key, value) in &stored {
        let (prefix, digest) = stored_key.split_once('.').unwrap();
        assert!(["dc", "uc"].contains(&prefix), "{stored_key}");
        assert_eq!(digest.len(), 64, "{stored_key}");
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()), "{stored_key}");
        let text = String::from_utf8_lossy(value);
        for secret in [device_code.as_str(), user_code.as_str(), shown.as_str()] {
            assert!(!stored_key.contains(secret), "{stored_key}");
            assert!(!text.contains(secret), "a code in the value of {stored_key}");
        }
    }
}

/// R17, R18: the user approves with a first-party code-flow token; the device's next poll
/// redeems once (a grant with no session, bound to the device's key); a second redemption is
/// `invalid_grant` and revokes that grant (`device-code-reuse`).
#[sqlx::test(migrations = false)]
async fn approved_code_redeems_once_and_the_second_revokes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = device_stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let browser = s.seed_grant(&ada, CLIENT, None).await;
    let key = DeviceKey::new();
    let issued = s.device_authorization(&key).await.json();
    let device_code = issued["device_code"].as_str().unwrap().to_owned();
    let user_code = issued["user_code"].as_str().unwrap().to_owned();

    let pending = s.poll_device(&device_code, &key).await;
    assert_eq!(error_of(&pending), "authorization_pending", "{}", pending.body);

    let approved = s.decide_device(ada.user_id, browser.jti, &user_code, "approve").await;
    assert_eq!(approved.status, 201, "{}", approved.body);
    assert_eq!(approved.json()["data"]["attributes"]["decision"], "approve");
    let again = s.decide_device(ada.user_id, browser.jti, &user_code, "approve").await;
    assert_eq!(
        again.status, 404,
        "a decided code cannot be decided again: {}",
        again.body
    );

    let redeemed = s.poll_device(&device_code, &key).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    assert!(redeemed.json()["refresh_token"].as_str().is_some());
    let access = redeemed.json()["access_token"].as_str().unwrap().to_owned();
    let grant = {
        let mut admin = s.tdb.admin().await;
        let row: (Uuid, Option<Uuid>, String, Option<String>) = sqlx::query_as(
            "SELECT id, session_sid, grant_type, dpop_jkt FROM identity.grant WHERE user_id = $1 AND client_id = $2",
        )
        .bind(ada.user_id)
        .bind(NATIVE)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(row.1, None, "no browser session");
        assert_eq!(row.2, "device_code");
        assert_eq!(row.3, Some(key.jkt()));
        row.0
    };
    let (agent, _, _) = s.grant_device(grant).await;
    assert_eq!(agent.as_deref(), Some("Kelta Watch/1.0"));

    let second = s.poll_device(&device_code, &key).await;
    assert_eq!(error_of(&second), "invalid_grant", "{}", second.body);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["device-code-reuse"]);
    assert_eq!(s.userinfo(&access).await.status, 401);
    assert_eq!(s.userinfo(&browser.access).await.status, 200, "the browser grant stays");
}

/// R17: a delegated or unknown token cannot approve: a caller whose `jti` is no grant of theirs
/// is `401`, and nothing is decided.
#[sqlx::test(migrations = false)]
async fn an_unknown_token_cannot_approve(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = device_stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let issued = s.device_authorization(&key).await.json();
    let user_code = issued["user_code"].as_str().unwrap().to_owned();
    let refused = s
        .decide_device(ada.user_id, Uuid::now_v7(), &user_code, "approve")
        .await;
    assert_eq!(refused.status, 401, "{}", refused.body);
    let device_code = issued["device_code"].as_str().unwrap();
    assert_eq!(
        error_of(&s.poll_device(device_code, &key).await),
        "authorization_pending"
    );
}
