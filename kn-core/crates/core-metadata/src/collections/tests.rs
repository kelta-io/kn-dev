#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::*;
use crate::error::VALIDATION_FAILED;

/// (code, message) of the first problem with `value`, none reserved but `reserved`.
fn problem(value: Option<Value>, reserved: &[&str]) -> Option<(String, String)> {
    name_error(value.as_ref(), "name", &|n| reserved.contains(&n)).map(|e| {
        assert_eq!(e.field.as_deref(), Some("name"));
        (e.code.unwrap_or_default(), e.message)
    })
}

/// R1, R2, C8: the name is required, patterned and an identifier.
#[test]
fn create_rules() {
    let required = Some((VALIDATION_FAILED.to_owned(), "Collection name is required".to_owned()));
    assert_eq!(problem(None, &[]), required);
    assert_eq!(problem(Some(Value::Null), &[]), required);
    assert_eq!(problem(Some(json!("  ")), &[]), required);
    let pattern = "Collection name must start with a lowercase letter and contain only lowercase letters, numbers, \
                   underscores, and hyphens";
    for bad in [
        "Orders",
        "1orders",
        "_orders",
        "-orders",
        "order items",
        "orders!",
        "ördres",
    ] {
        assert_eq!(
            problem(Some(json!(bad)), &[]),
            Some((VALIDATION_FAILED.to_owned(), pattern.to_owned())),
            "{bad}"
        );
    }
    for good in [
        "orders",
        "o",
        "order_items",
        "order-items",
        "v2_orders",
        &"a".repeat(MAX_NAME_BYTES),
    ] {
        assert_eq!(problem(Some(json!(good)), &[]), None, "{good}");
    }
    assert_eq!(
        problem(Some(json!("a".repeat(MAX_NAME_BYTES + 1))), &[]),
        Some((
            VALIDATION_FAILED.to_owned(),
            "Collection name must be at most 63 characters".to_owned()
        ))
    );
    // Not a string: the generic type check answers.
    assert_eq!(problem(Some(json!(7)), &[]), None);
}

/// R6, C14: a reserved name answers `RESERVED_COLLECTION_NAME` with the route it would shadow;
/// the pattern is checked first.
#[test]
fn reserved_name_is_refused() {
    assert_eq!(
        problem(Some(json!("users")), &["users", "me"]),
        Some((
            RESERVED_COLLECTION_NAME.to_owned(),
            "Collection name 'users' is reserved by the platform API (/api/users); choose another name".to_owned()
        ))
    );
    assert_eq!(problem(Some(json!("orders")), &["users", "me"]), None);
    assert_eq!(problem(Some(json!("Users")), &["Users"]).unwrap().0, VALIDATION_FAILED);
}

/// Spec p2/40 D7, C17: `links` and `relationships` are JSON:API members, and a collection name is a
/// member name in `/api/me/permissions`' maps, so neither is a collection name (even if unreserved).
#[test]
fn json_api_members_are_not_collection_names() {
    for name in ["links", "relationships"] {
        assert_eq!(
            problem(Some(json!(name)), &[]),
            Some((
                VALIDATION_FAILED.to_owned(),
                format!("Collection name '{name}' is reserved and cannot be used")
            ))
        );
    }
    assert_eq!(problem(Some(json!("link")), &[]), None);
    assert_eq!(problem(Some(json!("relationships2")), &[]), None);
}

/// R3, C19: `path` and `currentVersion` are platform-set: absent or equal is stored as the
/// platform value; another value is refused for an API caller and replaced for the platform.
#[test]
fn platform_values() {
    let mut errors = Vec::new();
    let mut body = Record::new();
    platform_set(&mut body, "path", json!("/api/orders"), true, &mut errors);
    platform_set(&mut body, "currentVersion", json!(1), true, &mut errors);
    assert!(errors.is_empty());
    assert_eq!(body["path"], json!("/api/orders"));
    assert_eq!(body["currentVersion"], json!(1));

    let mut body = Record::new();
    body.insert("currentVersion".into(), json!(1.0));
    platform_set(&mut body, "currentVersion", json!(1), true, &mut errors);
    assert!(errors.is_empty(), "1.0 is 1");

    let mut body = Record::new();
    body.insert("path".into(), json!("/api/other"));
    platform_set(&mut body, "path", json!("/api/orders"), true, &mut errors);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].field.as_deref(), Some("path"));
    assert_eq!(errors[0].code.as_deref(), Some("systemMaintained"));

    let mut errors = Vec::new();
    platform_set(&mut body, "path", json!("/api/orders"), false, &mut errors);
    assert!(errors.is_empty(), "the platform's own value stands");
}

/// C16: an audit field row is a platform row on its system column.
#[test]
fn audit_rows() {
    let id = Uuid::now_v7();
    let specs = audit_fields();
    assert_eq!(specs.len(), 4);
    for (order, spec) in specs.iter().enumerate() {
        let row = audit_row(id, order, spec);
        assert_eq!(row["collectionId"], json!(id.to_string()));
        assert_eq!(row["name"], json!(spec.name));
        assert_eq!(row["fieldOrder"], json!(order));
        assert_eq!(row["systemMaintained"], json!(true));
    }
}
