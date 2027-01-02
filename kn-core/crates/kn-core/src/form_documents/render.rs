//! Form documents and the sandboxed renderer (kn-dev spec p6/17 R27): the save check's
//! [`Sources`], the blank, reviewed and signed PDFs, the setup screens' page images. kn-core
//! never parses a PDF itself.

use std::sync::Arc;

use core_api::error::ApiError;
use core_documents::engine::Renderers;
use core_documents::forms::hook::{SourceProblem, Sources};
use core_documents::forms::layout;
use core_wasm::render::{
    FormOutput, FormRequest, Inspection, Output, OutputKind, PdfOptions, PreviewOptions, RenderCall, RenderFailure,
    RenderKind, RenderLimits, RenderShare,
};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantId;
use kn_settings::View;
use serde_json::{Map, Value};
use tokio::time::Instant;

use super::Forms;
use crate::documents::generate::{busy, fonts};
use crate::documents::{DocumentSettings, codes, meta, unprocessable};

/// The renderer as a template's save uses it, in the preview slots.
pub(crate) struct Sandboxed(pub(crate) Arc<Renderers>);

impl std::fmt::Debug for Sandboxed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sandboxed").finish_non_exhaustive()
    }
}

/// No renderer: a process that serves no save, such as an operator command. A template whose
/// source is not checked is never stored.
#[derive(Debug)]
pub(crate) struct Unrendered;

impl Sources for Unrendered {
    fn pages<'a>(
        &'a self,
        _tenant: TenantId,
        _view: &'a View,
        _source: &'a [u8],
    ) -> BoxFuture<'a, Result<Vec<(f64, f64)>, SourceProblem>> {
        async { Err(SourceProblem::Busy) }.boxed()
    }

    fn draw<'a>(
        &'a self,
        _tenant: TenantId,
        _view: &'a View,
        _source: &'a [u8],
        _items: String,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceProblem>> {
        async { Err(SourceProblem::Busy) }.boxed()
    }

    fn lay_out<'a>(
        &'a self,
        _tenant: TenantId,
        _view: &'a View,
        _request: &'a layout::Request,
    ) -> BoxFuture<'a, Result<Output, RenderFailure>> {
        async { Err(RenderFailure::Busy) }.boxed()
    }
}

/// The share of `tenant` in `kind`'s slots.
pub(crate) fn share(
    tenant: TenantId,
    limits: &DocumentSettings,
    kind: RenderKind,
    left: std::time::Duration,
) -> RenderShare {
    RenderShare {
        tenant: tenant.as_uuid(),
        max_concurrent: match kind {
            RenderKind::Generate => limits.render_max_concurrent,
            RenderKind::Preview => limits.preview_max_concurrent,
        },
        slot_wait_ms: limits
            .slot_wait_ms
            .min(u64::try_from(left.as_millis()).unwrap_or(u64::MAX)),
    }
}

/// A save's answer to a failure: only a full pool is worth another try. A hostile file may end
/// the guest in any way, so everything else is the file's fault (R2).
fn problem(failure: &RenderFailure) -> SourceProblem {
    match failure {
        RenderFailure::Busy => SourceProblem::Busy,
        _ => SourceProblem::Unreadable,
    }
}

impl Sources for Sandboxed {
    fn pages<'a>(
        &'a self,
        tenant: TenantId,
        view: &'a View,
        source: &'a [u8],
    ) -> BoxFuture<'a, Result<Vec<(f64, f64)>, SourceProblem>> {
        async move {
            #[cfg(test)]
            if let Some(found) = fake::pages(source) {
                return found;
            }
            let renderer = self.0.ready().ok_or(SourceProblem::Busy)?;
            let limits = RenderLimits::effective(&core_documents::settings::render(view));
            let settings = DocumentSettings::of_view(view);
            let report = self
                .0
                .sandbox()
                .inspect(
                    &renderer,
                    RenderCall {
                        kind: RenderKind::Preview,
                        request: source.to_vec(),
                        share: share(tenant, &settings, RenderKind::Preview, limits.deadline),
                        limits,
                    },
                )
                .await;
            report
                .outcome
                .map(|found| found.pages.iter().map(|p| (p.width, p.height)).collect())
                .map_err(|failure| problem(&failure))
        }
        .boxed()
    }

    fn draw<'a>(
        &'a self,
        tenant: TenantId,
        view: &'a View,
        source: &'a [u8],
        items: String,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceProblem>> {
        async move {
            #[cfg(test)]
            if let Some(pdf) = fake::pdf(&items) {
                return Ok(pdf);
            }
            let renderer = self.0.ready().ok_or(SourceProblem::Busy)?;
            let limits = RenderLimits::effective(&core_documents::settings::render(view));
            let settings = DocumentSettings::of_view(view);
            let report = self
                .0
                .sandbox()
                .render_form(
                    &renderer,
                    RenderCall {
                        kind: RenderKind::Preview,
                        request: FormRequest {
                            source: source.to_vec(),
                            items,
                            signature: None,
                            fonts: fonts(&Map::new()),
                            locale: "en_US".to_owned(),
                            now: crate::documents::generate::now_in(&jiff::tz::TimeZone::UTC),
                            title: String::new(),
                            output: pdf_only(),
                        },
                        share: share(tenant, &settings, RenderKind::Preview, limits.deadline),
                        limits,
                    },
                )
                .await;
            match report.outcome {
                Ok(output) => output.pdf.ok_or(SourceProblem::Unreadable),
                Err(failure) => Err(problem(&failure)),
            }
        }
        .boxed()
    }

    fn lay_out<'a>(
        &'a self,
        tenant: TenantId,
        view: &'a View,
        request: &'a layout::Request,
    ) -> BoxFuture<'a, Result<Output, RenderFailure>> {
        async move {
            #[cfg(test)]
            if let Some(output) = fake::lay_out(request) {
                return Ok(output);
            }
            let renderer = self.0.ready().ok_or(RenderFailure::Busy)?;
            let limits = RenderLimits::effective(&core_documents::settings::render(view));
            let settings = DocumentSettings::of_view(view);
            let report = self
                .0
                .sandbox()
                .render(
                    &renderer,
                    RenderCall {
                        kind: RenderKind::Preview,
                        request: request
                            .render(request.template.as_object().map(fonts).unwrap_or_default(), pdf_only()),
                        share: share(tenant, &settings, RenderKind::Preview, limits.deadline),
                        limits,
                    },
                )
                .await;
            report.outcome
        }
        .boxed()
    }
}

/// A PDF without page images (R26: `viewerPages: 0`).
pub(crate) fn pdf_only() -> OutputKind {
    OutputKind::Pdf(PdfOptions {
        viewer_pages: 0,
        dpi: 96,
    })
}

/// Page images only.
pub(crate) fn images(pages: Vec<u32>, dpi: u32) -> OutputKind {
    OutputKind::Preview(PreviewOptions { pages, dpi })
}

/// One drawing of a form.
pub(crate) struct Draw<'a> {
    pub(crate) tenant: TenantId,
    pub(crate) view: &'a View,
    pub(crate) limits: &'a DocumentSettings,
    pub(crate) deadline: Instant,
    pub(crate) kind: RenderKind,
    pub(crate) source: Vec<u8>,
    pub(crate) items: String,
    pub(crate) signature: Option<Vec<u8>>,
    /// The template's attributes: its font.
    pub(crate) item: &'a Map<String, Value>,
    pub(crate) locale: String,
    pub(crate) now: String,
    pub(crate) title: String,
    pub(crate) output: OutputKind,
}

/// Draws a form; the failure is left to the caller, which knows whose fault it is.
pub(crate) async fn draw(state: &Forms, draw: Draw<'_>) -> Result<FormOutput, (RenderFailure, RenderLimits)> {
    let mut limits = RenderLimits::effective(&core_documents::settings::render(draw.view));
    let left = draw.deadline.saturating_duration_since(Instant::now());
    limits.deadline = limits.deadline.min(left);
    #[cfg(test)]
    if let Some(pdf) = fake::pdf(&draw.items) {
        return Ok(fake::output(pdf));
    }
    let renderers = &state.documents.renderers;
    let Some(renderer) = renderers.ready() else {
        return Err((RenderFailure::Busy, limits));
    };
    let report = renderers
        .sandbox()
        .render_form(
            &renderer,
            RenderCall {
                kind: draw.kind,
                request: FormRequest {
                    source: draw.source,
                    items: draw.items,
                    signature: draw.signature,
                    fonts: fonts(draw.item),
                    locale: draw.locale,
                    now: draw.now,
                    title: draw.title,
                    output: draw.output,
                },
                share: share(draw.tenant, draw.limits, draw.kind, left),
                limits,
            },
        )
        .await;
    report.outcome.map_err(|failure| (failure, limits))
}

/// The PDF of `output` within the documents limits.
pub(crate) fn within(output: FormOutput, limits: &DocumentSettings) -> Result<(Vec<u8>, u32), ApiError> {
    let too_large = |reason: &str, limit: u64| {
        unprocessable(
            codes::TOO_LARGE,
            "the document is too large",
            None,
            meta(&[("reason", reason.into()), ("limit", limit.into())]),
        )
    };
    if u64::from(output.page_count) > limits.max_pages {
        return Err(too_large("pages", limits.max_pages));
    }
    let pdf = output
        .pdf
        .ok_or_else(|| ApiError::internal(&"a render without its PDF"))?;
    if pdf.len() as u64 > limits.max_pdf_bytes {
        return Err(too_large("bytes", limits.max_pdf_bytes));
    }
    Ok((pdf, output.page_count))
}

/// The pages and fields of `source`, for the editor (R37).
pub(crate) async fn inspect(
    state: &Forms,
    tenant: TenantId,
    view: &View,
    limits: &DocumentSettings,
    source: Vec<u8>,
) -> Result<Result<Inspection, SourceProblem>, ApiError> {
    #[cfg(test)]
    if fake::on() {
        return Ok(Ok(fake::inspection()));
    }
    let renderers = &state.documents.renderers;
    let Some(renderer) = renderers.ready() else {
        return Err(busy());
    };
    let render = RenderLimits::effective(&core_documents::settings::render(view));
    let report = renderers
        .sandbox()
        .inspect(
            &renderer,
            RenderCall {
                kind: RenderKind::Preview,
                request: source,
                share: share(tenant, limits, RenderKind::Preview, render.deadline),
                limits: render,
            },
        )
        .await;
    Ok(report.outcome.map_err(|failure| problem(&failure)))
}

/// A test's renderer: the compile of the real one takes longer than the whole test, and
/// `documents_render::tests` and the acceptance suite prove its drawings. Its PDF holds the items
/// it was given, so a test can look for a value in what is stored.
#[cfg(test)]
pub(crate) mod fake {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use core_wasm::render::{AnswerBox, NodeOverflow, OverflowReason};
    use serde_json::Value;

    use super::{FormOutput, Inspection, Output, SourceProblem, layout};

    static ON: AtomicBool = AtomicBool::new(false);
    static LAID_OUT: AtomicU32 = AtomicU32::new(0);

    /// The words that do not fit, wherever they stand.
    pub(crate) const TOO_WIDE: &str = "too wide for its cell";

    /// How many layouts were drawn since the last ask.
    pub(crate) fn laid_out() -> u32 {
        LAID_OUT.swap(0, Ordering::SeqCst)
    }

    /// Draws as the sandbox before its renderer is ready: busy.
    pub(crate) fn uninstall() {
        ON.store(false, Ordering::SeqCst);
    }

    /// A layout's drawing: one box under the other for every answer, and a PDF that changes with
    /// everything the renderer is asked.
    pub(super) fn lay_out(request: &layout::Request) -> Option<Output> {
        fn walk(value: &Value, at: &str, output: &mut Output) {
            match value {
                Value::Object(map) => {
                    let kind = map.get("type").and_then(Value::as_str).unwrap_or_default();
                    if ["answer", "answerMark", "signature", "signedOn"].contains(&kind) {
                        output.boxes.push(AnswerBox {
                            pointer: at.to_owned(),
                            page: 1,
                            x: 40.0,
                            y: 30.0 * (output.boxes.len() + 1) as f64,
                            width: 200.0,
                            height: 20.0,
                        });
                    }
                    if map.get("text").and_then(Value::as_str) == Some(TOO_WIDE) {
                        output.overflows.push(NodeOverflow {
                            pointer: at.to_owned(),
                            reason: OverflowReason::Cell,
                        });
                    }
                    map.iter()
                        .for_each(|(name, member)| walk(member, &format!("{at}/{name}"), output));
                }
                Value::Array(items) => items
                    .iter()
                    .enumerate()
                    .for_each(|(n, item)| walk(item, &format!("{at}/{n}"), output)),
                _ => {}
            }
        }
        on().then(|| {
            LAID_OUT.fetch_add(1, Ordering::SeqCst);
            let mut output = Output {
                pdf: Some(format!("%PDF-1.7 laid out {} {}", request.digest(), request.template).into_bytes()),
                page_count: 1,
                pages: Vec::new(),
                values: Vec::new(),
                warnings: Vec::new(),
                boxes: Vec::new(),
                overflows: Vec::new(),
            };
            walk(&request.template, "", &mut output);
            output
        })
    }

    /// Draws without the sandbox from here on (one process per test under nextest).
    pub(crate) fn install() {
        ON.store(true, Ordering::SeqCst);
    }

    pub(super) fn on() -> bool {
        ON.load(Ordering::SeqCst)
    }

    pub(super) fn pages(source: &[u8]) -> Option<Result<Vec<(f64, f64)>, SourceProblem>> {
        on().then(|| {
            if source.starts_with(b"%PDF-") {
                Ok(vec![(612.0, 792.0)])
            } else {
                Err(SourceProblem::Unreadable)
            }
        })
    }

    pub(crate) fn pdf(items: &str) -> Option<Vec<u8>> {
        on().then(|| format!("%PDF-1.7 {items}").into_bytes())
    }

    /// A report of one page, as its picture too with `images`.
    pub(crate) fn report(pdf: Vec<u8>, images: bool) -> core_wasm::render::ReportOutput {
        let page = core_wasm::render::Page {
            number: 1,
            width: 612,
            height: 792,
            png: b"\x89PNG\r\n a page".to_vec(),
        };
        core_wasm::render::ReportOutput {
            pdf: Some(pdf),
            page_count: 1,
            pages: if images { vec![page] } else { Vec::new() },
            warnings: Vec::new(),
        }
    }

    pub(super) fn output(pdf: Vec<u8>) -> FormOutput {
        FormOutput {
            pdf: Some(pdf),
            page_count: 1,
            pages: Vec::new(),
            overflow: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub(super) fn inspection() -> Inspection {
        Inspection {
            pages: vec![core_wasm::render::PageSize {
                width: 612.0,
                height: 792.0,
            }],
            fields: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_documents::forms::layout::Request;
    use serde_json::json;

    use super::*;

    /// Kn-dev spec p6/18 R16, R17: the vendored renderer lays a designed form out, and its PDF is a
    /// source it can read and draw the blank form over. Every other test of a save draws with
    /// [`fake`], which reads the request but never parses it as the renderer does. One compile.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_vendored_renderer_draws_a_designed_form() {
        let words = |content: Value| json!({"type": "paragraph", "content": content});
        let item = json!({
            "key": "small", "label": "Small", "collection": "people", "signer": "user",
            "layout": {"body": [
                words(json!([{"type": "text", "text": "A small form"}])),
                {"type": "answer", "field": "name", "height": 7, "border": "box"},
                words(json!([{"type": "answerMark", "field": "agree"}, {"type": "text", "text": " I agree"}])),
                words(json!([{"type": "answerMark", "field": "size", "option": "s"}])),
                words(json!([{"type": "statement"}])),
                {"type": "signature", "height": 12},
                {"type": "signedOn", "height": 6}
            ]},
            "fields": [
                {"name": "name", "label": "Name", "type": "text", "maxLength": 9},
                {"name": "agree", "label": "I agree", "type": "checkbox"},
                {"name": "size", "label": "Size", "type": "choice", "options": [{"value": "s", "label": "Small"}]}
            ],
            "signature": {"statement": "All of it is true."}
        });
        let item = item.as_object().unwrap();
        let sandbox = core_wasm::Sandbox::start(&crate::testing::test_wasm_bootstrap()).unwrap();
        let renderers = Renderers::new(sandbox);
        renderers.warm().await.unwrap();
        let view = View::new(Arc::default(), None);
        let request = Request::of(item, &Map::new(), Vec::new());
        let drawing = layout::draw(&Sandboxed(renderers), TenantId::generate(), &view, item, &request)
            .await
            .unwrap()
            .unwrap();
        assert!(drawing.source.starts_with(b"%PDF-"));
        assert_eq!(drawing.pages.len(), 1);
        let pointers: Vec<&str> = drawing.places.iter().map(|placed| placed.pointer.as_str()).collect();
        assert_eq!(
            pointers,
            [
                "/body/1",
                "/body/2/content/0",
                "/body/3/content/0",
                "/body/5",
                "/body/6"
            ]
        );
        assert!(
            drawing
                .places
                .iter()
                .all(|placed| placed.place.page == 1 && placed.place.width > 0.0)
        );
    }
}
