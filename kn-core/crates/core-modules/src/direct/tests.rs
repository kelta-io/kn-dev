use serde_json::json;
use uuid::Uuid;

use super::*;

fn body(attributes: &Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"data": {"type": MODULE_ACTION_CALLS, "attributes": attributes}})).unwrap()
}

fn pointer(error: &ApiError) -> Option<String> {
    error.errors()[0]
        .pointer("/source/pointer")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Kn-dev spec p5/16 C4 (3): the body's members, each refused at its pointer.
#[test]
fn parse_checks_each_member() {
    let ok = parse(
        &serde_json::to_vec(&json!({"data": {
            "type": MODULE_ACTION_CALLS,
            "attributes": {"action": "acme-assist.summarize", "parameters": {"text": "x"},
                "idempotencyKey": "k-1", "timeoutMs": 500},
            "relationships": {"record": {"data": {"type": "accounts", "id": "a1"}}},
        }}))
        .unwrap(),
        1024,
    )
    .unwrap();
    assert_eq!(ok.action, "acme-assist.summarize");
    assert_eq!(ok.idempotency_key.as_deref(), Some("k-1"));
    assert_eq!(ok.timeout_ms, Some(500));
    assert_eq!(ok.record, Some(("accounts".to_owned(), "a1".to_owned())));

    let refused = |attributes: Value, max: usize| parse(&body(&attributes), max).unwrap_err();
    let error = refused(json!({"parameters": {}}), 1024);
    assert_eq!(pointer(&error).as_deref(), Some("/data/attributes/action"));
    let error = refused(json!({"action": "a.b", "parameters": []}), 1024);
    assert_eq!(pointer(&error).as_deref(), Some("/data/attributes/parameters"));
    let error = refused(json!({"action": "a.b", "parameters": {"text": "a long text"}}), 8);
    assert_eq!(error.code(), "maxBytes");
    let error = refused(json!({"action": "a.b", "parameters": {}, "timeoutMs": 99}), 1024);
    assert_eq!(error.code(), "minValue");
    let error = refused(json!({"action": "a.b", "parameters": {}, "timeoutMs": 120_001}), 1024);
    assert_eq!(error.code(), "maxValue");
    let error = refused(
        json!({"action": "a.b", "parameters": {}, "idempotencyKey": "a b"}),
        1024,
    );
    assert_eq!(error.code(), "pattern");
    let error = refused(json!({"action": "a.b", "parameters": {}, "tenantId": "x"}), 1024);
    assert_eq!(pointer(&error).as_deref(), Some("/data/attributes/tenantId"));
    let error = parse(b"[]", 1024).unwrap_err();
    assert_eq!(error.code(), "INVALID_PAYLOAD");
    assert_eq!(
        named_action(&body(&json!({"action": "acme-assist.summarize"}))).as_deref(),
        Some("acme-assist.summarize")
    );
}

/// Kn-dev spec p5/16 C4: a key keeps the call id per install, caller and action; none is new.
#[test]
fn call_id_is_per_install_caller_and_action() {
    let (install, caller) = (Uuid::now_v7(), Uuid::now_v7());
    let one = call_id(install, caller, "acme-assist.summarize", Some("k"));
    assert_eq!(one, call_id(install, caller, "acme-assist.summarize", Some("k")));
    assert_eq!(one.get_version_num(), 5);
    assert_ne!(one, call_id(install, caller, "acme-assist.translate", Some("k")));
    assert_ne!(
        one,
        call_id(install, Uuid::now_v7(), "acme-assist.summarize", Some("k"))
    );
    assert_ne!(one, call_id(Uuid::now_v7(), caller, "acme-assist.summarize", Some("k")));
    let new = call_id(install, caller, "acme-assist.summarize", None);
    assert_eq!(new.get_version_num(), 7);
    assert_ne!(new, call_id(install, caller, "acme-assist.summarize", None));
    assert_eq!(CALL_ID_NAMESPACE.to_string(), "a72e0767-7d34-40e1-86df-b41e711ca2c1");
}

/// Kn-dev spec p5/16 C7: the settings' clamps and defaults.
#[test]
fn settings_clamp() {
    let empty = View::new(std::sync::Arc::new(kn_settings::Registry::default()), None);
    assert_eq!(max_calls_per_minute(&empty), 60);
    assert_eq!(max_calls_per_minute_per_install(&empty), 600);
}
