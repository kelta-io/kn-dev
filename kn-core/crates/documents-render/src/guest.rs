//! The component's exports: the WIT's types to the crate's and back.

use crate::bindings::{
    self, AnswerBox as WitAnswerBox, ErrorKind as WitErrorKind, Font, FormOutput as WitFormOutput,
    FormRequest as WitFormRequest, Guest, Inspection as WitInspection, NodeOverflow, Output as WitOutput,
    OutputKind as WitOutputKind, OverflowReason, Page, PageSize as WitPageSize, PdfField as WitPdfField,
    PdfFieldKind as WitPdfFieldKind, PlacedValue, RenderError as WitRenderError, ReportOutput as WitReportOutput,
    ReportRequest as WitReportRequest, Request as WitRequest, Warning, WarningCode, Widget as WitWidget,
    WidgetBorder as WitWidgetBorder,
};
use crate::extent::Reason;
use crate::forms::{Border, FieldKind, FormRequest, PdfField, Widget, inspect, render_form};
use crate::report::{ReportRequest, render_report};
use crate::{Asset, ErrorKind, FontFile, OutputKind, PageImage, RenderError, Request, render};

struct Renderer;

#[allow(unsafe_code, reason = "the world's exported functions are `unsafe extern \"C\"`")]
mod export {
    use super::{Renderer, bindings};
    bindings::export!(Renderer with_types_in bindings);
}

impl Guest for Renderer {
    fn render(request: WitRequest) -> Result<WitOutput, WitRenderError> {
        let request = Request {
            template: request.template,
            values: request.values,
            fonts: fonts(request.fonts),
            assets: request
                .assets
                .into_iter()
                .map(|a| Asset {
                    key: a.key,
                    media_type: a.media_type,
                    data: a.data,
                })
                .collect(),
            locale: request.locale,
            time_zone: request.time_zone,
            now: request.now,
            output: output_kind(request.output),
        };
        let output = render(request).map_err(wit_error)?;
        let cell_overflow = u32::try_from(output.overflows.len()).unwrap_or(u32::MAX);
        Ok(WitOutput {
            pdf: output.pdf,
            page_count: output.page_count,
            pages: pages(output.pages),
            values: output
                .values
                .into_iter()
                .map(|(pointer, text)| PlacedValue { pointer, text })
                .collect(),
            warnings: warnings(output.missing_glyphs, cell_overflow),
            boxes: output
                .boxes
                .into_iter()
                .map(|b| WitAnswerBox {
                    pointer: b.pointer,
                    page: b.page,
                    x: b.x,
                    y: b.y,
                    width: b.width,
                    height: b.height,
                })
                .collect(),
            overflows: output
                .overflows
                .into_iter()
                .map(|(pointer, reason)| NodeOverflow {
                    pointer,
                    reason: match reason {
                        Reason::Cell => OverflowReason::Cell,
                        Reason::Margin => OverflowReason::Margin,
                        Reason::Page => OverflowReason::Page,
                    },
                })
                .collect(),
        })
    }

    fn render_form(request: WitFormRequest) -> Result<WitFormOutput, WitRenderError> {
        let request = FormRequest {
            source: request.source,
            items: request.items,
            signature: request.signature,
            fonts: fonts(request.fonts),
            locale: request.locale,
            now: request.now,
            title: request.title,
            output: output_kind(request.output),
        };
        let output = render_form(request).map_err(wit_error)?;
        Ok(WitFormOutput {
            pdf: output.pdf,
            page_count: output.page_count,
            pages: pages(output.pages),
            overflow: output.overflow,
            warnings: warnings(output.missing_glyphs, 0),
        })
    }

    fn render_report(request: WitReportRequest) -> Result<WitReportOutput, WitRenderError> {
        let request = ReportRequest {
            report: request.report,
            fonts: fonts(request.fonts),
            now: request.now,
            output: output_kind(request.output),
        };
        let output = render_report(request).map_err(wit_error)?;
        Ok(WitReportOutput {
            pdf: output.pdf,
            page_count: output.page_count,
            pages: pages(output.pages),
            warnings: warnings(output.missing_glyphs, 0),
        })
    }

    fn inspect(pdf: Vec<u8>) -> Result<WitInspection, WitRenderError> {
        let inspection = inspect(pdf).map_err(wit_error)?;
        Ok(WitInspection {
            pages: inspection
                .pages
                .into_iter()
                .map(|(width, height)| WitPageSize { width, height })
                .collect(),
            fields: inspection.fields.into_iter().map(field).collect(),
        })
    }
}

fn fonts(fonts: Vec<Font>) -> Vec<FontFile> {
    fonts
        .into_iter()
        .map(|Font { family, data }| FontFile { family, data })
        .collect()
}

fn output_kind(output: WitOutputKind) -> OutputKind {
    match output {
        WitOutputKind::Pdf(o) => OutputKind::Pdf {
            viewer_pages: o.viewer_pages,
            dpi: o.dpi,
        },
        WitOutputKind::Preview(o) => OutputKind::Preview {
            pages: o.pages,
            dpi: o.dpi,
        },
    }
}

fn pages(pages: Vec<PageImage>) -> Vec<Page> {
    pages
        .into_iter()
        .map(|p| Page {
            number: p.number,
            width: p.width,
            height: p.height,
            png: p.png,
        })
        .collect()
}

fn warnings(missing_glyphs: u32, cell_overflow: u32) -> Vec<Warning> {
    [
        (WarningCode::MissingGlyphs, missing_glyphs),
        (WarningCode::CellOverflow, cell_overflow),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(code, count)| Warning { code, count })
    .collect()
}

fn field(field: PdfField) -> WitPdfField {
    WitPdfField {
        name: field.name,
        label: field.label,
        kind: match field.kind {
            FieldKind::Text => WitPdfFieldKind::Text,
            FieldKind::Checkbox => WitPdfFieldKind::Checkbox,
            FieldKind::Radio => WitPdfFieldKind::Radio,
            FieldKind::Choice => WitPdfFieldKind::Choice,
            FieldKind::Signature => WitPdfFieldKind::Signature,
            FieldKind::Other => WitPdfFieldKind::Other,
        },
        max_length: field.max_length,
        required: field.required,
        read_only: field.read_only,
        multiline: field.multiline,
        options: field.options,
        widgets: field.widgets.into_iter().map(widget).collect(),
    }
}

fn widget(widget: Widget) -> WitWidget {
    WitWidget {
        page: widget.page,
        x: widget.x,
        y: widget.y,
        width: widget.width,
        height: widget.height,
        on_value: widget.on_value,
        border: match widget.border {
            Border::None => WitWidgetBorder::None,
            Border::Box => WitWidgetBorder::Box,
            Border::Comb => WitWidgetBorder::Comb,
        },
    }
}

fn wit_error(error: RenderError) -> WitRenderError {
    WitRenderError {
        kind: match error.kind {
            ErrorKind::Layout => WitErrorKind::Layout,
            ErrorKind::Font => WitErrorKind::Font,
            ErrorKind::Image => WitErrorKind::Image,
            ErrorKind::Trap => WitErrorKind::Trap,
            ErrorKind::Source => WitErrorKind::Source,
            ErrorKind::Active => WitErrorKind::Active,
        },
        pointer: error.pointer,
    }
}
