#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn doc(children: serde_json::Value) -> serde_json::Value {
    json!({"type": "doc", "version": 1, "children": children})
}

/// C12, R29: a document maps onto the renderer's blocks: a quote's paragraphs say so and
/// the `code` mark is plain text.
#[test]
fn a_document_maps_onto_the_renderer_blocks() {
    let value = doc(json!([
        {"type": "heading", "level": 1, "children": [{"type": "text", "text": "Terms"}]},
        {"type": "paragraph", "children": [
            {"type": "text", "text": "Pay "},
            {"type": "text", "text": "now", "marks": ["bold"]},
            {"type": "break"},
            {"type": "text", "text": "x", "marks": ["code", "italic"]}
        ]},
        {"type": "quote", "children": [{"type": "paragraph", "children": [{"type": "text", "text": "q"}]}]},
        {"type": "list", "ordered": true, "items": [
            {"children": [{"type": "paragraph", "children": [{"type": "text", "text": "one"}]}]}
        ]}
    ]));
    assert_eq!(
        shape(&value, 1 << 20),
        json!([
            {"type": "heading", "level": 1, "content": [{"type": "text", "text": "Terms"}]},
            {"type": "paragraph", "content": [
                {"type": "text", "text": "Pay "},
                {"type": "text", "text": "now", "marks": ["bold"]},
                {"type": "lineBreak"},
                {"type": "text", "text": "x", "marks": ["italic"]}
            ]},
            {"type": "paragraph", "quote": true, "content": [{"type": "text", "text": "q"}]},
            {"type": "list", "ordered": true, "items": [
                [{"type": "paragraph", "content": [{"type": "text", "text": "one"}]}]
            ]}
        ])
    );
}

/// C12: a link keeps its target only when it is `https:` or `mailto:`; any other keeps its text.
#[test]
fn rich_text_links_keep_only_https_and_mailto() {
    let link =
        |href: &str, text: &str| json!({"type": "link", "href": href, "children": [{"type": "text", "text": text}]});
    let value = doc(json!([{"type": "paragraph", "children": [
        link("https://example.com/a", "site"),
        link("mailto:a@example.com", "mail"),
        link("http://example.com", "plain"),
        link("tel:+31", "phone")
    ]}]));
    let shaped = shape(&value, 1 << 20);
    assert_eq!(
        shaped[0]["content"],
        json!([
            {"type": "link", "href": "https://example.com/a", "content": [{"type": "text", "text": "site"}]},
            {"type": "link", "href": "mailto:a@example.com", "content": [{"type": "text", "text": "mail"}]},
            {"type": "text", "text": "plain"},
            {"type": "text", "text": "phone"}
        ])
    );
}

/// R31, release N: a value stored as HTML before the migration is imported, the subset only:
/// `script` content is dropped and a `javascript:` link keeps its text.
#[test]
fn a_legacy_html_value_is_imported() {
    let shaped = shape(
        &json!("<p>a<script>alert(1)</script> <a href=\"javascript:x()\">js</a></p>"),
        1 << 20,
    );
    assert_eq!(
        shaped,
        json!([{"type": "paragraph", "content": [{"type": "text", "text": "a js"}]}])
    );
}

/// A legacy value is read up to the limit's bytes, at a character boundary; a value that is not a
/// document is empty.
#[test]
fn the_parse_is_bounded() {
    let html = format!("<p>{}</p>", "é".repeat(1000));
    let shaped = shape(&json!(html), 11);
    let text = shaped[0]["content"][0]["text"].as_str().unwrap();
    assert!(text.len() <= 11, "{text}");
    assert_eq!(shape(&json!({"type": "doc"}), 1 << 20), json!([]));
}

/// Control characters in rich text become U+FFFD (C19).
#[test]
fn control_characters_in_rich_text_are_replaced() {
    let value = doc(json!([{"type": "paragraph", "children": [{"type": "text", "text": "a\u{0007}b"}]}]));
    assert_eq!(shape(&value, 1 << 20)[0]["content"][0]["text"], "a\u{FFFD}b");
}
