//! Kn-dev spec p4/04 C22–C25: a module's credential types and the `modules.credential` read
//! capability (`POST /api/module-credential-reads`), on the parent's fixture. The module reads as
//! its install's service principal; the tenant's admin creates the credentials through the
//! generic record routes.

use super::super::apply_prereqs::SERVICE;
use super::super::vault::Lines;
use super::*;

const READS: &str = "module-credential-reads";
const CREDENTIALS: &str = "credentials";
const GITHUB_TOKEN: &str = "github-token";
const GITHUB: &str = "https://api.github.com";
const RATE: &str = "modules.credential-reads.max-per-minute";

/// A read's answer: its status, `Cache-Control`, `Retry-After`, `Location` and body.
struct Answered {
    status: StatusCode,
    cache: Option<String>,
    retry_after: Option<String>,
    location: Option<String>,
    body: Value,
}

impl Answered {
    fn code(&self) -> &str {
        code(&self.body)
    }

    fn refused(&self) -> (StatusCode, &str) {
        (self.status, self.code())
    }
}

fn plain<'a>(id: &'a str, version: &'a str) -> Version<'a> {
    Version {
        id,
        version,
        files: Vec::new(),
        permissions: json!({}),
    }
}

/// The manifest members of a version that reads `credentials` (`[key, type]`) and calls `hosts`.
fn reading(credentials: &[(&str, &str)], hosts: &[&str]) -> Value {
    let credentials: Vec<Value> = credentials
        .iter()
        .map(|(key, kind)| json!({"key": key, "type": kind}))
        .collect();
    json!({"credentials": credentials, "egress": {"hosts": hosts}})
}

fn github(base: &str) -> Value {
    json!({"apiBaseUrl": base, "repository": "acme/site"})
}

/// A module's own credential type: `baseUrl` binds the secret to a host.
fn api_key_type(key: &str, module: &str) -> Value {
    json!({
        "key": key, "displayName": "API key", "description": "A module's API key",
        "owner": format!("module:{module}"), "scopes": ["tenant"],
        "propertiesSchema": {"type": "object", "additionalProperties": false, "required": ["baseUrl"],
            "properties": {"baseUrl": {"type": "string", "format": "uri", "maxLength": 2000,
                "x-kn-secret-binding": true}}},
        "secretSchema": {"type": "object", "additionalProperties": false, "required": ["apiKey"],
            "properties": {"apiKey": {"type": "string", "minLength": 1, "maxLength": 255, "writeOnly": true}}},
        "testable": false
    })
}

/// A module's own credential type whose secret is bound to no host.
fn opaque_type(key: &str, module: &str) -> Value {
    json!({
        "key": key, "displayName": "Signing key", "description": "A module's signing key",
        "owner": format!("module:{module}"), "scopes": ["tenant"],
        "propertiesSchema": {"type": "object", "additionalProperties": false,
            "properties": {"label": {"type": "string", "maxLength": 100}}},
        "secretSchema": {"type": "object", "additionalProperties": false, "required": ["apiKey"],
            "properties": {"apiKey": {"type": "string", "minLength": 1, "maxLength": 255, "writeOnly": true}}},
        "testable": false
    })
}

impl Fixture {
    /// Creates the tenant credential `name` of `kind` as the tenant's admin; its id.
    async fn credential_made(&self, name: &str, kind: &str, properties: Value, secret: Option<Value>) -> String {
        let mut attributes = json!({"name": name, "credentialType": kind, "properties": properties});
        if let Some(secret) = secret {
            attributes["secret"] = secret;
        }
        let body = json!({"data": {"type": CREDENTIALS, "attributes": attributes}});
        let (status, body) = self
            .h
            .call(
                Method::POST,
                &api_path(&self.h.b, CREDENTIALS),
                &self.h.b,
                Some(self.h.b.admin),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn patch_credential(&self, id: &str, attributes: Value) {
        let path = format!("{}/{id}", api_path(&self.h.b, CREDENTIALS));
        let body = json!({"data": {"type": CREDENTIALS, "id": id, "attributes": attributes}});
        let (status, body) = self
            .h
            .call(Method::PATCH, &path, &self.h.b, Some(self.h.b.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// `POST /api/module-credential-reads` with `document` as `user`, on an assertion whose `amr`
    /// is `amr`.
    async fn read_document(&self, user: Uuid, amr: &str, document: &Value) -> Answered {
        let path = api_path(&self.h.b, READS);
        let now = jiff::Timestamp::now().as_second();
        let assertion = self.h.running.sign_bound(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": self.h.b.uuid(), "sub": user, "amr": amr, "htm": "POST", "htu": path,
        }));
        let response = self
            .h
            .http
            .post(self.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("content-type", "application/vnd.api+json")
            .body(document.to_string())
            .send()
            .await
            .unwrap();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let (cache, retry_after, location) = (header("cache-control"), header("retry-after"), header("location"));
        let (status, body) = read(response).await;
        Answered {
            status,
            cache,
            retry_after,
            location,
            body,
        }
    }

    /// The install's principal reads `key`.
    async fn read_key(&self, principal: Uuid, key: &str) -> Answered {
        let document = json!({"data": {"type": READS, "attributes": {"key": key}}});
        self.read_document(principal, SERVICE, &document).await
    }

    /// Installs `version` and waits until it is `active`; the install and its principal.
    async fn reader_of(&self, version: &str) -> (Uuid, Uuid) {
        let (install, _) = self.install(version).await;
        let row = self.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        (install, row.principal)
    }

    async fn install_sql(&self, sql: &'static str, id: Uuid) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(sql).bind(id).execute(&mut admin).await.unwrap();
    }

    /// The credentials of tenant `b` whose `lastUsedAt` is set.
    async fn credentials_used(&self) -> i64 {
        self.h
            .count(
                "SELECT count(*) FROM credential_state WHERE tenant_id = $1 AND last_used_at IS NOT NULL",
                &self.h.b,
            )
            .await
    }
}

fn secret_of(answer: &Answered) -> &Value {
    &answer.body["data"]["attributes"]["secret"]
}

/// C24: the six checks, in order, each before anything is opened; a refusal carries no secret,
/// and a read sets `lastUsedAt` and is audited with the principal as the actor.
#[sqlx::test(migrations = false)]
async fn module_credential_checks_run_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let canary = "ghp_orderCanary7Qm";
    let f = Fixture::new(pool, connect, &[(RATE, "1")]).await;
    let version = f
        .stored_with(
            &plain("acc-order", "1.0.0"),
            &reading(
                &[("stripe", GITHUB_TOKEN), ("hook", "webhook-secret")],
                &["api.github.com:443"],
            ),
        )
        .await;
    let (install, principal) = f.reader_of(&version).await;
    // A credential the consent does not list, complete and bound to a consented host.
    f.credential_made(
        "undeclared",
        GITHUB_TOKEN,
        github(GITHUB),
        Some(json!({"token": canary})),
    )
    .await;

    // (1) Only an install's service principal reads: not the tenant's admin, whatever it names.
    let document = json!({"data": {"type": READS, "attributes": {"key": "stripe"}}});
    let answer = f.read_document(f.h.b.admin, "oidc", &document).await;
    assert_eq!(
        answer.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        answer.body
    );
    assert_eq!(answer.cache.as_deref(), Some("no-store"));
    // The body is closed: another member is refused at its pointer.
    let open = json!({"data": {"type": READS, "attributes": {"key": "stripe", "scope": "platform"}}});
    let answer = f.read_document(principal, SERVICE, &open).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    assert_eq!(
        answer.body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/scope")
    );

    // (2) before (3): an install that is not active is refused whatever it names.
    f.install_sql(
        "UPDATE tenant_module SET last_error = '{\"code\": \"X\", \"detail\": \"x\"}'::jsonb WHERE id = $1",
        install,
    )
    .await;
    for key in ["undeclared", "stripe"] {
        let answer = f.read_key(principal, key).await;
        assert_eq!(
            answer.refused(),
            (StatusCode::CONFLICT, "MODULE_NOT_ACTIVE"),
            "{}",
            answer.body
        );
    }
    f.install_sql("UPDATE tenant_module SET last_error = NULL WHERE id = $1", install)
        .await;

    // (3) before (4): a key the consent does not list, though the tenant holds that credential.
    let answer = f.read_key(principal, "undeclared").await;
    assert_eq!(
        answer.refused(),
        (StatusCode::FORBIDDEN, "CREDENTIAL_NOT_DECLARED"),
        "{}",
        answer.body
    );
    let answer = f.read_key(principal, "nowhere").await;
    assert_eq!(answer.code(), "CREDENTIAL_NOT_DECLARED", "{}", answer.body);

    // (4): no credential of that name; then one with no secret; inactive; of another type. Each is
    // bound to a host the consent does not list, so (4) is seen before (5).
    let unavailable = (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE");
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.refused(), unavailable, "{}", answer.body);
    let elsewhere = "https://api.example.com";
    let stripe = f.credential_made("stripe", GITHUB_TOKEN, github(elsewhere), None).await;
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.refused(), unavailable, "{}", answer.body);
    f.patch_credential(&stripe, json!({"secret": {"token": canary}, "active": false}))
        .await;
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.refused(), unavailable, "{}", answer.body);
    f.credential_made("hook", GITHUB_TOKEN, github(elsewhere), Some(json!({"token": canary})))
        .await;
    let answer = f.read_key(principal, "hook").await;
    assert_eq!(answer.refused(), unavailable, "{}", answer.body);

    // (5) before (6): the binding names a host outside the consent, and no read spends the rate
    // (one a minute here).
    f.patch_credential(&stripe, json!({"active": true})).await;
    for _ in 0..3 {
        let answer = f.read_key(principal, "stripe").await;
        assert_eq!(
            answer.refused(),
            (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_BINDING_MISMATCH"),
            "{}",
            answer.body
        );
        assert!(!answer.body.to_string().contains(canary), "{}", answer.body);
    }
    assert_eq!(f.credentials_used().await, 0);

    // Every check passes: the answer, `lastUsedAt` and the audit event.
    f.patch_credential(
        &stripe,
        json!({"properties": github(GITHUB), "secret": {"token": canary}}),
    )
    .await;
    let document = json!({"data": {"type": READS, "attributes": {"key": "stripe", "purpose": "checkout"}}});
    let answer = f.read_document(principal, SERVICE, &document).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let data = &answer.body["data"];
    assert_eq!(data["type"], json!(READS));
    assert!(
        data["id"]
            .as_str()
            .is_some_and(|id| crate::testing::parse_any(id).is_ok())
    );
    assert_eq!(
        data["attributes"],
        json!({"key": "stripe", "credentialType": GITHUB_TOKEN, "properties": github(GITHUB),
            "secret": {"token": canary}})
    );
    assert_eq!(f.credentials_used().await, 1);

    // (6): the install's rate is spent; the refusal has `Retry-After` and no secret.
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(
        answer.refused(),
        (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMIT_EXCEEDED"),
        "{}",
        answer.body
    );
    let seconds: u32 = answer.retry_after.as_deref().unwrap().parse().unwrap();
    assert!((1..=60).contains(&seconds), "{seconds}");
    assert!(!answer.body.to_string().contains(canary), "{}", answer.body);

    // One read was admitted: one audit event, the principal its actor.
    let events = audited(&f.h, &f.h.b, "vault-credential.read", 1).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let details = &events[0];
    assert_eq!(details["capability"], json!("modules.credential"));
    assert_eq!(details["consumer"], json!("module:acc-order"));
    assert_eq!(details["tenantModule"], json!(install));
    assert_eq!(details["moduleId"], json!("acc-order"));
    assert_eq!(details["purpose"], json!("checkout"));
    assert_eq!(details["coalescing"]["phase"], json!("first"));
    let mut admin = f.h.tdb.admin().await;
    let (actor_type, actor, target): (String, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT actor_type, actor_id, target_id FROM audit_event WHERE tenant_id = $1 AND event_type = $2",
    )
    .bind(f.h.b.uuid())
    .bind("vault-credential.read")
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((actor_type.as_str(), actor), ("user", Some(principal)));
    assert_eq!(target.as_deref(), Some(stripe.as_str()));
}

/// C24 (3): the read follows the consent record of the last apply. A newer stored version whose
/// manifest declares another credential changes nothing until an admin applies it, and a
/// credential an applied upgrade no longer declares is refused again.
#[sqlx::test(migrations = false)]
async fn reads_the_consent_not_the_manifest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let hosts = ["api.github.com:443"];
    let v1 = f
        .stored_with(
            &plain("acc-consent", "1.0.0"),
            &reading(&[("stripe", GITHUB_TOKEN)], &hosts),
        )
        .await;
    let (install, principal) = f.reader_of(&v1).await;
    for name in ["stripe", "extra"] {
        f.credential_made(
            name,
            GITHUB_TOKEN,
            github(GITHUB),
            Some(json!({"token": format!("ghp_{name}")})),
        )
        .await;
    }

    // The next version declares `extra` too: stored, not applied.
    let v2 = f
        .stored_with(
            &plain("acc-consent", "1.1.0"),
            &reading(&[("stripe", GITHUB_TOKEN), ("extra", GITHUB_TOKEN)], &hosts),
        )
        .await;
    let answer = f.read_key(principal, "extra").await;
    assert_eq!(
        answer.refused(),
        (StatusCode::FORBIDDEN, "CREDENTIAL_NOT_DECLARED"),
        "{}",
        answer.body
    );
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(secret_of(&answer), &json!({"token": "ghp_stripe"}));

    // The admin applies the upgrade: its consent lists `extra`.
    f.applied(&upgrade_of(install, &v2), false).await;
    assert_eq!(f.settled(install).await.status, "active");
    let answer = f.read_key(principal, "extra").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(secret_of(&answer), &json!({"token": "ghp_extra"}));

    // A later version drops `stripe`: once applied, it is no longer the module's.
    let v3 = f
        .stored_with(
            &plain("acc-consent", "1.2.0"),
            &reading(&[("extra", GITHUB_TOKEN)], &hosts),
        )
        .await;
    f.applied(&upgrade_of(install, &v3), false).await;
    assert_eq!(f.settled(install).await.status, "active");
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.code(), "CREDENTIAL_NOT_DECLARED", "{}", answer.body);
    assert!(secret_of(&answer).is_null());

    // The installed version's stored manifest is changed outside an apply: still the consent.
    let mut admin = f.h.tdb.admin().await;
    let changed = sqlx::query(
        "UPDATE tenant_module_version SET manifest = jsonb_set(manifest, '{credentials}', \
         '[{\"key\": \"stripe\", \"type\": \"github-token\"}, {\"key\": \"extra\", \"type\": \"github-token\"}]') \
         WHERE id = $1",
    )
    .bind(crate::testing::parse_any(&v3).unwrap())
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    drop(admin);
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.code(), "CREDENTIAL_NOT_DECLARED", "{}", answer.body);
    let answer = f.read_key(principal, "extra").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
}

/// C25: a secret bound to a host opens only when the consent's egress lists that host; a URL
/// that names a port needs that exact `host:port`. The base URL's host is a consented one.
#[sqlx::test(migrations = false)]
async fn binding_host_must_be_consented(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let kind = "acc-bind-api-key";
    let module_port = f.module.port;
    let own = format!("https://localhost:{module_port}/v1");
    let other_port = format!("https://localhost:{}", if module_port == 9443 { 9444 } else { 9443 });
    let cases: Vec<(&str, String, bool)> = vec![
        ("host", "https://api.example.com/v1".to_owned(), true),
        ("spelled", "https://API.example.com./".to_owned(), true),
        ("port", "https://api.example.com:8443".to_owned(), true),
        ("other-port", "https://api.example.com:9443".to_owned(), false),
        ("other-host", "https://smtp.example.com".to_owned(), false),
        ("suffix", "https://api.example.com.example.net".to_owned(), false),
        ("userinfo", "https://api.example.com@example.net/".to_owned(), false),
        ("base", own, true),
        ("base-other-port", other_port, false),
    ];
    let declared: Vec<(&str, &str)> = cases.iter().map(|(key, _, _)| (*key, kind)).collect();
    let version = Version {
        id: "acc-bind",
        version: "1.0.0",
        files: vec![records("credential-types", json!([api_key_type(kind, "acc-bind")]))],
        permissions: json!({}),
    };
    let stored = f
        .stored_with(&version, &reading(&declared, &["api.example.com:8443"]))
        .await;
    let (_, principal) = f.reader_of(&stored).await;
    for (key, url, _) in &cases {
        f.credential_made(
            key,
            kind,
            json!({"baseUrl": url}),
            Some(json!({"apiKey": format!("key-{key}")})),
        )
        .await;
    }
    for (key, url, opens) in &cases {
        let answer = f.read_key(principal, key).await;
        if *opens {
            assert_eq!(answer.status, StatusCode::CREATED, "{key} {url}: {}", answer.body);
            assert_eq!(secret_of(&answer), &json!({"apiKey": format!("key-{key}")}));
        } else {
            assert_eq!(
                answer.refused(),
                (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_BINDING_MISMATCH"),
                "{key} {url}: {}",
                answer.body
            );
            assert!(secret_of(&answer).is_null());
            assert!(!answer.body.to_string().contains("key-"), "{}", answer.body);
        }
    }
    // Only the opened ones were used.
    let opened = i64::try_from(cases.iter().filter(|(_, _, opens)| *opens).count()).unwrap();
    assert_eq!(f.credentials_used().await, opened);
}

/// C24: only a tenant credential is readable. A platform credential of the consented name is
/// never the module's: without a tenant credential of that name the read is refused, and with
/// one it answers the tenant's secret.
#[sqlx::test(migrations = false)]
async fn a_platform_credential_is_never_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let canary = "platformRelayCanary4Zx";
    let f = Fixture::new(pool, connect, &[]).await;
    let body = json!({"data": {"type": "platform-credentials", "attributes": {
        "name": "relay", "credentialType": "smtp-login",
        "properties": {"host": "api.github.com", "username": "relay-user"},
        "secret": {"password": canary}}}});
    let path = format!("/{}/api/admin/platform-credentials", f.h.a.slug);
    let (status, body) =
        f.h.call(Method::POST, &path, &f.h.a, Some(f.h.a.admin), Some(body))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let version = f
        .stored_with(
            &plain("acc-platform", "1.0.0"),
            &reading(&[("relay", GITHUB_TOKEN)], &["api.github.com:443"]),
        )
        .await;
    let (_, principal) = f.reader_of(&version).await;
    let answer = f.read_key(principal, "relay").await;
    assert_eq!(
        answer.refused(),
        (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE"),
        "{}",
        answer.body
    );
    assert!(!answer.body.to_string().contains(canary), "{}", answer.body);

    // The tenant's own credential of that name is the one a read answers.
    f.credential_made(
        "relay",
        GITHUB_TOKEN,
        github(GITHUB),
        Some(json!({"token": "ghp_tenantRelay"})),
    )
    .await;
    let answer = f.read_key(principal, "relay").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(secret_of(&answer), &json!({"token": "ghp_tenantRelay"}));
    assert_eq!(answer.body["data"]["attributes"]["credentialType"], json!(GITHUB_TOKEN));
    assert!(!answer.body.to_string().contains(canary), "{}", answer.body);

    // The platform credential was never used, and no platform window or audit entry was opened.
    let mut admin = f.h.tdb.admin().await;
    for sql in [
        "SELECT count(*) FROM platform_credential_state WHERE last_used_at IS NOT NULL",
        "SELECT count(*) FROM platform_credential_read_window",
        "SELECT count(*) FROM platform_audit_event WHERE event_type = 'platform-credential.read'",
    ] {
        let found: i64 = sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap();
        assert_eq!(found, 0, "{sql}");
    }
}

/// C24: the answer is `201`, `Cache-Control: no-store`, without a `Location`, and its secret
/// reaches no log line, span or audit event.
#[sqlx::test(migrations = false)]
async fn answer_is_no_store_and_unlogged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let canary = "ghp_unloggedCanary9Vb";
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored_with(
            &plain("acc-unlogged", "1.0.0"),
            &reading(
                &[("stripe", GITHUB_TOKEN), ("absent", GITHUB_TOKEN)],
                &["api.github.com:443"],
            ),
        )
        .await;
    let (_, principal) = f.reader_of(&version).await;
    f.credential_made("stripe", GITHUB_TOKEN, github(GITHUB), Some(json!({"token": canary})))
        .await;

    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(answer.cache.as_deref(), Some("no-store"));
    assert_eq!(answer.location, None);
    assert_eq!(secret_of(&answer), &json!({"token": canary}));
    // A second read is a repeat of the window, and a refusal is logged with its reason.
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let refused = f.read_key(principal, "absent").await;
    assert_eq!(refused.code(), "CREDENTIAL_UNAVAILABLE", "{}", refused.body);
    assert_eq!(refused.cache.as_deref(), Some("no-store"));

    let events = audited(&f.h, &f.h.b, "vault-credential.read", 1).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let mut admin = f.h.tdb.admin().await;
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND position($2 in details::text) > 0",
    )
    .bind(f.h.b.uuid())
    .bind(canary)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(leaked, 0);

    let lines = lines.0.lock().unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().all(|line| !line.contains(canary)));
    assert!(
        lines
            .iter()
            .any(|line| line.contains("modules.credential") && line.contains("the credential does not exist")),
        "the refusal's reason is logged"
    );
}

/// C22, C23, C25: a package ships its own credential type; the plan refuses a type that breaks
/// the rules and an unknown type, and warns for a type bound to no host; once installed, the
/// admin creates a credential of the module's type and the module reads it.
#[sqlx::test(migrations = false)]
async fn a_packaged_credential_type_is_installed_and_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let hosts = ["api.example.com:443"];

    // A type that is not the module's own, and a credential of a type nobody holds.
    let mut foreign = api_key_type("other-api-key", "acc-types");
    foreign["testable"] = json!(true);
    let bad = Version {
        id: "acc-types",
        version: "0.9.0",
        files: vec![records("credential-types", json!([foreign]))],
        permissions: json!({}),
    };
    let stored = f
        .stored_with(&bad, &reading(&[("ghost", "acc-types-nowhere")], &hosts))
        .await;
    let (status, body) = f.plan(&install_of(&stored)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let blockers = body["data"]["attributes"]["blockers"].as_array().unwrap();
    let found = |code: &str| blockers.iter().filter(|b| b["code"] == json!(code)).collect::<Vec<_>>();
    let invalid = found("MODULE_CREDENTIAL_TYPE_INVALID");
    let members: Vec<&str> = invalid.iter().filter_map(|b| b["meta"]["member"].as_str()).collect();
    assert_eq!(members, ["key", "testable"], "{body}");
    assert_eq!(invalid[0]["meta"]["key"], json!("other-api-key"), "{body}");
    assert_eq!(
        invalid[0]["meta"]["file"],
        json!("records/credential-types.json"),
        "{body}"
    );
    let unknown = found("CREDENTIAL_TYPE_UNKNOWN");
    assert_eq!(unknown.len(), 1, "{body}");
    assert_eq!(unknown[0]["pointer"], json!("/credentials/0/type"), "{body}");

    // The module's own types: one bound to a host, one bound to nothing.
    let good = Version {
        id: "acc-types",
        version: "1.0.0",
        files: vec![records(
            "credential-types",
            json!([
                api_key_type("acc-types-api-key", "acc-types"),
                opaque_type("acc-types-signing-key", "acc-types"),
            ]),
        )],
        permissions: json!({}),
    };
    let stored = f
        .stored_with(
            &good,
            &reading(
                &[("stripe", "acc-types-api-key"), ("signing", "acc-types-signing-key")],
                &hosts,
            ),
        )
        .await;
    let (status, body) = f.plan(&install_of(&stored)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["blockers"], json!([]), "{body}");
    let unbound: Vec<&Value> = attributes["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == json!("CREDENTIAL_UNBOUND"))
        .collect();
    assert_eq!(unbound.len(), 1, "{body}");
    assert_eq!(unbound[0]["pointer"], json!("/credentials/1"), "{body}");

    let (_, principal) = f.reader_of(&stored).await;
    // The catalog holds the module's types, and the API still cannot write the catalog.
    let types =
        f.h.count(
            "SELECT count(*) FROM credential_type WHERE tenant_id = $1 AND key LIKE 'acc-types-%'",
            &f.h.b,
        )
        .await;
    assert_eq!(types, 2);
    let row = json!({"data": {"type": "credential-types", "attributes": api_key_type("handmade", "acc-types")}});
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, "credential-types"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(row),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    f.credential_made(
        "stripe",
        "acc-types-api-key",
        json!({"baseUrl": "https://api.example.com/v2"}),
        Some(json!({"apiKey": "sk_module_key"})),
    )
    .await;
    f.credential_made(
        "signing",
        "acc-types-signing-key",
        json!({"label": "primary"}),
        Some(json!({"apiKey": "sk_signing_key"})),
    )
    .await;
    let answer = f.read_key(principal, "stripe").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(
        answer.body["data"]["attributes"],
        json!({"key": "stripe", "credentialType": "acc-types-api-key",
            "properties": {"baseUrl": "https://api.example.com/v2"}, "secret": {"apiKey": "sk_module_key"}})
    );
    // A type bound to no host has no destination check.
    let answer = f.read_key(principal, "signing").await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(secret_of(&answer), &json!({"apiKey": "sk_signing_key"}));
}

/// C22 (spec p3/05 C1): a packaged credential type whose `propertiesSchema` uses a `format` the
/// vault does not support (`date-time`) is refused by the plan and the apply at the member's
/// pointer, naming the format, and nothing is stored. A type stored before that check (written
/// here by hand) makes a credential create answer `400 credentialTypeInvalid`, never a `500`.
#[sqlx::test(migrations = false)]
async fn a_packaged_type_with_an_unsupported_format_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let kind = "acc-fmt-signing-key";
    let mut dated = opaque_type(kind, "acc-fmt");
    dated["propertiesSchema"]["properties"]["previousUntil"] = json!({"type": "string", "format": "date-time"});
    let version = Version {
        id: "acc-fmt",
        version: "1.0.0",
        files: vec![records("credential-types", json!([dated]))],
        permissions: json!({}),
    };
    let stored = f.stored_with(&version, &reading(&[("signing", kind)], &[])).await;
    let planned = install_of(&stored);
    let (status, body) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let blockers = body["data"]["attributes"]["blockers"].as_array().unwrap();
    assert_eq!(blockers.len(), 1, "{body}");
    assert_eq!(blockers[0]["code"], json!("MODULE_CREDENTIAL_TYPE_INVALID"), "{body}");
    assert_eq!(
        blockers[0]["meta"]["pointer"],
        json!("/propertiesSchema/properties/previousUntil/format"),
        "{body}"
    );
    assert_eq!(blockers[0]["meta"]["key"], json!(kind), "{body}");
    assert!(
        blockers[0]["detail"]
            .as_str()
            .unwrap()
            .contains("\"date-time\" is not supported"),
        "{body}"
    );
    let digest = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = f.apply(&planned, &digest, false).await;
    assert!(status.is_client_error(), "{status} {body}");
    let types =
        f.h.count(
            "SELECT count(*) FROM credential_type WHERE tenant_id = $1 AND key LIKE 'acc-fmt-%'",
            &f.h.b,
        )
        .await;
    assert_eq!(types, 0, "nothing is stored");

    // A type the catalog cannot read, stored before the check: the create is the type's 400.
    let good = Version {
        id: "acc-fmt",
        version: "1.1.0",
        files: vec![records("credential-types", json!([opaque_type(kind, "acc-fmt")]))],
        permissions: json!({}),
    };
    let stored = f.stored_with(&good, &reading(&[("signing", kind)], &[])).await;
    f.install(&stored).await;
    let mut admin = f.h.tdb.admin().await;
    sqlx::query(
        "UPDATE credential_type SET properties_schema = jsonb_set(properties_schema, \
         '{properties,previousUntil}', '{\"type\": \"string\", \"format\": \"date-time\"}') \
         WHERE tenant_id = $1 AND key = $2",
    )
    .bind(f.h.b.uuid())
    .bind(kind)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let body = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": "signing", "credentialType": kind, "properties": {"label": "primary"},
        "secret": {"apiKey": "sk_signing_key"}}}});
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, CREDENTIALS),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "credentialTypeInvalid", "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/credentialType"),
        "{body}"
    );
}
