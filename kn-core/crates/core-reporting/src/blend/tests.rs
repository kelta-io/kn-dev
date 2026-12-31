#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{merge, problems, sales, table};

/// Budgets beside the won deals of 2026 by region and month.
fn beside(changes: &Value) -> Value {
    let mut definition = json!({"schemaVersion": 1, "datasets": [
        {"key": "plan", "collection": "budgets", "totals": ["rows"],
         "rows": [{"key": "region", "field": "region"}, {"key": "month", "field": "month", "bucket": "month"}],
         "values": [{"key": "planned", "fn": "sum", "field": "planned.amount"}]},
        {"key": "real", "collection": "deals", "totals": ["rows"],
         "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"},
            {"field": "closedOn", "op": "within", "value": {"from": "2026-01-01", "to": "2026-04-01"}}]},
         "rows": [{"key": "when", "field": "closedOn", "bucket": "month"}, {"key": "where", "field": "account.region"}],
         "values": [{"key": "booked", "fn": "sum", "field": "amount.amount"}]},
        {"key": "both", "kind": "blend", "of": ["plan", "real"], "on": [["region", "where"], ["month", "when"]],
         "values": [{"key": "planned", "from": {"dataset": "plan", "value": "planned"}},
            {"key": "booked", "from": {"dataset": "real", "value": "booked"}},
            {"key": "gap", "calc": {"expression": "booked - planned"}}]},
    ]});
    merge(&mut definition["datasets"][2], changes);
    definition
}

fn blended(world: &Value, definition: &Value) -> Value {
    let result = sales(world).run(definition, &json!({})).unwrap();
    result["datasets"][2].clone()
}

/// R15: `all` keeps the rows of every member, `first` those of the first; keys meet by value,
/// whatever their order in each member.
#[test]
fn all_and_first() {
    let all = blended(&json!({}), &beside(&json!({})));
    assert_eq!(
        table(&all),
        [
            "total",
            "north,2026-01-01: 120.00 USD 100.00 USD -20.00 USD",
            "north,2026-02-01: - - -",
            "north,2026-03-01: - - -",
            "south,2026-01-01: 200.00 USD 250.50 USD 50.50 USD",
            "south,2026-02-01: 50.00 USD - -",
            "south,2026-03-01: - - -",
            "east,2026-01-01: - - -",
            "east,2026-02-01: - - -",
            "east,2026-03-01: - 40.25 USD -",
            "total: 370.00 USD 390.75 USD 20.75 USD",
        ]
    );
    let first = blended(&json!({}), &beside(&json!({"join": "first"})));
    assert_eq!(
        table(&first),
        [
            "total",
            "north,2026-01-01: 120.00 USD 100.00 USD -20.00 USD",
            "north,2026-02-01: - - -",
            "south,2026-01-01: 200.00 USD 250.50 USD 50.50 USD",
            "south,2026-02-01: 50.00 USD - -",
            "total: 370.00 USD 390.75 USD 20.75 USD",
        ]
    );
    assert_eq!(first["rowKeys"][0]["key"], "region");
}

/// R15: every row key is matched once, with one of its own type and bucket.
#[test]
fn key_types() {
    let world = sales(&json!({}));
    let of = |changes: Value| problems(&world, &beside(&changes));
    assert!(of(json!({})).is_empty());
    for on in [
        json!([["region", "when"], ["month", "where"]]),
        json!([["region", "where"]]),
        json!([["region", "where"], ["region", "when"]]),
    ] {
        let found = of(json!({"on": on}));
        assert!(
            !found.is_empty() && found.iter().all(|p| p.starts_with("REPORT_BLEND_KEYS")),
            "{on}: {found:?}"
        );
    }
    let mut quarters = beside(&json!({}));
    quarters["datasets"][1]["rows"][0]["bucket"] = json!("quarter");
    assert!(problems(&world, &quarters)[0].starts_with("REPORT_BLEND_KEYS"));
    // A member needs rows and no columns, and is no blend itself.
    let mut wide = beside(&json!({}));
    wide["datasets"][1]["columns"] = json!([{"key": "s", "field": "stage"}]);
    assert!(problems(&world, &wide)[0].starts_with("REPORT_BLEND_MEMBER"));
    assert!(of(json!({"of": ["plan", "nothing"]}))[0].starts_with("REPORT_KEY_UNKNOWN"));
}

/// R15: a calculation over the blended values, totals and running totals included.
#[test]
fn calc_over_blend() {
    let more = beside(&json!({"values": [
        {"key": "planned", "from": {"dataset": "plan", "value": "planned"}},
        {"key": "share", "calc": {"fn": "shareOf", "value": "planned", "of": "column"}},
        {"key": "rank", "calc": {"fn": "rank", "value": "planned"}}], "join": "first"}));
    assert_eq!(
        table(&blended(&json!({}), &more)),
        [
            "total",
            "north,2026-01-01: 120.00 USD 0.324324 1",
            "north,2026-02-01: - - -",
            "south,2026-01-01: 200.00 USD 0.540541 1",
            "south,2026-02-01: 50.00 USD 0.135135 2",
            "total: 370.00 USD 1 -",
        ]
    );
}

/// R33: a closed or refused member takes its values, and what uses them, away.
#[test]
fn closed_member() {
    let closed = blended(&json!({"scopes": {"budgets": "none"}}), &beside(&json!({})));
    assert_eq!(closed["hidden"], json!({"rows": 0, "columns": 0, "values": 2}));
    let values: Vec<&Value> = closed["values"].as_array().unwrap().iter().map(|v| &v["key"]).collect();
    assert_eq!(json!(values), json!(["booked"]));
    assert_eq!(table(&closed)[1], "2026-01-01,north: 100.00 USD");
    let refused = blended(
        &json!({"scopes": {"deals": {"hidden": ["stage"]}}}),
        &beside(&json!({})),
    );
    assert_eq!(refused["hidden"]["values"], 2);
    let gone = blended(
        &json!({"scopes": {"deals": "none", "budgets": "none"}}),
        &beside(&json!({})),
    );
    assert_eq!(gone["status"], "noAccess");
}
