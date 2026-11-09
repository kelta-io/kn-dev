//! Dynamic tenant provisioning with two running all-in-one replicas (p2/14).
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::time::{Duration, Instant};

use common::{Client, Serve};
use futures_util::StreamExt as _;
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

fn loopback(serve: &mut Serve) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // Drain the existing private log reader, without exporting its raw contents.
        let _ = serve.authorization_diagnostics();
        if let Some(address) = serve.seen.iter().find_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            value
                .get("fields")
                .unwrap_or(&value)
                .get("loopback_address")?
                .as_str()
                .map(str::to_owned)
        }) {
            assert!(address.starts_with("127.0.0.1:"));
            return address;
        }
        assert!(Instant::now() < deadline, "bound private listener observation missing");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn bootstrap_later(url: &str, port: u16, slug: &str) {
    let path = std::env::temp_dir().join(format!("kn-live-tenant-{}", Uuid::now_v7()));
    let result = common::kn()
        .args(["bootstrap", "--claim-link-out"])
        .arg(&path)
        .env("DATABASE_URL", url)
        .env("KELTA_AUTH_ISSUER_URI", common::issuer_base(port))
        .env("KN_BOOTSTRAP_TENANT_SLUG", slug)
        .env("KN_BOOTSTRAP_TENANT_NAME", "Later tenant")
        .env("KN_BOOTSTRAP_ADMIN_EMAIL", format!("admin+{slug}@example.test"))
        .output()
        .unwrap();
    let _ = std::fs::remove_file(path);
    assert!(
        result.status.success(),
        "later tenant bootstrap exited {}",
        result.status
    );
}

fn closed_causes(serve: &mut Serve) -> Vec<&'static str> {
    let _ = serve.authorization_diagnostics();
    let reasons = [
        "active system metadata is not served by this registry",
        "unknown system-grant profile",
        "unknown object-grant profile",
        "missing user collection definition",
        "profile references an unknown or ungrantable compiler input",
        "duplicate collection name or identity",
        "duplicate permission catalog identity",
        "authorization follower unavailable",
        "authorization input missing tenant binding",
        "tenant policy snapshot unusable",
        "broadcast handler failed; it reloads next",
        "no rows returned by a query that expected to return at least one row",
    ];
    reasons
        .into_iter()
        .filter(|reason| serve.seen.iter().any(|line| line.contains(*reason)))
        .collect()
}

fn redact_diagnostic(error: &str, secrets: &[&str]) -> String {
    let mut error = error.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            error = error.replace(secret, "[redacted]");
        }
    }
    if ["permit(", "permit (", "forbid(", "forbid ("]
        .iter()
        .any(|part| error.contains(*part))
    {
        return "[policy diagnostic omitted]".to_owned();
    }
    let mut safe = String::new();
    for part in error.split_inclusive(|ch: char| !(ch.is_ascii_alphanumeric() || "_-./:@?=+%".contains(ch))) {
        if part.len() >= 24 {
            safe.push_str("[redacted]");
        } else {
            safe.push_str(part);
        }
    }
    safe.chars().take(512).collect()
}

#[test]
fn reload_diagnostics_redact_known_values_opaque_runs_and_policy_text() {
    let secrets = ["phrase-canary with spaces", "short-token", "fixture@example.test"];
    let input = format!(
        "unknown column: {} {} {}; 12345678-1234-1234-1234-123456789abc",
        secrets[0], secrets[1], secrets[2]
    );
    let result = redact_diagnostic(&input, &secrets);
    assert!(result.contains("unknown column"));
    for secret in secrets {
        assert!(!result.contains(secret));
    }
    assert!(!result.contains("12345678-1234-1234-1234-123456789abc"));
    assert_eq!(
        redact_diagnostic("permit(principal, action, resource)", &[]),
        "[policy diagnostic omitted]"
    );
    assert!(redact_diagnostic(&"a ".repeat(1000), &[]).chars().count() <= 512);
}

/// The follower reload causes logged from line `from` on: a handler failure, a recreated consumer
/// or a failed backstop, each of which hands every handler `reloaded`.
fn redacted_follower_errors(serve: &mut Serve, from: usize, secrets: &[&str]) -> Vec<String> {
    let _ = serve.authorization_diagnostics();
    serve.seen[from..]
        .iter()
        .rev()
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            let fields = value.get("fields").unwrap_or(&value);
            let message = fields.get("message")?.as_str()?;
            if !matches!(
                message,
                "broadcast handler failed; it reloads next"
                    | "broadcast consumer recreates itself"
                    | "config backstop reload failed; the next one retries"
            ) {
                return None;
            }
            // Include both followers: the empty Core-only list did not identify which
            // lifecycle transition closed admission. Export only bounded/redacted causes.
            let consumer = fields.get("consumer").and_then(Value::as_str).unwrap_or("backstop");
            let error = fields.get("error").or_else(|| fields.get("why"))?.as_str()?;
            let mut known = secrets.to_vec();
            known.extend([
                common::ADMIN_PASSWORD,
                common::INTERNAL_TOKEN,
                common::KEY,
                common::HASH_KEY,
                common::ADMIN_EMAIL,
                common::SLUG,
                "later-one",
                "later-two",
            ]);
            Some(redact_diagnostic(&format!("{consumer}: {message}: {error}"), &known))
        })
        .take(5)
        .collect()
}

// Diagnostic-only reads after a failed convergence deadline. Never fills an application cache.
async fn transport_snapshot(tdb: &TestDatabase, nats: &NatsServer) -> Value {
    let mut diagnostic = serde_json::json!({});
    let queues = async {
        sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM outbox), (SELECT count(*) FROM platform_outbox), \
             (SELECT count(*) FROM outbox_dead), (SELECT count(*) FROM platform_outbox_dead)",
        )
        .fetch_one(&mut tdb.admin().await)
        .await
    };
    match tokio::time::timeout(Duration::from_millis(500), queues).await {
        Ok(Ok(q)) => diagnostic["queues"] = serde_json::json!([q.0, q.1, q.2, q.3]),
        Ok(Err(error)) => {
            diagnostic["queueQueryFailed"] = Value::Bool(true);
            if let Some(code) = error.as_database_error().and_then(|error| error.code())
                && code.len() == 5
                && code.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                diagnostic["queueSqlState"] = Value::String(code.into_owned());
            }
        }
        Err(_) => diagnostic["queueQueryTimedOut"] = Value::Bool(true),
    }
    let Ok(client) = kn_nats::Nats::connect(
        &nats.config(),
        "live-tenant-diagnostic",
        kn_nats::NatsOptions::default(),
    ) else {
        diagnostic["natsConfigurationFailed"] = Value::Bool(true);
        return diagnostic;
    };
    if client.wait_connected(Duration::from_secs(10)).await.is_err() {
        diagnostic["natsConnectionFailed"] = Value::Bool(true);
        return diagnostic;
    }
    let Ok(Ok(stream)) =
        tokio::time::timeout(Duration::from_millis(500), client.jetstream().get_stream("KN_CONFIG")).await
    else {
        diagnostic["streamReadFailed"] = Value::Bool(true);
        return diagnostic;
    };
    let mut consumers = stream.consumers();
    let mut observed = Vec::new();
    for _ in 0..32 {
        let next = tokio::time::timeout(Duration::from_millis(500), consumers.next()).await;
        let info = match next {
            Ok(Some(Ok(info))) => info,
            Ok(None) => break,
            _ => {
                diagnostic["consumerReadFailed"] = Value::Bool(true);
                break;
            }
        };
        let follows = |name: &str| {
            info.config
                .filter_subjects
                .iter()
                .any(|filter| filter == &format!("kn.config.{name}.>"))
        };
        if follows("authz-generations") {
            observed.push(serde_json::json!({
                "edgePolicies": follows("edge-route-policies"),
                "metadataFields": follows("fields"),
                "delivered": info.delivered.consumer_sequence,
                "streamSequence": info.delivered.stream_sequence,
                "pending": info.num_pending,
            }));
        }
        if observed.len() >= 16 {
            break;
        }
    }
    diagnostic["followers"] = Value::Array(observed);
    diagnostic
}

/// The proof is the followers' own work, not the runner's clock: both replicas converge on the
/// later tenants' committed revisions from the live deliveries alone (no handler failed and no
/// consumer recreated itself, so no `reloaded` full reload repaired them), and the existing
/// tenant's admin stays authorized. A 5 s deadline here measured CI load: the edge reloads a
/// new tenant once per seed row, and each replica's edge asks its Core for every document
/// while Core catches up. The wall-clock settle budget is the acceptance suites' (spec p2/14).
#[sqlx::test(migrations = false)]
async fn new_tenants_converge_without_stranding_existing_admin_authorization(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = common::database_url(&tdb);
    let nats = NatsServer::start();
    assert!(common::migrate(&url, &nats).status.success());
    let port = common::free_port();
    let token = common::bootstrap_with_claim_link(&url, port);
    let mut first = Serve::start(&url, &nats, port, "info");
    common::wait_for("first replica readiness", Duration::from_secs(90), || {
        common::status(port, "/actuator/health/readiness") == Some(200)
    });
    let other_port = common::free_port();
    let mut second = Serve::start_with_issuer(&url, &nats, other_port, port, "info");
    common::wait_for("second replica readiness", Duration::from_secs(90), || {
        common::status(other_port, "/actuator/health/readiness") == Some(200)
    });
    let private_origins = [loopback(&mut first), loopback(&mut second)];
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    let me = format!("/{}/api/me", common::SLUG);
    assert_eq!(client.get_as(&access, &me).await.status, 200);

    // Reload causes count from here on.
    let _ = first.authorization_diagnostics();
    let _ = second.authorization_diagnostics();
    let marks = [first.seen.len(), second.seen.len()];
    bootstrap_later(&url, port, "later-one");
    bootstrap_later(&url, port, "later-two");
    let revisions: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.id::text, a.revision FROM tenant t JOIN authz_revision a ON a.tenant_id=t.id \
         WHERE t.slug IN ('later-one', 'later-two') ORDER BY t.slug",
    )
    .fetch_all(&mut tdb.admin().await)
    .await
    .unwrap();
    assert_eq!(
        revisions.len(),
        2,
        "both committed tenants have durable authorization revisions"
    );
    let Ok(registry) = kn_core::wiring::registry() else {
        panic!("canonical Core registry invalid");
    };
    for (tenant, _) in &revisions {
        let invalid_grants: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM profile_system_permission g \
             LEFT JOIN permission p ON p.tenant_id=g.tenant_id AND p.name=g.permission_name \
             WHERE g.tenant_id=$1::uuid AND (p.name IS NULL OR coalesce(p.platform_only, false) OR g.permission_name='MANAGE_TENANTS')",
        )
        .bind(tenant)
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();
        assert_eq!(
            invalid_grants, 0,
            "new tenant seed contains ungrantable system permissions"
        );
        let system_names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM collection WHERE tenant_id=$1::uuid AND coalesce(active, true) AND system_collection",
        )
        .bind(tenant)
        .fetch_all(&mut tdb.admin().await)
        .await
        .unwrap();
        let unserved = system_names.iter().filter(|name| registry.get(name).is_none()).count();
        assert_eq!(
            unserved, 0,
            "new tenant seed contains system metadata outside the served registry"
        );
    }
    let http = reqwest::Client::new();
    // Only turns a lost delivery into a failure, far inside the 600 s backstop reload.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut statuses = Vec::new();
        for origin in &private_origins {
            for (tenant, minimum) in &revisions {
                let response = http
                    .get(format!(
                        "http://{origin}/internal/tenants/{tenant}/edge-route-policies?minGeneration={minimum}"
                    ))
                    .bearer_auth(common::INTERNAL_TOKEN)
                    .timeout(Duration::from_millis(500))
                    .send()
                    .await;
                match response {
                    Ok(response) => {
                        let status = response.status().as_u16();
                        statuses.push(status);
                        if status == 200 {
                            let Ok(body) = response.bytes().await else {
                                panic!("internal tenant policy body unavailable");
                            };
                            let Ok(document) = serde_json::from_slice::<Value>(&body) else {
                                panic!("invalid internal tenant policy document");
                            };
                            assert!(
                                document["tenantId"].as_str() == Some(tenant.as_str()),
                                "document tenant binding mismatch"
                            );
                            assert!(document["generation"].as_u64().unwrap() >= u64::try_from(*minimum).unwrap());
                        }
                    }
                    Err(_) => statuses.push(0),
                }
            }
        }
        let admin = client.get_as(&access, &me).await.status;
        if statuses.iter().all(|status| *status == 200) && admin == 200 {
            break;
        }
        if Instant::now() >= deadline {
            let transport = transport_snapshot(&tdb, &nats).await;
            panic!(
                "live tenant authorization did not converge: Core statuses={statuses:?}, admin={admin}; transport={transport}; first={:?}; second={:?}; first follower={:?}; second follower={:?}",
                closed_causes(&mut first),
                closed_causes(&mut second),
                redacted_follower_errors(&mut first, marks[0], &[&access, &token, &url]),
                redacted_follower_errors(&mut second, marks[1], &[&access, &token, &url]),
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let reloads = [
        redacted_follower_errors(&mut first, marks[0], &[&access, &token, &url]),
        redacted_follower_errors(&mut second, marks[1], &[&access, &token, &url]),
    ];
    assert!(
        reloads.iter().all(Vec::is_empty),
        "a full reload, not the live deliveries, converged a replica: first={:?}; second={:?}",
        reloads[0],
        reloads[1]
    );
    first.stop();
    second.stop();
}
