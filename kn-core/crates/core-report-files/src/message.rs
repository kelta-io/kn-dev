//! What of a report stands in a message (kn-dev spec p11/06 R17): its first figures with what each
//! changed by, and its first chart as a picture. The page they come from was made without rows of
//! records, so none can be here.

use serde_json::{Value, json};

use crate::chart::{self, SCALE};
use crate::page::Page;
use crate::paper::{Sheet, change, children, kind, palette};

/// The figures of one message.
const FIGURES: usize = 6;
/// The picture's width and what stands around the chart, points.
const WIDTH: f64 = 450.0;
const AROUND: f64 = 12.0;
/// The tallest picture; what is below it is in the report.
const TALLEST: f64 = 640.0;

/// One figure, in the reader's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Figure {
    /// What it is.
    pub label: String,
    /// Its value.
    pub value: String,
    /// What it changed by, and against what.
    pub change: Option<String>,
}

impl Page {
    /// The nodes of kind `wanted` that have something to show, in the page's order.
    fn shown<'a>(&'a self, wanted: &str) -> Vec<&'a Value> {
        let mut found = Vec::new();
        let mut rest: Vec<&Value> = children(&self.node, "children").iter().rev().collect();
        while let Some(node) = rest.pop() {
            if kind(node) == wanted {
                let stopped = node["report"]["stopped"]["text"].is_string();
                if node["status"] == "ready" && !stopped {
                    found.push(node);
                }
                continue;
            }
            let slots = node["slots"].as_object().into_iter().flatten();
            let inside: Vec<&Value> = slots.filter_map(|(_, slot)| slot.as_array()).flatten().collect();
            rest.extend(inside.into_iter().rev());
        }
        found
    }

    /// The first figures of the page, six at most.
    pub fn figures(&self) -> Vec<Figure> {
        let figure = |node: &&Value| {
            let value = node["model"]["value"]["text"].as_str()?.trim();
            // A figure with nothing under it is drawn as a dash, and a message does not open with one.
            (!value.is_empty() && value != "—").then(|| Figure {
                label: self.prop(node, "label").unwrap_or_default().to_owned(),
                value: value.to_owned(),
                change: change(self, node),
            })
        };
        self.shown("kn.stat").iter().filter_map(figure).take(FIGURES).collect()
    }

    /// A page document with the first chart alone; `None` when nothing can be drawn.
    pub fn chart(&self) -> Option<Value> {
        let charts = self.shown("kn.chart");
        let node = charts
            .iter()
            .find(|node| node["model"]["data"] == "ready" && node["model"]["empty"] != true)?;
        let blocks = chart::blocks(self, node, (WIDTH - 2.0 * AROUND) / SCALE);
        let drawn: f64 = blocks.iter().filter_map(|block| block["height"].as_f64()).sum();
        let title = self.prop(node, "title").unwrap_or_else(|| self.title());
        let height = (drawn * SCALE + beside(title, &blocks) + 2.0 * AROUND).min(TALLEST);
        let sheet = Sheet {
            size: (WIDTH, height),
            brand: None,
            foot: "",
            pages: "",
            left_out: &[],
            break_before: &[],
        };
        Some(
            json!({"title": title, "language": self.language, "size": [sheet.size.0, sheet.size.1],
            "margins": [AROUND, AROUND, AROUND], "lines": [], "chosen": [], "foot": sheet.foot,
            "pages": sheet.pages, "palette": palette(), "blocks": blocks}),
        )
    }
}

/// The height of `chars` letters set in lines of `each`, at `line` points a line.
#[allow(clippy::cast_precision_loss, reason = "a few hundred letters")]
fn lines(chars: usize, each: usize, line: f64) -> f64 {
    chars.div_ceil(each) as f64 * line
}

/// The room of what stands around the drawing: its title, its legend and its notes. Rather too much
/// than too little: a drawing that does not fit its picture is not in it at all.
fn beside(title: &str, blocks: &[Value]) -> f64 {
    let long = |text: &Value| text.as_str().map_or(0, |text| text.chars().count());
    let mut room = 16.0 + lines(title.chars().count().max(1), 34, 24.0);
    for block in blocks {
        let legend = block["legend"].as_array().map_or(&[][..], Vec::as_slice);
        if !legend.is_empty() {
            room += 16.0 + lines(legend.iter().map(|entry| long(&entry["text"]) + 8).sum(), 64, 16.0);
        }
        let notes = block["lines"].as_array().map_or(&[][..], Vec::as_slice);
        if !notes.is_empty() {
            room += 16.0 + notes.iter().map(|note| lines(long(note), 70, 14.0)).sum::<f64>();
        }
    }
    room
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{SCALE, beside};
    use crate::samples::{Sample, empty, overview};

    /// R17: the first figure of the page comes first, with its change in words.
    #[test]
    fn first_figure() {
        let figures = overview().open().figures();
        let first = figures.first().expect("the overview has figures");
        assert!(!first.label.is_empty() && !first.value.is_empty(), "{first:?}");
        assert!(figures.iter().any(|figure| figure.change.is_some()), "{figures:?}");
        // A chart makes a picture of its own size, and a report without one makes none.
        let picture = overview().open().chart().expect("the overview has a chart");
        assert_eq!(picture["size"][0], json!(450.0));
        // It holds its drawing whole: one that does not fit is drawn on a page nobody sees.
        let blocks = picture["blocks"].as_array().expect("a picture has blocks");
        let drawing = blocks[0]["height"].as_f64().expect("the chart comes first") * SCALE;
        let most = picture["size"][1].as_f64().unwrap_or_default();
        assert!(
            drawing > 100.0 && most >= drawing + beside("", blocks),
            "{drawing} in {most}"
        );
        assert_eq!(empty().open().figures(), []);
        // A title of several lines and a long legend take the room they need.
        let legend =
            [json!({"legend": [{"text": "A rather long name of a series, as some have"}, {"text": "Another"}]})];
        assert!(beside(&"word ".repeat(30), &[]) > beside("word", &[]) + 60.0);
        assert!(beside("word", &legend) > beside("word", &[]) + 16.0);
    }

    /// R17: no message holds more than six, whatever the report has.
    #[test]
    fn six_at_most() {
        let sample = overview();
        let layout = sample.page["layout"]["nodes"].clone();
        let source = sample.result["datasets"].as_array().cloned().unwrap_or_default();
        let mut nodes = Vec::new();
        for copy in 0..4 {
            let mut more = layout.clone();
            renamed(&mut more, copy);
            nodes.extend(more.as_array().cloned().unwrap_or_default());
        }
        let many = Sample::new("Many", nodes, source).open();
        assert_eq!(many.figures().len(), 6);
    }

    /// The same nodes under ids of their own.
    fn renamed(value: &mut serde_json::Value, copy: usize) {
        match value {
            serde_json::Value::Array(items) => items.iter_mut().for_each(|item| renamed(item, copy)),
            serde_json::Value::Object(members) => {
                if members.contains_key("type")
                    && let Some(serde_json::Value::String(id)) = members.get_mut("id")
                {
                    id.push_str(&format!("-{copy}"));
                }
                members.values_mut().for_each(|item| renamed(item, copy));
            }
            _ => {}
        }
    }
}
