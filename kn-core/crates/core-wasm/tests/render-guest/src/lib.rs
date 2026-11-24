//! The render probe. `request.template` picks a behavior, with an argument after `:`; the tests
//! read the answer's `pdf` bytes and `page-count`.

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
    }
}

/// Deep native recursion with little on the shadow stack: the engine's stack limit ends it.
fn recurse(depth: u64) -> u64 {
    if black_box(depth) == u64::MAX { 0 } else { recurse(depth + 1).wrapping_add(black_box(depth)) }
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
            "spin" => {
                let mut n = 0u64;
                loop {
                    n = black_box(n.wrapping_add(1));
                }
            }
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
                warnings: vec![Warning { code: WarningCode::MissingGlyphs, count: 2 }],
            }),
            _ => panic!("no such behavior"),
        }
    }
}

export!(Probe);
