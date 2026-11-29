//! Rich text in the core (kn-dev spec p2/46 R49) on `kn-rich-text`: the editor's document in
//! canonical form, a paste's HTML imported (`UiCore::import_html`, the editor's paste), and the
//! `href` check (R44) before a document is kept. Display (`to_text` for a cell, the document on a
//! record's detail) is `display.rs`'s.

use serde_json::Value;

/// A rich-text control's value as the editor sent it, in canonical form (R49): the control holds
/// a document's JSON text. A document (or its text) the check accepts is put in canonical form; a
/// string that is not a document's JSON is HTML, imported (a paste, ops/ui-portability R28); a
/// document the check refuses (a bad `href`, an unknown node) is kept as sent, for the field's
/// check to refuse. Empty stays empty.
pub(crate) fn control(value: &Value) -> Value {
    let document = match value {
        Value::Object(_) => value.clone(),
        Value::String(text) if text.trim().is_empty() => return Value::from(""),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(parsed @ Value::Object(_)) => parsed,
            _ => kn_rich_text::to_value(&kn_rich_text::import_html(text)),
        },
        _ => return value.clone(),
    };
    match kn_rich_text::check(&document) {
        Ok(checked) => Value::from(crate::json::canonical(&kn_rich_text::to_value(
            &kn_rich_text::canonicalize(checked),
        ))),
        Err(_) => value.clone(),
    }
}

/// Pasted HTML as a canonical `rich-text.v1` document (ops/ui-portability R28): what the editor
/// inserts at its cursor. Every `href` is checked on the way in; a refused one is dropped.
pub(crate) fn import_html(html: &str) -> Value {
    kn_rich_text::to_value(&kn_rich_text::canonicalize(kn_rich_text::import_html(html)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../../../kn-protocol/schemas/ui/rich-text-vectors.json");

    fn vectors() -> Value {
        serde_json::from_str(VECTORS).expect("rich-text-vectors.json")
    }

    #[test]
    fn the_canonical_vectors_through_the_control() {
        for case in vectors()["canonical"].as_array().expect("canonical") {
            let sent = Value::from(case["input"].to_string());
            let kept: Value =
                serde_json::from_str(control(&sent).as_str().expect("text")).expect("JSON");
            assert_eq!(kept, case["output"], "{}", case["name"]);
        }
    }

    #[test]
    fn the_import_vectors_through_paste_and_the_control() {
        for case in vectors()["import"].as_array().expect("import") {
            let html = case["html"].as_str().expect("html");
            assert_eq!(import_html(html), case["doc"], "{}", case["name"]);
            if !html.trim().is_empty() && serde_json::from_str::<Value>(html).is_err() {
                let kept: Value =
                    serde_json::from_str(control(&Value::from(html)).as_str().expect("text"))
                        .expect("JSON");
                assert_eq!(kept, case["doc"], "{}", case["name"]);
            }
        }
    }

    #[test]
    fn a_refused_document_is_kept_as_sent() {
        for case in vectors()["invalid"].as_array().expect("invalid") {
            if !case["doc"].is_object() {
                continue;
            }
            let sent = Value::from(case["doc"].to_string());
            assert_eq!(control(&sent), sent, "{}", case["name"]);
        }
        assert_eq!(control(&Value::from("  ")), Value::from(""));
    }
}
