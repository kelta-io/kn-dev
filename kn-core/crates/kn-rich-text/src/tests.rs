//! The shared vectors (`kn-protocol/schemas/ui/rich-text-vectors.json`, kn-dev spec
//! ops/ui-portability §6) and the bounds the vectors cannot show.

use serde_json::{Value, json};

use super::*;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../schemas/ui/rich-text-vectors.json")).unwrap()
}

fn cases(section: &str) -> Vec<Value> {
    vectors()[section].as_array().unwrap().clone()
}

fn name(case: &Value) -> &str {
    case["name"].as_str().unwrap()
}

/// R25: every valid document passes the check; every invalid one fails at its pointer.
#[test]
fn schema_vectors() {
    for case in cases("valid") {
        let document = check(&case["doc"]).unwrap_or_else(|v| panic!("{}: {v:?}", name(&case)));
        let canonical = to_value(&canonicalize(document));
        assert!(
            check(&canonical).is_ok(),
            "{}: its canonical form is valid",
            name(&case)
        );
    }
    for case in cases("invalid") {
        let violation = check(&case["doc"]).expect_err(name(&case));
        assert_eq!(violation.path, case["pointer"].as_str().unwrap(), "{}", name(&case));
    }
}

/// R26: each input's canonical form, which is its own canonical form.
#[test]
fn canonical_form() {
    for case in cases("canonical") {
        let canonical = to_value(&canonicalize(check(&case["input"]).unwrap()));
        assert_eq!(canonical, case["output"], "{}", name(&case));
        let again = to_value(&canonicalize(check(&canonical).unwrap()));
        assert_eq!(again, canonical, "{}: canonical twice", name(&case));
    }
}

/// R28: each HTML imports as its document, which is valid and canonical.
#[test]
fn import_vectors() {
    for case in cases("import") {
        let imported = to_value(&import_html(case["html"].as_str().unwrap()));
        assert_eq!(imported, case["doc"], "{}", name(&case));
        let checked = check(&imported).unwrap_or_else(|v| panic!("{}: {v:?}", name(&case)));
        assert_eq!(to_value(&canonicalize(checked)), imported, "{}: canonical", name(&case));
    }
}

/// R29: each document's text.
#[test]
fn text_vectors() {
    for case in cases("text") {
        let document = check(&case["doc"]).unwrap();
        assert_eq!(to_text(&document), case["text"].as_str().unwrap(), "{}", name(&case));
    }
}

/// R30: `to_html` writes each document's HTML, and `import(to_html(d)) == d`. Every other
/// vector's canonical document round-trips too.
#[test]
fn round_trip_vectors() {
    for case in cases("roundTrip") {
        let document = check(&case["doc"]).unwrap();
        assert_eq!(canonicalize(document.clone()), document, "{}: canonical", name(&case));
        let html = to_html(&document);
        assert_eq!(html, case["html"].as_str().unwrap(), "{}", name(&case));
        assert_eq!(import_html(&html), document, "{}", name(&case));
    }
    let mut documents: Vec<Value> = cases("valid").into_iter().map(|c| c["doc"].clone()).collect();
    documents.extend(cases("canonical").into_iter().map(|c| c["output"].clone()));
    documents.extend(cases("import").into_iter().map(|c| c["doc"].clone()));
    documents.extend(cases("text").into_iter().map(|c| c["doc"].clone()));
    for value in documents {
        let document = canonicalize(check(&value).unwrap());
        assert_eq!(import_html(&to_html(&document)), document, "{value}");
    }
}

/// `to_html` checks an `href` again: a link built in code with a refused one is its text.
#[test]
fn to_html_checks_href_again() {
    let document = Document {
        children: vec![Block::Paragraph(vec![Inline::Link {
            href: "javascript:alert(1)".into(),
            children: vec![Text::plain("<x>")],
        }])],
    };
    assert_eq!(to_html(&document), "<p>&lt;x&gt;</p>");
}

/// The importer never recurses without bound: deep nesting is unwrapped past the limit.
#[test]
fn deep_nesting_is_bounded() {
    let html = format!("{}x{}", "<b>".repeat(100_000), "</b>".repeat(100_000));
    let document = import_html(&html);
    assert_eq!(to_text(&document), "x");
    let lists = format!("{}y{}", "<ul><li>".repeat(5_000), "</li></ul>".repeat(5_000));
    let document = import_html(&lists);
    assert_eq!(to_text(&document), "y");
    assert!(check(&to_value(&document)).is_ok());
}

/// A written value (R27): HTML is imported, a document made canonical, anything else kept for
/// the check to refuse.
#[test]
fn coerce_and_served() {
    let doc = json!({"type": "doc", "version": 1, "children": [{"type": "paragraph", "children": [{"type": "text", "text": "a"}]}]});
    assert_eq!(coerce(json!("<p>a</p>")), doc);
    assert_eq!(coerce(json!(3)), json!(3));
    assert_eq!(served(&json!("<p>a</p>")), doc);
    assert_eq!(served(&Value::String(doc.to_string())), doc);
    assert_eq!(value_text(&json!("<p>a</p>")), "a");
    assert_eq!(value_text(&json!(3)), "");
}
