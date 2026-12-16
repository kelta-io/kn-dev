#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::templates::plan::read_plan;
use crate::templates::tests::{field, model, paragraph, template};

fn amsterdam() -> TimeZone {
    time_zone("Europe/Amsterdam").unwrap()
}

/// R3, C19: every C0 and C1 control character but tab and line feed becomes U+FFFD.
#[test]
fn control_characters_become_replacement_characters() {
    assert_eq!(
        clean_text("a\u{0000}b\tc\nd\re\u{001B}f\u{007F}g\u{0085}h"),
        "a\u{FFFD}b\tc\nd\u{FFFD}e\u{FFFD}f\u{FFFD}g\u{FFFD}h"
    );
    assert_eq!(clean_text("#panic() $x$ *bold*"), "#panic() $x$ *bold*");
}

/// C14: a UTC instant becomes the local date-time with its offset, on both sides of the DST change.
#[test]
fn datetimes_become_local_with_their_offset_across_a_dst_change() {
    let zone = amsterdam();
    assert_eq!(
        local_datetime("2026-10-25T00:30:00Z", &zone).unwrap(),
        "2026-10-25T02:30:00+02:00"
    );
    assert_eq!(
        local_datetime("2026-10-25T01:30:00Z", &zone).unwrap(),
        "2026-10-25T02:30:00+01:00"
    );
    assert_eq!(
        local_datetime("2026-11-24T09:15:00.5Z", &zone).unwrap(),
        "2026-11-24T10:15:00.5+01:00"
    );
}

/// C14: the zone database is the bundled one, with its IANA release.
#[test]
fn the_bundled_database_is_used_never_the_host() {
    assert!(time_zone("Europe/Amsterdam").is_some());
    assert!(time_zone("Not/AZone").is_none());
    assert!(tzdb_release().len() >= 5, "{}", tzdb_release());
    assert_ne!(tzdb_release(), "unknown");
}

fn invoice() -> Value {
    json!({
        "data": {
            "type": "invoices", "id": "i1",
            "attributes": {
                "number": "INV-\u{0007}1", "total": {"amount": "1234.50", "currency": "EUR"}, "count": 3,
                "paid": true, "issuedOn": "2026-11-24", "dueAt": "2026-11-24T09:00:00Z",
                "notes": "<p>Thanks <b>a lot</b></p>"
            },
            "relationships": {
                "customer": {"data": {"type": "customers", "id": "c1"}},
                "lines": {"data": [{"type": "invoice-lines", "id": "l1"}, {"type": "invoice-lines", "id": "l2"}]}
            }
        },
        "included": [
            {"type": "customers", "id": "c1", "attributes": {"name": "Acme"}, "relationships": {"parent": {"data": null}}},
            {"type": "invoice-lines", "id": "l1", "attributes": {"product": "Bolt", "qty": 2}, "relationships": {}},
            {"type": "invoice-lines", "id": "l2", "attributes": {"product": "Nut", "qty": 5}, "relationships": {}}
        ]
    })
}

fn item() -> Map<String, Value> {
    template(json!([
        paragraph(field("number")),
        paragraph(field("total")),
        paragraph(field("count")),
        paragraph(field("paid")),
        paragraph(field("issuedOn")),
        paragraph(field("dueAt")),
        paragraph(field("customer.name")),
        paragraph(field("customer.parent.name")),
        {"type": "richText", "path": "notes"},
        {"type": "table", "source": "lines", "columns": [
            {"header": [{"type": "text", "text": "Product"}], "cell": [field("product")]},
            {"header": [{"type": "text", "text": "Qty"}], "cell": [field("qty")]}
        ]}
    ]))
}

/// C12, C13: each value typed, never formatted; a to-one null linkage shows nothing; to-many rows
/// are a list in their read order.
#[test]
fn values_are_typed_by_their_field() {
    let model = model();
    let plan = read_plan(&model, &item()).unwrap();
    let shaped = values(&model, &plan, &invoice(), &amsterdam(), Limits::default()).unwrap();
    let root = &shaped.values["root"]["fields"];
    assert_eq!(root["number"], json!({"type": "text", "value": "INV-\u{FFFD}1"}));
    assert_eq!(
        root["total"],
        json!({"type": "currency", "value": "1234.50", "currency": "EUR"})
    );
    assert_eq!(root["count"], json!({"type": "integer", "value": "3"}));
    assert_eq!(root["paid"], json!({"type": "boolean", "value": true}));
    assert_eq!(root["issuedOn"], json!({"type": "date", "value": "2026-11-24"}));
    assert_eq!(
        root["dueAt"],
        json!({"type": "datetime", "value": "2026-11-24T10:00:00+01:00"})
    );
    assert_eq!(
        root["customer"]["fields"]["name"],
        json!({"type": "text", "value": "Acme"})
    );
    assert_eq!(root["customer"]["fields"]["parent"], Value::Null);
    assert_eq!(root["notes"]["type"], "richText");
    let items = root["lines"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1]["fields"]["product"], json!({"type": "text", "value": "Nut"}));
    assert_eq!(items[1]["fields"]["qty"], json!({"type": "integer", "value": "5"}));
    assert_eq!(shaped.records.len(), 4);
}

/// C11: a set linkage whose target the snapshot lacks is `RecordHidden` at the node; a missing
/// to-many row is left out.
#[test]
fn a_hidden_to_one_target_is_record_hidden() {
    let model = model();
    let plan = read_plan(&model, &item()).unwrap();
    let mut document = invoice();
    let included = document["included"].as_array_mut().unwrap();
    included.retain(|r| r["id"] != "l2");
    let shaped = values(&model, &plan, &document, &amsterdam(), Limits::default()).unwrap();
    assert_eq!(
        shaped.values["root"]["fields"]["lines"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    document["included"].as_array_mut().unwrap().retain(|r| r["id"] != "c1");
    assert_eq!(
        values(&model, &plan, &document, &amsterdam(), Limits::default()),
        Err(ShapeError::RecordHidden {
            node: "/body/6/content/0".to_owned()
        })
    );
}

/// Generate step 7: rows, records and bytes, each with its limit.
#[test]
fn snapshot_limits() {
    let model = model();
    let plan = read_plan(&model, &item()).unwrap();
    let limit = |max_table_rows, max_records, max_bytes| Limits {
        max_table_rows,
        max_records,
        max_bytes,
    };
    let run = |limits| values(&model, &plan, &invoice(), &amsterdam(), limits);
    assert_eq!(
        run(limit(1, 100, 1 << 20)),
        Err(ShapeError::TooLarge {
            reason: "rows",
            limit: 1
        })
    );
    assert_eq!(
        run(limit(100, 3, 1 << 20)),
        Err(ShapeError::TooLarge {
            reason: "records",
            limit: 3
        })
    );
    assert_eq!(
        run(limit(100, 100, 100)),
        Err(ShapeError::TooLarge {
            reason: "bytes",
            limit: 100
        })
    );
}
