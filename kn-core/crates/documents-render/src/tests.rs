//! Renders of whole documents, natively, with kn-core's vendored fonts.

use serde_json::{Value as Json, json};
use typst::layout::{Frame, FrameItem};

use super::*;
use crate::forms::{Border, FieldKind, FormOutput, FormRequest, inspect, lay_out, render_form};

mod grid;
mod layout;
pub(crate) mod pdf;

use pdf::Source;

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
                {"type": "paragraph", "content": [{"type": "generatedAt", "format": {"kind": "datetime", "dateForm": "long", "time": true}}]},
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

// ----- Form PDFs (spec p6/17) -----

fn form_request(source: Vec<u8>, items: Vec<Json>) -> FormRequest {
    FormRequest {
        source,
        items: json!({ "items": items }).to_string(),
        signature: None,
        fonts: FONTS[..1]
            .iter()
            .map(|(family, data)| FontFile {
                family: (*family).to_owned(),
                data: data.to_vec(),
            })
            .collect(),
        locale: "en_US".to_owned(),
        now: "2026-12-28T10:15:00+01:00".to_owned(),
        title: "Certificate #[x]".to_owned(),
        output: pdf(),
    }
}

/// One item at `place`: `[x, y, width, height]` on page 1.
fn item(field: Option<&str>, place: [f64; 4], content: Json) -> Json {
    let [x, y, width, height] = place;
    json!({
        "field": field, "cells": null, "lines": 1, "align": "start", "content": content,
        "place": {"page": 1, "x": x, "y": y, "width": width, "height": height}
    })
}

fn value(text: &str) -> Json {
    json!({"type": "value", "value": {"type": "text", "value": text}, "format": null})
}

fn comb(mut item: Json, cells: u32) -> Json {
    item["place"]["border"] = json!("comb");
    item["cells"] = json!(cells);
    item
}

fn form(source: Vec<u8>, items: Vec<Json>) -> Result<FormOutput, RenderError> {
    render_form(form_request(source, items))
}

/// A drawn text: its characters and its ink's box, `[left, top, right, bottom]`.
type Ink = (String, [f64; 4]);

fn inks(frame: &Frame, (x, y): (f64, f64), out: &mut Vec<Ink>) {
    for (position, item) in frame.items() {
        let (x, y) = (x + position.x.to_pt(), y + position.y.to_pt());
        match item {
            FrameItem::Group(group) => {
                let moved = (x + group.transform.tx.to_pt(), y + group.transform.ty.to_pt());
                inks(&group.frame, moved, out);
            }
            FrameItem::Text(text) if !text.text.trim().is_empty() => {
                // Its y runs up from the baseline: `min` is the lower edge.
                let ink = text.bbox();
                out.push((
                    text.text.to_string(),
                    [
                        x + ink.min.x.to_pt(),
                        y + ink.max.y.to_pt(),
                        x + ink.max.x.to_pt(),
                        y + ink.min.y.to_pt(),
                    ],
                ));
            }
            _ => {}
        }
    }
}

/// The texts the renderer places on page 1, and the fields that overflow.
fn placed(items: Vec<Json>) -> (Vec<Ink>, Vec<String>) {
    let (laid_out, _) = lay_out(form_request(Source::default().bytes(), items)).unwrap();
    let mut out = Vec::new();
    inks(&laid_out.document.pages()[0].frame, (0.0, 0.0), &mut out);
    (out, laid_out.overflow)
}

fn inside(ink: &[f64; 4], [x, y, width, height]: [f64; 4]) -> bool {
    const SLACK: f64 = 0.01;
    ink[0] >= x - SLACK && ink[1] >= y - SLACK && ink[2] <= x + width + SLACK && ink[3] <= y + height + SLACK
}

fn error(result: Result<FormOutput, RenderError>) -> (ErrorKind, Option<String>) {
    match result {
        Ok(output) => panic!(
            "it rendered: {} pages, overflow {:?}",
            output.page_count, output.overflow
        ),
        Err(error) => (error.kind, error.pointer),
    }
}

/// The pixel at a point of a page image made at 72 dpi.
fn pixel(png: &[u8], x: u32, y: u32) -> [u8; 3] {
    let pixmap = tiny_skia::Pixmap::decode_png(png).unwrap();
    let color = pixmap.pixel(x, y).unwrap();
    [color.red(), color.green(), color.blue()]
}

/// R20: the finished PDF of a source full of scripts, links and form fields has none, its page and
/// the placed text are in it, and it is a PDF a reader opens.
#[test]
fn form_page_carries_no_active_content() {
    let link = "<</Type/Annot/Subtype/Link/Rect[0 0 50 50]/A<</S/URI/URI(https://example.com/)>>>>";
    let script = "<</S/JavaScript/JS(app.alert\\(1\\))>>";
    let source = Source {
        catalog: "/OpenAction 8 0 R/AcroForm<</Fields[6 0 R]/XFA(x)>>/Names<</JavaScript<</Names[(a) 8 0 R]>>>>".into(),
        page: "/Annots[6 0 R 7 0 R]/AA<</O 8 0 R>>".into(),
        extra: [pdf::SCRIPTED_WIDGET, link, script]
            .map(|o| o.as_bytes().to_vec())
            .into(),
        ..Source::default()
    };
    let output = form(
        source.bytes(),
        vec![item(Some("name"), [60.0, 40.0, 200.0, 20.0], value("Ada Lovelace"))],
    )
    .unwrap();
    assert_eq!(
        (output.page_count, output.overflow.len(), output.missing_glyphs),
        (1, 0, 0)
    );
    let bytes = output.pdf.unwrap();
    let find = |needle: &str| bytes.windows(needle.len()).any(|window| window == needle.as_bytes());
    for active in [
        "JavaScript",
        "/Annot",
        "/AcroForm",
        "/OpenAction",
        "/AA",
        "/URI",
        "/XFA",
        "/Widget",
        "/StructTreeRoot",
    ] {
        assert!(!find(active), "{active} is in the PDF");
    }
    let read = inspect(bytes).unwrap();
    assert_eq!(read.pages, [pdf::PAGE]);
    assert!(read.fields.is_empty());
}

/// R20: what a page's resources smuggle into the file is found by what it is, wherever it hides and
/// however its name is written; an innocent resource that is only named like one passes.
#[test]
fn script_in_page_resources_is_refused() {
    let with = |resources: &str, extra: &[&str]| {
        let source = Source {
            resources: resources.into(),
            extra: extra.iter().map(|o| o.as_bytes().to_vec()).collect(),
            ..Source::default()
        };
        form(source.bytes(), Vec::new())
    };
    let deep = format!("/Properties<</D {}{}>>", "[".repeat(60), "]".repeat(60));
    let active: &[(&str, &[&str])] = &[
        ("/Properties<</Q<</S/JavaScript/JS(app.alert\\(2\\))>>>>", &[]),
        ("/Properties<</Q<</S/J#61vaScript/JS(x)>>>>", &[]),
        ("/Properties<</Q<</S 6 0 R/JS(x)>>>>", &["/JavaScript"]),
        ("/Properties<</Q[[<</S/URI/URI(https://example.com/)>>]]>>", &[]),
        ("/Properties<</Q 6 0 R>>", &["<</S/Launch/F(x)>>"]),
        ("/Properties<</Q 6 0 R>>", &[pdf::SCRIPTED_WIDGET]),
        ("/Properties<</Q<</Subtype/Text/Rect[0 0 9 9]>>>>", &[]),
        ("/Properties<</Q<</Type/Filespec/F(x)>>>>", &[]),
        (
            "/Properties<</Q 6 0 R>>",
            &["<</Type/EmbeddedFile/Length 1>>stream\nx\nendstream"],
        ),
        ("/Properties<</Q<</Type/OCG/Name(Hidden)>>>>", &[]),
        ("/Properties<</Q<</Type/OCMD>>>>", &[]),
        (
            "/XObject<</X 6 0 R>>",
            &["<</Type/XObject/Subtype/PS/Length 9>>stream\n(x) print\nendstream"],
        ),
        (&deep, &[]),
    ];
    for (resources, extra) in active {
        assert_eq!(
            error(with(resources, extra)),
            (ErrorKind::Active, None),
            "{resources} {extra:?}"
        );
    }
    // The page itself, as a property of its own resources: its script comes along.
    let own_page = Source {
        page: "/Annots[6 0 R]".into(),
        resources: "/Properties<</P 3 0 R>>".into(),
        extra: vec![pdf::SCRIPTED_WIDGET.as_bytes().to_vec()],
        ..Source::default()
    };
    assert_eq!(error(form(own_page.bytes(), Vec::new())), (ErrorKind::Active, None));

    for innocent in [
        "/Properties<</JavaScript<</MCID 1>>/JS<</Kind/URI>>/AA<</MCID 2>>>>",
        "/Properties<</W<</Type/Pagination/Subtype/Watermark/BBox[0 0 9 9]>>>>",
        "/ExtGState<</Link<</Type/ExtGState/CA .5>>>>",
    ] {
        assert!(with(innocent, &[]).is_ok(), "{innocent}");
    }
}

/// R2, R27: a file no form can use is `source` in both exports, never a panic; one locked only by an
/// owner password is accepted.
#[test]
fn inspect_damaged_and_hostile_files() {
    let whole = Source::default().bytes();
    let layers = Source {
        catalog: "/OCProperties<</OCGs[6 0 R]/D<</OFF[6 0 R]>>>>".into(),
        extra: vec![b"<</Type/OCG/Name(Hidden)>>".to_vec()],
        ..Source::default()
    };
    let no_pages = |kids: &str| {
        let pages = format!("<</Type/Pages/Kids[{kids}]/Count 0>>").into_bytes();
        pdf::file("1.7", &[b"<</Type/Catalog/Pages 2 0 R>>".to_vec(), pages], "")
    };
    let huge = Source {
        page: "/CropBox[0 0 99999 99999]/MediaBox[0 0 99999 99999]".into(),
        ..Source::default()
    };
    let refused = [
        ("nothing", Vec::new()),
        ("not a PDF", b"hello".to_vec()),
        ("a PNG", png()),
        ("only a header", b"%PDF-1.7\n".to_vec()),
        ("cut before its page", whole[..60].to_vec()),
        ("layers", layers.bytes()),
        ("no pages", no_pages("")),
        ("a page that is not there", no_pages("9 0 R")),
        ("a page past the PDF's limit", huge.bytes()),
        ("a password to open", pdf::encrypted(true)),
    ];
    for (what, bytes) in refused {
        assert_eq!(inspect(bytes.clone()).unwrap_err().kind, ErrorKind::Source, "{what}");
        assert_eq!(error(form(bytes, Vec::new())), (ErrorKind::Source, None), "{what}");
    }

    let locked = pdf::encrypted(false);
    assert_eq!(inspect(locked.clone()).unwrap().pages, [pdf::PAGE]);
    assert!(form(locked, Vec::new()).unwrap().pdf.is_some());

    // A field tree that loops, one nested too deep and one too long all end.
    let looped = Source::form(1, &["<</T(a)/FT/Tx/Kids[7 0 R]>>", "<</T(b)/Kids[6 0 R]>>"]);
    assert!(inspect(looped.bytes()).unwrap().fields.is_empty());
    let nested: Vec<String> = (0..200).map(|i| format!("<</T(a)/Kids[{} 0 R]>>", i + 7)).collect();
    let nested: Vec<&str> = nested.iter().map(String::as_str).collect();
    assert!(inspect(Source::form(1, &nested).bytes()).unwrap().fields.is_empty());
    let many = vec!["<</T(a)/FT/Tx/Rect[0 0 9 9]>>"; forms::MAX_FIELDS + 5];
    let fields = inspect(Source::form(many.len(), &many).bytes()).unwrap().fields;
    assert_eq!(fields.len(), forms::MAX_FIELDS);
}

/// R3, `place`: a text shrinks to 6 pt to stay in its box; one that still does not fit is named
/// once, by its width or by its height.
#[test]
fn text_shrinks_into_its_box_and_overflow_is_named_once() {
    let wide = [20.0, 20.0, 120.0, 14.0];
    let tight = [20.0, 60.0, 60.0, 14.0];
    let low = [20.0, 100.0, 120.0, 7.0];
    let tall = [200.0, 20.0, 60.0, 40.0];
    let mut wrapped = item(Some("d"), tall, value("one two three four five six"));
    wrapped["lines"] = json!(3);
    let accents = [200.0, 80.0, 60.0, 9.0];
    let (texts, overflow) = placed(vec![
        item(Some("a"), wide, value("Ada Lovelace")),
        item(Some("b"), tight, value("Ada King Lovelace")),
        item(Some("c"), low, value("Agjpq")),
        wrapped,
        item(Some("e"), accents, value("ẪỒǺgjy")),
    ]);
    assert_eq!(overflow, Vec::<String>::new());
    let of = |text: &str| texts.iter().find(|(t, _)| t.contains(text)).unwrap().1;
    for (text, place) in [
        ("Ada L", wide),
        ("Ada K", tight),
        ("Agjpq", low),
        ("one", tall),
        ("six", tall),
        ("Ẫ", accents),
    ] {
        assert!(inside(&of(text), place), "{text}: {:?} in {place:?}", of(text));
    }
    let height = |text: &str| of(text)[3] - of(text)[1];
    assert!(height("Ada K") < height("Ada L"), "the tight one is smaller");

    let mut long_word = item(Some("word"), tall, value("incomprehensibilities"));
    long_word["lines"] = json!(3);
    let mut long_text = item(Some("text"), tall, value(&"many words ".repeat(20)));
    long_text["lines"] = json!(3);
    let (_, overflow) = placed(vec![
        item(Some("width"), tight, value(&"W".repeat(40))),
        item(Some("height"), [20.0, 60.0, 60.0, 4.0], value("x")),
        item(Some("width"), tight, value(&"W".repeat(40))),
        item(Some("breaks"), low, value("a\nb\nc")),
        long_word,
        long_text,
        item(Some("fits"), wide, value("x")),
    ]);
    assert_eq!(overflow, ["width", "height", "breaks", "word", "text"]);

    // A date or a typed name has no field to name, so it fails the render.
    let signed_on = item(None, tight, value(&"W".repeat(40)));
    let result = form(Source::default().bytes(), vec![signed_on]);
    assert_eq!(error(result), (ErrorKind::Layout, Some("/items/0".to_owned())));
}

/// `place.border: comb`: a character per cell, from the side the field is aligned to; more
/// characters than cells overflow.
#[test]
fn comb_puts_one_character_in_each_cell() {
    let place = [100.0, 50.0, 90.0, 14.0];
    let cell = |k: f64| [100.0 + 10.0 * k, 50.0, 10.0, 14.0];
    for (align, first) in [("start", 0.0), ("center", 2.0), ("end", 5.0)] {
        let mut item = comb(item(Some("n"), place, value("W2ji")), 9);
        item["align"] = json!(align);
        let (texts, overflow) = placed(vec![item]);
        assert!(overflow.is_empty(), "{align}");
        let characters: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(characters, ["W", "2", "j", "i"], "{align}");
        for (k, (text, ink)) in texts.iter().enumerate() {
            assert!(inside(ink, cell(first + k as f64)), "{align} {text}: {ink:?}");
        }
    }
    let (_, overflow) = placed(vec![
        comb(item(Some("full"), place, value("123456789")), 9),
        comb(item(Some("over"), place, value("1234567890")), 9),
        comb(item(Some("narrow"), place, value("W")), 40),
    ]);
    assert_eq!(overflow, ["over", "narrow"]);
    // A comb without a number of cells cannot be drawn.
    let mut no_cells = comb(item(Some("n"), place, value("1")), 9);
    no_cells["cells"] = json!(null);
    let result = form(Source::default().bytes(), vec![no_cells]);
    assert_eq!(error(result), (ErrorKind::Layout, Some("/items/0".to_owned())));
}

/// A PNG of one blue pixel.
fn png() -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(1, 1).unwrap();
    pixmap.fill(tiny_skia::Color::from_rgba8(0, 0, 255, 255));
    pixmap.encode_png().unwrap()
}

/// Borders, marks and the signature are drawn in their boxes, over the source's page.
#[test]
fn borders_marks_and_the_signature_are_drawn() {
    let mut framed = item(Some("a"), [100.0, 10.0, 40.0, 20.0], Json::Null);
    framed["place"]["border"] = json!("box");
    let items = vec![
        framed,
        comb(item(Some("b"), [200.0, 10.0, 40.0, 20.0], Json::Null), 2),
        item(Some("c"), [300.0, 10.0, 20.0, 20.0], json!({"type": "mark"})),
        item(None, [100.0, 120.0, 60.0, 20.0], json!({"type": "signature"})),
    ];
    let mut request = form_request(Source::default().bytes(), items.clone());
    request.signature = Some(png());
    request.output = OutputKind::Preview {
        pages: vec![1, 2],
        dpi: 72,
    };
    let output = render_form(request.clone()).unwrap();
    assert_eq!((output.pdf, output.page_count, output.pages.len()), (None, 1, 1));
    let page = &output.pages[0];
    assert_eq!((page.width, page.height), (400, 200));
    let at = |x, y| pixel(&page.png, x, y);
    let white = [255, 255, 255];
    // The source's red bar, at 20 20 from the bottom.
    assert_eq!(at(30, 175), [255, 0, 0]);
    assert!(
        at(120, 10) != white && at(100, 20) != white && at(120, 20) == white,
        "a frame"
    );
    assert!(at(220, 20) != white || at(219, 20) != white, "a line between the cells");
    assert_eq!(at(210, 20), white);
    assert!(at(310, 20) != white && at(310, 13) == white, "a cross");
    // A square image in a box three times as wide: in its middle, whole.
    assert_eq!([at(130, 130), at(105, 130), at(155, 130)], [[0, 0, 255], white, white]);

    // No image, one that is no PNG, and one that is damaged.
    let mut unsigned = request.clone();
    unsigned.signature = None;
    assert_eq!(
        error(render_form(unsigned)),
        (ErrorKind::Image, Some("/items/3".to_owned()))
    );
    let mut other = request.clone();
    other.signature = Some(b"GIF89a".to_vec());
    assert_eq!(error(render_form(other)), (ErrorKind::Image, None));
    let mut damaged = request;
    damaged.signature = Some(png()[..20].to_vec());
    assert_eq!(
        error(render_form(damaged)),
        (ErrorKind::Image, Some("/items/3".to_owned()))
    );
}

/// R37: a widget's box is where the reader sees it, on a page that is rotated, cropped or both.
#[test]
fn widget_boxes_follow_the_displayed_page() {
    // At 60 140 260 160 of a page of 400 by 200.
    for (page, size, [x, y, width, height]) in [
        ("", (400.0, 200.0), [60.0, 40.0, 200.0, 20.0]),
        ("/Rotate 90", (200.0, 400.0), [140.0, 60.0, 20.0, 200.0]),
        ("/Rotate 180", (400.0, 200.0), [140.0, 140.0, 200.0, 20.0]),
        ("/Rotate 270", (200.0, 400.0), [40.0, 140.0, 20.0, 200.0]),
        ("/CropBox[40 60 340 180]", (300.0, 120.0), [20.0, 20.0, 200.0, 20.0]),
        (
            "/Rotate 90/CropBox[40 60 340 180]",
            (120.0, 300.0),
            [80.0, 20.0, 20.0, 200.0],
        ),
    ] {
        let mut source = Source::form(1, &[pdf::SCRIPTED_WIDGET]);
        source.page.push_str(page);
        let read = inspect(source.bytes()).unwrap();
        assert_eq!(read.pages, [size], "{page}");
        let widget = &read.fields[0].widgets[0];
        assert_eq!(widget.page, Some(1));
        assert_eq!(
            [widget.x, widget.y, widget.width, widget.height],
            [x, y, width, height],
            "{page}"
        );
        // The drawn page has the same size, so a place in that box is on it.
        let output = form(
            source.bytes(),
            vec![item(Some("name"), [x, y, width, height], value("x"))],
        )
        .unwrap();
        assert_eq!(inspect(output.pdf.unwrap()).unwrap().pages, [size], "{page}");
    }
}

/// R37: kinds, flags, tooltips, options, and a widget's own border.
#[test]
fn inspect_reads_fields_and_their_borders() {
    let read = inspect(
        Source::form(
            7,
            &[
                "<</T(top)/Kids[13 0 R 14 0 R]>>",
                "<</T(notes)/FT/Tx/Ff 4099/TU(\\376\\377\\000N\\000o)/Rect[0 0 9 9]/MK<</BC[0 0 1]>>>>",
                "<</T(ssn)/FT/Tx/Ff 16777216/MaxLen 9/Rect[0 0 9 9]/MK<</BC[0]>>/BS<</W 1>>>>",
                "<</T(state)/FT/Ch/Opt[(CA)[(NY)(New York)]]/Rect[0 0 9 9]/MK<</BC[0]>>/BS<</W 0>>>>",
                "<</T(ok)/FT/Btn/Rect[0 0 9 9]/MK<</BC[1 1 1]>>/AP<</N<</Off 4 0 R/Yes 4 0 R>>>>>>",
                "<</T(sig)/FT/Sig/Rect[0 0 9 9]/MK<</BC[]>>>>",
                "<</T(go)/FT/Btn/Ff 65536/Rect[0 0 9 9]>>",
                "<</T(first)/FT/Tx/TU( First\\220s )/Rect[0 0 9 9]>>",
                "<</T(last)/FT/Tx/MaxLen 20/Rect[0 0 9 9]/MK<</BC[0]>>/Border[0 0 0]>>",
            ],
        )
        .bytes(),
    )
    .unwrap();
    let names: Vec<&str> = read.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["top.first", "top.last", "notes", "ssn", "state", "ok", "sig", "go"]
    );
    let of = |name: &str| read.fields.iter().find(|f| f.name == name).unwrap();
    let kinds: Vec<FieldKind> = read.fields.iter().skip(2).map(|f| f.kind).collect();
    assert_eq!(
        kinds,
        [
            FieldKind::Text,
            FieldKind::Text,
            FieldKind::Choice,
            FieldKind::Checkbox,
            FieldKind::Signature,
            FieldKind::Other
        ]
    );
    let borders: Vec<Border> = read.fields.iter().map(|f| f.widgets[0].border).collect();
    let none = Border::None;
    assert_eq!(borders, [none, none, Border::Box, Border::Comb, none, none, none, none]);
    let notes = of("notes");
    assert!(notes.read_only && notes.required && notes.multiline);
    assert_eq!(notes.label.as_deref(), Some("No"));
    assert_eq!(of("top.first").label.as_deref(), Some("First’s"));
    assert_eq!((of("ssn").max_length, of("top.last").max_length), (Some(9), Some(20)));
    assert!(!of("ssn").required && !of("ssn").read_only && !of("ssn").multiline);
    assert_eq!(of("state").options, ["CA", "New York"]);
    assert_eq!(of("ok").widgets[0].on_value.as_deref(), Some("Yes"));
}

/// R37: a radio group is one field with a box and an on value per choice; checkboxes that only look
/// like a group stay apart.
#[test]
fn inspect_reads_radio_groups_as_one_field() {
    let read = inspect(
        Source::form(
            2,
            &[
                "<</T(status)/FT/Btn/Ff 49152/TU(Filing status)/Kids[8 0 R 9 0 R 10 0 R]>>",
                "<</T(c1[1])/FT/Btn/Rect[0 0 9 9]/AP<</D<</2 4 0 R/Off 4 0 R>>>>>>",
                "<</Subtype/Widget/Parent 6 0 R/Rect[10 180 20 190]/AP<</N<</single 4 0 R/Off 4 0 R>>>>>>",
                "<</Subtype/Widget/Parent 6 0 R/Rect[10 160 20 170]/AP<</N<</Off 4 0 R/joint 4 0 R>>>>>>",
                "<</Subtype/Widget/Parent 6 0 R/Rect[10 140 20 150]/AP<</N<</h#C3#A9ad 4 0 R>>>>>>",
            ],
        )
        .bytes(),
    )
    .unwrap();
    assert_eq!(read.fields.len(), 2);
    let group = &read.fields[0];
    assert_eq!((group.name.as_str(), group.kind), ("status", FieldKind::Radio));
    assert_eq!(group.label.as_deref(), Some("Filing status"));
    let boxes: Vec<(f64, Option<&str>)> = group.widgets.iter().map(|w| (w.y, w.on_value.as_deref())).collect();
    assert_eq!(boxes.len(), 3);
    assert_eq!(boxes[..2], [(10.0, Some("single")), (30.0, Some("joint"))]);
    assert_eq!(boxes[2].0, 50.0);
    assert!(boxes[2].1.is_some());
    assert_eq!(
        (read.fields[1].name.as_str(), read.fields[1].kind),
        ("c1[1]", FieldKind::Checkbox)
    );
    assert_eq!(read.fields[1].widgets[0].on_value.as_deref(), Some("2"));
}

/// §4: a 2.0 source is exported as 2.0, any other as 1.7.
#[test]
fn a_pdf_2_source_gives_a_pdf_2() {
    for (version, header) in [("1.4", "%PDF-1.7"), ("1.7", "%PDF-1.7"), ("2.0", "%PDF-2.0")] {
        let source = Source {
            version,
            ..Source::default()
        };
        let output = form(source.bytes(), Vec::new()).unwrap();
        assert!(output.pdf.unwrap().starts_with(header.as_bytes()), "{version}");
    }
}

/// C19: a value, a title and a comb's characters are text, whatever Typst would make of them; each
/// value is formatted by its type and the request's locale.
#[test]
fn form_values_stay_text_and_are_formatted() {
    let markup = "#panic() *b* $x$ \\ \"q\" ] //";
    let place = [10.0, 10.0, 300.0, 14.0];
    let at = |y: f64| [10.0, y, 100.0, 14.0];
    let typed = |value: Json, format: Json| json!({"type": "value", "value": value, "format": format});
    let (texts, overflow) = placed(vec![
        item(Some("a"), place, value(markup)),
        comb(item(Some("b"), at(30.0), value("#x]")), 3),
        item(
            Some("c"),
            at(50.0),
            typed(
                json!({"type": "currency", "value": "1234.5", "currency": "USD"}),
                Json::Null,
            ),
        ),
        item(
            Some("d"),
            at(70.0),
            typed(
                json!({"type": "date", "value": "2027-02-01"}),
                json!({"kind": "date", "dateForm": "short"}),
            ),
        ),
    ]);
    assert!(overflow.is_empty());
    let drawn: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(drawn, [markup, "#", "x", "]", "$1,234.50", "2/1/27"]);

    let mut japanese = form_request(Source::default().bytes(), vec![item(Some("a"), place, value("日本"))]);
    japanese.output = pdf();
    assert_eq!(render_form(japanese).unwrap().missing_glyphs, 2);
}

/// The contract's vector draws, whole.
#[test]
fn the_form_contract_vector_renders() {
    let mut request = form_request(Source::default().bytes(), Vec::new());
    request.items =
        include_str!("../../../../kn-protocol/schemas/documents/examples/form-render/certificate.json").to_owned();
    request.signature = Some(png());
    let output = render_form(request).unwrap();
    assert!(output.pdf.is_some() && output.overflow.is_empty());
}

/// An item off its page, on no page, of a type with no text, or of no known shape is refused.
#[test]
fn form_items_are_checked() {
    let on_page = [10.0, 10.0, 20.0, 14.0];
    let mut page_2 = item(Some("a"), on_page, value("x"));
    page_2["place"]["page"] = json!(2);
    let mut page_0 = page_2.clone();
    page_0["place"]["page"] = json!(0);
    let rich = json!({"type": "value", "value": {"type": "richText", "value": []}, "format": null});
    for bad in [
        item(Some("a"), [390.0, 10.0, 20.0, 14.0], value("x")),
        item(Some("a"), [10.0, 190.0, 20.0, 14.0], value("x")),
        item(Some("a"), [-1.0, 10.0, 20.0, 14.0], value("x")),
        item(Some("a"), [10.0, 10.0, 0.0, 14.0], value("x")),
        page_2,
        page_0,
        item(Some("a"), on_page, rich),
    ] {
        let good = item(Some("b"), on_page, value("x"));
        let result = form(Source::default().bytes(), vec![good, bad.clone()]);
        assert_eq!(error(result), (ErrorKind::Layout, Some("/items/1".to_owned())), "{bad}");
    }
    let unknown = item(Some("a"), on_page, json!({"type": "typst", "source": "x"}));
    assert_eq!(
        error(form(Source::default().bytes(), vec![unknown])),
        (ErrorKind::Layout, None)
    );
    let mut no_fonts = form_request(Source::default().bytes(), Vec::new());
    no_fonts.fonts.clear();
    assert_eq!(error(render_form(no_fonts)), (ErrorKind::Font, None));
}

/// C18: the same request gives the same bytes.
#[test]
fn the_same_form_gives_the_same_bytes() {
    let items = || vec![item(Some("a"), [10.0, 10.0, 90.0, 14.0], value("x"))];
    let first = form(Source::default().bytes(), items()).unwrap();
    assert_eq!(first, form(Source::default().bytes(), items()).unwrap());
}
