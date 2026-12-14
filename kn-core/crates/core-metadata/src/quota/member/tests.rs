use serde_json::json;

use super::*;

fn quota(matching: Vec<(&str, Vec<Value>)>) -> MemberQuota {
    MemberQuota {
        id: Uuid::nil(),
        name: "projects".into(),
        label: "Projects".into(),
        entitlement: "projects".into(),
        matching: matching.into_iter().map(|(f, v)| (f.to_owned(), v)).collect(),
        applies_to: vec!["PORTAL".into()],
        default: Some(2),
        message: None,
    }
}

fn record(value: Value) -> Record {
    value.as_object().cloned().unwrap_or_default()
}

/// C6 step 4 / C4: each value's meaning, an array, an absent key and no row.
#[test]
fn limit_meaning() {
    let values = json!({"cap": 7, "off": false, "on": true, "free": null, "list": ["a"], "zero": 0});
    let of = |key: &str| super::limit_meaning(Some(&values), key, Some(2));
    assert_eq!(of("cap"), Some(7));
    assert_eq!(of("off"), Some(0));
    assert_eq!(of("zero"), Some(0));
    assert_eq!(of("on"), None, "true is no limit");
    assert_eq!(of("free"), None, "null is no limit");
    assert_eq!(of("list"), Some(2), "an array is not a cap value: the default applies");
    assert_eq!(of("absent"), Some(2), "an absent key takes the default");
    assert_eq!(
        super::limit_meaning(None, "cap", Some(2)),
        Some(2),
        "no row at all takes the default"
    );
    assert_eq!(
        super::limit_meaning(None, "cap", None),
        None,
        "a default of null is no limit"
    );
    assert_eq!(
        super::limit_meaning(Some(&json!({"big": 5_000_000_000_i64})), "big", None),
        Some(MAX_LIMIT)
    );
}

#[test]
fn a_row_counts_only_when_it_matches_and_adds() {
    let q = quota(vec![("label", vec![json!("x")])]);
    let owner = Uuid::now_v7();
    let other = Uuid::now_v7();
    let mine = record(json!({"label": "x"}));
    let elsewhere = record(json!({"label": "y"}));
    assert!(q.adds(None, &mine, owner));
    assert!(!q.adds(None, &elsewhere, owner));
    // An update that changes nothing about counting adds nothing.
    assert!(!q.adds(Some((&mine, Some(owner))), &mine, owner));
    // A row that starts matching, or changes owner, is checked as a create.
    assert!(q.adds(Some((&elsewhere, Some(owner))), &mine, owner));
    assert!(q.adds(Some((&mine, Some(other))), &mine, owner));
    assert!(q.adds(Some((&mine, None)), &mine, owner));
}

#[test]
fn the_refusal_names_the_member_quota() {
    let owner = Uuid::now_v7();
    let WriteError::Conflict { code, detail, meta } = exceeded(&quota(Vec::new()), 5, 5, owner) else {
        panic!("a conflict");
    };
    assert_eq!(code, QUOTA_EXCEEDED);
    assert_eq!(detail, "Quota 'Projects' allows 5; 5 in use");
    assert_eq!(meta["kind"], "member");
    assert_eq!(meta["quota"], "projects");
    assert_eq!(meta["entitlement"], "projects");
    assert_eq!(meta["limit"], 5);
    assert_eq!(meta["used"], 5);
    assert_eq!(meta["owner"], json!(owner));
    let mut own = quota(Vec::new());
    own.message = Some("Upgrade your plan".into());
    let WriteError::Conflict { detail, .. } = exceeded(&own, 1, 1, owner) else {
        panic!("a conflict");
    };
    assert_eq!(detail, "Upgrade your plan");
}

fn spec() -> core_model::CollectionSpec {
    serde_json::from_value(json!({
        "name": "notes", "displayName": "Notes", "table": "notes",
        "fields": [
            {"name": "label", "type": "STRING"},
            {"name": "size", "type": "INTEGER"},
            {"name": "done", "type": "BOOLEAN"},
            {"name": "assignee", "type": "LOOKUP", "reference": {"collection": "users"}}
        ]
    }))
    .unwrap()
}

/// C5: `where` is spec p2/06's definition check 7.
#[test]
fn where_problems_follow_spec_p2_06_check_7() {
    let spec = spec();
    assert!(where_problems(&spec, &json!({"label": ["a"], "size": [1], "done": [true]})).is_empty());
    for (bad, expected) in [
        (json!({"nope": ["a"]}), "not a field"),
        (json!({"assignee": ["a"]}), "not a scalar field"),
        (json!({"label": []}), "lists no value"),
        (json!({"label": [1]}), "not a string"),
        (json!({"size": ["1"]}), "not a number"),
        (json!({"label": "a"}), "not a list"),
        (json!(["a"]), "not an object"),
    ] {
        let problems = where_problems(&spec, &bad);
        assert!(problems.iter().any(|p| p.contains(expected)), "{bad}: {problems:?}");
    }
}

/// C5: `appliesTo` and `default` are judged by the hook; an absent `default` is missing, `null` is not.
#[test]
fn member_problems_judge_applies_to_and_default() {
    let ok = record(json!({"appliesTo": ["PORTAL", "INTERNAL"], "default": null}));
    assert!(member_problems(true, &ok).is_empty());
    assert!(member_problems(true, &record(json!({"appliesTo": ["PORTAL"], "default": 0}))).is_empty());
    let codes = |after: Value, create: bool| {
        member_problems(create, &record(after))
            .into_iter()
            .map(|e| e.field.unwrap_or_default())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        codes(json!({"appliesTo": ["PORTAL"]}), true),
        ["default"],
        "absent default on a create"
    );
    assert!(
        codes(json!({"appliesTo": ["PORTAL"]}), false).is_empty(),
        "an update keeps its stored default"
    );
    assert_eq!(codes(json!({"appliesTo": [], "default": 1}), true), ["appliesTo"]);
    assert_eq!(
        codes(json!({"appliesTo": ["PORTAL", "PORTAL"], "default": 1}), true),
        ["appliesTo"]
    );
    assert_eq!(
        codes(json!({"appliesTo": ["ADMIN"], "default": 1}), true),
        ["appliesTo"]
    );
    assert_eq!(
        codes(json!({"appliesTo": ["PORTAL"], "default": -1}), true),
        ["default"]
    );
    assert_eq!(
        codes(json!({"appliesTo": ["PORTAL"], "default": 1_000_000_001_i64}), true),
        ["default"]
    );
    assert_eq!(
        codes(json!({"appliesTo": ["PORTAL"], "default": "5"}), true),
        ["default"]
    );
}
