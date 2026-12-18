use serde_json::json;

use super::*;

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        other => panic!("not an object: {other}"),
    }
}

/// Spec p10/16 R3: an api-backed connector's operations are the `apis` item's: its input and
/// output schemas are the derived tool's, and the connector's settings add what p6/10 lacks.
#[test]
fn an_api_operation_takes_the_items_schemas_and_the_connectors_additions() {
    let operation = json!({"key": "start", "method": "POST", "path": "/checks", "idempotencyKey": true,
        "body": {"type": "object", "properties": {"name": {"type": "string", "x-kn-classification": "pii"}}}});
    let extra =
        json!({"reference": "/id", "awaitsCallback": true, "record": {"request": ["/body/name"], "response": []}});
    let op = api_operation("vendor", &operation, Some(&extra));
    assert_eq!(op.key, "start");
    assert_eq!(op.reference.as_deref(), Some("/id"));
    assert!(op.awaits_callback && op.repeat_safe());
    assert_eq!(
        op.input_schema["properties"]["body"]["properties"]["name"]["x-kn-classification"],
        "pii"
    );
    // The classification reaches the allowlist check (R17): pii needs allowPii.
    let connector = parse(&record(json!({"name": "screening", "kind": "api", "api": "vendor"}))).unwrap();
    let violations = connector.check(&[op], &Bounds::default());
    assert_eq!(violations[0].code, "recordClassified");
}

/// Spec p10/16 R13 and R35: resolving an API operation keeps connector-specific settings.
#[test]
fn api_connectors_keep_operation_timeout_and_double() {
    let connector = parse(&record(json!({
        "name": "vendor", "kind": "api", "api": "vendor", "mode": "double",
        "operationSettings": {"accept": {"timeoutSeconds": 1, "double": {
            "default": {"status": 200, "body": {"reference": "sample"}}
        }}}
    })))
    .unwrap();
    let items = [json!({"key": "accept", "method": "POST", "path": "/accept", "timeoutSeconds": 3})];
    let resolved = resolve_api_operations(&connector, "vendor", &items);
    assert_eq!(resolved[0].timeout_seconds, Some(1));
    let answer = resolved[0].double.as_ref().unwrap().answer(&json!({})).unwrap();
    assert_eq!(answer.body, json!({"reference": "sample"}));
}

/// R1: a record parses; a wrong shape is refused with the parser's words, never a value.
#[test]
fn parse_reads_the_item() {
    let c = parse(&record(
        json!({"name": "s", "kind": "module", "module": "acme", "port": "acme.connector",
        "enabled": false, "retry": null, "operations": [{"key": "call"}]}),
    ))
    .unwrap();
    assert_eq!(c.kind, Some(Kind::Module));
    assert_eq!(c.operations.len(), 1);
    assert!(parse(&record(json!({"name": "s", "kind": "other"}))).is_err());
}

/// R25: the key of a derived tool.
#[test]
fn tool_keys() {
    assert_eq!(tool_key("screening", "start"), "connector.screening.start");
    assert_eq!(settings_by_key(&Connector::default()).len(), 0);
}

/// Spec p10/16 R25: each operation is one derived `flow-tools` row of the engine's
/// `connector-operation` kind, named `connector.<c>.<op>`, naming its connector and operation.
#[test]
fn an_operation_derives_one_connector_operation_tool() {
    let operation = Operation {
        key: "start".into(),
        idempotent: true,
        ..Operation::default()
    };
    let rows = derived_tools("vendor", &[operation, Operation::default()]);
    assert_eq!(rows.len(), 1, "an operation without a key derives nothing");
    let row = &rows["connector.vendor.start"];
    assert_eq!(row["kind"], "connector-operation");
    assert_eq!(row["connector"], "vendor");
    assert_eq!(row["operation"], "start");
    assert_eq!(row["idempotent"], true);
    assert!(
        row["outputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("requestId"))
    );
}

/// Spec p10/16 R25: both derived kinds are platform-owned; a hand-written kind is not.
#[test]
fn both_derived_kinds_are_derived() {
    assert!(crate::flows::is_derived(Some("api-operation")));
    assert!(crate::flows::is_derived(Some("connector-operation")));
    assert!(!crate::flows::is_derived(Some("module-action")));
}
