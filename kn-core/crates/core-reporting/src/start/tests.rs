#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::{listed, starts};
use crate::sources::{Wanted, card};
use crate::testing::{World, labels, merge, problems, property, sales};

fn metrics() -> Value {
    let metric = |name: &str, field: &str, time: Value| {
        json!({"name": name, "displayName": name, "collection": "deals", "timeField": time,
            "measure": {"kind": "sum", "field": field}, "description": "What was won."})
    };
    json!({"metrics": [metric("won", "amount.amount", json!("closedOn")), metric("fees", "fee.amount", json!("closedOn"))]})
}

/// The attributes of a collection's card as it is served, and what each start is.
fn of(world: &World, collection: &str) -> Option<(Value, Option<Value>, Vec<Option<Value>>)> {
    let mut facts = world.check(&json!({})).1;
    let names = ["won".to_owned(), "fees".to_owned()];
    let names = if collection == "deals" { &names[..] } else { &[] };
    let wanted = Wanted {
        collection,
        metrics: names,
        depth: 1,
        through: false,
        leave_out_personal: false,
    };
    let attributes = loop {
        let (card, needs) = card(&facts, wanted);
        if needs.is_empty() {
            let mut card = card?;
            let asked: Vec<_> = card.options.iter().map(|(_, asked)| asked.clone()).collect();
            card.label(labels(&asked));
            break card.attributes;
        }
        world.facts(&needs, &mut facts);
    };
    loop {
        let (own, metrics, needs) = starts(&attributes, &facts);
        if needs.is_empty() {
            return Some((attributes, own, metrics));
        }
        world.facts(&needs, &mut facts);
    }
}

/// R2: whoever asks, what a report begins with is valid for them.
#[test]
fn every_start_is_valid() {
    let mut made = 0;
    for seed in 0..40 {
        let mut changes = property::reader(&mut property::Random::new(seed));
        merge(&mut changes, &metrics());
        let world = sales(&changes);
        for collection in ["deals", "accounts", "budgets"] {
            let Some((_, own, metrics)) = of(&world, collection) else {
                continue;
            };
            assert!(own.is_some(), "seed {seed}: anyone can count {collection}");
            for start in own.into_iter().chain(metrics.into_iter().flatten()) {
                made += 1;
                // Its currency is no declared dimension of a metric: a notice, and still sound.
                let found = problems(&world, &start);
                let noticed = found
                    .iter()
                    .all(|problem| problem.starts_with("METRIC_DIMENSION_NOT_DECLARED"));
                assert!(
                    noticed && world.check(&start).0.valid(),
                    "seed {seed}: {start} {found:?}"
                );
            }
        }
    }
    assert!(made > 60, "{made}");
}

#[test]
fn what_a_start_is() {
    let (_, own, metrics) = of(&sales(&metrics()), "deals").unwrap();
    let own = own.unwrap();
    let dataset = &own["datasets"][0];
    assert_eq!(
        dataset["rows"],
        json!([{"key": "month", "field": "closedOn", "bucket": "month"}])
    );
    // Nothing is left out before the person says so.
    assert!(dataset.get("filter").is_none(), "{dataset}");
    assert_eq!(dataset["values"][0]["fn"], "count");
    assert_eq!(
        metrics[0].as_ref().unwrap()["datasets"][0]["values"][0]["metric"],
        "won"
    );
    // Amounts in any currency are split by it.
    assert_eq!(
        metrics[1].as_ref().unwrap()["datasets"][0]["columns"],
        json!([{"key": "currency", "field": "fee.currency"}])
    );
}

/// R2: every collection has an `erasedAt`, listed before its own dates; no report is about it.
#[test]
fn erasures_are_no_default_date() {
    let world = sales(&metrics());
    let (mut attributes, ..) = of(&world, "deals").unwrap();
    let dates = attributes["dateFields"].as_array_mut().unwrap();
    dates.insert(0, json!("erasedAt"));
    let mut facts = world.check(&json!({})).1;
    let own = loop {
        let (own, _, needs) = starts(&attributes, &facts);
        if needs.is_empty() {
            break own.unwrap();
        }
        world.facts(&needs, &mut facts);
    };
    assert_eq!(own["datasets"][0]["rows"][0]["field"], "closedOn");
}

/// R2, 03-ai R45: a card, which is what a question sends, has no start; only the route adds one.
#[test]
fn start_never_reaches_the_model() {
    let (attributes, own, _) = of(&sales(&metrics()), "deals").unwrap();
    assert!(own.is_some());
    assert!(!attributes.to_string().contains("\"start\""), "{attributes}");
    let source = include_str!("../ask.rs");
    assert!(!source.contains("start::"), "a question reads no start");
}

/// R2: the list names what a report may be about, and nothing else of it.
#[test]
fn listed_as_the_caller_reads() {
    let mut changes = metrics();
    changes["scopes"] = json!({"accounts": "none"});
    let world = sales(&changes);
    let of = |collection: &str| {
        let mut facts = world.check(&json!({})).1;
        loop {
            let (found, needs) = listed(&facts, collection, &["won".to_owned()]);
            if needs.is_empty() {
                return found;
            }
            world.facts(&needs, &mut facts);
        }
    };
    assert_eq!(
        of("deals").unwrap(),
        json!({"name": "deals", "label": "Deals",
            "metrics": [{"name": "won", "label": "won", "description": "What was won."}]})
    );
    assert_eq!(
        of("budgets").unwrap()["metrics"],
        json!([]),
        "a metric of another collection"
    );
    for closed in ["accounts", "users", "nothing"] {
        assert!(of(closed).is_none(), "{closed}");
    }
}
