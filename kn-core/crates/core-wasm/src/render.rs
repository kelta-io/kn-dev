//! Renders (kn-dev spec p6/12 C18, C21): the sandbox's second entry point, beside
//! [`Sandbox::run`]. A render guest is first-party code of the world `kn:render/renderer`
//! (kn-protocol `wit/kn-render/`): four exports and **no import**. [`Sandbox::render`] makes a
//! document from a template; [`Sandbox::render_form`] places items over an official PDF's pages,
//! [`Sandbox::inspect`] lists a PDF's pages and form fields (spec p6/17 R27) and
//! [`Sandbox::render_report`] sets a report's pages (spec p11/05 R3). All four run the same way:
//!
//! - **An empty linker.** [`Sandbox::compile_renderer`] links a renderer through a `Linker` that
//!   holds nothing, so `instantiate_pre` fails on any import, and refuses a component whose type
//!   lists one. [`check`] proves the same without compiling, at startup.
//! - **Its own slots, threads and memory.** The pool has `KN_RENDER_SLOTS + KN_PREVIEW_SLOTS`
//!   instances beside the write hooks' `KN_WASM_POOL_SLOTS`, and renders run on their own runtime.
//!   A render takes its whole memory from `KN_RENDER_MEMORY_MIB` at admission, never mid-call. It
//!   never draws on the write shares, the fuel buckets or `KN_WASM_MEMORY_MIB`.
//! - **Fair.** One tenant holds at most half of a kind's slots, and its setting lowers that.
//! - **Abort on drop.** Dropping a render's future aborts its guest task; the guest yields at
//!   every epoch tick, so the slot and the memory come back within a tick.
//! - **Limits it cannot move.** Fuel, the memory cap, the deadline, the input and output bytes,
//!   each clamped by [`crate::caps`]' `RENDER_*`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use uuid::Uuid;
use wasmparser::{ComponentTypeRef, Parser, Payload, TypeBounds, Validator};
use wasmtime::component::{Component, ComponentExportIndex, ComponentType, InstancePre, Lift, Linker, Lower};
use wasmtime::{ResourceLimiter, Store, Trap, UpdateDeadline};

use crate::caps;
use crate::check::{Checked, Refusal};
use crate::compile::{Digest, sha256};
use crate::engine::Sandbox;
use crate::state::Ticks;

#[cfg(test)]
mod tests;

/// The export [`Sandbox::render`] calls.
pub const EXPORT: &str = "render";
/// The export [`Sandbox::render_form`] calls.
pub const EXPORT_FORM: &str = "render-form";
/// The export [`Sandbox::render_report`] calls.
pub const EXPORT_REPORT: &str = "render-report";
/// The export [`Sandbox::inspect`] calls.
pub const EXPORT_INSPECT: &str = "inspect";

// ----- The world's types (kn-protocol `wit/kn-render/render.wit`) -----

/// `font`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct Font {
    /// The family the template names.
    pub family: String,
    /// The font file.
    pub data: Vec<u8>,
}

/// `asset`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct Asset {
    /// The asset's key: `/assets/<key>` in the guest.
    pub key: String,
    /// Its media type.
    #[component(name = "media-type")]
    pub media_type: String,
    /// Its bytes.
    pub data: Vec<u8>,
}

/// `pdf-options`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct PdfOptions {
    /// Page images to rasterize with the PDF.
    #[component(name = "viewer-pages")]
    pub viewer_pages: u32,
    /// Their resolution.
    pub dpi: u32,
}

/// `preview-options`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct PreviewOptions {
    /// The pages to rasterize, from 1.
    pub pages: Vec<u32>,
    /// Their resolution.
    pub dpi: u32,
}

/// `output-kind`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(variant)]
pub enum OutputKind {
    /// A PDF.
    #[component(name = "pdf")]
    Pdf(PdfOptions),
    /// Page images only.
    #[component(name = "preview")]
    Preview(PreviewOptions),
}

impl OutputKind {
    /// The bytes the page numbers of a preview carry.
    fn bytes(&self) -> usize {
        match self {
            Self::Pdf(_) => 0,
            Self::Preview(options) => options.pages.len() * 4,
        }
    }
}

/// `request`: everything a render reads.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct Request {
    /// The template, JSON.
    pub template: String,
    /// The values, JSON.
    pub values: String,
    /// The fonts the template uses.
    pub fonts: Vec<Font>,
    /// The assets the template uses.
    pub assets: Vec<Asset>,
    /// A BCP 47 locale.
    pub locale: String,
    /// An IANA time zone.
    #[component(name = "time-zone")]
    pub time_zone: String,
    /// The render's instant, a local date-time with its offset.
    pub now: String,
    /// What to make.
    pub output: OutputKind,
}

impl Request {
    /// The bytes a request carries: what `wasm.render.max-input-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let assets: usize = self
            .assets
            .iter()
            .map(|a| a.key.len() + a.media_type.len() + a.data.len())
            .sum();
        self.template.len()
            + self.values.len()
            + font_bytes(&self.fonts)
            + assets
            + self.locale.len()
            + self.time_zone.len()
            + self.now.len()
            + self.output.bytes()
    }
}

/// The bytes a request's fonts carry.
fn font_bytes(fonts: &[Font]) -> usize {
    fonts.iter().map(|f| f.family.len() + f.data.len()).sum()
}

/// `form-request`: everything a form render reads.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct FormRequest {
    /// The official PDF.
    pub source: Vec<u8>,
    /// What to place over its pages, JSON (`schemas/documents/form-render.v1.schema.json`).
    pub items: String,
    /// The drawn signature, a PNG.
    pub signature: Option<Vec<u8>>,
    /// Noto Sans.
    pub fonts: Vec<Font>,
    /// The document's locale.
    pub locale: String,
    /// The render's instant, a local date-time with its offset.
    pub now: String,
    /// The PDF's title.
    pub title: String,
    /// What to make.
    pub output: OutputKind,
}

impl FormRequest {
    /// The bytes a request carries: what `wasm.render.max-input-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.source.len()
            + self.items.len()
            + self.signature.as_ref().map_or(0, Vec::len)
            + font_bytes(&self.fonts)
            + self.locale.len()
            + self.now.len()
            + self.title.len()
            + self.output.bytes()
    }
}

/// `report-request`: what stands on a report's pages.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lower)]
#[component(record)]
pub struct ReportRequest {
    /// The pages, JSON (`schemas/documents/report-render.v1.schema.json`).
    pub report: String,
    /// Noto Sans.
    pub fonts: Vec<Font>,
    /// The time it is made, a local date-time with its offset.
    pub now: String,
    /// What to make.
    pub output: OutputKind,
}

impl ReportRequest {
    /// The bytes a request carries: what `wasm.render.max-input-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.report.len() + font_bytes(&self.fonts) + self.now.len() + self.output.bytes()
    }
}

/// `page`: one rasterized page.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct Page {
    /// Its number, from 1.
    pub number: u32,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// The PNG.
    pub png: Vec<u8>,
}

/// `placed-value`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct PlacedValue {
    /// The node's JSON pointer.
    pub pointer: String,
    /// The text placed.
    pub text: String,
}

/// `warning-code`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(enum)]
#[repr(u8)]
pub enum WarningCode {
    /// Text the fonts cannot draw.
    #[component(name = "missing-glyphs")]
    MissingGlyphs,
    /// Blocks and cells of a grid that leave their cell or page (kn-dev spec p6/18 R3).
    #[component(name = "cell-overflow")]
    CellOverflow,
}

/// `warning`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct Warning {
    /// What.
    pub code: WarningCode,
    /// How often.
    pub count: u32,
}

/// `output`.
#[derive(Clone, Debug, PartialEq, ComponentType, Lift)]
#[component(record)]
pub struct Output {
    /// The PDF, for a `pdf` request.
    pub pdf: Option<Vec<u8>>,
    /// The document's pages.
    #[component(name = "page-count")]
    pub page_count: u32,
    /// The rasterized pages.
    pub pages: Vec<Page>,
    /// The placed values.
    pub values: Vec<PlacedValue>,
    /// The warnings.
    pub warnings: Vec<Warning>,
    /// The answer boxes of a form's layout, in its order (kn-dev spec p6/18 R14).
    pub boxes: Vec<AnswerBox>,
    /// Each node that leaves its cell, its margin or its page (R3, R16).
    pub overflows: Vec<NodeOverflow>,
}

/// `answer-box`: where one stands, in points from its page's top left.
#[derive(Clone, Debug, PartialEq, ComponentType, Lift)]
#[component(record)]
pub struct AnswerBox {
    /// The node's JSON pointer.
    pub pointer: String,
    /// 1-based.
    pub page: u32,
    /// From the left edge.
    pub x: f64,
    /// From the top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// `overflow-reason`: what a node leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(enum)]
#[repr(u8)]
pub enum OverflowReason {
    /// Its cell, or the sides of its column.
    #[component(name = "cell")]
    Cell,
    /// Its part of the page: a header its margin, the body the margins.
    #[component(name = "margin")]
    Margin,
    /// The page.
    #[component(name = "page")]
    Page,
}

impl OverflowReason {
    /// Its name, as an answer's `meta.reason`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cell => "cell",
            Self::Margin => "margin",
            Self::Page => "page",
        }
    }
}

/// `node-overflow`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct NodeOverflow {
    /// The node's JSON pointer.
    pub pointer: String,
    /// What it leaves.
    pub reason: OverflowReason,
}

impl Output {
    /// The bytes an output carries: what `wasm.render.max-output-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let values: usize = self.values.iter().map(|v| v.pointer.len() + v.text.len()).sum();
        self.pdf.as_ref().map_or(0, Vec::len) + page_bytes(&self.pages) + values + self.warnings.len() * 8
    }
}

/// The bytes an output's page images carry.
fn page_bytes(pages: &[Page]) -> usize {
    pages.iter().map(|p| 12 + p.png.len()).sum()
}

/// `form-output`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct FormOutput {
    /// The PDF, for a `pdf` request.
    pub pdf: Option<Vec<u8>>,
    /// The source's pages.
    #[component(name = "page-count")]
    pub page_count: u32,
    /// The rasterized pages.
    pub pages: Vec<Page>,
    /// The names of the fields whose text does not fit its box, each once.
    pub overflow: Vec<String>,
    /// The warnings.
    pub warnings: Vec<Warning>,
}

impl FormOutput {
    /// The bytes an output carries: what `wasm.render.max-output-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let overflow: usize = self.overflow.iter().map(String::len).sum();
        self.pdf.as_ref().map_or(0, Vec::len) + page_bytes(&self.pages) + overflow + self.warnings.len() * 8
    }
}

/// `report-output`.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct ReportOutput {
    /// The PDF, for a `pdf` request.
    pub pdf: Option<Vec<u8>>,
    /// The report's pages.
    #[component(name = "page-count")]
    pub page_count: u32,
    /// The rasterized pages.
    pub pages: Vec<Page>,
    /// The warnings.
    pub warnings: Vec<Warning>,
}

impl ReportOutput {
    /// The bytes an output carries: what `wasm.render.max-output-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.pdf.as_ref().map_or(0, Vec::len) + page_bytes(&self.pages) + self.warnings.len() * 8
    }
}

/// `page-size`: PDF points, as the page is displayed.
#[derive(Clone, Copy, Debug, PartialEq, ComponentType, Lift)]
#[component(record)]
pub struct PageSize {
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// `pdf-field-kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(enum)]
#[repr(u8)]
pub enum PdfFieldKind {
    /// Text.
    #[component(name = "text")]
    Text,
    /// A checkbox.
    #[component(name = "checkbox")]
    Checkbox,
    /// A radio group: one field, a widget per choice.
    #[component(name = "radio")]
    Radio,
    /// A list or a combo box.
    #[component(name = "choice")]
    Choice,
    /// A signature field.
    #[component(name = "signature")]
    Signature,
    /// Anything else, a push button included.
    #[component(name = "other")]
    Other,
}

/// `widget-border`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(enum)]
#[repr(u8)]
pub enum WidgetBorder {
    /// The widget draws none.
    #[component(name = "none")]
    None,
    /// A frame.
    #[component(name = "box")]
    Box,
    /// A frame with a cell per character.
    #[component(name = "comb")]
    Comb,
}

/// `widget`: one box of a PDF field, in points from the page's top left as it is displayed.
#[derive(Clone, Debug, PartialEq, ComponentType, Lift)]
#[component(record)]
pub struct Widget {
    /// Its page, from 1; none when no page holds it.
    pub page: Option<u32>,
    /// From the page's left.
    pub x: f64,
    /// From the page's top.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// A checkbox's or radio's value when it is on.
    #[component(name = "on-value")]
    pub on_value: Option<String>,
    /// The border it draws.
    pub border: WidgetBorder,
}

/// `pdf-field`.
#[derive(Clone, Debug, PartialEq, ComponentType, Lift)]
#[component(record)]
pub struct PdfField {
    /// Its full name.
    pub name: String,
    /// Its tooltip.
    pub label: Option<String>,
    /// What it takes.
    pub kind: PdfFieldKind,
    /// The most characters it takes.
    #[component(name = "max-length")]
    pub max_length: Option<u32>,
    /// It must be filled.
    pub required: bool,
    /// It may not be changed.
    #[component(name = "read-only")]
    pub read_only: bool,
    /// Its text has more than one line.
    pub multiline: bool,
    /// A `choice` field's options.
    pub options: Vec<String>,
    /// Its boxes.
    pub widgets: Vec<Widget>,
}

/// `inspection`: a PDF's pages and form fields.
#[derive(Clone, Debug, PartialEq, ComponentType, Lift)]
#[component(record)]
pub struct Inspection {
    /// Every page, in order.
    pub pages: Vec<PageSize>,
    /// At most 2000, in the PDF's order.
    pub fields: Vec<PdfField>,
}

impl Inspection {
    /// The bytes an inspection carries: what `wasm.render.max-output-bytes` bounds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let fields: usize = self
            .fields
            .iter()
            .map(|f| {
                let options: usize = f.options.iter().map(String::len).sum();
                let widgets: usize = f
                    .widgets
                    .iter()
                    .map(|w| 40 + w.on_value.as_ref().map_or(0, String::len))
                    .sum();
                12 + f.name.len() + f.label.as_ref().map_or(0, String::len) + options + widgets
            })
            .sum();
        self.pages.len() * 16 + fields
    }
}

/// `error-kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(enum)]
#[repr(u8)]
pub enum ErrorKind {
    /// The template could not be laid out.
    #[component(name = "layout")]
    Layout,
    /// A font is missing or unreadable.
    #[component(name = "font")]
    Font,
    /// An image could not be decoded.
    #[component(name = "image")]
    Image,
    /// The guest failed.
    #[component(name = "trap")]
    Trap,
    /// A form's source PDF is damaged, needs a password, has no page or has layers.
    #[component(name = "source")]
    Source,
    /// The finished form PDF holds active content.
    #[component(name = "active")]
    Active,
}

// ----- The exports -----

/// One export of the world: its input, its output and what the limits count of each. Implemented
/// for [`Request`], [`FormRequest`], [`ReportRequest`] and, for `inspect`, the PDF's bytes.
trait Export: ComponentType + Lower + Send + Sync + 'static {
    type Output: ComponentType + Lift + Send + Sync + 'static;

    fn index(renderer: &Renderer) -> &ComponentExportIndex;
    fn input_bytes(&self) -> usize;
    fn output_bytes(output: &Self::Output) -> usize;
}

impl Export for Request {
    type Output = Output;

    fn index(renderer: &Renderer) -> &ComponentExportIndex {
        &renderer.render
    }

    fn input_bytes(&self) -> usize {
        self.bytes()
    }

    fn output_bytes(output: &Output) -> usize {
        output.bytes()
    }
}

impl Export for FormRequest {
    type Output = FormOutput;

    fn index(renderer: &Renderer) -> &ComponentExportIndex {
        &renderer.render_form
    }

    fn input_bytes(&self) -> usize {
        self.bytes()
    }

    fn output_bytes(output: &FormOutput) -> usize {
        output.bytes()
    }
}

impl Export for ReportRequest {
    type Output = ReportOutput;

    fn index(renderer: &Renderer) -> &ComponentExportIndex {
        &renderer.render_report
    }

    fn input_bytes(&self) -> usize {
        self.bytes()
    }

    fn output_bytes(output: &ReportOutput) -> usize {
        output.bytes()
    }
}

impl Export for Vec<u8> {
    type Output = Inspection;

    fn index(renderer: &Renderer) -> &ComponentExportIndex {
        &renderer.inspect
    }

    fn input_bytes(&self) -> usize {
        self.len()
    }

    fn output_bytes(output: &Inspection) -> usize {
        output.bytes()
    }
}

/// `render-error`: closed, with no text.
#[derive(Clone, Debug, PartialEq, Eq, ComponentType, Lift)]
#[component(record)]
pub struct RenderError {
    /// What.
    pub kind: ErrorKind,
    /// The node, a JSON pointer.
    pub pointer: Option<String>,
}

// ----- Limits -----

/// The per-render settings (`wasm.render.*`), as the settings service resolved them for the
/// tenant. The defaults are the seeded ones (spec p6/12 C39).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderSettings {
    /// `wasm.render.fuel`.
    pub fuel: u64,
    /// `wasm.render.memory-mib`.
    pub memory_mib: u64,
    /// `wasm.render.deadline-ms`.
    pub deadline_ms: u64,
    /// `wasm.render.max-input-bytes`.
    pub max_input_bytes: u64,
    /// `wasm.render.max-output-bytes`.
    pub max_output_bytes: u64,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            fuel: 80_000_000_000,
            memory_mib: 384,
            deadline_ms: 10_000,
            max_input_bytes: 16_777_216,
            max_output_bytes: 33_554_432,
        }
    }
}

/// One render's effective limits: each setting clamped by its `caps::RENDER_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderLimits {
    /// Fuel.
    pub fuel: u64,
    /// The most linear memory, in bytes; also what admission takes from `KN_RENDER_MEMORY_MIB`.
    pub memory_bytes: usize,
    /// The wall-clock deadline.
    pub deadline: Duration,
    /// The request's bytes.
    pub input_bytes: usize,
    /// The output's bytes.
    pub output_bytes: usize,
}

impl RenderLimits {
    /// The settings, each clamped by its hard cap and floor.
    #[must_use]
    pub fn effective(settings: &RenderSettings) -> Self {
        let clamp = |value: u64, (min, max): (u64, u64)| value.clamp(min, max);
        let memory_mib = clamp(settings.memory_mib, caps::RENDER_MEMORY_MIB);
        Self {
            fuel: clamp(settings.fuel, caps::RENDER_FUEL),
            memory_bytes: usize::try_from(memory_mib << 20).unwrap_or(caps::SLOT_MEMORY_BYTES),
            deadline: Duration::from_millis(clamp(settings.deadline_ms, caps::RENDER_DEADLINE_MS)),
            input_bytes: usize::try_from(clamp(settings.max_input_bytes, caps::RENDER_INPUT_BYTES))
                .unwrap_or(usize::MAX),
            output_bytes: usize::try_from(clamp(settings.max_output_bytes, caps::RENDER_OUTPUT_BYTES))
                .unwrap_or(usize::MAX),
        }
    }
}

/// A generation or a preview: each kind has its own slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderKind {
    /// A stored document (`KN_RENDER_SLOTS`).
    Generate,
    /// A preview (`KN_PREVIEW_SLOTS`).
    Preview,
}

/// One tenant's share of a kind's slots (`documents.render.max-concurrent-per-tenant` or
/// `documents.preview.max-concurrent-per-tenant`, `documents.render.slot-wait-ms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderShare {
    /// Whose share.
    pub tenant: Uuid,
    /// Renders of this kind at once.
    pub max_concurrent: u64,
    /// How long a render waits for its slot and its memory.
    pub slot_wait_ms: u64,
}

impl RenderShare {
    /// The tenant's concurrent renders of a kind with `slots`: the setting, and at most half of
    /// the slots rounded up, so one tenant never holds every slot.
    #[must_use]
    pub fn concurrency(&self, slots: u32) -> u32 {
        let half = slots.div_ceil(2).max(1);
        u32::try_from(self.max_concurrent).unwrap_or(u32::MAX).clamp(1, half)
    }

    fn slot_wait(&self) -> Duration {
        Duration::from_millis(self.slot_wait_ms.min(caps::RENDER_SLOT_WAIT_MS))
    }
}

/// One render's input. `R` is what the export reads: a [`Request`], a [`FormRequest`], or the PDF's
/// bytes for [`Sandbox::inspect`].
pub struct RenderCall<R = Request> {
    /// A generation or a preview.
    pub kind: RenderKind,
    /// The request.
    pub request: R,
    /// The render's effective limits.
    pub limits: RenderLimits,
    /// The tenant's share.
    pub share: RenderShare,
}

/// Why a render gave no output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderFailure {
    /// No slot or memory within the slot wait (`DOCUMENT_RENDER_BUSY`).
    Busy,
    /// The request is over `max-input-bytes`; it did not start.
    InputTooLarge,
    /// The output is over `max-output-bytes`.
    OutputTooLarge,
    /// Out of fuel.
    Fuel,
    /// Past the memory cap.
    Memory,
    /// Past the deadline.
    Deadline,
    /// The guest's stack overflowed.
    Stack,
    /// Any other trap, or a guest that broke the protocol.
    Trap,
    /// The guest's own closed error.
    Guest(RenderError),
}

impl RenderFailure {
    /// The metric label `outcome`.
    #[must_use]
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::InputTooLarge => "input-too-large",
            Self::OutputTooLarge => "output-too-large",
            Self::Fuel => "fuel",
            Self::Memory => "memory",
            Self::Deadline => "deadline",
            Self::Stack => "stack",
            Self::Trap => "trap",
            Self::Guest(_) => "guest-error",
        }
    }
}

/// What one render did. `T` is what the export answers: an [`Output`], a [`FormOutput`] or an
/// [`Inspection`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderReport<T = Output> {
    /// The output, or why there is none.
    pub outcome: Result<T, RenderFailure>,
    /// Fuel burned.
    pub fuel_used: u64,
    /// The most linear memory the guest held.
    pub memory_peak: usize,
    /// The wait for the slot.
    pub slot_wait: Duration,
    /// Wall clock, the wait included.
    pub duration: Duration,
}

// ----- Admission -----

#[derive(Debug, Default)]
struct KindSlots {
    running: u32,
    tenants: HashMap<Uuid, u32>,
}

#[derive(Debug, Default)]
struct Admitted {
    generate: KindSlots,
    preview: KindSlots,
    memory: usize,
}

impl Admitted {
    fn kind(&mut self, kind: RenderKind) -> &mut KindSlots {
        match kind {
            RenderKind::Generate => &mut self.generate,
            RenderKind::Preview => &mut self.preview,
        }
    }
}

/// The render slots of a process and its render memory budget.
pub(crate) struct RenderSlots {
    generate: u32,
    preview: u32,
    memory_limit: usize,
    inner: Mutex<Admitted>,
    changed: Notify,
}

impl RenderSlots {
    pub(crate) fn new(generate: u32, preview: u32, memory_limit: usize) -> Arc<Self> {
        Arc::new(Self {
            generate,
            preview,
            memory_limit,
            inner: Mutex::default(),
            changed: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Admitted> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn slots(&self, kind: RenderKind) -> u32 {
        match kind {
            RenderKind::Generate => self.generate,
            RenderKind::Preview => self.preview,
        }
    }

    /// Renders of `kind` running now.
    pub(crate) fn running(&self, kind: RenderKind) -> u32 {
        self.lock().kind(kind).running
    }

    /// Render memory taken now, in bytes.
    pub(crate) fn memory(&self) -> usize {
        self.lock().memory
    }

    fn try_acquire(self: &Arc<Self>, kind: RenderKind, share: &RenderShare, memory: usize) -> Option<RenderPermit> {
        let slots = self.slots(kind);
        let mut inner = self.lock();
        if inner.memory.saturating_add(memory) > self.memory_limit {
            return None;
        }
        let of_kind = inner.kind(kind);
        if of_kind.running >= slots {
            return None;
        }
        let tenant = of_kind.tenants.entry(share.tenant).or_insert(0);
        if *tenant >= share.concurrency(slots) {
            if *tenant == 0 {
                of_kind.tenants.remove(&share.tenant);
            }
            return None;
        }
        *tenant += 1;
        of_kind.running += 1;
        inner.memory += memory;
        Some(RenderPermit {
            slots: Arc::clone(self),
            kind,
            tenant: share.tenant,
            memory,
        })
    }

    /// Waits, at most the share's slot wait, for a slot of `kind` and `memory` bytes.
    async fn acquire(self: &Arc<Self>, kind: RenderKind, share: &RenderShare, memory: usize) -> Option<RenderPermit> {
        let deadline = tokio::time::Instant::now() + share.slot_wait();
        loop {
            let notified = self.changed.notified();
            if let Some(permit) = self.try_acquire(kind, share, memory) {
                return Some(permit);
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::select! {
                () = notified => {}
                () = tokio::time::sleep_until(deadline) => {}
            }
        }
    }
}

/// A running render's slot and memory. The guest's store drops it last.
pub(crate) struct RenderPermit {
    slots: Arc<RenderSlots>,
    kind: RenderKind,
    tenant: Uuid,
    memory: usize,
}

impl Drop for RenderPermit {
    fn drop(&mut self) {
        {
            let mut inner = self.slots.lock();
            inner.memory = inner.memory.saturating_sub(self.memory);
            let of_kind = inner.kind(self.kind);
            of_kind.running = of_kind.running.saturating_sub(1);
            let idle = of_kind.tenants.get_mut(&self.tenant).is_some_and(|n| {
                *n = n.saturating_sub(1);
                *n == 0
            });
            if idle {
                of_kind.tenants.remove(&self.tenant);
            }
        }
        self.slots.changed.notify_waiters();
    }
}

// ----- The check at startup -----

/// What [`check`] read of a render guest: its static shape against the pool's maxima.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// The code sections' bytes and functions.
    pub checked: Checked,
}

/// Checks a render guest without compiling it: valid, within the pool's per-component maxima
/// (one memory, the tables and their elements, the core instances), and **no import**. The
/// component's own type exports appear as `(type (eq …))` imports in its encoding; they carry no
/// capability and are not counted. A first-party guest has no static code caps.
///
/// # Errors
///
/// The [`Refusal`]: `WASM_COMPONENT_INVALID` or `WASM_IMPORT_NOT_ALLOWED`.
pub fn check(code: &[u8]) -> Result<Shape, Refusal> {
    let checked = crate::check::structure_first_party(code)?;
    if let Err(error) = Validator::new_with_features(crate::check::features()).validate_all(code) {
        return Err(crate::check::refusal(
            crate::check::Code::ComponentInvalid,
            format!("not a valid component: {}", error.message()),
        ));
    }
    let imports = imports(code)?;
    if let Some(name) = imports.first() {
        return Err(crate::check::refusal(
            crate::check::Code::ImportNotAllowed,
            format!("a render guest imports nothing, and this one imports '{name}'"),
        ));
    }
    Ok(Shape { checked })
}

/// The names a component imports at its top level, its type exports' equal-bound types left out.
///
/// # Errors
///
/// `WASM_COMPONENT_INVALID` when the bytes cannot be parsed.
pub fn imports(code: &[u8]) -> Result<Vec<String>, Refusal> {
    let mut names = Vec::new();
    let mut depth = 0u32;
    for payload in Parser::new(0).parse_all(code) {
        let payload = payload.map_err(|e| {
            crate::check::refusal(
                crate::check::Code::ComponentInvalid,
                format!("not WebAssembly: {}", e.message()),
            )
        })?;
        match payload {
            Payload::ModuleSection { .. } | Payload::ComponentSection { .. } => depth += 1,
            Payload::End(_) => depth = depth.saturating_sub(1),
            Payload::ComponentImportSection(reader) if depth == 0 => {
                for import in reader {
                    let import = import.map_err(|e| {
                        crate::check::refusal(
                            crate::check::Code::ComponentInvalid,
                            format!("not a valid component: {}", e.message()),
                        )
                    })?;
                    if !matches!(import.ty, ComponentTypeRef::Type(TypeBounds::Eq(_))) {
                        names.push(import.name.name.chars().take(128).collect());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(names)
}

// ----- The compiled renderer -----

/// One render's store data: the memory cap and the deadline. No WASI, no host: nothing to call.
pub(crate) struct RenderState {
    memory_bytes: usize,
    memory_peak: usize,
    deadline_tick: u64,
    ticks: Arc<Ticks>,
    failure: Option<RenderFailure>,
}

impl ResourceLimiter for RenderState {
    fn memory_growing(&mut self, _current: usize, desired: usize, _maximum: Option<usize>) -> wasmtime::Result<bool> {
        if desired > self.memory_bytes {
            self.failure.get_or_insert(RenderFailure::Memory);
            return Ok(false);
        }
        self.memory_peak = self.memory_peak.max(desired);
        Ok(true)
    }

    fn table_growing(&mut self, _current: usize, desired: usize, _maximum: Option<usize>) -> wasmtime::Result<bool> {
        Ok(desired <= caps::TABLE_ELEMENTS)
    }
}

/// The deadline's end of a render.
#[derive(Debug, thiserror::Error)]
#[error("the render passed its deadline")]
struct PastDeadline;

/// A render guest, compiled and linked through the empty linker once per process.
pub struct Renderer {
    pre: InstancePre<RenderState>,
    render: ComponentExportIndex,
    render_form: ComponentExportIndex,
    render_report: ComponentExportIndex,
    inspect: ComponentExportIndex,
    digest: Digest,
    compiled_bytes: usize,
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer")
            .field("compiled_bytes", &self.compiled_bytes)
            .finish_non_exhaustive()
    }
}

impl Renderer {
    /// The guest's `sha256`.
    #[must_use]
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// The compiled code's size in memory.
    #[must_use]
    pub fn compiled_bytes(&self) -> usize {
        self.compiled_bytes
    }
}

impl Sandbox {
    /// Compiles a render guest on the compile pool and links it through an empty linker. The
    /// compile of a large guest takes long (the document renderer's: about 30 s): a caller compiles
    /// once and in the background (spec p6/12 → Build notes).
    ///
    /// # Errors
    ///
    /// A text naming what is wrong: [`check`]'s refusal, an import, a missing export or an engine
    /// error. Never code bytes.
    pub async fn compile_renderer(self: &Arc<Self>, code: Arc<[u8]>) -> Result<Arc<Renderer>, String> {
        check(&code).map_err(|refusal| refusal.to_string())?;
        let sandbox = Arc::clone(self);
        self.on_compile_pool(move || sandbox.build_renderer(&code))
            .await
            .ok_or_else(|| "the compile pool is gone".to_owned())?
    }

    fn build_renderer(&self, code: &[u8]) -> Result<Arc<Renderer>, String> {
        let failed = |error: wasmtime::Error| format!("the render guest does not compile: {error:#}");
        let component = Component::new(self.engine(), code).map_err(failed)?;
        let imports = component.component_type().imports(self.engine()).count();
        if imports > 0 {
            return Err(format!(
                "a render guest imports nothing, and this one imports {imports}"
            ));
        }
        // Nothing is linked: an import would fail here too.
        let linker = Linker::<RenderState>::new(self.engine());
        let pre = linker
            .instantiate_pre(&component)
            .map_err(|e| format!("the render guest does not link: {e:#}"))?;
        let export = |name: &str| {
            component
                .get_export_index(None, name)
                .ok_or_else(|| format!("the render guest has no export '{name}'"))
        };
        let image = component.image_range();
        Ok(Arc::new(Renderer {
            pre,
            render: export(EXPORT)?,
            render_form: export(EXPORT_FORM)?,
            render_report: export(EXPORT_REPORT)?,
            inspect: export(EXPORT_INSPECT)?,
            digest: sha256(code),
            compiled_bytes: (image.end as usize).saturating_sub(image.start as usize),
        }))
    }

    /// Renders running now of `kind`.
    #[must_use]
    pub fn renders_running(&self, kind: RenderKind) -> u32 {
        self.render_slots.running(kind)
    }

    /// Render memory taken now, in bytes.
    #[must_use]
    pub fn render_memory_in_use(&self) -> usize {
        self.render_slots.memory()
    }

    /// Runs one render. It never fails: a render that gives no output reports why. Dropping the
    /// future aborts the guest, and its slot and memory come back within an epoch tick.
    pub async fn render(self: &Arc<Self>, renderer: &Arc<Renderer>, call: RenderCall) -> RenderReport {
        self.run_export(renderer, call).await
    }

    /// Draws an official PDF's pages with items placed over them (spec p6/17 R20, R27), exactly as
    /// [`Self::render`] runs: the same slots, admission, limits and abort on drop.
    pub async fn render_form(
        self: &Arc<Self>,
        renderer: &Arc<Renderer>,
        call: RenderCall<FormRequest>,
    ) -> RenderReport<FormOutput> {
        self.run_export(renderer, call).await
    }

    /// Sets a report's pages (spec p11/05 R3), exactly as [`Self::render`] runs: the same slots,
    /// admission, limits and abort on drop.
    pub async fn render_report(
        self: &Arc<Self>,
        renderer: &Arc<Renderer>,
        call: RenderCall<ReportRequest>,
    ) -> RenderReport<ReportOutput> {
        self.run_export(renderer, call).await
    }

    /// Lists the pages and form fields of the PDF `call.request` (spec p6/17 R27); it draws
    /// nothing. It runs exactly as [`Self::render`] does.
    pub async fn inspect(
        self: &Arc<Self>,
        renderer: &Arc<Renderer>,
        call: RenderCall<Vec<u8>>,
    ) -> RenderReport<Inspection> {
        self.run_export(renderer, call).await
    }

    async fn run_export<R: Export>(
        self: &Arc<Self>,
        renderer: &Arc<Renderer>,
        call: RenderCall<R>,
    ) -> RenderReport<R::Output> {
        let started = Instant::now();
        let mut report = RenderReport {
            outcome: Err(RenderFailure::InputTooLarge),
            fuel_used: 0,
            memory_peak: 0,
            slot_wait: Duration::ZERO,
            duration: Duration::ZERO,
        };
        if call.request.input_bytes() > call.limits.input_bytes {
            return report;
        }
        let Some(permit) = self
            .render_slots
            .acquire(call.kind, &call.share, call.limits.memory_bytes)
            .await
        else {
            report.outcome = Err(RenderFailure::Busy);
            report.slot_wait = started.elapsed();
            report.duration = report.slot_wait;
            return report;
        };
        report.slot_wait = started.elapsed();
        let task = AbortOnDrop(self.renderers().spawn(execute(
            Arc::clone(self),
            Arc::clone(renderer),
            call.request,
            call.limits,
            permit,
        )));
        match task.join().await {
            Some(ran) => {
                report.outcome = ran.outcome;
                report.fuel_used = ran.fuel_used;
                report.memory_peak = ran.memory_peak;
            }
            None => {
                report.outcome = Err(RenderFailure::Trap);
                report.fuel_used = call.limits.fuel;
            }
        }
        report.duration = started.elapsed();
        report
    }
}

/// A render's guest task, aborted when its waiter goes.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> AbortOnDrop<T> {
    /// The task's result; `None` when it panicked.
    async fn join(mut self) -> Option<T> {
        (&mut self.0).await.ok()
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Ran<T> {
    outcome: Result<T, RenderFailure>,
    fuel_used: u64,
    memory_peak: usize,
}

async fn execute<R: Export>(
    sandbox: Arc<Sandbox>,
    renderer: Arc<Renderer>,
    request: R,
    limits: RenderLimits,
    permit: RenderPermit,
) -> Ran<R::Output> {
    let deadline_ticks = u64::try_from(limits.deadline.as_millis().div_ceil(u128::from(caps::EPOCH_TICK_MS)))
        .unwrap_or(u64::MAX)
        .max(1);
    let state = RenderState {
        memory_bytes: limits.memory_bytes,
        memory_peak: 0,
        deadline_tick: sandbox.ticks.now().saturating_add(deadline_ticks),
        ticks: Arc::clone(&sandbox.ticks),
        failure: None,
    };
    let mut store = Store::new(sandbox.engine(), state);
    store.limiter(|state| state);
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(|mut ctx| {
        let state = ctx.data_mut();
        if state.ticks.now() >= state.deadline_tick {
            state.failure.get_or_insert(RenderFailure::Deadline);
            return Err(wasmtime::Error::new(PastDeadline));
        }
        state.ticks.yielded();
        Ok(UpdateDeadline::Yield(1))
    });

    let result = match store.set_fuel(limits.fuel) {
        Ok(()) => call(&mut store, &renderer, request).await,
        Err(error) => Err(error),
    };
    let left = store.get_fuel().unwrap_or(0);
    let state = store.data();
    let outcome = match result {
        Ok(Ok(output)) if R::output_bytes(&output) > limits.output_bytes => Err(RenderFailure::OutputTooLarge),
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(RenderFailure::Guest(error)),
        Err(error) => Err(classify(&error, state.failure.as_ref())),
    };
    let ran = Ran {
        outcome,
        fuel_used: limits.fuel.saturating_sub(left),
        memory_peak: state.memory_peak,
    };
    // The slot and the memory are free only once the store and its instance are gone.
    drop(store);
    drop(permit);
    ran
}

async fn call<R: Export>(
    store: &mut Store<RenderState>,
    renderer: &Renderer,
    request: R,
) -> wasmtime::Result<Result<R::Output, RenderError>> {
    let instance = renderer.pre.instantiate_async(&mut *store).await?;
    let func = instance.get_typed_func::<(R,), (Result<R::Output, RenderError>,)>(&mut *store, R::index(renderer))?;
    let (result,) = func.call_async(&mut *store, (request,)).await?;
    Ok(result)
}

fn classify(error: &wasmtime::Error, failure: Option<&RenderFailure>) -> RenderFailure {
    if let Some(failure) = failure {
        return failure.clone();
    }
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => RenderFailure::Fuel,
        Some(Trap::StackOverflow) => RenderFailure::Stack,
        Some(Trap::Interrupt) => RenderFailure::Deadline,
        _ => RenderFailure::Trap,
    }
}
