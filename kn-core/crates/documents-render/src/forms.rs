//! Official PDF forms (kn-dev spec p6/17 R2, R20, R27, R37): the pages of an uploaded PDF drawn with
//! values placed over them, and the list of its pages and form fields.
//!
//! Each page is drawn as a Typst image of the source page, so only page content is carried over:
//! never a form field, an annotation or a document-level script. What a page's resources can still
//! smuggle in is caught by reading the finished PDF back ([`readback`]).
//!
//! As in [`crate::compile`], **no value is ever Typst source**: the source holds numbers and
//! indexes, and every text is an entry of `sys.inputs.s`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

use hayro_syntax::{Pdf, PdfVersion};
use serde::Deserialize;
use typst::WorldExt;
use typst::foundations::{Bytes, Value};
use typst::introspection::{Introspector as _, MetadataElem};
use typst_layout::PagedDocument;

use crate::format::{Formatter, Look};
use crate::template::{Format, Labels};
use crate::values::Member;
use crate::world::{ImageKind, RenderWorld, SOURCE_PDF, sniff};
use crate::{
    ErrorKind, FontFile, Moment, OutputKind, PageImage, RenderError, inputs, load_fonts, missing_glyphs,
    preview_page_numbers, rasterize, viewer_page_numbers,
};

mod inspect;
mod readback;

pub use inspect::{Border, FieldKind, Inspection, MAX_FIELDS, PdfField, Widget, inspect};

/// The most items of a request, as its schema says.
pub const MAX_ITEMS: usize = 5000;

/// The longest side of a source page, in points: the PDF limit, and `place`'s.
const MAX_PAGE_POINTS: f64 = 14_400.0;

/// The size a text starts at, in points; a lower box starts it at the box's height.
const START_SIZE: f64 = 10.0;

/// The size below which a text overflows, in points.
const LEAST_SIZE: f64 = 6.0;

/// The width of a drawn border, in points. It lies inside the box.
const BORDER: f64 = 0.5;

/// The space left and right of a text, in points.
const PADDING: f64 = 1.0;

/// How far a place may pass its page's edge, in points: a page's size is a rounded number.
const EDGE: f64 = 0.01;

/// The definitions every form's source starts with.
///
/// `edges` is the ascent and descent of a text at a size: at least 0.76 and 0.24 em, so that the
/// baselines of a row of boxes agree, and more when the text's own ink reaches further. A text that
/// fits by these edges lies in its box whole. `fitted` answers the largest size that fits, or
/// `none`; what does not fit is named by a `metadata` element and drawn clipped at the least size.
const PRELUDE: &str = r##"#let s = sys.inputs.s
#set page(margin: 0pt)
#set par(leading: 0.2em, spacing: 0.2em, justify: false)
#let edges(z, t) = {
  let flat = t.replace("\n", " ")
  let up = measure(text(size: z, top-edge: "bounds", bottom-edge: "baseline", flat)).height
  let down = measure(text(size: z, top-edge: "baseline", bottom-edge: "bounds", flat)).height
  (calc.max(0.76 * z, up), calc.max(0.24 * z, down))
}
#let sized(z, t, e) = text(size: z, top-edge: e.at(0), bottom-edge: -e.at(1), t)
#let fitted(start, least, fits) = {
  let z = start
  while z > least and not fits(z) { z = calc.max(least, z - 0.5pt) }
  if fits(z) { z } else { none }
}
#let line-of(i, n, w, h, start, least, side) = context {
  let t = s.at(i)
  let fits(z) = {
    let m = measure(sized(z, t, edges(z, t)))
    m.width <= w and m.height <= h
  }
  let z = fitted(start, least, fits)
  if z == none [#metadata(n)<overflow>]
  let size = if z == none { least } else { z }
  box(width: w, height: h, clip: z == none, align(side + horizon, sized(size, t, edges(size, t))))
}
#let lines-of(i, n, w, h, start, least, side) = context {
  let t = s.at(i)
  let words = t.split()
  let fits(z) = {
    let e = edges(z, t)
    measure(block(width: w, sized(z, t, e))).height <= h and words.all(word => measure(sized(z, word, e)).width <= w)
  }
  let z = fitted(start, least, fits)
  if z == none [#metadata(n)<overflow>]
  let size = if z == none { least } else { z }
  box(width: w, height: h, clip: z == none, align(side + top, block(width: w, sized(size, t, edges(size, t)))))
}
#let comb-of(i, n, w, h, start, least, side, cells) = context {
  let t = s.at(i)
  let chars = t.clusters()
  let cell = w / cells
  let fits(z) = {
    let e = edges(z, t)
    chars.len() <= cells and e.at(0) + e.at(1) <= h and chars.all(c => c != "\n" and measure(sized(z, c, e)).width <= cell)
  }
  let z = fitted(start, least, fits)
  if z == none [#metadata(n)<overflow>]
  let size = if z == none { least } else { z }
  let e = edges(size, t)
  let free = calc.max(0, cells - chars.len())
  let first = if side == left { 0 } else if side == right { free } else { calc.quo(free, 2) }
  box(width: w, height: h, clip: z == none, for (k, c) in chars.enumerate() {
    if first + k < cells {
      place(top + left, dx: cell * (first + k), box(width: cell, height: h, align(center + horizon, sized(size, c, e))))
    }
  })
}
"##;

/// One form render's request: the WIT's `form-request`.
#[derive(Clone, Debug)]
pub struct FormRequest {
    /// The official PDF.
    pub source: Vec<u8>,
    /// What to place, a JSON text (`form-render.v1`).
    pub items: String,
    /// The drawn signature, PNG bytes.
    pub signature: Option<Vec<u8>>,
    /// Noto Sans.
    pub fonts: Vec<FontFile>,
    /// `^[a-z]{2,3}(_[A-Z]{2})?$`.
    pub locale: String,
    /// The generation time, a local date-time with its offset.
    pub now: String,
    /// The PDF's title.
    pub title: String,
    /// What to make.
    pub output: OutputKind,
}

/// One form render's output: the WIT's `form-output`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormOutput {
    /// The PDF; none for a preview.
    pub pdf: Option<Vec<u8>>,
    /// The number of the source's pages.
    pub page_count: u32,
    /// The page images.
    pub pages: Vec<PageImage>,
    /// The names of the fields whose text does not fit its box at 6 pt, each once.
    pub overflow: Vec<String>,
    /// Characters no font of the request can draw.
    pub missing_glyphs: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Items {
    items: Vec<Item>,
}

/// One thing drawn over a page.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    field: Option<String>,
    place: Place,
    cells: Option<u32>,
    lines: u32,
    align: Align,
    content: Option<Content>,
}

/// A box on a page, in points from its top left as it is displayed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    page: u32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    #[serde(default)]
    border: Border,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Align {
    Start,
    Center,
    End,
}

impl Align {
    /// The page's sides, not the text's: a form's boxes do not turn with the language.
    fn side(self) -> &'static str {
        match self {
            Self::Start => "left",
            Self::Center => "center",
            Self::End => "right",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Content {
    Value {
        value: Member,
        format: Option<Format>,
        #[serde(default)]
        labels: Option<Labels>,
    },
    Mark {},
    Signature {},
}

/// Reads a source PDF and refuses one a form cannot use (R2): damaged, locked by a password to open
/// it, without pages, with optional content, or with a page no PDF may have. A file locked only
/// against editing opens without a password and is accepted.
fn read_source(bytes: &Bytes) -> Result<Pdf, RenderError> {
    let refused = || RenderError::new(ErrorKind::Source);
    let pdf = Pdf::new(Arc::new(bytes.clone())).map_err(|_| refused())?;
    let sizes = page_sizes(&pdf);
    let drawable = |side: f64| side.is_finite() && side > 0.0 && side <= MAX_PAGE_POINTS;
    if sizes.is_empty()
        || pdf.xref().has_optional_content_groups()
        || !sizes.iter().all(|&(width, height)| drawable(width) && drawable(height))
    {
        return Err(refused());
    }
    Ok(pdf)
}

/// Every page's width and height in points, as it is displayed: cropped, then rotated.
fn page_sizes(pdf: &Pdf) -> Vec<(f64, f64)> {
    pdf.pages()
        .iter()
        .map(|page| {
            let (width, height) = page.render_dimensions();
            (f64::from(width), f64::from(height))
        })
        .collect()
}

/// The generated source, and what an error or an overflow in it means.
struct Drawn {
    source: String,
    strings: Vec<String>,
    /// The source of each signature image, and its item's index.
    signatures: Vec<(Range<usize>, usize)>,
}

fn item_error(kind: ErrorKind, index: usize) -> RenderError {
    RenderError::at(kind, format!("/items/{index}"))
}

/// Writes the source: a page per source page, and its items over it in their order.
fn draw(
    sizes: &[(f64, f64)],
    items: &[Item],
    formatter: &Formatter,
    title: String,
    signed: bool,
) -> Result<Drawn, RenderError> {
    let mut by_page: Vec<Vec<(usize, &Item)>> = vec![Vec::new(); sizes.len()];
    for (index, item) in items.iter().enumerate() {
        let page = (item.place.page as usize).checked_sub(1);
        let slot = page.and_then(|page| Some((by_page.get_mut(page)?, sizes.get(page)?)));
        match slot {
            Some((slot, &size)) if item.place.lies_on(size) => slot.push((index, item)),
            _ => return Err(item_error(ErrorKind::Layout, index)),
        }
    }

    let mut out = Drawn {
        source: PRELUDE.to_owned(),
        strings: vec![title, formatter.language()],
        signatures: Vec::new(),
    };
    out.source
        .push_str("#set document(title: s.at(0))\n#set text(font: \"Noto Sans\", hyphenate: false, lang: s.at(1)");
    if let Some(region) = formatter.region() {
        let _ = write!(out.source, ", region: s.at({})", out.strings.len());
        out.strings.push(region);
    }
    out.source.push_str(")\n");

    for (page, ((width, height), items)) in sizes.iter().zip(by_page).enumerate() {
        let _ = writeln!(
            out.source,
            "#page(width: {width}pt, height: {height}pt)[#place(top + left, image(\"/assets/{SOURCE_PDF}\", \
             format: \"pdf\", page: {}, width: {width}pt, height: {height}pt, fit: \"stretch\"))",
            page + 1
        );
        for (index, item) in items {
            out.item(index, item, formatter, signed)?;
        }
        out.source.push_str("]\n");
    }
    Ok(out)
}

impl Place {
    /// Whether the box lies wholly on a page of this size.
    fn lies_on(&self, (page_width, page_height): (f64, f64)) -> bool {
        self.x >= 0.0
            && self.y >= 0.0
            && self.width > 0.0
            && self.height > 0.0
            && self.x + self.width <= page_width + EDGE
            && self.y + self.height <= page_height + EDGE
    }
}

impl Drawn {
    fn item(&mut self, index: usize, item: &Item, formatter: &Formatter, signed: bool) -> Result<(), RenderError> {
        let place = &item.place;
        let (width, height) = (place.width, place.height);
        let cells = match (place.border, item.cells) {
            (Border::Comb, Some(cells @ 1..=10_000)) => Some(cells),
            (Border::Comb, _) => return Err(item_error(ErrorKind::Layout, index)),
            _ => None,
        };
        let _ = write!(
            self.source,
            "#place(top + left, dx: {}pt, dy: {}pt, box(width: {width}pt, height: {height}pt)[",
            place.x, place.y
        );
        self.border(width, height, place.border, cells);
        match &item.content {
            None => {}
            Some(Content::Mark {}) => self.mark(width, height),
            Some(Content::Signature {}) => {
                if !signed {
                    return Err(item_error(ErrorKind::Image, index));
                }
                let start = self.source.len();
                let _ = write!(
                    self.source,
                    "#place(top + left, image(\"/assets/signature\", format: \"png\", width: {width}pt, height: \
                     {height}pt, fit: \"contain\"))"
                );
                self.signatures.push((start..self.source.len(), index));
            }
            Some(Content::Value { value, format, labels }) => {
                let text = formatter
                    .value(value, Look(format.as_ref(), labels.as_ref()))
                    .map_err(|_| item_error(ErrorKind::Layout, index))?;
                self.text(index, item, cells, text);
            }
        }
        self.source.push_str("])\n");
        Ok(())
    }

    fn border(&mut self, width: f64, height: f64, border: Border, cells: Option<u32>) {
        if border == Border::None {
            return;
        }
        let half = BORDER / 2.0;
        let _ = write!(
            self.source,
            "#place(top + left, dx: {half}pt, dy: {half}pt, rect(width: {}pt, height: {}pt, stroke: {BORDER}pt))",
            (width - BORDER).max(0.0),
            (height - BORDER).max(0.0)
        );
        if let Some(cells) = cells.filter(|&cells| cells > 1) {
            let _ = write!(
                self.source,
                "#for k in range(1, {cells}) {{ place(top + left, dx: {width}pt * k / {cells}, line(angle: 90deg, \
                 length: {height}pt, stroke: {BORDER}pt)) }}"
            );
        }
    }

    /// A cross from corner to corner, its strokes inside the box.
    fn mark(&mut self, width: f64, height: f64) {
        let stroke = (width.min(height) * 0.12).clamp(0.2, 1.5);
        // Half the stroke's width past its end, on both axes, at most; and air to the box's frame.
        let inset = (stroke + BORDER).min(width / 4.0).min(height / 4.0);
        let (right, bottom) = (width - inset, height - inset);
        for (from, to) in [(inset, bottom), (bottom, inset)] {
            let _ = write!(
                self.source,
                "#place(top + left, line(start: ({inset}pt, {from}pt), end: ({right}pt, {to}pt), stroke: {stroke}pt))"
            );
        }
    }

    fn text(&mut self, index: usize, item: &Item, cells: Option<u32>, text: String) {
        if text.is_empty() {
            return;
        }
        let place = &item.place;
        let frame = if place.border == Border::None { 0.0 } else { BORDER };
        // A comb's cells share the box's whole width, as its lines do.
        let side = if cells.is_some() { 0.0 } else { frame + PADDING };
        let width = (place.width - 2.0 * side).max(0.0);
        let height = (place.height - 2.0 * frame).max(0.0);
        let start = START_SIZE.min(height).max(LEAST_SIZE);
        let string = self.strings.len();
        self.strings.push(text);
        let function = match cells {
            Some(_) => "comb-of",
            None if item.lines > 1 => "lines-of",
            None => "line-of",
        };
        let _ = write!(
            self.source,
            "#place(top + left, dx: {side}pt, dy: {frame}pt, {function}({string}, {index}, {width}pt, {height}pt, \
             {start}pt, {LEAST_SIZE}pt, {}",
            item.align.side()
        );
        if let Some(cells) = cells {
            let _ = write!(self.source, ", {cells}");
        }
        self.source.push_str("))");
    }
}

/// The fields whose text did not fit, each once, in the items' order. A text no field owns (a date,
/// a typed name) has no name to answer, so it fails the render: never cut silently.
fn overflow(document: &PagedDocument, items: &[Item]) -> Result<Vec<String>, RenderError> {
    let marked: BTreeSet<usize> = document
        .introspector()
        .query_labelled()
        .iter()
        .filter_map(|content| match content.to_packed::<MetadataElem>()?.value {
            Value::Int(index) => usize::try_from(index).ok(),
            _ => None,
        })
        .collect();
    let mut names: Vec<String> = Vec::new();
    for index in marked {
        match items.get(index).and_then(|item| item.field.as_ref()) {
            Some(name) if names.contains(name) => {}
            Some(name) => names.push(name.clone()),
            None => return Err(item_error(ErrorKind::Layout, index)),
        }
    }
    Ok(names)
}

/// The laid-out form, before its export.
pub(crate) struct LaidOut {
    pub(crate) document: PagedDocument,
    pub(crate) overflow: Vec<String>,
    missing_glyphs: u32,
    version: PdfVersion,
    moment: Moment,
}

/// Reads the source, writes the Typst source and lays it out.
pub(crate) fn lay_out(request: FormRequest) -> Result<(LaidOut, OutputKind), RenderError> {
    let Items { items } = serde_json::from_str(&request.items).map_err(|_| RenderError::new(ErrorKind::Layout))?;
    if items.len() > MAX_ITEMS {
        return Err(RenderError::new(ErrorKind::Layout));
    }
    let fonts = load_fonts(request.fonts)?;
    let moment = Moment::new(&request.now)?;
    let source = Bytes::new(request.source);
    let (sizes, version) = {
        let pdf = read_source(&source)?;
        (page_sizes(&pdf), pdf.version())
    };
    let mut assets = BTreeMap::new();
    if let Some(signature) = request.signature {
        if sniff(&signature) != Some(ImageKind::Png) {
            return Err(RenderError::new(ErrorKind::Image));
        }
        assets.insert("signature".to_owned(), signature);
    }

    let formatter = Formatter::new(&request.locale);
    let drawn = draw(&sizes, &items, &formatter, request.title, !assets.is_empty())?;
    // The first strings are the title, the language and the region: not drawn on a page.
    let settings = 2 + usize::from(formatter.region().is_some());
    let on_page: Vec<bool> = (0..drawn.strings.len()).map(|i| i >= settings).collect();
    let missing_glyphs = missing_glyphs(&fonts, &drawn.strings, &on_page);

    let world =
        RenderWorld::new(drawn.source, inputs(&drawn.strings), fonts, assets, moment.today).with_source_pdf(source);
    let document: PagedDocument = typst::compile(&world).output.map_err(|errors| {
        // The source is ours, so what fails is an image: the signature, else a page.
        let at = errors.first().and_then(|error| world.range(error.span));
        at.and_then(|at| {
            drawn
                .signatures
                .iter()
                .find(|(range, _)| range.start <= at.start && at.end <= range.end)
        })
        .map_or(RenderError::new(ErrorKind::Source), |&(_, index)| {
            item_error(ErrorKind::Image, index)
        })
    })?;
    let overflow = overflow(&document, &items)?;
    Ok((
        LaidOut {
            document,
            overflow,
            missing_glyphs,
            version,
            moment,
        },
        request.output,
    ))
}

/// Draws the source's pages with the request's items over them (R20, R27).
///
/// The PDF is untagged, because a tagged one hides the source's running headers and footers from
/// some readers, and 2.0 when the source is, because an older PDF cannot embed its pages.
pub fn render_form(request: FormRequest) -> Result<FormOutput, RenderError> {
    let (laid_out, output) = lay_out(request)?;
    let document = &laid_out.document;
    let page_count = u32::try_from(document.pages().len()).unwrap_or(u32::MAX);
    let (pdf, numbers, dpi) = match output {
        OutputKind::Pdf { viewer_pages, dpi } => {
            let mut options = laid_out.moment.pdf_options();
            options.tagged = false;
            if laid_out.version == PdfVersion::Pdf20 {
                options.standards = typst_pdf::PdfStandards::new(&[typst_pdf::PdfStandard::V_2_0])
                    .map_err(|_| RenderError::new(ErrorKind::Trap))?;
            }
            // Every text laid out, so what the export refuses is a page of the source.
            let pdf = typst_pdf::pdf(document, &options).map_err(|_| RenderError::new(ErrorKind::Source))?;
            if readback::is_active(&pdf) {
                return Err(RenderError::new(ErrorKind::Active));
            }
            (Some(pdf), viewer_page_numbers(viewer_pages, page_count), dpi)
        }
        OutputKind::Preview { pages, dpi } => (None, preview_page_numbers(pages, page_count), dpi),
    };
    Ok(FormOutput {
        pdf,
        page_count,
        pages: rasterize(document, &numbers, dpi)?,
        overflow: laid_out.overflow,
        missing_glyphs: laid_out.missing_glyphs,
    })
}
