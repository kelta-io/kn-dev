#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::{About, Direction, Fact, Gathered, Rules};
use crate::testing::{World, sales};

fn rules(min_records: u64) -> Rules {
    Rules {
        min_records,
        max_facts: 120,
        leave_out_personal: false,
        datasets: None,
    }
}

pub(crate) fn gathered(world: &World, datasets: &Value, rules: &Rules) -> Gathered {
    let definition = json!({"schemaVersion": 1, "datasets": datasets});
    let (checked, facts) = world.check(&definition);
    let sound = checked.sound.unwrap_or_else(|| panic!("{:?}", checked.problems));
    let mut reads = world.memory();
    let given = serde_json::Map::new();
    let run = crate::run::noting(&sound, &given, None, &facts, &mut reads, Some(rules));
    futures::executor::block_on(run).unwrap().1.unwrap()
}

fn one(world: &World, dataset: &Value, rules: &Rules) -> Vec<Fact> {
    let mut whole = json!({"key": "d", "collection": "deals", "values": [{"key": "n", "fn": "count"}]});
    crate::testing::merge(&mut whole, dataset);
    if whole["kind"] == "records" {
        whole.as_object_mut().unwrap().remove("values");
    }
    gathered(world, &json!([whole]), rules).facts
}

/// `about label=value` of each fact.
fn told(facts: &[Fact]) -> Vec<String> {
    facts
        .iter()
        .map(|fact| {
            let label: Vec<&str> = fact.label.iter().map(|part| part.sent.as_str()).collect();
            let value = match &fact.value {
                Value::Object(money) => format!("{} {}", money["amount"], money["currency"]).replace('"', ""),
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            format!("{:?} {}={value}", fact.kind, label.join("/"))
        })
        .collect()
}

fn of<'f>(facts: &'f [Fact], label: &str) -> &'f Fact {
    let found = facts
        .iter()
        .find(|fact| fact.label.first().is_some_and(|part| part.sent == label));
    found.unwrap_or_else(|| panic!("no {label} in {:?}", told(facts)))
}

#[test]
fn which_facts() {
    let world = sales(&json!({}));
    let by_stage = json!({"totals": ["rows"], "rows": [{"key": "s", "field": "stage"}],
        "values": [{"key": "sum", "fn": "sum", "field": "amount"}]});
    let facts = one(&world, &by_stage, &rules(1));
    let total = facts.iter().find(|fact| fact.kind == About::Total).unwrap();
    assert_eq!(total.value, json!({"amount": "1180.75", "currency": "USD"}));
    let won = of(&facts, "[won]");
    assert!(won.highest && !won.lowest, "{won:?}");
    assert!(won.share.is_some());
    assert_eq!(facts[0].code, "f1");

    // A period: the first, the last that has ended, and the way between.
    let by_month = json!({"rows": [{"key": "m", "field": "closedOn", "bucket": "quarter"}],
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"preset": "this-year"}}]}});
    let facts = one(&world, &by_month, &rules(1));
    let last = facts.iter().find(|fact| fact.running);
    assert!(last.is_none_or(|fact| fact.kind == About::Period), "{:?}", told(&facts));
    assert!(
        facts.iter().all(|fact| fact.share.is_none()),
        "a month is no part of a year to name"
    );

    // Against the time before: which way, and whose doing.
    let compared = json!({"totals": ["rows"], "rows": [{"key": "a", "field": "account.region"}], "compare": "previous-year",
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"preset": "this-year"}}]}});
    let facts = one(&world, &compared, &rules(1));
    let total = facts.iter().find(|fact| fact.kind == About::Total).unwrap();
    assert_eq!(total.direction, Some(Direction::Rose));
    let north = of(&facts, "[north]");
    assert_eq!((north.previous.is_some(), north.change.is_some()), (true, true));
}

/// What a trend ends on is the last period that is over.
#[test]
fn a_trend_ends_on_a_whole_period() {
    let world = sales(&json!({}));
    let by_month = json!({"rows": [{"key": "m", "field": "closedOn", "bucket": "month"}],
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-07-01"}}]}});
    let facts = one(&world, &by_month, &rules(1));
    let trend = facts.iter().find(|fact| fact.kind == About::Trend).unwrap();
    let key = |parts: &[super::Part]| parts[0].key["value"].as_str().unwrap()[..7].to_owned();
    assert_eq!(
        (key(&trend.from), key(&trend.label)),
        ("2026-01".to_owned(), "2026-05".to_owned())
    );
    assert!(!trend.running);
    // A date's key has no label (p11/01 R35); the model still reads which month.
    assert_eq!(trend.label[0].key.get("label"), None);
    assert_eq!(trend.sent()["label"], "2026-05-01 (month)");
}

#[test]
fn never_records() {
    let world = sales(&json!({}));
    let list = json!({"kind": "records", "fields": [{"key": "n", "field": "name"}]});
    assert_eq!(one(&world, &list, &rules(1)), Vec::new());
    let hidden = gathered(
        &sales(&json!({"scopes": {"deals": {"hidden": ["stage"]}}})),
        &json!([{"key": "d", "collection": "deals", "rows": [{"key": "s", "field": "stage"}],
            "values": [{"key": "n", "fn": "count"}]}]),
        &rules(1),
    );
    assert!(hidden.partial);
}

#[test]
fn a_unique_key_is_records() {
    let world = sales(&json!({}));
    let by_name = json!({"rows": [{"key": "k", "field": "name"}]});
    assert_eq!(one(&world, &by_name, &rules(1)), Vec::new());
    // The name of a related record is a group, not a record of this collection.
    let by_account = json!({"rows": [{"key": "k", "field": "account.name"}]});
    assert!(!one(&world, &by_account, &rules(1)).is_empty());
}

#[test]
fn few_records_make_no_fact() {
    let world = sales(&json!({}));
    let by_stage = json!({"totals": ["rows"], "rows": [{"key": "s", "field": "stage"}]});
    let all = one(&world, &by_stage, &rules(1));
    let some = one(&world, &by_stage, &rules(3));
    assert!(all.len() > some.len());
    // Eleven deals: seven won, two lost, one open, one without a stage. The four left out are
    // enough to stay unnamed together.
    assert_eq!(told(&some), ["Total =11", "Group [won]=7"]);
    // At five they are not, so the only group told would give them away.
    assert_eq!(told(&one(&world, &by_stage, &rules(5))), ["Total =11"]);
    assert_eq!(one(&world, &by_stage, &rules(12)), Vec::new());
}

/// Few records before are as private as few now.
#[test]
fn few_records_before_make_no_fact() {
    let world = sales(&json!({}));
    let compared = json!({"compare": "previous-year",
        "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-07-01"}}]}});
    assert_eq!(told(&one(&world, &compared, &rules(2))), ["Total =7"]);
    assert_eq!(one(&world, &compared, &rules(3)), Vec::new(), "two deals a year before");
}

#[test]
fn one_records_value_makes_no_fact() {
    let world = sales(&json!({}));
    for function in ["min", "max", "median"] {
        let value = json!({"values": [{"key": "v", "fn": function, "field": "score"},
            {"key": "twice", "calc": {"expression": "v * 2"}}]});
        assert_eq!(one(&world, &value, &rules(1)), Vec::new(), "{function}");
    }
    let average = json!({"values": [{"key": "v", "fn": "avg", "field": "score"}]});
    assert_eq!(one(&world, &average, &rules(1)).len(), 1);
}

#[test]
fn one_currency() {
    let world = sales(&json!({}));
    let fees = json!({"rows": [{"key": "c", "field": "fee.currency"}, {"key": "s", "field": "stage"}],
        "values": [{"key": "v", "fn": "sum", "field": "fee"}]});
    for fact in one(&world, &fees, &rules(1)) {
        assert!(!fact.highest && !fact.lowest && fact.share.is_none(), "{fact:?}");
    }
}

/// R32: a code in the place of a personal label, the same in every table, and no fact of a value
/// measured on a personal field.
#[test]
fn personal_labels_are_codes() {
    let world = sales(&json!({}));
    let rules = Rules {
        leave_out_personal: true,
        ..rules(1)
    };
    let by_owner = |key: &str| {
        json!({"key": key, "collection": "deals", "rows": [{"key": "o", "field": "ownedBy"}],
        "values": [{"key": "n", "fn": "count"}]})
    };
    let facts = gathered(&world, &json!([by_owner("a"), by_owner("b")]), &rules).facts;
    let sent = Value::Array(facts.iter().map(Fact::sent).collect()).to_string();
    for private in ["Ada", "Moss", "example.com", "0000000000b1", "[usr", "ownedBy\":"] {
        assert!(!sent.contains(private), "{private} in {sent}");
    }
    let codes = |key: &str| -> Vec<(String, Value)> {
        let own = facts
            .iter()
            .filter(|fact| fact.dataset == key && !fact.label.is_empty());
        own.map(|fact| (fact.label[0].sent.clone(), fact.label[0].key["value"].clone()))
            .collect()
    };
    assert_eq!(codes("a"), codes("b"));
    assert!(codes("a").iter().all(|(code, _)| code.starts_with("Group ")));
    let measured = json!({"values": [{"key": "v", "fn": "countDistinct", "field": "ownedBy"}]});
    assert_eq!(one(&world, &measured, &rules), Vec::new());
}

#[test]
fn cap() {
    let world = sales(&json!({}));
    let table = |key: &str| {
        json!({"key": key, "collection": "deals", "totals": ["rows"], "rows": [{"key": "s", "field": "stage"}],
        "values": [{"key": "n", "fn": "count"}]})
    };
    let rules = Rules {
        max_facts: 3,
        ..rules(1)
    };
    let facts = gathered(&world, &json!([table("a"), table("b")]), &rules).facts;
    assert_eq!(told(&facts), ["Total =11", "Group [won]=7", "Total =11"]);
    let only = Rules {
        datasets: Some(vec!["b".into()]),
        ..rules
    };
    assert!(
        gathered(&world, &json!([table("a"), table("b")]), &only)
            .facts
            .iter()
            .all(|fact| fact.dataset == "b")
    );
}

/// A blend's figures are its members', and so are the records behind them.
#[test]
fn a_blend_is_counted_by_its_members() {
    let world = sales(&json!({}));
    let datasets = json!([
        {"key": "a", "collection": "deals", "rows": [{"key": "r", "field": "account.region"}],
            "values": [{"key": "n", "fn": "count"}]},
        {"key": "b", "collection": "budgets", "rows": [{"key": "r", "field": "region"}],
            "values": [{"key": "p", "fn": "count"}]},
        {"key": "both", "kind": "blend", "of": ["a", "b"], "on": [["r", "r"]],
            "values": [{"key": "n", "from": {"dataset": "a", "value": "n"}}, {"key": "p", "from": {"dataset": "b", "value": "p"}}, {"key": "rate", "calc": {"expression": "n / p"}}]}
    ]);
    let rules = Rules {
        datasets: Some(vec!["both".into()]),
        ..rules(3)
    };
    for fact in gathered(&world, &datasets, &rules).facts {
        assert_ne!(fact.measure["key"], "p", "{fact:?}");
        assert_ne!(fact.measure["key"], "rate", "{fact:?}");
    }
}
