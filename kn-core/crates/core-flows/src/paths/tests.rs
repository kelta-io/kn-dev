#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};

use super::Query;

/// Spec p3/02 C2: every compliance-suite case of the accepted subset: an invalid selector is
/// refused, a valid one selects the suite's nodelist (one of its nodelists where the order is
/// not determined).
#[test]
fn rfc9535_compliance_subset() {
    let suite: Value = serde_json::from_str(include_str!("../../tests/cts/cts-subset.json")).unwrap();
    let mut failures = Vec::new();
    let tests = suite["tests"].as_array().unwrap();
    assert!(tests.len() > 300, "the subset is the suite's, not a sample");
    for case in tests {
        let name = case["name"].as_str().unwrap();
        let selector = case["selector"].as_str().unwrap();
        let parsed = Query::parse(selector);
        if case["invalid_selector"] == json!(true) {
            if parsed.is_ok() {
                failures.push(format!("{name}: {selector} should be refused"));
            }
            continue;
        }
        let query = match parsed {
            Ok(query) => query,
            Err(error) => {
                failures.push(format!("{name}: {selector} refused: {error}"));
                continue;
            }
        };
        let got: Vec<Value> = query.select(&case["document"]).into_iter().cloned().collect();
        let got = Value::Array(got);
        let expected: Vec<&Value> = match case.get("result") {
            Some(result) => vec![result],
            None => case["results"].as_array().unwrap().iter().collect(),
        };
        if !expected.contains(&&got) {
            failures.push(format!("{name}: {selector} selected {got}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn filters_and_functions_are_refused() {
    for text in ["$[?@.a]", "$.a[?(@.b == 1)]", "$[?length(@) > 1]"] {
        let error = Query::parse(text).unwrap_err();
        assert!(error.message.contains("filter"), "{text}: {error}");
    }
}

#[test]
fn singular_queries_are_names_and_indexes() {
    for text in ["$", "$.a", "$['a'][0]", "$.a[-1].b"] {
        assert!(Query::parse(text).unwrap().is_singular(), "{text}");
    }
    for text in ["$.*", "$..a", "$[0,1]", "$[0:1]", "$.a[*]"] {
        assert!(!Query::parse(text).unwrap().is_singular(), "{text}");
    }
}
