//! What a review freezes and a signature signs (kn-dev spec p6/17 R17, R20, R22).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::values::{Filled, Source, is_blank};
use super::{FieldKind, Form, FormField, Place, Write};

/// The signed content (R17). Its `Serialize` is only for the sealed columns and the digest.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    /// The form document's wire id.
    pub form_document: String,
    /// The template's key.
    pub template: String,
    /// The template's version.
    pub template_version: i32,
    /// The source PDF's SHA-256, in hex.
    pub source: String,
    /// Every field's final value; null for none.
    pub fields: BTreeMap<String, Value>,
    /// The statement shown.
    pub statement: String,
    /// The signer's wire id.
    pub signer: String,
    /// The document's locale.
    pub locale: String,
    /// The document's time zone.
    pub time_zone: String,
    /// 32 random bytes in base64url: without them a short answer could be guessed from the
    /// digest.
    pub salt: String,
}

/// Never the values.
impl std::fmt::Debug for Content {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Content")
            .field("form_document", &self.form_document)
            .finish_non_exhaustive()
    }
}

impl Content {
    /// The RFC 8785 form.
    pub fn canonical(&self) -> String {
        kn_service::operation_plan::jcs(&serde_json::to_value(self).unwrap_or(Value::Null))
    }

    /// `contentDigest`: the SHA-256 of [`Self::canonical`], in lowercase hex.
    pub fn digest(&self) -> String {
        crate::sha256_hex(self.canonical().as_bytes())
    }
}

/// What a review seals: the content, and what core needs to draw and write exactly it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frozen {
    /// What is signed.
    pub content: Content,
    /// Each field's typed value for the renderer, where it is not null.
    pub draw: BTreeMap<String, Value>,
    /// Where each value came from.
    pub sources: BTreeMap<String, Source>,
    /// Each record path the writes copy: `{"value": …}` or `{"reference": {type, id}}`.
    pub paths: BTreeMap<String, Value>,
    /// The signed PDF's name.
    pub file_name: String,
}

impl std::fmt::Debug for Frozen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frozen")
            .field("content", &self.content)
            .finish_non_exhaustive()
    }
}

// ---- The page --------------------------------------------------------------------------------

/// What goes in the signature's box and the date's.
#[derive(Clone, Copy, Debug)]
pub enum Signed<'a> {
    /// Nothing yet: a blank form or a review.
    No,
    /// The typed name, and the date in the document's zone.
    Typed(&'a str, &'a str),
    /// The request's image, and the date.
    Drawn(&'a str),
}

fn item(field: Option<&FormField>, place: &Place, content: Value) -> Value {
    let comb = place.border.as_deref() == Some("comb");
    json!({
        "field": field.map(|f| &f.name),
        "place": place,
        "cells": field.and_then(|f| f.max_length).filter(|_| comb),
        "lines": field.and_then(|f| f.lines).unwrap_or(1),
        "align": field.and_then(|f| f.align.as_deref()).unwrap_or("start"),
        "content": content,
    })
}

/// The renderer's items of `form` (`form-render.v1`): every box of every field, so that a border
/// is drawn round an empty one, then the signature and its date.
pub fn items(form: &Form, value: impl Fn(&FormField) -> (Value, Value), signed: Signed<'_>) -> String {
    let mut items = Vec::new();
    for field in &form.fields {
        let (value, draw) = value(field);
        let mark = |on: bool| if on { json!({"type": "mark"}) } else { Value::Null };
        if let Some(place) = &field.place {
            let content = if field.kind == FieldKind::Checkbox {
                mark(value == json!(true))
            } else if draw.is_null() {
                Value::Null
            } else {
                let text = draw.get("type").and_then(Value::as_str) == Some("text");
                let format = field.format.as_ref().filter(|_| !text);
                json!({"type": "value", "value": draw, "format": format, "labels": field.labels})
            };
            items.push(item(Some(field), place, content));
        }
        for option in &field.options {
            let chosen = value.as_str() == Some(option.value.as_str());
            if let Some(place) = &option.place {
                items.push(item(Some(field), place, mark(chosen)));
            }
        }
    }
    let (signature, date) = match signed {
        Signed::No => (Value::Null, None),
        Signed::Typed(name, date) => (
            json!({"type": "value", "value": {"type": "text", "value": name}, "format": null}),
            Some(date),
        ),
        Signed::Drawn(date) => (json!({"type": "signature"}), Some(date)),
    };
    if let Some(place) = &form.signature.place {
        items.push(item(None, place, signature));
    }
    if let Some(place) = &form.signature.date_place {
        let content = date.map_or(
            Value::Null,
            |date| json!({"type": "value", "value": {"type": "date", "value": date}, "format": null}),
        );
        items.push(item(None, place, content));
    }
    json!({"items": items}).to_string()
}

/// The items of a form with no values (R25).
pub fn blank_items(form: &Form) -> String {
    items(form, |_| (Value::Null, Value::Null), Signed::No)
}

/// The items of `frozen`.
pub fn frozen_items(form: &Form, frozen: &Frozen, signed: Signed<'_>) -> String {
    items(
        form,
        |field| {
            let of = |map: &BTreeMap<String, Value>| map.get(&field.name).cloned().unwrap_or(Value::Null);
            (of(&frozen.content.fields), of(&frozen.draw))
        },
        signed,
    )
}

/// How many `•` stand for a protected value: always as many, so its length does not show.
const MASK: usize = 8;

/// The items of a preview (R38): the sample record's values, sample text in the signer's boxes,
/// and `•` for a protected value, whoever looks.
pub fn preview_items(form: &Form, values: &BTreeMap<String, Filled>, today: &str) -> String {
    items(
        form,
        |field| {
            let given = values.get(&field.name).filter(|f| !is_blank(&f.value));
            let marked = matches!(field.kind, FieldKind::Checkbox | FieldKind::Choice);
            if field.protected && !marked {
                let length = field.max_length.map_or(MASK, |most| MASK.min(most as usize));
                let mask = "•".repeat(length);
                return (json!(mask), json!({"type": "text", "value": mask}));
            }
            match given {
                // A protected box is marked as the sample would be, never as the record is.
                Some(filled) if !field.protected => (filled.value.clone(), filled.draw.clone()),
                _ => sample(field, today),
            }
        },
        Signed::Typed("Sample Signature", today),
    )
}

fn sample(field: &FormField, today: &str) -> (Value, Value) {
    match field.kind {
        FieldKind::Text => {
            let most = field.max_length.map_or(usize::MAX, |n| n as usize);
            let text: String = "Sample".chars().take(most).collect();
            (json!(text), json!({"type": "text", "value": text}))
        }
        FieldKind::Number => (json!("123"), json!({"type": "decimal", "value": "123"})),
        FieldKind::Money => {
            let currency = field.currency.as_deref().unwrap_or("USD");
            let value = json!({"type": "currency", "value": "123.00", "currency": currency});
            (json!("123.00"), value)
        }
        FieldKind::Date => (json!(today), json!({"type": "date", "value": today})),
        FieldKind::Checkbox => (json!(true), Value::Null),
        FieldKind::Choice => (json!(field.options.first().map(|o| &o.value)), Value::Null),
    }
}

// ---- The writes ------------------------------------------------------------------------------

/// The `(attributes, relationships)` of the record `write` creates (R22). A blank value is left
/// out, so the field's default applies.
pub fn write_body(write: &Write, frozen: &Frozen, signed_at: &str) -> (Map<String, Value>, Map<String, Value>) {
    let mut attributes = Map::new();
    let mut relationships = Map::new();
    for (target, source) in &write.set {
        let member = |name: &str| source.get(name).and_then(Value::as_str);
        let value = if let Some(answer) = member("answer") {
            frozen.content.fields.get(answer).cloned().unwrap_or(Value::Null)
        } else if let Some(path) = member("path") {
            let found = frozen.paths.get(path).unwrap_or(&Value::Null);
            if let Some(reference) = found.get("reference") {
                relationships.insert(target.clone(), json!({"data": reference}));
                continue;
            }
            found.get("value").cloned().unwrap_or(Value::Null)
        } else if let Some(constant) = source.get("value") {
            constant.clone()
        } else if source.get("signedAt").is_some() {
            json!(signed_at)
        } else {
            json!(frozen.content.form_document)
        };
        if !is_blank(&value) {
            attributes.insert(target.clone(), value);
        }
    }
    (attributes, relationships)
}
