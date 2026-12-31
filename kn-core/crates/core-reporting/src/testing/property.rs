//! Random reports over random rows (kn-dev spec p11/01 R52), for a database test to compare
//! Postgres with [`super::Memory`]. A case is a function of its seed, so a failure is run again
//! alone. The values are drawn from small pools, so groups meet, and hold what tends to differ
//! between two readings: empty values, amounts of several currencies, records that name a record
//! the reader cannot open, moments beside midnight and the change of the clocks, letters with
//! accents.

use serde_json::{Map, Value, json};

use super::registry;

const ADA: &str = "00000000-0000-4000-8000-0000000000b1";
const BO: &str = "00000000-0000-4000-8000-0000000000b2";
const ACCOUNTS: u64 = 14;
const DEALS: u64 = 120;

/// A small seeded generator (SplitMix64).
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, end: u64) -> u64 {
        self.next() % end
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[usize::try_from(self.next()).unwrap_or(usize::MAX) % of.len()].clone()
    }

    /// Between 1 and `most` different ones of `of`.
    fn some<T: Clone + PartialEq>(&mut self, of: &[T], most: u64) -> Vec<T> {
        let mut out = Vec::new();
        for _ in 0..=self.below(most) {
            let one = self.pick(of);
            if !out.contains(&one) {
                out.push(one);
            }
        }
        out
    }

    fn decimal(&mut self, whole: u64, places: u32) -> String {
        let sign = if self.one_in(8) { "-" } else { "" };
        let width = places as usize;
        format!("{sign}{}.{:0width$}", self.below(whole), self.below(10_u64.pow(places)))
    }

    fn day(&mut self) -> String {
        let year = self.pick(&[2025, 2026, 2026]);
        format!("{year}-{:02}-{:02}", 1 + self.below(12), 1 + self.below(28))
    }

    fn moment(&mut self) -> String {
        if self.one_in(4) {
            return self
                .pick(&[
                    "2026-03-29T00:59:59Z",
                    "2026-03-29T01:00:00Z",
                    "2026-03-08T07:00:00Z",
                    "2026-10-25T00:30:00Z",
                    "2026-10-25T01:30:00Z",
                    "2025-12-31T23:30:00Z",
                    "2026-01-01T04:59:59.999999Z",
                ])
                .to_owned();
        }
        format!("{}T{:02}:{:02}:00Z", self.day(), self.below(24), self.below(60))
    }
}

fn account(n: u64) -> String {
    format!("00000000-0000-4000-8000-0000000a{n:04}")
}

/// Rows without the members that are empty.
fn row(members: Value) -> Value {
    let Value::Object(members) = members else {
        return members;
    };
    Value::Object(members.into_iter().filter(|(_, value)| !value.is_null()).collect())
}

/// Random accounts and deals, as changes to the world `sales.json`.
pub fn rows(random: &mut Random) -> Value {
    let accounts: Vec<Value> = (0..ACCOUNTS)
        .map(|n| {
            let region = random.pick(&[json!("north"), json!("south"), json!("east"), Value::Null]);
            let grade = random.pick(&[json!("a"), json!("B"), json!("é"), json!("Zoë"), Value::Null]);
            let staff = (!random.one_in(5)).then(|| random.below(9) * 10);
            let parent = (n > 0 && !random.one_in(3)).then(|| account(random.below(n)));
            let owner = random.pick(&[json!(ADA), json!(BO), Value::Null]);
            row(json!({
                "id": account(n), "name": format!("Account {n}"), "region": region, "grade": grade,
                "staff": staff, "parent": parent, "ownedBy": owner,
            }))
        })
        .collect();
    let deals: Vec<Value> = (0..DEALS)
        .map(|n| {
            let stage = random.pick(&[json!("open"), json!("won"), json!("lost"), Value::Null]);
            let amount = (!random.one_in(6)).then(|| json!({"amount": random.decimal(900, 2), "currency": "USD"}));
            let fee = (!random.one_in(4)).then(|| {
                let currency = random.pick(&["EUR", "USD", "GBP"]);
                json!({"amount": random.decimal(50, 2), "currency": currency})
            });
            let discount = (!random.one_in(4)).then(|| random.decimal(2, 4));
            let score = (!random.one_in(5)).then(|| i64::try_from(random.below(12)).unwrap_or(0) - 3);
            let closed = (!random.one_in(6)).then(|| random.day());
            let seen = (!random.one_in(6)).then(|| random.moment());
            let renewal = random.pick(&[json!(true), json!(false), Value::Null]);
            let account = (!random.one_in(6)).then(|| account(random.below(ACCOUNTS)));
            let owner = random.pick(&[json!(ADA), json!(BO), Value::Null]);
            let name = random.pick(&["Ärger", "alpha", "Alpha", "beta", "50% off", "a_b", "Zulu"]);
            row(json!({
                "id": format!("00000000-0000-4000-8000-0000000d{n:04}"), "name": name, "stage": stage,
                "amount": amount, "fee": fee, "discount": discount, "score": score, "closedOn": closed,
                "seenAt": seen, "renewal": renewal, "account": account, "ownedBy": owner,
                "createdAt": format!("2026-06-01T00:{:02}:{:02}Z", n / 60, n % 60),
            }))
        })
        .collect();
    json!({"records": {"accounts": accounts, "deals": deals}})
}

/// Random scopes, zone and moment, as changes to a world.
pub fn reader(random: &mut Random) -> Value {
    let ada = registry()
        .get("users")
        .map(|users| users.prefixes.wire("users", ADA))
        .unwrap_or_default();
    let owned = json!({"rows": {"ownedBy": {"eq": ada}}});
    let mut deals = random.pick(&[
        json!({}),
        json!({}),
        owned.clone(),
        json!({"rows": {"score": {"gte": 2}}}),
    ]);
    let mut accounts = random.pick(&[
        json!({}),
        json!({}),
        owned.clone(),
        json!({"rows": {"region": {"in": ["north", "south"]}}}),
        json!("none"),
    ]);
    if random.one_in(4) {
        deals["hidden"] = json!([random.pick(&["stage", "amount", "score", "closedOn", "account"])]);
    }
    if random.one_in(4) && accounts.is_object() {
        accounts["hidden"] = json!([random.pick(&["region", "staff", "parent"])]);
    }
    let zone = random.pick(&["UTC", "Europe/Berlin", "America/New_York", "Asia/Kolkata"]);
    json!({"scopes": {"deals": deals, "accounts": accounts}, "clock": {"timeZone": zone}})
}

fn range(random: &mut Random) -> Value {
    random.pick(&[
        json!({"preset": "this-year"}),
        json!({"preset": "last-half"}),
        json!({"preset": "30d"}),
        json!({"from": "2026-01-01", "to": "2026-07-01"}),
        json!({"from": "2026-03-20", "to": "2026-04-05"}),
    ])
}

fn condition(random: &mut Random) -> Value {
    let (field, op, value) = random.pick(&[
        ("stage", "eq", json!("won")),
        ("stage", "neq", json!("lost")),
        ("stage", "in", json!(["won", "open"])),
        ("renewal", "eq", json!(true)),
        ("renewal", "neq", json!(true)),
        ("score", "gte", json!(3)),
        ("score", "neq", json!(3)),
        ("score", "isnull", json!(true)),
        ("discount", "lt", json!("0.75")),
        ("amount.amount", "gt", json!("100")),
        ("fee.currency", "eq", json!("EUR")),
        ("name", "icontains", json!("AL")),
        ("name", "starts", json!("50%")),
        ("name", "contains", json!("_")),
        ("closedOn", "gte", json!("2026-02-10")),
        ("seenAt", "lt", json!("2026-06-01T00:00:00Z")),
        ("account.region", "eq", json!("north")),
        ("account.region", "neq", json!("north")),
        ("account.region", "isnull", json!(true)),
        ("account", "isnull", json!(false)),
        ("account.staff", "lte", json!(40)),
        ("account.parent.region", "eq", json!("south")),
        ("ownedBy", "eq", json!({"$user": "id"})),
        ("account.ownedBy", "eq", json!({"$user": "id"})),
    ]);
    json!({"field": field, "op": op, "value": value})
}

fn filter(random: &mut Random, depth: u32) -> Value {
    let parts: Vec<Value> = (0..=random.below(2))
        .map(|_| {
            if depth > 0 && random.one_in(3) {
                filter(random, depth - 1)
            } else {
                condition(random)
            }
        })
        .collect();
    let kind = random.pick(&["all", "all", "any"]);
    json!({ kind: parts })
}

/// A report key for `field`, bucketed when it must be.
fn key(random: &mut Random, name: String, field: &str) -> Value {
    let mut key = json!({"key": name, "field": field});
    match field {
        "closedOn" => key["bucket"] = json!(random.pick(&["week", "month", "quarter", "year", "auto"])),
        "seenAt" => key["bucket"] = json!(random.pick(&["day", "week", "month", "quarter", "auto"])),
        "score" if !random.one_in(3) => key["bucket"] = json!({"edges": [0, 3, 6]}),
        "discount" => key["bucket"] = json!({"edges": ["0", "0.5", "1.25"]}),
        _ => {}
    }
    key
}

fn value(random: &mut Random, name: String) -> Value {
    let (function, field) = match random.below(8) {
        0 | 1 => ("count", None),
        2 => (
            "countDistinct",
            Some(random.pick(&["account", "stage", "name", "account.region", "score", "closedOn"])),
        ),
        3 => (
            random.pick(&["min", "max"]),
            Some(random.pick(&["closedOn", "seenAt", "name", "score", "amount.amount"])),
        ),
        _ => (
            random.pick(&["sum", "avg", "min", "max", "median", "percentile"]),
            Some(random.pick(&["amount.amount", "score", "discount", "account.staff", "fee.amount"])),
        ),
    };
    let mut value = json!({"key": name, "fn": function});
    if let Some(field) = field {
        value["field"] = json!(field);
    }
    if function == "percentile" {
        value["p"] = json!(random.pick(&[10, 75, 90]));
    }
    if field == Some("fee.amount") {
        value["filter"] = json!({"all": [{"field": "fee.currency", "op": "eq", "value": "EUR"}]});
    } else if random.one_in(4) {
        value["filter"] = filter(random, 0);
    }
    value
}

const KEYS: [&str; 15] = [
    "stage",
    "renewal",
    "closedOn",
    "seenAt",
    "score",
    "discount",
    "name",
    "account",
    "account.region",
    "account.grade",
    "account.parent",
    "account.parent.region",
    "account.ownedBy",
    "ownedBy",
    "fee.currency",
];

fn records(random: &mut Random) -> Value {
    let fields = random.some(
        &[
            "name",
            "stage",
            "amount",
            "score",
            "closedOn",
            "seenAt",
            "account",
            "account.region",
            "account.parent.region",
            "account.staff",
            "discount",
            "renewal",
        ],
        5,
    );
    let listed: Vec<Value> = fields
        .iter()
        .enumerate()
        .map(|(i, field)| json!({"key": format!("f{i}"), "field": field}))
        .collect();
    let mut dataset = json!({
        "key": "d", "kind": "records", "collection": "deals", "fields": listed,
        "limit": {"rows": 1 + random.below(60)},
    });
    let by = random.below(fields.len() as u64);
    if !random.one_in(3) {
        dataset["sort"] = json!([{"by": format!("f{by}"), "dir": random.pick(&["asc", "desc"])}]);
    }
    dataset
}

fn groups(random: &mut Random) -> Value {
    let mut fields = random.some(&KEYS, 3);
    let across = if fields.len() > 1 && random.one_in(2) {
        fields.pop()
    } else {
        None
    };
    let rows: Vec<Value> = fields
        .iter()
        .enumerate()
        .map(|(i, field)| key(random, format!("r{i}"), field))
        .collect();
    let mut values: Vec<Value> = (0..=random.below(3)).map(|i| value(random, format!("v{i}"))).collect();
    if random.one_in(3) {
        let calc = random.pick(&[
            json!({"fn": "shareOf", "value": "v0", "of": "total"}),
            json!({"fn": "rank", "value": "v0"}),
            json!({"expression": "v0 * 2"}),
        ]);
        values.push(json!({"key": "c", "calc": calc}));
    }
    let mut dataset = json!({"key": "d", "collection": "deals", "rows": rows, "values": values});
    if let Some(field) = across {
        dataset["columns"] = json!([key(random, "c0".to_owned(), field)]);
    }
    if random.one_in(2) {
        dataset["sort"] = json!([{"by": random.pick(&["v0", "r0"]), "dir": random.pick(&["asc", "desc"])}]);
    }
    if random.one_in(2) {
        dataset["limit"] = json!({"rows": 1 + random.below(4), "other": random.one_in(2)});
    }
    let fits: Vec<&str> = [
        ("rows", true),
        ("columns", dataset.get("columns").is_some()),
        ("subtotals", fields.len() > 1),
    ]
    .into_iter()
    .filter_map(|(kind, fits)| (fits && random.one_in(2)).then_some(kind))
    .collect();
    dataset["totals"] = json!(fits);
    dataset
}

/// A random definition of one dataset over deals.
pub fn definition(random: &mut Random) -> Value {
    let listed = random.one_in(5);
    let mut dataset = if listed { records(random) } else { groups(random) };
    let mut parts = Vec::new();
    if random.one_in(2) {
        parts.push(filter(random, 1));
    }
    if random.one_in(2) {
        let field = random.pick(&["closedOn", "seenAt"]);
        parts.push(json!({"field": field, "op": "within", "value": range(random)}));
        if !listed && random.one_in(2) {
            dataset["compare"] = json!(random.pick(&["previous", "previous-year"]));
        }
    }
    if !parts.is_empty() {
        dataset["filter"] = json!({"all": parts});
    }
    let whole = Map::from_iter([
        ("schemaVersion".to_owned(), json!(1)),
        ("datasets".to_owned(), json!([dataset])),
    ]);
    Value::Object(whole)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{merge, sales};

    /// Most random definitions are sound and run, so the comparison has something to compare.
    #[test]
    fn random_reports_run() {
        let mut random = Random::new(7);
        let mut base = rows(&mut random);
        merge(&mut base, &json!({}));
        let (mut ran, mut refused) = (0, std::collections::BTreeMap::<String, u32>::new());
        for _ in 0..300 {
            let mut changes = base.clone();
            merge(&mut changes, &reader(&mut random));
            match sales(&changes).run(&definition(&mut random), &json!({})) {
                Ok(_) => ran += 1,
                Err(problems) => {
                    for problem in problems.as_array().into_iter().flatten() {
                        if problem["severity"] == "error" {
                            *refused.entry(problem["code"].to_string()).or_default() += 1;
                        }
                    }
                }
            }
        }
        assert!(ran > 200, "{ran} ran; refused: {refused:?}");
    }
}
