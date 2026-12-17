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
        direct: false,
        pure_call: false,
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
        context: None,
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
            "direct",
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
    assert_eq!(sent["direct"], json!(false));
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

/// The kn-protocol `action-call.v1` schema, read in place.
fn action_call_schema() -> jsonschema::Validator {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/modules/action-call.v1.schema.json");
    let mut schema: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    // The one reference into another file, the manifest's `key` pattern, is not under test here.
    schema["properties"]["action"] = json!({"type": "string"});
    jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(&schema)
        .unwrap()
}

/// Kn-dev spec p5/16 C2: a direct call's body has no run, flow or step, is `direct: true` with
/// attempt 1 and no task, and both a flow's and a direct body pass kn-protocol `action-call.v1`;
/// on a delegated call the assertion's caller names the acting install (`via`).
#[test]
fn direct_body_matches_action_call_v1() {
    let schema = action_call_schema();
    let call_id = Uuid::now_v7();
    let parameters = json!({"orderId": "A-17"});
    let sent = direct_body(
        call_id,
        &action(30_000, None),
        Some(("orders", "0193f59f-7000-7000-8000-000000000001")),
        &parameters,
        &json!({}),
        Duration::from_millis(1500),
    );
    let keys: Vec<&str> = sent.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "callId",
            "visitId",
            "action",
            "direct",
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
    assert_eq!(sent["direct"], json!(true));
    assert_eq!(
        (&sent["runId"], &sent["flowId"], &sent["step"]),
        (&Value::Null, &Value::Null, &Value::Null)
    );
    assert_eq!(sent["attempt"], json!(1));
    assert_eq!(sent["visitId"], json!(call_id));
    assert!(sent.get("task").is_none());
    let errors: Vec<String> = schema.iter_errors(&sent).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
    let without_record = direct_body(
        call_id,
        &action(30_000, None),
        None,
        &parameters,
        &json!({}),
        Duration::from_millis(1),
    );
    assert_eq!(without_record["record"], Value::Null);
    assert!(schema.is_valid(&without_record));
    // A direct body that named a run would not pass.
    let mut wrong = sent.clone();
    wrong["runId"] = json!(Uuid::now_v7());
    assert!(!schema.is_valid(&wrong));

    // The flow's body passes too, as `direct: false`.
    let scope = TenantScope::new(
        TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        SchemaName::parse("tenant_actions").unwrap(),
    );
    let call = ToolCall {
        tenant: &scope,
        run_id: Uuid::now_v7(),
        step_id: Uuid::now_v7(),
        call_id: Uuid::now_v7(),
        flow_id: Some(Uuid::now_v7()),
        record: None,
        deadline: tokio::time::Instant::now(),
        root_run_id: Uuid::now_v7(),
        actor: None,
        actor_via: None,
        parameters: &parameters,
        written: None,
        context: None,
    };
    let mut entry = entry();
    entry.visit_id = Uuid::now_v7();
    let flow = body(
        &entry,
        &action(30_000, None),
        &call,
        &json!({}),
        Duration::from_millis(1500),
        None,
    );
    let errors: Vec<String> = schema.iter_errors(&flow).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");

    // The delegated caller's `via`.
    let principal = Uuid::now_v7();
    let caller = crate::direct::caller_claim(Uuid::now_v7(), "INTERNAL", Some(principal));
    assert_eq!(
        serde_json::to_value(&caller).unwrap()["via"],
        json!({"type": "module", "userId": principal.to_string()})
    );
    let own = crate::direct::caller_claim(Uuid::now_v7(), "INTERNAL", None);
    assert!(serde_json::to_value(&own).unwrap().get("via").is_none());
    assert!(own.source.is_none());
}

/// Kn-dev spec p5/16 C5: every row of the direct call's answer mapping.
#[test]
fn direct_answer_mapping() {
    let entry = entry();
    assert_eq!(
        direct_answer(&entry, &answered(200, r#"{"output": {"rows": 42}}"#)),
        Ok(DirectOutcome::Output(json!({"rows": 42})))
    );
    assert_eq!(
        direct_answer(
            &entry,
            &answered(200, r#"{"error": {"name": "Orders.NotFound", "cause": "no A-17"}}"#)
        ),
        Ok(DirectOutcome::Error {
            name: "Orders.NotFound".into(),
            cause: Some("no A-17".into())
        })
    );
    assert_eq!(
        direct_answer(&entry, &answered(200, r#"{"error": {"name": "Orders.NotFound"}}"#)),
        Ok(DirectOutcome::Error {
            name: "Orders.NotFound".into(),
            cause: None
        })
    );
    let invalid = |reason| DirectFailure::Invalid {
        status: None,
        reason: Some(reason),
    };
    // The deadline, the module unreachable, the module's outage statuses.
    assert_eq!(
        direct_answer(&entry, &Err(CallError::Egress(EgressError::Timeout))),
        Err(DirectFailure::Timeout)
    );
    for error in [
        CallError::Egress(EgressError::Unreachable),
        CallError::Token,
        CallError::Signing,
        CallError::Invalid,
    ] {
        assert_eq!(
            direct_answer(&entry, &Err(error)),
            Err(DirectFailure::Unavailable("unreachable")),
            "{error:?}"
        );
    }
    for status in [502, 503, 504] {
        assert_eq!(
            direct_answer(&entry, &answered(status, "")),
            Err(DirectFailure::Unavailable("module-status"))
        );
    }
    // Every other status, by its status.
    for status in [201, 204, 400, 404, 409, 500] {
        assert_eq!(
            direct_answer(&entry, &answered(status, r#"{"output": {}}"#)),
            Err(DirectFailure::Invalid {
                status: Some(status),
                reason: None
            })
        );
    }
    // A `202`, a body of neither shape, an output outside the schema, an unlisted error name, an
    // answer past the cap.
    assert_eq!(direct_answer(&entry, &answered(202, "")), Err(invalid("accepted")));
    for body in [
        "not json",
        "[]",
        r#"{"output": {"rows": 1}, "error": {"name": "Orders.NotFound"}}"#,
        r#"{"output": 1}"#,
        r#"{"output": {"rows": 1}, "extra": true}"#,
        r#"{"error": {"cause": "no name"}}"#,
        "{}",
    ] {
        assert_eq!(
            direct_answer(&entry, &answered(200, body)),
            Err(invalid("shape")),
            "{body}"
        );
    }
    assert_eq!(
        direct_answer(&entry, &answered(200, r#"{"output": {"rows": -1}}"#)),
        Err(invalid("output"))
    );
    assert_eq!(
        direct_answer(&entry, &answered(200, r#"{"error": {"name": "Orders.Other"}}"#)),
        Err(invalid("error-name"))
    );
    assert_eq!(
        direct_answer(&entry, &Err(CallError::Egress(EgressError::TooLarge))),
        Err(invalid("too-large"))
    );
    // A cause or body is never part of a failure.
    let failure = direct_answer(&entry, &answered(400, "secret-body")).unwrap_err();
    assert!(!format!("{failure:?}").contains("secret"));
}
