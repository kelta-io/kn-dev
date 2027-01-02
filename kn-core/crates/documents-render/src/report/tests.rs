use serde_json::{Value, json};

use super::*;

pub(super) fn fonts() -> Vec<FontFile> {
    ["Regular", "Bold"]
        .iter()
        .map(|face| FontFile {
            family: "noto-sans".into(),
            data: std::fs::read(format!(
                "{}/../core-documents/fonts/NotoSans-{face}.ttf",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        })
        .collect()
}

pub(super) fn sheet(blocks: Value) -> Value {
    let palette: Vec<Value> = ["#4f46e5", "#0e7490", "#c2410c"]
        .iter()
        .enumerate()
        .map(|(at, color)| match at {
            0 => json!({"color": color}),
            _ => {
                json!({"color": color, "tile": {"size": 8, "width": 1.5, "path": [{"move": [0, 4]}, {"line": [8, 4]}]}})
            }
        })
        .collect();
    json!({"title": "Sales by region", "language": "en-US", "size": [595.28, 841.89], "margins": [42.5, 42.5, 56.7], "brand": "Example",
        "lines": ["31 March 2026, 14:00"], "chosen": [["Period", "This month"]],
        "foot": "31 March 2026 · Data visible to Ada Example", "pages": "Page {page} of {pages}",
        "palette": palette, "blocks": blocks})
}

/// A table of `rows` by `columns`, the first two of them names.
pub(super) fn table(rows: usize, columns: usize) -> Value {
    let heads: Vec<Value> = (0..columns)
        .map(
            |c| json!({"text": match c { 0 => "Region".into(), 1 => "City".into(), c => format!("Figure {}", c - 2) }}),
        )
        .collect();
    let body: Vec<Value> = (0..rows)
        .map(|r| {
            let cells: Vec<String> = (0..columns)
                .map(|c| match c {
                    0 => format!("Region {}", r / 10),
                    1 => format!("City {r}"),
                    c => format!("{},{:03}.{:02}", r % 90 + 10, (r * 137 + c) % 1000, c),
                })
                .collect();
            json!({"cells": cells, "strong": r + 1 == rows})
        })
        .collect();
    json!({"kind": "table", "heads": [heads], "names": 2, "figures": (0..columns).map(|c| c > 1).collect::<Vec<_>>(),
        "rows": body})
}

pub(super) fn drawn(report: &Value) -> ReportOutput {
    render_report(ReportRequest {
        report: report.to_string(),
        fonts: fonts(),
        now: "2026-03-31T14:00:00+02:00".into(),
        output: OutputKind::Pdf {
            viewer_pages: 3,
            dpi: 96,
        },
    })
    .unwrap()
}

/// `KN_REPORT_OUT=<dir>` with `KN_REPORT_ROWS=<rows>x<columns>` writes a table to look at, and to
/// weigh.
#[test]
fn a_table_to_look_at() {
    let (Some(dir), Ok(size)) = (std::env::var_os("KN_REPORT_OUT"), std::env::var("KN_REPORT_ROWS")) else {
        return;
    };
    let (rows, columns) = size.split_once('x').unwrap();
    let report = sheet(json!([table(rows.parse().unwrap(), columns.parse().unwrap())]));
    let out = drawn(&report);
    let dir = std::path::PathBuf::from(dir);
    eprintln!("{} pages, {} bytes", out.page_count, out.pdf.as_ref().unwrap().len());
    std::fs::write(dir.join(format!("table-{size}.pdf")), out.pdf.unwrap()).unwrap();
    std::fs::write(dir.join(format!("table-{size}.json")), report.to_string()).unwrap();
    std::fs::write(dir.join(format!("table-{size}.png")), &out.pages[0].png).unwrap();
}

/// The page documents kn-core makes of five reports (`core-report-files`' examples).
const EXAMPLES: [(&str, &str); 5] = [
    (
        "overview",
        include_str!("../../../../../kn-protocol/schemas/documents/examples/report-render/overview.json"),
    ),
    (
        "tabs",
        include_str!("../../../../../kn-protocol/schemas/documents/examples/report-render/tabs.json"),
    ),
    (
        "wide",
        include_str!("../../../../../kn-protocol/schemas/documents/examples/report-render/wide.json"),
    ),
    (
        "partly",
        include_str!("../../../../../kn-protocol/schemas/documents/examples/report-render/partly.json"),
    ),
    (
        "empty",
        include_str!("../../../../../kn-protocol/schemas/documents/examples/report-render/empty.json"),
    ),
];

/// `KN_REPORT_OUT=<dir>` writes the examples to look at.
#[test]
fn the_examples_are_drawn() {
    for (name, text) in EXAMPLES {
        let out = drawn(&serde_json::from_str(text).unwrap());
        assert!(out.page_count >= 1 && out.missing_glyphs == 0, "{name}");
        if let Some(dir) = std::env::var_os("KN_REPORT_OUT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(dir.join(format!("{name}.pdf")), out.pdf.unwrap()).unwrap();
            for page in out.pages {
                std::fs::write(dir.join(format!("{name}-{}.png", page.number)), page.png).unwrap();
            }
        }
    }
}

/// A run of text on a page: where it begins, its size and its words.
#[derive(Debug)]
struct Run {
    x: f64,
    y: f64,
    size: f64,
    text: String,
}

fn runs(frame: &typst::layout::Frame, at: (f64, f64), out: &mut Vec<Run>) {
    use typst::layout::FrameItem;
    for (place, item) in frame.items() {
        let (x, y) = (at.0 + place.x.to_pt(), at.1 + place.y.to_pt());
        match item {
            FrameItem::Group(group) => {
                let by = (x + group.transform.tx.to_pt(), y + group.transform.ty.to_pt());
                runs(&group.frame, by, out);
            }
            FrameItem::Text(text) => out.push(Run {
                x,
                y,
                size: text.size.to_pt(),
                text: text.text.to_string(),
            }),
            _ => {}
        }
    }
}

/// The texts of each page of `report`.
fn pages(report: &Value) -> Vec<Vec<Run>> {
    let moment = Moment::new("2026-03-31T14:00:00+02:00").unwrap();
    let (document, _) = lay_out(report.to_string(), fonts(), &moment).unwrap();
    let each = document.pages().iter().map(|page| {
        let mut out = Vec::new();
        runs(&page.frame, (0.0, 0.0), &mut out);
        out
    });
    each.collect()
}

fn example(name: &str) -> Value {
    let (_, text) = EXAMPLES.iter().find(|(each, _)| *each == name).unwrap();
    serde_json::from_str(text).unwrap()
}

/// The page and the place of `text`, which stands once in the report.
fn place<'a>(pages: &'a [Vec<Run>], text: &str) -> (usize, &'a Run) {
    let found: Vec<_> = pages
        .iter()
        .enumerate()
        .flat_map(|(page, runs)| runs.iter().map(move |run| (page, run)))
        .filter(|(_, run)| run.text == text)
        .collect();
    assert_eq!(found.len(), 1, "{text}: {found:?}");
    found[0]
}

/// K4: a text that is Typst is drawn as it is written, wherever it stands.
#[test]
fn values_are_never_source() {
    let hostile = [
        "#panic()", "$x$", "*b*", "= H", "\\", "\"]", "#s.at(0)", "<a>", "@b", "//c", "{page}",
    ];
    for text in hostile {
        let mut report = sheet(json!([
            {"kind": "heading", "level": 2, "text": text},
            {"kind": "text", "blocks": [
                {"type": "heading", "level": 2, "content": [{"type": "text", "text": text, "marks": ["bold", "italic", "underline"]}]},
                {"type": "paragraph", "quote": true, "content": [{"type": "link", "href": "https://example.com/", "content": [{"type": "text", "text": text}]}]}]},
            {"kind": "notes", "lines": [text]},
            {"kind": "tiles", "items": [{"label": text, "value": text, "change": text}]},
            {"kind": "columns", "gap": 12, "columns": [[{"kind": "notes", "lines": [text]}], []]},
            {"kind": "table", "heads": [[{"text": text}, {"text": text}]], "names": 1, "figures": [false, true],
                "rows": [{"cells": [text, text]}, {"cells": [text, text], "strong": true}]},
            {"kind": "chart", "alt": text, "width": 200, "height": 100,
                "legend": [{"text": text, "slot": 0, "shows": "line", "dashes": [4, 2]}],
                "marks": [{"kind": "text", "x": 10, "y": 10, "text": text, "anchor": "start", "size": 11, "tone": "ink"}]}]));
        for name in ["title", "brand", "foot"] {
            report[name] = json!(text);
        }
        report["lines"] = json!([text]);
        report["chosen"] = json!([[text, text]]);
        report["palette"][0]["color"] = json!(text);
        report["language"] = json!("en-US");
        let pages = pages(&report);
        // A line is one run or several; joined, every place has the text.
        let all: String = pages.iter().flatten().map(|run| run.text.as_str()).collect();
        let count = all.matches(text).count();
        assert!(count >= 21, "{text}: {count} times in {all}");
    }
}

#[test]
fn head_and_foot() {
    let pages = pages(&sheet(json!([table(120, 4)])));
    assert!(pages.len() > 1);
    let count = pages.len();
    for (index, page) in pages.iter().enumerate() {
        let has = |text: &str| page.iter().any(|run| run.text.trim() == text);
        assert!(has("31 March 2026 · Data visible to Ada Example"), "page {index}");
        assert!(has(&format!("Page {} of {count}", index + 1)), "page {index}");
        // The title, the brand and the chosen values stand once.
        assert_eq!(
            has("Sales by region") && has("Example") && has("This month"),
            index == 0
        );
    }
}

#[test]
fn heading_repeats() {
    let pages = pages(&sheet(json!([table(120, 4)])));
    for page in &pages {
        for head in ["Region", "City", "Figure 0", "Figure 1"] {
            assert_eq!(page.iter().filter(|run| run.text == head).count(), 1, "{head}");
        }
    }
}

/// R6: smaller first, then in parts with the names again, and no figure is cut.
#[test]
fn wide_table_splits() {
    let sizes = |columns: usize| {
        let pages = pages(&sheet(json!([table(4, columns)])));
        let all: Vec<Run> = pages.into_iter().flatten().collect();
        let size = all.iter().find(|run| run.text == "City 0").unwrap().size;
        let parts = all.iter().filter(|run| run.text == "City 0").count();
        for (r, c) in (0..4).flat_map(|r| (2..columns).map(move |c| (r, c))) {
            let figure = format!("{},{:03}.{:02}", r % 90 + 10, (r * 137 + c) % 1000, c);
            let runs: Vec<&Run> = all.iter().filter(|run| run.text == figure).collect();
            assert_eq!(runs.len(), 1, "{figure}");
            assert!(runs[0].x > 42.0 && runs[0].x < 553.0, "{runs:?}");
        }
        (size, parts)
    };
    assert_eq!(sizes(5), (9.0, 1));
    let (size, parts) = sizes(11);
    assert!((7.0..9.0).contains(&size) && parts == 1, "{size} {parts}");
    assert_eq!(sizes(24).0, 7.0);
    assert!(sizes(24).1 >= 2);
}

/// R5: two charts stand beside one another, and what follows stands under both.
#[test]
fn columns() {
    let pages = pages(&example("overview"));
    let left = pages[0].iter().find(|run| run.text == "Amount by region").unwrap();
    let (_, right) = place(&pages, "Amount by region, as lines");
    assert!(
        (left.y - right.y).abs() < 0.1 && right.x > left.x + 200.0,
        "{left:?} {right:?}"
    );
    let (_, under) = place(&pages, "Won deals count once.");
    assert!(under.y > right.y + 150.0 && under.x < right.x);
}

/// R5: each tab under its title, one after the other; `breakBefore` starts a page.
#[test]
fn tabs_in_order() {
    let pages = pages(&example("tabs"));
    let at = |text: &str| {
        let (page, run) = place(&pages, text);
        (page, run.y)
    };
    let (one, two, three) = (at("Shares and ranks"), at("Areas and dots"), at("The list"));
    assert!(one < two && two < three, "{one:?} {two:?} {three:?}");
    assert!(three.0 > two.0 && three.1 < 100.0, "the list starts a page");
}

/// R7: what a screen reader needs is in the file.
#[test]
fn tagged_structure() {
    use hayro_syntax::object::{Dict, Name, Object, String as PdfString};
    let pdf = drawn(&example("overview")).pdf.unwrap();
    let pdf = hayro_syntax::Pdf::new(pdf).unwrap();
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    let (mut alts, mut languages) = (Vec::new(), Vec::new());
    let dicts: Vec<Dict<'_>> = pdf
        .objects()
        .into_iter()
        .filter_map(|object| match object {
            Object::Dict(dict) => Some(dict),
            _ => None,
        })
        .collect();
    let words = |bytes: &[u8]| match bytes.strip_prefix(&[0xfe, 0xff]) {
        Some(wide) => {
            let units: Vec<u16> = wide.chunks(2).map(|two| u16::from_be_bytes([two[0], two[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        None => String::from_utf8_lossy(bytes).into_owned(),
    };
    for dict in &dicts {
        if let Some(kind) = dict.get::<Name<'_>>(&b"S"[..]) {
            *kinds.entry(String::from_utf8_lossy(&kind).into_owned()).or_default() += 1;
        }
        let text = |key: &[u8]| dict.get::<PdfString<'_>>(key).map(|text| words(&text));
        alts.extend(text(&b"Alt"[..]));
        languages.extend(text(&b"Lang"[..]));
    }
    let count = |kind: &str| kinds.get(kind).copied().unwrap_or(0);
    assert_eq!((count("H1"), count("Figure")), (1, 2), "{kinds:?}");
    assert!(
        count("H2") >= 2 && count("Table") >= 2 && count("TH") > 10 && count("TD") > 20,
        "{kinds:?}"
    );
    assert!(alts.iter().any(|alt| alt.contains("Amount by region")), "{alts:?}");
    assert!(languages.iter().any(|language| language == "en-US"), "{languages:?}");
}
