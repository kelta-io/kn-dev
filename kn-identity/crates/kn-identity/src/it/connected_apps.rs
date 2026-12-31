//! kn-dev spec p5/08 over a migrated database and the served routes: the secrets (C6, C7), the
//! `client_credentials` grant (C11, C12), the grants routes (C20, C21), the reconciliation (C10)
//! and the audit (C22).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::*;
use crate::connected_apps::registry::{self, tests::app as app_row};
use crate::core_client::ConnectedApp;

const JSON_API: &str = "application/vnd.api+json";

/// A tenant admin who holds `MANAGE_CONNECTED_APPS`.
async fn apps_admin(s: &Stack) -> Principal {
    let mut caller = s.user("apps-admin@example.test").await;
    caller.system_permissions = vec![crate::connected_apps::MANAGE.to_owned()];
    s.h.core.put_principal(caller.clone());
    caller
}

/// A confidential machine app of the stack's tenant with an `ACTIVE` app principal, loaded into
/// the registry.
async fn machine_app(s: &Stack, client: &str) -> ConnectedApp {
    let principal = s.service_user().await;
    let mut app = app_row(s.tenant, client);
    app.principal_id = Some(principal);
    s.h.app(app.clone()).await;
    app
}

fn client_id(n: u8) -> String {
    format!("kca_0123456789abcdefghjkmnp{}", char::from(b'a' + n))
}

fn basic(id: &str, secret: &str) -> (&'static str, String) {
    (
        "authorization",
        format!("Basic {}", STANDARD.encode(format!("{id}:{secret}"))),
    )
}

/// An app's wire id, the form these routes take and serve (kn-dev spec p8/06 R18a).
fn coa(app: Uuid) -> String {
    crate::wire::wire(crate::wire::CONNECTED_APP, app)
}

impl Stack {
    async fn post_secret(&self, caller: Uuid, app: Uuid, attributes: Value) -> Answer {
        let body = json!({"data": {"type": "connected-app-secrets", "attributes": attributes,
            "relationships": {"connectedApp": {"data": {"type": "connected-apps", "id": coa(app)}}}}});
        self.send(
            "POST",
            &format!("/{SLUG}/connected-app-secrets"),
            Some(caller),
            &[("accept", JSON_API.to_owned())],
            Some((JSON_API, body.to_string())),
        )
        .await
    }

    async fn api_get(&self, caller: Uuid, path: &str) -> Answer {
        self.send(
            "GET",
            &format!("/{SLUG}{path}"),
            Some(caller),
            &[("accept", JSON_API.to_owned())],
            None,
        )
        .await
    }

    async fn api_delete(&self, caller: Uuid, path: &str) -> Answer {
        self.send(
            "DELETE",
            &format!("/{SLUG}{path}"),
            Some(caller),
            &[("accept", JSON_API.to_owned())],
            None,
        )
        .await
    }

    /// A secret of `app`, minted by `caller`.
    async fn secret_of(&self, caller: Uuid, app: Uuid) -> (String, String) {
        let minted = self.post_secret(caller, app, json!({})).await;
        assert_eq!(minted.status, 201, "{}", minted.body);
        let data = &minted.json()["data"];
        (
            data["id"].as_str().unwrap().to_owned(),
            data["attributes"]["secret"].as_str().unwrap().to_owned(),
        )
    }

    async fn machine_token(&self, client: &str, secret: &str, scope: Option<&str>) -> Answer {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "client_credentials");
        if let Some(scope) = scope {
            form.append_pair("scope", scope);
        }
        self.send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &[basic(client, secret)],
            Some(("application/x-www-form-urlencoded", form.finish())),
        )
        .await
    }

    async fn grants_of(&self, user: Uuid) -> Vec<(Uuid, Option<String>)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT id, revoke_reason FROM identity.grant WHERE user_id = $1 ORDER BY id")
            .bind(user)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }
}

fn claims_of(token: &str) -> Value {
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(&crate::util::b64url_decode(payload).unwrap()).unwrap()
}

/// C6, C7: the mint answers the secret once (`201`, `Location`, `no-store`, `no-referrer`); the
/// list and the read never show it; a third live secret, a public app, a caller who does not cover
/// the app and a caller without `MANAGE_CONNECTED_APPS` are refused; a deleted secret is refused
/// at the token endpoint at once.
#[sqlx::test(migrations = false)]
async fn secrets_mint_once_list_without_the_secret_and_refuse_past_the_limit(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;

    let minted = s.post_secret(admin.user_id, app.app_id, json!({})).await;
    assert_eq!(minted.status, 201, "{}", minted.body);
    assert_eq!(minted.headers["cache-control"], "no-store");
    assert_eq!(minted.headers["referrer-policy"], "no-referrer");
    let data = minted.json()["data"].clone();
    let id = data["id"].as_str().unwrap().to_owned();
    assert!(
        minted.headers["location"]
            .to_str()
            .unwrap()
            .ends_with(&format!("/connected-app-secrets/{id}"))
    );
    let value = data["attributes"]["secret"].as_str().unwrap().to_owned();
    assert!(value.starts_with("kcs_") && value.len() == 47, "{value}");
    assert_eq!(data["attributes"]["hint"], value[value.len() - 4..]);
    assert_eq!(data["attributes"]["lastUsedAt"], Value::Null);
    assert!(
        s.h.core
            .app_reads()
            .contains(&(s.tenant, app.app_id, Some(admin.user_id))),
        "the mint reads the app from core with the caller"
    );

    let listed = s
        .api_get(
            admin.user_id,
            &format!("/connected-app-secrets?filter[connectedApp]={}", coa(app.app_id)),
        )
        .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let one = s.api_get(admin.user_id, &format!("/connected-app-secrets/{id}")).await;
    assert_eq!(one.status, 200, "{}", one.body);
    for answer in [&listed, &one] {
        assert!(!answer.body.contains(&value), "{}", answer.body);
        assert!(!answer.body.contains("\"secret\""), "{}", answer.body);
    }
    for served in [&listed.json()["data"][0], &one.json()["data"]] {
        assert_eq!(
            served["relationships"]["connectedApp"]["data"]["id"],
            coa(app.app_id),
            "the app's wire id"
        );
    }
    // A bare UUID names no app.
    let bare = format!("/connected-app-secrets?filter[connectedApp]={}", app.app_id);
    assert_eq!(s.api_get(admin.user_id, &bare).await.status, 404);
    let required = s.api_get(admin.user_id, "/connected-app-secrets").await;
    assert_eq!(required.status, 400, "{}", required.body);

    let (_, second) = s.secret_of(admin.user_id, app.app_id).await;
    let third = s.post_secret(admin.user_id, app.app_id, json!({})).await;
    assert_eq!(third.status, 409, "{}", third.body);
    assert!(third.body.contains("SECRET_LIMIT_REACHED"), "{}", third.body);

    let mut public = app_row(s.tenant, &client_id(1));
    public.client_type = crate::clients::ClientType::Public;
    public.grant_types = vec!["authorization_code".into()];
    s.h.app(public.clone()).await;
    let refused = s.post_secret(admin.user_id, public.app_id, json!({})).await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    assert!(refused.body.contains("PUBLIC_CLIENT"), "{}", refused.body);

    let wide = machine_app(&s, &client_id(2)).await;
    s.h.core.set_covers(wide.app_id, false);
    let refused = s.post_secret(admin.user_id, wide.app_id, json!({})).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(refused.body.contains("CONSENT_EXCEEDS_CALLER"), "{}", refused.body);

    let plain = s.user("plain@example.test").await;
    let refused = s.post_secret(plain.user_id, app.app_id, json!({})).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    let unknown = s.post_secret(admin.user_id, Uuid::now_v7(), json!({})).await;
    assert_eq!(unknown.status, 404, "{}", unknown.body);
    let past = s
        .post_secret(admin.user_id, wide.app_id, json!({"expiresAt": "2020-01-01T00:00:00Z"}))
        .await;
    assert!(matches!(past.status, 400 | 403), "{}", past.body);

    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    let deleted = s
        .api_delete(admin.user_id, &format!("/connected-app-secrets/{id}"))
        .await;
    assert_eq!(deleted.status, 204, "{}", deleted.body);
    let refused = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(refused.status, 401, "{}", refused.body);
    assert_eq!(s.machine_token(&app.client_id, &second, None).await.status, 200);

    let created = crate::audit::it::named(&s, "connected-app.secret-created").await;
    assert_eq!(created.len(), 2);
    assert_eq!(
        crate::audit::it::named(&s, "connected-app.secret-deleted").await.len(),
        1
    );
    for event in crate::audit::it::events(&s).await {
        assert!(!event.to_string().contains(&value), "{event}");
        assert!(!event.to_string().contains(&second), "{event}");
    }
}

/// C11, C12: the machine token is the app principal's (`client_id`, `SERVICE`, `aud` `I/api`,
/// `auth_method` `service`, `scope` `api`, the app's lifetime), no refresh or ID token; each issue
/// is its own grant, whose `expires_at` is the token's `exp`.
#[sqlx::test(migrations = false)]
async fn machine_token_claims_and_one_grant_per_issue(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let principal = app.principal_id.unwrap();
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;

    let issued = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    assert_eq!(issued.headers["cache-control"], "no-store");
    let answer = issued.json();
    assert_eq!(answer["token_type"], "Bearer");
    assert_eq!(answer["scope"], "api");
    assert_eq!(answer["expires_in"], 900);
    assert!(answer.get("refresh_token").is_none() && answer.get("id_token").is_none());
    let claims = claims_of(answer["access_token"].as_str().unwrap());
    assert_eq!(claims["sub"], principal.to_string());
    assert_eq!(claims["client_id"], app.client_id);
    assert_eq!(claims["user_type"], "SERVICE");
    assert_eq!(claims["auth_method"], "service");
    assert_eq!(claims["aud"], json!([format!("{ISSUER_BASE}/{SLUG}/api")]));
    assert_eq!(claims["scope"], json!(["api"]));
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 900);
    assert!(claims.get("email").is_none());

    let again = s.machine_token(&app.client_id, &value, Some("api")).await;
    assert_eq!(again.status, 200, "{}", again.body);
    let grants = s.grants_of(principal).await;
    assert_eq!(grants.len(), 2, "one grant per issue");

    let listed = s
        .api_get(
            admin.user_id,
            &format!("/connected-app-grants?filter[connectedApp]={}", coa(app.app_id)),
        )
        .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let data = listed.json()["data"].as_array().unwrap().clone();
    assert_eq!(data.len(), 2);
    let second = claims_of(again.json()["access_token"].as_str().unwrap());
    let newest = &data[0];
    assert_eq!(newest["type"], "connected-app-grants");
    assert_eq!(newest["attributes"]["grantType"], "client_credentials");
    assert_eq!(newest["attributes"]["scope"], json!(["api"]));
    assert_eq!(newest["relationships"]["user"]["data"]["id"], principal.to_string());
    assert_eq!(
        newest["attributes"]["expiresAt"]
            .as_str()
            .unwrap()
            .parse::<Timestamp>()
            .unwrap()
            .as_second(),
        second["exp"].as_i64().unwrap()
    );
    assert!(
        !listed.body.contains(second["jti"].as_str().unwrap()),
        "no jti is listed"
    );
    assert_eq!(
        crate::audit::it::named(&s, "connected-app.token-issued").await.len(),
        1,
        "issues coalesce per (app, subject)"
    );
}

/// C11's checks in order: client authentication (an unknown client, a wrong secret, a public app),
/// the grant type, the scope, the principal; a refusal for one of the tenant's apps is audited, any
/// other only counted.
#[sqlx::test(migrations = false)]
async fn client_credentials_check_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;

    let unknown = s.machine_token(&client_id(9), &value, None).await;
    assert_eq!(unknown.status, 401, "{}", unknown.body);
    assert_eq!(unknown.json()["error"], "invalid_client");
    assert!(
        crate::audit::it::named(&s, "connected-app.token-refused")
            .await
            .is_empty(),
        "an unknown client writes no entry"
    );

    let wrong = s.machine_token(&app.client_id, "kcs_wrong", None).await;
    assert_eq!(wrong.status, 401, "{}", wrong.body);
    assert!(wrong.headers.contains_key("www-authenticate"));
    assert_eq!(
        crate::audit::it::named(&s, "connected-app.token-refused").await.len(),
        1
    );

    for (scope, error) in [
        ("openid", "invalid_scope"),
        ("api admin", "invalid_scope"),
        ("", "invalid_scope"),
    ] {
        let refused = s.machine_token(&app.client_id, &value, Some(scope)).await;
        assert_eq!(refused.status, 400, "{scope:?}: {}", refused.body);
        assert_eq!(refused.json(), json!({"error": error}), "{scope:?}");
    }

    let mut code_only = app.clone();
    code_only.grant_types = vec!["authorization_code".into()];
    code_only.redirect_uris = vec!["https://app.example.test/callback".into()];
    s.h.app(code_only).await;
    let refused = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert_eq!(refused.json(), json!({"error": "unauthorized_client"}));

    s.h.app(app.clone()).await;
    let mut suspended = s.h.core.principal_of(s.tenant, app.principal_id.unwrap());
    suspended.status = "INACTIVE".into();
    s.h.core.put_principal(suspended);
    let refused = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(refused.status, 401, "{}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_client");
}

/// C12: past `identity.connected-apps.max-live-machine-grants` the oldest live machine grant is
/// revoked (`grant-limit`), and the eviction's audit coalesces per app.
#[sqlx::test(migrations = false)]
async fn past_the_cap_the_oldest_live_grant_is_revoked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![(crate::settings::APP_MAX_LIVE_MACHINE_GRANTS, json!(2))],
        false,
    )
    .await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let principal = app.principal_id.unwrap();
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    for _ in 0..4 {
        assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    }
    let grants = s.grants_of(principal).await;
    assert_eq!(grants.len(), 4);
    let reasons: Vec<Option<String>> = grants.into_iter().map(|(_, reason)| reason).collect();
    assert_eq!(
        reasons,
        [
            Some("grant-limit".to_owned()),
            Some("grant-limit".to_owned()),
            None,
            None
        ]
    );
    assert_eq!(
        crate::audit::it::named(&s, "connected-app.grants-revoked").await.len(),
        1,
        "the first eviction of a window is written at once, the rest count in the window"
    );
}

/// C20, C21: the list pages and filters; a revoke ends one grant (`admin-revoke`), again is `204`;
/// a platform client's grant and an unknown one are `404`; a non-OIDC caller is refused.
#[sqlx::test(migrations = false)]
async fn grants_list_paging_filters_and_idempotent_revoke(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    for _ in 0..3 {
        assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    }
    let base = format!("/connected-app-grants?filter[connectedApp]={}", coa(app.app_id));
    let page = s.api_get(admin.user_id, &format!("{base}&page[size]=2")).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let doc = page.json();
    assert_eq!(doc["data"].as_array().unwrap().len(), 2);
    assert_eq!(doc["meta"]["page"]["size"], 2);
    let next = doc["links"]["next"].as_str().unwrap();
    assert!(next.contains("page%5Bafter%5D="), "{next}");
    assert!(doc["links"]["first"].as_str().unwrap().contains("page%5Bsize%5D=2"));
    // `links.next` carries the cursor; following it answers the rest, newest first, no overlap.
    let rest = s
        .api_get(admin.user_id, &next[next.find("/connected-app-grants").unwrap()..])
        .await;
    assert_eq!(rest.status, 200, "{}", rest.body);
    let rest = rest.json();
    assert_eq!(rest["data"].as_array().unwrap().len(), 1);
    assert!(rest["links"]["next"].is_null(), "the last page has no next");
    let created = |d: &Value| {
        d["attributes"]["createdAt"]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .unwrap()
    };
    let mut seen: Vec<&Value> = doc["data"].as_array().unwrap().iter().collect();
    seen.extend(rest["data"].as_array().unwrap());
    let ids: std::collections::HashSet<&str> = seen.iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 3, "every grant once");
    assert!(seen.windows(2).all(|w| created(w[0]) >= created(w[1])), "newest first");
    for bad in [
        "&page[number]=2",
        "&page[after]=not-a-cursor",
        "&page[size]=0",
        "&page[size]=101",
        "&sort=createdAt",
        "&filter[active]=maybe",
        "&filter[user]=x",
    ] {
        let refused = s.api_get(admin.user_id, &format!("{base}{bad}")).await;
        assert_eq!(refused.status, 400, "{bad}: {}", refused.body);
    }
    assert_eq!(s.api_get(admin.user_id, "/connected-app-grants").await.status, 400);

    let oldest = doc["data"][1]["id"].as_str().unwrap().to_owned();
    let revoked = s
        .api_delete(admin.user_id, &format!("/connected-app-grants/{oldest}"))
        .await;
    assert_eq!(revoked.status, 204, "{}", revoked.body);
    let again = s
        .api_delete(admin.user_id, &format!("/connected-app-grants/{oldest}"))
        .await;
    assert_eq!(again.status, 204, "{}", again.body);
    let shown = s
        .api_get(admin.user_id, &format!("/connected-app-grants/{oldest}"))
        .await;
    assert_eq!(shown.json()["data"]["attributes"]["revokeReason"], "admin-revoke");
    let active = s.api_get(admin.user_id, &format!("{base}&filter[active]=true")).await;
    assert_eq!(active.json()["data"].as_array().unwrap().len(), 2);
    assert!(!active.body.contains(&oldest));
    assert_eq!(
        crate::audit::it::named(&s, "connected-app.grant-revoked").await.len(),
        1
    );

    // A platform client's grant is no app's.
    let person = s.user("person@example.test").await;
    let seeded = s.seed_grant(&person, "kelta-platform", None).await;
    assert_eq!(
        s.api_get(admin.user_id, &format!("/connected-app-grants/{}", seeded.grant))
            .await
            .status,
        404
    );
    assert_eq!(
        s.api_delete(admin.user_id, &format!("/connected-app-grants/{}", seeded.grant))
            .await
            .status,
        404
    );
    assert_eq!(
        s.api_get(admin.user_id, &format!("/connected-app-grants/{}", Uuid::now_v7()))
            .await
            .status,
        404
    );

    // Session-only: a PAT caller is refused before anything is read.
    let path = format!("/{SLUG}/connected-app-grants/{oldest}");
    let pat = s.h.signer.for_request_with_pat(
        crate::AUDIENCE,
        s.tenant,
        admin.user_id,
        "DELETE",
        &path,
        (Timestamp::now().as_second() + 600, Uuid::now_v7()),
    );
    let url = format!("http://{}{path}", s.served.addr);
    let refused = s
        .http
        .delete(&url)
        .header("kn-assertion", pat)
        .header("accept", JSON_API)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status().as_u16(), 403);
}

/// C10: deactivating an app ends every grant of it (`client-inactive`); narrowing its scopes ends
/// the wider ones (`client-changed`); deleting it ends the rest (`client-deleted`) and its secrets.
#[sqlx::test(migrations = false)]
async fn reconcile_ends_what_the_app_no_longer_allows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let principal = app.principal_id.unwrap();
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);

    let mut inactive = app.clone();
    inactive.active = false;
    s.h.app(inactive).await;
    registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    assert_eq!(s.grants_of(principal).await[0].1.as_deref(), Some("client-inactive"));
    assert_eq!(
        crate::audit::it::named(&s, "connected-app.grants-revoked").await.len(),
        1
    );

    s.h.app(app.clone()).await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    let mut narrowed = app.clone();
    narrowed.scopes = vec!["openid".into()];
    s.h.app(narrowed).await;
    registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    let reasons: Vec<Option<String>> = s.grants_of(principal).await.into_iter().map(|(_, r)| r).collect();
    assert_eq!(
        reasons,
        [Some("client-inactive".to_owned()), Some("client-changed".to_owned())]
    );

    s.h.app(app.clone()).await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    s.h.core.remove_app(s.tenant, &app.client_id);
    s.h.reload_apps().await;
    registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    let reasons: Vec<Option<String>> = s.grants_of(principal).await.into_iter().map(|(_, r)| r).collect();
    assert_eq!(reasons.last().unwrap().as_deref(), Some("client-deleted"));
    let mut admin_db = s.tdb.admin().await;
    let secrets: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.connected_app_secret WHERE app_id = $1")
        .bind(app.app_id)
        .fetch_one(&mut admin_db)
        .await
        .unwrap();
    assert_eq!(secrets, 0, "a deleted app's secrets are deleted");
}

impl Stack {
    /// A migrated bcrypt secret of `app` in `slot`, as Phase 7's importer writes it.
    async fn bcrypt_secret(&self, app: &ConnectedApp, slot: i16, secret: &str) -> Uuid {
        let id = Uuid::now_v7();
        let hash = bcrypt::hash(secret, 4).unwrap();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO identity.connected_app_secret (id, tenant_id, app_id, client_id, slot, scheme, verifier, \
             updated_at) VALUES ($1, $2, $3, $4, $5, 'bcrypt', $6, now())",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(app.app_id)
        .bind(&app.client_id)
        .bind(slot)
        .bind(hash.as_bytes())
        .execute(&mut admin)
        .await
        .unwrap();
        id
    }

    async fn secret_state(&self, id: Uuid) -> (String, Option<i64>) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT scheme, (extract(epoch FROM last_used_at) * 1000000)::bigint \
             FROM identity.connected_app_secret WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }
}

/// C8, R13: a migrated bcrypt secret verifies on the hashing pool, and its first good check
/// replaces the verifier with the HMAC; a wrong secret leaves it bcrypt.
#[sqlx::test(migrations = false)]
async fn bcrypt_row_verifies_then_rehashes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let app = machine_app(&s, &client_id(0)).await;
    let id = s.bcrypt_secret(&app, 1, "a migrated secret").await;
    assert_eq!(s.machine_token(&app.client_id, "not it", None).await.status, 401);
    assert_eq!(s.secret_state(id).await.0, "bcrypt");
    assert_eq!(
        s.machine_token(&app.client_id, "a migrated secret", None).await.status,
        200
    );
    assert_eq!(s.secret_state(id).await.0, "hmac-sha256");
    assert_eq!(
        s.machine_token(&app.client_id, "a migrated secret", None).await.status,
        200,
        "the HMAC verifies it now"
    );
}

/// C23: a good check stamps `last_used_at` at most once an hour.
#[sqlx::test(migrations = false)]
async fn last_used_at_at_most_hourly(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (id, value) = s.secret_of(admin.user_id, app.app_id).await;
    let id = Uuid::parse_str(&id).unwrap();
    assert_eq!(s.secret_state(id).await.1, None);
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    let first = s.secret_state(id).await.1.unwrap();
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    assert_eq!(s.secret_state(id).await.1, Some(first), "not again within the hour");
    let mut db = s.tdb.admin().await;
    sqlx::query("UPDATE identity.connected_app_secret SET last_used_at = now() - interval '2 hours' WHERE id = $1")
        .bind(id)
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    assert!(s.secret_state(id).await.1.unwrap() > first - 3_600_000_000);
}

/// C6, R12, C20: another tenant reaches none of an app's secrets or grants.
#[sqlx::test(migrations = false)]
async fn other_tenant_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (secret, value) = s.secret_of(admin.user_id, app.app_id).await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    let mut db = s.tdb.admin().await;
    let grant: Uuid = sqlx::query_scalar("SELECT id FROM identity.grant WHERE client_id = $1")
        .bind(&app.client_id)
        .fetch_one(&mut db)
        .await
        .unwrap();
    // The same id, as another tenant's admin: their tenant knows no such app, secret or grant.
    let other = s.h.tenant("beta").await;
    let mut stranger = s.h.core.put_user(other, Uuid::now_v7(), "beta-admin@example.test");
    stranger.system_permissions = vec![crate::connected_apps::MANAGE.to_owned()];
    s.h.core.put_principal(stranger.clone());
    let call = |method: &'static str, path: String| {
        let assertion = s.h.assertion(other, Some(stranger.user_id), method, &path);
        let url = format!("http://{}{path}", s.served.addr);
        let request = s
            .http
            .request(method.parse().unwrap(), url)
            .header("kn-assertion", assertion)
            .header("accept", JSON_API);
        async move { request.send().await.unwrap().status().as_u16() }
    };
    for (method, path) in [
        ("GET", format!("/beta/connected-app-secrets/{secret}")),
        ("DELETE", format!("/beta/connected-app-secrets/{secret}")),
        (
            "GET",
            format!("/beta/connected-app-secrets?filter[connectedApp]={}", coa(app.app_id)),
        ),
        (
            "GET",
            format!("/beta/connected-app-grants?filter[connectedApp]={}", coa(app.app_id)),
        ),
        ("GET", format!("/beta/connected-app-grants/{grant}")),
        ("DELETE", format!("/beta/connected-app-grants/{grant}")),
    ] {
        assert_eq!(call(method, path.clone()).await, 404, "{method} {path}");
    }
    let refused = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(refused.status, 200, "the app still works in its own tenant");
}

/// C5: the `(tenant, client, slot)` unique key: a second secret in a taken slot is refused, so
/// two concurrent mints never hold three live secrets.
#[sqlx::test(migrations = false)]
async fn slot_unique(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::store::sql::apps::{self, NewSecret, SecretInsertError};
    let s = stack(pool, connect).await;
    let app = machine_app(&s, &client_id(0)).await;
    let verifier = kn_config::Secret::new([7u8; 32]);
    let secret = |slot: i16| NewSecret {
        id: Uuid::now_v7(),
        app_id: app.app_id,
        client_id: &app.client_id,
        slot,
        verifier: &verifier,
        hint: "abcd",
        created_by: Uuid::now_v7(),
        expires_at: Timestamp::now() + jiff::SignedDuration::from_hours(24),
    };
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    apps::insert_secret(&mut tx, &secret(1)).await.unwrap();
    apps::insert_secret(&mut tx, &secret(2)).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(matches!(
        apps::insert_secret(&mut tx, &secret(1)).await,
        Err(SecretInsertError::SlotTaken)
    ));
}

/// The routes' caller as a signed `Kn-Assertion` of `amr`, for `method` `path`.
fn call_as(s: &Stack, user: Uuid, amr: kn_service::assertion::Amr, method: &str, path: &str) -> String {
    s.h.signer
        .for_request_as(crate::AUDIENCE, s.tenant, user, amr, method, path)
}

/// C6: only a signed-in OIDC session mints a secret: a PAT, an app's user token and no caller
/// are refused, even for a caller who holds `MANAGE_CONNECTED_APPS`, and nothing is stored.
#[sqlx::test(migrations = false)]
async fn mint_needs_an_oidc_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    use kn_service::assertion::Amr;
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let path = format!("/{SLUG}/connected-app-secrets");
    let body = json!({"data": {"type": "connected-app-secrets",
        "relationships": {"connectedApp": {"data": {"type": "connected-apps", "id": coa(app.app_id)}}}}})
    .to_string();
    let post = |assertion: String| {
        let request = s
            .http
            .post(format!("http://{}{path}", s.served.addr))
            .header("kn-assertion", assertion)
            .header("accept", JSON_API)
            .header("content-type", JSON_API)
            .body(body.clone());
        async move { request.send().await.unwrap().status().as_u16() }
    };
    for amr in [Amr::Pat, Amr::App] {
        assert_eq!(
            post(call_as(&s, admin.user_id, amr, "POST", &path)).await,
            403,
            "{amr:?}"
        );
    }
    assert_eq!(post(s.h.assertion(s.tenant, None, "POST", &path)).await, 401);
    let mut db = s.tdb.admin().await;
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.connected_app_secret")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(stored, 0, "a refused mint stores nothing");
    assert_eq!(post(call_as(&s, admin.user_id, Amr::Oidc, "POST", &path)).await, 201);
}

/// C6: the secret reaches no tracing event or span: not at the mint, the list, the read, the
/// token endpoint (both client authentication methods) or a refusal.
#[sqlx::test(migrations = false)]
async fn secret_is_never_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    // As in `full_flow_and_no_secret_reaches_tracing`: a second dispatcher keeps every callsite
    // asking this thread's default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (id, value) = s.secret_of(admin.user_id, app.app_id).await;
    s.api_get(
        admin.user_id,
        &format!("/connected-app-secrets?filter[connectedApp]={}", coa(app.app_id)),
    )
    .await;
    s.api_get(admin.user_id, &format!("/connected-app-secrets/{id}")).await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    let form = form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "client_credentials")
        .append_pair("client_id", &app.client_id)
        .append_pair("client_secret", &value)
        .finish();
    let posted = s
        .send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &[],
            Some(("application/x-www-form-urlencoded", form)),
        )
        .await;
    assert_eq!(posted.status, 200, "{}", posted.body);
    let wrong = format!("{}x", &value[..value.len() - 1]);
    assert_eq!(s.machine_token(&app.client_id, &wrong, None).await.status, 401);

    let lines = captured.0.lock().unwrap().clone();
    assert!(!lines.is_empty(), "the subscriber saw the requests");
    let body = &value["kcs_".len()..];
    for line in &lines {
        assert!(!line.contains(body), "a secret reached tracing: {line}");
        assert!(
            !line.contains(&wrong["kcs_".len()..]),
            "a presented secret reached tracing: {line}"
        );
    }
}

/// C8: a bcrypt verification runs only for a bcrypt row: an HMAC-only app never touches bcrypt,
/// right secret or wrong; with a migrated row beside it, a wrong secret costs one bcrypt check.
#[sqlx::test(migrations = false)]
async fn bcrypt_only_for_bcrypt_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    let bcrypts = || s.h.state.hasher.counts().bcrypt();
    let before = bcrypts();
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    assert_eq!(s.machine_token(&app.client_id, "kcs_wrong", None).await.status, 401);
    assert_eq!(bcrypts(), before, "no bcrypt row, no bcrypt check");

    s.bcrypt_secret(&app, 2, "a migrated secret").await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    assert_eq!(bcrypts(), before, "the HMAC row matched first");
    assert_eq!(s.machine_token(&app.client_id, "kcs_wrong", None).await.status, 401);
    assert_eq!(bcrypts(), before + 1, "one bcrypt check for the one bcrypt row");
}

/// C8: the bcrypt check runs on the shared hashing pool and its bounded queue: with the queue
/// full the token endpoint answers `503` and nothing is spent; once it drains the secret works.
#[sqlx::test(migrations = false)]
async fn bcrypt_runs_on_the_hashing_pool_and_503s_when_full(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(crate::settings::HASH_QUEUE, json!(1))], false).await;
    let app = machine_app(&s, &client_id(0)).await;
    let id = s.bcrypt_secret(&app, 1, "a migrated secret").await;
    // One slow check holds the queue's one place.
    let slow = bcrypt::hash("busy", 12).unwrap();
    let hasher = s.h.state.hasher.clone();
    let busy = tokio::spawn(async move {
        hasher
            .bcrypt_check(
                kn_config::Secret::new("busy".to_owned()),
                kn_config::Secret::new(slow),
                1,
            )
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let full = s.machine_token(&app.client_id, "a migrated secret", None).await;
    assert_eq!(full.status, 503, "{}", full.body);
    assert!(full.body.contains("temporarily_unavailable"), "{}", full.body);
    assert_eq!(s.secret_state(id).await, ("bcrypt".to_owned(), None), "nothing spent");
    assert_eq!(busy.await.unwrap(), Ok(true));
    assert_eq!(
        s.machine_token(&app.client_id, "a migrated secret", None).await.status,
        200
    );
}

/// C10, C11 (4): a mint racing the app principal's suspension never outlives it: each mint
/// re-reads the principal under its lock, and the sweep revokes under the same lock, so once
/// both are done no grant of the principal is live, and the next request is refused.
#[sqlx::test(migrations = false)]
async fn a_mint_racing_a_suspend_never_outlives_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let principal = app.principal_id.unwrap();
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    let mints = futures::future::join_all((0..8).map(|_| s.machine_token(&app.client_id, &value, None)));
    let suspend = async {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        s.h.core
            .change_principal(s.tenant, principal, |p| p.status = "SUSPENDED".to_owned());
        let (subject, header, payload) = super::sweeps::principal_event(s.tenant, principal);
        crate::sweeps::on_principal_event(&s.h.state, &subject, Some(&header), None, &payload).await
    };
    let (answers, handled) = tokio::join!(mints, suspend);
    assert_eq!(handled, crate::sweeps::Handled::Done);
    assert!(answers.iter().all(|a| matches!(a.status, 200 | 401)), "200 or refused");
    assert_eq!(s.live_grants(principal).await, 0, "no mint outlives the suspension");
    let refused = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(refused.status, 401, "{}", refused.body);
    assert!(refused.body.contains("invalid_client"), "{}", refused.body);
}

/// C9, C10: a change made while kn-identity was down takes effect at start: the startup task
/// `connected apps` loads the apps and reconciles every tenant, so the grants of an app
/// deactivated meanwhile end (`client-inactive`) and its secret is refused.
#[sqlx::test(migrations = false)]
async fn startup_reconciles_a_change_made_while_down(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let principal = app.principal_id.unwrap();
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    // Core changes the app while kn-identity is down: no delivery, no reconcile. A fresh start
    // loads the apps as they are now; the harness's registry, loaded at its start, is brought to
    // that state without the handler's reconcile.
    let mut off = app.clone();
    off.active = false;
    s.h.core.put_app(off);
    s.h.reload_apps().await;
    assert_eq!(s.live_grants(principal).await, 1, "nothing ended yet");
    crate::wiring::load_and_reconcile_apps(&s.h.state).await.unwrap();
    assert_eq!(s.live_grants(principal).await, 0);
    assert_eq!(s.revoke_reasons(principal).await, ["client-inactive"]);
    assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 401);
}

/// C11 (1): an unknown `kca_` client, an inactive app, a public app and a wrong secret all answer
/// the same `401` `invalid_client` (body and `WWW-Authenticate`), and an unknown client's check
/// reads the rows and computes the HMAC and still never matches.
#[sqlx::test(migrations = false)]
async fn unknown_client_answers_like_a_wrong_secret(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    let inactive = machine_app(&s, &client_id(1)).await;
    let (_, inactive_value) = s.secret_of(admin.user_id, inactive.app_id).await;
    let mut off = inactive.clone();
    off.active = false;
    s.h.app(off).await;
    let mut public = app_row(s.tenant, &client_id(2));
    public.client_type = crate::clients::ClientType::Public;
    s.h.app(public.clone()).await;

    let answers = [
        s.machine_token(&client_id(3), &value, None).await,
        s.machine_token(&app.client_id, "kcs_wrong", None).await,
        s.machine_token(&inactive.client_id, &inactive_value, None).await,
        s.machine_token(&public.client_id, &value, None).await,
    ];
    let shape = |a: &Answer| (a.status, a.body.clone(), a.headers.get("www-authenticate").cloned());
    for (i, answer) in answers.iter().enumerate() {
        assert_eq!(answer.status, 401, "case {i}: {}", answer.body);
        assert_eq!(shape(answer), shape(&answers[0]), "case {i}");
    }

    // The unknown path does the known path's work and never matches, even with the right secret.
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let presented = kn_config::Secret::new(value.clone());
    let checked = crate::connected_apps::secret::check(&s.h.state, &mut tx, &app.client_id, &presented, false)
        .await
        .unwrap();
    assert_eq!(
        checked,
        crate::connected_apps::secret::Checked::Refused("unknown_client")
    );
}

/// C19: migration 0007's backfill names how each existing grant was issued: `kn-module-host`'s
/// are `jwt-bearer`, a grant with no code is `password` (a direct login), the rest came from a
/// code. Run on a grant table as 0006 left it.
#[sqlx::test(migrations = false)]
async fn migrate_grant_type_backfill(pool: PgPoolOptions, connect: PgConnectOptions) {
    const MIGRATION: &str = include_str!("../../migrations/0007_connected_apps.sql");
    let start = MIGRATION.find("-- C19:").unwrap();
    let end = MIGRATION.find("-- The grants list (C20)").unwrap();
    let backfill = &MIGRATION[start..end];

    let s = stack(pool, connect).await;
    let user = s.user("ada@example.test").await;
    let mut db = s.tdb.admin().await;
    sqlx::raw_sql(
        "ALTER TABLE identity.grant DROP CONSTRAINT grant_grant_type_check; \
         ALTER TABLE identity.grant DROP COLUMN grant_type;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let mut ids = Vec::new();
    for (client, code) in [
        ("kn-module-host", false),
        ("kelta-platform", false),
        ("kelta-platform", true),
    ] {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
             created_at, updated_at, code_hash, org_assignment_id, org_node_id) VALUES ($1, $2, $3, $4, \
             ARRAY['openid'], now(), now() + interval '1 day', now(), now(), \
             CASE WHEN $5 THEN decode(repeat('ab', 32), 'hex') END, gen_random_uuid(), $2)",
        )
        .bind(id)
        .bind(s.tenant)
        .bind(user.user_id)
        .bind(client)
        .bind(code)
        .execute(&mut db)
        .await
        .unwrap();
        ids.push(id);
    }
    sqlx::raw_sql(backfill).execute(&mut db).await.unwrap();
    let mut types = Vec::new();
    for id in &ids {
        let t: String = sqlx::query_scalar("SELECT grant_type FROM identity.grant WHERE id = $1")
            .bind(id)
            .fetch_one(&mut db)
            .await
            .unwrap();
        types.push(t);
    }
    assert_eq!(types, ["jwt-bearer", "password", "authorization_code"]);
    let refused = sqlx::query("UPDATE identity.grant SET grant_type = 'implicit' WHERE id = $1")
        .bind(ids[0])
        .execute(&mut db)
        .await;
    assert!(refused.is_err(), "the check constraint holds");
}

/// C20, C21: a grant of a platform client is no app grant: reading or revoking it
/// by id is `404` and leaves it live; a list for an id that is no app of the tenant is `404`.
#[sqlx::test(migrations = false)]
async fn non_app_grants_are_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let user = s.user("ada@example.test").await;
    let seeded = s.seed_grant(&user, "kelta-platform", None).await;
    for method in ["GET", "DELETE"] {
        let path = format!("/connected-app-grants/{}", seeded.grant);
        let answer = if method == "GET" {
            s.api_get(admin.user_id, &path).await
        } else {
            s.api_delete(admin.user_id, &path).await
        };
        assert_eq!(answer.status, 404, "{method}: {}", answer.body);
    }
    assert_eq!(s.live_grants(user.user_id).await, 1, "the platform grant stays live");
    let listed = s
        .api_get(
            admin.user_id,
            &format!("/connected-app-grants?filter[connectedApp]={}", coa(Uuid::now_v7())),
        )
        .await;
    assert_eq!(listed.status, 404, "{}", listed.body);
}

/// C22: token issues of one app coalesce per window: the first is written at once, the repeats
/// count in the window, and the closer writes one entry for them.
#[sqlx::test(migrations = false)]
async fn token_issues_coalesce_per_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    for _ in 0..3 {
        assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    }
    let issued = crate::connected_apps::audit::TOKEN_ISSUED;
    assert_eq!(crate::audit::it::named(&s, issued).await.len(), 1, "the first at once");
    let mut db = s.tdb.admin().await;
    sqlx::query("UPDATE identity.audit_window SET ends_at = now() - interval '1 second' WHERE event_type = $1")
        .bind(issued)
        .execute(&mut db)
        .await
        .unwrap();
    crate::audit::coalesce::close_due(&s.h.state).await;
    let entries = crate::audit::it::named(&s, issued).await;
    assert_eq!(entries.len(), 2, "one more for the window's repeats: {entries:?}");
    let windows: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.audit_window WHERE event_type = $1")
        .bind(issued)
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(windows, 0, "the closed window is gone");
}

/// C22, C12: grant-limit evictions coalesce: the first of a window is written at once and the
/// closer writes one `grants-revoked` with the rest; a window with no eviction after its first
/// writes nothing more.
#[sqlx::test(migrations = false)]
async fn grant_limit_evictions_coalesce(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![(crate::settings::APP_MAX_LIVE_MACHINE_GRANTS, json!(1))],
        false,
    )
    .await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let other = machine_app(&s, &client_id(1)).await;
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    let (_, other_value) = s.secret_of(admin.user_id, other.app_id).await;
    for _ in 0..4 {
        assert_eq!(s.machine_token(&app.client_id, &value, None).await.status, 200);
    }
    for _ in 0..2 {
        assert_eq!(s.machine_token(&other.client_id, &other_value, None).await.status, 200);
    }
    let revoked = crate::connected_apps::audit::GRANTS_REVOKED;
    assert_eq!(
        crate::audit::it::named(&s, revoked).await.len(),
        2,
        "one per app at once"
    );
    let mut db = s.tdb.admin().await;
    sqlx::query("UPDATE identity.audit_window SET ends_at = now() - interval '1 second' WHERE event_type = $1")
        .bind(revoked)
        .execute(&mut db)
        .await
        .unwrap();
    crate::audit::coalesce::close_due(&s.h.state).await;
    let entries = crate::audit::it::named(&s, revoked).await;
    assert_eq!(
        entries.len(),
        3,
        "the closer writes the first app's two later evictions, nothing for the other: {entries:?}"
    );
}

/// C10: a refresh of an app's user grant re-checks the app: a scope the app no longer allows
/// revokes the grant (`client-changed`) and answers `invalid_grant`; an app that is no longer
/// active is unknown at client authentication (`401` `invalid_client`).
#[sqlx::test(migrations = false)]
async fn refresh_rechecks_scope_and_app(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user("ada@example.test").await;
    let mut app = app_row(s.tenant, &client_id(0));
    app.client_type = crate::clients::ClientType::Public;
    app.grant_types = vec!["authorization_code".into(), "refresh_token".into()];
    app.redirect_uris = vec!["https://app.example.test/callback".into()];
    app.scopes = vec!["openid".into(), "profile".into(), "api".into()];
    app.principal_id = None;
    // The consent re-check is `it::consent::refresh_without_consent_revokes_consent_missing`.
    app.require_consent = false;
    s.h.app(app.clone()).await;

    let first = s.seed_grant(&user, &app.client_id, None).await;
    let token = first.refresh.clone().unwrap();
    let refreshed = s.refresh_body(&app.client_id, &token, None).await;
    assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    let next = refreshed.json()["refresh_token"].as_str().unwrap().to_owned();

    let mut narrowed = app.clone();
    narrowed.scopes = vec!["openid".into()];
    s.h.app(narrowed).await;
    let refused = s.refresh_body(&app.client_id, &next, None).await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert!(refused.body.contains("invalid_grant"), "{}", refused.body);
    assert_eq!(s.revoke_reasons(user.user_id).await, ["client-changed"]);

    s.h.app(app.clone()).await;
    let second = s.seed_grant(&user, &app.client_id, None).await;
    let mut off = app.clone();
    off.active = false;
    s.h.app(off).await;
    let refused = s.refresh_body(&app.client_id, &second.refresh.unwrap(), None).await;
    assert_eq!(refused.status, 401, "{}", refused.body);
    assert!(refused.body.contains("invalid_client"), "{}", refused.body);
}

/// Kn-dev spec p9/02 R18: a machine token is bound to the app principal's root assignment; with
/// it suspended no token is issued.
#[sqlx::test(migrations = false)]
async fn machine_token_carries_the_root_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let admin = apps_admin(&s).await;
    let app = machine_app(&s, &client_id(0)).await;
    let principal = app.principal_id.unwrap();
    let (_, value) = s.secret_of(admin.user_id, app.app_id).await;
    let issued = s.machine_token(&app.client_id, &value, None).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    let claims = claims_of(issued.json()["access_token"].as_str().unwrap());
    let root = crate::testing::root_assignment(s.tenant, principal);
    assert_eq!(claims["org_assignment"], json!(root));
    assert_eq!(claims["org_node"], json!(s.tenant));
    s.h.core.suspend_assignment(root, Timestamp::now());
    let refused = s.machine_token(&app.client_id, &value, None).await;
    assert_ne!(refused.status, 200, "{}", refused.body);
}
