//! The block tree to Typst source (spec p6/12 C19). The source is written from the tree's
//! structure only. Every text the template authored, every value of the record, every link and
//! every asset path reaches Typst as an entry of `sys.inputs.s`, an array of strings the source
//! reads by index (`s.at(12)`) and places as text. So a value such as `#panic()`, `*bold*` or
//! `#import "@preview/…"` renders as those characters, and the source holds no input text at all:
//! only the compiler's own words, numbers it formats itself and the indices.
//!
//! Conditions, a table's `where` and its `sort` are evaluated here, in Rust, on the raw values;
//! formatting is [`Formatter`]'s. Each block and inline records its byte range in the source with
//! its JSON pointer in the template, so a Typst error maps back to the node that caused it, and
//! no diagnostic text is needed outside the guest (C18).

use std::fmt::Write as _;
use std::ops::Range;

use crate::condition;
use crate::extent::{CellMark, MAX_CELLS, Margins, Marks, mark_of};
use crate::format::{Formatter, Unformattable};
use crate::template::{
    Align, Block, Border, Column, FieldRow, FooterRow, Format, GridCell, GridHeight, GridRow, GridWidth, ImageWidth,
    Inline, LayoutColumn, ListItem, Mark, Orientation, PageSize, Paper, Template, TextAlign, VerticalAlign,
};
use crate::values::{Fields, Member, RichBlock, RichInline, Values, lookup};

/// What a compile gives the render.
#[derive(Debug, Default)]
pub struct Compiled {
    /// The main file's source.
    pub source: String,
    /// `sys.inputs.s`.
    pub strings: Vec<String>,
    /// For each string, whether it is drawn text (counted for missing glyphs) rather than a link
    /// target, an asset path or the language.
    pub drawn: Vec<bool>,
    /// The source range each node emitted, with the node's pointer.
    pub spans: Vec<(Range<usize>, String)>,
    /// Each `field` inline's text by its pointer, first placement only (Preview's `values`).
    pub placed: Vec<(String, String)>,
    /// The `fileName` inlines' texts by their pointers (the document's name).
    pub file_name: Vec<(String, String)>,
    /// The asset keys the source reads.
    pub assets: Vec<String>,
    /// The pointers of the image blocks: an error there is an `image` error.
    pub images: Vec<String>,
    /// What [`crate::extent`] reads on the laid-out pages.
    pub marks: Marks,
}

/// A node that cannot be compiled: kn-core's validator refuses each such template, so this is a
/// `layout` error at the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    /// The node's JSON pointer.
    pub pointer: String,
}

/// The source of `template` for `values`; `now` is the generation time.
pub fn compile(
    template: &Template,
    values: &Values,
    formatter: &Formatter,
    now: &str,
) -> Result<Compiled, CompileError> {
    let mut c = Compiler {
        out: Compiled::default(),
        formatter,
        now,
        root: &values.root.fields,
        text: CellText {
            size: template.style.size.unwrap_or(10.0).clamp(6.0, 24.0),
            line_height: template.style.line_height.unwrap_or(DEFAULT_LINE_HEIGHT),
        },
        in_cell: false,
    };
    c.document(template)?;
    let mut compiled = c.out;
    let mut seen = std::collections::BTreeSet::new();
    compiled.placed.retain(|(pointer, _)| seen.insert(pointer.clone()));
    Ok(compiled)
}

struct Compiler<'a> {
    out: Compiled,
    formatter: &'a Formatter,
    now: &'a str,
    root: &'a Fields,
    /// The text of the cell around, else the template's.
    text: CellText,
    /// Whether the blocks are in a grid's cell, so marked.
    in_cell: bool,
}

/// What a cell's text takes from the cell around it (kn-dev spec p6/18 R6).
#[derive(Clone, Copy, Debug)]
struct CellText {
    /// Points.
    size: f64,
    /// A multiple of the size.
    line_height: f64,
}

/// The spacing of lines when a template sets none: Typst's own, 0.65 em between them.
const DEFAULT_LINE_HEIGHT: f64 = 1.35;

/// A cell's padding when it names none, millimetres.
const DEFAULT_PADDING: f64 = 1.0;

/// A checkbox's size when it names none, points.
const DEFAULT_CHECKBOX: f64 = 8.0;

/// The width of a checkbox's frame, points: a form's (`crate::forms`).
const CHECKBOX_STROKE: f64 = 0.5;

/// The space between lines of a line height, in em.
fn leading(line_height: f64) -> String {
    num(line_height - 0.7, 0.3, 1.3)
}

/// The channels of a colour of the template: `#rrggbb`.
fn channels(color: &str) -> Option<[u8; 3]> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// A colour of the template: `#rrggbb` (kn-core has resolved every theme token).
fn rgb(color: &str) -> Option<String> {
    let [red, green, blue] = channels(color)?;
    Some(format!("rgb({red}, {green}, {blue})"))
}

/// A number of the template, within the schema's range, as Typst source.
fn num(value: f64, min: f64, max: f64) -> String {
    let value = if value.is_finite() { value.clamp(min, max) } else { min };
    let mut text = format!("{value:.3}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

fn align(align: Align) -> &'static str {
    match align {
        Align::Start => "start",
        Align::Center => "center",
        Align::End => "end",
    }
}

/// The page's margins, top, right, bottom, left, in millimetres.
fn margin(t: &Template) -> (f64, f64, f64, f64) {
    t.page
        .margin
        .map_or((20.0, 20.0, 20.0, 20.0), |m| (m.top, m.right, m.bottom, m.left))
}

/// The top and bottom margins of the pages, for [`crate::extent`].
pub fn margins(t: &Template) -> Margins {
    let (top, _, bottom, _) = margin(t);
    let points = |mm: f64| mm.clamp(0.0, 100.0) * 72.0 / 25.4;
    Margins {
        top: points(top),
        bottom: points(bottom),
    }
}

impl Compiler<'_> {
    fn string(&mut self, text: String, drawn: bool) -> usize {
        self.out.strings.push(text);
        self.out.drawn.push(drawn);
        self.out.strings.len() - 1
    }

    fn push(&mut self, source: &str) {
        self.out.source.push_str(source);
    }

    /// Emits `body` and records its range under `pointer`.
    fn node<T>(
        &mut self,
        pointer: &str,
        body: impl FnOnce(&mut Self) -> Result<T, CompileError>,
    ) -> Result<T, CompileError> {
        let start = self.out.source.len();
        let result = body(self)?;
        let end = self.out.source.len();
        self.out.spans.push((start..end, pointer.to_owned()));
        Ok(result)
    }

    fn error(pointer: &str) -> CompileError {
        CompileError {
            pointer: pointer.to_owned(),
        }
    }

    fn document(&mut self, t: &Template) -> Result<(), CompileError> {
        self.push("#let s = sys.inputs.at(\"s\")\n");
        // Before the page: a header draws rules too.
        let color = match &t.style.color {
            None => "black".to_owned(),
            Some(color) => rgb(color).ok_or_else(|| Self::error("/style/color"))?,
        };
        let _ = writeln!(self.out.source, "#let ink = {color}\n#let rule = ink.lighten(60%)");
        // The page.
        let mut page = String::from("#set page(");
        match &t.page.size {
            None => page.push_str("paper: \"a4\""),
            Some(PageSize::Named(paper)) => {
                let name = match paper {
                    Paper::A3 => "a3",
                    Paper::A4 => "a4",
                    Paper::A5 => "a5",
                    Paper::Letter => "us-letter",
                    Paper::Legal => "us-legal",
                };
                let _ = write!(page, "paper: \"{name}\"");
            }
            Some(PageSize::Custom { width, height }) => {
                let _ = write!(
                    page,
                    "width: {}mm, height: {}mm",
                    num(*width, 50.0, 1000.0),
                    num(*height, 50.0, 1000.0)
                );
            }
        }
        if t.page.orientation == Some(Orientation::Landscape) {
            page.push_str(", flipped: true");
        }
        let (top, right, bottom, left) = margin(t);
        let _ = write!(
            page,
            ", margin: (top: {}mm, right: {}mm, bottom: {}mm, left: {}mm)",
            num(top, 0.0, 100.0),
            num(right, 0.0, 100.0),
            num(bottom, 0.0, 100.0),
            num(left, 0.0, 100.0)
        );
        self.push(&page);
        for (name, blocks, on_first) in [
            ("header", &t.header, t.first_page.header.unwrap_or(true)),
            ("footer", &t.footer, t.first_page.footer.unwrap_or(true)),
        ] {
            if blocks.is_empty() {
                continue;
            }
            let _ = write!(self.out.source, ", {name}: ");
            if !on_first {
                self.push("context if here().page() > 1 ");
            }
            self.content(blocks, &format!("/{name}"))?;
        }
        self.push(")\n");

        // The text.
        let font = t.style.font.unwrap_or_default();
        let lang = self.string(self.formatter.language(), false);
        let _ = write!(
            self.out.source,
            "#set text(font: \"{}\", size: {}pt, fill: {color}, lang: s.at({lang})",
            font.typst_name(),
            num(t.style.size.unwrap_or(10.0), 6.0, 24.0)
        );
        if let Some(region) = self.formatter.region() {
            let region = self.string(region, false);
            let _ = write!(self.out.source, ", region: s.at({region})");
        }
        self.push(")\n");
        if let Some(line_height) = t.style.line_height {
            let _ = writeln!(self.out.source, "#set par(leading: {}em)", leading(line_height));
        }

        // The name: the PDF's title, and the document's name kn-core stores.
        if let Some(inlines) = &t.file_name {
            let mut title = Vec::new();
            for (i, inline) in inlines.iter().enumerate() {
                let pointer = format!("/fileName/{i}");
                let text = match inline {
                    Inline::Text { text, .. } => text.clone(),
                    Inline::Field {
                        path, format, empty, ..
                    } => self
                        .field_text(self.root, path, format.as_ref(), empty.as_deref(), &pointer)?
                        .unwrap_or_default(),
                    _ => return Err(Self::error(&pointer)),
                };
                title.push(text.clone());
                self.out.file_name.push((pointer, text));
            }
            let title = self.string(title.concat(), false);
            let _ = writeln!(self.out.source, "#set document(title: s.at({title}))");
        }

        self.blocks(&t.body, "/body", self.root)?;
        Ok(())
    }

    /// `[…]`: a content block of `blocks`.
    fn content(&mut self, blocks: &[Block], pointer: &str) -> Result<(), CompileError> {
        self.push("[\n");
        self.blocks(blocks, pointer, self.root)?;
        self.push("]");
        Ok(())
    }

    /// Markup lines, one block each.
    fn blocks(&mut self, blocks: &[Block], pointer: &str, scope: &Fields) -> Result<(), CompileError> {
        for (i, block) in blocks.iter().enumerate() {
            let pointer = format!("{pointer}/{i}");
            if self.in_cell {
                self.out.marks.blocks.push(pointer.clone());
                let mark = self.out.marks.blocks.len();
                let _ = write!(self.out.source, "#{{ metadata({mark}); ");
                self.block(block, &pointer, scope)?;
                let _ = write!(self.out.source, "; metadata(-{mark}) }}\n\n");
                continue;
            }
            self.push("#");
            self.block(block, &pointer, scope)?;
            self.push("\n\n");
        }
        Ok(())
    }

    fn block(&mut self, block: &Block, pointer: &str, scope: &Fields) -> Result<(), CompileError> {
        self.node(pointer, |c| match block {
            Block::Heading { level, content, align } => {
                let level = (*level).clamp(1, 3);
                c.aligned(*align, |c| {
                    let _ = write!(
                        c.out.source,
                        "heading(level: {level}, outlined: false, bookmarked: false, numbering: none, "
                    );
                    c.inlines(content, &format!("{pointer}/content"), scope)?;
                    c.push(")");
                    Ok(())
                })
            }
            Block::Paragraph { content, align } => c.aligned(*align, |c| {
                c.push("par(");
                c.inlines(content, &format!("{pointer}/content"), scope)?;
                c.push(")");
                Ok(())
            }),
            Block::List { ordered, items } => c.list(ordered.unwrap_or(false), items, pointer, scope),
            Block::Fields { columns, rows } => c.fields(columns.unwrap_or(1), rows, pointer, scope),
            Block::Table {
                source,
                columns,
                sort,
                filter,
                empty,
                footer,
                stripes,
            } => {
                let rows = match lookup(scope, source).member() {
                    None => Vec::new(),
                    Some(Member::List { items }) => condition::rows(items, filter.as_ref(), sort),
                    Some(_) => return Err(Self::error(&format!("{pointer}/source"))),
                };
                c.table(
                    columns,
                    &rows.iter().map(|r| &r.fields).collect::<Vec<_>>(),
                    empty.as_deref(),
                    footer,
                    stripes.unwrap_or(false),
                    pointer,
                )
            }
            Block::Columns { columns, gap } => c.columns(columns, *gap, pointer, scope),
            Block::Grid { columns, rows } => c.grid(columns, rows, pointer, scope),
            Block::Image {
                asset,
                width,
                align: placement,
            } => {
                let path = c.string(format!("/assets/{asset}"), false);
                c.out.assets.push(asset.clone());
                c.out.images.push(pointer.to_owned());
                let width = match width {
                    None => String::new(),
                    Some(ImageWidth::Mm { mm }) => format!(", width: {}mm", num(*mm, 1.0, 1000.0)),
                    Some(ImageWidth::Percent { percent }) => format!(", width: {}%", num(*percent, 1.0, 100.0)),
                };
                let _ = write!(
                    c.out.source,
                    "align({}, image(s.at({path}){width}))",
                    align(placement.unwrap_or(Align::Start))
                );
                Ok(())
            }
            Block::RichText { path } => match lookup(scope, path).member() {
                None => {
                    c.push("[]");
                    Ok(())
                }
                Some(Member::RichText { value }) => {
                    c.push("[\n");
                    c.rich_blocks(value)?;
                    c.push("]");
                    Ok(())
                }
                Some(_) => Err(Self::error(&format!("{pointer}/path"))),
            },
            Block::If { when, then, otherwise } => {
                let (branch, name) = if condition::holds(when, scope) {
                    (then, "then")
                } else {
                    (otherwise, "else")
                };
                c.push("[\n");
                c.blocks(branch, &format!("{pointer}/{name}"), scope)?;
                c.push("]");
                Ok(())
            }
            Block::Spacer { height } => {
                let _ = write!(c.out.source, "v({}mm)", num(*height, 0.0, 1000.0));
                Ok(())
            }
            Block::Divider {} => {
                c.push("line(length: 100%, stroke: 0.5pt + rule)");
                Ok(())
            }
            Block::PageBreak {} => {
                c.push("pagebreak()");
                Ok(())
            }
        })
    }

    /// Wraps a paragraph-level element in its alignment.
    fn aligned(
        &mut self,
        alignment: Option<TextAlign>,
        body: impl FnOnce(&mut Self) -> Result<(), CompileError>,
    ) -> Result<(), CompileError> {
        match alignment {
            None | Some(TextAlign::Start) => body(self),
            Some(TextAlign::Justify) => {
                self.push("{ set par(justify: true); ");
                body(self)?;
                self.push(" }");
                Ok(())
            }
            Some(TextAlign::Center) => {
                self.push("align(center, ");
                body(self)?;
                self.push(")");
                Ok(())
            }
            Some(TextAlign::End) => {
                self.push("align(end, ");
                body(self)?;
                self.push(")");
                Ok(())
            }
        }
    }

    fn list(&mut self, ordered: bool, items: &[ListItem], pointer: &str, scope: &Fields) -> Result<(), CompileError> {
        self.push(if ordered { "enum(" } else { "list(" });
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            self.inlines(&item.content, &format!("{pointer}/items/{i}/content"), scope)?;
        }
        self.push(")");
        Ok(())
    }

    fn fields(&mut self, columns: u8, rows: &[FieldRow], pointer: &str, scope: &Fields) -> Result<(), CompileError> {
        let columns = columns.clamp(1, 3);
        self.push("grid(columns: (");
        for i in 0..columns {
            self.push(if i > 0 { ", auto, 1fr" } else { "auto, 1fr" });
        }
        self.push("), column-gutter: 4mm, row-gutter: 0.65em");
        for (i, row) in rows.iter().enumerate() {
            self.push(", ");
            self.inlines(&row.label, &format!("{pointer}/rows/{i}/label"), scope)?;
            self.push(", ");
            self.inlines(&row.value, &format!("{pointer}/rows/{i}/value"), scope)?;
        }
        self.push(")");
        Ok(())
    }

    fn table(
        &mut self,
        columns: &[Column],
        rows: &[&Fields],
        empty: Option<&[Inline]>,
        footer: &[FooterRow],
        stripes: bool,
        pointer: &str,
    ) -> Result<(), CompileError> {
        let count = columns.len().max(1);
        self.push("table(columns: (");
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            match column.width {
                None => self.push("auto"),
                Some(width) => {
                    let _ = write!(self.out.source, "{}fr", num(width, 0.001, 100.0));
                }
            }
        }
        if count == 1 {
            self.push(",");
        }
        self.push("), align: (");
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            self.push(align(column.align.unwrap_or(Align::Start)));
        }
        if count == 1 {
            self.push(",");
        }
        self.push("), stroke: none, inset: (x: 4pt, y: 3pt)");
        if stripes {
            self.push(", fill: (_, y) => if y > 0 and calc.even(y) { rule.lighten(80%) }");
        }
        // The header row repeats on every page (R1).
        self.push(", table.header(");
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            self.inlines(&column.header, &format!("{pointer}/columns/{i}/header"), self.root)?;
        }
        self.push("), table.hline(stroke: 0.5pt + rule)");
        if let (true, Some(empty)) = (rows.is_empty(), empty) {
            let _ = write!(self.out.source, ", table.cell(colspan: {count}, ");
            self.inlines(empty, &format!("{pointer}/empty"), self.root)?;
            self.push(")");
        }
        for row in rows {
            for (i, column) in columns.iter().enumerate() {
                self.push(", ");
                self.inlines(&column.cell, &format!("{pointer}/columns/{i}/cell"), row)?;
            }
        }
        if !footer.is_empty() {
            self.push(", table.hline(stroke: 0.5pt + rule), table.footer(repeat: false");
            for (r, footer_row) in footer.iter().enumerate() {
                let mut left = count;
                for (i, cell) in footer_row.cells.iter().enumerate() {
                    if left == 0 {
                        break;
                    }
                    let span = (cell.span.unwrap_or(1) as usize).clamp(1, left);
                    left -= span;
                    let _ = write!(self.out.source, ", table.cell(colspan: {span}");
                    if let Some(alignment) = cell.align {
                        let _ = write!(self.out.source, ", align: {}", align(alignment));
                    }
                    self.push(", ");
                    self.inlines(
                        &cell.content,
                        &format!("{pointer}/footer/{r}/cells/{i}/content"),
                        self.root,
                    )?;
                    self.push(")");
                }
                if left > 0 {
                    let _ = write!(self.out.source, ", table.cell(colspan: {left}, [])");
                }
            }
            self.push(")");
        }
        self.push(")");
        Ok(())
    }

    fn columns(
        &mut self,
        columns: &[LayoutColumn],
        gap: Option<f64>,
        pointer: &str,
        scope: &Fields,
    ) -> Result<(), CompileError> {
        self.push("grid(columns: (");
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            let _ = write!(self.out.source, "{}fr", num(column.width.unwrap_or(1.0), 0.001, 100.0));
        }
        if columns.len() == 1 {
            self.push(",");
        }
        let _ = write!(
            self.out.source,
            "), column-gutter: {}mm",
            num(gap.unwrap_or(6.0), 0.0, 100.0)
        );
        for (i, column) in columns.iter().enumerate() {
            if self.in_cell {
                let mark = self.cell_mark(format!("{pointer}/columns/{i}"), None, true)?;
                let _ = writeln!(
                    self.out.source,
                    ", grid.cell(fill: {}, [#block(width: 100%)[",
                    mark_of(mark)
                );
                self.blocks(&column.blocks, &format!("{pointer}/columns/{i}/blocks"), scope)?;
                let _ = write!(self.out.source, "]<c{mark}>])");
                continue;
            }
            self.push(", [\n");
            self.blocks(&column.blocks, &format!("{pointer}/columns/{i}/blocks"), scope)?;
            self.push("]");
        }
        self.push(")");
        Ok(())
    }

    /// Marks a cell for [`crate::extent`], and answers its number.
    fn cell_mark(&mut self, pointer: String, fill: Option<[u8; 3]>, column: bool) -> Result<usize, CompileError> {
        let number = self.out.marks.cells.len();
        if number >= MAX_CELLS {
            return Err(CompileError { pointer });
        }
        self.out.marks.cells.push(CellMark { pointer, fill, column });
        Ok(number)
    }

    /// A static grid (kn-dev spec p6/18 R1-R6).
    fn grid(
        &mut self,
        columns: &[GridWidth],
        rows: &[GridRow],
        pointer: &str,
        scope: &Fields,
    ) -> Result<(), CompileError> {
        let placed = place_cells(columns.len(), rows, pointer)?;
        // Typst has no least height: a row with one holds a block of that height in a column of no
        // width after the last. It cannot break, so neither does its row.
        let strut = rows
            .iter()
            .any(|row| matches!(row.height, Some(GridHeight::Min { .. })));
        // Grids in a row touch (R5).
        self.push("block(above: 0pt, below: 0pt, grid(columns: (");
        for column in columns {
            let _ = match column {
                GridWidth::Mm { mm } => write!(self.out.source, "{}mm, ", num(*mm, 0.1, 1000.0)),
                GridWidth::Fr { fr } => write!(self.out.source, "{}fr, ", num(*fr, 0.001, 100.0)),
            };
        }
        if strut {
            self.push("0pt, ");
        }
        self.push("), rows: (");
        for row in rows {
            match row.height {
                Some(GridHeight::Exact { exact }) => {
                    let _ = write!(self.out.source, "{}mm, ", num(exact, 0.1, 1000.0));
                }
                _ => self.push("auto, "),
            }
        }
        self.push("), inset: 0pt, stroke: none");
        self.grid_lines(columns.len(), rows, &placed)?;
        for (y, row) in rows.iter().enumerate() {
            if let Some(GridHeight::Min { min }) = row.height {
                let _ = write!(
                    self.out.source,
                    ", grid.cell(x: {}, y: {y}, breakable: false, block(width: 0pt, height: {}mm))",
                    columns.len(),
                    num(min, 0.1, 1000.0)
                );
            }
        }
        for cell in &placed {
            self.push(", ");
            self.node(&cell.pointer, |c| c.grid_cell(cell, scope))?;
        }
        self.push("))");
        Ok(())
    }

    fn grid_cell(&mut self, placed: &PlacedCell<'_>, scope: &Fields) -> Result<(), CompileError> {
        let cell = placed.cell;
        let fill = match &cell.fill {
            None => None,
            Some(fill) => {
                Some(channels(&fill.color).ok_or_else(|| Self::error(&format!("{}/fill/color", placed.pointer)))?)
            }
        };
        let mark = self.cell_mark(placed.pointer.clone(), fill, false)?;
        let _ = write!(
            self.out.source,
            "grid.cell(x: {}, y: {}, colspan: {}, rowspan: {}, fill: {}, align: {} + {}, [",
            placed.x,
            placed.y,
            placed.columns,
            placed.rows,
            mark_of(mark),
            align(cell.align.unwrap_or(Align::Start)),
            match cell.vertical_align.unwrap_or(VerticalAlign::Top) {
                VerticalAlign::Top => "top",
                VerticalAlign::Middle => "horizon",
                VerticalAlign::Bottom => "bottom",
            }
        );
        if !cell.blocks.is_empty() {
            let side = |side: Option<f64>| num(side.unwrap_or(DEFAULT_PADDING), 0.0, 50.0);
            let text = CellText {
                size: cell.size.unwrap_or(self.text.size),
                line_height: cell.line_height.unwrap_or(self.text.line_height),
            };
            // Two blocks of text are as far apart as two lines, and `spacing` more. A line's box ends at
            // its baseline, so without the gap the second would lie on the first's descenders.
            let leading = leading(text.line_height);
            let spacing = num(cell.spacing.unwrap_or(0.0), 0.0, 50.0);
            let _ = write!(
                self.out.source,
                "#block(width: 100%, inset: (top: {}mm, right: {}mm, bottom: {}mm, left: {}mm))[\n\
                 #set text(size: {}pt)\n\
                 #set par(leading: {leading}em, spacing: {leading}em + {spacing}mm, justify: false)\n\
                 #set block(spacing: {spacing}mm)\n\
                 #show selector.or(heading, list, enum): set block(spacing: {leading}em + {spacing}mm)\n",
                side(cell.padding.top),
                side(cell.padding.right),
                side(cell.padding.bottom),
                side(cell.padding.left),
                num(text.size, 4.0, 72.0),
            );
            let around = (
                std::mem::replace(&mut self.text, text),
                std::mem::replace(&mut self.in_cell, true),
            );
            self.blocks(&cell.blocks, &format!("{}/blocks", placed.pointer), scope)?;
            (self.text, self.in_cell) = around;
            let _ = write!(self.out.source, "]<c{mark}>");
        }
        self.push("])");
        Ok(())
    }

    /// The grid's lines. An edge two cells share is drawn once: when both name it, the later cell in
    /// reading order wins (R4). Typst's own rule looks at the side, not the order, so the lines are
    /// written one by one.
    fn grid_lines(&mut self, columns: usize, rows: &[GridRow], placed: &[PlacedCell<'_>]) -> Result<(), CompileError> {
        let count = rows.len();
        // Above row `y` at column `x`, and left of column `x` at row `y`. Reading order: later wins.
        let mut across: Vec<Vec<Option<&Border>>> = vec![vec![None; columns]; count + 1];
        let mut down: Vec<Vec<Option<&Border>>> = vec![vec![None; count]; columns + 1];
        for cell in placed {
            let borders = &cell.cell.borders;
            for (name, border) in [
                ("top", &borders.top),
                ("right", &borders.right),
                ("bottom", &borders.bottom),
                ("left", &borders.left),
            ] {
                let Some(border) = border else { continue };
                if border.color.as_deref().is_some_and(|color| rgb(color).is_none()) {
                    return Err(Self::error(&format!("{}/borders/{name}/color", cell.pointer)));
                }
                let (line, from, length) = match name {
                    "top" => (&mut across[cell.y], cell.x, cell.columns),
                    "bottom" => (&mut across[cell.y + cell.rows], cell.x, cell.columns),
                    "left" => (&mut down[cell.x], cell.y, cell.rows),
                    _ => (&mut down[cell.x + cell.columns], cell.y, cell.rows),
                };
                line[from..from + length].fill(Some(border));
            }
        }
        for (kind, axis, lines) in [("hline", 'y', &across), ("vline", 'x', &down)] {
            for (at, line) in lines.iter().enumerate() {
                let mut start = 0;
                for run in line.chunk_by(|a, b| a == b) {
                    let end = start + run.len();
                    if let Some(border) = run[0] {
                        let color = border.color.as_deref().and_then(rgb);
                        let _ = write!(
                            self.out.source,
                            ", grid.{kind}({axis}: {at}, start: {start}, end: {end}, stroke: {}pt + {})",
                            num(border.width, 0.25, 6.0),
                            color.as_deref().unwrap_or("ink")
                        );
                    }
                    start = end;
                }
            }
        }
        Ok(())
    }

    /// A code expression for `inlines`: a code block whose values join.
    fn inlines(&mut self, inlines: &[Inline], pointer: &str, scope: &Fields) -> Result<(), CompileError> {
        if inlines.is_empty() {
            self.push("[]");
            return Ok(());
        }
        self.push("{ ");
        for (i, inline) in inlines.iter().enumerate() {
            if i > 0 {
                self.push("; ");
            }
            let pointer = format!("{pointer}/{i}");
            self.node(&pointer.clone(), |c| c.inline(inline, &pointer, scope))?;
        }
        self.push(" }");
        Ok(())
    }

    fn inline(&mut self, inline: &Inline, pointer: &str, scope: &Fields) -> Result<(), CompileError> {
        match inline {
            Inline::Text {
                text,
                marks,
                color,
                link,
                size,
            } => {
                let index = self.string(text.clone(), true);
                let link = link.as_ref().map(|link| self.string(link.clone(), false));
                self.styled(index, marks, color.as_deref(), *size, link, pointer)
            }
            Inline::Field {
                path,
                format,
                empty,
                marks,
                color,
                size,
            } => match self.field_text(scope, path, format.as_ref(), empty.as_deref(), pointer)? {
                None => {
                    self.push("none");
                    Ok(())
                }
                Some(text) => {
                    self.out.placed.push((pointer.to_owned(), text.clone()));
                    let index = self.string(text, true);
                    self.styled(index, marks, color.as_deref(), *size, None, pointer)
                }
            },
            Inline::PageNumber {} => {
                self.push("context counter(page).display(\"1\")");
                Ok(())
            }
            Inline::PageCount {} => {
                self.push("context str(counter(page).final().first())");
                Ok(())
            }
            Inline::GeneratedAt { format } => {
                let text = self
                    .formatter
                    .now(self.now, format.as_ref())
                    .map_err(|Unformattable| Self::error(pointer))?;
                let index = self.string(text, true);
                let _ = write!(self.out.source, "s.at({index})");
                Ok(())
            }
            Inline::LineBreak {} => {
                self.push("linebreak()");
                Ok(())
            }
            Inline::Checkbox { when, size } => {
                self.checkbox(size.unwrap_or(DEFAULT_CHECKBOX), condition::holds(when, scope));
                Ok(())
            }
            Inline::Leader {} => {
                // The dots of two lines stand under each other: they are set from the end.
                self.push("box(width: 1fr, align(end, repeat(gap: 0.15em, justify: false, \".\")))");
                Ok(())
            }
        }
    }

    /// A drawn square with a cross from corner to corner, as a form's mark is drawn: no font needs
    /// the character.
    fn checkbox(&mut self, size: f64, ticked: bool) {
        let size = if size.is_finite() {
            size.clamp(4.0, 40.0)
        } else {
            DEFAULT_CHECKBOX
        };
        let half = CHECKBOX_STROKE / 2.0;
        let side = num(size, 4.0, 40.0);
        let _ = write!(
            self.out.source,
            "box(width: {side}pt, height: {side}pt, {{ place(top + left, dx: {half}pt, dy: {half}pt, \
             rect(width: {inner}pt, height: {inner}pt, stroke: {CHECKBOX_STROKE}pt + ink))",
            inner = num(size - CHECKBOX_STROKE, 0.0, 40.0)
        );
        if ticked {
            let stroke = (size * 0.12).clamp(0.2, 1.5);
            let from = num(stroke + CHECKBOX_STROKE, 0.0, 40.0);
            let to = num(size - stroke - CHECKBOX_STROKE, 0.0, 40.0);
            for (start, end) in [(&from, &to), (&to, &from)] {
                let _ = write!(
                    self.out.source,
                    "; place(top + left, line(start: ({from}pt, {start}pt), end: ({to}pt, {end}pt), stroke: {}pt + ink))",
                    num(stroke, 0.2, 1.5)
                );
            }
        }
        self.push(" })");
    }

    /// A field's text: `None` for a null value with no `empty` text.
    fn field_text(
        &self,
        scope: &Fields,
        path: &str,
        format: Option<&Format>,
        empty: Option<&str>,
        pointer: &str,
    ) -> Result<Option<String>, CompileError> {
        match lookup(scope, path).member() {
            None => Ok(empty.filter(|e| !e.is_empty()).map(str::to_owned)),
            Some(member) => self
                .formatter
                .value(member, format)
                .map(Some)
                .map_err(|Unformattable| Self::error(pointer)),
        }
    }

    /// `s.at(index)` with its marks, colour and link.
    fn styled(
        &mut self,
        index: usize,
        marks: &[Mark],
        color: Option<&str>,
        size: Option<f64>,
        link: Option<usize>,
        pointer: &str,
    ) -> Result<(), CompileError> {
        let mut expr = format!("s.at({index})");
        let mut text_args = Vec::new();
        if marks.contains(&Mark::Bold) {
            text_args.push("weight: \"bold\"".to_owned());
        }
        if marks.contains(&Mark::Italic) {
            text_args.push("style: \"italic\"".to_owned());
        }
        if let Some(color) = color {
            text_args.push(format!(
                "fill: {}",
                rgb(color).ok_or_else(|| Self::error(&format!("{pointer}/color")))?
            ));
        }
        if let Some(size) = size {
            text_args.push(format!("size: {}pt", num(size, 4.0, 72.0)));
        }
        if !text_args.is_empty() {
            expr = format!("text({}, {expr})", text_args.join(", "));
        }
        if marks.contains(&Mark::Underline) {
            expr = format!("underline({expr})");
        }
        if marks.contains(&Mark::Strike) {
            expr = format!("strike({expr})");
        }
        if let Some(link) = link {
            expr = format!("link(s.at({link}), {expr})");
        }
        self.push(&expr);
        Ok(())
    }

    fn rich_blocks(&mut self, blocks: &[RichBlock]) -> Result<(), CompileError> {
        for block in blocks {
            self.push("#");
            match block {
                RichBlock::Paragraph { content } => {
                    self.push("par(");
                    self.rich_inlines(content);
                    self.push(")");
                }
                RichBlock::Heading { level, content } => {
                    let _ = write!(
                        self.out.source,
                        "heading(level: {}, outlined: false, bookmarked: false, numbering: none, ",
                        (*level).clamp(1, 3)
                    );
                    self.rich_inlines(content);
                    self.push(")");
                }
                RichBlock::List { ordered, items } => {
                    self.push(if *ordered { "enum(" } else { "list(" });
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            self.push(", ");
                        }
                        self.push("[\n");
                        self.rich_blocks(item)?;
                        self.push("]");
                    }
                    self.push(")");
                }
            }
            self.push("\n\n");
        }
        Ok(())
    }

    fn rich_inlines(&mut self, inlines: &[RichInline]) {
        if inlines.is_empty() {
            self.push("[]");
            return;
        }
        self.push("{ ");
        for (i, inline) in inlines.iter().enumerate() {
            if i > 0 {
                self.push("; ");
            }
            match inline {
                RichInline::Text { text, marks } => {
                    let index = self.string(text.clone(), true);
                    // Rich text carries no colour, so styling cannot fail.
                    let _ = self.styled(index, marks, None, None, None, "");
                }
                RichInline::LineBreak {} => self.push("linebreak()"),
                RichInline::Link { href, content } => {
                    let href = self.string(href.clone(), false);
                    let _ = write!(self.out.source, "link(s.at({href}), ");
                    self.rich_inlines(content);
                    self.push(")");
                }
            }
        }
        self.push(" }");
    }
}

/// A grid's cell in its place.
struct PlacedCell<'a> {
    cell: &'a GridCell,
    pointer: String,
    x: usize,
    y: usize,
    columns: usize,
    rows: usize,
}

/// Puts each cell in the first column no cell covers yet, row by row. kn-core's validator has
/// refused a gap, an overlap and a long span (R2), so one here is a compile error.
fn place_cells<'a>(columns: usize, rows: &'a [GridRow], pointer: &str) -> Result<Vec<PlacedCell<'a>>, CompileError> {
    let mut covered = vec![vec![false; columns]; rows.len()];
    let mut placed = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        for (i, cell) in row.cells.iter().enumerate() {
            let pointer = format!("{pointer}/rows/{y}/cells/{i}");
            let (across, down) = (cell.col_span.unwrap_or(1), cell.row_span.unwrap_or(1));
            let x = covered[y].iter().position(|covered| !covered);
            let fits = |x: usize| {
                across >= 1
                    && down >= 1
                    && across <= columns - x
                    && down <= rows.len() - y
                    && covered[y..y + down]
                        .iter()
                        .all(|row| !row[x..x + across].contains(&true))
            };
            let Some(x) = x.filter(|&x| fits(x)) else {
                return Err(CompileError { pointer });
            };
            for row in &mut covered[y..y + down] {
                row[x..x + across].fill(true);
            }
            placed.push(PlacedCell {
                cell,
                pointer,
                x,
                y,
                columns: across,
                rows: down,
            });
        }
        if covered[y].contains(&false) {
            return Err(CompileError {
                pointer: format!("{pointer}/rows/{y}"),
            });
        }
    }
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    fn template(body: serde_json::Value) -> Template {
        serde_json::from_value(json!({"key": "t", "label": "T", "collection": "invoices", "body": body})).unwrap()
    }

    fn values(fields: serde_json::Value) -> Values {
        serde_json::from_value(json!({"root": {"type": "record", "fields": fields}})).unwrap()
    }

    fn compiled(t: &Template, v: &Values) -> Compiled {
        compile(t, v, &Formatter::new("en_US"), "2026-11-24T10:15:00+01:00").unwrap()
    }

    #[test]
    fn the_contract_vectors_compile() {
        for (name, text) in [
            (
                "invoice",
                include_str!("../../../../kn-protocol/schemas/documents/examples/valid/invoice.json"),
            ),
            (
                "letter",
                include_str!("../../../../kn-protocol/schemas/documents/examples/valid/letter.json"),
            ),
            (
                "ruled",
                include_str!("../../../../kn-protocol/schemas/documents/examples/valid/ruled.json"),
            ),
        ] {
            let t: Template = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            let v: Values = serde_json::from_str(include_str!(
                "../../../../kn-protocol/schemas/documents/examples/values/invoice.json"
            ))
            .unwrap();
            // The vectors name theme tokens; kn-core resolves them before a render, so the
            // compile refuses one at its pointer.
            match compile(&t, &v, &Formatter::new("nl_NL"), "2026-11-24T10:15:00+01:00") {
                Ok(_) => {}
                Err(CompileError { pointer }) => assert!(pointer.ends_with("color"), "{name}: {pointer}"),
            }
        }
    }

    #[test]
    fn a_table_sorts_and_filters_in_rust() {
        let t = template(json!([{
            "type": "table", "source": "lines",
            "columns": [{"header": [{"type": "text", "text": "Q"}], "cell": [{"type": "field", "path": "qty"}]}],
            "sort": [{"path": "qty", "direction": "asc"}],
            "where": {"path": "qty", "op": "gt", "value": 1}
        }]));
        let v = values(json!({"lines": {"type": "list", "items": [
            {"type": "record", "fields": {"qty": {"type": "integer", "value": "3"}}},
            {"type": "record", "fields": {"qty": {"type": "integer", "value": "1"}}},
            {"type": "record", "fields": {"qty": {"type": "integer", "value": "2"}}}
        ]}}));
        let c = compiled(&t, &v);
        let shown: Vec<&str> = c
            .strings
            .iter()
            .map(String::as_str)
            .filter(|s| ["1", "2", "3"].contains(s))
            .collect();
        assert_eq!(shown, ["2", "3"]);
        assert_eq!(c.placed, [("/body/0/columns/0/cell/0".to_owned(), "2".to_owned())]);
    }

    #[test]
    fn an_unformattable_value_is_an_error_at_its_inline() {
        let t = template(
            json!([{"type": "paragraph", "content": [{"type": "text", "text": "x"}, {"type": "field", "path": "paid"}]}]),
        );
        let v = values(json!({"paid": {"type": "boolean", "value": true}}));
        let err = compile(&t, &v, &Formatter::new("en_US"), "2026-11-24T10:15:00+01:00").unwrap_err();
        assert_eq!(err.pointer, "/body/0/content/1");
    }

    #[test]
    fn spans_name_every_node() {
        let t = template(json!([
            {"type": "heading", "level": 1, "content": [{"type": "text", "text": "Hi"}]},
            {"type": "if", "when": {"path": "x", "op": "isNull"}, "then": [{"type": "divider"}]}
        ]));
        let c = compiled(&t, &values(json!({})));
        let pointers: Vec<&str> = c.spans.iter().map(|(_, p)| p.as_str()).collect();
        for p in ["/body/0", "/body/0/content/0", "/body/1", "/body/1/then/0"] {
            assert!(pointers.contains(&p), "{p} in {pointers:?}");
        }
        for (range, _) in &c.spans {
            assert!(range.end <= c.source.len());
        }
    }

    /// The text kinds a value or a template can hold: any character at all, and Typst's own
    /// markup and code.
    fn hostile_text() -> impl Strategy<Value = String> {
        prop_oneof![
            "[^\u{0}-\u{8}\u{b}-\u{1f}\u{7f}-\u{9f}]{8,40}",
            Just("#panic(\"boom\")".to_owned()),
            Just("#pagebreak()".to_owned()),
            Just("$x^2$ *bold* _it_ `raw` <label> @ref".to_owned()),
            Just("#import \"@preview/cetz:0.3.0\": *".to_owned()),
            Just("\"); #panic(); (\"".to_owned()),
            Just("]] } ) #eval(\"1\")".to_owned()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// C19: whatever the template's text and the record's values, the source holds none of
        /// them.
        #[test]
        fn no_input_text_reaches_source(
            static_text in hostile_text(),
            value in hostile_text(),
            row_value in hostile_text(),
            link_tail in "[a-zA-Z0-9]{8,20}",
            asset in "[a-z][a-z0-9-]{7,30}",
        ) {
            let link = format!("https://example.com/{link_tail}");
            let t = template(json!([
                {"type": "paragraph", "content": [
                    {"type": "text", "text": static_text, "link": link},
                    {"type": "field", "path": "name", "empty": static_text}
                ]},
                {"type": "table", "source": "lines",
                 "columns": [{"header": [{"type": "text", "text": static_text}], "cell": [{"type": "field", "path": "note"}]}],
                 "empty": [{"type": "text", "text": static_text}]},
                {"type": "image", "asset": asset},
                {"type": "richText", "path": "notes"},
                {"type": "grid", "columns": [{"mm": 30}, {"fr": 1}], "rows": [
                    {"height": {"min": 9}, "cells": [
                        {"rowSpan": 2, "size": 7, "borders": {"top": {"width": 1}}, "blocks": [
                            {"type": "paragraph", "content": [
                                {"type": "text", "text": static_text, "size": 12},
                                {"type": "leader"},
                                {"type": "field", "path": "name", "size": 5}
                            ]}
                        ]},
                        {"fill": {"color": "#eeeeee"}, "blocks": [
                            {"type": "paragraph", "content": [
                                {"type": "checkbox", "when": {"path": "name", "op": "eq", "value": static_text}}
                            ]}
                        ]}
                    ]},
                    {"height": {"exact": 9}, "cells": [{"blocks": [{"type": "image", "asset": asset}]}]}
                ]}
            ]));
            let v = values(json!({
                "name": {"type": "text", "value": value},
                "notes": {"type": "richText", "value": [{"type": "paragraph", "content": [
                    {"type": "text", "text": value},
                    {"type": "link", "href": link, "content": [{"type": "text", "text": row_value}]}
                ]}]},
                "lines": {"type": "list", "items": [{"type": "record", "fields": {"note": {"type": "text", "value": row_value}}}]}
            }));
            let c = compiled(&t, &v);
            for text in [&static_text, &value, &row_value, &link, &asset] {
                prop_assert!(!c.source.contains(text.as_str()), "{text:?} reached the source:\n{}", c.source);
            }
            prop_assert!(c.strings.contains(&value));
            prop_assert!(c.strings.contains(&row_value));
        }
    }
}
