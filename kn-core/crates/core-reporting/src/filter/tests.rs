#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use serde_json::json;

use super::{Operator, operators};
use crate::sources::{Wanted, card};
use crate::testing::{problems, sales};

/// Kn-dev spec p8/45 R12: what a card's field offers is what the checker takes on it, for every
/// field of every collection: on the field, or for an amount on its `.amount`.
#[test]
fn served_operators_are_the_admitted_ones() {
    let world = sales(&json!({}));
    let mut kinds = BTreeSet::new();
    for collection in ["deals", "accounts", "budgets"] {
        let mut facts = world.check(&json!({})).1;
        let wanted = Wanted {
            collection,
            metrics: &[],
            depth: 1,
            through: false,
            leave_out_personal: false,
        };
        let (attributes, served) = loop {
            let (card, needs) = card(&facts, wanted);
            if needs.is_empty() {
                let attributes = card.unwrap().attributes;
                let (served, needs) = operators(&attributes, &facts);
                assert!(needs.is_empty(), "a card's own fields are read already");
                break (attributes, served);
            }
            world.facts(&needs, &mut facts);
        };
        let fields = attributes["fields"].as_array().unwrap();
        assert_eq!(fields.len(), served.len());
        let refused = |path: &str, op: &str| {
            let definition = json!({"schemaVersion": 1, "datasets": [{"key": "main", "title": "Main",
                "collection": collection, "values": [{"key": "n", "fn": "count", "label": "N"}],
                "filter": {"all": [{"field": path, "op": op, "value": "x"}]}}]});
            let found = problems(&world, &definition);
            found.iter().any(|problem| problem.starts_with("REPORT_OPERATOR_"))
        };
        for (field, served) in fields.iter().zip(served) {
            let path = field["path"].as_str().unwrap();
            let money = field["type"] == "money";
            let amount = format!("{path}.amount");
            let taken: Vec<&str> = Operator::ALL
                .iter()
                .map(|op| op.as_str())
                .chain(["within"])
                .filter(|op| !refused(path, op) || money && !refused(&amount, op))
                .collect();
            assert_eq!(served, taken, "{collection} {path}");
            kinds.insert(field["type"].as_str().unwrap().to_owned());
        }
        // Only the route adds them.
        assert!(fields.iter().all(|field| field.get("operators").is_none()));
    }
    assert!(kinds.contains("money") && kinds.contains("reference"), "{kinds:?}");
    let source = include_str!("../ask.rs");
    assert!(!source.contains("operators("), "a question reads no operators");
}
