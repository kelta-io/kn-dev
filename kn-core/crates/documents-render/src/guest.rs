//! The component's export: the WIT's types to the crate's and back.

use crate::bindings::{
    self, ErrorKind as WitErrorKind, Font, Guest, Output as WitOutput, OutputKind as WitOutputKind, Page, PlacedValue,
    RenderError as WitRenderError, Request as WitRequest, Warning, WarningCode,
};
use crate::{Asset, ErrorKind, FontFile, OutputKind, Request, render};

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
            fonts: request
                .fonts
                .into_iter()
                .map(|Font { family, data }| FontFile { family, data })
                .collect(),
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
            output: match request.output {
                WitOutputKind::Pdf(o) => OutputKind::Pdf {
                    viewer_pages: o.viewer_pages,
                    dpi: o.dpi,
                },
                WitOutputKind::Preview(o) => OutputKind::Preview {
                    pages: o.pages,
                    dpi: o.dpi,
                },
            },
        };
        match render(request) {
            Ok(output) => Ok(WitOutput {
                pdf: output.pdf,
                page_count: output.page_count,
                pages: output
                    .pages
                    .into_iter()
                    .map(|p| Page {
                        number: p.number,
                        width: p.width,
                        height: p.height,
                        png: p.png,
                    })
                    .collect(),
                values: output
                    .values
                    .into_iter()
                    .map(|(pointer, text)| PlacedValue { pointer, text })
                    .collect(),
                warnings: if output.missing_glyphs > 0 {
                    vec![Warning {
                        code: WarningCode::MissingGlyphs,
                        count: output.missing_glyphs,
                    }]
                } else {
                    Vec::new()
                },
            }),
            Err(error) => Err(WitRenderError {
                kind: match error.kind {
                    ErrorKind::Layout => WitErrorKind::Layout,
                    ErrorKind::Font => WitErrorKind::Font,
                    ErrorKind::Image => WitErrorKind::Image,
                    ErrorKind::Trap => WitErrorKind::Trap,
                },
                pointer: error.pointer,
            }),
        }
    }
}
