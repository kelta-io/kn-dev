//! The render probe. `request.template` picks a behavior, with an argument after `:`; the tests
//! read the answer's `pdf` bytes and `page-count`. A form request's `items` and an inspected PDF's
//! text pick one the same way.

wit_bindgen::generate!({
    world: "renderer",
    path: "../../wit/kn-render",
});

use std::hint::black_box;

struct Probe;

fn ok(pdf: Vec<u8>, page_count: u32) -> Output {
    Output {
        pdf: Some(pdf),
        page_count,
        pages: Vec::new(),
        values: Vec::new(),
        warnings: Vec::new(),
        boxes: Vec::new(),
        overflows: Vec::new(),
    }
}

/// Deep native recursion with little on the shadow stack: the engine's stack limit ends it.
fn recurse(depth: u64) -> u64 {
    if black_box(depth) == u64::MAX { 0 } else { recurse(depth + 1).wrapping_add(black_box(depth)) }
}

fn spin() -> ! {
    let mut n = 0u64;
    loop {
        n = black_box(n.wrapping_add(1));
    }
}

impl Guest for Probe {
    fn render(request: Request) -> Result<Output, RenderError> {
        let (behavior, argument) = request.template.split_once(':').unwrap_or((request.template.as_str(), ""));
        let number = argument.parse::<u64>().unwrap_or(0);
        match behavior {
            // The values, the fonts' and assets' sizes and `now`: what crossed the boundary.
            "echo" => {
                let mut pdf = request.values.into_bytes();
                for font in &request.fonts {
                    pdf.extend_from_slice(format!("|{}={}", font.family, font.data.len()).as_bytes());
                }
                for asset in &request.assets {
                    pdf.extend_from_slice(format!("|{}={}", asset.key, asset.data.len()).as_bytes());
                }
                pdf.extend_from_slice(format!("|{}|{}|{}", request.locale, request.time_zone, request.now).as_bytes());
                Ok(ok(pdf, 1))
            }
            "spin" => spin(),
            "grow" => {
                let mut held = vec![0u8; usize::try_from(number << 20).unwrap_or(usize::MAX)];
                for byte in held.iter_mut().step_by(4096) {
                    *byte = 1;
                }
                Ok(ok(Vec::new(), u32::try_from(black_box(held).len() >> 20).unwrap_or(u32::MAX)))
            }
            "big" => Ok(ok(vec![7u8; usize::try_from(number).unwrap_or(0)], 1)),
            "fail" => Err(RenderError { kind: ErrorKind::Layout, pointer: Some("/body/0".to_owned()) }),
            "recurse" => Ok(ok(Vec::new(), u32::try_from(recurse(0)).unwrap_or(0))),
            "pages" => Ok(Output {
                pdf: None,
                page_count: u32::try_from(number).unwrap_or(0),
                pages: (1..=u32::try_from(number).unwrap_or(0))
                    .map(|n| Page { number: n, width: 1, height: 1, png: vec![n as u8] })
                    .collect(),
                values: vec![PlacedValue { pointer: "/body/0".to_owned(), text: "x".to_owned() }],
                warnings: vec![
                    Warning { code: WarningCode::MissingGlyphs, count: 2 },
                    Warning { code: WarningCode::CellOverflow, count: 3 },
                ],
                boxes: vec![AnswerBox {
                    pointer: "/body/1".to_owned(),
                    page: 2,
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.5,
                }],
                overflows: [OverflowReason::Cell, OverflowReason::Margin, OverflowReason::Page]
                    .map(|reason| NodeOverflow { pointer: "/body/2".to_owned(), reason })
                    .to_vec(),
            }),
            _ => panic!("no such behavior"),
        }
    }

    fn render_form(request: FormRequest) -> Result<FormOutput, RenderError> {
        match request.items.as_str() {
            // The sizes of the bytes, and the texts: what crossed the boundary.
            "echo" => Ok(FormOutput {
                pdf: Some(
                    format!(
                        "{}|{:?}|{}|{}|{}|{}",
                        request.source.len(),
                        request.signature.map(|png| png.len()),
                        request.fonts.len(),
                        request.locale,
                        request.now,
                        request.title
                    )
                    .into_bytes(),
                ),
                page_count: 2,
                pages: vec![Page { number: 1, width: 3, height: 4, png: vec![5] }],
                overflow: vec!["name".to_owned(), "city".to_owned()],
                warnings: vec![Warning { code: WarningCode::MissingGlyphs, count: 1 }],
            }),
            "big" => Ok(FormOutput {
                pdf: None,
                page_count: 1,
                pages: Vec::new(),
                overflow: vec!["x".repeat(2_000_000)],
                warnings: Vec::new(),
            }),
            "spin" => spin(),
            "active" => Err(RenderError { kind: ErrorKind::Active, pointer: None }),
            _ => panic!("no such behavior"),
        }
    }

    fn render_report(request: ReportRequest) -> Result<ReportOutput, RenderError> {
        match request.report.as_str() {
            "echo" => Ok(ReportOutput {
                pdf: Some(format!("{}|{}", request.fonts.len(), request.now).into_bytes()),
                page_count: 3,
                pages: vec![Page { number: 1, width: 3, height: 4, png: vec![5] }],
                warnings: vec![Warning { code: WarningCode::MissingGlyphs, count: 1 }],
            }),
            "big" => Ok(ReportOutput {
                pdf: Some(vec![7; 2_000_000]),
                page_count: 1,
                pages: Vec::new(),
                warnings: Vec::new(),
            }),
            "spin" => spin(),
            _ => Err(RenderError { kind: ErrorKind::Layout, pointer: None }),
        }
    }

    fn inspect(pdf: Vec<u8>) -> Result<Inspection, RenderError> {
        match pdf.as_slice() {
            b"echo" => Ok(Inspection {
                pages: vec![PageSize { width: 612.0, height: 792.5 }],
                fields: vec![PdfField {
                    name: "form[0].status".to_owned(),
                    label: Some("Status".to_owned()),
                    kind: PdfFieldKind::Radio,
                    max_length: Some(9),
                    required: true,
                    read_only: false,
                    multiline: true,
                    options: vec!["a".to_owned()],
                    widgets: vec![Widget {
                        page: Some(1),
                        x: 1.0,
                        y: 2.0,
                        width: 3.0,
                        height: 4.5,
                        on_value: Some("1".to_owned()),
                        border: WidgetBorder::Comb,
                    }],
                }],
            }),
            b"big" => Ok(Inspection { pages: vec![PageSize { width: 1.0, height: 1.0 }; 100_000], fields: Vec::new() }),
            b"spin" => spin(),
            b"recurse" => {
                black_box(recurse(0));
                Err(RenderError { kind: ErrorKind::Trap, pointer: None })
            }
            _ => Err(RenderError { kind: ErrorKind::Source, pointer: None }),
        }
    }
}

export!(Probe);
