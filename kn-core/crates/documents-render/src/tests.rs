//! Renders of whole documents, natively, with kn-core's vendored fonts.

use serde_json::{Value as Json, json};
use typst::layout::{Frame, FrameItem};

use super::*;

const FONTS: &[(&str, &[u8])] = &[
    (
        "noto-sans",
        include_bytes!("../../core-documents/fonts/NotoSans-Regular.ttf"),
    ),
    (
        "noto-sans",
        include_bytes!("../../core-documents/fonts/NotoSans-Bold.ttf"),
    ),
    (
        "noto-sans",
        include_bytes!("../../core-documents/fonts/NotoSans-Italic.ttf"),
    ),
    (
        "noto-sans",
        include_bytes!("../../core-documents/fonts/NotoSans-BoldItalic.ttf"),
    ),
];

fn request(template: Json, values: Json, output: OutputKind) -> Request {
    Request {
        template: template.to_string(),
        values: json!({"root": {"type": "record", "fields": values}}).to_string(),
        fonts: FONTS
            .iter()
            .map(|(family, data)| FontFile {
                family: (*family).to_owned(),
                data: data.to_vec(),
            })
            .collect(),
        assets: Vec::new(),
        locale: "nl_NL".to_owned(),
        time_zone: "Europe/Amsterdam".to_owned(),
        now: "2026-03-29T03:30:00+02:00".to_owned(),
        output,
    }
}

fn template(body: Json) -> Json {
    json!({
        "key": "invoice", "label": "Invoice", "collection": "invoices",
        "footer": [{"type": "paragraph", "align": "end", "content": [
            {"type": "pageNumber"}, {"type": "text", "text": " / "}, {"type": "pageCount"}
        ]}],
        "body": body
    })
}

fn pdf() -> OutputKind {
    OutputKind::Pdf {
        viewer_pages: 0,
        dpi: 96,
    }
}

/// The laid-out document of a request, for checks on its text.
fn document(request: &Request) -> PagedDocument {
    let template: Template = serde_json::from_str(&request.template).unwrap();
    let values: Values = serde_json::from_str(&request.values).unwrap();
    let compiled = compile(&template, &values, &Formatter::new(&request.locale), &request.now).unwrap();
    let mut inputs = Dict::new();
    inputs.insert(
        Str::from("s"),
        compiled
            .strings
            .iter()
            .map(|s| Str::from(s.as_str()).into_value())
            .collect::<Array>()
            .into_value(),
    );
    let fonts: Vec<Font> = request
        .fonts
        .iter()
        .flat_map(|f| Font::iter(typst::foundations::Bytes::new(f.data.clone())))
        .collect();
    let world = RenderWorld::new(
        compiled.source,
        inputs,
        fonts,
        BTreeMap::new(),
        Datetime::from_ymd(2026, 3, 29).unwrap_or_else(|| unreachable!()),
    );
    typst::compile(&world).output.unwrap()
}

fn text_of(frame: &Frame, out: &mut String) {
    for (_, item) in frame.items() {
        match item {
            FrameItem::Group(group) => text_of(&group.frame, out),
            FrameItem::Text(text) => {
                out.push_str(&text.text);
                out.push(' ');
            }
            _ => {}
        }
    }
}

fn page_texts(document: &PagedDocument) -> Vec<String> {
    document
        .pages()
        .iter()
        .map(|page| {
            let mut text = String::new();
            text_of(&page.frame, &mut text);
            text
        })
        .collect()
}

fn lines(n: usize) -> Json {
    let items: Vec<Json> = (0..n)
        .map(|i| {
            json!({"type": "record", "fields": {
                "name": {"type": "text", "value": format!("Line {i:04}")},
                "amount": {"type": "currency", "value": format!("{i}.5"), "currency": "EUR"}
            }})
        })
        .collect();
    json!({"type": "list", "items": items})
}

fn table() -> Json {
    json!({
        "type": "table", "source": "lines", "stripes": true,
        "columns": [
            {"header": [{"type": "text", "text": "Omschrijving", "marks": ["bold"]}], "cell": [{"type": "field", "path": "name"}], "width": 3},
            {"header": [{"type": "text", "text": "Bedrag", "marks": ["bold"]}], "cell": [{"type": "field", "path": "amount"}], "width": 1, "align": "end"}
        ],
        "footer": [{"cells": [{"content": [{"type": "text", "text": "Totaal"}]}, {"align": "end", "content": [{"type": "field", "path": "total"}]}]}]
    })
}

#[test]
fn table_header_repeats_on_every_page() {
    let req = request(
        template(json!([{"type": "heading", "level": 1, "content": [{"type": "text", "text": "Factuur"}]}, table()])),
        json!({"lines": lines(200), "total": {"type": "currency", "value": "20100", "currency": "EUR"}}),
        pdf(),
    );
    let doc = document(&req);
    let texts = page_texts(&doc);
    assert!(texts.len() >= 3, "200 rows fill several pages: {}", texts.len());
    let count = texts.len();
    for (i, text) in texts.iter().enumerate() {
        assert!(
            text.contains("Omschrijving") && text.contains("Bedrag"),
            "page {} has the header row",
            i + 1
        );
        let compact: String = text.split_whitespace().collect();
        assert!(
            compact.contains(&format!("{}/{count}", i + 1)),
            "page {} has its number: {text}",
            i + 1
        );
    }
    assert!(texts[0].contains("Factuur"));
    assert!(texts[count - 1].contains("Totaal"), "the footer row closes the table");
    assert!(!texts[0].contains("Totaal"), "the footer row does not repeat");

    let output = render(req).unwrap();
    assert_eq!(output.page_count as usize, count);
    assert!(output.pdf.as_deref().unwrap().starts_with(b"%PDF-"));
}

#[test]
fn missing_glyphs_are_counted() {
    let req = request(
        template(json!([{"type": "paragraph", "content": [{"type": "field", "path": "name"}]}])),
        json!({"name": {"type": "text", "value": "Ünïcödé Ωμέγα Кирилл 日本 \u{fffd}"}}),
        pdf(),
    );
    let output = render(req).unwrap();
    assert_eq!(
        output.missing_glyphs, 2,
        "Noto Sans draws Latin, Greek and Cyrillic, not Japanese"
    );
    assert!(output.pdf.is_some(), "a missing glyph never fails the render (R3)");
}

#[test]
fn markup_in_values_renders_as_text() {
    let hostile = [
        "#pagebreak()",
        "#panic(\"boom\")",
        "*bold* _italic_ $x^2$",
        "#import \"@preview/cetz:0.3.0\": *",
        "\"); #pagebreak(); (\"",
        "] #pagebreak() [",
    ];
    let paragraphs: Vec<Json> = (0..hostile.len())
        .map(|i| json!({"type": "paragraph", "content": [{"type": "field", "path": format!("v{i}")}, {"type": "text", "text": hostile[i]}]}))
        .collect();
    let mut values = serde_json::Map::new();
    for (i, text) in hostile.iter().enumerate() {
        values.insert(format!("v{i}"), json!({"type": "text", "value": text}));
    }
    let req = request(template(Json::Array(paragraphs)), Json::Object(values), pdf());
    let doc = document(&req);
    assert_eq!(doc.pages().len(), 1, "no value broke a page");
    let text = page_texts(&doc).concat();
    for word in ["pagebreak", "panic", "*bold*", "$x^2$", "@preview/cetz"] {
        assert!(text.contains(word), "{word} renders as text: {text}");
    }
    assert!(render(req).is_ok());
}

#[test]
fn same_request_same_bytes() {
    let make = || {
        request(
            template(json!([
                {"type": "paragraph", "content": [{"type": "generatedAt", "format": {"style": "datetime", "length": "long"}}]},
                {"type": "paragraph", "content": [{"type": "field", "path": "at"}]},
                table()
            ])),
            json!({
                // Across the DST change: the local clocks kn-core sends.
                "at": {"type": "datetime", "value": "2026-03-29T01:30:00+01:00"},
                "lines": lines(30),
                "total": {"type": "currency", "value": "450", "currency": "EUR"}
            }),
            OutputKind::Pdf {
                viewer_pages: 1,
                dpi: 72,
            },
        )
    };
    let first = render(make()).unwrap();
    let second = render(make()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.pages.len(), 1);
}

#[test]
fn errors_carry_no_text() {
    // An image whose bytes say PNG but are not one: an `image` error at the block.
    let mut req = request(
        template(json!([{"type": "spacer", "height": 1}, {"type": "image", "asset": "logo"}])),
        json!({}),
        pdf(),
    );
    req.assets.push(Asset {
        key: "logo".to_owned(),
        media_type: "image/png".to_owned(),
        data: b"\x89PNG\r\n\x1a\nnot really".to_vec(),
    });
    let error = render(req).unwrap_err();
    assert_eq!(
        error,
        RenderError {
            kind: ErrorKind::Image,
            pointer: Some("/body/1".to_owned())
        }
    );

    // A value that cannot be formatted: a `layout` error at the inline.
    let req = request(
        template(json!([{"type": "paragraph", "content": [{"type": "field", "path": "paid"}]}])),
        json!({"paid": {"type": "boolean", "value": true}}),
        pdf(),
    );
    assert_eq!(
        render(req).unwrap_err(),
        RenderError {
            kind: ErrorKind::Layout,
            pointer: Some("/body/0/content/0".to_owned())
        }
    );

    // No font: a `font` error.
    let mut req = request(template(json!([{"type": "divider"}])), json!({}), pdf());
    req.fonts = vec![FontFile {
        family: "noto-sans".to_owned(),
        data: b"not a font".to_vec(),
    }];
    assert_eq!(
        render(req).unwrap_err(),
        RenderError {
            kind: ErrorKind::Font,
            pointer: None
        }
    );

    // A template that is not one: a `layout` error with no pointer.
    let mut req = request(template(json!([])), json!({}), pdf());
    req.template = "{".to_owned();
    assert_eq!(
        render(req).unwrap_err(),
        RenderError {
            kind: ErrorKind::Layout,
            pointer: None
        }
    );
}

#[test]
fn a_preview_places_each_field_and_rasterizes_its_pages() {
    let req = request(
        template(json!([
            {"type": "fields", "rows": [{"label": [{"type": "text", "text": "Nummer"}], "value": [{"type": "field", "path": "number"}]}]},
            table()
        ])),
        json!({"number": {"type": "integer", "value": "1042"}, "lines": lines(3), "total": {"type": "currency", "value": "4.5", "currency": "EUR"}}),
        OutputKind::Preview {
            pages: vec![1, 7],
            dpi: 48,
        },
    );
    let output = render(req).unwrap();
    assert!(output.pdf.is_none());
    assert_eq!(output.page_count, 1);
    assert_eq!(output.pages.len(), 1, "a page past the last is left out");
    assert!(output.pages[0].png.starts_with(b"\x89PNG"));
    assert!(
        output
            .values
            .contains(&("/body/0/rows/0/value/0".to_owned(), "1.042".to_owned()))
    );
    assert!(
        output
            .values
            .contains(&("/body/1/columns/1/cell/0".to_owned(), "€\u{a0}0,50".to_owned())),
        "{:?}",
        output.values
    );
    assert!(output.values.contains(&(
        "/body/1/footer/0/cells/1/content/0".to_owned(),
        "€\u{a0}4,50".to_owned()
    )));
}

#[test]
fn a_large_page_is_rasterized_within_the_pixel_bound() {
    let mut t = template(json!([{"type": "paragraph", "content": [{"type": "text", "text": "Big"}]}]));
    t["page"] = json!({"size": {"width": 1000, "height": 1000}});
    let output = render(request(
        t,
        json!({}),
        OutputKind::Preview {
            pages: vec![1],
            dpi: 200,
        },
    ))
    .unwrap();
    let page = &output.pages[0];
    assert!(
        f64::from(page.width) * f64::from(page.height) <= MAX_PAGE_PIXELS * 1.001,
        "{} × {}",
        page.width,
        page.height
    );
}

#[test]
fn the_file_name_is_formatted() {
    let mut t = template(json!([{"type": "divider"}]));
    t["fileName"] = json!([{"type": "text", "text": "Factuur "}, {"type": "field", "path": "number"}]);
    let output = render(request(
        t,
        json!({"number": {"type": "integer", "value": "1042"}}),
        pdf(),
    ))
    .unwrap();
    assert_eq!(
        output.values,
        [
            ("/fileName/0".to_owned(), "Factuur ".to_owned()),
            ("/fileName/1".to_owned(), "1.042".to_owned())
        ]
    );
}

/// Kn-dev spec ops/ui-portability R29: rich text reaches the renderer as the subset only
/// (`render-values.v1` `richBlocks`): each block and mark renders as text, and a value outside the
/// subset (raw HTML, a quote, the `code` mark) is refused before anything is laid out.
#[test]
fn rich_text_renders_subset_only() {
    let body = json!([{"type": "richText", "path": "notes"}]);
    let subset = json!({"notes": {"type": "richText", "value": [
        {"type": "heading", "level": 2, "content": [{"type": "text", "text": "Voorwaarden"}]},
        {"type": "paragraph", "content": [
            {"type": "text", "text": "Betaal "},
            {"type": "text", "text": "nu", "marks": ["bold", "italic"]},
            {"type": "lineBreak"},
            {"type": "link", "href": "https://example.com/t", "content": [{"type": "text", "text": "<script>x</script>"}]}
        ]},
        {"type": "list", "ordered": false, "items": [[{"type": "paragraph", "content": [{"type": "text", "text": "een"}]}]]}
    ]}});
    let req = request(template(body.clone()), subset, pdf());
    let text = page_texts(&document(&req)).concat();
    for word in ["Voorwaarden", "Betaal", "nu", "<script>x</script>", "een"] {
        assert!(text.contains(word), "{word} renders as text: {text}");
    }
    assert!(render(req).is_ok());
    let outside = [
        json!({"type": "paragraph", "content": [{"type": "text", "text": "x", "marks": ["code"]}]}),
        json!({"type": "quote", "content": []}),
        json!({"type": "html", "value": "<p>x</p>"}),
        json!({"type": "paragraph", "content": [], "html": "<p>x</p>"}),
    ];
    for block in outside {
        let values = json!({"notes": {"type": "richText", "value": [block.clone()]}});
        assert!(
            render(request(template(body.clone()), values, pdf())).is_err(),
            "{block}"
        );
    }
}
