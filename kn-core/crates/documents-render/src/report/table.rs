//! Tables (R6): widths from the fonts' own advances, smaller text before more parts, and the row
//! names again in each part. A figure is never wrapped.

use std::collections::HashMap;
use std::fmt::Write;

use serde::Deserialize;
use typst::text::Font;

use super::page::Writer;

/// The text sizes tried, points: the last is the smallest (R6).
const SIZES: [f64; 5] = [9.0, 8.5, 8.0, 7.5, 7.0];
/// A cell's space beside its text, points.
const INSET: f64 = 8.5;
/// A cell's space over and under its text, points, and how high one line stands of its size: the
/// capitals' height, as Typst sets a cell.
const OVER: f64 = 6.0;
const LINE: f64 = 0.714;
/// A column of words is never wider than this much of the page before its text wraps.
const WIDEST: f64 = 0.4;
/// The names of the rows never take more than this much of the page together.
const NAMES: f64 = 0.6;

/// Widths of texts, by the fonts' advances.
pub(crate) struct Measure<'a> {
    fonts: &'a [Font],
    advances: HashMap<char, f64>,
}

impl<'a> Measure<'a> {
    pub(crate) fn new(fonts: &'a [Font]) -> Self {
        Self {
            fonts,
            advances: HashMap::new(),
        }
    }

    /// The width of `text` at one point of size: the widest font's, so bold fits too.
    pub(crate) fn width(&mut self, text: &str) -> f64 {
        let fonts = self.fonts;
        text.chars()
            .map(|c| {
                *self.advances.entry(c).or_insert_with(|| {
                    let widest = fonts
                        .iter()
                        .filter_map(|font| {
                            let face = ttf_parser::Face::parse(font.data(), font.index()).ok()?;
                            let advance = face.glyph_hor_advance(face.glyph_index(c)?)?;
                            Some(f64::from(advance) / f64::from(face.units_per_em()))
                        })
                        .fold(0.0_f64, f64::max);
                    if widest > 0.0 { widest } else { 0.6 }
                })
            })
            .sum()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    text: String,
    #[serde(default = "one")]
    span: usize,
    #[serde(default = "one")]
    depth: usize,
}

fn one() -> usize {
    1
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    cells: Vec<String>,
    /// A subtotal or a total.
    #[serde(default)]
    strong: bool,
}

/// A table with its texts.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Table {
    /// The header rows; the heads of the row names are the first row's first cells.
    heads: Vec<Vec<Head>>,
    /// The first columns, which name a row and stand in every part.
    names: usize,
    /// Each column: whether its texts are figures, at the end of their cell and never wrapped.
    figures: Vec<bool>,
    rows: Vec<Row>,
}

impl Table {
    fn columns(&self) -> usize {
        self.figures.len()
    }

    /// Each column's width at one point of size.
    fn natural(&self, measure: &mut Measure<'_>) -> Vec<f64> {
        let mut widths = vec![0.0_f64; self.columns()];
        for row in &self.rows {
            for (width, cell) in widths.iter_mut().zip(&row.cells) {
                *width = width.max(measure.width(cell));
            }
        }
        // The lowest head over each column: it may wrap, but never inside a word.
        for (place, heads) in self.heads.iter().enumerate() {
            let mut column = if place == 0 { 0 } else { self.names };
            for head in heads {
                let (from, to) = (column, (column + head.span).min(widths.len()));
                column = to;
                let word = head
                    .text
                    .split_whitespace()
                    .map(|w| measure.width(w))
                    .fold(0.0, f64::max);
                // A short head stays on one line.
                let whole = measure.width(&head.text);
                let needed = if whole < 8.0 { whole } else { word };
                let spanned: f64 = widths[from..to].iter().sum();
                if needed > spanned && to > from {
                    let more = (needed - spanned) / (to - from) as f64;
                    for width in &mut widths[from..to] {
                        *width += more;
                    }
                }
            }
        }
        widths
    }

    /// Writes the table in as many parts as `width` needs.
    pub(crate) fn write(&self, w: &mut Writer<'_>, width: f64) {
        let count = self.columns();
        let names = self.names.min(count);
        if count == 0 {
            return;
        }
        let natural = self.natural(&mut w.measure);
        let at = |size: f64| -> Vec<f64> {
            let mut widths: Vec<f64> = natural
                .iter()
                .zip(&self.figures)
                .map(|(one, figure)| {
                    let wide = one * size + INSET;
                    wide.min(if *figure { width } else { width * WIDEST })
                })
                .collect();
            let named: f64 = widths[..names].iter().sum();
            if names < count && named > width * NAMES {
                for one in &mut widths[..names] {
                    *one *= width * NAMES / named;
                }
            }
            widths
        };
        let size = SIZES
            .into_iter()
            .find(|size| at(*size).iter().sum::<f64>() <= width)
            .unwrap_or(SIZES[SIZES.len() - 1]);
        let widths = at(size);
        let fixed: f64 = widths[..names].iter().sum();
        // A table in one part takes the whole width, and a column whose words would wrap has the
        // first of it; the parts of a wide one keep their own.
        let mut widths = widths;
        let mut spare = (width - widths.iter().sum::<f64>()).max(0.0);
        for (wide, one) in widths.iter_mut().zip(&natural) {
            let more = (one * size + INSET - *wide).clamp(0.0, spare);
            *wide += more;
            spare -= more;
        }
        let spare = spare / count as f64;
        let mut from = names;
        loop {
            let (mut to, mut used) = (from, fixed);
            while to < count && (to == from || used + widths[to] <= width) {
                used += widths[to];
                to += 1;
            }
            self.part(w, size, &widths, from..to, spare);
            if to >= count {
                break;
            }
            from = to;
        }
    }

    fn part(&self, w: &mut Writer<'_>, size: f64, widths: &[f64], range: std::ops::Range<usize>, spare: f64) {
        let shown: Vec<usize> = (0..self.names.min(self.columns())).chain(range).collect();
        let _ = write!(w.source, "#rows({size}pt, (");
        for i in &shown {
            let _ = write!(w.source, "{:.2}pt, ", widths[*i] + spare);
        }
        w.source.push_str("), (");
        for i in &shown {
            w.source.push_str(if self.figures[*i] { "end, " } else { "start, " });
        }
        w.source.push_str("), (");
        for (place, heads) in self.heads.iter().enumerate() {
            let mut column = if place == 0 { 0 } else { self.names };
            for head in heads {
                let cells = column..column + head.span;
                column = cells.end;
                let align = cells
                    .clone()
                    .next_back()
                    .is_some_and(|i| self.figures.get(i) == Some(&true));
                let span = cells.filter(|i| shown.contains(i)).count();
                if span > 0 {
                    let at = w.text(&head.text);
                    let align = match (align, span) {
                        (true, 1) => "end",
                        (true, _) => "center",
                        _ => "start",
                    };
                    let _ = write!(w.source, "({at}, {span}, {}, {align}), ", head.depth);
                }
            }
        }
        w.source.push_str("), (");
        // A row known to stay on one line gets its height, which Typst then need not find by
        // setting every cell twice.
        let _ = write!(w.source, "(auto, {}), ", self.heads.len());
        let (mut count, mut fits) = (0, true);
        for row in &self.rows {
            let now = shown.iter().all(|i| {
                let text = row.cells.get(*i).map_or("", String::as_str);
                w.measure.width(text) * size <= widths[*i] + spare - INSET + 0.01 && !text.contains('\n')
            });
            if now != fits {
                self.heights(w, size, fits, count);
                (count, fits) = (0, now);
            }
            count += 1;
        }
        self.heights(w, size, fits, count);
        w.source.push(')');
        let mut from = w.strings.len();
        let mut strong = false;
        for row in &self.rows {
            if row.strong != strong {
                let _ = write!(w.source, ", run({from}, {}, {strong})", w.strings.len() - from);
                (from, strong) = (w.strings.len(), row.strong);
            }
            for i in &shown {
                w.strings.push(row.cells.get(*i).cloned().unwrap_or_default());
            }
        }
        let _ = writeln!(w.source, ", run({from}, {}, {strong}))", w.strings.len() - from);
    }

    fn heights(&self, w: &mut Writer<'_>, size: f64, fits: bool, count: usize) {
        let _ = if fits {
            write!(w.source, "({:.3}pt, {count}), ", size * LINE + OVER)
        } else {
            write!(w.source, "(auto, {count}), ")
        };
    }
}
