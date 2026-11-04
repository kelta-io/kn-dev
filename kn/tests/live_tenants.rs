//! Dynamic tenant provisioning with two running all-in-one replicas (p2/14).
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::time::{Duration, Instant};

use common::{Client, Serve};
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
                .get("fields")?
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
    let mut second = Serve::start(&url, &nats, other_port, "info");
    common::wait_for("second replica readiness", Duration::from_secs(90), || {
        common::status(other_port, "/actuator/health/readiness") == Some(200)
    });
    let private_origins = [loopback(&mut first), loopback(&mut second)];
    let client = Client::new(port);
    client.claim(&token).await;
    let (access, _) = client.sign_in().await;
    let me = format!("/{}/api/me", common::SLUG);
    assert_eq!(client.get_as(&access, &me).await.status, 200);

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
    let http = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(5);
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
                            let Ok(document) = response.json::<Value>().await else {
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
            assert!(
                Instant::now() <= deadline,
                "authorization recovery exceeded the approved five-second budget"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "live tenant authorization did not converge: Core statuses={statuses:?}, admin={admin}; first={:?}; second={:?}",
            closed_causes(&mut first),
            closed_causes(&mut second),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    first.stop();
    second.stop();
}
