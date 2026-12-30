#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::templates::tests::{field, model, paragraph, template};

fn pairs(list: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    list.iter().map(|(c, f)| ((*c).to_owned(), (*f).to_owned())).collect()
}

/// C13, C15: the include paths, the fieldsets and the fields used of every source: inlines,
/// to-one hops, a table's source, cells, sort and where, conditions, and the default name.
#[test]
fn fields_used_cover_every_source() {
    let item = template(json!([
        paragraph(field("number")),
        paragraph(field("customer.parent.name")),
        {"type": "table", "source": "lines", "columns": [
            {"header": [{"type": "text", "text": "Product"}], "cell": [field("product")]},
            {"header": [{"type": "text", "text": "Customer"}], "cell": [field("customer.name")]}
        ], "sort": [{"path": "qty", "direction": "desc"}]},
        {"type": "if", "when": {"path": "paid", "op": "eq", "value": true}, "then": [paragraph(field("total"))]},
        // Spec p6/18 R7, R10: a cell's field, and a checkbox's condition at the root and in a row.
        {"type": "grid", "columns": [{"fr": 1}], "rows": [{"cells": [{"blocks": [
            paragraph(field("issuedOn")),
            paragraph(json!({"type": "checkbox", "when": {"path": "count", "op": "gt", "value": 0}})),
            {"type": "table", "source": "lines", "columns": [{"header": [], "cell": [
                {"type": "checkbox", "when": {"path": "customer.parent", "op": "isNull"}}
            ]}]}
        ]}]}]}
    ]));
    let plan = read_plan(&model(), &item).unwrap();
    assert_eq!(plan.root, "invoices");
    assert_eq!(
        plan.include,
        ["customer", "customer.parent", "lines", "lines.customer"]
            .map(str::to_owned)
            .into()
    );
    assert!(plan.used.is_superset(&pairs(&[
        ("invoices", "number"),
        ("invoices", "customer"),
        ("customers", "parent"),
        ("customers", "name"),
        ("invoice-lines", "invoice"),
        ("invoice-lines", "product"),
        ("invoice-lines", "customer"),
        ("invoice-lines", "qty"),
        ("invoices", "paid"),
        ("invoices", "total"),
        ("invoices", "issuedOn"),
        ("invoices", "count"),
    ])));
    // A money value is one attribute: its currency travels in the object (spec p10/03 R36).
    assert!(plan.fieldsets["invoices"].contains("lines"), "{:?}", plan.fieldsets);
    assert!(plan.fieldsets["invoice-lines"].contains("customer"));
    // A cell path is read from the root through the table's source.
    assert!(
        plan.paths
            .iter()
            .any(|p| p.segments == ["lines", "customer", "name"] && p.node == "/body/2/columns/1/cell/0")
    );
    // No fileName: the default name reads the display field (here none is set).
    let uses: Vec<&str> = plan.uses.iter().map(|(node, _)| node.as_str()).collect();
    assert_eq!(uses[0], "/body/2", "the source's node is checked first: {uses:?}");
}
