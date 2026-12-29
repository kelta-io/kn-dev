use serde_json::json;

use super::*;

fn bytes(attributes: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"data": {"type": "document-previews", "attributes": attributes}})).unwrap()
}

fn pointer(error: &ApiError) -> String {
    error.errors()[0]
        .pointer("/source/pointer")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A record id as the API takes it (kn-dev spec p10/09 R26).
fn record_id() -> String {
    kn_wire_id::encode(kn_wire_id::Prefix::parse("inv").unwrap(), Uuid::now_v7())
}

#[test]
fn a_preview_body_takes_exactly_one_source_and_defaults_its_pages() {
    let record = record_id();
    let saved = body(&bytes(json!({"template": "invoice", "record": record})), 3).unwrap();
    assert_eq!(saved.source, Source::Saved("invoice".into()));
    assert_eq!((saved.pages, saved.dpi), (vec![1], 96));
    let draft = body(
        &bytes(json!({"definition": {"key": "x"}, "record": record, "pages": [2, 1], "dpi": 48})),
        3,
    )
    .unwrap();
    assert!(matches!(draft.source, Source::Definition(_)));
    assert_eq!((draft.pages, draft.dpi), (vec![2, 1], 48));

    let both = body(&bytes(json!({"template": "a", "definition": {}, "record": record})), 3).unwrap_err();
    assert_eq!(pointer(&both), "/data/attributes/template");
    let neither = body(&bytes(json!({"record": record})), 3).unwrap_err();
    assert_eq!(pointer(&neither), "/data/attributes/template");
}

#[test]
fn a_preview_body_bounds_its_pages_dpi_and_record() {
    let record = record_id();
    for (attributes, at) in [
        (json!({"template": "a", "record": "x"}), "/data/attributes/record"),
        (json!({"template": "a"}), "/data/attributes/record"),
        (
            json!({"template": "a", "record": record, "pages": [1, 2, 3, 4]}),
            "/data/attributes/pages",
        ),
        (
            json!({"template": "a", "record": record, "pages": []}),
            "/data/attributes/pages",
        ),
        (
            json!({"template": "a", "record": record, "pages": [1, 1]}),
            "/data/attributes/pages",
        ),
        (
            json!({"template": "a", "record": record, "pages": [0]}),
            "/data/attributes/pages",
        ),
        (
            json!({"template": "a", "record": record, "dpi": 201}),
            "/data/attributes/dpi",
        ),
        (
            json!({"template": "a", "record": record, "dpi": 47}),
            "/data/attributes/dpi",
        ),
    ] {
        let error = body(&bytes(attributes.clone()), 3).unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{attributes}");
        assert_eq!(pointer(&error), at, "{attributes}");
    }
}

#[test]
fn a_newer_preview_cancels_the_older() {
    let running = Running::default();
    let (tenant, user, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (first, older) = running.start(tenant, user);
    let (_, elsewhere) = running.start(tenant, other);
    let (second, newer) = running.start(tenant, user);
    assert!(older.is_cancelled());
    assert!(!newer.is_cancelled());
    assert!(!elsewhere.is_cancelled());
    // The older one's end leaves the newer in place.
    running.end(tenant, user, first);
    let (_, third) = running.start(tenant, user);
    assert!(newer.is_cancelled());
    running.end(tenant, user, second);
    assert!(!third.is_cancelled());
}

#[test]
fn options_need_their_collection_filter() {
    assert_eq!(
        options_collection(Some("filter[collection]=invoices")).unwrap(),
        "invoices"
    );
    for raw in [None, Some(""), Some("filter[collection]=")] {
        let error = options_collection(raw).unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    }
}
