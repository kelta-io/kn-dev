#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::access::{CollectionAccess, Crud, Grants};

fn body(attributes: Value) -> Vec<u8> {
    json!({"data": {"type": CONFIG_EXPORTS, "attributes": attributes}})
        .to_string()
        .into_bytes()
}

#[test]
fn a_request_defaults_to_the_whole_default_tree() {
    let request = parse(&body(json!({}))).unwrap();
    assert_eq!(request.environment, "default");
    assert!(request.roots.is_none());
    assert_eq!(request.closure, Closure::Exact);
}

#[test]
fn bad_requests_refuse_before_any_read() {
    let root = json!({"type": "profiles", "key": "a"});
    for attributes in [
        json!({"surprise": true}),
        json!({"closure": "dependencies"}),
        json!({"environment": "../escape"}),
        json!({"environment": "A"}),
        json!({"roots": [root, root]}),
        json!({"excludeTypes": ["fields", "fields"]}),
    ] {
        let refused = parse(&body(attributes.clone())).unwrap_err();
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{attributes}");
    }
    let wrong = json!({"data": {"type": "other", "attributes": {}}}).to_string();
    assert_eq!(parse(wrong.as_bytes()).unwrap_err().code(), "TYPE_CONFLICT");
    let id = json!({"data": {"type": CONFIG_EXPORTS, "id": "a", "attributes": {}}}).to_string();
    assert_eq!(parse(id.as_bytes()).unwrap_err().code(), "CLIENT_ID_UNSUPPORTED");
    let extra = json!({"data": {"type": CONFIG_EXPORTS, "attributes": {}}, "meta": {}}).to_string();
    assert_eq!(parse(extra.as_bytes()).unwrap_err().status(), StatusCode::BAD_REQUEST);
}

fn inputs(fields: BTreeMap<String, BTreeMap<String, Visibility>>, read: bool) -> Inputs {
    let crud = Crud {
        read,
        ..Crud::default()
    };
    Inputs {
        catalog: Vec::new(),
        collections: vec![CollectionAccess {
            name: "profiles".to_owned(),
            system: true,
            read_only: false,
            read_permission: Some(vec!["NOT_HELD".to_owned()]),
            write_permission: None,
            create_permission: None,
            writers: None,
        }],
        grants: Grants {
            profile: None,
            held: BTreeSet::new(),
            objects: BTreeMap::from([("profiles".to_owned(), crud)]),
            fields,
            read_only: BTreeSet::new(),
        },
    }
}

/// R8: a field the caller cannot see, or a type it cannot read, refuses: nothing is masked.
#[test]
fn every_field_must_be_visible() {
    let fields = || ["name", "description"].into_iter();
    assert!(reads_all(&inputs(BTreeMap::new(), true), "profiles", fields()));
    assert!(!reads_all(&inputs(BTreeMap::new(), false), "profiles", fields()));
    let hidden = BTreeMap::from([(
        "profiles".to_owned(),
        BTreeMap::from([("description".to_owned(), Visibility::Hidden)]),
    )]);
    assert!(!reads_all(&inputs(hidden, true), "profiles", fields()));
    let read_only = BTreeMap::from([(
        "profiles".to_owned(),
        BTreeMap::from([("description".to_owned(), Visibility::ReadOnly)]),
    )]);
    assert!(reads_all(&inputs(read_only, true), "profiles", fields()));
}

#[test]
fn the_response_cap_is_a_named_limit() {
    let tree = Tree {
        files: vec![TreeFile {
            path: "config-tree.json".to_owned(),
            content: "{}\n".to_owned(),
        }],
        digest: "0".repeat(64),
    };
    assert_eq!(respond(&tree, 10).unwrap_err().code(), EXPORT_LIMIT_EXCEEDED);
    assert_eq!(respond(&tree, 10_000).unwrap().status(), StatusCode::OK);
}
