#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kn_db::{SchemaName, TenantId, TenantScope};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::Instant;
use uuid::Uuid;

use super::*;

const TOKEN: &str = "flow-port-test-token";

/// kn-protocol's request and answers, as vendored.
const CALL_SCHEMA: &str = include_str!("../../../../schemas/internal/flow-tool-call.v1.schema.json");

/// A stand-in module on loopback: it reads each request, waits `delay`, then answers `status`
/// with `body`. Returns its base and the requests it read.
async fn module(status: u16, body: &'static str, delay: Duration) -> (Url, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let request = read_request(&mut socket).await;
                kept.lock().unwrap().push(request);
                tokio::time::sleep(delay).await;
                let answer = format!(
                    "HTTP/1.1 {status} Answer\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

/// One request: its head and its `content-length` body.
async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut read = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        read.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&read).into_owned();
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if read.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&read).into_owned()
}

fn ports(base: Url) -> Ports {
    Ports::new(Secret::new(TOKEN.to_owned()), [("kn-notify".to_owned(), base)])
}

fn tenant() -> TenantScope {
    TenantScope::new(
        TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        SchemaName::parse("tenant_port").unwrap(),
    )
}

/// A port entry like kn-notify's `notify.email`.
fn entry() -> Entry {
    Entry {
        key: "notify.email".to_owned(),
        owner: Some("module:kn-notify".to_owned()),
        output_schema: Some(json!({
            "type": "object",
            "required": ["id", "status"],
            "properties": {"id": {"type": "string"}, "status": {"enum": ["QUEUED", "SENT"]}}
        })),
        errors: vec!["Notify.Invalid".to_owned(), errors::PORT_UNAVAILABLE.to_owned()],
    }
}

struct Call {
    tenant: TenantScope,
    parameters: Value,
    record: Value,
    call_id: Uuid,
    run_id: Uuid,
    flow_id: Uuid,
    actor: Uuid,
}

impl Call {
    fn new() -> Self {
        Self {
            tenant: tenant(),
            parameters: json!({"to": "ada@example.com", "templateKey": "case.opened"}),
            record: json!({"type": "cases", "id": Uuid::now_v7(), "attributes": {"number": "C-1"}}),
            call_id: Uuid::now_v7(),
            run_id: Uuid::now_v7(),
            flow_id: Uuid::now_v7(),
            actor: Uuid::now_v7(),
        }
    }

    fn at(&self, deadline: Instant) -> ToolCall<'_> {
        ToolCall {
            tenant: &self.tenant,
            run_id: self.run_id,
            step_id: Uuid::now_v7(),
            call_id: self.call_id,
            flow_id: Some(self.flow_id),
            record: Some(&self.record),
            deadline,
            root_run_id: self.run_id,
            actor: Some(self.actor),
            parameters: &self.parameters,
            written: None,
        }
    }
}

async fn answered(status: u16, body: &'static str) -> Result<Value, FlowError> {
    let (base, _) = module(status, body, Duration::ZERO).await;
    let call = Call::new();
    ports(base)
        .tool(entry())
        .call(call.at(Instant::now() + Duration::from_secs(10)))
        .await
}

/// C2: the request is `flow-tool-call.v1`, with the internal token, the visit's call id, the
/// run's record as `{type, id}` and the remaining timeout; the output is the task's result.
#[tokio::test]
async fn a_port_tool_calls_its_owner_with_the_call() {
    let (base, seen) = module(200, r#"{"output":{"id":"m1","status":"QUEUED"}}"#, Duration::ZERO).await;
    let call = Call::new();
    let output = ports(base)
        .tool(entry())
        .call(call.at(Instant::now() + Duration::from_secs(10)))
        .await
        .unwrap();
    assert_eq!(output, json!({"id": "m1", "status": "QUEUED"}));
    let request = seen.lock().unwrap().remove(0);
    assert!(
        request.starts_with("POST /internal/flow-tools/calls HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request
            .to_ascii_lowercase()
            .contains(&format!("authorization: bearer {TOKEN}")),
        "{request}"
    );
    let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["callId"], json!(call.call_id));
    assert_eq!(body["tenantId"], json!(call.tenant.id().as_uuid()));
    assert_eq!(body["tool"], "notify.email");
    assert_eq!(body["runId"], json!(call.run_id));
    assert_eq!(body["flowId"], json!(call.flow_id));
    assert_eq!(body["actor"], json!(call.actor));
    assert_eq!(body["record"], json!({"type": "cases", "id": call.record["id"]}));
    assert_eq!(body["parameters"], call.parameters);
    let schema: Value = serde_json::from_str(CALL_SCHEMA).unwrap();
    let request_schema = json!({"$defs": schema["$defs"], "$ref": "#/$defs/request"});
    let violations = json_schema::validate(&request_schema, &body, BACKTRACK_LIMIT);
    assert!(violations.is_empty(), "{violations:?}");
}

/// C2: an answered error the entry lists is that error, its cause kept.
#[tokio::test]
async fn a_tool_error_is_its_name() {
    let error = answered(
        200,
        r#"{"error":{"name":"Notify.Invalid","cause":"required at /variables/number"}}"#,
    )
    .await
    .unwrap_err();
    assert_eq!(error, FlowError::new("Notify.Invalid", "required at /variables/number"));
    let error = answered(200, r#"{"error":{"name":"Notify.Invalid"}}"#)
        .await
        .unwrap_err();
    assert_eq!(error, FlowError::named("Notify.Invalid"));
}

/// C2: a name the entry does not list, or a malformed answer, is `States.TaskFailed`.
#[tokio::test]
async fn an_unlisted_name_is_task_failed() {
    let error = answered(200, r#"{"error":{"name":"Notify.Elsewhere","cause":"x"}}"#)
        .await
        .unwrap_err();
    assert_eq!(error.name, errors::TASK_FAILED);
    assert!(error.cause.unwrap().contains("Notify.Elsewhere"));
    for body in [
        "not json",
        "[]",
        r#"{"output":{"id":"m1","status":"QUEUED"},"error":{"name":"Notify.Invalid"}}"#,
        r#"{"result":{}}"#,
        r#"{"error":{"cause":"no name"}}"#,
    ] {
        let error = answered(200, body).await.unwrap_err();
        assert_eq!(error.name, errors::TASK_FAILED, "{body}");
    }
}

/// C2: an output outside the entry's `outputSchema` is `States.TaskFailed`, without its values.
#[tokio::test]
async fn an_output_outside_the_schema_is_task_failed() {
    let error = answered(200, r#"{"output":{"id":"m1","status":"SECRET-STATUS"}}"#)
        .await
        .unwrap_err();
    assert_eq!(error.name, errors::TASK_FAILED);
    let cause = error.cause.unwrap();
    assert!(cause.contains("outputSchema"), "{cause}");
    assert!(!cause.contains("SECRET"), "{cause}");
}

/// C2: a refused connection, `502`, `503` and `504` are `Port.Unavailable`; another status, an
/// unreachable owner and an answer past [`MAX_ANSWER`] are `States.TaskFailed`.
#[tokio::test]
async fn refused_and_503_are_port_unavailable() {
    for status in [502, 503, 504] {
        let error = answered(status, "").await.unwrap_err();
        assert_eq!(error.name, errors::PORT_UNAVAILABLE, "{status}");
    }
    // Nobody listens on a port just released.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap()
    };
    let call = Call::new();
    let error = ports(closed)
        .tool(entry())
        .call(call.at(Instant::now() + Duration::from_secs(10)))
        .await
        .unwrap_err();
    assert_eq!(error.name, errors::PORT_UNAVAILABLE);
    for status in [400, 401, 404, 500] {
        let error = answered(status, "").await.unwrap_err();
        assert_eq!(error.name, errors::TASK_FAILED, "{status}");
        assert!(error.cause.unwrap().contains(&status.to_string()));
    }
    let large: &'static str = Box::leak(format!(r#"{{"output":"{}"}}"#, "x".repeat(MAX_ANSWER)).into_boxed_str());
    assert_eq!(answered(200, large).await.unwrap_err().name, errors::TASK_FAILED);
    let error = Ports::default()
        .tool(entry())
        .call(call.at(Instant::now() + Duration::from_secs(10)))
        .await
        .unwrap_err();
    assert_eq!(error.name, errors::TASK_FAILED);
}

/// C2, rule 8: `timeoutMs` is what is left of the task's timeout, and the port stops at it.
#[tokio::test]
async fn the_deadline_is_the_tasks_remaining_timeout() {
    let (base, seen) = module(200, r#"{"output":{"id":"m1","status":"QUEUED"}}"#, Duration::ZERO).await;
    let call = Call::new();
    ports(base)
        .tool(entry())
        .call(call.at(Instant::now() + Duration::from_secs(7)))
        .await
        .unwrap();
    let request = seen.lock().unwrap().remove(0);
    let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let sent = body["timeoutMs"].as_u64().unwrap();
    assert!((6_000..=7_000).contains(&sent), "{sent}");
    let (slow, _) = module(200, r#"{"output":{}}"#, Duration::from_secs(30)).await;
    let started = Instant::now();
    let error = ports(slow)
        .tool(entry())
        .call(call.at(started + Duration::from_millis(300)))
        .await
        .unwrap_err();
    assert_eq!(error.name, errors::TIMEOUT);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}
