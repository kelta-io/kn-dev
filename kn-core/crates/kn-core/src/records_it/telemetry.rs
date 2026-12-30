//! Kn-dev spec p5/17 C5 on migrated PostgreSQL: a claimed job's run span and a consumer
//! delivery's span carry their tenant. The bodies are here; `telemetry_it` names them as the
//! spec's test map does.

use kn_nats::work::WorkHandler as _;
use kn_telemetry::testing::Traced;

use super::jobs::{RETENTION, drain, run_now, seeded, workers};
use super::search::{consumer, message, ticket, tickets};
use super::*;

/// The exported tenant of each finished span named `name`, in the order they ended.
fn tenants_of(traced: &Traced, name: &str) -> Vec<Option<String>> {
    traced
        .spans()
        .into_iter()
        .filter(|span| span.name == name)
        .map(|span| {
            span.attributes
                .iter()
                .find(|kv| kv.key.as_str() == kn_telemetry::tenant::ATTRIBUTE)
                .map(|kv| kv.value.to_string())
        })
        .collect()
}

/// A run now of the seeded job: the claim is platform work, the run's span carries the job's
/// tenant.
pub(crate) async fn job_run_span_carries_its_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    let run = h.create_document("job-runs", run_now(&job)).await;
    assert_eq!(run["attributes"]["jobType"], RETENTION);
    drain(&workers(&h).await).await;
    let tenant = h.scope.id().as_uuid().to_string();
    let runs = ended(&traced, kn_jobs::RUN_SPAN, 1).await;
    assert!(!runs.is_empty(), "no job run span");
    assert!(runs.iter().all(|t| t.as_deref() == Some(tenant.as_str())), "{runs:?}");
}

/// A delivery whose header names another tenant is refused and stays without one; a checked
/// delivery's span carries its tenant.
pub(crate) async fn consumer_delivery_spans_carry_their_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    let record = ticket(&h, json!({"subject": "traced"})).await;
    let handler = consumer(&h).await;
    let mut forged = message(&h, record, "CREATED", false);
    forged.headers = vec![("X-Tenant-Id".to_owned(), Uuid::now_v7().to_string())];
    assert!(handler.handle(&forged).await.is_err());
    handler.handle(&message(&h, record, "CREATED", false)).await.unwrap();
    let tenant = h.scope.id().as_uuid().to_string();
    assert_eq!(
        ended(&traced, core_search::consumer::DELIVERY_SPAN, 2).await,
        vec![None, Some(tenant)]
    );
}

/// Kn-dev spec p11/01 R49: a report's run carries its tenant, and neither the definition nor a
/// value is on any span.
pub(crate) async fn a_report_run_is_stamped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let h = Harness::new(pool, connect).await;
    let fields = json!([{"name": "subject", "type": "STRING"}]);
    h.define("report_notes", Some("subject"), fields, true).await;
    h.create("report_notes", json!({"subject": "kept private"})).await;
    let shown = super::reports::preview(
        &h,
        &json!([{"key": "secretly", "collection": "report_notes",
            "rows": [{"key": "subject", "field": "subject"}], "values": [{"key": "n", "fn": "count"}]}]),
    )
    .await;
    assert!(shown.to_string().contains("kept private"), "{shown}");
    let tenant = h.scope.id().as_uuid().to_string();
    assert_eq!(ended(&traced, crate::reports::RUN_SPAN, 1).await, [Some(tenant)]);
    for span in traced.spans() {
        let written = format!("{:?} {:?}", span.attributes, span.events);
        assert!(
            !written.contains("kept private") && !written.contains("secretly"),
            "{}: {written}",
            span.name
        );
    }
}

/// [`tenants_of`] once `count` spans named `name` ended: a span ends when its last child does,
/// and a transaction's span is released by kn-db's connection task shortly after its commit.
async fn ended(traced: &Traced, name: &str, count: usize) -> Vec<Option<String>> {
    for _ in 0..100 {
        let tenants = tenants_of(traced, name);
        if tenants.len() >= count {
            return tenants;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tenants_of(traced, name)
}
