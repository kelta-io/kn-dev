//! `kn.interval-tree`'s model (kn-dev spec p4/16 G6, p2/46 R25): a view source's `data` rows
//! nested by parent on one time axis. The port of `interval-tree/tree.ts` (`layout`, `ticks`) and
//! the derived data of `IntervalTree.tsx`: each row's depth, its bar's left and width as
//! percentages of the axis, its duration text, and whether it is the chosen row.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Map, Value, json};

use crate::controller::{Catalog, Controller, Env, Resolved};
use crate::display::message;
use crate::fields::{
    FieldTypes, chip_title, field_named, field_value, name_of, renderer_of, to_control_value,
};
use crate::format::{Locale, format_value, instant_of};
use crate::io::{Io, Reply};
use crate::json::{js_number, object, path_value, str_of};
use crate::models::chart::SourceData;
use crate::models::data_table::{cell_text, rows_of};
use crate::models::record_move;

struct Item {
    id: String,
    parent: Option<String>,
    start: f64,
    duration: f64,
    label: String,
    group: Option<String>,
    detail: Option<String>,
    flagged: bool,
}

fn path_of(props: &Map<String, Value>, name: &str, default: &str) -> Vec<Value> {
    props
        .get(name)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| vec![Value::from(default)])
}

/// An id or label: a non-empty string, or a finite number as JS writes it.
fn text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        _ => None,
    }
}

/// A start as milliseconds: a number, or an instant.
fn instant(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64().filter(|ms| ms.is_finite()),
        other @ Value::String(_) => instant_of(other).map(|at| at.as_millisecond() as f64),
        _ => None,
    }
}

/// The rows in tree order: each root by start (then id), then its children, depth first. A row
/// without an id or a start is left out, as is a second row of the same id; a row whose parent is
/// absent, or whose parent chain comes back to it, is a root. A missing or negative duration is 0.
fn layout(
    source: &[Value],
    props: &Map<String, Value>,
    clock: Option<&jiff::tz::TimeZone>,
) -> (Vec<Value>, f64, f64) {
    let id_path = path_of(props, "id", "id");
    let parent_path = path_of(props, "parent", "parentId");
    let start_path = path_of(props, "start", "start");
    let duration_path = path_of(props, "duration", "duration");
    let label_path = path_of(props, "label", "name");
    let end_path = props.get("end").and_then(Value::as_array);
    let group_path = props.get("group").and_then(Value::as_array);
    let detail_path = props.get("detail").and_then(Value::as_array);
    let flag_path = props.get("flag").and_then(Value::as_array);
    let mut items: BTreeMap<String, Item> = BTreeMap::new();
    for row in source {
        let (Some(id), Some(start)) = (
            text(path_value(row, &id_path)),
            instant(path_value(row, &start_path)),
        ) else {
            continue;
        };
        if items.contains_key(&id) {
            continue;
        }
        let duration = if let Some(path) = end_path {
            let Some(end) = instant(path_value(row, path)).filter(|end| *end > start) else {
                continue;
            };
            end - start
        } else {
            path_value(row, &duration_path)
                .and_then(Value::as_f64)
                .filter(|ms| ms.is_finite() && *ms > 0.0)
                .unwrap_or(0.0)
        };
        let label = text(path_value(row, &label_path)).unwrap_or_else(|| id.clone());
        let parent = text(path_value(row, &parent_path));
        items.insert(
            id.clone(),
            Item {
                id,
                parent,
                start,
                duration,
                label,
                group: group_path.and_then(|path| text(path_value(row, path))),
                detail: detail_path
                    .and_then(|path| text(path_value(row, path)))
                    .or_else(|| text(props.get("missingDetail"))),
                flagged: flag_path
                    .and_then(|path| path_value(row, path))
                    .and_then(Value::as_bool)
                    == Some(true),
            },
        );
    }
    if items.is_empty() {
        return (Vec::new(), 0.0, 0.0);
    }
    let parent_of = |item: &Item| -> Option<String> {
        let parent = item.parent.as_ref().filter(|p| items.contains_key(*p))?;
        let mut seen = BTreeSet::from([item.id.as_str()]);
        let mut at = Some(parent.as_str());
        while let Some(current) = at {
            if !seen.insert(current) {
                return None;
            }
            at = items.get(current).and_then(|next| next.parent.as_deref());
        }
        Some(parent.clone())
    };
    let mut children: BTreeMap<Option<String>, Vec<&Item>> = BTreeMap::new();
    for item in items.values() {
        children.entry(parent_of(item)).or_default().push(item);
    }
    for (parent, list) in &mut children {
        list.sort_by(|a, b| {
            let group = if parent.is_none() {
                a.group.cmp(&b.group)
            } else {
                std::cmp::Ordering::Equal
            };
            group
                .then_with(|| a.start.total_cmp(&b.start))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    let first = items
        .values()
        .map(|i| i.start)
        .fold(f64::INFINITY, f64::min);
    let last = items
        .values()
        .map(|i| i.start + i.duration)
        .fold(f64::NEG_INFINITY, f64::max);
    let (first, span) = if let Some(zone) = clock {
        let hour = 3_600_000.0;
        let offset = jiff::Timestamp::from_millisecond(first as i64)
            .map(|instant| f64::from(zone.to_offset(instant).seconds()) * 1000.0)
            .unwrap_or_default();
        let first = ((first + offset) / hour).floor() * hour - offset;
        let step = (((last - first) / hour / 4.0).ceil().max(1.0)) * hour;
        (first, step * 4.0)
    } else {
        (first, last - first)
    };
    let mut rows = Vec::new();
    let mut stack: Vec<(Option<String>, usize, usize)> = vec![(None, 0, 0)];
    // Depth first, iteratively: (parent, depth, next child index).
    while let Some((parent, depth, index)) = stack.pop() {
        let Some(item) = children.get(&parent).and_then(|list| list.get(index)) else {
            continue;
        };
        stack.push((parent, depth, index + 1));
        let offset = item.start - first;
        let (left, width) = if span == 0.0 {
            (0.0, 100.0)
        } else {
            (offset / span * 100.0, item.duration / span * 100.0)
        };
        rows.push((item, depth, item.duration, left, width));
        stack.push((Some(item.id.clone()), depth + 1, 0));
    }
    let rows = rows
        .into_iter()
        .map(|(item, depth, duration, left, width)| {
            let mut row = object([
                ("key", Value::from(item.id.clone())),
                ("label", Value::from(item.label.clone())),
                ("depth", Value::from(depth)),
                ("duration", number(duration)),
                ("left", number(left)),
                ("width", number(width)),
            ]);
            if clock.is_some() {
                row["start"] = number(item.start);
            }
            if let Some(group) = item.group.as_deref() {
                row["group"] = Value::from(group);
            }
            if let Some(detail) = item.detail.as_deref() {
                row["detail"] = Value::from(detail);
            }
            if item.flagged {
                row["flag"] = props
                    .get("flagLabel")
                    .cloned()
                    .unwrap_or_else(|| Value::from("!"));
            }
            row
        })
        .collect();
    (rows, span, first)
}

/// A finite number as JSON, an integer when it is whole.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// The model (`render-models/kn.interval-tree.v1`).
pub(crate) fn interval_tree_model(
    props: &Map<String, Value>,
    data: SourceData,
    selected: Option<&Value>,
    time_zone: &str,
    locale: &dyn Locale,
) -> Value {
    let result = match data {
        SourceData::Pending => return object([("data", Value::from("pending"))]),
        SourceData::Error => return object([("data", Value::from("error"))]),
        SourceData::Ready(result) => result,
    };
    let clock_zone = props
        .get("clockZone")
        .and_then(Value::as_str)
        .map(|zone| if zone == "view" { time_zone } else { zone });
    let clock = clock_zone.and_then(crate::daterange::time_zone);
    let clock_zone = clock_zone.filter(|_| clock.is_some());
    let (rows, span, first) = layout(rows_of(result), props, clock.as_ref());
    let selectable = props.get("select").is_some_and(Value::is_string);
    let duration_text = |ms: &Value| cell_text(Some(ms), "duration", time_zone, locale);
    let clock_text = |at: &Value, zone: &str| {
        format_value(
            at,
            Some(&json!({"kind": "datetime", "dateForm": "time"})),
            zone,
            locale,
        )
    };
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|mut row| {
            if let Some(map) = row.as_object_mut() {
                let text = duration_text(map.get("duration").unwrap_or(&Value::Null));
                let chosen = selectable && selected == map.get("key");
                if let (Some(zone), Some(start)) = (clock_zone, map.remove("start")) {
                    let end = number(
                        start.as_f64().unwrap_or_default()
                            + map["duration"].as_f64().unwrap_or_default(),
                    );
                    map.insert("startText".into(), Value::from(clock_text(&start, zone)));
                    map.insert("endText".into(), Value::from(clock_text(&end, zone)));
                }
                map.insert("durationText".into(), Value::from(text));
                map.insert("selected".into(), Value::Bool(chosen));
            }
            row
        })
        .collect();
    let parts: &[f64] = if rows.is_empty() {
        &[]
    } else {
        &[0.0, 0.25, 0.5, 0.75, 1.0]
    };
    let ticks: Vec<Value> = parts
        .iter()
        .map(|part| {
            let at = number(span * part);
            let text = match clock_zone {
                Some(zone) => clock_text(&number(first + span * part), zone),
                None => duration_text(&at),
            };
            object([("text", Value::from(text)), ("at", at)])
        })
        .collect();
    object([
        ("data", Value::from("ready")),
        ("empty", Value::Bool(rows.is_empty())),
        ("rows", Value::Array(rows)),
        ("span", number(span)),
        ("ticks", Value::Array(ticks)),
        ("selectable", Value::Bool(selectable)),
    ])
}

// ---- the timeline that moves (kn-dev spec p8/31 R13–R19) ----

pub(crate) const KEY: &str = "kn.interval-tree";
const DEFAULT_SNAP: i64 = 15;
/// The share of the axis a marker (a row with no end) keeps free of its lane's other rows.
const MARKER_SHARE: i64 = 48;
const NONE_LABEL: &str = "blocks.move.unassigned";

/// The node's `move` prop, when it has one.
pub(crate) fn move_of(props: &Map<String, Value>) -> Option<&Map<String, Value>> {
    props.get("move").and_then(Value::as_object)
}

/// What the block reads of its props, its collection's definition and the zone.
struct Plan {
    collection: String,
    schema: Value,
    types: FieldTypes,
    start: Value,
    end: Option<Value>,
    lane: Option<Value>,
    zone: TimeZone,
    zone_name: String,
    /// `DATE` fields: days, not instants.
    date: bool,
    snap: i64,
    from: Timestamp,
    to: Timestamp,
    writable: bool,
}

impl Plan {
    /// The fields a move may write.
    fn fields(&self) -> Vec<Value> {
        self.lane
            .iter()
            .chain([&self.start])
            .chain(&self.end)
            .cloned()
            .collect()
    }

    /// Where a value of the start or end field falls: a `DATE` at its midnight.
    fn at(&self, value: &Value) -> Option<Timestamp> {
        if !self.date {
            return instant_of(value);
        }
        let day: Date = value.as_str()?.get(..10)?.parse().ok()?;
        Some(day.to_zoned(self.zone.clone()).ok()?.timestamp())
    }

    /// Where a bar ending at `value` stops: a `DATE` range holds its last day (spec p2/48 R5).
    fn until(&self, value: &Value) -> Option<Timestamp> {
        if !self.date {
            return instant_of(value);
        }
        let day: Date = value.as_str()?.get(..10)?.parse().ok()?;
        let next = day.tomorrow().ok()?;
        Some(next.to_zoned(self.zone.clone()).ok()?.timestamp())
    }

    /// R18: the new start of a drop at `at` of the axis, on the zone's clock.
    fn dropped(&self, at: f64) -> Option<Timestamp> {
        let from = self.from.as_millisecond();
        let span = self.to.as_millisecond() - from;
        let wanted = Timestamp::from_millisecond(from + (at * span as f64).round() as i64).ok()?;
        let local = wanted.to_zoned(self.zone.clone()).datetime();
        let seconds = i64::from(local.hour()) * 3600
            + i64::from(local.minute()) * 60
            + i64::from(local.second());
        let step = if self.date { 86_400 } else { self.snap * 60 };
        let rounded = (seconds + step / 2) / step * step;
        let mut day = local.date();
        if rounded >= 86_400 {
            day = day.tomorrow().ok()?;
        }
        let rounded = rounded % 86_400;
        let time = jiff::civil::Time::new(
            (rounded / 3600) as i8,
            (rounded % 3600 / 60) as i8,
            (rounded % 60) as i8,
            0,
        )
        .ok()?;
        // A time that does not exist takes the next valid one, an ambiguous one the earlier.
        Some(
            day.to_datetime(time)
                .to_zoned(self.zone.clone())
                .ok()?
                .timestamp(),
        )
    }

    /// A start or end field's wire value of an instant.
    fn wire(&self, at: Timestamp) -> Value {
        if self.date {
            Value::from(at.to_zoned(self.zone.clone()).date().to_string())
        } else {
            Value::from(at.to_string())
        }
    }

    /// The values of a move whose start becomes `new`: the end keeps its distance.
    fn moved(&self, record: &Value, new: Timestamp) -> Map<String, Value> {
        let mut values = Map::new();
        values.insert(name_of(&self.start).to_owned(), self.wire(new));
        let old = field_value(record, name_of(&self.start)).and_then(|value| self.at(value));
        let end = self
            .end
            .as_ref()
            .and_then(|field| Some((name_of(field), field_value(record, name_of(field))?)));
        if let (Some(old), Some((name, end))) = (old, end) {
            let moved = if self.date {
                let day = |at: Timestamp| at.to_zoned(self.zone.clone()).date();
                self.at(end).and_then(|end| {
                    day(end)
                        .checked_add(day(new).duration_since(day(old)))
                        .ok()
                        .map(|date| Value::from(date.to_string()))
                })
            } else {
                self.at(end)
                    .and_then(|end| end.checked_add(new.duration_since(old)).ok())
                    .map(|end| self.wire(end))
            };
            if let Some(moved) = moved {
                values.insert(name.to_owned(), moved);
            }
        }
        values
    }
}

/// The collection the source reads, which is the one written.
fn collection_of<'a>(controller: &'a Controller, props: &Map<String, Value>) -> Option<&'a str> {
    let source = props.get("source")?.as_str()?;
    str_of(controller.source_map().get(source)?, "collection")
}

/// `Err` is the model's `data`: `pending` or `error`.
fn plan(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
) -> Result<Plan, &'static str> {
    let moving = move_of(props).ok_or("error")?;
    let collection = collection_of(controller, props).ok_or("error")?.to_owned();
    let schema = match controller.catalog_status(&format!("collection:{collection}")) {
        Some(Catalog::Ready(schema)) => schema.clone(),
        Some(Catalog::Error(_)) => return Err("error"),
        _ => return Err("pending"),
    };
    if matches!(
        controller.catalog_status("field-types"),
        None | Some(Catalog::Pending)
    ) {
        return Err("pending");
    }
    let field = |member: &str| {
        moving
            .get(member)
            .and_then(Value::as_str)
            .map(|name| field_named(&schema, name).cloned().ok_or("error"))
            .transpose()
    };
    let start = field("startField")?.ok_or("error")?;
    let end = field("endField")?;
    let lane = field("laneField")?;
    let zone_name = match props.get("clockZone").and_then(Value::as_str) {
        None | Some("view") => env.time_zone,
        Some(zone) => zone,
    };
    let zone = crate::daterange::time_zone(zone_name)
        .or_else(|| crate::daterange::time_zone(env.time_zone))
        .ok_or("error")?;
    let axis = |name: &str| props.get(name).and_then(instant_of);
    let (Some(from), Some(to)) = (axis("from"), axis("to")) else {
        return Err("error");
    };
    if to <= from {
        return Err("error");
    }
    let date = str_of(&start, "type") == Some("DATE");
    let snap = if date {
        1440
    } else {
        moving
            .get("snapMinutes")
            .and_then(Value::as_i64)
            .unwrap_or(DEFAULT_SNAP)
            .clamp(1, 1440)
    };
    let written: Vec<&Value> = lane.iter().chain([&start]).chain(&end).collect();
    let writable = record_move::writable(env, &schema, &collection, &written);
    Ok(Plan {
        types: controller.known_field_types(),
        zone_name: zone_name.to_owned(),
        collection,
        schema,
        start,
        end,
        lane,
        zone,
        date,
        snap,
        from,
        to,
        writable,
    })
}

/// A row on the axis.
struct Drawn {
    key: String,
    /// The record as read, and as drawn.
    read: Value,
    shown: Value,
    label: String,
    lane: Option<String>,
    start: Timestamp,
    /// The end; `None` for a marker.
    end: Option<Timestamp>,
    left: f64,
    width: f64,
    /// The start is before `from`: the drawn edge is not the start.
    clipped: bool,
    track: usize,
}

struct Timeline {
    lanes: Vec<(Option<String>, String)>,
    tracks: Vec<usize>,
    rows: Vec<Drawn>,
    truncated: bool,
}

/// The lanes source's name.
fn lanes_source(moving: &Map<String, Value>) -> Option<&str> {
    moving
        .get("lanes")
        .and_then(|lanes| str_of(lanes, "source"))
}

/// The lane's label as a row carries it, else the value's picklist label.
fn lane_label(field: &Value, record: &Value, value: &str) -> String {
    let name = name_of(field);
    if let Some(label) = record["relationships"][name]["meta"]["label"].as_str() {
        return label.to_owned();
    }
    field["picklist"]["values"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["value"] == value)
        .and_then(|option| str_of(option, "label"))
        .unwrap_or(value)
        .to_owned()
}

/// R16: the lanes, and R17: the bars on the axis, each in a track of its lane.
fn timeline(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    plan: &Plan,
    result: &Value,
) -> Timeline {
    let fields = plan.fields();
    let id_path = path_of(props, "id", "id");
    let label_path = path_of(props, "label", "name");
    let records: Vec<(Value, Value)> = rows_of(result)
        .iter()
        .map(|record| {
            let shown = record_move::overlaid(controller, node, &fields, record);
            (record.clone(), shown)
        })
        .collect();
    let lane_name = plan.lane.as_ref().map(name_of);
    let lane_of = |record: &Value| lane_name.and_then(|name| text(field_value(record, name)));

    let mut lanes: Vec<(Option<String>, String)> = Vec::new();
    let mut truncated = false;
    if let Some(field) = &plan.lane {
        let moving = move_of(props);
        if let Some(source) = moving.and_then(lanes_source) {
            truncated = controller.paging(source).0;
            let target = str_of(&field["reference"], "target").unwrap_or_default();
            let label = moving
                .and_then(|moving| moving.get("lanes"))
                .and_then(|lanes| str_of(lanes, "label"));
            if let Ok(value) = controller.source_ref(source) {
                for record in rows_of(value) {
                    let Some(id) = str_of(record, "id") else {
                        continue;
                    };
                    let named = label
                        .and_then(|label| text(field_value(record, label)))
                        .or_else(|| record["meta"]["displayLabel"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| {
                            crate::fields::display_value(record, controller.schema_of(target))
                        });
                    lanes.push((Some(id.to_owned()), named));
                }
            }
        } else {
            for option in field["picklist"]["values"].as_array().into_iter().flatten() {
                if option["active"] != Value::Bool(false)
                    && let Some(value) = str_of(option, "value")
                {
                    let label = str_of(option, "label").unwrap_or(value);
                    lanes.push((Some(value.to_owned()), label.to_owned()));
                }
            }
        }
        for (_, shown) in &records {
            if let Some(value) = lane_of(shown)
                && !lanes.iter().any(|(key, _)| key.as_deref() == Some(&value))
            {
                let label = lane_label(field, shown, &value);
                lanes.push((Some(value), label));
            }
        }
        if field["required"] != Value::Bool(true)
            || records.iter().any(|(_, shown)| lane_of(shown).is_none())
        {
            lanes.push((None, message(env, NONE_LABEL, &[])));
        }
    } else {
        lanes.push((None, String::new()));
    }

    let from = plan.from.as_millisecond();
    let span = plan.to.as_millisecond() - from;
    let mut seen = BTreeSet::new();
    let mut rows: Vec<Drawn> = Vec::new();
    for (read, shown) in records {
        let Some(key) = text(path_value(&shown, &id_path)) else {
            continue;
        };
        let Some(start) =
            field_value(&shown, name_of(&plan.start)).and_then(|value| plan.at(value))
        else {
            continue;
        };
        if !seen.insert(key.clone()) {
            continue;
        }
        let end = plan
            .end
            .as_ref()
            .and_then(|field| field_value(&shown, name_of(field)))
            .and_then(|value| plan.until(value))
            .filter(|end| *end > start);
        let begins = start.as_millisecond() - from;
        let ends = end.map(|end| end.as_millisecond() - from);
        let drawn = match ends {
            Some(ends) => ends > 0 && begins < span,
            None => begins >= 0 && begins < span,
        };
        if !drawn {
            continue;
        }
        let left = begins.max(0) as f64 / span as f64 * 100.0;
        let width = ends.map_or(0.0, |ends| {
            (ends.min(span) - begins.max(0)) as f64 / span as f64 * 100.0
        });
        let lane = lane_of(&shown);
        let label = text(path_value(&shown, &label_path))
            .unwrap_or_else(|| chip_title(&shown, Some(&plan.schema)));
        rows.push(Drawn {
            key,
            read,
            shown,
            label,
            lane,
            start,
            end,
            left,
            width,
            clipped: begins < 0,
            track: 0,
        });
    }
    let lane_at = |lane: &Option<String>| lanes.iter().position(|(key, _)| key == lane);
    rows.sort_by(|a, b| {
        lane_at(&a.lane)
            .cmp(&lane_at(&b.lane))
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.key.cmp(&b.key))
    });
    // The first track of the lane free at the row's start.
    let mut free: Vec<Vec<i64>> = vec![Vec::new(); lanes.len()];
    for row in &mut rows {
        let Some(lane) = lane_at(&row.lane) else {
            continue;
        };
        let start = row.start.as_millisecond();
        let end = row
            .end
            .map_or(start + span / MARKER_SHARE, |end| end.as_millisecond());
        let tracks = &mut free[lane];
        row.track = tracks
            .iter()
            .position(|until| *until <= start)
            .unwrap_or_else(|| {
                tracks.push(0);
                tracks.len() - 1
            });
        tracks[row.track] = end;
    }
    let tracks = free.iter().map(|tracks| tracks.len().max(1)).collect();
    Timeline {
        lanes,
        tracks,
        rows,
        truncated,
    }
}

/// The model with `move` (`render-models/kn.interval-tree.v1`).
pub(crate) fn move_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    data: SourceData,
    selected: Option<&Value>,
) -> Value {
    let status = |status: &str| object([("data", Value::from(status))]);
    let result = match data {
        SourceData::Pending => return status("pending"),
        SourceData::Error => return status("error"),
        SourceData::Ready(result) => result,
    };
    let plan = match plan(controller, env, props) {
        Ok(plan) => plan,
        Err(data) => return status(data),
    };
    let lanes_pending = move_of(props)
        .and_then(lanes_source)
        .is_some_and(|source| matches!(controller.source_ref(source), Err(Resolved::Pending)));
    if lanes_pending {
        return status("pending");
    }
    let drawn = timeline(controller, env, node, props, &plan, result);
    let fields = plan.fields();
    let locale = env.locale;
    let zone = plan.zone_name.as_str();
    let span = plan.to.as_millisecond() - plan.from.as_millisecond();
    let format = |at: Timestamp, format: Value| {
        format_value(&Value::from(at.to_string()), Some(&format), zone, locale)
    };
    let clock = json!({"kind": "datetime", "dateForm": "time"});
    let day = |at: Timestamp| {
        let date = at.to_zoned(plan.zone.clone()).date().to_string();
        format_value(
            &Value::from(date),
            Some(&json!({"kind": "date"})),
            zone,
            locale,
        )
    };
    let moment = |at: Timestamp| {
        if plan.date {
            day(at)
        } else if span > 86_400_000 {
            // More than a day on the axis: a time alone would not say which.
            format(at, json!({"kind": "datetime"}))
        } else {
            format(at, clock.clone())
        }
    };
    let selectable = props.get("select").is_some_and(Value::is_string);
    let detail_path = props.get("detail").and_then(Value::as_array);
    let flag_path = props.get("flag").and_then(Value::as_array);
    let mut movable_any = false;
    let rows: Vec<Value> = drawn
        .rows
        .iter()
        .map(|row| {
            let duration = row
                .end
                .map_or(0, |end| end.as_millisecond() - row.start.as_millisecond());
            let duration = Value::from(duration);
            let movable = plan.writable && record_move::updated_at(&row.read).is_some();
            movable_any |= movable;
            let mut out = object([
                ("key", Value::from(row.key.as_str())),
                ("label", Value::from(row.label.as_str())),
                ("depth", Value::from(0)),
                ("duration", duration.clone()),
                (
                    "durationText",
                    Value::from(match row.end {
                        Some(_) => cell_text(Some(&duration), "duration", zone, locale),
                        None => String::new(),
                    }),
                ),
                ("left", number(row.left)),
                ("width", number(row.width)),
                (
                    "selected",
                    Value::Bool(selectable && selected == Some(&Value::from(row.key.as_str()))),
                ),
                ("lane", row.lane.as_deref().map_or(Value::Null, Value::from)),
                ("track", Value::from(row.track)),
                ("movable", Value::Bool(movable)),
                ("startText", Value::from(moment(row.start))),
            ]);
            match row.end {
                // A `DATE` bar's end is the day after its last.
                Some(end) => {
                    let last = if plan.date {
                        end.checked_sub(SignedDuration::from_secs(1)).unwrap_or(end)
                    } else {
                        end
                    };
                    out["endText"] = Value::from(moment(last));
                }
                None => out["marker"] = Value::Bool(true),
            }
            if row.clipped {
                out["clipped"] = Value::Bool(true);
            }
            if let Some(detail) = detail_path
                .and_then(|path| text(path_value(&row.shown, path)))
                .or_else(|| text(props.get("missingDetail")))
            {
                out["detail"] = Value::from(detail);
            }
            if flag_path
                .and_then(|path| path_value(&row.shown, path))
                .and_then(Value::as_bool)
                == Some(true)
            {
                out["flag"] = props
                    .get("flagLabel")
                    .cloned()
                    .unwrap_or_else(|| Value::from("!"));
            }
            if record_move::in_flight(controller, node) == Some(row.key.as_str()) {
                out["busy"] = Value::Bool(true);
            }
            out
        })
        .collect();
    let ticks: Vec<Value> = [0, 1, 2, 3, 4]
        .into_iter()
        .map(|quarter| {
            let at = span * quarter / 4;
            let instant =
                Timestamp::from_millisecond(plan.from.as_millisecond() + at).unwrap_or(plan.from);
            let label = if plan.date {
                day(instant)
            } else if span > 86_400_000 {
                format(instant, json!({"kind": "datetime"}))
            } else {
                format(instant, clock.clone())
            };
            object([("text", Value::from(label)), ("at", Value::from(at))])
        })
        .collect();
    let lanes: Vec<Value> = drawn
        .lanes
        .iter()
        .zip(&drawn.tracks)
        .map(|((key, label), tracks)| {
            object([
                ("key", key.as_deref().map_or(Value::Null, Value::from)),
                ("label", Value::from(label.as_str())),
                ("tracks", Value::from(*tracks)),
            ])
        })
        .collect();
    let mut model = object([
        ("data", Value::from("ready")),
        ("empty", Value::Bool(rows.is_empty())),
        ("rows", Value::Array(rows)),
        ("span", Value::from(span)),
        ("ticks", Value::Array(ticks)),
        ("selectable", Value::Bool(selectable)),
        ("lanes", Value::Array(lanes)),
        ("from", Value::from(plan.from.to_string())),
        ("to", Value::from(plan.to.to_string())),
        ("snap", Value::from(plan.snap)),
    ]);
    if drawn.truncated {
        model["lanesTruncated"] = Value::from(message(env, "blocks.move.lanesTruncated", &[]));
    }
    let lifecycle = plan.lane.as_ref().is_some_and(record_move::bound);
    record_move::members(
        controller,
        env,
        node,
        &fields,
        &plan.types,
        "error",
        movable_any,
        lifecycle,
        &mut model,
    );
    model
}

/// The block's first reads: the collection's definition, the field types and, for named lanes,
/// the target's definition.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(moving) = move_of(props) else {
        return;
    };
    let Some(collection) = collection_of(controller, props).map(str::to_owned) else {
        return;
    };
    let schema = controller.collection_schema(io, node, &collection);
    controller.field_types(io, node);
    lane_target(controller, io, node, moving, schema);
}

fn lane_target(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    moving: &Map<String, Value>,
    schema: Catalog,
) {
    let (Catalog::Ready(schema), Some(_), Some(lane)) = (
        schema,
        lanes_source(moving),
        moving.get("laneField").and_then(Value::as_str),
    ) else {
        return;
    };
    let target = field_named(&schema, lane).and_then(|field| str_of(&field["reference"], "target"));
    if let Some(target) = target {
        controller.collection_schema(io, node, target);
    }
}

/// A definition the block waited on answered.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    // Again: the lane's target is known once the collection's definition is.
    start(controller, io, node, props);
    if record_move::dialog(controller, node).is_some()
        && let Ok(plan) = plan(controller, env, props)
    {
        record_move::resume_searches(controller, io, node, &plan.fields());
    }
    let reads = controller.local(node, "reads").and_then(Value::as_u64);
    controller.set_local(io, node, "reads", Value::from(reads.unwrap_or(0) + 1));
}

/// The block's answers: its move and its dialog's searches.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if record_move::search_answered(controller, io, node, step, reply) {
        return;
    }
    if !step.starts_with(record_move::STEP) {
        return;
    }
    record_move::answered(controller, io, env, node, reply);
    let source = controller
        .block_props(node)
        .and_then(|props| str_of_map(props, "source"));
    if let Some(source) = source {
        controller.refresh_source(io, &source);
    }
}

fn str_of_map(props: &Map<String, Value>, name: &str) -> Option<String> {
    props.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// The move and dialog events; `false` for any other, and without `move`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if move_of(props).is_none() {
        return false;
    }
    let taken = matches!(
        name,
        "move"
            | "undoMove"
            | "dismissUndo"
            | "dismissMoveError"
            | "moveOpen"
            | "moveChange"
            | "moveSearch"
            | "moveConfirm"
            | "moveCancel"
    );
    let Ok(plan) = plan(controller, env, props) else {
        return taken;
    };
    let Some(result) = props
        .get("source")
        .and_then(Value::as_str)
        .and_then(|source| controller.source_ref(source).ok())
        .cloned()
    else {
        return taken;
    };
    let fields = plan.fields();
    if name == "moveChange" {
        change(controller, io, env, node, &plan, payload);
        return true;
    }
    if record_move::common_event(controller, io, node, name, payload, &fields) {
        return true;
    }
    let drawn = timeline(controller, env, node, props, &plan, &result);
    let key = str_of(payload, "key");
    let row = |key: Option<&str>| {
        drawn
            .rows
            .iter()
            .find(|row| Some(row.key.as_str()) == key && plan.writable)
    };
    match name {
        "move" => {
            let (Some(row), Some(to)) = (row(key), payload["to"].as_object()) else {
                return true;
            };
            let mut values = Map::new();
            let mut labels = Map::new();
            if let Some(at) = to.get("at") {
                let Some(new) = at
                    .as_f64()
                    .filter(|at| (0.0..=1.0).contains(at))
                    .and_then(|at| plan.dropped(at))
                else {
                    return true;
                };
                values = plan.moved(&row.shown, new);
            }
            if let Some(lane) = to.get("lane") {
                let projected = drawn.lanes.iter().find(|(each, _)| {
                    each.as_deref()
                        .map_or(lane.is_null(), |each| *lane == *each)
                });
                let (Some(field), Some((_, label))) = (&plan.lane, projected) else {
                    return true;
                };
                values.insert(name_of(field).to_owned(), lane.clone());
                if !lane.is_null() {
                    labels.insert(name_of(field).to_owned(), Value::from(label.as_str()));
                }
            }
            write(controller, io, node, &plan, row, values, labels);
        }
        "undoMove" => {
            let records: Vec<Value> = rows_of(&result).to_vec();
            record_move::undo(controller, io, node, &plan.collection, &fields, &records);
        }
        "moveOpen" => {
            if let Some(row) = row(key).filter(|row| record_move::updated_at(&row.read).is_some()) {
                record_move::open(
                    controller,
                    io,
                    env,
                    node,
                    &row.key,
                    row.label.clone(),
                    &fields,
                    &plan.types,
                    &row.shown,
                );
            }
        }
        "moveConfirm" => confirm(controller, io, env, node, &plan, &drawn),
        _ => {}
    }
    taken
}

fn write(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    plan: &Plan,
    row: &Drawn,
    values: Map<String, Value>,
    labels: Map<String, Value>,
) {
    record_move::start(
        controller,
        io,
        node,
        record_move::Move {
            collection: &plan.collection,
            fields: &plan.fields(),
            record: &row.read,
            title: row.label.clone(),
            values,
            labels,
        },
    );
}

/// A dialog value. Until the user edits the end, a new start carries it along.
fn change(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    plan: &Plan,
    payload: &Value,
) {
    record_move::common_event(controller, io, node, "moveChange", payload, &plan.fields());
    let (Some(mut dialog), Some(field), Some(end)) = (
        record_move::dialog(controller, node),
        str_of(payload, "field"),
        &plan.end,
    ) else {
        return;
    };
    if field == name_of(end) {
        dialog["touchedEnd"] = Value::Bool(true);
    } else if field == name_of(&plan.start) && dialog["touchedEnd"] != true {
        let start = |values: &Value| {
            record_move::converted(env, &plan.start, &plan.types, &values[name_of(&plan.start)])
                .ok()
                .and_then(|value| plan.at(&value))
        };
        let initial = &dialog["initial"];
        let (Some(old), Some(new)) = (start(initial), start(&dialog["values"])) else {
            return;
        };
        let name = name_of(end);
        let Ok(value) = record_move::converted(env, end, &plan.types, &initial[name]) else {
            return;
        };
        let Some(stored) = plan.at(&value) else {
            return;
        };
        let moved = if plan.date {
            let day = |at: Timestamp| at.to_zoned(plan.zone.clone()).date();
            let Ok(date) = day(stored).checked_add(day(new).duration_since(day(old))) else {
                return;
            };
            Value::from(date.to_string())
        } else {
            let Ok(at) = stored.checked_add(new.duration_since(old)) else {
                return;
            };
            Value::from(at.to_string())
        };
        dialog["values"][name] = to_control_value(
            renderer_of(end, &plan.types),
            &moved,
            &Map::new(),
            env.time_zone,
        );
    }
    record_move::set_dialog(controller, io, node, dialog);
}

/// Writes the dialog's changed controls; an untouched one keeps its stored value to the second.
fn confirm(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    plan: &Plan,
    drawn: &Timeline,
) {
    if record_move::in_flight(controller, node).is_some() {
        return;
    }
    let Some(mut dialog) = record_move::dialog(controller, node) else {
        return;
    };
    let Some(row) = drawn
        .rows
        .iter()
        .find(|row| Some(row.key.as_str()) == str_of(&dialog, "key") && plan.writable)
    else {
        return;
    };
    let mut values = Map::new();
    let mut failed = false;
    for field in plan.fields() {
        let name = name_of(&field).to_owned();
        let control = dialog["values"][name.as_str()].clone();
        if control == dialog["initial"][name.as_str()] {
            continue;
        }
        match record_move::converted(env, &field, &plan.types, &control) {
            Ok(value) => {
                values.insert(name, value);
            }
            Err(text) => {
                dialog["errors"][name.as_str()] = Value::from(text);
                failed = true;
            }
        }
    }
    if failed {
        record_move::set_dialog(controller, io, node, dialog);
        return;
    }
    record_move::set_dialog(controller, io, node, Value::Null);
    write(controller, io, node, plan, row, values, Map::new());
}

/// R15: the fields a mounted timeline adds to the `select` and `include` of the source `name`.
/// `Err` while the definition it needs is still read.
pub(crate) fn source_needs<'a>(
    name: &str,
    nodes: impl Iterator<Item = &'a Map<String, Value>>,
    schema_of: impl Fn(&str) -> Option<&'a Catalog>,
    collection: &str,
) -> Result<(Vec<String>, Vec<String>), ()> {
    let mut select = Vec::new();
    let mut include = Vec::new();
    for props in nodes {
        let Some(moving) = move_of(props) else {
            continue;
        };
        if props.get("source").and_then(Value::as_str) == Some(name) {
            let named = |member: &str| moving.get(member).and_then(Value::as_str);
            for field in ["startField", "endField", "laneField"]
                .into_iter()
                .filter_map(named)
            {
                select.push(field.to_owned());
            }
            select.push("updatedAt".to_owned());
            let Some(lane) = named("laneField") else {
                continue;
            };
            match schema_of(&format!("collection:{collection}")) {
                Some(Catalog::Ready(schema)) => {
                    if field_named(schema, lane)
                        .is_some_and(|field| field.get("reference").is_some())
                    {
                        include.push(lane.to_owned());
                    }
                }
                Some(Catalog::Error(_)) => {}
                _ => return Err(()),
            }
        }
        if lanes_source(moving) == Some(name)
            && let Some(label) = moving.get("lanes").and_then(|lanes| str_of(lanes, "label"))
        {
            select.push(label.to_owned());
        }
    }
    Ok((select, include))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rows_nest_by_parent_and_a_cycle_breaks_into_roots() {
        let source = [
            json!({"id": "b", "parentId": "a", "start": 10, "duration": 30, "name": "B"}),
            json!({"id": "a", "start": 0, "duration": 100, "name": "A"}),
            json!({"id": "c", "parentId": "a", "start": 5, "duration": -1}),
            json!({"id": "x", "parentId": "y", "start": 0}),
            json!({"id": "y", "parentId": "x", "start": 0}),
            json!({"start": 0}),
            json!({"id": "a", "start": 50}),
        ];
        let (rows, span, _) = layout(&source, &Map::new(), None);
        let order: Vec<(&str, u64)> = rows
            .iter()
            .map(|r| (r["key"].as_str().unwrap(), r["depth"].as_u64().unwrap()))
            .collect();
        assert_eq!(order, [("a", 0), ("c", 1), ("b", 1), ("x", 0), ("y", 0)]);
        assert_eq!(span, 100.0);
        assert_eq!(rows[2]["left"], json!(10));
        assert_eq!(rows[2]["width"], json!(30));
        assert_eq!(rows[1]["duration"], json!(0));
        assert_eq!(rows[1]["label"], json!("c"));
    }

    #[test]
    fn clock_rows_share_an_axis_and_group_by_area() {
        let source = json!({"data": [
            {"id": "a", "start": "2026-12-20T00:00:00Z", "end": "2026-12-20T07:30:00Z",
             "name": "Server", "employee": "Avery", "area": "Dining room", "coverage": true},
            {"id": "b", "start": "2026-12-19T23:00:00Z", "end": "2026-12-20T05:00:00Z",
             "name": "Bartender", "employee": "Sam", "area": "Bar"},
            {"id": "c", "start": "2026-12-19T23:00:00Z", "end": "2026-12-20T01:00:00Z",
             "name": "Host", "area": "Dining room"},
            {"id": "bad", "start": "2026-12-20T23:00:00Z", "end": "2026-12-20T13:00:00Z"}
        ]});
        let props = json!({"end": ["end"], "group": ["area"], "clockZone": "America/Denver",
            "detail": ["employee"], "missingDetail": "Unassigned", "flag": ["coverage"],
            "flagLabel": "Coverage needed"});
        let model = interval_tree_model(
            props.as_object().unwrap(),
            SourceData::Ready(&source),
            None,
            "UTC",
            &crate::format::FixtureLocale,
        );
        let rows = model["rows"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row["key"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
        assert_eq!(rows[0]["left"], json!(0));
        assert_eq!(rows[0]["width"], json!(50));
        assert_eq!(rows[1]["detail"], "Unassigned");
        assert_eq!(rows[2]["flag"], "Coverage needed");
        assert_eq!(rows[2]["duration"], json!(27_000_000));
        assert_eq!(
            rows[2]["endText"],
            "⟦datetime:2026-12-20T07:30:00Z|style=time|timeZone=America/Denver⟧"
        );
        assert_eq!(
            model["ticks"][0]["text"],
            "⟦datetime:2026-12-19T23:00:00Z|style=time|timeZone=America/Denver⟧"
        );
    }

    // ---- the timeline that moves (kn-dev spec p8/31) ----

    use crate::models::record_move::harness::{Drawn, TREE, fixture, replay};

    fn board() -> Drawn {
        replay(&fixture(TREE), None)
    }

    fn row(model: &Value, key: &str) -> Value {
        let rows = model["rows"].as_array().expect("rows");
        let found = rows.iter().find(|row| row["key"] == key);
        found.cloned().unwrap_or(Value::Null)
    }

    fn drop_at(key: &str, at: f64) -> Value {
        json!({"key": key, "to": {"at": at}})
    }

    #[test]
    fn lanes_by_id_with_empty_and_unassigned() {
        let model = board().model("board");
        assert_eq!(
            model["lanes"],
            json!([
                {"key": "ann", "label": "Ann", "tracks": 2},
                {"key": "ben", "label": "Ben", "tracks": 1},
                {"key": "cleo", "label": "Cleo", "tracks": 1},
                {"key": null, "label": "Unassigned", "tracks": 1}
            ])
        );
        assert_eq!(row(&model, "v3")["lane"], "ben");
        assert_eq!(row(&model, "v4")["lane"], Value::Null);
    }

    #[test]
    fn clipped_and_outside_bars() {
        let model = board().model("board");
        // 05:00–07:00 on an axis from 06:00: the hour inside, of twelve.
        assert_eq!(row(&model, "v4")["left"], json!(0));
        assert_eq!(row(&model, "v4")["clipped"], true);
        assert_eq!(row(&model, "v3")["clipped"], Value::Null);
        assert_eq!(row(&model, "v4")["duration"], json!(7_200_000));
        let width = row(&model, "v4")["width"].as_f64().expect("width");
        assert!((width - 100.0 / 12.0).abs() < 1e-9, "{width}");
        assert_eq!(row(&model, "v5"), Value::Null);
        assert_eq!(row(&model, "v3")["marker"], true);
        assert_eq!(row(&model, "v3")["width"], json!(0));
    }

    #[test]
    fn overlapping_bars_get_tracks() {
        let model = board().model("board");
        assert_eq!(row(&model, "v1")["track"], 0);
        assert_eq!(row(&model, "v2")["track"], 1);
    }

    #[test]
    fn snaps_on_the_zone_clock() {
        // 0.3 of 06:00Z–18:00Z is 09:36Z, 11:36 in Berlin: 11:30 there.
        let patches = board().patches("board", drop_at("v1", 0.3));
        assert_eq!(
            patches[0]["body"]["data"]["attributes"]["startsAt"],
            "2026-03-31T09:30:00Z"
        );
        assert!(board().patches("board", drop_at("v1", 1.5)).is_empty());
    }

    #[test]
    fn keeps_duration() {
        let patches = board().patches("board", drop_at("v2", 0.5));
        assert_eq!(
            patches[0]["body"]["data"]["attributes"],
            json!({"startsAt": "2026-03-31T12:00:00Z", "endsAt": "2026-03-31T14:00:00Z"})
        );
        // A marker has no end to move.
        let patches = board().patches("board", drop_at("v3", 0.75));
        assert_eq!(
            patches[0]["body"]["data"]["attributes"],
            json!({"startsAt": "2026-03-31T15:00:00Z"})
        );
    }

    #[test]
    fn date_field_snaps_to_day() {
        let mut file = fixture(TREE);
        for step in file["steps"].as_array_mut().into_iter().flatten() {
            let fields = step.pointer_mut("/input/result/body/data/attributes/fields");
            for field in fields.and_then(Value::as_array_mut).into_iter().flatten() {
                if field["type"] == "DATETIME" {
                    field["type"] = json!("DATE");
                }
            }
            let nodes = step.pointer_mut("/input/result/body/data/attributes/definition/nodes");
            for node in nodes.and_then(Value::as_array_mut).into_iter().flatten() {
                // Ten days from Monday 30 March, Berlin midnight to midnight.
                node["props"]["from"] = json!("2026-03-29T22:00:00Z");
                node["props"]["to"] = json!("2026-04-08T22:00:00Z");
            }
            let records = step.pointer_mut("/input/result/body/data");
            for record in records.and_then(Value::as_array_mut).into_iter().flatten() {
                if record["id"] == "v1" {
                    record["attributes"]["startsAt"] = json!("2026-03-30");
                    record["attributes"]["endsAt"] = json!("2026-03-31");
                }
            }
        }
        let mut board = replay(&file, None);
        let model = board.model("board");
        assert_eq!(model["snap"], 1440);
        // The range holds its last day.
        assert_eq!(row(&model, "v1")["width"], json!(20));
        let patches = board.patches("board", drop_at("v1", 0.33));
        assert_eq!(
            patches[0]["body"]["data"]["attributes"],
            json!({"startsAt": "2026-04-02", "endsAt": "2026-04-03"})
        );
    }
}
