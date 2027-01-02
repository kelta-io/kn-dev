#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::{Context, FLOW_LIMIT_EXCEEDED, FLOW_NOT_RUNNABLE, Limits, Tool, not_runnable, tool_keys, validate};

/// The context of kn-protocol's corpus.
fn corpus_context(corpus: &Value) -> Context {
    let context = &corpus["context"];
    let mut out = Context::new(context["triggerType"].as_str());
    let limits = &context["limits"];
    out.limits = Limits {
        max_states: limits["maxStates"].as_u64().unwrap(),
        max_bytes: limits["maxBytes"].as_u64().unwrap(),
        max_depth: limits["maxDepth"].as_u64().unwrap(),
        max_retry: limits["maxRetry"].as_u64().unwrap(),
        max_wait_seconds: limits["maxWaitSeconds"].as_u64().unwrap(),
    };
    out.unavailable_state_types = context["unavailableStateTypes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_owned())
        .collect();
    out.signals = context["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect();
    for tool in context["tools"].as_array().unwrap() {
        out.tools.insert(
            tool["key"].as_str().unwrap().to_owned(),
            Tool {
                kind: tool["kind"].as_str().unwrap().to_owned(),
                input_schema: tool.get("inputSchema").cloned(),
                trigger_types: tool["triggerTypes"]
                    .as_array()
                    .map(|t| t.iter().map(|t| t.as_str().unwrap().to_owned()).collect())
                    .unwrap_or_default(),
                max_timeout_seconds: tool.get("maxTimeoutSeconds").and_then(Value::as_u64),
            },
        );
    }
    out
}

/// Spec p3/02 C1: every case of kn-protocol's `flow-corpus.v1.json` answers exactly its errors.
#[test]
fn definition_schema_vectors() {
    let corpus: Value = serde_json::from_str(include_str!("../../../../schemas/flows/flow-corpus.v1.json")).unwrap();
    let context = corpus_context(&corpus);
    let mut failures = Vec::new();
    for case in corpus["cases"].as_array().unwrap() {
        let expected: BTreeSet<(String, String)> = case["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["code"].as_str().unwrap().to_owned(),
                    e["pointer"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let got: BTreeSet<(String, String)> = validate(&case["definition"], &context)
            .into_iter()
            .map(|p| (p.code.to_owned(), p.pointer))
            .collect();
        if got != expected {
            failures.push(format!("{}: expected {expected:?}, got {got:?}", case["name"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn echo() -> Tool {
    Tool {
        kind: "core".into(),
        input_schema: Some(json!({
            "type": "object", "required": ["to"], "additionalProperties": false,
            "properties": {"to": {"type": "string", "format": "email"}, "cc": {"type": "array", "items": {"type": "string"}, "maxItems": 2}}
        })),
        trigger_types: Vec::new(),
        max_timeout_seconds: None,
    }
}

fn task(parameters: Value) -> Value {
    json!({"startAt": "T", "states": {"T": {"type": "task", "tool": "test.mail", "parameters": parameters, "end": true}}})
}

/// Spec p3/02 C3: literal parameters are checked against the tool's input schema, each problem
/// with its constraint code; a dynamic value waits for the run.
#[test]
fn tool_parameters_checked_against_input_schema() {
    let mut context = Context::new(Some("manual"));
    context.tools.insert("test.mail".into(), echo());
    let ok = validate(&task(json!({"to.$": "$.input.email", "cc": ["a", "b"]})), &context);
    assert!(ok.is_empty(), "{ok:?}");
    let bad = validate(&task(json!({"to": "not-an-email", "cc": ["a", "b", "c"]})), &context);
    let found: Vec<(&str, &str, &str)> = bad
        .iter()
        .map(|p| (p.code, p.pointer.as_str(), p.meta["constraint"].as_str().unwrap()))
        .collect();
    assert_eq!(
        found,
        vec![
            ("FLOW_PARAMETERS_INVALID", "/states/T/parameters/cc", "maxItems"),
            ("FLOW_PARAMETERS_INVALID", "/states/T/parameters/to", "format"),
        ]
    );
    let missing = validate(&task(json!({"cc": [{"x.$": "$.a"}]})), &context);
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert_eq!(missing[0].pointer, "/states/T/parameters");
    assert_eq!(missing[0].meta["constraint"], json!("required"));
}

/// Spec p3/02 C2, C3: `.$` members may sit at any depth of `parameters`; an object literal that
/// holds one is checked member by member against its property's schema, and every nested query
/// is checked as a query.
#[test]
fn dynamic_members_at_any_depth() {
    let mut context = Context::new(Some("manual"));
    context.tools.insert(
        "test.update".into(),
        Tool {
            kind: "core".into(),
            input_schema: Some(json!({
                "type": "object", "required": ["attributes"],
                "properties": {"attributes": {
                    "type": "object", "required": ["amount"], "additionalProperties": false,
                    "properties": {"amount": {"type": "number"}, "note": {"type": "string", "maxLength": 3}}
                }}
            })),
            trigger_types: Vec::new(),
            max_timeout_seconds: None,
        },
    );
    let task = |parameters: Value| json!({"startAt": "T", "states": {"T": {"type": "task", "tool": "test.update", "parameters": parameters, "end": true}}});
    let ok = validate(
        &task(json!({"attributes": {"amount.$": "$.input.amount", "note": "ok"}})),
        &context,
    );
    assert!(ok.is_empty(), "{ok:?}");
    let bad = validate(
        &task(json!({"attributes": {"amount.$": "$.input[", "note": "long", "extra": 1}})),
        &context,
    );
    let found: BTreeSet<(&str, &str)> = bad.iter().map(|p| (p.code, p.pointer.as_str())).collect();
    assert_eq!(
        found,
        BTreeSet::from([
            ("FLOW_PATH_INVALID", "/states/T/parameters/attributes/amount.$"),
            ("FLOW_PARAMETERS_INVALID", "/states/T/parameters/attributes/note"),
            ("FLOW_PARAMETERS_INVALID", "/states/T/parameters/attributes/extra"),
        ])
    );
    let missing = validate(&task(json!({"attributes": {"note.$": "$.input.note"}})), &context);
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert_eq!(missing[0].pointer, "/states/T/parameters/attributes");
    assert_eq!(missing[0].meta["constraint"], json!("required"));
}

/// Spec p3/02 C12: the byte limit is the only answer past it; depth stops the walk at the
/// machine past the limit; the state limit counts every machine.
#[test]
fn depth_and_size_limits() {
    let mut context = Context::new(Some("manual"));
    let big =
        json!({"startAt": "P", "states": {"P": {"type": "pass", "result": "x".repeat(300), "end": true, "bad": 1}}});
    context.limits.max_bytes = 200;
    let problems = validate(&big, &context);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].code, FLOW_LIMIT_EXCEEDED);
    assert_eq!(problems[0].meta["setting"], json!("flows.definition.max-bytes"));
    assert_eq!(problems[0].meta["limit"], json!(200));

    context.limits = Limits::default();
    context.limits.max_states = 2;
    let nested = json!({"startAt": "P", "states": {"P": {"type": "parallel", "branches": [
        {"startAt": "A", "states": {"A": {"type": "pass", "next": "B"}, "B": {"type": "succeed"}}}
    ], "end": true}}});
    let problems = validate(&nested, &context);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(
        (problems[0].pointer.as_str(), problems[0].meta["setting"].as_str()),
        ("", Some("flows.definition.max-states"))
    );

    context.limits = Limits::default();
    context.limits.max_depth = 0;
    let problems = validate(&nested, &context);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].pointer, "/states/P/branches/0");
    assert_eq!(problems[0].meta["setting"], json!("flows.definition.max-depth"));
}

/// Spec p3/02 C7; kn-dev spec p8/42 C5: a tool of a kind no engine runs is not runnable, and the
/// reserved kind `script` is gone. Tool keys are found at any depth.
#[test]
fn the_script_kind_is_gone() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../../schemas/catalogs/flow-tools.v1.schema.json")).unwrap();
    let kinds = schema["properties"]["kind"]["enum"].as_array().unwrap();
    assert!(!kinds.contains(&json!("script")));
    for kind in kinds {
        assert!(crate::AVAILABLE_TOOL_KINDS.contains(&kind.as_str().unwrap()), "{kind}");
    }
    let mut context = Context::new(Some("manual"));
    for (key, kind) in [("tenant.notify-owner", "flow"), ("test.script", "script")] {
        context.tools.insert(
            key.into(),
            Tool {
                kind: kind.into(),
                ..Tool::default()
            },
        );
    }
    let definition = json!({"startAt": "P", "states": {"P": {"type": "parallel", "branches": [
        {"startAt": "S", "states": {"S": {"type": "task", "tool": "tenant.notify-owner", "next": "X"},
            "X": {"type": "task", "tool": "test.script", "end": true}}}
    ], "end": true}}});
    assert_eq!(
        tool_keys(&definition),
        BTreeSet::from(["tenant.notify-owner".to_owned(), "test.script".to_owned()])
    );
    let problems = not_runnable(&definition, &context);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].code, FLOW_NOT_RUNNABLE);
    assert_eq!(problems[0].pointer, "/states/P/branches/0/states/X/tool");
}

fn script_row() -> Value {
    let rows: Value =
        serde_json::from_str(include_str!("../../../../metadata/system/records/flow-tools.json")).unwrap();
    let rows = rows["records"].as_array().unwrap();
    rows.iter()
        .find(|row| row["key"] == crate::scripts::KEY)
        .unwrap()
        .clone()
}

/// Kn-dev spec p8/42 R1: the seeded row carries the contract's schemas and R16's error names.
#[test]
fn script_run_row_equals_its_contract() {
    let contract: Value = serde_json::from_str(include_str!(
        "../../../../schemas/flows/tools/script.run.v1.schema.json"
    ))
    .unwrap();
    let row = script_row();
    assert_eq!(row["inputSchema"], contract["$defs"]["input"]);
    assert_eq!(row["outputSchema"], contract["$defs"]["output"]);
    assert_eq!(row["inputSchema"]["properties"]["source"]["x-kn-literal"], true);
    assert_eq!(
        row["errors"],
        json!([
            "Script.Failed",
            "Script.InvalidResult",
            "Script.LimitExceeded",
            "Script.Disabled"
        ])
    );
    assert_eq!((&row["kind"], &row["idempotent"]), (&json!("core"), &json!(true)));
    assert_eq!(
        (&row["timeoutSeconds"], &row["maxTimeoutSeconds"]),
        (&json!(15), &json!(30))
    );
}

/// Kn-dev spec p8/42 R3: a literal parameter takes no path, in it, above it or below it.
#[test]
fn a_literal_property_refuses_a_path_at_any_depth() {
    let constraints = |parameters: Value, schema: &Value| -> Vec<(String, String)> {
        crate::parameters::check(parameters.as_object().unwrap(), schema, "/p")
            .into_iter()
            .map(|p| (p.pointer, p.meta["constraint"].as_str().unwrap().to_owned()))
            .collect()
    };
    let script = &script_row()["inputSchema"];
    assert_eq!(constraints(json!({"source": "x", "input.$": "$"}), script), []);
    assert_eq!(
        constraints(json!({"source": "x", "input": {"a.$": "$.input"}}), script),
        []
    );
    let only = |at: &str| vec![(at.to_owned(), "literalOnly".to_owned())];
    assert_eq!(
        constraints(json!({"source.$": "$.input.code", "input": 1}), script),
        only("/p/source.$")
    );
    assert_eq!(
        constraints(json!({"source": {"a.$": "$"}, "input": 1}), script),
        only("/p/source")
    );
    let code = json!({"type": "object", "properties": {"code": {"type": "string", "x-kn-literal": true}, "n": {}}});
    let nested = json!({"type": "object", "properties": {
        "one": code.clone(), "many": {"type": "array", "items": code}}});
    assert_eq!(constraints(json!({"one.$": "$"}), &nested), only("/p/one.$"));
    assert_eq!(
        constraints(json!({"one": {"code.$": "$"}}), &nested),
        only("/p/one/code.$")
    );
    assert_eq!(constraints(json!({"one": {"code": "x", "n.$": "$"}}), &nested), []);
    assert_eq!(constraints(json!({"many.$": "$"}), &nested), only("/p/many.$"));
    assert_eq!(
        constraints(json!({"many": [{"code": "x"}, {"code.$": "$"}]}), &nested),
        only("/p/many/1/code.$")
    );
}

/// Kn-dev spec p8/42 R4, R20: every script of a definition is found, and its bytes are counted.
#[test]
fn source_size_is_the_setting() {
    let step = |source: &str| json!({"type": "task", "tool": "script.run", "parameters": {"source": source, "input": 1}, "end": true});
    let definition = json!({"startAt": "P", "states": {
        "P": {"type": "parallel", "branches": [{"startAt": "A", "states": {"A": step("one")}}], "next": "M"},
        "M": {"type": "map", "iterator": {"startAt": "B", "states": {"B": step("two")}}, "end": true}}});
    let found = crate::scripts::sources(&definition);
    assert_eq!(
        found,
        [
            (
                "/states/P/branches/0/states/A/parameters/source".to_owned(),
                "one".to_owned()
            ),
            (
                "/states/M/iterator/states/B/parameters/source".to_owned(),
                "two".to_owned()
            )
        ]
    );
    assert_eq!(crate::scripts::too_long("/s", "éé", 4), None);
    let long = crate::scripts::too_long("/s", "ééx", 4).unwrap();
    assert_eq!(
        (long.code, long.pointer.as_str()),
        (crate::FLOW_PARAMETERS_INVALID, "/s")
    );
    assert_eq!(
        json!(long.meta),
        json!({"constraint": "maxBytes", "limit": 4, "setting": "wasm.script.max-source-bytes"})
    );
}

/// Spec p3/08 C7: a signal wait names a signal the flow declares, in the definition, a parallel
/// branch or a map iterator; removing a declaration a wait still names refuses the save.
#[test]
fn signal_names_are_declared() {
    let wait = json!({"type": "wait", "signal": {"name": "go"}, "end": true});
    let definition = json!({"startAt": "P", "states": {
        "P": {"type": "parallel", "branches": [{"startAt": "W", "states": {"W": wait}}], "next": "M"},
        "M": {"type": "map", "iterator": {"startAt": "W", "states": {"W": wait}}, "next": "W"},
        "W": wait,
    }});
    let mut context = Context::new(Some("manual"));
    context.signals.insert("go".into());
    assert_eq!(validate(&definition, &context), Vec::new());
    context.signals.clear();
    context.signals.insert("other".into());
    let pointers: Vec<(String, &str)> = validate(&definition, &context)
        .into_iter()
        .map(|p| (p.pointer, p.code))
        .collect();
    assert_eq!(
        pointers,
        vec![
            (
                "/states/M/iterator/states/W/signal/name".to_owned(),
                crate::FLOW_SIGNAL_UNDECLARED
            ),
            (
                "/states/P/branches/0/states/W/signal/name".to_owned(),
                crate::FLOW_SIGNAL_UNDECLARED
            ),
            ("/states/W/signal/name".to_owned(), crate::FLOW_SIGNAL_UNDECLARED),
        ]
    );
}
