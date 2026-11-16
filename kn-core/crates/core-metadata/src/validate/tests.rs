//! The validator against today's rules and messages (R8, R9, R11).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use core_model::{Collection, Field};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::*;
use crate::testing::widgets;

/// Lookups over fixed sets: taken unique values and existing reference ids.
#[derive(Default)]
struct Fake {
    taken: BTreeSet<String>,
    existing: BTreeSet<Uuid>,
}

impl Lookups for Fake {
    fn unique_taken<'a>(
        &'a mut self,
        _: &'a Collection,
        _: &'a Field,
        value: &'a Value,
        _: Option<Uuid>,
    ) -> BoxFuture<'a, Result<bool, sqlx::Error>> {
        let taken = self.taken.contains(&value.to_string());
        async move { Ok(taken) }.boxed()
    }

    fn reference_exists<'a>(
        &'a mut self,
        target: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<bool>, sqlx::Error>> {
        let answer = (target != "nowhere").then(|| self.existing.contains(&id));
        async move { Ok(answer) }.boxed()
    }
}

fn body(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn codes(errors: &[FieldError]) -> Vec<String> {
    errors
        .iter()
        .map(|e| format!("{}:{}", e.field.as_deref().unwrap_or("_record"), e.code()))
        .collect()
}

async fn run(value: Value, mode: Mode) -> Vec<FieldError> {
    let collection = widgets();
    let mut fake = Fake::default();
    fake.taken.insert(json!("taken").to_string());
    validate(&collection, &body(value), mode, None, &mut fake)
        .await
        .unwrap()
}

/// R8: the order per field, the short circuits, every field together, partial updates.
#[tokio::test]
async fn rule_order_and_short_circuits() {
    let cases: Vec<(&str, Value, Mode, Vec<&str>)> = vec![
        ("missing required", json!({}), Mode::Create, vec!["name:nullable"]),
        (
            "null stops the field",
            json!({"name": null, "code": null}),
            Mode::Create,
            vec!["name:nullable"],
        ),
        (
            "type stops the field",
            json!({"name": "ok", "size": "big", "code": 5}),
            Mode::Create,
            vec!["size:type", "code:type"],
        ),
        (
            "rules, then enum, then unique",
            json!({"name": "ok", "code": "taken!"}),
            Mode::Create,
            vec!["code:maxLength", "code:pattern"],
        ),
        (
            "several rule errors and enum together",
            json!({"name": "ok", "size": 99, "colour": "PINK", "code": "x"}),
            Mode::Create,
            vec!["size:maxValue", "colour:enum", "code:minLength"],
        ),
        (
            "unique after rules pass",
            json!({"name": "ok", "code": "taken"}),
            Mode::Create,
            vec!["code:unique"],
        ),
        (
            "reference last",
            json!({"name": "ok", "owner": "0190b4f0-0000-7000-8000-000000000001"}),
            Mode::Create,
            vec!["owner:reference"],
        ),
        (
            "a non-uuid id names no record",
            json!({"name": "ok", "owner": "abc"}),
            Mode::Create,
            vec!["owner:reference"],
        ),
        (
            "unknown target",
            json!({"name": "ok", "elsewhere": "abc"}),
            Mode::Create,
            vec!["elsewhere:reference"],
        ),
        ("update checks only the body", json!({"size": 3}), Mode::Update, vec![]),
        (
            "update with a null required",
            json!({"name": null}),
            Mode::Update,
            vec!["name:nullable"],
        ),
        (
            "all fields, field order",
            json!({"code": 1, "name": 1}),
            Mode::Create,
            vec!["name:type", "code:type"],
        ),
    ];
    for (what, value, mode, expected) in cases {
        assert_eq!(codes(&run(value, mode).await), expected, "{what}");
    }
}

/// R9: every message, as today renders it (insta snapshot).
#[tokio::test]
async fn messages_match_reference() {
    let errors = [
        run(json!({}), Mode::Create).await,
        run(json!({"name": "ok", "size": "big"}), Mode::Create).await,
        run(json!({"name": "ok", "size": -1, "ratio": 2.5e7}), Mode::Create).await,
        run(json!({"name": "ok", "size": 99, "code": "x"}), Mode::Create).await,
        run(json!({"name": "ok", "code": "abcdefghijk"}), Mode::Create).await,
        run(json!({"name": "ok", "colour": "PINK"}), Mode::Create).await,
        run(json!({"name": "ok", "code": "taken"}), Mode::Create).await,
        run(
            json!({"name": "ok", "owner": "0190b4f0-0000-7000-8000-000000000001"}),
            Mode::Create,
        )
        .await,
        run(
            json!({"name": "ok", "elsewhere": "0190b4f0-0000-7000-8000-000000000001"}),
            Mode::Create,
        )
        .await,
    ]
    .concat();
    let lines: Vec<String> = errors
        .iter()
        .map(|e| {
            format!(
                "{} {} | {} | {}",
                e.pointer(),
                e.code(),
                e.message,
                // Keys sorted, whatever serde_json's `preserve_order` (cedar-policy turns it on
                // in the workspace build).
                core_model::canonical::to_canonical_string(&Value::Object(e.meta.clone()))
            )
        })
        .collect();
    insta::assert_snapshot!(lines.join("\n"));
    assert_eq!(
        crate::messages::render("immutable", &[]),
        "Field is immutable and cannot be updated"
    );
    assert_eq!(
        crate::messages::render("systemMaintained", &[("field", "x"), ("collection", "y")]),
        "Field 'x' on collection 'y' is system-maintained and cannot be written through the API"
    );
}

/// R11: a hook error with no field points at `_record`; one with no code is `VALIDATION_FAILED`.
#[test]
fn hook_error_without_field_or_code() {
    let error = FieldError {
        field: None,
        code: None,
        message: "Close date must follow the open date".into(),
        meta: Map::new(),
    };
    assert_eq!(error.pointer(), "/data/attributes/_record");
    assert_eq!(error.code(), "VALIDATION_FAILED");
    let named = FieldError::new("closeDate", "range", "x");
    assert_eq!(named.pointer(), "/data/attributes/closeDate");
    assert_eq!(named.code(), "range");
}

/// A required `JSON` field with `schemaFrom` takes an explicit `null` to its schema (the owning
/// hook judges it); an absent attribute is still missing; other field types keep `required`.
#[tokio::test]
async fn explicit_null_of_a_schema_from_field_is_a_value() {
    const KNOBS: &str = r#"{
      "name": "knobs", "displayName": "Knobs", "table": "knob", "naturalKey": ["label"],
      "fields": [
        {"name": "owner", "type": "LOOKUP", "required": true, "reference": {"collection": "users"}},
        {"name": "value", "type": "JSON", "required": true,
         "schemaFrom": {"field": "owner", "pointer": "/schema"}},
        {"name": "plain", "type": "JSON", "required": true},
        {"name": "label", "type": "STRING", "required": true}
      ]
    }"#;
    let registry = crate::testing::registry_with(&[("collections/knobs.json", KNOBS)], Vec::new());
    let knobs = registry.get("knobs").unwrap().clone();
    let owner = "0190b4f0-0000-7000-8000-000000000001";
    let mut fake = Fake::default();
    fake.existing.insert(owner.parse().unwrap());
    async fn errs(knobs: &Collection, fake: &mut Fake, value: Value, mode: Mode) -> Vec<String> {
        codes(&validate(knobs, &body(value), mode, None, fake).await.unwrap())
    }
    assert_eq!(
        errs(
            &knobs,
            &mut fake,
            json!({"owner": owner, "value": null, "plain": {}, "label": "x"}),
            Mode::Create
        )
        .await,
        Vec::<String>::new(),
        "explicit null of a schemaFrom field"
    );
    assert_eq!(
        errs(
            &knobs,
            &mut fake,
            json!({"owner": owner, "plain": {}, "label": "x"}),
            Mode::Create
        )
        .await,
        ["value:nullable"],
        "absent stays missing"
    );
    assert_eq!(
        errs(
            &knobs,
            &mut fake,
            json!({"owner": owner, "value": 1, "plain": null, "label": null}),
            Mode::Create
        )
        .await,
        ["plain:nullable", "label:nullable"],
        "required is not weakened elsewhere"
    );
    assert_eq!(
        errs(&knobs, &mut fake, json!({"value": null}), Mode::Update).await,
        Vec::<String>::new(),
        "null on update"
    );
}
