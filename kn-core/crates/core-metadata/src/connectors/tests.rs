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
