//! Static grids, text sizes, checkboxes and leaders (kn-dev spec p6/18, part A).

use typst::layout::{Point, Transform};
use typst::visualize::{Geometry, Paint};

use super::*;
use crate::extent::{Reason, check, strip};

const ARIMO: &[(&str, &[u8])] = &[
    (
        "arimo",
        include_bytes!("../../../core-documents/fonts/Arimo-Regular.ttf"),
    ),
    ("arimo", include_bytes!("../../../core-documents/fonts/Arimo-Bold.ttf")),
    (
        "arimo",
        include_bytes!("../../../core-documents/fonts/Arimo-Italic.ttf"),
    ),
    (
        "arimo",
        include_bytes!("../../../core-documents/fonts/Arimo-BoldItalic.ttf"),
    ),
];

/// A template of `body` in Arimo 10 pt on a page of 100 by 100 mm with margins of 10 mm.
pub(super) fn page_of(body: Json) -> Json {
    json!({
        "key": "ruled", "label": "Ruled", "collection": "invoices",
        "page": {"size": {"width": 100, "height": 100}, "margin": {"top": 10, "right": 10, "bottom": 10, "left": 10}},
        "style": {"font": "arimo"},
        "body": body
    })
}

pub(super) fn arimo(template: Json, values: Json) -> Request {
    Request {
        fonts: ARIMO
            .iter()
            .map(|(family, data)| FontFile {
                family: (*family).to_owned(),
                data: data.to_vec(),
            })
            .collect(),
        ..request(template, values, pdf())
    }
}

/// The laid-out pages without the marks, and what leaves its cell.
pub(super) fn laid_out(request: &Request) -> (PagedDocument, BTreeMap<String, Reason>) {
    let template: Template = serde_json::from_str(&request.template).unwrap();
    let values: Values = serde_json::from_str(&request.values).unwrap();
    let compiled = compile(&template, &values, &Formatter::new(&request.locale), &request.now).unwrap();
    let fonts = load_fonts(request.fonts.clone()).unwrap();
    let assets = request.assets.iter().map(|a| (a.key.clone(), a.data.clone())).collect();
    let world = RenderWorld::new(
        compiled.source.clone(),
        inputs(&compiled.strings),
        fonts,
        assets,
        Datetime::from_ymd(2026, 3, 29).unwrap(),
    );
    let document: PagedDocument = typst::compile(&world)
        .output
        .unwrap_or_else(|e| panic!("{e:?}\n{}", compiled.source));
    let overflow = check(&document, &compiled.marks, compile::margins(&template)).overflows;
    (strip(document, &compiled.marks), overflow)
}

fn body_of(body: Json) -> (PagedDocument, BTreeMap<String, Reason>) {
    laid_out(&arimo(page_of(body), json!({})))
}

pub(super) fn text(text: &str) -> Json {
    json!({"type": "text", "text": text})
}

pub(super) fn paragraph(words: &str) -> Json {
    json!({"type": "paragraph", "content": [text(words)]})
}

fn cell(words: &str) -> Json {
    json!({"blocks": [paragraph(words)]})
}

/// An item on a page: its place in points.
#[derive(Clone, Debug)]
struct Placed {
    page: usize,
    at: Point,
    item: FrameItem,
}

fn items(document: &PagedDocument) -> Vec<Placed> {
    fn walk(frame: &Frame, ts: Transform, page: usize, out: &mut Vec<Placed>) {
        for (at, item) in frame.items() {
            let here = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                FrameItem::Group(group) => walk(&group.frame, here.pre_concat(group.transform), page, out),
                item => out.push(Placed {
                    page,
                    at: Point::zero().transform(here),
                    item: item.clone(),
                }),
            }
        }
    }
    let mut out = Vec::new();
    for (page, p) in document.pages().iter().enumerate() {
        walk(&p.frame, Transform::identity(), page + 1, &mut out);
    }
    out
}

/// A text run: page, x, baseline and size in points.
fn run(document: &PagedDocument, words: &str) -> (usize, f64, f64, f64) {
    items(document)
        .iter()
        .find_map(|p| match &p.item {
            FrameItem::Text(t) if t.text.contains(words) => {
                Some((p.page, p.at.x.to_pt(), p.at.y.to_pt(), t.size.to_pt()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {words:?}"))
}

/// The straight lines: page, start x, start y, length across, length down, width.
pub(super) fn lines(document: &PagedDocument) -> Vec<(f64, f64, f64, f64, f64)> {
    items(document)
        .iter()
        .filter_map(|p| match &p.item {
            FrameItem::Shape(shape, _) => match (&shape.geometry, &shape.stroke) {
                (Geometry::Line(to), Some(stroke)) => Some((
                    p.at.x.to_pt(),
                    p.at.y.to_pt(),
                    to.x.to_pt(),
                    to.y.to_pt(),
                    stroke.thickness.to_pt(),
                )),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The filled rectangles: x, y, width, height, colour.
pub(super) fn fills(document: &PagedDocument) -> Vec<(f64, f64, f64, f64, [u8; 4])> {
    items(document)
        .iter()
        .filter_map(|p| match &p.item {
            FrameItem::Shape(shape, _) => match (&shape.geometry, &shape.fill) {
                (Geometry::Rect(size), Some(Paint::Solid(color))) => Some((
                    p.at.x.to_pt(),
                    p.at.y.to_pt(),
                    size.x.to_pt(),
                    size.y.to_pt(),
                    color.to_vec4_u8(),
                )),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The outlined rectangles: x, y, width, height.
pub(super) fn strokes(document: &PagedDocument) -> Vec<[f64; 4]> {
    items(document)
        .iter()
        .filter_map(|p| match &p.item {
            FrameItem::Shape(shape, _) => match (&shape.geometry, &shape.stroke) {
                (Geometry::Rect(size), Some(_)) => {
                    Some([p.at.x.to_pt(), p.at.y.to_pt(), size.x.to_pt(), size.y.to_pt()])
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

pub(super) fn mm(mm: f64) -> f64 {
    mm * 72.0 / 25.4
}

#[track_caller]
pub(super) fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.02, "{a} is not {b}");
}

pub(super) fn named(overflow: &BTreeMap<String, Reason>) -> Vec<(&str, Reason)> {
    overflow.iter().map(|(p, r)| (p.as_str(), *r)).collect()
}

fn grid(columns: Json, rows: Json) -> Json {
    json!({"type": "grid", "columns": columns, "rows": rows})
}

/// Everything on one page of a one-cell grid of `cell`.
fn one_cell(cell: Json) -> (PagedDocument, BTreeMap<String, Reason>) {
    body_of(json!([grid(json!([{"fr": 1}]), json!([{"cells": [cell]}]))]))
}

fn sides(width: f64) -> Json {
    let border = json!({"width": width});
    json!({"top": border, "right": border, "bottom": border, "left": border})
}

/// R1, R4, R6 to R8: the contract's ruled page draws on one page, its values and boxes in place.
#[test]
fn the_example_renders() {
    let vector = include_str!("../../../../../kn-protocol/schemas/documents/examples/valid/ruled.json");
    let request = arimo(
        serde_json::from_str(vector).unwrap(),
        json!({
            "issuedOn": {"type": "date", "value": "2026-11-24"},
            "customer": {"type": "record", "fields": {"name": {"type": "text", "value": "Acme"}}},
            "number": {"type": "integer", "value": "1042"},
            "approved": {"type": "boolean", "value": true},
            "total": {"type": "currency", "value": "1234.50", "currency": "EUR"}
        }),
    );
    let (document, overflow) = laid_out(&request);
    assert_eq!(named(&overflow), []);
    assert_eq!(document.pages().len(), 1);
    for words in ["D-1", "Acme", "1.042", "Checked by us", "1.234,50"] {
        run(&document, words);
    }
    near(run(&document, "Acme").3, 9.0);
    near(run(&document, "Number").3, 7.0);
    let first = render(request.clone()).unwrap();
    assert_eq!((first.missing_glyphs, first.overflows.len()), (0, 0));
    assert_eq!(
        first.pdf,
        render(request).unwrap().pdf,
        "the same request gives the same bytes"
    );
}

/// R1, R2, R4: a cell covers its columns and rows; what follows takes the next free column.
#[test]
fn grid_spans_and_borders() {
    let (document, overflow) = body_of(json!([grid(
        json!([{"mm": 20}, {"fr": 1}, {"fr": 2}]),
        json!([
            {"height": {"exact": 10}, "cells": [
                {"rowSpan": 2, "fill": {"color": "#ff0000"}, "borders": sides(1.0), "blocks": [paragraph("a")]},
                {"colSpan": 2, "fill": {"color": "#00ff00"}, "blocks": [paragraph("b")]}
            ]},
            {"height": {"exact": 12}, "cells": [
                cell("c"),
                {"fill": {"color": "#0000ff"}, "padding": {"left": 5}, "blocks": [paragraph("d")]}
            ]}
        ])
    )]));
    assert_eq!(named(&overflow), []);
    let fills = fills(&document);
    assert_eq!(fills.len(), 3, "the marks are gone: {fills:?}");
    for ((x, y, w, h, color), (ax, ay, aw, ah, acolor)) in fills.iter().zip([
        (10.0, 10.0, 20.0, 22.0, [255, 0, 0, 255]),
        (30.0, 10.0, 60.0, 10.0, [0, 255, 0, 255]),
        (50.0, 20.0, 40.0, 12.0, [0, 0, 255, 255]),
    ]) {
        for (is, wanted) in [(x, ax), (y, ay), (w, aw), (h, ah)] {
            near(*is, mm(wanted));
        }
        assert_eq!(*color, acolor);
    }
    near(run(&document, "c").1, mm(31.0));
    near(run(&document, "d").1, mm(55.0));
    let lines = lines(&document);
    let down: f64 = lines.iter().map(|l| l.3).sum();
    let across: f64 = lines.iter().map(|l| l.2).sum();
    // Each line reaches half its width past its ends, so the corners close.
    near(down, mm(44.0) + 2.0);
    near(across, mm(40.0) + 2.0);
    assert!(lines.iter().all(|l| (l.4 - 1.0).abs() < 0.001), "{lines:?}");
}

/// R4: of two cells that name one edge, the later in reading order wins, and draws it alone.
#[test]
fn a_shared_edge_is_drawn_once() {
    let edge = |side: &str, width: f64| json!({"blocks": [], "borders": {(side): {"width": width}}});
    for (rows, width) in [
        (
            json!([{"height": {"exact": 10}, "cells": [edge("right", 2.0), edge("left", 1.0)]}]),
            1.0,
        ),
        (
            json!([{"height": {"exact": 10}, "cells": [edge("right", 1.0), edge("left", 2.0)]}]),
            2.0,
        ),
        (
            json!([{"height": {"exact": 10}, "cells": [edge("right", 2.0), {"blocks": []}]}]),
            2.0,
        ),
        (
            json!([
                {"height": {"exact": 5}, "cells": [edge("bottom", 2.0), {"blocks": []}]},
                {"height": {"exact": 5}, "cells": [edge("top", 0.5), {"blocks": []}]}
            ]),
            0.5,
        ),
    ] {
        let (document, _) = body_of(json!([grid(json!([{"mm": 30}, {"fr": 1}]), rows)]));
        let lines = lines(&document);
        assert_eq!(lines.len(), 1, "{lines:?}");
        near(lines[0].4, width);
    }
}

/// R5: no space above, between or below two grids; a paragraph keeps its own.
#[test]
fn stacked_grids_touch() {
    let of = |color: &str| {
        grid(
            json!([{"fr": 1}]),
            json!([{"height": {"exact": 7}, "cells": [{"blocks": [], "fill": {"color": color}}]}]),
        )
    };
    let (document, _) = body_of(json!([of("#ff0000"), of("#00ff00"), {"type": "spacer", "height": 3}, of("#0000ff")]));
    let tops: Vec<f64> = fills(&document).iter().map(|f| f.1).collect();
    for (top, wanted) in tops.iter().zip([10.0, 17.0, 27.0]) {
        near(*top, mm(wanted));
    }
    assert_eq!(tops.len(), 3);
}

/// R6: an inline's size, else its cell's, else the enclosing cell's, else the template's.
#[test]
fn sizes_apply_inside_a_cell() {
    let inner = grid(json!([{"fr": 1}]), json!([{"cells": [cell("inherited")]}]));
    let (document, _) = body_of(json!([
        grid(json!([{"fr": 1}]), json!([{"cells": [{"size": 7, "blocks": [
            paragraph("small"),
            {"type": "paragraph", "content": [{"type": "text", "text": "big", "size": 20}]},
            inner
        ]}]}])),
        {"type": "paragraph", "content": [text("plain "), {"type": "text", "text": "tiny", "size": 4}]}
    ]));
    for (words, size) in [
        ("small", 7.0),
        ("big", 20.0),
        ("inherited", 7.0),
        ("plain", 10.0),
        ("tiny", 4.0),
    ] {
        near(run(&document, words).3, size);
    }
}

/// R8: a leader takes what is left of its line, and two share it.
#[test]
fn a_leader_fills_its_line() {
    let leader = json!({"type": "leader"});
    let (document, overflow) = body_of(json!([
        {"type": "paragraph", "content": [text("Total"), leader, text("9")]},
        {"type": "paragraph", "content": [text("L"), leader, text("mid"), leader, text("R")]}
    ]));
    assert_eq!(named(&overflow), []);
    let right = |words: &str| {
        items(&document)
            .iter()
            .find_map(|p| match &p.item {
                FrameItem::Text(t) if t.text == words => Some((p.at.x + t.width()).to_pt()),
                _ => None,
            })
            .unwrap()
    };
    near(right("9"), mm(90.0));
    near(right("R"), mm(90.0));
    let mid = run(&document, "mid").1;
    let centre = f64::midpoint(mid, right("mid"));
    assert!((centre - mm(50.0)).abs() < 2.0, "{centre}");
    let dots = items(&document)
        .iter()
        .filter(|p| matches!(&p.item, FrameItem::Text(t) if t.text == "."))
        .count();
    assert!(dots > 60, "{dots}");
}

/// R6: 1 mm of padding, start and top, no space between blocks but a line's own, 1.35 lines.
#[test]
fn a_cell_has_its_own_defaults() {
    let page = |cell: Json| one_cell(cell).0;
    let two = json!([paragraph("first"), paragraph("second")]);
    let plain = page(json!({"blocks": two}));
    near(run(&plain, "first").1, mm(11.0));
    let step = run(&plain, "second").2 - run(&plain, "first").2;
    let wrapped = page(
        json!({"blocks": [{"type": "paragraph", "content": [text("first"), {"type": "lineBreak"}, text("second")]}]}),
    );
    near(step, run(&wrapped, "second").2 - run(&wrapped, "first").2);
    let spaced = page(json!({"blocks": two, "spacing": 4}));
    near(run(&spaced, "second").2 - run(&spaced, "first").2, step + mm(4.0));
    let tight = page(json!({"blocks": two, "lineHeight": 1.0}));
    assert!(run(&tight, "second").2 - run(&tight, "first").2 < step - 2.0);
    let bare = json!({"top": 0, "right": 0, "bottom": 0, "left": 0});
    near(run(&page(json!({"blocks": two, "padding": bare})), "first").1, mm(10.0));
    // Alignment, both ways, in a row taller than its text.
    let placed = |vertical: &str| {
        let (document, _) = body_of(json!([grid(
            json!([{"fr": 1}]),
            json!([
                {"height": {"exact": 30}, "cells": [{"verticalAlign": vertical, "align": "end", "blocks": [paragraph("x")]}]}
            ])
        )]));
        run(&document, "x")
    };
    let (top, middle, bottom) = (placed("top").2, placed("middle").2, placed("bottom").2);
    near(middle - top, bottom - middle);
    assert!(middle - top > mm(8.0));
    assert!(placed("top").1 > mm(85.0));
}

/// R3: every way out of a cell, by its node and by what it leaves. (Spike S1's cases that need no
/// answer box; the sandbox runs them too, `host/tests/component.rs`.)
#[test]
fn overflow_is_named_in_both_directions() {
    let long = "Acknowledgementofreceiptandreturnofthegoods";
    let one = |columns: Json, height: Json, inside: Json| {
        let mut row = json!({"cells": [inside]});
        if !height.is_null() {
            row["height"] = height;
        }
        json!([grid(columns, json!([row]))])
    };
    let fr = || json!([{"fr": 1}]);
    let narrow = || json!([{"mm": 30}]);
    let bare = json!({"top": 0, "right": 0, "bottom": 0, "left": 0});
    let image = json!({"type": "image", "asset": "logo", "width": {"mm": 40}});
    let nested = grid(json!([{"mm": 40}]), json!([{"cells": [cell("x")]}]));
    let centred = grid(
        json!([{"fr": 1}, {"mm": 30}, {"fr": 1}]),
        json!([{"cells": [{"blocks": []}, {"align": "center", "blocks": [paragraph(&long[..30])]}, {"blocks": []}]}]),
    );
    let c = "/body/0/rows/0/cells/0";
    let block = "/body/0/rows/0/cells/0/blocks/0";
    for (what, body, at, reason) in [
        (
            "a row taller than the page",
            one(fr(), json!({"exact": 120}), cell("x")),
            c.to_owned(),
            Reason::Page,
        ),
        (
            "a least height past the page",
            one(fr(), json!({"min": 120}), cell("x")),
            c.to_owned(),
            Reason::Page,
        ),
        (
            "a row past the margin",
            one(fr(), json!({"exact": 85}), cell("x")),
            c.to_owned(),
            Reason::Margin,
        ),
        (
            "a column wider than the page",
            one(json!([{"mm": 95}]), Json::Null, cell("x")),
            c.to_owned(),
            Reason::Page,
        ),
        (
            "too much for an exact row",
            one(
                fr(),
                json!({"exact": 5}),
                json!({"blocks": [paragraph("a"), paragraph("b")]}),
            ),
            format!("{c}/blocks/1"),
            Reason::Cell,
        ),
        (
            "a wide image",
            one(narrow(), Json::Null, json!({"blocks": [image]})),
            block.to_owned(),
            Reason::Cell,
        ),
        (
            "a wide nested grid",
            one(narrow(), Json::Null, json!({"blocks": [nested]})),
            format!("{block}/rows/0/cells/0"),
            Reason::Cell,
        ),
        (
            "a word wider than its cell",
            one(narrow(), Json::Null, cell(long)),
            block.to_owned(),
            Reason::Cell,
        ),
        (
            "a word past both sides",
            json!([centred]),
            "/body/0/rows/0/cells/1/blocks/0".to_owned(),
            Reason::Cell,
        ),
        (
            "a last line's descenders",
            one(
                fr(),
                Json::Null,
                json!({"padding": bare, "blocks": [paragraph("gypsy")]}),
            ),
            block.to_owned(),
            Reason::Cell,
        ),
    ] {
        let mut request = arimo(page_of(body), json!({}));
        request.assets = vec![Asset {
            key: "logo".to_owned(),
            media_type: "image/png".to_owned(),
            data: png(),
        }];
        let (_, overflow) = laid_out(&request);
        assert_eq!(named(&overflow), [(at.as_str(), reason)], "{what}");
        assert_eq!(render(request).unwrap().overflows.len(), 1, "{what}");
    }
    // A header is held to its margin; text in no cell is not a grid's.
    let mut template = page_of(json!([paragraph(&long.repeat(3))]));
    template["header"] = one(fr(), json!({"exact": 15}), cell("x"));
    let (_, overflow) = laid_out(&arimo(template, json!({})));
    assert_eq!(named(&overflow), [("/header/0/rows/0/cells/0", Reason::Margin)]);
}

/// R3: a least height is a floor, and the row grows past it.
#[test]
fn a_min_row_grows() {
    let height = |min: Json, blocks: Json| {
        let row = json!({"height": min, "cells": [{"fill": {"color": "#ff0000"}, "blocks": blocks}]});
        let (document, overflow) = body_of(json!([grid(json!([{"fr": 1}]), json!([row]))]));
        assert_eq!(named(&overflow), []);
        fills(&document)[0].3
    };
    near(height(json!({"min": 20}), json!([paragraph("x")])), mm(20.0));
    let lines: Vec<Json> = (0..8).map(|i| paragraph(&format!("line {i}"))).collect();
    assert!(height(json!({"min": 20}), json!(lines)) > mm(30.0));
    near(height(json!({"exact": 20}), json!([paragraph("x")])), mm(20.0));
}

/// R3: a row with a height goes to the next page whole; one without may break.
#[test]
fn a_fixed_row_never_breaks() {
    let lines: Vec<Json> = (0..12).map(|i| paragraph(&format!("line {i}"))).collect();
    let pages = |height: Json| {
        let mut row = json!({"cells": [{"blocks": lines}]});
        if !height.is_null() {
            row["height"] = height;
        }
        let (document, overflow) =
            body_of(json!([{"type": "spacer", "height": 40}, grid(json!([{"fr": 1}]), json!([row]))]));
        assert_eq!(named(&overflow), []);
        (run(&document, "line 0").0, run(&document, "line 11").0)
    };
    assert_eq!(pages(json!({"exact": 70})), (2, 2));
    assert_eq!(pages(json!({"min": 10})), (2, 2));
    assert_eq!(pages(Json::Null), (1, 2));
}

/// R7: crossed when its condition holds; a null value ticks only what asks for null; in a table
/// it reads its row.
#[test]
fn a_checkbox_follows_its_condition() {
    let tick = |path: &str, op: &str, value: Json| json!({"type": "checkbox", "when": {"path": path, "op": op, "value": value}});
    let crosses = |body: Json, values: Json| {
        let (document, _) = laid_out(&arimo(page_of(body), values));
        lines(&document).len()
    };
    let paid = |value: Json| json!({"paid": value});
    let yes = json!([{"type": "paragraph", "content": [tick("paid", "eq", json!(true))]}]);
    let boolean = |v: bool| json!({"type": "boolean", "value": v});
    assert_eq!(crosses(yes.clone(), paid(boolean(true))), 2);
    assert_eq!(crosses(yes.clone(), paid(boolean(false))), 0);
    assert_eq!(crosses(yes, paid(Json::Null)), 0);
    let table = json!([{"type": "table", "source": "lines", "columns": [{"header": [text("h")], "cell": [tick("qty", "gt", json!(1))]}]}]);
    let row = |qty: &str| json!({"type": "record", "fields": {"qty": {"type": "integer", "value": qty}}});
    let of = |rows: Json| json!({"lines": {"type": "list", "items": rows}});
    let none = crosses(table.clone(), of(json!([row("1")])));
    assert_eq!(crosses(table, of(json!([row("1"), row("2"), row("3")]))), none + 4);
}

/// R3: what a break or a `columns` inside a cell does is an error at its pointer or a drawing,
/// never a trap.
#[test]
fn a_page_break_inside_a_cell_is_a_layout_error() {
    let body = json!([grid(
        json!([{"fr": 1}]),
        json!([{"cells": [{"blocks": [{"type": "pageBreak"}]}]}])
    )]);
    let error = render(arimo(page_of(body), json!({}))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Layout);
    assert_eq!(error.pointer.as_deref(), Some("/body/0/rows/0/cells/0/blocks/0"));
}
