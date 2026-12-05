#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::*;
use crate::definitions::COLUMN_NAME_CONFLICT;
use crate::error::VALIDATION_FAILED;
use crate::testing::registry_of;

fn document(attributes: Value) -> Value {
    json!({"data": {"type": RESOURCE_TYPE, "attributes": attributes}})
}

/// (pointer, code, message) of every problem `check` finds.
fn problems(body: &Value) -> Vec<(String, String, String)> {
    let registry = registry_of(&[], Vec::new());
    check(&registry, body)
        .unwrap_err()
        .into_iter()
        .map(|e| (e.field.unwrap_or_default(), e.code.unwrap_or_default(), e.message))
        .collect()
}

fn pointers(body: &Value) -> Vec<String> {
    problems(body).into_iter().map(|(p, _, _)| p).collect()
}

/// A valid document passes and is returned as its attributes.
#[test]
fn a_valid_document_passes() {
    let registry = registry_of(&[], Vec::new());
    let body = document(json!({
        "name": "projects",
        "displayName": "Projects",
        "displayField": "title",
        "fields": [
            {"name": "title", "type": "string", "required": true, "unique": true},
            {"name": "budget", "type": "number"},
            {"name": "parent", "type": "LOOKUP", "reference": {"collection": "projects", "relationshipName": "children"}},
            {"name": "owner", "type": "reference", "reference": {"collection": "users"}},
        ],
    }));
    let attributes = check(&registry, &body).unwrap();
    assert_eq!(attributes["name"], json!("projects"));
    assert!(
        check(&registry, &document(json!({"name": "empty"}))).is_ok(),
        "fields are optional"
    );
}

/// C20: anything but a `collection-definitions` resource document is refused as a whole.
#[test]
fn the_document_shape() {
    for body in [
        json!({}),
        json!({"data": []}),
        json!({"data": {"type": "collections", "attributes": {"name": "x"}}}),
        json!({"data": {"type": RESOURCE_TYPE}}),
    ] {
        let found = problems(&body);
        assert_eq!(found.len(), 1, "{body}");
        assert_eq!(found[0].0, "", "no pointer");
        assert_eq!(found[0].1, VALIDATION_FAILED);
    }
}

/// C20: every problem is reported at once, each on its pointer.
#[test]
fn every_error_has_its_pointer() {
    let body = document(json!({
        "name": "Bad Name",
        "path": "/api/x",
        "displayField": "nothing",
        "fields": [
            {"name": "title", "type": "STRING", "columnName": "t"},
            {"name": "title", "type": "STRING"},
            {"name": "createdAt", "type": "DATETIME"},
            {"name": "x", "type": "VECTOR"},
            {"name": "y"},
            {"name": "ref", "type": "LOOKUP"},
            {"name": "plain", "type": "STRING", "reference": {"collection": "users", "on": "x"}},
            {"name": "first_name", "type": "STRING"},
            {"name": "firstName", "type": "STRING"},
            {"name": "created_at", "type": "STRING"},
            7,
        ],
    }));
    let found = problems(&body);
    let at: Vec<(&str, &str)> = found.iter().map(|(p, c, _)| (p.as_str(), c.as_str())).collect();
    for expected in [
        ("path", VALIDATION_FAILED),
        ("name", VALIDATION_FAILED),
        ("fields/0/columnName", VALIDATION_FAILED),
        ("fields/1/name", "unique"),
        ("fields/2/name", VALIDATION_FAILED),
        ("fields/3/type", VALIDATION_FAILED),
        ("fields/4/type", "nullable"),
        ("fields/5/reference/collection", VALIDATION_FAILED),
        ("fields/6/reference/on", VALIDATION_FAILED),
        ("fields/6/reference", VALIDATION_FAILED),
        ("fields/8/name", COLUMN_NAME_CONFLICT),
        ("fields/9/name", COLUMN_NAME_CONFLICT),
        ("fields/10", VALIDATION_FAILED),
        ("displayField", VALIDATION_FAILED),
    ] {
        assert!(at.contains(&expected), "{expected:?} missing from {found:#?}");
    }
    assert_eq!(found.len(), 14, "{found:#?}");
    let message = |pointer: &str| found.iter().find(|(p, _, _)| p == pointer).unwrap().2.clone();
    assert_eq!(message("path"), "'path' cannot be set by a tenant");
    assert_eq!(message("fields/0/columnName"), "'columnName' cannot be set by a tenant");
    assert_eq!(message("fields/3/type"), "Invalid field type: 'VECTOR'");
    assert_eq!(
        message("fields/8/name"),
        "Field 'firstName' would use column 'first_name', which field 'first_name' already uses; choose another name"
    );
    assert_eq!(
        message("fields/9/name"),
        "Field 'created_at' would use column 'created_at', which the platform already uses; choose another name"
    );
}

/// The display field may name an audit field.
#[test]
fn display_field_may_be_an_audit_field() {
    let registry = registry_of(&[], Vec::new());
    assert!(
        check(
            &registry,
            &document(json!({"name": "logs", "displayField": "createdAt"}))
        )
        .is_ok()
    );
    assert_eq!(
        pointers(&document(json!({"name": "logs", "displayField": 3}))),
        ["displayField"]
    );
}

/// A pipeline error moves under the element that failed.
#[test]
fn pipeline_errors_move_to_their_pointer() {
    let error = WriteError::Validation(vec![
        FieldError::new("uniqueConstraint", "unique", "dup"),
        FieldError::new("referenceTarget", VALIDATION_FAILED, "no"),
        FieldError {
            field: None,
            code: Some("TOO_MANY_COLUMNS".into()),
            message: "full".into(),
            meta: Map::new(),
        },
    ]);
    let WriteError::Validation(moved) = at(error, Some(3)) else {
        panic!("not a validation error");
    };
    let fields: Vec<Option<&str>> = moved.iter().map(|e| e.field.as_deref()).collect();
    assert_eq!(
        fields,
        [
            Some("fields/3/unique"),
            Some("fields/3/reference/collection"),
            Some("fields/3")
        ]
    );
    let WriteError::Validation(moved) = at(
        WriteError::field(FieldError::new("displayFieldId", VALIDATION_FAILED, "x")),
        None,
    ) else {
        panic!("not a validation error");
    };
    assert_eq!(moved[0].field.as_deref(), Some("displayField"));
    assert!(matches!(
        at(WriteError::Forbidden("x".into()), Some(1)),
        WriteError::Forbidden(_)
    ));
}

/// A document field becomes its `fields` record after the four audit fields.
#[test]
fn field_records() {
    let field = json!({
        "name": "status", "type": "STRING", "unique": true, "default": "open",
        "enum": ["open", "done"], "validation": {"maxLength": 10},
        "reference": null,
    });
    let body = field_body(&json!("c1"), 2, field.as_object().unwrap());
    assert_eq!(body["collectionId"], json!("c1"));
    assert_eq!(body["uniqueConstraint"], json!(true));
    assert_eq!(body["defaultValue"], json!("open"));
    assert_eq!(
        body["constraints"],
        json!({"maxLength": 10, "enumValues": ["open", "done"]})
    );
    assert_eq!(body["fieldOrder"], json!(6));
    assert!(!body.contains_key("referenceTarget"));
    let reference =
        json!({"name": "owner", "type": "LOOKUP", "reference": {"collection": "users", "relationshipName": "owned"}});
    let body = field_body(&json!("c1"), 0, reference.as_object().unwrap());
    assert_eq!(body["referenceTarget"], json!("users"));
    assert_eq!(body["relationshipName"], json!("owned"));
}

#[test]
fn formula_creation_orders_sources_without_changing_declared_field_order() {
    let fields = json!([
        {"name":"grand","type":"FORMULA","formula":{"expression":"total + 1","returnType":"NUMBER"}},
        {"name":"total","type":"FORMULA","formula":{"expression":"amount * 2","returnType":"NUMBER"}},
        {"name":"amount","type":"DOUBLE"},
        {"name":"label","type":"STRING"}
    ]);
    let list = fields
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field.as_object().unwrap().clone())
        .collect::<Vec<_>>();
    assert_eq!(formula_order(&list).unwrap(), vec![2, 3, 1, 0]);
    // Four built-in audit fields precede the original declared ordering.
    assert_eq!(field_body(&json!("c1"), 0, &list[0])["fieldOrder"], json!(4));
    assert_eq!(field_body(&json!("c1"), 1, &list[1])["fieldOrder"], json!(5));
}

#[test]
fn formula_creation_cycles_are_rejected_before_any_pipeline_write() {
    let fields = json!([
        {"name":"dependent","type":"FORMULA","formula":{"expression":"a + 1","returnType":"NUMBER"}},
        {"name":"a","type":"FORMULA","formula":{"expression":"b","returnType":"NUMBER"}},
        {"name":"b","type":"FORMULA","formula":{"expression":"a","returnType":"NUMBER"}}
    ]);
    let list = fields
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field.as_object().unwrap().clone())
        .collect::<Vec<_>>();
    assert!(formula_order(&list).is_err());
}

/// Kn-dev spec p8/13: a condition's sources are written before its field, so a definition may name
/// a later field in a condition.
#[test]
fn condition_sources_are_written_first() {
    let fields = json!([
        {"name":"ssn","type":"STRING","applicableWhen":"country = \"US\""},
        {"name":"country","type":"STRING"}
    ]);
    let list = fields
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field.as_object().unwrap().clone())
        .collect::<Vec<_>>();
    assert_eq!(formula_order(&list).unwrap(), vec![1, 0]);
    assert_eq!(
        field_body(&json!("c1"), 0, &list[0])["applicableWhen"],
        json!("country = \"US\"")
    );
}
