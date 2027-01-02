//! A form's layout: its answer boxes, and what leaves its place (kn-dev spec p6/18, part B).

use super::grid::{arimo, fills, lines, mm, near, page_of, paragraph, text};
use super::*;
use crate::extent::{AnswerBox, Reason};

const LONG: &str = "Acknowledgementofreceiptandreturnofthegoods";

fn signature() -> Json {
    json!({"type": "signature", "height": 12, "width": 40})
}

/// A layout of `body` and, after it, the signature every layout has.
fn layout(body: Json) -> Request {
    let mut blocks = body.as_array().unwrap().clone();
    blocks.push(signature());
    let mut request = arimo(page_of(Json::Array(blocks)), json!({}));
    request.assets = vec![Asset {
        key: "logo".to_owned(),
        media_type: "image/png".to_owned(),
        data: png(),
    }];
    request
}

fn drawn(request: Request) -> Output {
    render(request).unwrap()
}

fn grid_of(columns: Json, row: Json) -> Json {
    json!({"type": "grid", "columns": columns, "rows": [row]})
}

fn rect(b: &AnswerBox) -> [f64; 4] {
    [b.x, b.y, b.width, b.height]
}

/// R14, R17: each box is where the page has its room, and a form drawn over the layout's own PDF puts
/// its frame there.
#[test]
fn boxes_match_where_a_form_draws() {
    let bare = json!({"top": 0, "right": 0, "bottom": 0, "left": 0});
    let request = layout(json!([
        grid_of(
            json!([{"mm": 30}, {"fr": 1}]),
            json!({"height": {"exact": 20}, "cells": [
                {"padding": bare, "fill": {"color": "#ff0000"}, "blocks": [{"type": "answer", "field": "name", "height": 20}]},
                {"padding": bare, "align": "end", "verticalAlign": "bottom", "blocks": [
                    {"type": "answer", "field": "city", "height": 5, "width": 20, "border": "comb"}]}
            ]})
        ),
        {"type": "columns", "gap": 10, "columns": [
            {"blocks": [{"type": "signedOn", "height": 6}]},
            {"blocks": [{"type": "paragraph", "content": [{"type": "answerMark", "field": "agreed", "size": 10}, text(" Agreed")]}]}
        ]},
        {"type": "pageBreak"}
    ]));
    let output = drawn(request.clone());
    assert!(output.overflows.is_empty(), "{:?}", output.overflows);
    let at: Vec<(&str, u32)> = output.boxes.iter().map(|b| (b.pointer.as_str(), b.page)).collect();
    assert_eq!(
        at,
        [
            ("/body/0/rows/0/cells/0/blocks/0", 1),
            ("/body/0/rows/0/cells/1/blocks/0", 1),
            ("/body/1/columns/0/blocks/0", 1),
            ("/body/1/columns/1/blocks/0/content/0", 1),
            ("/body/3", 2),
        ]
    );
    let boxes: Vec<[f64; 4]> = output.boxes.iter().map(rect).collect();
    let same = |found: [f64; 4], expected: [f64; 4]| {
        for (a, b) in found.into_iter().zip(expected) {
            near(a, b);
        }
    };
    // As wide as its cell; its own width, at the cell's end and bottom.
    same(boxes[0], [mm(10.0), mm(10.0), mm(30.0), mm(20.0)]);
    same(boxes[1], [mm(70.0), mm(25.0), mm(20.0), mm(5.0)]);
    near(boxes[2][2], mm(35.0));
    near(boxes[2][3], mm(6.0));
    same([0.0, 0.0, boxes[3][2], boxes[3][3]], [0.0, 0.0, 10.0, 10.0]);
    same(boxes[4], [mm(10.0), mm(10.0), mm(40.0), mm(12.0)]);

    // The first box is its cell, which the page fills; the marks themselves are not drawn.
    let (document, _) = grid::laid_out(&request);
    let filled = fills(&document);
    assert_eq!(filled.len(), 1);
    let (x, y, width, height, _) = filled[0];
    same([x, y, width, height], boxes[0]);

    // A form over the layout's PDF frames the same rectangles.
    let source = output.pdf.unwrap();
    let inspected = inspect(source.clone()).unwrap();
    assert_eq!(inspected.pages.len(), 2);
    let items = output.boxes[..3]
        .iter()
        .map(|b| {
            let mut framed = item(Some("a"), rect(b), Json::Null);
            framed["place"]["border"] = json!("box");
            framed
        })
        .collect();
    let (form, _) = lay_out(form_request(source, items)).unwrap();
    let frames = grid::strokes(&form.document);
    assert_eq!(frames.len(), 3);
    for (found, expected) in frames.into_iter().zip(&boxes) {
        // The frame's stroke lies inside its box.
        let [x, y, width, height] = found;
        let inset = x - expected[0];
        assert!((0.0..1.0).contains(&inset));
        same(
            [x, y, width, height],
            [
                expected[0] + inset,
                expected[1] + inset,
                expected[2] - 2.0 * inset,
                expected[3] - 2.0 * inset,
            ],
        );
    }
}

/// R14: a box never splits, so one that does not fit goes to the next page whole.
#[test]
fn a_box_is_never_split() {
    let output = drawn(layout(json!([
        {"type": "spacer", "height": 60},
        {"type": "answer", "field": "remarks", "height": 30}
    ])));
    assert_eq!(output.boxes.len(), 2);
    assert_eq!(output.boxes[0].page, 2);
    near(output.boxes[0].height, mm(30.0));
    assert!(output.overflows.is_empty());
}

/// R16: every way a node leaves its place, static text and the statement included (spike S1's cases).
#[test]
fn every_way_off_the_page_is_named() {
    let cell = json!([{"mm": 30}]);
    let answer = |height: f64, width: Json| json!({"type": "answer", "field": "a", "height": height, "width": width});
    let in_cell = |blocks: Json| json!([grid_of(cell.clone(), json!({"cells": [{"blocks": blocks}]}))]);
    for (what, body, at, reason) in [
        (
            "a statement in one long word",
            json!([paragraph(&LONG.repeat(3))]),
            "/body/0",
            Reason::Page,
        ),
        (
            "an item of a list",
            json!([{"type": "list", "ordered": false, "items": [{"content": [text(&LONG.repeat(3))]}]}]),
            "/body/0",
            Reason::Page,
        ),
        (
            "an image past the page",
            json!([{"type": "image", "asset": "logo", "width": {"mm": 95}}]),
            "/body/0",
            Reason::Page,
        ),
        (
            "a box wider than the page",
            json!([answer(5.0, json!(95))]),
            "/body/0",
            Reason::Page,
        ),
        (
            "a box taller than the page",
            json!([answer(120.0, Json::Null)]),
            "/body/0",
            Reason::Page,
        ),
        (
            "a box below the body",
            json!([answer(85.0, Json::Null)]),
            "/body/0",
            Reason::Margin,
        ),
        (
            "a box wider than its cell",
            in_cell(json!([answer(5.0, json!(40))])),
            "/body/0/rows/0/cells/0/blocks/0",
            Reason::Cell,
        ),
        (
            "a word wider than its cell",
            in_cell(json!([paragraph(LONG)])),
            "/body/0/rows/0/cells/0/blocks/0",
            Reason::Cell,
        ),
        (
            "a word wider than its column",
            json!([{"type": "columns", "columns": [{"blocks": [paragraph(LONG)]}, {"blocks": [paragraph("x")]}, {"blocks": []}]}]),
            "/body/0/columns/0/blocks/0",
            Reason::Cell,
        ),
    ] {
        let output = drawn(layout(body));
        assert_eq!(grid::named(&output.overflows), [(at, reason)], "{what}");
    }

    // A header is held to its margin, and so is a footer, without a grid too.
    for part in ["header", "footer"] {
        let mut request = layout(json!([paragraph("x")]));
        let mut template: Json = serde_json::from_str(&request.template).unwrap();
        template[part] = json!([
            paragraph("one"),
            paragraph("two"),
            paragraph("three"),
            paragraph("four")
        ]);
        request.template = template.to_string();
        let output = drawn(request);
        assert!(!output.overflows.is_empty(), "{part}");
        for (pointer, reason) in &output.overflows {
            assert!(pointer.starts_with(&format!("/{part}/")), "{pointer}");
            assert!(matches!(reason, Reason::Margin | Reason::Page), "{pointer}: {reason:?}");
        }
    }

    // Ordinary text is in its place: descenders on the last line, a letter that hangs left.
    let words = "jumping quickly ".repeat(150);
    let output = drawn(layout(json!([paragraph(&words)])));
    assert!(output.page_count > 1);
    assert_eq!(output.overflows, BTreeMap::new());

    // A document is no layout: its text in no cell is not judged, and it has no box.
    let document = arimo(page_of(json!([paragraph(&LONG.repeat(3))])), json!({}));
    let output = drawn(document);
    assert_eq!((output.overflows.len(), output.boxes.len()), (0, 0));
}

/// R14: an answer mark is a drawn square, empty, and its room is where the cross goes.
#[test]
fn an_answer_mark_is_an_empty_square() {
    let request = layout(json!([{"type": "paragraph", "content": [{"type": "answerMark", "field": "agreed"}]}]));
    let (document, _) = grid::laid_out(&request);
    assert!(lines(&document).is_empty(), "no cross");
    let squares = grid::strokes(&document);
    assert_eq!(squares.len(), 1);
    let output = drawn(request);
    let [x, y, width, height] = rect(&output.boxes[0]);
    near(width, 8.0);
    near(height, 8.0);
    let [left, top, side, _] = squares[0];
    assert!(left >= x && top >= y && left + side <= x + width && side > 7.0);
}

/// The contract's example lays out on one page with every box, twice to the same bytes.
#[test]
fn the_example_renders() {
    let vector = include_str!("../../../../../kn-protocol/schemas/documents/examples/form-template/valid/layout.json");
    let item: Json = serde_json::from_str(vector).unwrap();
    let statement = &item["signature"]["statement"];
    let mut template = item["layout"].to_string();
    template = template.replace(
        r#"{"type":"statement"}"#,
        &json!({"type": "text", "text": statement}).to_string(),
    );
    let mut request = arimo(serde_json::from_str(&template).unwrap(), json!({}));
    request.locale = "en_US".to_owned();
    let output = drawn(request.clone());
    assert_eq!((output.page_count, output.missing_glyphs), (1, 0));
    assert_eq!(output.overflows, BTreeMap::new());
    let fields = template.matches(r#""type":"answer""#).count()
        + template.matches(r#""type":"answerMark""#).count()
        + template.matches(r#""type":"signature""#).count()
        + template.matches(r#""type":"signedOn""#).count();
    assert_eq!(output.boxes.len(), fields);
    for (i, a) in output.boxes.iter().enumerate() {
        for b in &output.boxes[i + 1..] {
            let apart = a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
            assert!(apart, "{} and {}", a.pointer, b.pointer);
        }
    }
    assert_eq!(output.pdf, drawn(request).pdf);
}
