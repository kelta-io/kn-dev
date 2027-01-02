#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use core_flow_runs::Tools;
use kn_db::{SchemaName, TenantId, TenantScope};
use serde_json::json;
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};

use super::*;
use crate::scripts::testing;

/// Every event of this process: its target and level, then its fields.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Fields(Vec<String>);
        impl Visit for Fields {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                self.0.push(format!("{}={value:?}", field.name()));
            }
        }
        let meta = event.metadata();
        let mut fields = Fields(vec![meta.target().to_owned(), meta.level().to_string()]);
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0.join(" "));
    }
}

async fn call(tool: &dyn Tool, source: &str, input: Value) -> Result<ToolAnswer, FlowError> {
    let tenant = TenantScope::new(
        TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        SchemaName::parse("tenant_script").unwrap(),
    );
    let parameters = json!({"source": source, "input": input});
    let call = ToolCall {
        tenant: &tenant,
        run_id: Uuid::from_u128(1),
        step_id: Uuid::from_u128(2),
        call_id: Uuid::now_v7(),
        flow_id: None,
        record: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(15),
        root_run_id: Uuid::from_u128(1),
        actor: None,
        actor_via: None,
        parameters: &parameters,
        written: None,
        context: None,
    };
    tool.call_with_deferrals(call, 0).await
}

/// R12: it is a tool the engine calls between its transactions, never one it hands a step's.
#[tokio::test]
async fn runs_outside_the_transaction() {
    let (scripts, _) = testing::scripts(testing::settings(&[]).await).await;
    let tools = Tools::new().with(KEY, Run::new(scripts));
    assert!(tools.get_step(KEY).is_none());
    let tool = tools.get(KEY).unwrap();
    let answer = call(tool.as_ref(), "export default (n) => n + 1", json!(1)).await;
    assert!(matches!(answer, Ok(ToolAnswer::Output(ref value)) if *value == json!(2)));
}

/// R19: each `console` line is one line of the process's log, with the tenant, the run and the
/// step, at `warn` at most, within the tenant's lines of a minute.
#[tokio::test]
async fn console_lines_are_logged() {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let settings = testing::settings(&[("wasm.log.max-lines-per-minute-per-tenant", json!(2))]).await;
    let (scripts, _) = testing::scripts(settings).await;
    let source =
        "export default () => { console.log('one\\ntwo'); console.error('bad'); console.log('over'); return 1 }";
    call(&Run(scripts), source, json!(null)).await.map(drop).unwrap();
    let lines = lines.0.lock().unwrap();
    let guest: Vec<_> = lines
        .iter()
        .filter(|line| line.starts_with("kn::wasm::guest "))
        .collect();
    assert_eq!(guest.len(), 2, "{guest:?}");
    assert!(
        guest[0].contains("INFO") && guest[0].contains("one\\u{a}two"),
        "{guest:?}"
    );
    assert!(guest[1].contains("WARN") && guest[1].contains("bad"), "{guest:?}");
    for line in &guest {
        for name in ["tenant_id=", "flow_run_id=", "flow_run_step_id="] {
            assert!(line.contains(name), "{line}");
        }
    }
    assert!(!lines.iter().any(|line| line.contains("over")), "{lines:?}");
}

/// R19: what a script threw is its run's, never the process's log's.
#[tokio::test]
async fn error_text_is_not() {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let (scripts, _) = testing::scripts(testing::settings(&[]).await).await;
    let tool = Run(scripts);
    let thrown = call(
        &tool,
        "export default () => { throw new Error('the salary is 5') }",
        json!(1),
    )
    .await;
    let error = thrown.map(drop).unwrap_err();
    assert_eq!(error.name, FAILED);
    assert!(
        error
            .cause
            .as_deref()
            .unwrap()
            .starts_with("Error: the salary is 5 (line 1, column "),
        "{error:?}"
    );
    let invalid = call(&tool, "export default (", json!(1)).await.map(drop).unwrap_err();
    assert_eq!(invalid.name, FAILED, "{invalid:?}");
    let lines = lines.0.lock().unwrap();
    assert!(!lines.iter().any(|line| line.contains("salary")), "{lines:?}");
}

/// R16: every way a script ends badly has a name a catcher can take.
#[tokio::test]
async fn every_failure_has_a_name() {
    let settings = testing::settings(&[("flows.run.max-state-bytes", json!(65_536))]).await;
    let (scripts, _) = testing::scripts(settings).await;
    let tool = Run(scripts);
    for (source, name, cause) in [
        ("export default () => () => 1", INVALID_RESULT, None),
        ("export default () => { for (;;) {} }", LIMIT_EXCEEDED, Some("fuel")),
        (
            "export default () => 'x'.repeat(100000)",
            LIMIT_EXCEEDED,
            Some("output"),
        ),
        ("export default 5", FAILED, None),
    ] {
        let error = call(&tool, source, json!(null)).await.map(drop).unwrap_err();
        assert_eq!(error.name, name, "{source}: {error:?}");
        if cause.is_some() {
            assert_eq!(error.cause.as_deref(), cause, "{source}");
        }
    }
    let error = call(&tool, "export default () => 1", json!("x".repeat(70_000)))
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(
        (error.name.as_str(), error.cause.as_deref()),
        (LIMIT_EXCEEDED, Some("input"))
    );
}

/// R15: the wait before a step without a place tries again.
#[test]
fn a_pause_is_one_to_three_seconds() {
    let pauses: std::collections::BTreeSet<_> = (0..200).map(|_| pause()).collect();
    assert!(pauses.len() > 50, "they spread: {}", pauses.len());
    assert!(
        pauses.iter().all(|p| (1000..=3000).contains(&p.as_millis())),
        "{pauses:?}"
    );
}
