//! A `kn.chart` node on paper (R5): the marks of `kn-chart` at the page's width with the web
//! renderer's own choices (`Chart.tsx`, `HorizontalBars.tsx`, `Share.tsx`), as the drawings and the
//! lines of a page document. Pixels here; the renderer makes them points.

use kn_chart::{Geometry, geometry};
use serde_json::{Value, json};

use crate::page::Page;
use crate::svg::steps;

/// Points per pixel.
pub(crate) const SCALE: f64 = 0.75;
/// Line series differ by dash pattern too.
const DASHES: [&[f64]; 8] = [
    &[],
    &[6.0, 3.0],
    &[2.0, 3.0],
    &[8.0, 3.0, 2.0, 3.0],
    &[1.0, 2.0],
    &[10.0, 4.0],
    &[4.0, 4.0],
    &[6.0, 2.0, 2.0, 2.0, 2.0, 2.0],
];
/// A sideways bar's height, the space after it and the space after a row.
const BAR: f64 = 16.0;
const BETWEEN: f64 = 2.0;
const ROW: f64 = 8.0;
/// The room the longest bar leaves its value.
const ROOM: f64 = 88.0;
/// The tallest one drawing of sideways bars; more rows go on in the next.
const TALLEST: f64 = 560.0;
/// The narrowest list beside a ring, and the widest.
const LIST: f64 = 200.0;
const LIST_MOST: f64 = 420.0;

/// The chart's blocks at `width` pixels.
pub(crate) fn blocks(page: &Page, node: &Value, width: f64) -> Vec<Value> {
    let (model, props) = (&node["model"], &node["props"]);
    if model["data"] != "ready" {
        return vec![note([page.say("blocks.report.stopped.failed", &[])])];
    }
    if model["empty"] == true {
        return vec![note([page.say("blocks.chart.empty", &[])])];
    }
    let chart = Chart { page, model, props };
    let height = match props["height"].as_str() {
        Some("sm") => 160.0,
        Some("lg") => 360.0,
        _ => 240.0,
    };
    let drawn = geometry(model, width, height);
    let mut out = match (&drawn.rows, &drawn.ring) {
        (Some(rows), _) => chart.sideways(rows, drawn.reference.map(|r| r.at), width),
        (None, Some(ring)) => vec![chart.ring(ring, width, height)],
        (None, None) => vec![chart.plot(&drawn, width, height)],
    };
    if let Some(first) = out.first_mut() {
        first["legend"] = chart.legend();
    }
    let said = chart.notes(drawn.rows.is_some());
    if !said.is_empty() {
        out.push(note(said));
    }
    out
}

pub(crate) fn note(lines: impl IntoIterator<Item = String>) -> Value {
    json!({"kind": "notes", "lines": lines.into_iter().collect::<Vec<_>>()})
}

struct Chart<'a> {
    page: &'a Page,
    model: &'a Value,
    props: &'a Value,
}

fn text(x: f64, y: f64, said: &str, anchor: &str, size: f64, tone: &str) -> Value {
    json!({"kind": "text", "x": x, "y": y, "text": said, "anchor": anchor, "size": size, "tone": tone})
}

/// The same, in no more than `most`: set smaller, and cut if it is a name.
fn fitted(mut mark: Value, most: f64, cut: bool) -> Value {
    mark["most"] = json!(most.max(1.0));
    mark["cut"] = json!(cut);
    mark
}

/// The narrowest a group's name is written under its bars, pixels.
const NAMED: f64 = 40.0;

/// One of several texts that are set in one size.
fn grouped(mut mark: Value, group: u8) -> Value {
    mark["group"] = json!(group);
    mark
}

fn line(from: (f64, f64), to: (f64, f64), tone: &str, width: f64, dashes: &[f64]) -> Value {
    json!({"kind": "path", "path": [{"move": [from.0, from.1]}, {"line": [to.0, to.1]}], "stroke": tone,
        "width": width, "dashes": dashes})
}

/// A scatter's dot, by series: circle, square, diamond, triangle.
fn dot(index: usize, x: f64, y: f64) -> Vec<Value> {
    let shape = |points: &[(f64, f64)]| {
        let mut out: Vec<Value> = Vec::new();
        for (at, (dx, dy)) in points.iter().enumerate() {
            let to = [x + dx, y + dy];
            out.push(if at == 0 {
                json!({"move": to})
            } else {
                json!({"line": to})
            });
        }
        out.push(json!("close"));
        out
    };
    match index % 4 {
        1 => shape(&[(-3.5, -3.5), (3.5, -3.5), (3.5, 3.5), (-3.5, 3.5)]),
        2 => shape(&[(0.0, -5.0), (5.0, 0.0), (0.0, 5.0), (-5.0, 0.0)]),
        3 => shape(&[(0.0, -4.5), (4.5, 3.5), (-4.5, 3.5)]),
        _ => steps(&format!(
            "M{},{y}A4,4 0 1 0 {},{y}A4,4 0 1 0 {},{y}Z",
            x - 4.0,
            x + 4.0,
            x - 4.0
        )),
    }
}

impl Chart<'_> {
    fn list(&self, name: &str) -> &[Value] {
        self.model[name].as_array().map_or(&[], Vec::as_slice)
    }

    fn empty(&self) -> String {
        self.page.say("blocks.chart.emptyKey", &[])
    }

    fn series_name(&self, index: usize) -> String {
        self.model["series"][index]["label"]
            .as_str()
            .map_or_else(|| self.empty(), str::to_owned)
    }

    fn x_text(&self, value: Option<&Value>) -> String {
        value
            .and_then(|value| value["text"].as_str())
            .map_or_else(|| self.empty(), str::to_owned)
    }

    fn value_text(&self, series: usize, x: usize) -> String {
        let series = &self.model["series"][series];
        let said = series["texts"][x].as_str().unwrap_or_default();
        match series["shares"][x].as_str() {
            Some(part) => format!("{said} ({part})"),
            None => said.to_owned(),
        }
    }

    fn reference(&self) -> Option<String> {
        let reference = self.model.get("reference")?;
        let kind = reference["kind"].as_str().unwrap_or("value");
        let label = reference["label"].as_str().map_or_else(
            || self.page.say(&format!("blocks.chart.reference.{kind}"), &[]),
            str::to_owned,
        );
        Some(format!("{label}: {}", reference["text"].as_str().unwrap_or_default()))
    }

    /// Whether the series are told apart by patterns: with one there is nothing to tell apart.
    fn fill(&self, index: usize, count: usize) -> Value {
        json!({if count > 1 { "pattern" } else { "slot" }: index})
    }

    /// The sentence a screen reader gets.
    fn alt(&self) -> String {
        let summary = &self.model["summary"];
        let names: Vec<String> = summary["series"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|label| label.as_str().map_or_else(|| self.empty(), str::to_owned))
            .collect();
        let values = self.list("xValues");
        let kind = format!("blocks.chart.kind.{}", summary["kind"].as_str().unwrap_or("bar"));
        let said = self.page.say(
            "blocks.chart.summary",
            &[
                ("title", self.props["title"].clone()),
                ("kind", Value::from(self.page.say(&kind, &[]))),
                ("series", Value::from(names.join(", "))),
                ("count", summary["pointCount"].clone()),
                ("first", Value::from(self.x_text(values.first()))),
                ("last", Value::from(self.x_text(values.last()))),
            ],
        );
        match self.reference() {
            Some(reference) => format!("{said}. {reference}"),
            None => said,
        }
    }

    fn legend(&self) -> Value {
        let series = self.list("series");
        if series.len() < 2 {
            return json!([]);
        }
        let shows = match self.model["kind"].as_str() {
            Some("line") => "line",
            Some("scatter") => "dot",
            _ => "fill",
        };
        let entry = |slot| {
            let dashes: &[f64] = if shows == "line" {
                DASHES[slot % DASHES.len()]
            } else {
                &[]
            };
            json!({"text": self.series_name(slot), "slot": slot, "shows": shows, "dashes": dashes})
        };
        (0..series.len()).map(entry).collect()
    }

    /// What stands under the drawing.
    fn notes(&self, sideways: bool) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(across) = self.model.get("across") {
            let across = across["label"]
                .as_str()
                .map_or_else(|| self.page.say("blocks.chart.x", &[]), str::to_owned);
            let up = self.props["measures"][1]["label"]
                .as_str()
                .map_or_else(|| self.series_name(0), str::to_owned);
            out.push(
                self.page
                    .say("blocks.chart.axes", &[("across", across.into()), ("up", up.into())]),
            );
        }
        if sideways {
            out.extend(self.reference());
        }
        if let Some(instead) = self.model["instead"].as_str() {
            out.push(self.page.say(&format!("blocks.chart.instead.{instead}"), &[]));
        }
        let cut = &self.model["truncated"];
        if cut.is_object() {
            out.push(self.page.say(
                "blocks.chart.truncated",
                &[
                    ("shown", cut["points"]["shown"].clone()),
                    ("total", cut["points"]["total"].clone()),
                    ("series", cut["series"]["shown"].clone()),
                    ("seriesTotal", cut["series"]["total"].clone()),
                ],
            ));
        }
        out
    }

    fn drawing(&self, width: f64, height: f64, marks: Vec<Value>) -> Value {
        rounded(json!({"kind": "chart", "alt": self.alt(), "width": width, "height": height, "marks": marks}))
    }

    /// The names under the axis. A screen leaves some out, because a pointer finds them; paper has
    /// no pointer, so every group has its name as long as there is room for one.
    fn names(&self, drawn: &Geometry) -> Vec<(f64, String)> {
        let labels = self.model["xAxis"]["labels"].as_array().map_or(&[][..], Vec::as_slice);
        let in_time = self.list("xValues").iter().any(|x| x["time"].is_number());
        let close = drawn.targets.windows(2).any(|pair| pair[1].x - pair[0].x < NAMED);
        if drawn.x_ticks.is_empty() || in_time || close || labels.len() != drawn.targets.len() {
            let said = |label: &Option<String>| label.clone().unwrap_or_else(|| self.empty());
            return drawn.x_ticks.iter().map(|tick| (tick.x, said(&tick.label))).collect();
        }
        let said = |label: &Value| label.as_str().map_or_else(|| self.empty(), str::to_owned);
        drawn
            .targets
            .iter()
            .map(|at| (at.x, said(&labels[at.x_index])))
            .collect()
    }

    /// Upright bars, lines, areas and dots on their axes.
    fn plot(&self, drawn: &Geometry, width: f64, height: f64) -> Value {
        let plot = drawn.plot;
        let (right, foot) = (plot.left + plot.width, plot.top + plot.height);
        let mut marks = Vec::new();
        for tick in &drawn.y_ticks {
            marks.push(line((plot.left, tick.y), (right, tick.y), "hair", 1.0, &[]));
            let label = text(plot.left - 6.0, tick.y, &tick.label, "end", 10.0, "muted");
            marks.push(grouped(fitted(label, plot.left - 6.0, false), 0));
        }
        let ticks = self.names(drawn);
        // A label has the room to its neighbour, and never leaves the drawing.
        let apart = ticks
            .windows(2)
            .map(|pair| pair[1].0 - pair[0].0)
            .fold(plot.width, f64::min);
        for (at, said) in &ticks {
            let (x, anchor, most) = if at + apart / 2.0 > width && ticks.len() > 1 {
                (width, "end", width - at + apart / 2.0)
            } else {
                (*at, "middle", apart)
            };
            marks.push(fitted(
                text(x, foot + 13.0, said, anchor, 10.0, "muted"),
                most - 6.0,
                true,
            ));
        }
        let kind = self.model["kind"].as_str().unwrap_or("bar");
        let count = self.list("series").len();
        for series in &drawn.series {
            let slot = json!({"slot": series.index});
            for bar in series.bars.iter().flatten() {
                marks.push(
                    json!({"kind": "rect", "x": bar.x, "y": bar.y, "width": bar.width, "height": bar.height,
                    "tone": self.fill(series.index, count)}),
                );
            }
            for point in series.points.iter().flatten() {
                marks.push(
                    json!({"kind": "path", "path": dot(series.index, point.x, point.y), "fill": slot,
                    "stroke": "paper", "width": 1}),
                );
            }
            let Some(path) = &series.path else {
                continue;
            };
            let area = kind == "area";
            let dashes = if area { &[] } else { DASHES[series.index % DASHES.len()] };
            let mut mark = json!({"kind": "path", "path": steps(path), "stroke": slot, "width": 2, "dashes": dashes});
            if area {
                mark["fill"] = json!({"wash": series.index});
            }
            marks.push(mark);
            // A value between two gaps still shows.
            for alone in path.split('M').filter(|run| run.contains('h')) {
                let mut at = alone.trim_end_matches("h0").split(',').filter_map(|n| n.parse().ok());
                if let (Some(x), Some(y)) = (at.next(), at.next()) {
                    marks.push(json!({"kind": "path", "path": dot(0, x, y), "fill": slot}));
                }
            }
        }
        marks.push(line(
            (plot.left, drawn.baseline),
            (right, drawn.baseline),
            "muted",
            1.0,
            &[],
        ));
        if let (Some(reference), Some(said)) = (drawn.reference, self.reference()) {
            marks.push(line(
                (plot.left, reference.y),
                (right, reference.y),
                "ink",
                1.0,
                &[6.0, 4.0],
            ));
            marks.push(text(right, reference.y - 8.0, &said, "end", 10.0, "ink"));
        }
        self.drawing(width, height, marks)
    }

    /// Sideways bars: a row per value, its name before it and each figure at the end of its bar.
    fn sideways(&self, rows: &[Vec<kn_chart::HorizontalBar>], reference: Option<f64>, width: f64) -> Vec<Value> {
        let names = (width * 0.3).max(64.0);
        let left = names + 12.0;
        let plot = (width - left - ROOM).max(40.0);
        let count = self.list("series").len();
        let stacked = self.model["stacked"] != false;
        let values = self.list("xValues");
        let mut out = Vec::new();
        let (mut marks, mut y) = (Vec::new(), 0.0);
        for (x, bars) in rows.iter().enumerate() {
            let lines: Vec<&[kn_chart::HorizontalBar]> = if stacked {
                vec![bars.as_slice()]
            } else {
                bars.chunks(1).collect()
            };
            let high = lines.len().max(1) as f64 * (BAR + BETWEEN) - BETWEEN;
            if y > 0.0 && y + high > TALLEST {
                out.push(self.drawing(width, y, std::mem::take(&mut marks)));
                y = 0.0;
            }
            let name = text(0.0, y + high / 2.0, &self.x_text(values.get(x)), "start", 11.0, "ink");
            marks.push(fitted(name, names, true));
            let mut figures = Vec::new();
            let mut top = y;
            for line in lines {
                let mut end = 0.0_f64;
                let mut said = Vec::new();
                for bar in line {
                    end = end.max(bar.start + bar.size);
                    said.push(self.value_text(bar.index, x));
                    marks.push(json!({"kind": "rect", "x": left + bar.start * plot, "y": top,
                        "width": bar.size * plot, "height": BAR, "tone": self.fill(bar.index, count)}));
                }
                let from = left + end * plot + 6.0;
                let figure = text(from, top + BAR / 2.0, &said.join(" · "), "start", 11.0, "ink");
                figures.push(grouped(fitted(figure, width - from, false), 1));
                top += BAR + BETWEEN;
            }
            if let Some(at) = reference {
                let at = left + at * plot;
                marks.push(line((at, y - 2.0), (at, y + high + 2.0), "ink", 1.0, &[3.0, 3.0]));
            }
            // The figures stand over the line.
            marks.append(&mut figures);
            y += high + ROW;
        }
        out.push(self.drawing(width, (y - ROW).max(1.0), marks));
        out
    }

    /// A ring with the total in its hole, and each part's name, percent and value.
    fn ring(&self, ring: &kn_chart::Ring, width: f64, height: f64) -> Value {
        let share = &self.model["share"];
        let parts = share["parts"].as_array().map_or(&[][..], Vec::as_slice);
        let side = width.min(height);
        // The ring stands in the middle of the chart's box; the drawing keeps only its square.
        let (dx, dy) = ((width - side) / 2.0, (height - side) / 2.0);
        let mut marks: Vec<Value> = ring
            .parts
            .iter()
            .map(|part| {
                let mut path = steps(&part.path);
                for step in &mut path {
                    shift(step, dx, dy);
                }
                json!({"kind": "path", "path": path, "fill": self.fill(part.index, parts.len()), "stroke": "paper",
                    "width": 2})
            })
            .collect();
        let total = share["total"].as_str().unwrap_or_default();
        let mut mark = fitted(
            text(ring.x - dx, ring.y - dy, total, "middle", 14.0, "ink"),
            ring.inner * 1.8,
            false,
        );
        mark["strong"] = json!(true);
        marks.push(mark);
        let beside = width - side - 24.0 >= LIST;
        let (left, mut y) = if beside {
            (side + 24.0, (side - parts.len() as f64 * 20.0).max(0.0) / 2.0 + 10.0)
        } else {
            (0.0, side + 22.0)
        };
        let wide = (width - left).min(LIST_MOST);
        for (index, part) in parts.iter().enumerate() {
            let key = if part["other"] == true {
                "blocks.chart.other"
            } else {
                "blocks.chart.emptyKey"
            };
            let name = part["label"]
                .as_str()
                .map_or_else(|| self.page.say(key, &[]), str::to_owned);
            let figure = |field: &str| part[field].as_str().unwrap_or_default().to_owned();
            marks.push(
                json!({"kind": "rect", "x": left, "y": y - 6.0, "width": 12, "height": 12,
                "tone": self.fill(index, parts.len())}),
            );
            let name = text(left + 18.0, y, &name, "start", 11.0, "ink");
            marks.push(fitted(name, wide * 0.5 - 24.0, true));
            let percent = text(left + wide * 0.66, y, &figure("percent"), "end", 11.0, "ink");
            marks.push(grouped(fitted(percent, wide * 0.15, false), 2));
            let value = text(left + wide, y, &figure("text"), "end", 11.0, "muted");
            marks.push(grouped(fitted(value, wide * 0.32, false), 2));
            y += 20.0;
        }
        let high = if beside { side.max(y) } else { y - 8.0 };
        self.drawing(if beside { left + wide } else { width }, high, marks)
    }
}

/// With every number to a thousandth of a point. Machines differ in the last digit of a sine, and the
/// same report is the same document on all of them.
fn rounded(value: Value) -> Value {
    match value {
        Value::Number(number) if number.is_f64() => {
            let number = number.as_f64().unwrap_or_default();
            json!((number * 1000.0).round() / 1000.0 + 0.0)
        }
        Value::Array(items) => items.into_iter().map(rounded).collect(),
        Value::Object(members) => members
            .into_iter()
            .map(|(name, member)| (name, rounded(member)))
            .collect(),
        other => other,
    }
}

/// Moves a step left and up.
fn shift(step: &mut Value, dx: f64, dy: f64) {
    let Some(numbers) = step.as_object_mut().and_then(|step| step.values_mut().next()) else {
        return;
    };
    for (at, number) in numbers.as_array_mut().into_iter().flatten().enumerate() {
        if let Some(was) = number.as_f64() {
            *number = json!(was - if at % 2 == 0 { dx } else { dy });
        }
    }
}
