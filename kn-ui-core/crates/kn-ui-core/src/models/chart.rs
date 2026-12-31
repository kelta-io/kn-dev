//! `kn.chart`'s series model (kn-dev spec p2/43 R13–R18, p2/46 R48): paths into one source's
//! result become series aligned on one list of x values. The port of `chart/model.ts`
//! (`chartSeries`, `chartIsEmpty`, `chartSummary`), on kn-protocol `ui/conformance/chart/series.json`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::exact::is_decimal_text;
use crate::format::{Locale, format_value, instant_of};
use crate::json::{as_f64, js_number, js_value, path_value};

pub(crate) const DEFAULT_MAX_SERIES: u64 = 8;
pub(crate) const LIMIT_MAX_SERIES: u64 = 12;
pub(crate) const DEFAULT_MAX_POINTS: u64 = 500;
pub(crate) const LIMIT_MAX_POINTS: u64 = 1000;

fn limit(value: Option<&Value>, fallback: u64, max: u64) -> usize {
    let chosen = match value.and_then(as_f64) {
        // Truncated, then clamped to 1..=max: a small whole number, so the casts are exact.
        Some(float) if float.is_finite() => (float.trunc().max(1.0) as u64).min(max),
        _ => fallback,
    };
    usize::try_from(chosen).unwrap_or(usize::MAX)
}

/// A chart key: a string, number, boolean or null; `None` for an object or a list.
fn as_key(value: Option<&Value>) -> Option<Value> {
    match value {
        None | Some(Value::Null) => Some(Value::Null),
        Some(value @ (Value::String(_) | Value::Bool(_))) => Some(value.clone()),
        Some(Value::Number(number)) => Some(js_value(
            js_number(number).parse::<f64>().unwrap_or(f64::NAN),
        )),
        Some(_) => None,
    }
}

/// A key's identity, so `1` and `"1"` stay apart.
fn identity(key: &Value) -> String {
    match key {
        Value::Null => "null".to_owned(),
        Value::String(text) => format!("string:{text}"),
        Value::Bool(flag) => format!("boolean:{flag}"),
        Value::Number(number) => format!("number:{}", js_number(number)),
        other => other.to_string(),
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn label_of(item: &Value, path: Option<&[Value]>, key: &Value) -> Value {
    if let Some(path) = path
        && let Some(label) = path_value(item, path).and_then(scalar_text)
    {
        return Value::from(label);
    }
    scalar_text(key).map_or(Value::Null, Value::from)
}

/// `format/value.ts`'s `numericInput`: a JSON number, or a decimal string kept as given.
fn numeric_input(value: Option<&Value>) -> Value {
    match value {
        Some(Value::Number(number)) => js_value(js_number(number).parse().unwrap_or(f64::NAN)),
        Some(Value::String(text)) if is_decimal_text(text) => Value::from(text.clone()),
        _ => Value::Null,
    }
}

/// A `DATE` key (`YYYY-MM-DD`, spec p2/43 R12): a calendar date with no zone.
fn date_key(key: &Value) -> Option<jiff::civil::Date> {
    key.as_str()
        .filter(|text| text.len() == 10)
        .and_then(|text| text.parse::<jiff::civil::Date>().ok())
}

/// Epoch milliseconds of an x on a time axis: a number as given, an RFC 3339 instant parsed, a
/// `DATE` key at its midnight in the view's zone (spec p2/43 R16), so its ticks and labels name
/// that date.
pub(crate) fn instant_ms(key: &Value, zone: &jiff::tz::TimeZone) -> Option<f64> {
    match key {
        Value::Number(_) => as_f64(key).filter(|ms| ms.is_finite()),
        Value::String(_) => instant_of(key)
            .or_else(|| {
                date_key(key)
                    .and_then(|day| day.to_zoned(zone.clone()).ok())
                    .map(|zoned| zoned.timestamp())
            })
            .map(|instant| {
                // Milliseconds since the epoch fit an f64 exactly inside jiff's range.
                instant.as_millisecond() as f64
            }),
        _ => None,
    }
}

struct XEntry {
    key: Value,
    label: Value,
    time: Option<f64>,
    order: usize,
}

struct SeriesEntry {
    id: String,
    label: Value,
    measure: usize,
    key: Option<Value>,
    cells: BTreeMap<String, Value>,
}

struct Axis<'a> {
    x: &'a [Value],
    x_label: Option<&'a [Value]>,
    time: bool,
    zone: jiff::tz::TimeZone,
    xs: BTreeMap<String, XEntry>,
}

impl Axis<'_> {
    /// One observation: an x value of a series.
    fn observe(&mut self, series: &mut SeriesEntry, item: &Value, measure: &Value) {
        let Some(key) = as_key(path_value(item, self.x)) else {
            return;
        };
        let (id, time) = if self.time {
            // A time axis places only instants.
            let Some(ms) = (!key.is_null())
                .then(|| instant_ms(&key, &self.zone))
                .flatten()
            else {
                return;
            };
            (format!("t:{}", crate::json::js_float(ms)), Some(ms))
        } else {
            (identity(&key), None)
        };
        if !self.xs.contains_key(&id) {
            let order = self.xs.len();
            let label = label_of(item, self.x_label, &key);
            self.xs.insert(
                id.clone(),
                XEntry {
                    key,
                    label,
                    time,
                    order,
                },
            );
        }
        series.cells.entry(id).or_insert_with(|| {
            numeric_input(path_value(
                item,
                path_of(measure.get("value")).unwrap_or(&[]),
            ))
        });
    }
}

fn path_of(value: Option<&Value>) -> Option<&[Value]> {
    value.and_then(Value::as_array).map(Vec::as_slice)
}

/// The field of a group-key path `["key", <field>]`.
fn key_field(path: Option<&[Value]>) -> Option<&str> {
    match path? {
        [first, field] if first == "key" => field.as_str(),
        _ => None,
    }
}

/// Kn-dev spec p8/36 R38: a chart that names no label path reads the runtime's own label of a
/// group key, `["label", <field>]`; a row without one shows its key.
fn default_label(path: Option<&[Value]>) -> Option<Vec<Value>> {
    key_field(path).map(|field| vec![Value::from("label"), Value::from(field)])
}

fn text_member(value: &Value, name: &str) -> Value {
    value
        .get(name)
        .and_then(Value::as_str)
        .map_or(Value::Null, Value::from)
}

/// The series of `result` under `props` (R15): series in first-appearance order, x values in source
/// order on a category axis and ascending on a time axis, at most `maxSeries` series and
/// `maxPoints` x values (the first ones). The first value of a series at an x wins. `zone` places a
/// `DATE` key on a time axis; an unknown zone is UTC.
///
/// `options` is the option order of the picklist `x` names (kn-dev spec p8/36 R40): with
/// `xOrder: "options"` the x values follow it, then the unknown ones, then null, before
/// `maxPoints` cuts. `None` when `x` is no picklist's key: the source order stays.
pub(crate) fn chart_series(
    result: &Value,
    props: &Value,
    zone: &str,
    options: Option<&[String]>,
) -> Value {
    let rows: &[Value] = path_of(props.get("rows"))
        .and_then(|path| path_value(result, path))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let measures: &[Value] = path_of(props.get("measures")).unwrap_or(&[]);
    let x = path_of(props.get("x"));
    let own_x_label = default_label(x);
    let own_series_label = default_label(path_of(props.get("seriesBy")));
    let mut axis = Axis {
        x: x.unwrap_or(&[]),
        x_label: path_of(props.get("xLabel")).or(own_x_label.as_deref()),
        time: props.get("xType").and_then(Value::as_str) == Some("time"),
        zone: crate::daterange::time_zone(zone).unwrap_or(jiff::tz::TimeZone::UTC),
        xs: BTreeMap::new(),
    };
    let series_label = path_of(props.get("seriesLabel")).or(own_series_label.as_deref());
    let mut all: Vec<SeriesEntry> = Vec::new();

    if let Some(points_path) = path_of(props.get("points")) {
        for (index, row) in rows.iter().enumerate() {
            let points = path_value(row, points_path);
            let row_label = series_label
                .map(|path| label_of(row, Some(path), &Value::Null))
                .filter(|label| !label.is_null());
            for (m, measure) in measures.iter().enumerate() {
                let measure_label = text_member(measure, "label");
                let label = match &row_label {
                    None => measure_label,
                    Some(row_label) if measures.len() > 1 => Value::from(format!(
                        "{} · {}",
                        row_label.as_str().unwrap_or_default(),
                        measure_label.as_str().unwrap_or_default()
                    )),
                    Some(row_label) => row_label.clone(),
                };
                let mut entry = SeriesEntry {
                    id: if measures.len() > 1 {
                        format!("r{index}m{m}")
                    } else {
                        format!("r{index}")
                    },
                    label,
                    measure: m,
                    key: None,
                    cells: BTreeMap::new(),
                };
                if let Some(Value::Array(points)) = points {
                    for point in points {
                        axis.observe(&mut entry, point, measure);
                    }
                }
                all.push(entry);
            }
        }
    } else if let (Some(by), [measure]) = (path_of(props.get("seriesBy")), measures) {
        let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
        for row in rows {
            let Some(key) = as_key(path_value(row, by)) else {
                continue;
            };
            let id = identity(&key);
            let index = match by_key.get(&id) {
                Some(index) => *index,
                None => {
                    let index = all.len();
                    all.push(SeriesEntry {
                        id: format!("s{}", by_key.len()),
                        label: label_of(row, series_label, &key),
                        measure: 0,
                        key: Some(key),
                        cells: BTreeMap::new(),
                    });
                    by_key.insert(id, index);
                    index
                }
            };
            axis.observe(&mut all[index], row, measure);
        }
    } else {
        all.extend(measures.iter().enumerate().map(|(m, measure)| SeriesEntry {
            id: format!("m{m}"),
            label: text_member(measure, "label"),
            measure: m,
            key: None,
            cells: BTreeMap::new(),
        }));
        for row in rows {
            for (m, measure) in measures.iter().enumerate() {
                axis.observe(&mut all[m], row, measure);
            }
        }
    }

    let time = axis.time;
    let mut ordered: Vec<(String, XEntry)> = axis.xs.into_iter().collect();
    if time {
        ordered.sort_by(|a, b| {
            a.1.time
                .unwrap_or(0.0)
                .total_cmp(&b.1.time.unwrap_or(0.0))
                .then(a.1.order.cmp(&b.1.order))
        });
    } else {
        let options = options.filter(|_| props["xOrder"] == "options");
        ordered.sort_by_key(|(_, entry)| {
            let place = options.map_or(0, |options| match &entry.key {
                Value::Null => options.len() + 1,
                key => options
                    .iter()
                    .position(|option| *key == option.as_str())
                    .unwrap_or(options.len()),
            });
            (place, entry.order)
        });
    }
    let max_series = limit(props.get("maxSeries"), DEFAULT_MAX_SERIES, LIMIT_MAX_SERIES);
    let max_points = limit(props.get("maxPoints"), DEFAULT_MAX_POINTS, LIMIT_MAX_POINTS);
    let shown_x = &ordered[..ordered.len().min(max_points)];
    let shown_series = &all[..all.len().min(max_series)];
    let zero = props.get("nulls").and_then(Value::as_str) == Some("zero");

    let x_values: Vec<Value> = shown_x
        .iter()
        .map(|(_, entry)| {
            let mut x = Map::new();
            x.insert("key".into(), entry.key.clone());
            x.insert("label".into(), entry.label.clone());
            x.insert("empty".into(), Value::from(entry.key.is_null()));
            x.insert("time".into(), entry.time.map_or(Value::Null, js_value));
            Value::Object(x)
        })
        .collect();
    let series: Vec<Value> = shown_series
        .iter()
        .map(|entry| {
            let raw: Vec<Value> = shown_x
                .iter()
                .map(|(id, _)| entry.cells.get(id).cloned().unwrap_or(Value::Null))
                .collect();
            let values: Vec<Value> = raw
                .iter()
                .map(|value| match value {
                    Value::Null if zero => Value::from(0),
                    Value::Null => Value::Null,
                    Value::Number(_) => value.clone(),
                    Value::String(text) => js_value(text.parse::<f64>().unwrap_or(f64::NAN)),
                    _ => Value::Null,
                })
                .collect();
            let mut out = Map::new();
            out.insert("id".into(), Value::from(entry.id.clone()));
            out.insert("label".into(), entry.label.clone());
            out.insert("empty".into(), Value::from(entry.label.is_null()));
            out.insert("measure".into(), Value::from(entry.measure));
            if let Some(format) = measures.get(entry.measure).and_then(|m| m.get("format")) {
                out.insert("format".into(), format.clone());
            }
            if let Some(key) = &entry.key {
                out.insert("key".into(), key.clone());
            }
            out.insert("values".into(), Value::Array(values));
            out.insert("raw".into(), Value::Array(raw));
            Value::Object(out)
        })
        .collect();
    let truncated = if all.len() > max_series || ordered.len() > max_points {
        serde_json::json!({
            "series": {"shown": shown_series.len(), "total": all.len()},
            "points": {"shown": shown_x.len(), "total": ordered.len()},
        })
    } else {
        Value::Null
    };
    serde_json::json!({"series": series, "xValues": x_values, "truncated": truncated})
}

/// R17: no x values, or no value that is a number (before `nulls: zero`), shows the empty state.
pub(crate) fn chart_is_empty(model: &Value) -> bool {
    let no_x = model["xValues"].as_array().is_none_or(Vec::is_empty);
    no_x || model["series"]
        .as_array()
        .into_iter()
        .flatten()
        .all(|series| {
            series["raw"]
                .as_array()
                .into_iter()
                .flatten()
                .all(Value::is_null)
        })
}

/// The data the accessible name (`kn.chart.summary`, R18) is built from.
pub(crate) fn chart_summary(model: &Value, kind: &str) -> Value {
    let xs = model["xValues"].as_array().map_or(&[][..], Vec::as_slice);
    serde_json::json!({
        "kind": kind,
        "series": model["series"].as_array().into_iter().flatten().map(|s| s["label"].clone()).collect::<Vec<_>>(),
        "pointCount": xs.len(),
        "first": xs.first().cloned().unwrap_or(Value::Null),
        "last": xs.last().cloned().unwrap_or(Value::Null),
    })
}

/// The option order of the picklist whose key `x` is (kn-dev spec p8/36 R40), from the definition
/// the aggregate's labels were read with; `None` for any other x.
pub(crate) fn x_options(props: &Map<String, Value>, schema: Option<&Value>) -> Option<Vec<String>> {
    let field = crate::fields::field_named(schema?, key_field(path_of(props.get("x")))?)?;
    let values = field["picklist"]["values"].as_array()?;
    Some(
        values
            .iter()
            .filter_map(|option| option["value"].as_str().map(str::to_owned))
            .collect(),
    )
}

/// Whether the chart draws horizontal bars (kn-dev spec p8/36 R39).
pub(crate) fn is_horizontal(props: &Map<String, Value>) -> bool {
    props.get("orientation").and_then(Value::as_str) == Some("horizontal")
        && props
            .get("kind")
            .and_then(Value::as_str)
            .is_none_or(|kind| kind == "bar")
}

/// Where a block's own source stands (R25): its model says it, so a renderer draws a skeleton,
/// the failure with a retry, or the data.
pub(crate) enum SourceData<'a> {
    Pending,
    Error,
    Ready(&'a Value),
}

/// `kn.chart`'s model (`render-models/kn.chart.v1`, R25, R33): the source's status, and once it
/// answered the series and x values with each display text formatted, `empty` (R17) and the
/// summary's data (R18). An x value's `text` is null when the renderer's own words name it (an
/// empty key). The layout (pixels, ticks) is the renderer's, from its measured width.
pub(crate) fn chart_model(
    props: &Map<String, Value>,
    data: SourceData,
    options: Option<&[String]>,
    time_zone: &str,
    locale: &dyn Locale,
) -> Value {
    let result = match data {
        SourceData::Pending => return serde_json::json!({"data": "pending"}),
        SourceData::Error => return serde_json::json!({"data": "error"}),
        SourceData::Ready(result) => result,
    };
    let props = Value::Object(props.clone());
    let mut model = chart_series(result, &props, time_zone, options);
    let empty = chart_is_empty(&model);
    let kind = props.get("kind").and_then(Value::as_str).unwrap_or("bar");
    let summary = chart_summary(&model, kind);
    if let Some(xs) = model["xValues"].as_array_mut() {
        for x in xs {
            let text = if let Some(label) = x["label"].as_str() {
                Value::from(label)
            } else if x["empty"] == Value::Bool(true) {
                Value::Null
            } else if !x["time"].is_null() {
                let time = x["time"].clone();
                Value::from(format_value(
                    &time,
                    Some(&serde_json::json!({"kind": "datetime"})),
                    time_zone,
                    locale,
                ))
            } else {
                match &x["key"] {
                    Value::String(key) => Value::from(key.as_str()),
                    other => Value::from(other.to_string()),
                }
            };
            x["text"] = text;
        }
    }
    if let Some(series) = model["series"].as_array_mut() {
        for entry in series {
            let format = entry.get("format").cloned();
            let texts: Vec<Value> = entry["raw"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|raw| Value::from(format_value(raw, format.as_ref(), time_zone, locale)))
                .collect();
            entry["texts"] = Value::Array(texts);
        }
    }
    model["data"] = Value::from("ready");
    model["empty"] = Value::Bool(empty);
    model["summary"] = summary;
    model
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::same_json;
    use crate::models::tests::vectors;

    #[test]
    fn series_vectors() {
        for case in vectors("chart/series.json") {
            let zone = case["timeZone"].as_str().unwrap_or("UTC");
            let model = chart_series(&case["result"], &case["props"], zone, None);
            assert!(
                same_json(&model, &case["expected"]),
                "{}\n got: {model}\nwant: {}",
                case["name"],
                case["expected"]
            );
        }
    }

    /// Spec p2/43 R16: a `DATE` key on a time axis is placed at its midnight in the view's zone,
    /// so its tick names that date; a zone behind UTC never shows the day before.
    #[test]
    fn a_date_key_on_a_time_axis_ticks_on_its_date() {
        let props: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "rows": ["rows"], "x": ["day"], "xType": "time",
            "measures": [{"value": ["v"], "label": "V"}]
        }))
        .unwrap();
        let result = serde_json::json!({"rows": [{"day": "2026-11-01", "v": 3}]});
        let zone = "America/Denver";
        let locale = crate::format::FixtureLocale;
        let mut model = chart_model(&props, SourceData::Ready(&result), None, zone, &locale);
        assert_eq!(model["empty"], false);
        assert_eq!(model["xValues"][0]["time"], 1_793_512_800_000_i64);
        crate::models::chart_axes::with_axes(&mut model, &props, Some("month"), &[], zone, &locale);
        let tick = model["xAxis"]["labels"][0].as_str().unwrap().to_owned();
        assert!(
            tick.contains("2026-11-01T06:00:00Z") && tick.contains("monthYear"),
            "{tick}"
        );
    }

    #[test]
    fn empty_and_summary() {
        let model = chart_series(
            &serde_json::json!({"rows": [{"k": "a", "v": null}]}),
            &serde_json::json!({"rows": ["rows"], "x": ["k"], "measures": [{"value": ["v"], "label": "V"}], "nulls": "zero"}),
            "UTC",
            None,
        );
        assert!(chart_is_empty(&model));
        let summary = chart_summary(&model, "bar");
        assert_eq!(summary["pointCount"], 1);
        assert_eq!(summary["series"], serde_json::json!(["V"]));
    }

    fn staged() -> Value {
        serde_json::json!({"groups": [
            {"key": {"state": "closed"}, "label": {"state": "Closed"}, "count": 9},
            {"key": {"state": null}, "label": {"state": "(empty)"}, "count": 5},
            {"key": {"state": "odd"}, "label": {"state": "odd"}, "count": 4},
            {"key": {"state": "open"}, "label": {"state": "Open"}, "count": 2}
        ]})
    }

    fn keys(model: &Value) -> Vec<Value> {
        let xs = model["xValues"].as_array().unwrap();
        xs.iter().map(|x| x["key"].clone()).collect()
    }

    /// Kn-dev spec p8/36 R38, R40: x values in option order, then unknown, then null, before
    /// `maxPoints` cuts; the label is the group's own with no `xLabel`; source order without the
    /// prop or on a field that is no picklist.
    #[test]
    fn options_order() {
        let options = ["open".to_owned(), "closed".to_owned()];
        let mut props = serde_json::json!({"rows": ["groups"], "x": ["key", "state"],
            "xOrder": "options", "measures": [{"value": ["count"], "label": "Count"}]});
        let model = chart_series(&staged(), &props, "UTC", Some(&options));
        assert_eq!(
            keys(&model),
            [
                Value::from("open"),
                "closed".into(),
                "odd".into(),
                Value::Null
            ]
        );
        assert_eq!(model["xValues"][0]["label"], "Open");
        props["maxPoints"] = Value::from(2);
        let cut = chart_series(&staged(), &props, "UTC", Some(&options));
        assert_eq!(keys(&cut), [Value::from("open"), "closed".into()]);
        let source = [
            Value::from("closed"),
            Value::Null,
            "odd".into(),
            "open".into(),
        ];
        props["maxPoints"] = Value::from(9);
        assert_eq!(keys(&chart_series(&staged(), &props, "UTC", None)), source);
        props["xOrder"] = Value::from("source");
        assert_eq!(
            keys(&chart_series(&staged(), &props, "UTC", Some(&options))),
            source
        );
    }

    /// Kn-dev spec p8/36 R39: a horizontal bar chart's model says so and holds the domain its bars
    /// are measured in (0 always in it), since it draws no value axis; a vertical one has neither.
    #[test]
    fn horizontal_layout() {
        let mut props: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "rows": ["groups"], "x": ["key", "state"], "orientation": "horizontal",
            "measures": [{"value": ["count"], "label": "Count"}]
        }))
        .unwrap();
        let locale = crate::format::FixtureLocale;
        let draw = |props: &Map<String, Value>| {
            let result = staged();
            let mut model = chart_model(props, SourceData::Ready(&result), None, "UTC", &locale);
            crate::models::chart_axes::with_axes(&mut model, props, None, &[], "UTC", &locale);
            model
        };
        let model = draw(&props);
        assert_eq!(model["orientation"], "horizontal");
        assert_eq!(model["domain"], serde_json::json!({"min": 0, "max": 9}));
        assert_eq!(model["xAxis"]["labels"][0], "Closed");
        props.remove("orientation");
        assert!(draw(&props).get("orientation").is_none());
        props.insert("orientation".into(), "horizontal".into());
        props.insert("kind".into(), "line".into());
        assert!(draw(&props).get("domain").is_none());
    }
}
