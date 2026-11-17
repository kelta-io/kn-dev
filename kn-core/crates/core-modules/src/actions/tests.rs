#![allow(clippy::unwrap_used)]

use http::{HeaderMap, StatusCode};
use kn_db::{SchemaName, TenantId, TenantScope};

use super::*;

fn entry() -> ModuleEntry {
    ModuleEntry {
        key: "acc-example.sync-order".to_owned(),
        owner: Some("module:acc-example".to_owned()),
        output_schema: Some(json!({
            "type": "object", "additionalProperties": false, "required": ["rows"],
            "properties": {"rows": {"type": "integer", "minimum": 0}}
        })),
        errors: vec!["Orders.NotFound".to_owned()],
        step: "Sync".to_owned(),
        attempt: 2,
        visit_id: Uuid::nil(),
        timeout_seconds: None,
        max_timeout_seconds: None,
    }
}

fn answered(status: u16, body: &str) -> Result<kn_egress::Response, CallError> {
    Ok(kn_egress::Response {
        status: StatusCode::from_u16(status).unwrap(),
        headers: HeaderMap::new(),
        body: body.as_bytes().to_vec().into(),
    })
}

fn name(result: &Result<ModuleAnswer, FlowError>) -> &str {
    result.as_ref().unwrap_err().name.as_str()
}

/// Spec p4/04 C5: every row of the answer mapping.
#[test]
fn answer_mapping() {
    let entry = entry();
    assert_eq!(
        answer(&entry, false, &answered(200, r#"{"output": {"rows": 42}}"#)),
        Ok(ModuleAnswer::Output(json!({"rows": 42})))
    );
    // A listed error is raised by its name, with the module's cause.
    let raised = answer(
        &entry,
        false,
        &answered(200, r#"{"error": {"name": "Orders.NotFound", "cause": "no A-17"}}"#),
    );
    let error = raised.unwrap_err();
    assert_eq!(
        (error.name.as_str(), error.cause.as_deref()),
        ("Orders.NotFound", Some("no A-17"))
    );

    // `202` is an async action's only.
    assert_eq!(answer(&entry, true, &answered(202, "")), Ok(ModuleAnswer::Accepted));
    assert_eq!(
        answer(&entry, true, &answered(202, "anything")),
        Ok(ModuleAnswer::Accepted)
    );
    assert_eq!(name(&answer(&entry, false, &answered(202, ""))), errors::TASK_FAILED);

    // The deadline.
    let timeout = Err(CallError::Egress(EgressError::Timeout));
    assert_eq!(name(&answer(&entry, false, &timeout)), errors::TIMEOUT);

    // An outage, catchable: no connection, TLS, a blocked destination, no token, no key, 502-504.
    for error in [
        CallError::Egress(EgressError::Unreachable),
        CallError::Egress(EgressError::Tls),
        CallError::Token,
        CallError::Signing,
    ] {
        let result = answer(&entry, false, &Err(error));
        assert_eq!(name(&result), errors::MODULE_UNAVAILABLE, "{error:?}");
    }
    for status in [502, 503, 504] {
        let result = answer(&entry, false, &answered(status, "down"));
        assert_eq!(name(&result), errors::MODULE_UNAVAILABLE, "{status}");
        assert_eq!(
            result.unwrap_err().cause.as_deref(),
            Some(format!("HTTP {status}").as_str())
        );
    }

    // Everything else is the module's failure: `States.TaskFailed`, never an outage.
    for (status, body) in [
        (400, r#"{"errors": [{"code": "BAD"}]}"#),
        (404, ""),
        (422, ""),
        (500, ""),
        (201, r#"{"output": {"rows": 1}}"#),
        (200, "not json"),
        (200, "[]"),
        (200, "{}"),
        (200, r#"{"output": {"rows": 1}, "error": {"name": "Orders.NotFound"}}"#),
        (200, r#"{"output": {"rows": 1}, "extra": true}"#),
        (200, r#"{"output": [1]}"#),
        (200, r#"{"output": {"rows": -1}}"#),
        (200, r#"{"output": {"rows": 1, "more": true}}"#),
        (200, r#"{"error": {"name": "Orders.Unlisted"}}"#),
        (200, r#"{"error": {"cause": "no name"}}"#),
        (200, r#"{"error": {"name": "States.Timeout"}}"#),
    ] {
        let result = answer(&entry, true, &answered(status, body));
        assert_eq!(name(&result), errors::TASK_FAILED, "{status} {body}");
    }
    for error in [
        CallError::Egress(EgressError::TooLarge),
        CallError::Egress(EgressError::Protocol),
        CallError::Invalid,
    ] {
        assert_eq!(
            name(&answer(&entry, false, &Err(error))),
            errors::TASK_FAILED,
            "{error:?}"
        );
    }
    // A cause never holds the module's body.
    let failed = answer(&entry, false, &answered(400, "secret-body")).unwrap_err();
    assert_eq!(failed.cause.as_deref(), Some("HTTP 400"));
}

fn action(timeout_ms: u64, max_duration: Option<u64>) -> Action {
    Action {
        key: "sync-order".to_owned(),
        runtime: "http".to_owned(),
        timeout_ms,
        max_duration_seconds: max_duration,
        permission: None,
    }
}

/// Spec p4/04 C4, C10, C13: the task's timeout bounds the call and the wait together.
#[test]
fn the_deadline_is_the_least_of_action_and_task() {
    let action = action(30_000, None);
    assert_eq!(deadline(&action, Duration::from_secs(60)), Duration::from_secs(30));
    assert_eq!(deadline(&action, Duration::from_secs(10)), Duration::from_secs(10));
    assert_eq!(deadline(&action, Duration::ZERO), Duration::from_millis(1));

    let day = Duration::from_secs(86_400);
    assert_eq!(
        task_duration(3600, Duration::from_secs(7200), day),
        Duration::from_secs(3600)
    );
    assert_eq!(
        task_duration(3600, Duration::from_secs(600), day),
        Duration::from_secs(600)
    );
    assert_eq!(task_duration(604_800, Duration::from_secs(1_000_000), day), day);
    assert_eq!(task_duration(3600, Duration::ZERO, day), Duration::from_secs(1));
}

/// Spec p4/04 C4, Annex A.
#[test]
fn the_body_matches_action_call_v1() {
    let scope = TenantScope::new(
        TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        SchemaName::parse("tenant_actions").unwrap(),
    );
    let record = json!({"type": "orders", "id": "0193f59f-7000-7000-8000-000000000001", "attributes": {"total": 5}});
    let parameters = json!({"orderId": "A-17"});
    let call = ToolCall {
        tenant: &scope,
        run_id: Uuid::now_v7(),
        step_id: Uuid::now_v7(),
        call_id: Uuid::now_v7(),
        flow_id: Some(Uuid::now_v7()),
        record: Some(&record),
        deadline: tokio::time::Instant::now(),
        root_run_id: Uuid::now_v7(),
        actor: None,
        actor_via: None,
        parameters: &parameters,
        written: None,
    };
    let settings = json!({"region": "eu"});
    let sent = body(
        &entry(),
        &action(30_000, None),
        &call,
        &settings,
        Duration::from_millis(1500),
        None,
    );
    let keys: Vec<&str> = sent.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "callId",
            "visitId",
            "action",
            "runId",
            "flowId",
            "step",
            "attempt",
            "record",
            "parameters",
            "settings",
            "timeoutMs"
        ]
    );
    assert_eq!(sent["callId"], json!(call.call_id));
    assert_eq!(sent["visitId"], json!(entry().visit_id));
    assert_eq!(sent["action"], json!("sync-order"));
    assert_eq!(sent["step"], json!("Sync"));
    assert_eq!(sent["attempt"], json!(2));
    // The record is its identifier, never its attributes; the tenant and the install are the
    // assertion's, never the body's.
    assert_eq!(
        sent["record"],
        json!({"type": "orders", "id": "0193f59f-7000-7000-8000-000000000001"})
    );
    assert_eq!(sent["parameters"], parameters);
    assert_eq!(sent["settings"], settings);
    assert_eq!(sent["timeoutMs"], json!(1500));
    assert!(
        sent.get("task").is_none(),
        "`task` is present exactly when the action is async"
    );
    assert!(sent.get("tenantId").is_none());

    let no_record = ToolCall { record: None, ..call };
    let sent = body(
        &entry(),
        &action(30_000, None),
        &no_record,
        &settings,
        Duration::from_millis(1),
        None,
    );
    assert_eq!(sent["record"], Value::Null);
    // An async action's body names its task.
    let task = module_tasks::Task {
        id: Uuid::now_v7(),
        tenant_module_id: Uuid::now_v7(),
        action: "sync-order".to_owned(),
        run_id: no_record.run_id,
        step_id: no_record.step_id,
        call_id: no_record.call_id,
        status: module_tasks::PENDING.to_owned(),
        output: None,
        error: None,
        expires_at: 1_800_000_000_000_000,
        expired: false,
        last_heartbeat_at: None,
        created_at: 0,
        completed_at: None,
    };
    let sent = body(
        &entry(),
        &action(30_000, Some(3600)),
        &no_record,
        &settings,
        Duration::from_millis(1),
        Some(&task),
    );
    assert_eq!(sent["task"]["id"], json!(task.id));
    assert_eq!(sent["task"]["expiresAt"], json!(task.expires().to_string()));
}

#[test]
fn the_caller_source_follows_the_runs_actor() {
    assert_eq!(caller_source(Some("CALLER")), "initiator");
    assert_eq!(caller_source(Some("RUN_AS")), "run_as");
    assert_eq!(caller_source(Some("WRITER")), "owner");
    assert_eq!(caller_source(Some("ORIGINAL")), "initiator");
    assert_eq!(caller_source(None), "initiator");
}

#[test]
fn limits_are_read_within_their_ranges() {
    // The defaults, with no setting loaded.
    let schema = json!({"type": "object"});
    assert_eq!(output_problem(Some(&schema), &json!({"a": 1})), None);
    assert_eq!(output_problem(None, &json!({"a": 1})), None);
    assert_eq!(output_problem(Some(&Value::Null), &json!({"a": 1})), None);
    let strict = json!({"type": "object", "required": ["rows"]});
    assert_eq!(
        output_problem(Some(&strict), &json!({})).map(|(code, _)| code),
        Some("required")
    );
}

/// Kn-dev spec p4/04 C2: absent bounds take the action's; a written one never passes them.
#[test]
fn absent_timeouts_take_the_actions_bounds() {
    let with = |timeout, max| ModuleEntry {
        timeout_seconds: timeout,
        max_timeout_seconds: max,
        ..entry()
    };
    let async_action = action(5000, Some(600));
    assert_eq!(task_seconds(&with(None, None), &async_action), 600);
    assert_eq!(task_seconds(&with(None, Some(120)), &async_action), 120);
    assert_eq!(task_seconds(&with(Some(30), None), &async_action), 30);
    assert_eq!(task_seconds(&with(Some(900), None), &async_action), 600);
    assert_eq!(task_seconds(&with(None, Some(900)), &async_action), 600);
    let sync_action = action(90_500, None);
    assert_eq!(task_seconds(&with(None, None), &sync_action), 91);
    assert_eq!(task_seconds(&with(Some(10), Some(20)), &sync_action), 10);
}
