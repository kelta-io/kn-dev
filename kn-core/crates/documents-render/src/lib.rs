//! kn's document renderer (kn-dev spec p6/12 C17-C20): a guest of the wasm sandbox that
//! implements the world `kn:render/renderer@1.4.0` (kn-protocol `wit/kn-render/`) on Typst.
//!
//! One call renders one template for one record's values: the template's block tree is compiled
//! to Typst source (`compile`, with every text and value passed as a Typst input, never as
//! source), formatted by locale with ICU4X's compiled CLDR data (`format`), laid out by Typst in a
//! world with no file system, network, package or clock (`world`), and written as a PDF and PNG
//! page images. The other two exports are for official PDF forms (spec p6/17, `forms`): one places
//! values over the pages of an uploaded PDF, one lists its pages and fields. The world imports nothing at all: kn-core instantiates it through an empty linker,
//! so the render is a pure function of its request.
//!
//! The crate builds for `wasm32-unknown-unknown` as the component's core module; `host/` makes it
//! a component and checks it lists no import. It also builds natively, for its tests.

#[cfg(target_arch = "wasm32")]
#[allow(
    unsafe_code,
    missing_docs,
    unreachable_pub,
    clippy::all,
    reason = "wit-bindgen's output: the canonical ABI's raw pointers"
)]
mod bindings {
    wit_bindgen::generate!({ world: "renderer", path: "wit" });
}

#[cfg(target_arch = "wasm32")]
mod guest;

pub mod compile;
pub mod condition;
pub mod extent;
pub mod format;
pub mod forms;
pub mod report;
mod rich;
pub mod template;
pub mod values;
pub mod world;

use std::collections::BTreeMap;

use typst::WorldExt;
use typst::foundations::{Array, Datetime, Dict, IntoValue, Smart, Str};
use typst::text::Font;
use typst_layout::PagedDocument;

use crate::compile::{CompileError, compile};
use crate::format::{Formatter, parse_datetime};
use crate::template::Template;
use crate::values::Values;
use crate::world::RenderWorld;

/// The most pixels a rasterized page has (C21): the dpi is lowered to fit.
pub const MAX_PAGE_PIXELS: f64 = 16_000_000.0;

/// The most pages a PDF render rasterizes for the viewer.
pub const MAX_VIEWER_PAGES: u32 = 100;

/// The most pages a preview rasterizes.
pub const MAX_PREVIEW_PAGES: usize = 10;

/// A font of the request.
#[derive(Clone, Debug)]
pub struct FontFile {
    /// `noto-sans`, `noto-serif`, `noto-sans-mono` or `arimo`.
    pub family: String,
    /// TrueType or OpenType bytes.
    pub data: Vec<u8>,
}

/// An asset of the request.
#[derive(Clone, Debug)]
pub struct Asset {
    /// The `document-assets` key.
    pub key: String,
    /// `image/png` or `image/jpeg`.
    pub media_type: String,
    /// The image's bytes.
    pub data: Vec<u8>,
}

/// What a render makes.
#[derive(Clone, Debug)]
pub enum OutputKind {
    /// The PDF and the first `viewer_pages` pages as images.
    Pdf {
        /// 0 to 100.
        viewer_pages: u32,
        /// 48 to 200.
        dpi: u32,
    },
    /// Page images and each field's text, no PDF.
    Preview {
        /// 1-based; at most 10.
        pages: Vec<u32>,
        /// 48 to 200.
        dpi: u32,
    },
}

/// One render's request: the WIT's `request`.
#[derive(Clone, Debug)]
pub struct Request {
    /// The template item, a JSON text.
    pub template: String,
    /// The values, a JSON text.
    pub values: String,
    /// The template's fonts.
    pub fonts: Vec<FontFile>,
    /// The template's assets.
    pub assets: Vec<Asset>,
    /// `^[a-z]{2,3}(_[A-Z]{2})?$`.
    pub locale: String,
    /// The IANA zone, for display only.
    pub time_zone: String,
    /// The generation time, a local date-time with its offset.
    pub now: String,
    /// What to make.
    pub output: OutputKind,
}

/// A page image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageImage {
    /// 1-based.
    pub number: u32,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// PNG bytes.
    pub png: Vec<u8>,
}

/// One render's output: the WIT's `output`.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// The PDF; none for a preview.
    pub pdf: Option<Vec<u8>>,
    /// The number of pages.
    pub page_count: u32,
    /// The page images.
    pub pages: Vec<PageImage>,
    /// Preview: each field inline's text by its pointer. PDF: the `fileName` inlines' texts.
    pub values: Vec<(String, String)>,
    /// Characters no font of the request can draw.
    pub missing_glyphs: u32,
    /// Each node whose ink leaves its cell, its margin or its page, by its pointer: a document's
    /// blocks and cells of a grid (kn-dev spec p6/18 R3), every node of a form's layout (R16).
    pub overflows: BTreeMap<String, extent::Reason>,
    /// The answer boxes of a form's layout, in its order.
    pub boxes: Vec<extent::AnswerBox>,
}

/// Why a render failed: the WIT's closed `error-kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The template or its layout.
    Layout,
    /// The fonts.
    Font,
    /// An image.
    Image,
    /// The guest itself.
    Trap,
    /// A form's source PDF is damaged, needs a password, has no page or has optional content.
    Source,
    /// The finished form PDF, read back, holds active content (spec p6/17 R20).
    Active,
}

/// A failed render: a kind and the node's pointer, never a text (C18: a Typst diagnostic can
/// quote input values).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderError {
    /// Why.
    pub kind: ErrorKind,
    /// The template node's JSON pointer, when there is one.
    pub pointer: Option<String>,
}

impl RenderError {
    fn new(kind: ErrorKind) -> Self {
        Self { kind, pointer: None }
    }

    fn at(kind: ErrorKind, pointer: String) -> Self {
        Self {
            kind,
            pointer: Some(pointer),
        }
    }
}

/// Renders `request`.
pub fn render(request: Request) -> Result<Output, RenderError> {
    let template: Template =
        serde_json::from_str(&request.template).map_err(|_| RenderError::new(ErrorKind::Layout))?;
    let values: Values = serde_json::from_str(&request.values).map_err(|_| RenderError::new(ErrorKind::Layout))?;
    drop(request.template);
    drop(request.values);

    let fonts = load_fonts(request.fonts)?;
    let moment = Moment::new(&request.now)?;
    let formatter = Formatter::new(&request.locale);
    let compiled = compile(&template, &values, &formatter, &request.now)
        .map_err(|CompileError { pointer }| RenderError::at(ErrorKind::Layout, pointer))?;
    drop(values);

    let missing_glyphs = missing_glyphs(&fonts, &compiled.strings, &compiled.drawn);
    let inputs = inputs(&compiled.strings);
    let assets: BTreeMap<String, Vec<u8>> = request.assets.into_iter().map(|a| (a.key, a.data)).collect();
    let images = compiled.images;
    let spans = compiled.spans;
    let marks = compiled.marks;
    let margins = compile::margins(&template);
    let world = RenderWorld::new(compiled.source, inputs, fonts, assets, moment.today);

    let document: PagedDocument = typst::compile(&world).output.map_err(|errors| {
        let pointer = errors
            .first()
            .and_then(|error| world.range(error.span))
            .and_then(|range| {
                spans
                    .iter()
                    .filter(|(span, _)| span.start <= range.start && range.end <= span.end)
                    .min_by_key(|(span, _)| span.len())
                    .map(|(_, pointer)| pointer.clone())
            });
        let kind = match &pointer {
            Some(pointer) if images.contains(pointer) => ErrorKind::Image,
            _ => ErrorKind::Layout,
        };
        RenderError { kind, pointer }
    })?;
    let extent::Found { overflows, boxes } = extent::check(&document, &marks, margins);
    let document = extent::strip(document, &marks);
    let page_count = u32::try_from(document.pages().len()).unwrap_or(u32::MAX);

    match request.output {
        OutputKind::Pdf { viewer_pages, dpi } => {
            let pdf =
                typst_pdf::pdf(&document, &moment.pdf_options()).map_err(|_| RenderError::new(ErrorKind::Layout))?;
            let pages = rasterize(&document, &viewer_page_numbers(viewer_pages, page_count), dpi)?;
            Ok(Output {
                pdf: Some(pdf),
                page_count,
                pages,
                values: compiled.file_name,
                missing_glyphs,
                overflows,
                boxes,
            })
        }
        OutputKind::Preview { pages, dpi } => {
            let pages = rasterize(&document, &preview_page_numbers(pages, page_count), dpi)?;
            Ok(Output {
                pdf: None,
                page_count,
                pages,
                values: compiled.placed,
                missing_glyphs,
                overflows,
                boxes,
            })
        }
    }
}

/// The request's fonts. A file with no font in it, or no file at all, is a `font` error.
fn load_fonts(files: Vec<FontFile>) -> Result<Vec<Font>, RenderError> {
    let mut fonts = Vec::new();
    for file in files {
        let before = fonts.len();
        fonts.extend(Font::iter(typst::foundations::Bytes::new(file.data)));
        if fonts.len() == before {
            return Err(RenderError::new(ErrorKind::Font));
        }
    }
    if fonts.is_empty() {
        return Err(RenderError::new(ErrorKind::Font));
    }
    Ok(fonts)
}

/// `sys.inputs`: every text of a render, which the generated source reads as `s.at(i)` (C19).
fn inputs(strings: &[String]) -> Dict {
    let mut inputs = Dict::new();
    inputs.insert(
        Str::from("s"),
        strings
            .iter()
            .map(|s| Str::from(s.as_str()).into_value())
            .collect::<Array>()
            .into_value(),
    );
    inputs
}

/// The request's `now`, for Typst and the PDF.
struct Moment {
    today: Datetime,
    timestamp: Option<typst_pdf::Timestamp>,
}

impl Moment {
    fn new(now: &str) -> Result<Self, RenderError> {
        let (date, time, offset) = parse_datetime(now).ok_or_else(|| RenderError::new(ErrorKind::Layout))?;
        let (year, month, day) = (date.year().extended_year(), date.month().ordinal, date.day_of_month().0);
        let today = Datetime::from_ymd(year, month, day).ok_or_else(|| RenderError::new(ErrorKind::Layout))?;
        let timestamp = Datetime::from_ymd_hms(
            year,
            month,
            day,
            time.hour.number(),
            time.minute.number(),
            time.second.number(),
        )
        .and_then(|datetime| typst_pdf::Timestamp::new_local(datetime, offset));
        Ok(Self { today, timestamp })
    }

    fn pdf_options(&self) -> typst_pdf::PdfOptions {
        typst_pdf::PdfOptions {
            ident: Smart::Auto,
            creator: Smart::Custom(Some(format!("kn documents-render {}", env!("CARGO_PKG_VERSION")))),
            timestamp: self.timestamp,
            ..typst_pdf::PdfOptions::default()
        }
    }
}

/// The pages a PDF render rasterizes for the viewer.
fn viewer_page_numbers(viewer_pages: u32, page_count: u32) -> Vec<u32> {
    (1..=viewer_pages.min(MAX_VIEWER_PAGES).min(page_count)).collect()
}

/// The pages a preview rasterizes: those asked for that exist.
fn preview_page_numbers(pages: Vec<u32>, page_count: u32) -> Vec<u32> {
    pages
        .into_iter()
        .filter(|n| (1..=page_count).contains(n))
        .take(MAX_PREVIEW_PAGES)
        .collect()
}

/// The pages `numbers` as PNG images at `dpi` (48 to 200), lowered per page so a page stays
/// within [`MAX_PAGE_PIXELS`].
fn rasterize(document: &PagedDocument, numbers: &[u32], dpi: u32) -> Result<Vec<PageImage>, RenderError> {
    let dpi = f64::from(dpi.clamp(48, 200));
    let mut images = Vec::with_capacity(numbers.len());
    for &number in numbers {
        let Some(page) = document.pages().get(number as usize - 1) else {
            continue;
        };
        let size = page.frame.size();
        let area_pt = size.x.to_pt().max(1.0) * size.y.to_pt().max(1.0);
        let pixel_per_pt = (dpi / 72.0).min((MAX_PAGE_PIXELS / area_pt).sqrt());
        let pixmap = typst_render::render(
            page,
            &typst_render::RenderOptions {
                pixel_per_pt: typst::utils::Scalar::new(pixel_per_pt),
                render_bleed: false,
            },
        );
        let png = pixmap.encode_png().map_err(|_| RenderError::new(ErrorKind::Image))?;
        images.push(PageImage {
            number,
            width: pixmap.width(),
            height: pixmap.height(),
            png,
        });
    }
    Ok(images)
}

/// The characters of the drawn strings that no font of the request can draw (C20, R3): drawn as
/// the missing glyph, and counted.
fn missing_glyphs(fonts: &[Font], strings: &[String], drawn: &[bool]) -> u32 {
    let mut count: u32 = 0;
    for (text, drawn) in strings.iter().zip(drawn) {
        if !drawn {
            continue;
        }
        for c in text.chars() {
            if c.is_whitespace()
                || c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{feff}')
            {
                continue;
            }
            if !fonts.iter().any(|font| font.info().coverage.contains(u32::from(c))) {
                count = count.saturating_add(1);
            }
        }
    }
    count
}

#[cfg(test)]
mod tests;
