//! Charts (R5): `kn-chart`'s marks, which kn-core placed, as vectors under the sentence a screen
//! reader gets.

use std::collections::BTreeMap;
use std::fmt::Write;

use serde::Deserialize;

use super::page::Writer;

/// The marks' pixels as points.
pub(crate) const SCALE: f64 = 0.75;

/// A drawing of `width` by `height` pixels.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Chart {
    /// What it shows, in a sentence.
    alt: String,
    width: f64,
    height: f64,
    #[serde(default)]
    legend: Vec<Entry>,
    marks: Vec<Mark>,
}

/// A name of the legend.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    text: String,
    slot: usize,
    /// How its marks are drawn.
    shows: Shows,
    /// A line's dashes.
    #[serde(default)]
    dashes: Vec<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Shows {
    Fill,
    Line,
    Dot,
}

/// A step of a path.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Step {
    Move([f64; 2]),
    Line([f64; 2]),
    /// Two control points and the end.
    Cubic([f64; 6]),
    Close,
}

pub(crate) type Path = Vec<Step>;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Tone {
    /// The chart's own lines.
    Hair,
    Muted,
    Ink,
    /// A series' colour.
    Slot(usize),
    /// A series' colour with its pattern.
    Pattern(usize),
    /// The same, light: what lies under a line.
    Wash(usize),
    /// The sheet's own colour.
    Paper,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Mark {
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        tone: Tone,
    },
    Path {
        path: Path,
        #[serde(default)]
        fill: Option<Tone>,
        #[serde(default)]
        stroke: Option<Tone>,
        #[serde(default)]
        width: f64,
        #[serde(default)]
        dashes: Vec<f64>,
    },
    Text {
        x: f64,
        /// The middle of the line.
        y: f64,
        text: String,
        anchor: Anchor,
        size: f64,
        tone: Tone,
        #[serde(default)]
        strong: bool,
        /// The room it has: a longer one is set smaller.
        #[serde(default)]
        most: Option<f64>,
        /// Texts of one group are set in one size, the smallest any of them needs.
        #[serde(default)]
        group: Option<u8>,
        /// A name that is still too long ends with an ellipsis. A figure is never cut (R6).
        #[serde(default)]
        cut: bool,
    },
}

/// A line's dashes as Typst's.
fn dashed(dashes: &[f64]) -> String {
    let mut out = "(".to_owned();
    for dash in dashes {
        let _ = write!(out, "{:.2}pt, ", dash * SCALE);
    }
    out + ")"
}

/// The steps as the parts of a Typst curve.
pub(crate) fn curve(path: &Path) -> String {
    let mut out = String::new();
    let at = |x: f64, y: f64| format!("({:.2}pt, {:.2}pt)", x * SCALE, y * SCALE);
    for step in path {
        let _ = match step {
            Step::Move([x, y]) => write!(out, "curve.move({}), ", at(*x, *y)),
            Step::Line([x, y]) => write!(out, "curve.line({}), ", at(*x, *y)),
            Step::Cubic([a, b, c, d, x, y]) => {
                write!(out, "curve.cubic({}, {}, {}), ", at(*a, *b), at(*c, *d), at(*x, *y))
            }
            Step::Close => write!(out, "curve.close(mode: \"straight\"), "),
        };
    }
    out
}

impl Tone {
    fn source(self, slots: usize) -> String {
        match self {
            Tone::Hair => "hair".to_owned(),
            Tone::Muted => "muted".to_owned(),
            Tone::Ink => "ink".to_owned(),
            Tone::Slot(at) => format!("tones.at({})", at % slots),
            Tone::Pattern(at) => format!("fills.at({})", at % slots),
            Tone::Wash(at) => format!("washes.at({})", at % slots),
            Tone::Paper => "white".to_owned(),
        }
    }
}

/// The smallest a name is set before it is cut, and the smallest a figure is set, pixels.
const SMALLEST: f64 = 8.0;
const LEAST: f64 = 6.0;

impl Chart {
    pub(crate) fn write(&self, w: &mut Writer<'_>, width: f64) {
        let slots = w.slots;
        if !self.legend.is_empty() {
            w.source.push_str("#legend(");
            for entry in &self.legend {
                let text = w.text(&entry.text);
                let shows = match entry.shows {
                    Shows::Fill => "fill",
                    Shows::Line => "line",
                    Shows::Dot => "dot",
                };
                let paint = if entry.shows == Shows::Fill { "fills" } else { "tones" };
                let _ = write!(
                    w.source,
                    "({text}, {paint}.at({}), \"{shows}\", {}), ",
                    entry.slot % slots,
                    dashed(&entry.dashes)
                );
            }
            w.source.push_str(")\n");
        }
        let alt = w.text(&self.alt);
        // A drawing wider than its place, which kn-core does not ask for, is still not cut.
        let wide = (self.width * SCALE).min(width.max(1.0));
        let _ = writeln!(
            w.source,
            "#drawing({alt}, {wide:.2}pt, {:.2}pt, {{",
            self.height * SCALE
        );
        let mut groups: BTreeMap<u8, f64> = BTreeMap::new();
        for mark in &self.marks {
            if let Mark::Text { group: Some(group), .. } = mark {
                let size = mark.size(w);
                groups
                    .entry(*group)
                    .and_modify(|least| *least = least.min(size))
                    .or_insert(size);
            }
        }
        for mark in &self.marks {
            mark.write(w, slots, &groups);
        }
        w.source.push_str("})\n");
    }
}

impl Mark {
    /// The size a text is set in, for its room.
    fn size(&self, w: &mut Writer<'_>) -> f64 {
        match self {
            Mark::Text {
                size,
                most: Some(most),
                text,
                cut,
                ..
            } => {
                let least = if *cut { SMALLEST } else { LEAST };
                size.min((most / w.measure.width(text).max(0.1)).max(least))
            }
            Mark::Text { size, .. } => *size,
            _ => 0.0,
        }
    }

    fn write(&self, w: &mut Writer<'_>, slots: usize, groups: &BTreeMap<u8, f64>) {
        match self {
            Mark::Rect {
                x,
                y,
                width,
                height,
                tone,
            } => {
                let _ = writeln!(
                    w.source,
                    "place(dx: {:.2}pt, dy: {:.2}pt, rect(width: {:.2}pt, height: {:.2}pt, fill: {}))",
                    x * SCALE,
                    y * SCALE,
                    width.max(0.0) * SCALE,
                    height.max(0.0) * SCALE,
                    tone.source(slots)
                );
            }
            Mark::Path {
                path,
                fill,
                stroke,
                width,
                dashes,
            } => {
                w.source.push_str("place(curve(fill-rule: \"even-odd\", fill: ");
                match fill {
                    Some(fill) => w.source.push_str(&fill.source(slots)),
                    None => w.source.push_str("none"),
                }
                w.source.push_str(", stroke: ");
                match stroke {
                    Some(tone) => {
                        let _ = write!(
                            w.source,
                            "(paint: {}, thickness: {:.2}pt, cap: \"round\", join: \"round\", dash: {})",
                            tone.source(slots),
                            width * SCALE,
                            dashed(dashes)
                        );
                    }
                    None => w.source.push_str("none"),
                }
                let _ = writeln!(w.source, ", {}))", curve(path));
            }
            Mark::Text {
                x,
                y,
                text,
                anchor,
                tone,
                strong,
                most,
                group,
                cut,
                ..
            } => {
                let size = group
                    .and_then(|group| groups.get(&group).copied())
                    .unwrap_or_else(|| self.size(w));
                let mut text = text.clone();
                if let Some(most) = most {
                    while *cut && w.measure.width(&text) * size > most + 0.5 && text.chars().count() > 2 {
                        text = text.trim_end_matches('…').to_owned();
                        text.pop();
                        text = format!("{}…", text.trim_end());
                    }
                }
                let at = w.text(&text);
                let anchor = match anchor {
                    Anchor::Start => "start",
                    Anchor::Middle => "center",
                    Anchor::End => "end",
                };
                let _ = writeln!(
                    w.source,
                    "label({:.2}pt, {:.2}pt, {at}, {anchor}, {:.2}pt, {}, {strong})",
                    x * SCALE,
                    y * SCALE,
                    size * SCALE,
                    tone.source(slots)
                );
            }
        }
    }
}
