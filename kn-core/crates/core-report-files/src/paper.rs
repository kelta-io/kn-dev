//! The page on paper (R2, R5, R6): the shared core's tree as a page document, `report-render.v1`.
//! It decides what the sheet changes: figures stand in tiles, two columns become one where a block
//! would be too narrow, tabs follow one another under their titles. Every text is the core's.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::chart::{self, SCALE, note};
use crate::page::Page;
use crate::svg::steps;

/// The margins of a sheet, points: over, beside and under what stands on it.
const MARGINS: [f64; 3] = [42.5, 42.5, 56.7];
/// The space between two columns, points.
const GAP: f64 = 14.0;
/// The narrowest a block stands beside another: 80 mm.
const NARROWEST: f64 = 80.0 * 72.0 / 25.4;
/// The palette and its patterns, as the theme defaults have them (kn-protocol `ui/`).
const THEME: &str = include_str!("../theme-scale-defaults.json");
/// The chart colors and patterns every page document names.
pub(crate) fn palette() -> &'static Value {
    &PALETTE
}

static PALETTE: LazyLock<Value> = LazyLock::new(|| {
    let theme: Value = serde_json::from_str(THEME).unwrap_or_default();
    let (colors, patterns) = (&theme["chart"]["light"], &theme["chart"]["patterns"]);
    let slots = colors.as_array().into_iter().flatten().enumerate();
    slots
        .map(|(at, color)| {
            let pattern = &patterns[at];
            match pattern["path"].as_str() {
                Some(path) if !path.is_empty() => json!({"color": color, "tile": {
                    "size": pattern["size"], "width": pattern["width"], "path": steps(path)}}),
                _ => json!({"color": color}),
            }
        })
        .collect()
});

/// What is on a sheet beside the page.
#[derive(Clone, Copy, Debug)]
pub struct Sheet<'a> {
    /// Its width and height, points.
    pub size: (f64, f64),
    /// The workspace's name.
    pub brand: Option<&'a str>,
    /// What every page says at its foot.
    pub foot: &'a str,
    /// `Page {page} of {pages}`, in the report's language.
    pub pages: &'a str,
    /// What is not in the file, each a sentence.
    pub left_out: &'a [String],
    /// The layout's nodes that start a page.
    pub break_before: &'a [String],
}

impl Page {
    /// The page document.
    pub fn document(&self, sheet: &Sheet<'_>) -> Value {
        let mut flow = Flow {
            page: self,
            breaks: sheet.break_before.iter().map(String::as_str).collect(),
        };
        let mut blocks = Vec::new();
        let mut said: Vec<String> = sheet.left_out.to_vec();
        said.extend(texts(&self.node["model"]["notices"], "text"));
        if !said.is_empty() {
            blocks.push(note(said));
        }
        if let Some(summary) = self.summary() {
            blocks.push(heading(2, summary.title));
            let paragraphs = summary.text.lines().filter(|line| !line.trim().is_empty());
            let paragraphs: Vec<Value> = paragraphs.map(|line| json!({"spans": [{"text": line}]})).collect();
            blocks.push(json!({"kind": "text", "paragraphs": paragraphs}));
            blocks.push(note(summary.notes.iter().map(|one| (*one).to_owned())));
        }
        flow.nodes(
            &mut blocks,
            children(&self.node, "children"),
            sheet.size.0 - 2.0 * MARGINS[1],
            2,
            true,
        );
        let description = self.node["model"]["description"]
            .as_str()
            .filter(|text| !text.is_empty());
        let mut out = json!({"title": self.title(), "language": self.language, "size": [sheet.size.0, sheet.size.1],
            "margins": MARGINS, "lines": description.into_iter().collect::<Vec<_>>(), "chosen": self.chosen(),
            "foot": sheet.foot, "pages": sheet.pages, "palette": *PALETTE, "blocks": blocks});
        if let Some(brand) = sheet.brand {
            out["brand"] = json!(brand);
        }
        out
    }
}

pub(crate) fn children<'a>(node: &'a Value, slot: &str) -> &'a [Value] {
    node["slots"][slot].as_array().map_or(&[], Vec::as_slice)
}

fn heading(level: u8, text: &str) -> Value {
    json!({"kind": "heading", "level": level.min(6), "text": text})
}

/// The member `name` of each of `list`.
fn texts(list: &Value, name: &str) -> Vec<String> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|one| one[name].as_str()).map(str::to_owned).collect()
}

pub(crate) fn kind(node: &Value) -> &str {
    node["key"].as_str().unwrap_or_default()
}

/// What a figure changed by, and against what.
pub(crate) fn change(page: &Page, node: &Value) -> Option<String> {
    let delta = node["model"].get("delta").filter(|delta| delta.is_object())?;
    let amount = match delta["percentText"].as_str().filter(|_| delta["shown"] == "percent") {
        Some(percent) => {
            let sign = if delta["trend"] == "up" { "+" } else { "" };
            page.say("blocks.stat.percent", &[("value", format!("{sign}{percent}").into())])
        }
        None => delta["absoluteText"].as_str()?.to_owned(),
    };
    let against = page
        .prop(node, "compareLabel")
        .map_or_else(|| page.say("blocks.stat.vsPrevious", &[]), str::to_owned);
    let values = [("delta", amount.into()), ("against", against.into())];
    Some(page.say("blocks.stat.delta", &values))
}

struct Flow<'a> {
    page: &'a Page,
    breaks: BTreeSet<&'a str>,
}

impl Flow<'_> {
    /// Whether `node` starts a page, or, where no page can start, something inside it does.
    fn starts(&self, node: &Value, inside: bool) -> bool {
        node["id"].as_str().is_some_and(|id| self.breaks.contains(id))
            || (inside
                && node["slots"]
                    .as_object()
                    .into_iter()
                    .flat_map(|slots| slots.values())
                    .flat_map(|slot| slot.as_array().into_iter().flatten())
                    .any(|child| self.starts(child, true)))
    }

    /// `top` is whether a page can start here: not inside a column.
    fn nodes(&mut self, out: &mut Vec<Value>, nodes: &[Value], width: f64, level: u8, top: bool) {
        let mut rest = nodes;
        while let Some(first) = rest.first() {
            if top && self.starts(first, kind(first) == "kn.grid") {
                out.push(json!({"kind": "break"}));
            }
            // Figures next to one another stand in one row of tiles.
            let run = rest
                .iter()
                .enumerate()
                .take_while(|(at, node)| kind(node) == "kn.stat" && (*at == 0 || !(top && self.starts(node, false))))
                .count();
            if run > 0 {
                self.tiles(out, &rest[..run]);
                rest = &rest[run..];
            } else {
                self.node(out, first, width, level, top);
                rest = &rest[1..];
            }
        }
    }

    fn node(&mut self, out: &mut Vec<Value>, node: &Value, width: f64, level: u8, top: bool) {
        let key = kind(node);
        let title = match key {
            "kn.tab" | "kn.data-table" => self.page.prop(node, "label"),
            _ => self.page.prop(node, "title"),
        };
        let title = title.or_else(|| node["model"]["title"].as_str().filter(|_| key == "kn.pivot"));
        if key != "kn.text"
            && let Some(title) = title
        {
            out.push(heading(level, title));
        }
        if let Some(text) = node["report"]["stopped"]["text"].as_str() {
            out.push(note([text.to_owned()]));
            return;
        }
        if node["status"] != "ready" {
            out.push(note([self.page.say("blocks.report.stopped.failed", &[])]));
            return;
        }
        let under = if title.is_some() { level + 1 } else { level };
        match key {
            "kn.grid" => self.columns(out, children(node, "children"), width, level, top),
            "kn.tabs" => self.nodes(out, children(node, "tabs"), width, level, top),
            "kn.card" => {
                out.extend(self.page.prop(node, "description").map(|text| note([text.to_owned()])));
                self.nodes(out, children(node, "children"), width, under, top);
            }
            "kn.section" | "kn.tab" => self.nodes(out, children(node, "children"), width, under, top),
            "kn.chart" => out.extend(chart::blocks(self.page, node, width / SCALE)),
            "kn.pivot" => out.push(self.pivot(&node["model"])),
            "kn.data-table" => out.push(self.list(node)),
            "kn.text" => out.push(json!({"kind": "text", "paragraphs": words(&node["model"]["document"])})),
            _ => out.push(note([self.page.say("blocks.view.unsupported", &[])])),
        }
        let lines = node["report"]["lines"].as_array().into_iter().flatten();
        let lines: Vec<String> = lines.filter_map(Value::as_str).map(str::to_owned).collect();
        if !lines.is_empty() {
            out.push(note(lines));
        }
    }

    /// A grid: its figures in tiles, its other blocks beside one another where they have the room.
    fn columns(&mut self, out: &mut Vec<Value>, nodes: &[Value], width: f64, level: u8, top: bool) {
        let most = (((width + GAP) / (NARROWEST + GAP)) as usize).max(1);
        if most == 1 || nodes.len() < 2 || nodes.iter().all(|node| kind(node) == "kn.stat") {
            return self.nodes(out, nodes, width, level, top);
        }
        for row in nodes.chunks(most) {
            let count = if row.len() == 1 { 1 } else { most.min(nodes.len()) };
            let each = (width - GAP * (count as f64 - 1.0)) / count as f64;
            let columns: Vec<Value> = row
                .iter()
                .map(|node| {
                    let mut column = Vec::new();
                    self.nodes(&mut column, std::slice::from_ref(node), each, level, false);
                    Value::from(column)
                })
                .collect();
            out.push(json!({"kind": "columns", "gap": GAP, "columns": columns}));
        }
    }

    fn tiles(&self, out: &mut Vec<Value>, nodes: &[Value]) {
        let mut lines: Vec<String> = Vec::new();
        let items: Vec<Value> = nodes
            .iter()
            .map(|node| {
                let mut item = json!({"label": self.page.prop(node, "label").unwrap_or_default(), "value": "—"});
                let mut under = Vec::new();
                if let Some(text) = node["report"]["stopped"]["text"].as_str() {
                    under.push(text.to_owned());
                } else if node["status"] != "ready" {
                    under.push(self.page.say("blocks.report.stopped.failed", &[]));
                } else {
                    item["value"] = node["model"]["value"]["text"].clone();
                    under.extend(change(self.page, node));
                    under.extend(self.page.prop(node, "caption").map(str::to_owned));
                }
                if !under.is_empty() {
                    item["change"] = json!(under.join(" · "));
                }
                for line in node["report"]["lines"].as_array().into_iter().flatten() {
                    // Figures of one data set say the same of it.
                    if let Some(line) = line.as_str().filter(|line| !lines.iter().any(|one| one == line)) {
                        lines.push(line.to_owned());
                    }
                }
                item
            })
            .collect();
        out.push(json!({"kind": "tiles", "items": items}));
        if !lines.is_empty() {
            out.push(note(lines));
        }
    }

    fn pivot(&self, model: &Value) -> Value {
        if model["data"] != "ready" {
            return note([self.page.say("blocks.report.stopped.failed", &[])]);
        }
        let rows = model["rows"].as_array().map_or(&[][..], Vec::as_slice);
        if rows.is_empty() {
            return note([model["empty"].as_str().unwrap_or_default().to_owned()]);
        }
        let head = model["head"].as_array().map_or(&[][..], Vec::as_slice);
        let names = model["rowHeads"].as_array().map_or(&[][..], Vec::as_slice);
        let figures = model["columns"].as_array().map_or(0, Vec::len);
        let mut heads: Vec<Vec<Value>> = head
            .iter()
            .map(|row| {
                let cells = row.as_array().into_iter().flatten();
                cells
                    .map(|cell| json!({"text": cell["text"], "span": cell["span"], "depth": cell["depth"]}))
                    .collect()
            })
            .collect();
        if let Some(first) = heads.first_mut() {
            let corner = names.iter().map(|text| json!({"text": text, "depth": head.len()}));
            first.splice(0..0, corner);
        }
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut cells: Vec<Value> = row["heads"].as_array().cloned().unwrap_or_default();
                for cell in row["cells"].as_array().into_iter().flatten() {
                    let text = cell["text"].as_str().unwrap_or_default();
                    cells.push(match cell["change"]["text"].as_str() {
                        Some(change) => json!(format!("{text} ({change})")),
                        None => json!(text),
                    });
                }
                let strong = row["kind"] == "total" || row["kind"] == "subtotal";
                json!({"cells": cells, "strong": strong})
            })
            .collect();
        let figure = (0..names.len() + figures).map(|at| at >= names.len());
        json!({"kind": "table", "heads": heads, "names": names.len(), "figures": figure.collect::<Vec<_>>(),
            "rows": rows})
    }

    fn list(&self, node: &Value) -> Value {
        let model = &node["model"];
        if model["data"] != "ready" {
            return note([self.page.say("blocks.dataTable.failed", &[])]);
        }
        let rows = model["rows"].as_array().map_or(&[][..], Vec::as_slice);
        if rows.is_empty() {
            let empty = self.page.prop(node, "empty").map(str::to_owned);
            return note([empty.unwrap_or_else(|| self.page.say("blocks.dataTable.empty", &[]))]);
        }
        let columns = node["props"]["columns"].as_array().map_or(&[][..], Vec::as_slice);
        let heads: Vec<Value> = columns.iter().map(|column| json!({"text": column["label"]})).collect();
        let source = node["props"]["source"].as_str().unwrap_or_default();
        let figure = |column: &Value| {
            let key = column["path"][0].as_str();
            key.is_some_and(|key| self.page.is_figure(source, key))
        };
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| json!({"cells": texts(&row["cells"], "text")}))
            .collect();
        // Every part of a wide list begins with its first column, which names the record.
        json!({"kind": "table", "heads": [heads], "names": usize::from(columns.len() > 1),
            "figures": columns.iter().map(figure).collect::<Vec<_>>(), "rows": rows})
    }
}

/// The author's words (`rich-text.v1`) as paragraphs.
fn words(document: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    written(&mut out, &document["children"], "body", 0);
    out
}

fn written(out: &mut Vec<Value>, blocks: &Value, style: &str, depth: u8) {
    for block in blocks.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("quote") => written(out, &block["children"], "quote", depth),
            Some("heading") => {
                out.push(json!({"style": "heading", "depth": depth, "spans": spans(&block["children"])}))
            }
            Some("list") => {
                for (at, item) in block["items"].as_array().into_iter().flatten().enumerate() {
                    let from = out.len();
                    written(out, &item["children"], style, depth + 1);
                    if let Some(first) = out.get_mut(from) {
                        let ordered = block["ordered"] == true;
                        first["marker"] = json!(if ordered {
                            format!("{}.", at + 1)
                        } else {
                            "•".to_owned()
                        });
                    }
                }
            }
            _ => out.push(json!({"style": style, "depth": depth, "spans": spans(&block["children"])})),
        }
    }
}

fn spans(inlines: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for inline in inlines.as_array().into_iter().flatten() {
        match inline["type"].as_str() {
            Some("break") => out.push(json!({"text": "\n"})),
            Some("link") => out.extend(spans(&inline["children"])),
            _ => {
                let marks = inline["marks"].as_array().into_iter().flatten();
                // The sheet has one family of letters, so code is set as the rest.
                let marks: Vec<&Value> = marks.filter(|mark| *mark != "code").collect();
                out.push(json!({"text": inline["text"], "marks": marks}));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::Value;

    use crate::samples::{PERIODS, Sample, block, chart, empty, overview, partly, periods, tabs, wide};

    const EXAMPLES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../kn-protocol/schemas/documents/examples/report-render"
    );

    /// Every text a reader sees in the tree's models, by the names the core gives them.
    fn seen(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| seen(item, out)),
            Value::Object(members) => {
                // What a control offers is not on the page; what was chosen is.
                for (name, value) in members
                    .iter()
                    .filter(|(name, _)| !["presets", "options"].contains(&name.as_str()))
                {
                    match value.as_str() {
                        Some(text) if ["text", "title"].contains(&name.as_str()) => out.push(text.to_owned()),
                        _ => seen(value, out),
                    }
                }
            }
            _ => {}
        }
    }

    fn strings(value: &Value, out: &mut String) {
        match value {
            Value::String(text) => {
                out.push_str(text);
                out.push('\n');
            }
            Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
            Value::Object(members) => members.values().for_each(|item| strings(item, out)),
            _ => {}
        }
    }

    /// R3: the page on paper says what the shared core's tree says, in its words.
    #[test]
    fn same_texts_as_the_tree() {
        for (name, sample) in [
            ("overview", overview()),
            ("tabs", tabs()),
            ("wide", wide()),
            ("partly", partly()),
            ("empty", empty()),
        ] {
            let page = sample.open();
            let (mut tree, mut paper) = (Vec::new(), String::new());
            seen(&page.node, &mut tree);
            strings(&sample.document(), &mut paper);
            tree.retain(|text| !text.is_empty());
            // A report with nothing in it says little.
            assert!(
                tree.len() > if name == "empty" { 5 } else { 20 },
                "{name}: {}",
                tree.len()
            );
            let missing: Vec<_> = tree.iter().filter(|text| !paper.contains(text.as_str())).collect();
            assert!(missing.is_empty(), "{name}: {missing:?}");
        }
    }

    /// Spec p11/01 R35: a period reads in the reader's language in a cross table and along a chart,
    /// and its key is nowhere on the page.
    #[test]
    fn periods_in_the_readers_words() {
        for (unit, starts, english, german) in PERIODS {
            for (locale, words) in [("en-US", english), ("de-DE", german)] {
                for node in [
                    block("cross", "kn.pivot", serde_json::json!({"source": unit})),
                    chart("bars", unit, "closed", serde_json::json!({"kind": "bar"})),
                ] {
                    let kind = node["type"].clone();
                    let mut sample = Sample::new("Periods", vec![node], vec![periods(unit, starts)]);
                    sample.locale = locale;
                    let mut paper = String::new();
                    strings(&sample.document(), &mut paper);
                    for word in words {
                        assert!(paper.contains(word), "{kind} {unit} {locale}: no {word} in {paper}");
                    }
                    for start in starts {
                        assert!(!paper.contains(&start[..10]), "{kind} {unit} {locale}: {start}");
                    }
                }
            }
        }
    }

    /// With its members in order, whichever map this build of serde_json has.
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Array(items) => items.iter().map(sorted).collect(),
            Value::Object(members) => {
                let members: BTreeMap<_, _> = members.iter().collect();
                members
                    .into_iter()
                    .map(|(name, value)| (name.clone(), sorted(value)))
                    .collect()
            }
            other => other.clone(),
        }
    }

    /// The page documents the renderer's own tests draw. `KN_WRITE_REPORT_EXAMPLES=1` records them,
    /// and a reviewer reads them like code.
    #[test]
    fn the_examples_are_what_the_page_makes() {
        for (name, sample) in [
            ("overview", overview()),
            ("tabs", tabs()),
            ("wide", wide()),
            ("partly", partly()),
            ("empty", empty()),
        ] {
            let path = format!("{EXAMPLES}/{name}.json");
            let document = sample.document();
            if std::env::var_os("KN_WRITE_REPORT_EXAMPLES").is_some() {
                std::fs::create_dir_all(EXAMPLES).unwrap();
                let text = serde_json::to_string_pretty(&sorted(&document)).unwrap() + "\n";
                std::fs::write(&path, text).unwrap();
            }
            let recorded = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                serde_json::from_str::<Value>(&recorded).ok() == Some(document),
                "{name}: KN_WRITE_REPORT_EXAMPLES=1"
            );
        }
    }
}
