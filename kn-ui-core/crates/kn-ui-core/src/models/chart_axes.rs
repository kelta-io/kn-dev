//! `kn.chart`'s axes (kn-dev spec p2/43 R16, R19, p2/46 R48): the ticks of `chart/layout.ts`
//! without its pixels. The core does not know the plot's size (R51: geometry is the renderer's), so
//! the model holds every choice the size would pick from (kn-chart picks, kn-dev spec p11/04 R31):
//! - `xAxis`: the bucket (the answer's `timeBucket`, else the smallest gap between instants), one
//!   label per x value (a time axis formats each for the bucket in the view's zone) and `steps`,
//!   tick index lists finest first: every x value, then each calendar step whose boundaries give
//!   two ticks or more. The renderer shows the first that fits its width (one tick per 72 px), else
//!   every n-th x value.
//! - `yScales`: for each tick count 2 to 8, the nice step's ticks over the shown series' domain
//!   (0 always in it; a stacked bar or area by its positive and negative sums), each value with its
//!   label in the first shown series' format. The renderer takes the count its height fits (one per
//!   40 px).
//!
//! `hidden` is the legend's (R19): `toggleSeries {id}` hides or shows a series, keeping one shown.

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::format::{Locale, format_value};
use crate::json::{js_value, object};

/// The calendar units of a bucket, finest first.
const UNITS: [&str; 7] = ["minute", "hour", "day", "week", "month", "quarter", "year"];

fn rank(unit: &str) -> usize {
    UNITS.iter().position(|each| *each == unit).unwrap_or(0)
}

/// The smallest gap between consecutive instants as a bucket unit (`inferBucket`): slack below
/// each unit's shortest length, so a 23-hour DST day is still a day, a 28-day month a month.
pub(crate) fn infer_bucket(times: &[f64]) -> &'static str {
    let mut gap = f64::INFINITY;
    for pair in times.windows(2) {
        let step = pair[1] - pair[0];
        if step > 0.0 && step < gap {
            gap = step;
        }
    }
    let hour = 3_600_000.0;
    let day = 24.0 * hour;
    if gap < 50.0 * 60_000.0 {
        "minute"
    } else if gap < 20.0 * hour {
        "hour"
    } else if gap < 6.0 * day {
        "day"
    } else if gap < 27.0 * day {
        "week"
    } else if gap < 85.0 * day {
        "month"
    } else if gap < 360.0 * day {
        "quarter"
    } else if gap.is_infinite() {
        "day"
    } else {
        "year"
    }
}

/// An instant's wall clock in the zone.
#[derive(Clone, Copy)]
struct Local {
    year: i16,
    month: i8,
    day: i8,
    hour: i8,
    minute: i8,
    second: i8,
}

fn local(time: f64, zone: &jiff::tz::TimeZone) -> Option<Local> {
    // Whole milliseconds: a time axis's values are epoch milliseconds.
    let instant = Timestamp::from_millisecond(time.floor() as i64).ok()?;
    let zoned = instant.to_zoned(zone.clone());
    Some(Local {
        year: zoned.year(),
        month: zoned.month(),
        day: zoned.day(),
        hour: zoned.hour(),
        minute: zoned.minute(),
        second: zoned.second(),
    })
}

fn day_start(l: &Local) -> bool {
    l.hour == 0 && l.minute == 0 && l.second == 0
}

fn month_start(l: &Local) -> bool {
    l.day == 1 && day_start(l)
}

/// A tick step: its unit, and whether a wall clock is one of its boundaries.
type Candidate = (&'static str, Box<dyn Fn(&Local) -> bool>);

/// The tick steps, finest first: each tick is a boundary of its step.
fn candidates() -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for k in [1, 5, 15, 30] {
        out.push((
            "minute",
            Box::new(move |l: &Local| l.second == 0 && l.minute % k == 0),
        ));
    }
    for k in [1, 3, 6, 12] {
        out.push((
            "hour",
            Box::new(move |l: &Local| l.second == 0 && l.minute == 0 && l.hour % k == 0),
        ));
    }
    out.push(("day", Box::new(day_start)));
    for k in [1, 3, 6] {
        out.push((
            "month",
            Box::new(move |l: &Local| month_start(l) && (l.month - 1) % k == 0),
        ));
    }
    for k in [1, 5, 10, 50, 100] {
        out.push((
            "year",
            Box::new(move |l: &Local| month_start(l) && l.month == 1 && l.year % k == 0),
        ));
    }
    out
}

/// The tick index lists of a time axis, finest first, each distinct.
fn time_steps(locals: &[Local], bucket: &str) -> Vec<Vec<usize>> {
    let mut steps = vec![(0..locals.len()).collect::<Vec<_>>()];
    // Week buckets start on days and quarters on months: ticks may be those boundaries.
    let floor = match bucket {
        "week" => "day",
        "quarter" => "month",
        other => other,
    };
    for (unit, starts) in candidates() {
        if rank(unit) < rank(floor) {
            continue;
        }
        let indexes: Vec<usize> = locals
            .iter()
            .enumerate()
            .filter(|(_, l)| starts(l))
            .map(|(i, _)| i)
            .collect();
        if indexes.len() >= 2 && steps.last() != Some(&indexes) {
            steps.push(indexes);
        }
    }
    steps
}

/// A time tick's label for the bucket (`timeLabel`): the time of day below a day (the date at a
/// midnight), the day and month for days and weeks, the month and year for months and quarters,
/// the year for years.
fn time_label(time: f64, l: &Local, unit: &str, zone: &str, locale: &dyn Locale) -> String {
    let style = match unit {
        "minute" | "hour" if day_start(l) => "monthDay",
        "minute" | "hour" => "time",
        "day" | "week" => "monthDay",
        "month" | "quarter" => "monthYear",
        _ => "year",
    };
    let instant = Timestamp::from_millisecond(time.floor() as i64)
        .map(|t| t.to_string())
        .unwrap_or_default();
    locale.format(&object([
        ("kind", Value::from("datetime")),
        ("value", Value::from(instant)),
        ("timeZone", Value::from(zone)),
        ("style", Value::from(style)),
    ]))
}

/// A time bucket's start as its label (kn-dev spec p11/02 R41): a tick's of the same unit. The
/// key itself for one that is no time.
pub(crate) fn bucket_label(key: &Value, unit: &str, zone: &str, locale: &dyn Locale) -> String {
    let wall = crate::daterange::time_zone(zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let time = crate::models::chart::instant_ms(key, &wall);
    match time.and_then(|time| Some((time, local(time, &wall)?))) {
        Some((time, at)) => time_label(time, &at, unit, zone, locale),
        None => crate::json::text_of(Some(key)),
    }
}

/// `niceStep`: the span over `count` rounded up to 1, 2 or 5 times a power of ten.
fn nice_step(span: f64, count: usize) -> f64 {
    let raw = span / count.max(1) as f64;
    let power = 10f64.powf(raw.log10().floor());
    let fraction = raw / power;
    let nice = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * power
}

/// `Number(value.toPrecision(12))`: float noise off a tick value.
pub(crate) fn clean(value: f64) -> f64 {
    format!("{value:.11e}").parse().unwrap_or(value)
}

/// The legend's hidden series ids, kept by the node.
pub(crate) fn hidden_of(kept: Option<&Value>) -> Vec<String> {
    kept.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// `toggleSeries {id}`: the hidden ids after the legend's choice; at least one series stays shown.
pub(crate) fn toggled(hidden: &[String], ids: &[String], id: &str) -> Option<Vec<String>> {
    if !ids.iter().any(|each| each == id) {
        return None;
    }
    let mut next: Vec<String> = hidden.to_vec();
    if let Some(at) = next.iter().position(|each| each == id) {
        next.remove(at);
    } else {
        next.push(id.to_owned());
        if ids.iter().all(|each| next.contains(each)) {
            return None;
        }
    }
    Some(next)
}

/// Adds `hidden`, `xAxis` and `yScales` to a ready chart model.
pub(crate) fn with_axes(
    model: &mut Value,
    props: &Map<String, Value>,
    bucket: Option<&str>,
    hidden: &[String],
    zone_name: &str,
    locale: &dyn Locale,
) {
    let percent = model["stacked"] == "percent";
    let stacked = percent || model["stacked"] == true;
    let xs = model["xValues"].as_array().cloned().unwrap_or_default();
    let count = xs.len();
    let times: Option<Vec<f64>> = xs.iter().map(|x| x["time"].as_f64()).collect();
    let zone = crate::daterange::time_zone(zone_name);
    let x_axis = match (times.filter(|times| !times.is_empty()), zone) {
        (Some(times), Some(zone)) => {
            let unit = bucket
                .filter(|unit| UNITS.contains(unit))
                .unwrap_or_else(|| infer_bucket(&times));
            let locals: Option<Vec<Local>> = times.iter().map(|t| local(*t, &zone)).collect();
            let locals = locals.unwrap_or_default();
            let labels: Vec<Value> = times
                .iter()
                .zip(&locals)
                .map(|(time, l)| Value::from(time_label(*time, l, unit, zone_name, locale)))
                .collect();
            object([
                ("bucket", Value::from(unit)),
                ("labels", Value::Array(labels)),
                ("steps", steps_json(time_steps(&locals, unit))),
            ])
        }
        _ => object([
            ("bucket", Value::Null),
            (
                "labels",
                Value::Array(xs.iter().map(|x| x["text"].clone()).collect()),
            ),
            ("steps", steps_json(vec![(0..count).collect()])),
        ]),
    };
    // The y domain over the shown series.
    let series = model["series"].as_array().cloned().unwrap_or_default();
    let shown: Vec<&Value> = series
        .iter()
        .filter(|one| !hidden.iter().any(|id| one["id"] == id.as_str()))
        .collect();
    // Kn-dev spec p11/04 R29: a line across a percent chart or a ring says nothing.
    let reference = match props.get("reference") {
        Some(asked) if !percent && model["kind"] != "share" => {
            crate::models::chart_kinds::reference(asked, props, &shown, stacked, count)
        }
        _ => None,
    };
    let (mut low, mut high) = (0.0f64, 0.0f64);
    if let Some(at) = reference.as_ref().and_then(|one| one["value"].as_f64()) {
        (low, high) = (low.min(at), high.max(at));
    }
    let mut positive = vec![0.0f64; count];
    let mut negative = vec![0.0f64; count];
    for one in &shown {
        for (i, value) in one["values"].as_array().into_iter().flatten().enumerate() {
            let Some(value) = value.as_f64() else {
                continue;
            };
            if stacked && i < count {
                if value >= 0.0 {
                    positive[i] += value;
                } else {
                    negative[i] += value;
                }
            } else {
                low = low.min(value);
                high = high.max(value);
            }
        }
    }
    if percent {
        for i in 0..count {
            let whole = positive[i] - negative[i];
            if whole > 0.0 {
                low = low.min(negative[i] / whole);
                high = high.max(positive[i] / whole);
            }
        }
        // A column of a percent chart is whole.
        high = if high > 0.0 { 1.0 } else { high };
        low = if low < 0.0 { -1.0 } else { low };
    } else if stacked {
        for i in 0..count {
            low = low.min(negative[i]);
            high = high.max(positive[i]);
        }
    }
    if high == low {
        high = low + 1.0;
    }
    let format = if percent {
        crate::models::chart_kinds::percent_format(0)
    } else {
        axis_format(shown.first().and_then(|one| one.get("format")))
    };
    let shares = percent
        .then(|| crate::models::chart_kinds::shares(&series, hidden, count, zone_name, locale));
    let reference = reference.map(|mut one| {
        let text = format_value(&one["value"], Some(&format), zone_name, locale);
        one["text"] = Value::from(text);
        one
    });
    let scales = scales_of(low, high, &format, zone_name, locale);
    if let Some(across) = model.get("across") {
        let values = across["values"].as_array().into_iter().flatten();
        let (mut from, mut to) = (0.0f64, 0.0f64);
        for value in values.filter_map(Value::as_f64) {
            (from, to) = (from.min(value), to.max(value));
        }
        if to == from {
            to = from + 1.0;
        }
        let format = axis_format(across.get("format"));
        model["xScales"] = scales_of(from, to, &format, zone_name, locale);
    }
    if let (Some(shares), Some(all)) = (shares, model["series"].as_array_mut()) {
        for (one, shares) in all.iter_mut().zip(shares) {
            one["shares"] = shares;
        }
    }
    if let Some(reference) = reference {
        model["reference"] = reference;
    }
    model["hidden"] = Value::Array(hidden.iter().map(|id| Value::from(id.as_str())).collect());
    model["xAxis"] = x_axis;
    model["yScales"] = scales;
    // Kn-dev spec p8/36 R39: horizontal bars have no value axis, so each is measured in the exact
    // domain, not a nice one.
    if crate::models::chart::is_horizontal(props) {
        model["orientation"] = Value::from("horizontal");
        model["domain"] = object([("min", js_value(low)), ("max", js_value(high))]);
    }
}

fn axis_format(format: Option<&Value>) -> Value {
    format
        .filter(|format| format.is_object())
        .cloned()
        .unwrap_or_else(|| object([("kind", Value::from("number"))]))
}

/// The ticks of a value axis over `low..high`, for each tick count 2 to 8.
fn scales_of(low: f64, high: f64, format: &Value, zone_name: &str, locale: &dyn Locale) -> Value {
    // An `integer` axis ticks on whole numbers only: a step below 1 would label two ticks alike.
    let whole = format["kind"] == "integer";
    let scales = (2..=8)
        .map(|ticks| {
            let step = nice_step(high - low, ticks);
            let step = if whole { step.max(1.0) } else { step };
            let y_min = clean((low / step).floor() * step);
            let y_max = clean((high / step).ceil() * step);
            let from = (y_min / step).round() as i64;
            let to = (y_max / step).round() as i64;
            let values: Vec<Value> = (from..=to)
                .map(|k| {
                    let value = js_value(clean(k as f64 * step));
                    let label = format_value(&value, Some(format), zone_name, locale);
                    object([("value", value), ("label", Value::from(label))])
                })
                .collect();
            object([
                ("count", Value::from(ticks)),
                ("min", js_value(y_min)),
                ("max", js_value(y_max)),
                ("ticks", Value::Array(values)),
            ])
        })
        .collect();
    Value::Array(scales)
}

fn steps_json(steps: Vec<Vec<usize>>) -> Value {
    Value::Array(
        steps
            .into_iter()
            .map(|step| Value::Array(step.into_iter().map(Value::from).collect()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_from_the_smallest_gap() {
        let hour = 3_600_000.0;
        assert_eq!(infer_bucket(&[0.0, 23.0 * hour]), "day");
        assert_eq!(infer_bucket(&[0.0, 60_000.0, 3.0 * hour]), "minute");
        assert_eq!(infer_bucket(&[0.0, 28.0 * 24.0 * hour]), "month");
        assert_eq!(infer_bucket(&[0.0]), "day");
        assert_eq!(infer_bucket(&[0.0, 400.0 * 24.0 * hour]), "year");
    }

    #[test]
    fn nice_steps_and_clean_values() {
        assert_eq!(nice_step(10.0, 5), 2.0);
        assert_eq!(nice_step(7.0, 2), 5.0);
        assert_eq!(nice_step(0.3, 3), 0.1);
        assert_eq!(clean(0.1 + 0.2), 0.3);
    }

    #[test]
    fn ticks_on_boundaries_in_the_zone() {
        // Every 6 hours over three days in Berlin across the DST change: every point, then the
        // 12-hour boundaries, then the local midnights.
        let zone = crate::daterange::time_zone("Europe/Berlin").unwrap();
        let start = Timestamp::from_second(1_774_652_400).unwrap(); // 2026-03-28T00:00+01:00
        let times: Vec<f64> = (0..12)
            .map(|k| start.as_millisecond() as f64 + f64::from(k) * 6.0 * 3_600_000.0)
            .collect();
        let locals: Vec<Local> = times.iter().map(|t| local(*t, &zone).unwrap()).collect();
        let steps = time_steps(&locals, infer_bucket(&times));
        assert_eq!(steps[0], (0..12).collect::<Vec<_>>());
        // After 2026-03-29T02:00 the wall clock is an hour ahead: 07:00, 13:00, 19:00, 01:00.
        assert_eq!(steps[1], vec![0, 1, 2, 3, 4]);
        assert_eq!(steps.last(), Some(&vec![0, 4]));
    }

    /// An `integer` axis never ticks below a whole step, so no two ticks share a label: a count
    /// of 1 ticks 0 and 1, never 0, 0.5 (shown "1") and 1.
    #[test]
    fn an_integer_axis_ticks_on_whole_numbers() {
        let props: Map<String, Value> =
            serde_json::from_value(serde_json::json!({"kind": "bar"})).unwrap();
        let mut model = serde_json::json!({
            "xValues": [{"key": "a", "time": null, "text": "a"}],
            "series": [{"id": "m0", "values": [1], "format": {"kind": "integer"}}]
        });
        with_axes(
            &mut model,
            &props,
            None,
            &[],
            "UTC",
            &crate::format::FixtureLocale,
        );
        for scale in model["yScales"].as_array().unwrap() {
            let values: Vec<f64> = scale["ticks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tick| tick["value"].as_f64().unwrap())
                .collect();
            assert_eq!(values, vec![0.0, 1.0], "{scale}");
        }
        // A number axis keeps its fine steps.
        model["series"][0]["format"] = serde_json::json!({"kind": "number"});
        with_axes(
            &mut model,
            &props,
            None,
            &[],
            "UTC",
            &crate::format::FixtureLocale,
        );
        assert_eq!(model["yScales"][0]["ticks"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn the_legend_keeps_one_series() {
        let ids = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(toggled(&[], &ids, "a"), Some(vec!["a".to_owned()]));
        assert_eq!(toggled(&["a".to_owned()], &ids, "b"), None);
        assert_eq!(toggled(&["a".to_owned()], &ids, "a"), Some(vec![]));
        assert_eq!(toggled(&[], &ids, "zz"), None);
    }
}
