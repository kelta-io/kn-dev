//! A source's answer as a binding reads it, where the runtime adds to what the server sent.
//!
//! A bucketed `metric` source (kn-dev spec p8/09 R14, R18) or `aggregate` source (spec p2/43
//! R12): the runtime adds `label.<field>` for the bucketed field (`groupBy`'s first member) to each
//! group, by R12's date rule: the bucket's start in the runtime's zone and locale, formatted for
//! its unit. The server labels a metric's other keys; an aggregate's picklist, reference, boolean
//! and null keys are not labelled here. It reads nothing.

use serde_json::{Map, Value};

use crate::format::{Locale, instant_of};
use crate::json::object;

/// The answer `data` of a `metric` or `aggregate` source with each bucket labelled. The time
/// field is `groupBy`'s first member when the attributes name a `timeBucket` (the server buckets
/// it first); without one, `data` stays as it came.
pub(crate) fn bucket_labels(data: &mut Value, zone: &str, locale: &dyn Locale) {
    let Some(attributes) = data.get_mut("attributes").and_then(Value::as_object_mut) else {
        return;
    };
    let Some(unit) = attributes
        .get("timeBucket")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let Some(field) = attributes
        .get("groupBy")
        .and_then(Value::as_array)
        .and_then(|group| group.first())
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let Some(groups) = attributes.get_mut("groups").and_then(Value::as_array_mut) else {
        return;
    };
    for group in groups.iter_mut().filter_map(Value::as_object_mut) {
        let Some(key) = group
            .get("key")
            .and_then(|key| key.get(&field))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let text = bucket_label(&key, &unit, zone, locale);
        let label = group
            .entry("label")
            .or_insert_with(|| Value::Object(Map::new()));
        if !label.is_object() {
            *label = Value::Object(Map::new());
        }
        if let Some(label) = label.as_object_mut() {
            label.insert(field.clone(), Value::from(text));
        }
    }
}

/// A bucket's start as display text (spec p2/43 R12, R16): below a day the date and time in
/// `zone`; a day or a week its date; a month or a quarter its month and year; a year the year.
/// A `DATE` key (`YYYY-MM-DD`) names its calendar date and has no zone. A key that is neither
/// shows as it came.
pub(crate) fn bucket_label(key: &str, unit: &str, zone: &str, locale: &dyn Locale) -> String {
    let style = match unit {
        "day" | "week" => None,
        "month" | "quarter" => Some("monthYear"),
        "year" => Some("year"),
        _ => {
            return match instant_of(&Value::from(key)) {
                Some(instant) => locale.format(&object([
                    ("kind", Value::from("datetime")),
                    ("value", Value::from(instant.to_string())),
                    ("timeZone", Value::from(zone)),
                ])),
                None if key.parse::<jiff::civil::Date>().is_ok() => date(key, None, locale),
                None => key.to_owned(),
            };
        }
    };
    if key.len() == 10
        && let Ok(day) = key.parse::<jiff::civil::Date>()
    {
        return date(&day.to_string(), style, locale);
    }
    let local = instant_of(&Value::from(key))
        .zip(crate::daterange::time_zone(zone))
        .map(|(instant, zone)| instant.to_zoned(zone).date());
    match local {
        Some(day) => date(&day.to_string(), style, locale),
        None => key.to_owned(),
    }
}

fn date(value: &str, style: Option<&str>, locale: &dyn Locale) -> String {
    let mut spec = object([("kind", Value::from("date")), ("value", Value::from(value))]);
    if let (Some(style), Some(map)) = (style, spec.as_object_mut()) {
        map.insert("style".to_owned(), Value::from(style));
    }
    locale.format(&spec)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{bucket_label, bucket_labels};
    use crate::format::FixtureLocale;

    /// Kn-dev spec p8/09 R18: each group of a bucketed metric result gains `label.<timeField>`,
    /// the bucket's start in the runtime's zone for its unit; the server's dimension labels stay,
    /// and an unbucketed result gains none.
    #[test]
    fn metric_bucket_gets_a_date_label() {
        let mut data = json!({
            "type": "metric-results",
            "attributes": {
                "timeBucket": "day",
                "timeZone": "Europe/Berlin",
                "groupBy": ["openedAt", "team"],
                "groups": [
                    {"key": {"openedAt": "2026-03-29T00:00:00+01:00", "team": "a"},
                     "label": {"team": "Platform"}, "value": "3"},
                    {"key": {"openedAt": "2026-03-30T00:00:00+02:00", "team": "a"},
                     "label": {"team": "Platform"}, "value": "4"}
                ]
            }
        });
        bucket_labels(&mut data, "Europe/Berlin", &FixtureLocale);
        let groups = &data["attributes"]["groups"];
        assert_eq!(
            groups[0]["label"],
            json!({"team": "Platform", "openedAt": "⟦date:2026-03-29⟧"})
        );
        assert_eq!(
            groups[1]["label"],
            json!({"team": "Platform", "openedAt": "⟦date:2026-03-30⟧"})
        );
        let mut flat = json!({"attributes": {"groupBy": ["team"], "groups": [
            {"key": {"team": "a"}, "label": {"team": "Platform"}, "value": "3"}
        ]}});
        let before = flat.clone();
        bucket_labels(&mut flat, "Europe/Berlin", &FixtureLocale);
        assert_eq!(flat, before);
        // Each unit's rule, an instant in the zone and a `DATE` key alike.
        let zone = "Europe/Berlin";
        assert_eq!(
            bucket_label("2026-03-29T22:00:00Z", "day", zone, &FixtureLocale),
            "⟦date:2026-03-30⟧"
        );
        assert_eq!(
            bucket_label("2026-03-01T00:00:00+01:00", "month", zone, &FixtureLocale),
            "⟦date:2026-03-01|style=monthYear⟧"
        );
        assert_eq!(
            bucket_label("2026-01-01", "year", zone, &FixtureLocale),
            "⟦date:2026-01-01|style=year⟧"
        );
        assert_eq!(
            bucket_label("2026-03-29T10:00:00Z", "hour", zone, &FixtureLocale),
            "⟦datetime:2026-03-29T10:00:00Z|timeZone=Europe/Berlin⟧"
        );
        assert_eq!(bucket_label("soon", "day", zone, &FixtureLocale), "soon");
    }

    /// Spec p2/43 R12: a bucketed `aggregate` answer on a `DATE` field (its `timeZone` is null)
    /// labels each group's bucket as its month, with no zone shift; a null key gains no label.
    #[test]
    fn aggregate_date_bucket_gets_a_month_label() {
        let mut data = json!({
            "type": "record-aggregates",
            "attributes": {
                "groupBy": ["issued"], "timeBucket": "month", "timeZone": null,
                "groups": [
                    {"key": {"issued": "2026-11-01"}, "count": 1},
                    {"key": {"issued": null}, "count": 2}
                ]
            }
        });
        bucket_labels(&mut data, "America/Denver", &FixtureLocale);
        let groups = &data["attributes"]["groups"];
        assert_eq!(
            groups[0]["label"],
            json!({"issued": "⟦date:2026-11-01|style=monthYear⟧"})
        );
        assert!(groups[1].get("label").is_none());
    }
}
