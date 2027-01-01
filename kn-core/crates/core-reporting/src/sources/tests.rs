#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::{Card, Wanted, card};
use crate::testing::{World, labels, problems, property, sales};

fn wanted<'a>(collection: &'a str, metrics: &'a [String], depth: usize) -> Wanted<'a> {
    Wanted {
        collection,
        metrics,
        depth,
        through: false,
        leave_out_personal: false,
    }
}

fn of(world: &World, wanted: Wanted<'_>) -> Option<Card> {
    let mut facts = world.check(&json!({})).1;
    loop {
        let (card, needs) = card(&facts, wanted);
        if needs.is_empty() {
            return card.map(|mut card| {
                let asked: Vec<_> = card.options.iter().map(|(_, asked)| asked.clone()).collect();
                card.label(labels(&asked));
                card
            });
        }
        world.facts(&needs, &mut facts);
    }
}

fn field<'v>(card: &'v Card, path: &str) -> Option<&'v Value> {
    let fields = card.attributes["fields"].as_array().unwrap();
    fields.iter().find(|field| field["path"] == path)
}

/// R3: the fields every record has are named in words; a question's card keeps their stored names,
/// which its recorded answers were given for (R45).
#[test]
fn every_records_own_fields_are_named() {
    let world = measured();
    let label = |through: bool, path: &str| {
        let asked = Wanted {
            through,
            ..wanted("deals", &[], 1)
        };
        field(&of(&world, asked).unwrap(), path).unwrap()["label"].clone()
    };
    assert_eq!(label(false, "createdAt"), "Created at");
    assert_eq!(label(false, "createdBy"), "Created by");
    assert_eq!(label(true, "createdAt"), "createdAt");
    // A workspace's own field without a name keeps the one it has.
    assert_eq!(label(false, "closedOn"), "closedOn");
}

const METRIC: &str = r#"{"metrics": [{"name": "won", "displayName": "Won deals", "collection": "deals",
    "measure": {"kind": "sum", "field": "amount.amount"}, "timeField": "closedOn", "synonyms": ["bookings"],
    "description": "What was won.", "dimensions": [{"field": "stage"}, {"field": "ownedBy", "label": "Seller"}]}]}"#;

fn measured() -> World {
    sales(&serde_json::from_str(METRIC).unwrap())
}

#[test]
fn what_a_card_says() {
    let names = ["won".to_owned()];
    let card = of(&measured(), wanted("deals", &names, 1)).unwrap();
    assert_eq!(card.attributes["collection"], "deals");
    assert_eq!(card.attributes["dateFields"][0], "closedOn");
    let stage = field(&card, "stage").unwrap();
    assert_eq!(stage["type"], "picklist");
    assert_eq!(stage["options"][1], json!({"value": "won", "label": "[won]"}));
    assert_eq!(field(&card, "amount").unwrap()["currency"], "USD");
    assert_eq!(
        field(&card, "amount").unwrap()["use"],
        json!(["value", "filter", "column"])
    );
    assert_eq!(field(&card, "fee").unwrap().get("currency"), None);
    assert_eq!(field(&card, "account").unwrap()["target"], "accounts");
    assert_eq!(field(&card, "account.region").unwrap()["label"], "account: region");
    assert!(field(&card, "account.parent.region").is_none());
    let metric = &card.attributes["metrics"][0];
    assert_eq!(
        (&metric["name"], &metric["label"]),
        (&json!("won"), &json!("Won deals"))
    );
    assert_eq!(metric["timeField"], "closedOn");
    assert_eq!(metric["dimensions"][1], json!({"field": "ownedBy", "label": "Seller"}));
}

#[test]
fn only_what_the_caller_reads() {
    let world = sales(&json!({"scopes": {"accounts": "none", "deals": {"hidden": ["stage"]}}}));
    let card = of(&world, wanted("deals", &[], 3)).unwrap();
    assert!(field(&card, "stage").is_none());
    assert!(field(&card, "account").is_some());
    assert!(!card.attributes.to_string().contains("account."));
    assert!(!card.attributes.to_string().contains("stage"));
    assert!(of(&world, wanted("accounts", &[], 3)).is_none());
    assert!(of(&world, wanted("users", &[], 3)).is_none(), "a system collection");
    assert!(of(&world, wanted("nothing", &[], 3)).is_none());
}

/// R16: a classified field, a reference shown by one, and everything about a user.
#[test]
fn personal_fields_are_left_out() {
    let changes: Value = serde_json::from_str(METRIC).unwrap();
    let mut json: Value = serde_json::from_str(crate::testing::SALES).unwrap();
    for collection in json["collections"].as_array_mut().unwrap() {
        let name = collection["name"].as_str().unwrap().to_owned();
        for field in collection["fields"].as_array_mut().unwrap() {
            let field_name = field["name"].as_str().unwrap();
            if [("accounts", "name"), ("deals", "notes")].contains(&(name.as_str(), field_name)) {
                field["classification"] = json!("pii");
            }
        }
    }
    json["metrics"] = changes["metrics"].clone();
    let world = World::read(&json);
    let names = ["won".to_owned()];
    let asked = Wanted {
        leave_out_personal: true,
        ..wanted("deals", &names, 2)
    };
    let card = of(&world, asked).unwrap();
    assert!(card.personal_left_out);
    for gone in [
        "notes",
        "account",
        "ownedBy",
        "ownedBy.email",
        "createdBy",
        "account.region",
    ] {
        assert!(field(&card, gone).is_none(), "{gone}");
    }
    assert_eq!(card.attributes["metrics"][0]["dimensions"].as_array().unwrap().len(), 1);
    assert!(field(&of(&world, wanted("deals", &names, 2)).unwrap(), "notes").is_some());
}

/// R3: whatever a card offers, the checker takes, for any reader.
#[test]
fn a_card_never_offers_what_the_checker_refuses() {
    for seed in 0..40 {
        let mut random = property::Random::new(seed);
        let mut changes = property::reader(&mut random);
        changes["metrics"] = serde_json::from_str::<Value>(METRIC).unwrap()["metrics"].clone();
        let world = sales(&changes);
        for collection in ["deals", "accounts", "budgets"] {
            let names = ["won".to_owned()];
            let Some(card) = of(&world, wanted(collection, &names, 3)) else {
                continue;
            };
            let mut datasets = Vec::new();
            for field in card.attributes["fields"].as_array().unwrap() {
                let path = field["path"].as_str().unwrap();
                let has = |name: &str| field["use"].as_array().unwrap().iter().any(|used| used == name);
                let open = field["type"] == "money" && field.get("currency").is_none();
                let rows = if open {
                    json!([{"key": "c", "field": format!("{path}.currency")}])
                } else {
                    json!([])
                };
                let count = json!([{"key": "n", "fn": "count"}]);
                if has("key") {
                    datasets.push(json!({"rows": [{"key": "k", "field": path}], "values": count}));
                }
                if has("value") {
                    let function = match field["type"].as_str().unwrap() {
                        "number" | "money" => "sum",
                        _ => "countDistinct",
                    };
                    datasets.push(json!({"rows": rows, "values": [{"key": "v", "fn": function, "field": path}]}));
                }
                if has("filter") {
                    // A record always has a node, so nothing asks whether it is empty.
                    let condition = if path.ends_with("orgNode") {
                        json!({"field": path, "op": "eq", "value": {"$user": "orgNode"}})
                    } else {
                        json!({"field": path, "op": "isnull", "value": false})
                    };
                    datasets.push(json!({"values": count, "filter": {"all": [condition]}}));
                }
                if has("column") {
                    datasets.push(json!({"kind": "records", "fields": [{"key": "f", "field": path}]}));
                }
            }
            for path in card.attributes["dateFields"].as_array().unwrap() {
                datasets.push(json!({"values": [{"key": "n", "fn": "count"}], "filter": {"all": [
                    {"field": path, "op": "within", "value": {"preset": "this-year"}}]}}));
            }
            for metric in card.attributes["metrics"].as_array().unwrap() {
                for dimension in metric["dimensions"].as_array().unwrap() {
                    datasets.push(json!({"rows": [{"key": "k", "field": dimension["field"]}],
                        "values": [{"key": "v", "metric": metric["name"]}]}));
                }
            }
            for mut dataset in datasets {
                dataset["key"] = json!("d");
                dataset["collection"] = json!(collection);
                let found = problems(&world, &json!({"schemaVersion": 1, "datasets": [dataset]}));
                assert!(found.is_empty(), "seed {seed}: {dataset} {found:?}");
            }
        }
    }
}
