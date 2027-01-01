#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{one, problems, sales, shown};

fn found(definition: &Value) -> Vec<String> {
    problems(&sales(&json!({})), definition)
}

/// R1: a member nothing reads is a problem, wherever it stands.
#[test]
fn closed_schema() {
    let mut definition = one(&json!({}));
    definition["colour"] = json!([]);
    assert_eq!(found(&definition), ["REPORT_MEMBER_UNKNOWN /colour"]);
    for (dataset, problem) in [
        (json!({"colour": 1}), "REPORT_MEMBER_UNKNOWN /datasets/0/colour"),
        (
            json!({"values": [{"key": "n", "fn": "count", "p": 5}]}),
            "REPORT_MEMBER_UNKNOWN /datasets/0/values/0/p",
        ),
        (
            json!({"values": [{"key": "n", "fn": "mode", "field": "score"}]}),
            "REPORT_MEMBER_INVALID /datasets/0/values/0/fn",
        ),
        (
            json!({"rows": [{"key": "r"}]}),
            "REPORT_MEMBER_REQUIRED /datasets/0/rows/0",
        ),
        (
            json!({"rows": [{"key": "R", "field": "stage"}]}),
            "REPORT_MEMBER_INVALID /datasets/0/rows/0/key",
        ),
        (json!({"filter": {"all": [], "any": []}}), "REPORT_MEMBER_"),
        (
            json!({"totals": ["everything"]}),
            "REPORT_MEMBER_INVALID /datasets/0/totals/0",
        ),
        (
            json!({"rows": [{"key": "a", "field": "stage"}], "limit": {"rows": 0}}),
            "REPORT_MEMBER_INVALID /datasets/0/limit/rows",
        ),
    ] {
        let found = found(&one(&dataset));
        assert!(found[0].starts_with(problem), "{dataset}: {found:?}");
    }
    assert_eq!(found(&json!({"schemaVersion": 2, "datasets": []})).len(), 2);
    assert!(!found(&json!("a report")).is_empty());
}

/// R2, R3: how many datasets, keys and values there may be, and that each has its own key.
#[test]
fn dataset_shapes() {
    let many = |n: usize, field: &str| -> Value {
        (0..n)
            .map(|i| json!({"key": format!("k{i}"), "field": field}))
            .collect()
    };
    let counts = |n: usize| -> Value { (0..n).map(|i| json!({"key": format!("v{i}"), "fn": "count"})).collect() };
    for (dataset, problem) in [
        (
            json!({"rows": many(4, "stage"), "columns": [], "values": counts(20)}),
            None,
        ),
        (
            json!({"rows": many(5, "stage")}),
            Some("REPORT_LIMIT_EXCEEDED /datasets/0/rows"),
        ),
        (
            json!({"columns": many(3, "stage")}),
            Some("REPORT_LIMIT_EXCEEDED /datasets/0/columns"),
        ),
        (
            json!({"values": counts(21)}),
            Some("REPORT_LIMIT_EXCEEDED /datasets/0/values"),
        ),
        (json!({"values": []}), Some("REPORT_MEMBER_INVALID /datasets/0/values")),
        (
            json!({"rows": [{"key": "n", "field": "stage"}]}),
            Some("REPORT_KEY_DUPLICATE /datasets/0/values/0/key"),
        ),
        (json!({"kind": "records", "fields": many(30, "name")}), None),
        (
            json!({"kind": "records", "fields": many(31, "name")}),
            Some("REPORT_LIMIT_EXCEEDED /datasets/0/fields"),
        ),
    ] {
        let found = found(&one(&dataset));
        assert_eq!(found.first().map(String::as_str), problem, "{dataset}: {found:?}");
    }
    let datasets = |n: usize| -> Value {
        let of = |i: usize| json!({"key": format!("d{i}"), "collection": "deals", "values": counts(1)});
        json!({"schemaVersion": 1, "datasets": (0..n).map(of).collect::<Vec<_>>()})
    };
    assert!(found(&datasets(8)).is_empty());
    assert_eq!(found(&datasets(9)), ["REPORT_LIMIT_EXCEEDED /datasets"]);
    let mut twice = datasets(2);
    twice["datasets"][1]["key"] = json!("d0");
    assert_eq!(found(&twice), ["REPORT_KEY_DUPLICATE /datasets/1/key"]);
    let large = sales(&json!({}));
    let mut small = large.clone();
    small.limits.max_definition_bytes = 40;
    assert_eq!(problems(&small, &datasets(1)), ["REPORT_DEFINITION_TOO_LARGE "]);
}

/// R3: no rows and no columns make one total, `totals` or not.
#[test]
fn no_keys_is_one_total() {
    let world = sales(&json!({}));
    let values = json!([{"key": "n", "fn": "count"}, {"key": "best", "fn": "max", "field": "score"}]);
    assert_eq!(shown(&world, &json!({"values": values})), ["total", "total: 11 50"]);
    let result = world.run(&one(&json!({"values": values})), &json!({})).unwrap();
    let dataset = &result["datasets"][0];
    assert_eq!(dataset["rows"], json!([{"kind": "total", "keys": []}]));
    assert_eq!(dataset["columns"], json!([{"kind": "total", "keys": []}]));
    // No record matches: a count is 0, any other value is empty.
    let none = json!({"values": values, "filter": {"all": [{"field": "name", "op": "eq", "value": "none"}]}});
    assert_eq!(shown(&world, &none), ["total", "total: 0 -"]);
}

/// R10: the types, the default, "All", and what a reader may not send.
#[test]
fn parameters() {
    let world = sales(&json!({}));
    let mut definition = one(&json!({"filter": {"all": [
        {"field": "closedOn", "op": "within", "value": {"param": "period"}},
        {"field": "stage", "op": "in", "value": {"param": "stages"}},
        {"field": "score", "op": "gte", "value": {"param": "least"}},
    ]}}));
    definition["parameters"] = json!([
        {"key": "period", "type": "dateRange", "label": "Period", "default": {"preset": "this-half"}},
        {"key": "stages", "type": "choice", "label": "Stage", "multiple": true,
         "field": {"collection": "deals", "field": "stage"}},
        {"key": "least", "type": "number", "label": "At least"},
    ]);
    assert_eq!(problems(&world, &definition), Vec::<String>::new());
    let total = |given: Value| {
        let result = world.run(&definition, &given)?;
        Ok::<_, Value>((
            result["datasets"][0]["cells"][0][0][0]["value"].clone(),
            result["parameters"].clone(),
        ))
    };
    // The default range, resolved; the two others are left out.
    let (n, used) = total(json!({})).unwrap();
    assert_eq!(n, "7");
    assert_eq!(
        used,
        json!({"period": {"preset": "this-half", "from": "2026-01-01", "to": "2026-06-16"}, "stages": null, "least": null})
    );
    assert_eq!(total(json!({"stages": ["won"], "least": 30})).unwrap().0, "2");
    // An option the picklist lost matches nothing.
    assert_eq!(total(json!({"stages": ["gone"]})).unwrap().0, "0");
    // `null` is "All", a default too.
    assert_eq!(total(json!({"period": null})).unwrap().0, "11");
    for (given, refused) in [
        (json!({"stages": []}), "Parameters([Invalid(\"stages\")])"),
        (json!({"least": "many"}), "Parameters([Invalid(\"least\")])"),
        (
            json!({"period": {"preset": "someday"}}),
            "Parameters([Invalid(\"period\")])",
        ),
        (json!({"region": "north"}), "Parameters([Unknown(\"region\")])"),
    ] {
        assert_eq!(total(given.clone()).unwrap_err(), refused, "{given}");
    }
    definition["parameters"][0] = json!({"key": "period", "type": "dateRange", "label": "Period", "required": true});
    let refused = world.run(&definition, &json!({})).unwrap_err();
    assert_eq!(refused, "Parameters([Required(\"period\")])");

    // At save: a parameter nothing declares, one of another type, a default that does not fit.
    let mut broken = definition.clone();
    broken["parameters"][2]["type"] = json!("boolean");
    assert_eq!(
        problems(&world, &broken),
        ["REPORT_PARAMETER_TYPE /datasets/0/filter/all/2/value"]
    );
    broken["parameters"] = json!([{"key": "period", "type": "number", "label": "P", "default": "x"}]);
    let found = problems(&world, &broken);
    assert!(
        found.contains(&"REPORT_KEY_UNKNOWN /datasets/0/filter/all/1/value/param".to_owned()),
        "{found:?}"
    );
    assert!(found.iter().any(|p| p.ends_with("/parameters/0/default")), "{found:?}");
}

/// Kn-dev spec p11/05 R1: how a report is printed.
#[test]
fn paper_member() {
    let with = |paper: Value| {
        let mut definition = one(&json!({}));
        definition["layout"] = json!({"nodes": [{"kind": "component", "id": "words", "type": "kn.text",
            "componentVersion": "1.0.0", "props": {"content": {"type": "doc", "version": 1, "children": [
                {"type": "paragraph", "children": [{"type": "text", "text": "Hello"}]}]}}}]});
        definition["paper"] = paper;
        definition
    };
    for paper in [
        json!({}),
        json!({"size": "LETTER", "orientation": "landscape", "breakBefore": ["words"]}),
    ] {
        assert_eq!(found(&with(paper)), Vec::<String>::new());
    }
    for (paper, problem) in [
        (json!({"footer": true}), "REPORT_MEMBER_UNKNOWN /paper/footer"),
        (json!({"size": "A5"}), "REPORT_MEMBER_INVALID /paper/size"),
        (json!({"orientation": "up"}), "REPORT_MEMBER_INVALID /paper/orientation"),
        (
            json!({"breakBefore": ["words", "words"]}),
            "REPORT_MEMBER_INVALID /paper/breakBefore/1",
        ),
        (
            json!({"breakBefore": ["gone"]}),
            "REPORT_PAGE_BREAK_UNUSED /paper/breakBefore/0",
        ),
    ] {
        assert_eq!(found(&with(paper)), [problem]);
    }
}

/// Kn-dev spec p11/03 R29: what a report says about its summary.
#[test]
fn summary_member() {
    let with = |summary: Value| {
        let mut definition = one(&json!({}));
        definition["summary"] = summary;
        definition
    };
    let key = one(&json!({}))["datasets"][0]["key"].clone();
    for summary in [
        json!({"enabled": false}),
        json!({"enabled": true, "instructions": "Look at the north.", "datasets": [key]}),
    ] {
        assert!(found(&with(summary)).is_empty());
    }
    for (summary, problem) in [
        (json!({}), "REPORT_MEMBER_REQUIRED /summary"),
        (json!({"enabled": "yes"}), "REPORT_MEMBER_INVALID /summary/enabled"),
        (
            json!({"enabled": true, "model": "x"}),
            "REPORT_MEMBER_UNKNOWN /summary/model",
        ),
        (
            json!({"enabled": true, "instructions": "x".repeat(501)}),
            "REPORT_MEMBER_INVALID /summary/instructions",
        ),
        (
            json!({"enabled": true, "datasets": ["nothing"]}),
            "REPORT_KEY_UNKNOWN /summary/datasets/0",
        ),
    ] {
        assert_eq!(found(&with(summary)), [problem]);
    }
}
