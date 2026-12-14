#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::rules::{NOT_APPLICABLE, ROOT_TYPE_NOT_ALLOWED, row_problems};
use super::*;

fn record(value: Value) -> Record {
    value.as_object().cloned().unwrap_or_default()
}

/// R3: the first value in override, bought, default order; `false` is 0, `true` and `null` no
/// limit, an absent key or an array the next step.
#[test]
fn cap_reads_override_then_entitlement_then_default() {
    let key = "acc.records";
    assert_eq!(cap(None, None, key, Some(5)), (Some(5), LimitSource::Default));
    assert_eq!(cap(None, None, key, None), (None, LimitSource::Default));
    let bought = json!({"acc.records": 10});
    assert_eq!(
        cap(None, Some(&bought), key, Some(5)),
        (Some(10), LimitSource::Entitlement)
    );
    let lower = json!({"acc.records": 3});
    assert_eq!(
        cap(Some(&lower), Some(&bought), key, Some(5)),
        (Some(3), LimitSource::Override)
    );
    // An override of null lifts the cap whatever was bought (§5 Q5).
    let lifted = json!({"acc.records": null});
    assert_eq!(
        cap(Some(&lifted), Some(&bought), key, Some(5)),
        (None, LimitSource::Override)
    );
    let off = json!({"acc.records": false});
    assert_eq!(
        cap(Some(&off), Some(&bought), key, Some(5)),
        (Some(0), LimitSource::Override)
    );
    let on = json!({"acc.records": true});
    assert_eq!(cap(None, Some(&on), key, Some(5)), (None, LimitSource::Entitlement));
    // An array or another key is no value: the next step decides.
    let list = json!({"acc.records": ["a"]});
    assert_eq!(
        cap(Some(&list), Some(&bought), key, Some(5)),
        (Some(10), LimitSource::Entitlement)
    );
    let other = json!({"acc.other": 1});
    assert_eq!(cap(Some(&other), None, key, Some(5)), (Some(5), LimitSource::Default));
    // Clamped to 0..=1e9.
    let big = json!({"acc.records": 5_000_000_000_i64});
    assert_eq!(
        cap(Some(&big), None, key, None),
        (Some(MAX_LIMIT), LimitSource::Override)
    );
    let negative = json!({"acc.records": -4});
    assert_eq!(cap(Some(&negative), None, key, None), (Some(0), LimitSource::Override));
}

/// R2: a seat is an INTERNAL or PORTAL user that is ACTIVE, LOCKED or PENDING_ACTIVATION.
#[test]
fn seats_follow_type_and_status() {
    assert_eq!(seat_meter(Some("INTERNAL"), Some("ACTIVE")), Some(SEATS));
    assert_eq!(seat_meter(Some("INTERNAL"), Some("LOCKED")), Some(SEATS));
    assert_eq!(
        seat_meter(Some("PORTAL"), Some("PENDING_ACTIVATION")),
        Some(PORTAL_SEATS)
    );
    assert_eq!(seat_meter(Some("PORTAL"), Some("INACTIVE")), None);
    assert_eq!(seat_meter(Some("SERVICE"), Some("ACTIVE")), None);
    assert_eq!(seat_meter(Some("INTERNAL"), Some("ANONYMIZED")), None);
}

/// R1: collection and where only for records, never the root type, the default's range.
#[test]
fn row_problems_name_each_pointer() {
    let codes = |v: Value| -> Vec<(String, String)> {
        row_problems(&record(v))
            .into_iter()
            .map(|e| (e.field.unwrap_or_default(), e.code.unwrap_or_default()))
            .collect()
    };
    assert_eq!(
        codes(json!({"meter": "records", "nodeTypes": ["customer"], "default": 5})),
        [("collection".to_owned(), "required".to_owned())]
    );
    assert_eq!(
        codes(json!({"meter": "seats", "collection": "orders", "where": {"a": [1]}, "nodeTypes": ["c"]})),
        [
            ("collection".to_owned(), NOT_APPLICABLE.to_owned()),
            ("where".to_owned(), NOT_APPLICABLE.to_owned())
        ]
    );
    assert_eq!(
        codes(json!({"meter": "nodes", "nodeTypes": ["c", "root"], "default": null})),
        [("nodeTypes/1".to_owned(), ROOT_TYPE_NOT_ALLOWED.to_owned())]
    );
    assert_eq!(
        codes(json!({"meter": "nodes", "nodeTypes": ["c"], "default": -1})),
        [("default".to_owned(), "type".to_owned())]
    );
    assert!(codes(json!({"meter": "records", "collection": "orders", "nodeTypes": ["c"], "default": 0})).is_empty());
}

/// R7: in reach the refusal names the node, its limit and usage; above it, only the scope.
#[test]
fn refusal_hides_an_ancestors_numbers() {
    let quota = NodeQuota {
        id: Uuid::nil(),
        name: "orders".into(),
        label: "Orders".into(),
        meter: RECORDS.into(),
        collection: Some("orders".into()),
        matching: Vec::new(),
        node_types: vec!["customer".into()],
        entitlement: "acc.orders".into(),
        default: Some(2),
        message: None,
    };
    let node = Uuid::from_u128(9);
    let WriteError::Conflict { code, detail, meta } = exceeded(&quota, node, 2, 2, true) else {
        panic!("a conflict");
    };
    assert_eq!(code, QUOTA_EXCEEDED);
    assert_eq!(detail, "Quota 'Orders' allows 2; 2 in use");
    assert_eq!(
        Value::Object(meta),
        json!({"kind": "node", "quota": "orders", "entitlement": "acc.orders", "orgNode": node, "limit": 2, "used": 2})
    );
    let WriteError::Conflict { detail, meta, .. } = exceeded(&quota, node, 2, 2, false) else {
        panic!("a conflict");
    };
    assert_eq!(detail, "Quota 'Orders' is used up above your node");
    assert_eq!(
        Value::Object(meta),
        json!({"kind": "node", "quota": "orders", "entitlement": "acc.orders", "scope": "ancestor"})
    );
    assert_eq!(quota.counter(), format!("quota:{}", Uuid::nil()));
}
