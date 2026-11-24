#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

/// C12: the allow-list keeps paragraphs, headings 1–3, lists, line breaks and the four marks;
/// any other element becomes its text, and `script` and `style` content is dropped.
#[test]
fn rich_text_keeps_only_the_allow_list() {
    let html = "<h1>Terms</h1><p>Pay <b>now</b>, <i>please</i><br>thanks</p>\
        <ul><li>one</li><li><u>two</u></li></ul><h5>small</h5>\
        <script>alert(1)</script><style>p{}</style><span onclick=\"x()\">plain</span><img src=x>";
    assert_eq!(
        parse(html, 1 << 20),
        json!([
            {"type": "heading", "level": 1, "content": [{"type": "text", "text": "Terms"}]},
            {"type": "paragraph", "content": [
                {"type": "text", "text": "Pay "},
                {"type": "text", "text": "now", "marks": ["bold"]},
                {"type": "text", "text": ", "},
                {"type": "text", "text": "please", "marks": ["italic"]},
                {"type": "lineBreak"},
                {"type": "text", "text": "thanks"}
            ]},
            {"type": "list", "ordered": false, "items": [
                [{"type": "paragraph", "content": [{"type": "text", "text": "one"}]}],
                [{"type": "paragraph", "content": [{"type": "text", "text": "two", "marks": ["underline"]}]}]
            ]},
            {"type": "paragraph", "content": [{"type": "text", "text": "small"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "plain"}]}
        ])
    );
}

/// C12: a link keeps its target only when it is `https:` or `mailto:`; any other keeps its text.
#[test]
fn rich_text_links_keep_only_https_and_mailto() {
    let html = r#"<p><a href="https://example.com/a">site</a> <a href="mailto:a@example.com">mail</a>
        <a href="javascript:alert(1)">js</a> <a href="file:///etc/passwd">file</a>
        <a href="smb://host/share">smb</a> <a href="data:text/html,x">data</a> <a href=" HTTPS://x.example ">up</a></p>"#;
    let parsed = parse(html, 1 << 20);
    let content = parsed[0]["content"].as_array().unwrap();
    let links: Vec<&str> = content
        .iter()
        .filter(|i| i["type"] == "link")
        .map(|i| i["href"].as_str().unwrap())
        .collect();
    assert_eq!(
        links,
        ["https://example.com/a", "mailto:a@example.com", "HTTPS://x.example"]
    );
    let text: String = content
        .iter()
        .filter(|i| i["type"] == "text")
        .map(|i| i["text"].as_str().unwrap())
        .collect();
    for kept in ["js", "file", "smb", "data"] {
        assert!(text.contains(kept), "{text}");
    }
}

/// The parse reads at most the limit's bytes, at a character boundary.
#[test]
fn the_parse_is_bounded() {
    let html = format!("<p>{}</p>", "é".repeat(1000));
    let parsed = parse(&html, 11);
    let text = parsed[0]["content"][0]["text"].as_str().unwrap();
    assert!(text.len() <= 11, "{text}");
}

/// Control characters in rich text become U+FFFD (C19).
#[test]
fn control_characters_in_rich_text_are_replaced() {
    let parsed = parse("<p>a\u{0007}b</p>", 1 << 20);
    assert_eq!(parsed[0]["content"][0]["text"], "a\u{FFFD}b");
}
