//! Kn-dev spec p4/07 C6–C13 on the core process as `serve` wires it: a module calls another
//! module's port through core's broker (`POST /api/port-calls`) as its install's principal.

use super::super::apply_prereqs::SERVICE;
use super::super::module_calls::Seen;
use super::super::vault::Lines;
use super::publish::Answered;
use super::*;

const PROVIDER: &str = "acc-crm";
const PORT: &str = "acc-crm.contacts";
const CALLER: &str = "acc-app";
const OTHER_CALLER: &str = "acc-desk";
const PORT_CALLS: &str = "port-calls";
const RATE: &str = "modules.ports.max-calls-per-minute";
const PAYLOAD: &str = "modules.ports.max-payload-bytes";
/// No breaker opens during a test that maps failures.
const BREAKER: (&str, &str) = ("modules.breaker.failure-threshold", "100");

fn bare(id: &'static str) -> Version<'static> {
    Version {
        id,
        version: "1.0.0",
        files: vec![],
        permissions: json!({}),
    }
}

/// The provider's manifest members: `find` (3 s) and `slow` (300 ms) of the port at version 2.
fn provides() -> Value {
    json!({"provides": [{
        "port": PORT, "version": 2, "description": "Finds a contact.",
        "operations": [{"op": "find", "timeoutMs": 3000}, {"op": "slow", "timeoutMs": 300}]
    }]})
}

fn requires() -> Value {
    json!({"requires": [{"port": PORT, "version": 1}]})
}

fn port_call(port: &str, op: &str, input: Value) -> Value {
    json!({"data": {"type": PORT_CALLS, "attributes": {"port": port, "op": op, "input": input}}})
}

fn with(mut document: Value, member: &str, value: Value) -> Value {
    document["data"]["attributes"][member] = value;
    document
}

/// An install: its id and its principal.
#[derive(Clone, Copy)]
struct Installed {
    id: Uuid,
    principal: Uuid,
}

impl Fixture {
    /// Stores and installs `version` with the manifest members `extra`, until it is `active`.
    async fn active(&self, version: &Version<'_>, extra: &Value) -> Installed {
        let stored = self.stored_with(version, extra).await;
        let (id, _) = self.install(&stored).await;
        let row = self.settled(id).await;
        assert_eq!(row.status, "active", "{row:?}");
        Installed {
            id,
            principal: row.principal,
        }
    }

    /// The provider, then a caller that requires its port.
    async fn ports(&self) -> (Installed, Installed) {
        let provider = self.active(&bare(PROVIDER), &provides()).await;
        let caller = self.active(&bare(CALLER), &requires()).await;
        (provider, caller)
    }

    async fn call_port(&self, caller: Installed, document: &Value) -> Answered {
        self.call_port_as(caller.principal, SERVICE, document).await
    }

    async fn call_port_as(&self, user: Uuid, amr: &str, document: &Value) -> Answered {
        let path = api_path(&self.h.b, PORT_CALLS);
        self.as_user(user, amr, Method::POST, &path, Some(document)).await
    }

    /// The port calls the module stand-in received, oldest first.
    fn port_requests(&self) -> Vec<Seen> {
        self.module
            .requests()
            .into_iter()
            .filter(|seen| seen.target().starts_with("/ports/"))
            .collect()
    }
}

/// The JWT's claims, unverified (the stand-in's view of what it was sent).
fn claims_of(jwt: &str) -> Value {
    let payload = jwt.trim_start_matches("Bearer ").split('.').nth(1).unwrap().to_owned();
    serde_json::from_slice(&base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, payload).unwrap())
        .unwrap()
}

fn meta(answer: &Answered) -> &Value {
    &answer.body["errors"][0]["meta"]
}

/// C8: the checks run in order and a refusal calls nothing: a user is `403 FORBIDDEN` even with
/// a bad body; a disabled caller is `409 MODULE_NOT_ACTIVE` even with a bad body; a bad body is
/// `400` at its pointer even for a port not required; an `input` over the cap is `400 maxBytes`;
/// a port not required is `403 PORT_NOT_DECLARED` with `meta.port`; an operation the provider
/// does not offer is `422 PORT_OPERATION_UNKNOWN`.
#[sqlx::test(migrations = false)]
async fn checks_run_in_order_and_call_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[(PAYLOAD, "1024")]).await;
    let (_, caller) = f.ports().await;
    let bad = json!({"data": {"type": PORT_CALLS, "attributes": {"port": "acc-other.thing", "op": "find"}}});

    let user = f.call_port_as(f.h.b.admin, "oidc", &bad).await;
    assert_eq!(user.refused(), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{}", user.body);

    // A disable through the API suspends the principal (spec p4/02 C17), so the edge's caller
    // is refused before the route; an install that is not `active` while its principal still is
    // (another replica's write, seen here first) is the route's own check.
    let set_enabled = |enabled: bool| {
        format!(
            "UPDATE tenant_module SET enabled = {enabled} WHERE id = '{}'",
            caller.id
        )
    };
    f.h.tdb.run_as_platform(&set_enabled(false)).await;
    let disabled = f.call_port(caller, &bad).await;
    assert_eq!(
        disabled.refused(),
        (StatusCode::CONFLICT, "MODULE_NOT_ACTIVE"),
        "{}",
        disabled.body
    );
    f.h.tdb.run_as_platform(&set_enabled(true)).await;
    let (status, body) = f.patch_enabled(caller.id, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let suspended = f.call_port(caller, &bad).await;
    assert_eq!(suspended.status, StatusCode::UNAUTHORIZED, "{}", suspended.body);
    let (status, body) = f.patch_enabled(caller.id, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.settled(caller.id).await.status, "active");

    let missing = f.call_port(caller, &bad).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{}", missing.body);
    assert_eq!(missing.body["errors"][0]["source"]["pointer"], "/data/attributes/input");
    let ill_typed = f.call_port(caller, &port_call(PORT, "find", json!([1]))).await;
    assert_eq!(ill_typed.status, StatusCode::BAD_REQUEST, "{}", ill_typed.body);
    let foreign = f
        .call_port(
            caller,
            &with(port_call(PORT, "find", json!({})), "tenantId", json!(f.h.b.uuid())),
        )
        .await;
    assert_eq!(foreign.status, StatusCode::BAD_REQUEST, "{}", foreign.body);
    let large = f
        .call_port(
            caller,
            &port_call("acc-other.thing", "find", json!({"x": "y".repeat(2000)})),
        )
        .await;
    assert_eq!(large.refused(), (StatusCode::BAD_REQUEST, "maxBytes"), "{}", large.body);

    let undeclared = f
        .call_port(caller, &port_call("acc-other.thing", "find", json!({})))
        .await;
    assert_eq!(
        undeclared.refused(),
        (StatusCode::FORBIDDEN, "PORT_NOT_DECLARED"),
        "{}",
        undeclared.body
    );
    assert_eq!(meta(&undeclared)["port"], "acc-other.thing");

    let unknown = f.call_port(caller, &port_call(PORT, "delete", json!({}))).await;
    assert_eq!(
        unknown.refused(),
        (StatusCode::UNPROCESSABLE_ENTITY, "PORT_OPERATION_UNKNOWN"),
        "{}",
        unknown.body
    );
    assert_eq!(meta(&unknown)["op"], "delete");
    assert!(f.port_requests().is_empty(), "a refusal calls nothing");
}

/// C8: the port must be in the `requires` of the caller's last apply, not only in its manifest:
/// a caller whose consent lists no port is refused although its manifest requires it.
#[sqlx::test(migrations = false)]
async fn the_consent_not_the_manifest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, caller) = f.ports().await;
    f.module.answer(Answer::ok(r#"{"output": {}}"#));
    let call = port_call(PORT, "find", json!({}));
    let ok = f.call_port(caller, &call).await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);

    let mut admin = f.h.tdb.admin().await;
    let consented: Value = sqlx::query_scalar(
        "SELECT requires FROM tenant_module_apply WHERE tenant_module_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(caller.id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(consented, json!([{"port": PORT, "version": 1, "optional": false}]));
    f.h.tdb
        .run_as_platform(&format!(
            "UPDATE tenant_module_apply SET requires = '[]' WHERE tenant_module_id = '{}'",
            caller.id
        ))
        .await;
    let refused = f.call_port(caller, &call).await;
    assert_eq!(
        refused.refused(),
        (StatusCode::FORBIDDEN, "PORT_NOT_DECLARED"),
        "{}",
        refused.body
    );
    assert_eq!(f.port_requests().len(), 1);
}

/// C7: the provider gets `POST /ports/{port}/{op}` with its own install's principal token (never
/// the caller's), `Idempotency-Key` the `callId`, the caller claim `{sub: <caller principal>,
/// user_type: SERVICE, source: port}` and the `port-call.v1` body; C8: the answer is `201` of the
/// provider's output, not stored.
#[sqlx::test(migrations = false)]
async fn the_provider_gets_its_own_token_and_the_caller_claim(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f._identity.answer(token_answer(TOKEN_CANARY, 1));
    let (provider, caller) = f.ports().await;
    let own = "p407-provider-own-token-canary";
    f._identity.answer(token_answer(own, 1));
    // Every cached token is past half its lifetime.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let minted = f._identity.requests().len();
    f.module
        .answer(Answer::ok(r#"{"output": {"id": "c-1", "names": ["Ada"]}}"#));

    let input = json!({"email": "ada@example.com", "limit": 3});
    let call = with(
        port_call(PORT, "find", input.clone()),
        "idempotencyKey",
        json!("intent-1"),
    );
    let ok = f.call_port(caller, &call).await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    assert!(ok.location.is_none(), "not stored");
    let call_id = ok.body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(ok.body["data"]["type"], PORT_CALLS);
    assert_eq!(
        call_id,
        core_modules::ports::call_id(
            f.h.b.uuid(),
            &format!("tenant-module:{}", caller.id),
            PORT,
            "find",
            Some("intent-1")
        )
        .to_string()
    );
    let attributes = &ok.body["data"]["attributes"];
    assert_eq!(attributes["port"], PORT);
    assert_eq!(attributes["op"], "find");
    assert_eq!(attributes["version"], 1);
    assert_eq!(attributes["provider"], PROVIDER);
    assert_eq!(attributes["outcome"], "output");
    assert_eq!(attributes["output"], json!({"id": "c-1", "names": ["Ada"]}));
    assert_eq!(attributes["error"], Value::Null);
    assert!(attributes["durationMs"].is_u64(), "{attributes}");

    let seen = f.port_requests();
    assert_eq!(seen.len(), 1);
    let seen = &seen[0];
    assert!(
        seen.head.starts_with("POST /ports/acc-crm.contacts/find "),
        "{}",
        seen.head
    );
    assert_eq!(seen.header("kn-access-token").as_deref(), Some(own));
    assert_eq!(seen.header("idempotency-key").as_deref(), Some(call_id.as_str()));
    assert_eq!(seen.header("content-type").as_deref(), Some("application/json"));
    let body: Value = serde_json::from_slice(&seen.body).unwrap();
    assert_eq!(
        body,
        json!({
            "callId": call_id, "port": PORT, "version": 1, "op": "find", "input": input,
            "caller": {"module": CALLER, "tier": "tenant", "tenantModule": caller.id},
            "timeoutMs": 3000,
        })
    );
    let claims = claims_of(&seen.header("authorization").unwrap());
    assert_eq!(claims["sub"], json!(provider.id.to_string()), "{claims}");
    assert_eq!(claims["tenant_id"], json!(f.h.b.uuid().to_string()), "{claims}");
    // Kn-dev spec p9/06 R43: the port call's binding rides along (`nid`, `aid`).
    let mut signed = claims["caller"].clone();
    let binding = signed.as_object_mut().map(|o| (o.remove("nid"), o.remove("aid")));
    assert_eq!(
        signed,
        json!({"sub": caller.principal.to_string(), "user_type": "SERVICE", "source": "port"}),
        "{claims}"
    );
    assert!(matches!(binding, Some((Some(_), Some(_)))), "{claims}");

    // The token on the call is the one minted for the provider's principal, and only for it.
    let grants: Vec<Value> = f._identity.requests()[minted..]
        .iter()
        .filter_map(|seen| {
            url::form_urlencoded::parse(&seen.body)
                .find(|(name, _)| name == "assertion")
                .map(|(_, jwt)| claims_of(&jwt))
        })
        .collect();
    assert!(!grants.is_empty(), "a token was minted for the call");
    for grant in grants {
        assert_eq!(grant["sub"], json!(provider.principal.to_string()), "{grant}");
    }

    // The same key is the same call.
    let again = f.call_port(caller, &call).await;
    assert_eq!(again.body["data"]["id"], json!(call_id));
}

/// C12, each row: a named error is the call's `error` outcome; a `503` (as `502`, `504`) is `503
/// unreachable`; another status is `502` with `meta.status`; a body of neither shape or over the
/// cap is `502` with `meta.reason`; the operation's deadline is `504 PORT_TIMEOUT`.
#[sqlx::test(migrations = false)]
async fn answer_mapping(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[(PAYLOAD, "1024"), BREAKER]).await;
    let (_, caller) = f.ports().await;
    let find = port_call(PORT, "find", json!({}));

    f.module.answer(Answer::ok(
        r#"{"error": {"name": "Crm.NotFound", "cause": "no contact"}}"#,
    ));
    let named = f.call_port(caller, &find).await;
    assert_eq!(named.status, StatusCode::CREATED, "{}", named.body);
    let attributes = &named.body["data"]["attributes"];
    assert_eq!(attributes["outcome"], "error");
    assert_eq!(attributes["output"], Value::Null);
    assert_eq!(
        attributes["error"],
        json!({"name": "Crm.NotFound", "cause": "no contact"})
    );

    for status in [502, 503, 504] {
        f.module.answer(Answer {
            status,
            ..Answer::ok("{}")
        });
        let down = f.call_port(caller, &find).await;
        assert_eq!(
            down.refused(),
            (StatusCode::SERVICE_UNAVAILABLE, "PORT_PROVIDER_UNAVAILABLE"),
            "{status} {}",
            down.body
        );
        assert_eq!(meta(&down)["reason"], "unreachable", "{status}");
        assert_eq!(meta(&down)["port"], PORT);
    }
    for status in [201, 400, 404, 500] {
        f.module.answer(Answer {
            status,
            ..Answer::ok(r#"{"output": {}}"#)
        });
        let invalid = f.call_port(caller, &find).await;
        assert_eq!(
            invalid.refused(),
            (StatusCode::BAD_GATEWAY, "PORT_ANSWER_INVALID"),
            "{status} {}",
            invalid.body
        );
        assert_eq!(meta(&invalid)["status"], status);
    }
    for (body, reason) in [
        ("{}".to_owned(), "shape"),
        (r#"{"output": 7}"#.to_owned(), "shape"),
        (r#"{"error": {"name": "Module.Unavailable"}}"#.to_owned(), "shape"),
        (json!({"output": {"x": "y".repeat(2000)}}).to_string(), "too-large"),
    ] {
        f.module.answer(Answer::ok(&body));
        let invalid = f.call_port(caller, &find).await;
        assert_eq!(
            invalid.refused(),
            (StatusCode::BAD_GATEWAY, "PORT_ANSWER_INVALID"),
            "{body} {}",
            invalid.body
        );
        assert_eq!(meta(&invalid)["reason"], reason, "{body}");
    }

    f.module.answer(Answer {
        delay: Duration::from_millis(1500),
        ..Answer::ok(r#"{"output": {}}"#)
    });
    let started = std::time::Instant::now();
    let slow = f.call_port(caller, &port_call(PORT, "slow", json!({}))).await;
    assert_eq!(
        slow.refused(),
        (StatusCode::GATEWAY_TIMEOUT, "PORT_TIMEOUT"),
        "{}",
        slow.body
    );
    assert!(
        started.elapsed() < Duration::from_millis(1400),
        "{:?}",
        started.elapsed()
    );
}

/// C12: the deadline is the least of the operation's `timeoutMs` and the caller's, sent to the
/// provider as `timeoutMs` and enforced.
#[sqlx::test(migrations = false)]
async fn the_deadline_is_the_least(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[BREAKER]).await;
    let (_, caller) = f.ports().await;
    f.module.answer(Answer::ok(r#"{"output": {}}"#));
    let find = port_call(PORT, "find", json!({}));
    for (asked, sent) in [(None, 3000), (Some(500), 500), (Some(30_000), 3000)] {
        let call = match asked {
            Some(ms) => with(find.clone(), "timeoutMs", json!(ms)),
            None => find.clone(),
        };
        let ok = f.call_port(caller, &call).await;
        assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
        let seen = f.port_requests().pop().unwrap();
        let body: Value = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!(body["timeoutMs"], sent, "{asked:?}");
    }
    for ms in [99, 30_001] {
        let refused = f.call_port(caller, &with(find.clone(), "timeoutMs", json!(ms))).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{ms} {}", refused.body);
        assert_eq!(
            refused.body["errors"][0]["source"]["pointer"],
            "/data/attributes/timeoutMs"
        );
    }

    f.module.answer(Answer {
        delay: Duration::from_millis(1500),
        ..Answer::ok(r#"{"output": {}}"#)
    });
    let started = std::time::Instant::now();
    let slow = f.call_port(caller, &with(find, "timeoutMs", json!(200))).await;
    assert_eq!(
        slow.refused(),
        (StatusCode::GATEWAY_TIMEOUT, "PORT_TIMEOUT"),
        "{}",
        slow.body
    );
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "{:?}",
        started.elapsed()
    );
}

/// C8: `modules.ports.max-calls-per-minute` counts each caller install's calls alone, a refusal
/// before the rate check spends nothing, and one more is `429` with `Retry-After`.
#[sqlx::test(migrations = false)]
async fn rate_per_caller_install(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[(RATE, "2")]).await;
    let (_, caller) = f.ports().await;
    let other = f.active(&bare(OTHER_CALLER), &requires()).await;
    f.module.answer(Answer::ok(r#"{"output": {}}"#));
    let find = port_call(PORT, "find", json!({}));
    for _ in 0..3 {
        let undeclared = f
            .call_port(caller, &port_call("acc-other.thing", "find", json!({})))
            .await;
        assert_eq!(undeclared.status, StatusCode::FORBIDDEN, "{}", undeclared.body);
    }
    for _ in 0..2 {
        let ok = f.call_port(caller, &find).await;
        assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    }
    let spent = f.call_port(caller, &find).await;
    assert_eq!(
        spent.refused(),
        (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMIT_EXCEEDED"),
        "{}",
        spent.body
    );
    let retry: u64 = spent.retry_after.as_deref().unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry), "{retry}");
    let theirs = f.call_port(other, &find).await;
    assert_eq!(theirs.status, StatusCode::CREATED, "{}", theirs.body);
    assert_eq!(f.port_requests().len(), 3);
}

/// C10: the provider is read per call, so a disable written by another replica (straight to the
/// database, no event seen here) holds on the next call: `503 not-active`, not called; an open
/// breaker is `503 degraded` with `Retry-After`; another tenant's caller never reaches it.
#[sqlx::test(migrations = false)]
async fn a_disable_on_one_replica_holds_on_the_next_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (provider, caller) = f.ports().await;
    f.module.answer(Answer::ok(r#"{"output": {}}"#));
    let find = port_call(PORT, "find", json!({}));
    let ok = f.call_port(caller, &find).await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);

    let set_enabled = |enabled: bool| {
        format!(
            "UPDATE tenant_module SET enabled = {enabled} WHERE id = '{}'",
            provider.id
        )
    };
    f.h.tdb.run_as_platform(&set_enabled(false)).await;
    let disabled = f.call_port(caller, &find).await;
    assert_eq!(
        disabled.refused(),
        (StatusCode::SERVICE_UNAVAILABLE, "PORT_PROVIDER_UNAVAILABLE"),
        "{}",
        disabled.body
    );
    assert_eq!(meta(&disabled)["reason"], "not-active");
    assert_eq!(f.port_requests().len(), 1);

    f.h.tdb.run_as_platform(&set_enabled(true)).await;
    f.h.tdb
        .run_as_platform(&format!(
            "INSERT INTO tenant_module_health (tenant_id, tenant_module_id, state, consecutive_failures, \
             opened_at, retry_at, open_seconds, probe_id) VALUES ('{}', '{}', 'open', 5, now(), \
             now() + interval '90 seconds', 90, gen_random_uuid())",
            f.h.b.uuid(),
            provider.id
        ))
        .await;
    let degraded = f.call_port(caller, &find).await;
    assert_eq!(
        degraded.refused(),
        (StatusCode::SERVICE_UNAVAILABLE, "PORT_PROVIDER_UNAVAILABLE"),
        "{}",
        degraded.body
    );
    assert_eq!(meta(&degraded)["reason"], "degraded");
    assert!(degraded.retry_after.is_some(), "{}", degraded.body);
    assert_eq!(f.port_requests().len(), 1);

    f.h.tdb
        .run_as_platform(&format!(
            "DELETE FROM tenant_module_health WHERE tenant_module_id = '{}'",
            provider.id
        ))
        .await;
    let again = f.call_port(caller, &find).await;
    assert_eq!(again.status, StatusCode::CREATED, "{}", again.body);
    assert_eq!(f.port_requests().len(), 2);
}

/// C8, C12: neither the caller's input, the provider's output nor its error's cause is ever in a
/// log line or a span field, on a success, a named error or a refusal.
#[sqlx::test(migrations = false)]
async fn bodies_are_never_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let f = Fixture::new(pool, connect, &[(PAYLOAD, "1024"), BREAKER]).await;
    let (_, caller) = f.ports().await;
    let (input, output, cause) = ("p407InputCanary8Qz", "p407OutputCanary3Wd", "p407CauseCanary5Rt");
    let find = port_call(PORT, "find", json!({"secret": input}));

    f.module
        .answer(Answer::ok(&json!({"output": {"secret": output}}).to_string()));
    assert_eq!(f.call_port(caller, &find).await.status, StatusCode::CREATED);
    f.module.answer(Answer::ok(
        &json!({"error": {"name": "Crm.Denied", "cause": cause}}).to_string(),
    ));
    assert_eq!(f.call_port(caller, &find).await.status, StatusCode::CREATED);
    f.module.answer(Answer {
        status: 500,
        ..Answer::ok(&json!({"secret": output}).to_string())
    });
    assert_eq!(f.call_port(caller, &find).await.status, StatusCode::BAD_GATEWAY);
    f.module.answer(Answer::ok(
        &json!({"output": {"secret": output}, "x": cause}).to_string(),
    ));
    assert_eq!(f.call_port(caller, &find).await.status, StatusCode::BAD_GATEWAY);
    let refusals = [
        port_call("acc-other.thing", "find", json!({"secret": input})),
        port_call(PORT, "nope", json!({"secret": input})),
        with(
            port_call(PORT, "find", json!({"secret": input})),
            "idempotencyKey",
            json!(format!("{input}!")),
        ),
        port_call(PORT, "find", json!({"secret": input, "pad": "y".repeat(2000)})),
    ];
    for refusal in &refusals {
        assert!(f.call_port(caller, refusal).await.status.is_client_error());
    }
    assert_eq!(f.port_requests().len(), 4);

    let lines = lines.0.lock().unwrap();
    assert!(!lines.is_empty());
    for canary in [input, output, cause] {
        assert!(lines.iter().all(|line| !line.contains(canary)), "{canary} was logged");
    }
}
