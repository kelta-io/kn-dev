//! What a new report begins with (kn-dev spec p11/04 R2): one figure over a collection, by month of
//! its default date over this year. The route adds it to a card once that is made; no card a
//! question sends has it, so nothing a model is asked changes. **Security path.**

use core_model::tree::ERASED_AT_FIELD;
use serde_json::{Value, json};

use crate::access::{Asking, Facts, Needs};
use crate::check::check;

/// The key of what is measured.
const MEASURE: &str = "measure";

/// The definitions of `attributes`, a card of [`crate::sources`]: of the collection, then of each of
/// its metrics in their order; `None` where nothing sound could be made. They count once nothing is
/// needed.
pub fn starts(attributes: &Value, facts: &Facts) -> (Option<Value>, Vec<Option<Value>>, Needs) {
    let mut needs = Needs::default();
    // The card's first date that says when something happened: almost no record has an `erasedAt`.
    let dates = attributes["dateFields"].as_array().into_iter().flatten();
    let date = dates.filter_map(Value::as_str).find(|date| *date != ERASED_AT_FIELD);
    let label = attributes["label"].as_str().unwrap_or_default();
    let count = json!({"key": MEASURE, "fn": "count", "label": label});
    let own = sound(attributes, label, count, date, facts, &mut needs);
    let metrics = attributes["metrics"].as_array().into_iter().flatten();
    let metrics = metrics
        .map(|metric| {
            let label = metric["label"].as_str().unwrap_or_default();
            let value = json!({"key": MEASURE, "metric": metric["name"]});
            let date = metric["timeField"].as_str().or(date);
            sound(attributes, label, value, date, facts, &mut needs)
        })
        .collect();
    (own, metrics, needs)
}

/// The first of the ways to show `value` the checker finds sound: over time, else as one figure, each
/// split by currency when its amounts have no one currency.
fn sound(
    attributes: &Value,
    title: &str,
    value: Value,
    date: Option<&str>,
    facts: &Facts,
    needs: &mut Needs,
) -> Option<Value> {
    let title: String = title.chars().take(255).collect();
    let plain = |date: Option<&str>| {
        let mut dataset = json!({
            "key": "main",
            "title": title,
            "collection": attributes["collection"],
            "values": [value],
        });
        if let Some(date) = date {
            dataset["filter"] = json!({"all": [{"field": date, "op": "within", "value": {"preset": "this-year"}}]});
            dataset["rows"] = json!([{"key": "month", "field": date, "bucket": "month"}]);
        }
        json!({"schemaVersion": 1, "datasets": [dataset]})
    };
    let mut tried = vec![plain(date)];
    tried.extend(date.map(|_| plain(None)));
    for definition in tried {
        let checked = check(&definition, facts);
        merge(needs, &checked.needs);
        if checked.valid() {
            return Some(definition);
        }
        let mut names = checked.problems.iter().flat_map(|problem| &problem.fixable);
        let Some((_, currency)) = names.find(|(name, _)| *name == "currencyPath") else {
            continue;
        };
        let mut split = definition.clone();
        split["datasets"][0]["columns"] = json!([{"key": "currency", "field": currency}]);
        let checked = check(&split, facts);
        merge(needs, &checked.needs);
        if checked.valid() {
            return Some(split);
        }
    }
    None
}

fn merge(needs: &mut Needs, more: &Needs) {
    needs.collections.extend(more.collections.iter().cloned());
    needs.metrics.extend(more.metrics.iter().cloned());
    needs.texts.extend(more.texts.iter().cloned());
}

/// What a collection offers for a list to choose from: `None` for one no report starts from. Unlike a
/// card it follows no reference and reads no value.
pub fn listed(facts: &Facts, collection: &str, metrics: &[String]) -> (Option<Value>, Needs) {
    let asking = Asking::new(facts);
    let found = asking
        .collection(collection)
        .filter(|root| crate::access::may_start(&root.collection))
        .map(|root| {
            let spec = &root.collection.spec;
            let metrics: Vec<Value> = metrics
                .iter()
                .filter_map(|name| crate::access::metric(&asking, name))
                .filter(|metric| metric.collection == collection)
                .map(|metric| {
                    let mut out = json!({"name": metric.name, "label": metric.display_name});
                    if let Some(text) = crate::sources::short(metric.description.as_ref()) {
                        out["description"] = json!(text);
                    }
                    out
                })
                .collect();
            let mut out = json!({"name": collection, "label": spec.display_name, "metrics": metrics});
            if let Some(text) = crate::sources::short(spec.description.as_ref()) {
                out["description"] = json!(text);
            }
            out
        });
    (found, asking.needs())
}

#[cfg(test)]
mod tests;
