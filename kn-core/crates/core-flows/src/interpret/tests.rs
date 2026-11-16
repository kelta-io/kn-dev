use serde_json::json;

use super::*;

fn limits() -> Limits {
    Limits::default()
}

#[test]
fn pass_writes_its_result_at_the_result_path() {
    let raw = json!({"input": {"amount": 1500}});
    let state =
        json!({"type": "pass", "parameters": {"big.$": "$.input.amount"}, "resultPath": "$.check", "next": "N"});
    assert_eq!(
        execute(&state, &raw, &limits()),
        Action::Next {
            next: "N".into(),
            state: json!({"input": {"amount": 1500}, "check": {"big": 1500}})
        }
    );
    let state = json!({"type": "pass", "result": {"x": 1}, "resultPath": null, "end": true});
    assert_eq!(execute(&state, &raw, &limits()), Action::End { output: raw.clone() });
    let state = json!({"type": "pass", "end": true});
    assert_eq!(execute(&state, &raw, &limits()), Action::End { output: raw.clone() });
}

/// C7: a singular query that selects nothing fails the step; nothing becomes `""`.
#[test]
fn a_missing_path_is_path_not_found() {
    let raw = json!({"input": {}});
    let state = json!({"type": "pass", "parameters": {"x.$": "$.input.missing"}, "end": true});
    let Action::Error(error) = execute(&state, &raw, &limits()) else {
        panic!("expected an error");
    };
    assert_eq!(error.name, errors::PATH_NOT_FOUND);
    let state = json!({"type": "pass", "inputPath": "$.nope", "end": true});
    assert!(matches!(execute(&state, &raw, &limits()), Action::Error(e) if e.name == errors::PATH_NOT_FOUND));
    // A non-singular query selects a list, possibly empty.
    let state = json!({"type": "pass", "parameters": {"x.$": "$.input.*"}, "end": true});
    assert_eq!(
        execute(&state, &raw, &limits()),
        Action::End {
            output: json!({"x": []})
        }
    );
}

#[test]
fn a_bracket_result_path_writes_and_creates_members() {
    let raw = json!({"input": {}});
    let state = json!({"type": "pass", "result": "v", "resultPath": "$['out']['deep key']", "end": true});
    assert_eq!(
        execute(&state, &raw, &limits()),
        Action::End {
            output: json!({"input": {}, "out": {"deep key": "v"}})
        }
    );
}

#[test]
fn a_task_resolves_its_parameters_and_completes_with_the_selected_result() {
    let raw = json!({"input": {"to": "a@example.com"}});
    let state = json!({"type": "task", "tool": "t", "parameters": {"to.$": "$.input.to", "n": [1, {"k.$": "$.input.to"}]},
        "resultSelector": {"id.$": "$.messageId"}, "resultPath": "$.sent", "outputPath": "$.sent", "next": "N"});
    assert_eq!(
        execute(&state, &raw, &limits()),
        Action::Call {
            tool: "t".into(),
            parameters: json!({"to": "a@example.com", "n": [1, {"k": "a@example.com"}]})
        }
    );
    assert_eq!(
        complete(&state, &raw, json!({"messageId": "m1", "other": 2}), &limits()),
        Action::Next {
            next: "N".into(),
            state: json!({"id": "m1"})
        }
    );
}

#[test]
fn choice_rules_compare_and_combine() {
    let input = json!({"input": {"amount": 1500, "tag": "inv-42", "list": "b", "nothing": null}});
    let rule = |r: serde_json::Value| holds(&r, &input);
    assert!(rule(
        json!({"variable": "$.input.amount", "operator": "gt", "value": 1000})
    ));
    assert!(rule(
        json!({"variable": "$.input.amount", "operator": "eq", "value": 1500.0})
    ));
    assert!(!rule(
        json!({"variable": "$.input.amount", "operator": "lt", "value": 1000})
    ));
    assert!(rule(
        json!({"variable": "$.input.tag", "operator": "matches", "value": "inv-*"})
    ));
    assert!(!rule(
        json!({"variable": "$.input.tag", "operator": "matches", "value": "inv-?"})
    ));
    assert!(rule(
        json!({"variable": "$.input.list", "operator": "in", "value": ["a", "b"]})
    ));
    assert!(rule(
        json!({"variable": "$.input.missing", "operator": "isPresent", "value": false})
    ));
    assert!(
        !rule(json!({"variable": "$.input.missing", "operator": "ne", "value": 1})),
        "missing is false"
    );
    assert!(rule(
        json!({"variable": "$.input.nothing", "operator": "isNull", "value": true})
    ));
    assert!(rule(json!({"and": [
        {"variable": "$.input.amount", "operator": "ge", "valuePath": "$.input.amount"},
        {"not": {"variable": "$.input.tag", "operator": "eq", "value": "x"}}
    ]})));
    assert!(!rule(json!({"or": []})));
}

#[test]
fn a_choice_without_a_match_or_default_raises() {
    let raw = json!({"input": {"amount": 5}});
    let state = json!({"type": "choice", "choices": [
        {"variable": "$.input.amount", "operator": "gt", "value": 10, "next": "Big"}
    ]});
    assert!(matches!(execute(&state, &raw, &limits()), Action::Error(e) if e.name == errors::NO_CHOICE_MATCHED));
    let mut with_default = state.clone();
    with_default["default"] = json!("Small");
    assert_eq!(
        execute(&with_default, &raw, &limits()),
        Action::Next {
            next: "Small".into(),
            state: raw.clone()
        }
    );
}

#[test]
fn glob_escapes_and_backtracks() {
    assert!(glob("*", ""));
    assert!(glob("a*b*c", "aXbYbZc"));
    assert!(glob("a\\*", "a*"));
    assert!(!glob("a\\*", "ab"));
    assert!(glob("??", "日本"));
    assert!(!glob("a*c", "abd"));
}

#[test]
fn fail_names_its_error() {
    let state = json!({"type": "fail", "error": "Acc.Boom", "cause": "on purpose"});
    assert_eq!(
        execute(&state, &json!({}), &limits()),
        Action::Fail(FlowError::new("Acc.Boom", "on purpose"))
    );
    assert_eq!(
        execute(&json!({"type": "fail"}), &json!({}), &limits()),
        Action::Fail(FlowError::named(errors::FAILED))
    );
}

/// C9: the map's concurrency is the setting's at most; its items at most `flows.map.max-items`.
#[test]
fn a_map_caps_its_concurrency_and_items() {
    let raw = json!({"input": {"items": [1, 2, 3], "tag": "t"}});
    let state = json!({"type": "map", "itemsPath": "$.input.items", "itemContext": {"tag.$": "$.input.tag"},
        "maxConcurrency": 50, "toleratedFailures": 1, "iterator": {}, "end": true});
    let small = Limits {
        max_map_concurrency: 2,
        ..Limits::default()
    };
    assert_eq!(
        execute(&state, &raw, &small),
        Action::Map {
            items: vec![json!(1), json!(2), json!(3)],
            context: json!({"tag": "t"}),
            concurrency: 2,
            tolerated: 1
        }
    );
    let few = Limits {
        max_map_items: 2,
        ..Limits::default()
    };
    assert!(matches!(execute(&state, &raw, &few), Action::Error(e) if e.name == errors::PARAMETERS_INVALID));
}

/// C9: a run state over `flows.run.max-state-bytes` fails the step.
#[test]
fn an_oversized_state_is_result_too_large() {
    let tiny = Limits {
        max_state_bytes: 32,
        ..Limits::default()
    };
    let state = json!({"type": "pass", "result": "x".repeat(64), "resultPath": "$.big", "end": true});
    assert!(matches!(execute(&state, &json!({}), &tiny), Action::Error(e) if e.name == errors::RESULT_TOO_LARGE));
}

#[test]
fn a_catcher_writes_the_error_on_the_raw_input() {
    let raw = json!({"input": {"n": 1}});
    let error = FlowError::new("Acc.Boom", "why");
    assert_eq!(
        caught(&raw, &error, Some("$.error"), &limits()).unwrap(),
        json!({"input": {"n": 1}, "error": {"name": "Acc.Boom", "cause": "why"}})
    );
    assert_eq!(caught(&raw, &error, None, &limits()).unwrap(), raw);
}

#[test]
fn pointers_name_sub_machines() {
    let definition = json!({"startAt": "P", "states": {"P": {"type": "parallel", "branches": [
        {"startAt": "a/b", "states": {"a/b": {"type": "map", "iterator": {"startAt": "I", "states": {}}, "end": true}}}
    ], "end": true}}});
    let branch = branch_pointer("", "P", 0);
    assert_eq!(start(machine(&definition, &branch).unwrap()), Some("a/b"));
    let iterator = iterator_pointer(&branch, "a/b");
    assert_eq!(iterator, "/states/P/branches/0/states/a~1b/iterator");
    assert_eq!(start(machine(&definition, &iterator).unwrap()), Some("I"));
}
