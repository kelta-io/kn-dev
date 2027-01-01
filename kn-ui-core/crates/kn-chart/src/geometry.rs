//! Pixels for a chart's model (kn-dev spec p2/43 R16, R22, p8/36 R39, p11/04 R26–R31).

use std::collections::BTreeSet;
use std::f64::consts::TAU;
use std::fmt::Write;

use serde_json::Value;

use crate::json::{index, list, number};

const TOP: f64 = 8.0;
const RIGHT: f64 = 12.0;
const BOTTOM: f64 = 24.0;
const LEFT: f64 = 48.0;
/// About one x tick per this many pixels.
const X_TICK_SPACING: f64 = 72.0;
/// About one y tick per this many pixels.
const Y_TICK_SPACING: f64 = 40.0;
/// The hole of a share's ring, of its radius.
const HOLE: f64 = 0.62;

/// The area the marks stand in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Plot {
    /// Its left edge.
    pub left: f64,
    /// Its top edge.
    pub top: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// A tick across.
#[derive(Clone, Debug, PartialEq)]
pub struct XTick {
    /// Across, in pixels.
    pub x: f64,
    /// The index in the model's `xValues`.
    pub x_index: usize,
    /// `None` for the empty key: the renderer has the word.
    pub label: Option<String>,
}

/// A tick up.
#[derive(Clone, Debug, PartialEq)]
pub struct YTick {
    /// Down, in pixels.
    pub y: f64,
    /// The value it stands for.
    pub value: f64,
    /// Its text.
    pub label: String,
}

/// One upright bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// Across, in pixels.
    pub x: f64,
    /// Down, in pixels.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// The index in the model's `xValues`.
    pub x_index: usize,
    /// The value it stands for.
    pub value: f64,
}

/// One dot of a scatter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    /// Across, in pixels.
    pub x: f64,
    /// Down, in pixels.
    pub y: f64,
    /// The index in the model's `xValues`.
    pub x_index: usize,
}

/// The marks of one series: a path (line, area), bars, or points (scatter).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    /// The index in the model's `series`.
    pub index: usize,
    /// The series' id.
    pub id: String,
    /// One SVG path `d`; a gap starts a new `M`.
    pub path: Option<String>,
    /// Bar: one per drawn value.
    pub bars: Option<Vec<Bar>>,
    /// Scatter: one per drawn point.
    pub points: Option<Vec<Point>>,
}

/// Where a pointer or the keyboard finds an x value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    /// The index in the model's `xValues`.
    pub x_index: usize,
    /// Across, in pixels.
    pub x: f64,
}

/// A sideways bar, in fractions of the domain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HorizontalBar {
    /// The index in the model's `series`.
    pub index: usize,
    /// The index in the model's `xValues`.
    pub x_index: usize,
    /// Where it starts.
    pub start: f64,
    /// How long it is.
    pub size: f64,
}

/// A share's ring. Its parts are filled by the even-odd rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    /// Across, in pixels.
    pub x: f64,
    /// Down, in pixels.
    pub y: f64,
    /// The outer radius.
    pub outer: f64,
    /// The radius of the hole.
    pub inner: f64,
    /// Its parts, clockwise from the top.
    pub parts: Vec<Part>,
}

/// One part of a ring.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// The index in the model's `share.parts`.
    pub index: usize,
    /// An SVG path.
    pub path: String,
}

/// The reference line: its y, and for sideways bars its fraction of the domain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reference {
    /// Down, in pixels.
    pub y: f64,
    /// Its fraction of the domain.
    pub at: f64,
}

/// A chart in pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    /// Where the marks stand.
    pub plot: Plot,
    /// The ticks across that fit.
    pub x_ticks: Vec<XTick>,
    /// The ticks up that fit.
    pub y_ticks: Vec<YTick>,
    /// The marks of each shown series.
    pub series: Vec<Series>,
    /// One per x value, for a pointer and the keyboard.
    pub targets: Vec<Target>,
    /// The y of the value 0.
    pub baseline: f64,
    /// Sideways bars: each x value's.
    pub rows: Option<Vec<Vec<HorizontalBar>>>,
    /// A share.
    pub ring: Option<Ring>,
    /// The reference line.
    pub reference: Option<Reference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawn {
    Bar,
    Line,
    Area,
    Share,
    Scatter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stack {
    No,
    Sum,
    Percent,
}

/// JavaScript's `Math.round(value * 100) / 100`, without a negative zero.
fn round(value: f64) -> f64 {
    (value * 100.0 + 0.5).floor() / 100.0 + 0.0
}

/// The scale of `scales` for as many ticks as `room` holds, one per `spacing` pixels.
fn scale_for(scales: &[Value], room: f64, spacing: f64) -> Option<&Value> {
    let count = (room / spacing).floor().clamp(2.0, 8.0);
    scales
        .iter()
        .find(|scale| number(scale.get("count")) == Some(count))
        .or_else(|| scales.last())
}

/// A scale's ends; a flat one is one unit high.
fn ends(scale: Option<&Value>) -> (f64, f64) {
    let of = |name| scale.and_then(|scale| number(scale.get(name)));
    let min = of("min").unwrap_or(0.0);
    match of("max") {
        Some(max) if max != min => (min, max),
        _ => (min, min + 1.0),
    }
}

fn ticks(scale: Option<&Value>) -> impl Iterator<Item = (f64, String)> {
    scale
        .map_or(&[][..], |scale| list(scale, "ticks"))
        .iter()
        .filter_map(|tick| {
            let label = tick.get("label").and_then(Value::as_str);
            Some((
                number(tick.get("value"))?,
                label.unwrap_or_default().to_owned(),
            ))
        })
}

/// The x ticks that fit: the core's first step with no more than `max` ticks, else every n-th.
fn x_tick_indexes(axis: &Value, count: usize, max: usize) -> Vec<usize> {
    for step in list(axis, "steps") {
        let step = step.as_array().map_or(&[][..], Vec::as_slice);
        if step.len() <= max {
            return step.iter().filter_map(index).collect();
        }
    }
    (0..count).step_by(count.div_ceil(max).max(1)).collect()
}

/// A shown series of the model.
struct Shown<'m> {
    index: usize,
    id: &'m str,
    values: Vec<Option<f64>>,
}

/// The two ends of each value of a series, when values stand on one another.
struct Bases {
    stack: Stack,
    positive: Vec<f64>,
    negative: Vec<f64>,
    /// What each x value's stack is a part of.
    whole: Vec<f64>,
}

impl Bases {
    fn new(stack: Stack, shown: &[Shown<'_>], count: usize) -> Self {
        let mut whole = vec![1.0; count];
        if stack == Stack::Percent {
            for (i, whole) in whole.iter_mut().enumerate() {
                let sum: f64 = shown
                    .iter()
                    .filter_map(|one| one.values[i])
                    .map(f64::abs)
                    .sum();
                *whole = if sum == 0.0 { 1.0 } else { sum };
            }
        }
        Self {
            stack,
            positive: vec![0.0; count],
            negative: vec![0.0; count],
            whole,
        }
    }

    fn of(&mut self, value: f64, i: usize) -> (f64, f64) {
        if self.stack == Stack::No {
            return (0.0, value);
        }
        let part = value / self.whole[i];
        let bases = if value >= 0.0 {
            &mut self.positive
        } else {
            &mut self.negative
        };
        let base = bases[i];
        bases[i] = base + part;
        (base, base + part)
    }
}

/// Pixels for `model` (`render-models/kn.chart.v1`, once its source answered) at a size. The model
/// says the kind that is drawn and how it is stacked.
pub fn geometry(model: &Value, width: f64, height: f64) -> Geometry {
    let kind = match model.get("kind").and_then(Value::as_str) {
        Some("line") => Drawn::Line,
        Some("area") => Drawn::Area,
        Some("share") => Drawn::Share,
        Some("scatter") => Drawn::Scatter,
        _ => Drawn::Bar,
    };
    if kind == Drawn::Share {
        return Geometry {
            ring: Some(ring(model, width, height)),
            ..Geometry::default()
        };
    }
    let stack = match model.get("stacked") {
        _ if !matches!(kind, Drawn::Bar | Drawn::Area) => Stack::No,
        Some(Value::Bool(true)) => Stack::Sum,
        Some(Value::String(text)) if text == "percent" => Stack::Percent,
        _ => Stack::No,
    };
    let plot = Plot {
        left: LEFT,
        top: TOP,
        width: (width - LEFT - RIGHT).max(0.0),
        height: (height - TOP - BOTTOM).max(0.0),
    };
    let x_values = list(model, "xValues");
    let count = x_values.len();
    let hidden: BTreeSet<&str> = list(model, "hidden")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let shown: Vec<Shown<'_>> = list(model, "series")
        .iter()
        .enumerate()
        .filter_map(|(index, series)| {
            let id = series.get("id").and_then(Value::as_str).unwrap_or_default();
            let mut values: Vec<Option<f64>> = list(series, "values")
                .iter()
                .map(|v| number(Some(v)))
                .collect();
            values.resize(count, None);
            (!hidden.contains(id)).then_some(Shown { index, id, values })
        })
        .collect();

    let scale = scale_for(list(model, "yScales"), plot.height, Y_TICK_SPACING);
    let (y_min, y_max) = ends(scale);
    let y_of =
        |value: f64| plot.top + plot.height - ((value - y_min) / (y_max - y_min)) * plot.height;
    let y_ticks = ticks(scale)
        .map(|(value, label)| YTick {
            y: round(y_of(value)),
            value,
            label,
        })
        .collect();
    let reference = model.get("reference").and_then(|r| number(r.get("value")));
    let mut out = Geometry {
        plot,
        y_ticks,
        baseline: round(y_of(0.0)),
        ..Geometry::default()
    };
    let domain = ends(model.get("domain"));
    out.reference = reference.map(|value| Reference {
        y: round(y_of(value)),
        at: (value - domain.0) / (domain.1 - domain.0),
    });
    if kind == Drawn::Scatter {
        scatter(model, &shown, y_of, &mut out);
        return out;
    }

    // x positions: bands for bars and categories, a linear time scale for lines and areas in time.
    let band = if count == 0 {
        0.0
    } else {
        plot.width / count as f64
    };
    let times: Option<Vec<f64>> = x_values.iter().map(|x| number(x.get("time"))).collect();
    let span = times.filter(|times| kind != Drawn::Bar && count > 1 && times[count - 1] > times[0]);
    let xs: Vec<f64> = (0..count)
        .map(|i| match &span {
            Some(times) => {
                plot.left + ((times[i] - times[0]) / (times[count - 1] - times[0])) * plot.width
            }
            None => plot.left + band * (i as f64 + 0.5),
        })
        .map(round)
        .collect();
    out.targets = xs
        .iter()
        .enumerate()
        .map(|(x_index, x)| Target { x_index, x: *x })
        .collect();
    let axis = model.get("xAxis").unwrap_or(&Value::Null);
    let labels = list(axis, "labels");
    // A whole number of at least 2.
    let most = (plot.width / X_TICK_SPACING).floor().max(2.0) as usize;
    out.x_ticks = x_tick_indexes(axis, count, most)
        .into_iter()
        .filter(|i| *i < count)
        .map(|i| XTick {
            x: xs[i],
            x_index: i,
            label: labels.get(i).and_then(Value::as_str).map(str::to_owned),
        })
        .collect();

    let mut bases = Bases::new(stack, &shown, count);
    let inner = band * 0.8;
    let bar_width = if stack != Stack::No || shown.is_empty() {
        inner
    } else {
        inner / shown.len() as f64
    };
    out.series = shown
        .iter()
        .enumerate()
        .map(|(position, one)| {
            let mut series = Series {
                index: one.index,
                id: one.id.to_owned(),
                ..Series::default()
            };
            let ends: Vec<Option<(f64, f64)>> = one
                .values
                .iter()
                .enumerate()
                .map(|(i, value)| value.map(|value| bases.of(value, i)))
                .map(|ends| ends.map(|(from, to)| (y_of(from), y_of(to))))
                .collect();
            if kind == Drawn::Bar {
                let side = if stack == Stack::No {
                    position as f64 * bar_width
                } else {
                    0.0
                };
                let bars = ends.iter().zip(&one.values).enumerate();
                series.bars = Some(
                    bars.filter_map(|(i, (ends, value))| {
                        let (y0, y1) = (*ends)?;
                        Some(Bar {
                            x: round(plot.left + band * i as f64 + band * 0.1 + side),
                            y: round(y0.min(y1)),
                            width: round(bar_width),
                            height: round((y1 - y0).abs()),
                            x_index: i,
                            value: (*value)?,
                        })
                    })
                    .collect(),
                );
            } else {
                series.path = Some(path(&xs, &ends, kind == Drawn::Area));
            }
            series
        })
        .collect();
    if model.get("orientation").and_then(Value::as_str) == Some("horizontal") {
        out.rows = Some(sideways(&shown, stack, domain, count));
    }
    out
}

/// A line or an area: one run per stretch with no gap.
fn path(xs: &[f64], ends: &[Option<(f64, f64)>], area: bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < ends.len() {
        let run: Vec<(f64, f64, f64)> = ends[at..]
            .iter()
            .zip(&xs[at..])
            .map_while(|(ends, x)| ends.map(|(from, to)| (*x, round(from), round(to))))
            .collect();
        for (n, (x, _, to)) in run.iter().enumerate() {
            let _ = write!(out, "{}{x},{to}", if n == 0 { 'M' } else { 'L' });
        }
        if area && !run.is_empty() {
            for (x, from, _) in run.iter().rev() {
                let _ = write!(out, "L{x},{from}");
            }
            out.push('Z');
        } else if run.len() == 1 {
            // A point between two gaps still shows.
            out.push_str("h0");
        }
        at += run.len() + 1;
    }
    out
}

/// One row's sideways bars: side by side for several series, end to end when stacked.
fn sideways(
    shown: &[Shown<'_>],
    stack: Stack,
    (min, max): (f64, f64),
    count: usize,
) -> Vec<Vec<HorizontalBar>> {
    let span = max - min;
    let mut bases = Bases::new(stack, shown, count);
    (0..count)
        .map(|x_index| {
            let row = shown.iter().filter_map(|one| {
                let value = one.values[x_index]?;
                let (from, to) = bases.of(value, x_index);
                Some(HorizontalBar {
                    index: one.index,
                    x_index,
                    start: (from.min(to) - min) / span,
                    size: (value / bases.whole[x_index]).abs() / span,
                })
            });
            row.collect()
        })
        .collect()
}

/// A dot per x value: across by `across.values`, up by its series' value.
fn scatter(model: &Value, shown: &[Shown<'_>], y_of: impl Fn(f64) -> f64, out: &mut Geometry) {
    let plot = out.plot;
    let scale = scale_for(list(model, "xScales"), plot.width, X_TICK_SPACING);
    let (min, max) = ends(scale);
    let x_of = |value: f64| round(plot.left + ((value - min) / (max - min)) * plot.width);
    out.x_ticks = ticks(scale)
        .enumerate()
        .map(|(x_index, (value, label))| XTick {
            x: x_of(value),
            x_index,
            label: Some(label),
        })
        .collect();
    let across: Vec<Option<f64>> = model
        .get("across")
        .map_or(&[][..], |across| list(across, "values"))
        .iter()
        .map(|value| number(Some(value)))
        .collect();
    out.targets = across
        .iter()
        .enumerate()
        .filter_map(|(x_index, x)| {
            x.map(|x| Target {
                x_index,
                x: x_of(x),
            })
        })
        .collect();
    out.series = shown
        .iter()
        .map(|one| Series {
            index: one.index,
            id: one.id.to_owned(),
            points: Some(
                one.values
                    .iter()
                    .zip(&across)
                    .enumerate()
                    .filter_map(|(x_index, (up, across))| {
                        Some(Point {
                            x: x_of((*across)?),
                            y: round(y_of((*up)?)),
                            x_index,
                        })
                    })
                    .collect(),
            ),
            ..Series::default()
        })
        .collect();
}

/// A share's ring, its parts clockwise from the top.
fn ring(model: &Value, width: f64, height: f64) -> Ring {
    let (x, y) = (round(width / 2.0), round(height / 2.0));
    let outer = round((width.min(height) / 2.0 - 2.0).max(0.0));
    let inner = round(outer * HOLE);
    let parts = model
        .get("share")
        .map_or(&[][..], |share| list(share, "parts"));
    let on = |radius: f64, share: f64| {
        let angle = share * TAU;
        (
            round(x + radius * angle.sin()),
            round(y - radius * angle.cos()),
        )
    };
    let circle = |radius: f64| {
        let (top, bottom) = (round(y - radius), round(y + radius));
        format!(
            "M{x},{top}A{radius},{radius} 0 1 1 {x},{bottom}A{radius},{radius} 0 1 1 {x},{top}Z"
        )
    };
    let mut from = 0.0;
    let parts = parts
        .iter()
        .enumerate()
        .filter_map(|(index, part)| {
            let share = number(part.get("share"))?;
            let to = from + share;
            let start = std::mem::replace(&mut from, to);
            if share <= 0.0 {
                return None;
            }
            let path = if share > 0.9999 {
                circle(outer) + &circle(inner)
            } else {
                let large = i32::from(share > 0.5);
                let ((ax, ay), (bx, by)) = (on(outer, start), on(outer, to));
                let ((cx, cy), (dx, dy)) = (on(inner, to), on(inner, start));
                format!(
                    "M{ax},{ay}A{outer},{outer} 0 {large} 1 {bx},{by}L{cx},{cy}A{inner},{inner} 0 {large} 0 {dx},{dy}Z"
                )
            };
            Some(Part { index, path })
        })
        .collect();
    Ring {
        x,
        y,
        outer,
        inner,
        parts,
    }
}

#[cfg(test)]
mod tests;
