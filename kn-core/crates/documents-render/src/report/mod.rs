//! A report on paper (kn-dev spec p11/05 R1-R8). kn-core says what stands on the pages, in order
//! and with every text written (kn-protocol `schemas/documents/report-render.v1.schema.json`): it
//! reads the report's page from the shared UI core and every chart's marks from `kn-chart`. This
//! module sets it: the sheet, its foot, the widths of a table's columns. It knows no report, no
//! field and no language. Every text reaches Typst as an input, never as source (C19, K4).

mod chart;
mod page;
mod table;

use std::collections::BTreeMap;

use typst_layout::PagedDocument;

use crate::world::RenderWorld;
use crate::{ErrorKind, FontFile, Moment, OutputKind, PageImage, RenderError, inputs, load_fonts, rasterize};

/// One report's request: the WIT's `report-request`.
#[derive(Clone, Debug)]
pub struct ReportRequest {
    /// What stands on the pages, a JSON text.
    pub report: String,
    /// The fonts.
    pub fonts: Vec<FontFile>,
    /// The time it is made, a local date-time with its offset: the PDF's creation date.
    pub now: String,
    /// What to make.
    pub output: OutputKind,
}

/// A report's render: the WIT's `report-output`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportOutput {
    /// The PDF; none for a preview.
    pub pdf: Option<Vec<u8>>,
    /// The number of pages.
    pub page_count: u32,
    /// The page images.
    pub pages: Vec<PageImage>,
    /// Characters no font of the request can draw.
    pub missing_glyphs: u32,
}

fn layout() -> RenderError {
    RenderError::new(ErrorKind::Layout)
}

/// The pages laid out, and how many characters no font can draw.
fn lay_out(report: String, fonts: Vec<FontFile>, moment: &Moment) -> Result<(PagedDocument, u32), RenderError> {
    let read: page::Report = serde_json::from_str(&report).map_err(|_| layout())?;
    drop(report);
    let report = read;
    let fonts = load_fonts(fonts)?;
    let page::Sheet {
        source,
        strings,
        targets,
    } = page::write(&report, &fonts);
    drop(report);

    let mut shown = vec![true; strings.len()];
    for target in targets {
        shown[target] = false;
    }
    let missing_glyphs = crate::missing_glyphs(&fonts, &strings, &shown);
    let inputs = inputs(&strings);
    drop(strings);
    let world = RenderWorld::new(source, inputs, fonts, BTreeMap::new(), moment.today);
    let document: PagedDocument = typst::compile(&world).output.map_err(|_errors| {
        #[cfg(test)]
        for error in &_errors {
            eprintln!("{error:?}");
        }
        layout()
    })?;
    Ok((document, missing_glyphs))
}

/// Renders a report.
pub fn render_report(request: ReportRequest) -> Result<ReportOutput, RenderError> {
    let moment = Moment::new(&request.now)?;
    let (document, missing_glyphs) = lay_out(request.report, request.fonts, &moment)?;
    // What the layout cached is a third of a long report's memory, and nothing below reads it.
    comemo::evict(0);
    let page_count = u32::try_from(document.pages().len()).unwrap_or(u32::MAX);
    let (pdf, numbers, dpi) = match request.output {
        OutputKind::Pdf { viewer_pages, dpi } => (
            Some(typst_pdf::pdf(&document, &moment.pdf_options()).map_err(|_| layout())?),
            crate::viewer_page_numbers(viewer_pages, page_count),
            dpi,
        ),
        OutputKind::Preview { pages, dpi } => (None, crate::preview_page_numbers(pages, page_count), dpi),
    };
    Ok(ReportOutput {
        pdf,
        page_count,
        pages: rasterize(&document, &numbers, dpi)?,
        missing_glyphs,
    })
}

#[cfg(test)]
mod tests;
