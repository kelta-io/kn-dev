//! `report-render.v1` and the Typst source of it.

use std::fmt::Write;

use serde::Deserialize;
use typst::text::Font;

use super::chart::{self, Chart};
use super::table::{Measure, Table};

/// What stands on the pages.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Report {
    title: String,
    /// A BCP 47 tag, for a reader and for hyphens.
    language: String,
    /// Its width and height, points.
    size: [f64; 2],
    /// The space over, beside and under what stands on it, points.
    margins: [f64; 3],
    /// The workspace's name, over the title.
    #[serde(default)]
    brand: Option<String>,
    /// The lines under the title.
    #[serde(default)]
    lines: Vec<String>,
    /// The chosen values, each its name and its words.
    #[serde(default)]
    chosen: Vec<[String; 2]>,
    /// What every page says at its foot, and `Page {page} of {pages}` in the report's language.
    foot: String,
    pages: String,
    /// A chart's colours and the tiles over them, by slot.
    palette: Vec<Slot>,
    blocks: Vec<Block>,
}

/// A series' colour and its pattern.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Slot {
    color: String,
    #[serde(default)]
    tile: Option<Tile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Tile {
    size: f64,
    width: f64,
    path: chart::Path,
}

/// One block of a page.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Block {
    /// What follows starts a page.
    Break,
    Heading {
        level: u8,
        text: String,
    },
    Text {
        paragraphs: Vec<Paragraph>,
    },
    /// What a block says about itself, smaller and muted.
    Notes {
        lines: Vec<String>,
    },
    Tiles {
        items: Vec<Figure>,
    },
    Columns {
        /// The space between two, points.
        gap: f64,
        columns: Vec<Vec<Block>>,
    },
    Table(Table),
    Chart(Chart),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Paragraph {
    #[serde(default)]
    style: Style,
    /// What stands before a list's item, and how deep it is.
    #[serde(default)]
    marker: Option<String>,
    #[serde(default)]
    depth: u8,
    spans: Vec<Span>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Style {
    #[default]
    Body,
    Heading,
    Quote,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Span {
    text: String,
    #[serde(default)]
    marks: Vec<Mark>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mark {
    Bold,
    Italic,
    Underline,
    Strike,
}

/// A single figure.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Figure {
    label: String,
    value: String,
    /// Its change, and what it is measured against.
    #[serde(default)]
    change: Option<String>,
}

/// The most figures beside each other (R5).
const TILES: usize = 4;
/// The narrowest a figure stands, points.
const TILE: f64 = 104.0;
/// The widest one.
const TILE_MOST: f64 = 260.0;

/// The source and its inputs.
pub(crate) struct Sheet {
    pub(crate) source: String,
    pub(crate) strings: Vec<String>,
}

/// The source being written.
pub(crate) struct Writer<'a> {
    pub(crate) source: String,
    pub(crate) strings: Vec<String>,
    pub(crate) measure: Measure<'a>,
    pub(crate) slots: usize,
}

const PRELUDE: &str = include_str!("prelude.typ");

pub(crate) fn write(report: &Report, fonts: &[Font]) -> Sheet {
    let mut w = Writer {
        source: String::with_capacity(64 * 1024),
        strings: Vec::new(),
        measure: Measure::new(fonts),
        slots: report.palette.len().max(1),
    };
    let [width, height] = report.size;
    let [over, beside, under] = report.margins;
    w.source.push_str(PRELUDE);
    w.palette(&report.palette);
    let title = w.text(&report.title);
    let (foot, pages, language) = (w.text(&report.foot), w.text(&report.pages), w.text(&report.language));
    let _ = writeln!(
        w.source,
        "#show: sheet.with({width}pt, {height}pt, ({over}pt, {beside}pt, {under}pt), {title}, {foot}, {pages}, {language})"
    );
    let brand = report.brand.as_ref().map(|brand| w.text(brand));
    let (from, count) = (w.strings.len(), report.lines.len());
    w.strings.extend_from_slice(&report.lines);
    let _ = writeln!(w.source, "#head({title}, {}, {from}, {count})", or_none(brand));
    if !report.chosen.is_empty() {
        w.source.push_str("#chosen(");
        for [label, text] in &report.chosen {
            let (label, text) = (w.text(label), w.text(text));
            let _ = write!(w.source, "({label}, {text}), ");
        }
        w.source.push_str(")\n");
    }
    w.blocks(&report.blocks, width - 2.0 * beside);
    Sheet {
        source: w.source,
        strings: w.strings,
    }
}

fn or_none(at: Option<usize>) -> String {
    at.map_or("none".to_owned(), |at| at.to_string())
}

/// A colour of the request as Typst's: digits only, whatever it was.
fn color(text: &str) -> String {
    let hex: Vec<u8> = text
        .trim_start_matches('#')
        .as_bytes()
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect();
    match hex.as_slice() {
        [r, g, b] => format!("rgb({r}, {g}, {b})"),
        _ => "ink".to_owned(),
    }
}

impl Writer<'_> {
    /// The place of a text among the inputs.
    pub(crate) fn text(&mut self, text: &str) -> usize {
        self.strings.push(text.to_owned());
        self.strings.len() - 1
    }

    /// `#let tones` and `#let fills`: a slot's colour, and the same with its pattern.
    fn palette(&mut self, palette: &[Slot]) {
        self.source.push_str("#let tones = (");
        for slot in palette {
            let _ = write!(self.source, "{}, ", color(&slot.color));
        }
        for (name, ground, lines) in [
            ("fills", "", "white"),
            ("washes", ".transparentize(75%)", "tones.at({at}).transparentize(40%)"),
        ] {
            let _ = write!(self.source, ")\n#let {name} = (");
            for (at, slot) in palette.iter().enumerate() {
                let _ = match &slot.tile {
                    Some(tile) => write!(
                        self.source,
                        "tiled(tones.at({at}){ground}, {}, {:.2}pt, {:.2}pt, ({})), ",
                        lines.replace("{at}", &at.to_string()),
                        tile.size * chart::SCALE,
                        tile.width * chart::SCALE,
                        chart::curve(&tile.path)
                    ),
                    None => write!(self.source, "tones.at({at}){ground}, "),
                };
            }
        }
        self.source.push_str(")\n");
    }

    fn blocks(&mut self, blocks: &[Block], width: f64) {
        for block in blocks {
            self.block(block, width);
        }
    }

    fn block(&mut self, block: &Block, width: f64) {
        match block {
            Block::Break => self.source.push_str("#pagebreak(weak: true)\n"),
            Block::Heading { level, text } => {
                let text = self.text(text);
                let _ = writeln!(self.source, "#title({text}, {})", (*level).clamp(2, 6));
            }
            Block::Text { paragraphs } => {
                for paragraph in paragraphs {
                    self.paragraph(paragraph);
                }
            }
            Block::Notes { lines } => {
                for line in lines {
                    let text = self.text(line);
                    let _ = writeln!(self.source, "#note({text})");
                }
            }
            Block::Tiles { items } => self.tiles(items, width),
            Block::Columns { gap, columns } => self.columns(columns, *gap, width),
            Block::Table(table) => table.write(self, width),
            Block::Chart(chart) => chart.write(self, width),
        }
    }

    fn paragraph(&mut self, paragraph: &Paragraph) {
        let style = match paragraph.style {
            Style::Body => "body",
            Style::Heading => "heading",
            Style::Quote => "quote",
        };
        let marker = paragraph.marker.as_ref().map(|marker| self.text(marker));
        let _ = write!(
            self.source,
            "#prose(\"{style}\", {}, {}",
            or_none(marker),
            paragraph.depth.min(8)
        );
        for span in &paragraph.spans {
            let text = self.text(&span.text);
            let _ = write!(self.source, ", ({text}, (");
            for mark in &span.marks {
                self.source.push_str(match mark {
                    Mark::Bold => "\"bold\", ",
                    Mark::Italic => "\"italic\", ",
                    Mark::Underline => "\"underline\", ",
                    Mark::Strike => "\"strike\", ",
                });
            }
            self.source.push_str("))");
        }
        self.source.push_str(")\n");
    }

    fn tiles(&mut self, items: &[Figure], width: f64) {
        if items.is_empty() {
            return;
        }
        let most = ((width / TILE) as usize).clamp(1, TILES);
        let beside = items.len().min(most);
        let each = ((width - 8.0 * (beside as f64 - 1.0)) / beside as f64).min(TILE_MOST);
        let _ = write!(self.source, "#tiles({beside}, {each:.2}pt");
        for item in items {
            // A figure is never cut or wrapped: one too long is set smaller.
            let size = (14.0_f64).min((each - 17.0) / self.measure.width(&item.value).max(0.1));
            let (label, value) = (self.text(&item.label), self.text(&item.value));
            let change = item.change.as_ref().map(|change| self.text(change));
            let _ = write!(self.source, ", ({label}, {value}, {}, {size:.2}pt)", or_none(change));
        }
        self.source.push_str(")\n");
    }

    fn columns(&mut self, columns: &[Vec<Block>], gap: f64, width: f64) {
        let count = columns.len().max(1);
        let each = (width - gap * (count as f64 - 1.0)) / count as f64;
        let _ = write!(self.source, "#beside({count}, {gap}pt");
        for blocks in columns {
            self.source.push_str(", [\n");
            self.blocks(blocks, each);
            self.source.push(']');
        }
        self.source.push_str(")\n");
    }
}
