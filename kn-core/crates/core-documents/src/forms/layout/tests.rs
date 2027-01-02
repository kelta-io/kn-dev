#![allow(clippy::unwrap_used)]

use core_wasm::render::{AnswerBox, NodeOverflow, OverflowReason, RenderError, Warning};

use super::*;

fn paragraph(content: Value) -> Value {
    json!({"type": "paragraph", "content": content})
}

fn words(text: &str) -> Value {
    paragraph(json!([{"type": "text", "text": text}]))
}

fn answer(field: &str) -> Value {
    json!({"type": "answer", "field": field, "height": 7})
}

fn mark(field: &str, option: Option<&str>) -> Value {
    let mut mark = json!({"type": "answerMark", "field": field});
    if let Some(option) = option {
        mark["option"] = json!(option);
    }
    mark
}

/// A form with a field of each kind, and one box for each.
fn item() -> Map<String, Value> {
    json!({
        "key": "small", "label": "Small", "collection": "people", "signer": "user",
        "layout": {"body": [
            words("A small form"),
            answer("name"),
            paragraph(json!([mark("agree", None), {"type": "text", "text": " I agree"}])),
            {"type": "grid", "columns": [{"fr": 1}, {"fr": 1}], "rows": [{"cells": [
                {"blocks": [paragraph(json!([mark("size", Some("s"))]))]},
                {"blocks": [paragraph(json!([mark("size", Some("l"))]))]}]}]},
            paragraph(json!([{"type": "statement"}])),
            {"type": "signature", "height": 12},
            {"type": "signedOn", "height": 6}
        ]},
        "fields": [
            {"name": "name", "label": "Name", "type": "text", "maxLength": 9},
            {"name": "agree", "label": "I agree", "type": "checkbox"},
            {"name": "size", "label": "Size", "type": "choice",
             "options": [{"value": "s", "label": "Small"}, {"value": "l", "label": "Large"}]}
        ],
        "signature": {"statement": "All of it is true."}
    })
    .as_object()
    .unwrap()
    .clone()
}

fn layout_limits() -> templates::Limits {
    templates::Limits::default()
}

/// Each problem as its pointer and its reason.
fn reasons(item: &Map<String, Value>) -> Vec<(String, String)> {
    problems(&Form::of(item).unwrap(), item, &layout_limits(), &BTreeMap::new())
        .into_iter()
        .map(|e| {
            assert_eq!(e.code(), LAYOUT_INVALID, "{e:?}");
            (e.field.clone().unwrap(), e.meta["reason"].as_str().unwrap().to_owned())
        })
        .collect()
}

fn changed(change: impl FnOnce(&mut Map<String, Value>)) -> Vec<(String, String)> {
    let mut item = item();
    change(&mut item);
    reasons(&item)
}

fn at(pointer: &str, reason: &str) -> (String, String) {
    (pointer.to_owned(), reason.to_owned())
}

fn body(item: &mut Map<String, Value>) -> &mut Vec<Value> {
    item["layout"]["body"].as_array_mut().unwrap()
}

#[test]
fn exactly_one_source() {
    let mut both = item();
    assert!(one_source(&both).is_none());
    both.insert("source".into(), json!("AAAA"));
    assert_eq!(one_source(&both).unwrap().code(), SOURCE_REQUIRED);
    both.remove("layout");
    assert!(one_source(&both).is_none());
    both.insert("source".into(), Value::Null);
    assert_eq!(one_source(&both).unwrap().code(), SOURCE_REQUIRED);
}

#[test]
fn every_box_once() {
    assert_eq!(reasons(&item()), []);
    // The date alone is a choice.
    assert_eq!(changed(|i| drop(body(i).pop())), []);
    for (index, pointer) in [
        (1, "fields/0"),
        (2, "fields/1"),
        (4, "signature/statement"),
        (5, "signature"),
    ] {
        assert_eq!(
            changed(|i| drop(body(i).remove(index))),
            [at(pointer, "notPlaced")],
            "{index}"
        );
    }
    assert_eq!(
        changed(|i| drop(body(i).remove(3))),
        [
            at("fields/2/options/0", "notPlaced"),
            at("fields/2/options/1", "notPlaced")
        ]
    );
    assert_eq!(
        changed(|i| body(i).push(answer("name"))),
        [at("layout/body/7", "placedTwice")]
    );
    assert_eq!(
        changed(|i| body(i).push(json!({"type": "signature", "height": 9}))),
        [at("layout/body/7", "placedTwice")]
    );
    assert_eq!(
        changed(|i| body(i).push(answer("other"))),
        [at("layout/body/7/field", "unknownField")]
    );
    for (inline, at_option) in [
        (mark("size", Some("xl")), true),
        (mark("size", None), true),
        (mark("agree", Some("s")), true),
        (mark("name", None), false),
    ] {
        let (member, reason) = if at_option {
            ("option", "unknownOption")
        } else {
            ("field", "wrongKind")
        };
        assert_eq!(
            changed(|i| body(i).push(paragraph(json!([inline])))),
            [at(&format!("layout/body/7/content/0/{member}"), reason)]
        );
    }
    assert_eq!(
        changed(|i| body(i).push(answer("agree"))),
        [at("layout/body/7/field", "wrongKind")]
    );
    for region in ["header", "footer"] {
        assert_eq!(
            changed(|i| i["layout"][region] = json!([paragraph(json!([{"type": "statement"}]))])),
            [at(&format!("layout/{region}/0/content/0"), "repeated")]
        );
    }
}

#[test]
fn a_layout_carries_no_place() {
    let place = json!({"page": 1, "x": 1, "y": 1, "width": 9, "height": 9});
    assert_eq!(
        changed(|i| {
            i["fields"][0]["place"] = place.clone();
            i["fields"][1]["pdfField"] = json!("Agree");
            i["fields"][2]["options"][1]["place"] = place.clone();
            i["signature"]["place"] = place.clone();
            i["signature"]["datePlace"] = place.clone();
        }),
        [
            at("fields/0/place", "placeNotAllowed"),
            at("fields/1/pdfField", "placeNotAllowed"),
            at("fields/2/options/1/place", "placeNotAllowed"),
            at("signature/place", "placeNotAllowed"),
            at("signature/datePlace", "placeNotAllowed"),
        ]
    );
}

#[test]
fn a_comb_needs_a_length() {
    let comb = |i: &mut Map<String, Value>| body(i)[1]["border"] = json!("comb");
    assert_eq!(changed(comb), []);
    assert_eq!(
        changed(|i| {
            comb(i);
            i["fields"][0].as_object_mut().unwrap().remove("maxLength");
        }),
        [at("layout/body/1", "combNeedsLength")]
    );
}

#[test]
fn a_layout_has_a_documents_limits() {
    let mut item = item();
    body(&mut item).push(json!({"type": "image", "asset": "logo"}));
    let form = Form::of(&item).unwrap();
    let found = |limits: &templates::Limits, sizes: &[(&str, Option<u64>)]| -> Vec<(String, String)> {
        let sizes = sizes.iter().map(|(key, size)| ((*key).to_owned(), *size)).collect();
        problems(&form, &item, limits, &sizes)
            .iter()
            .map(|e| (e.field.clone().unwrap(), e.code().to_owned()))
            .collect()
    };
    let few = templates::Limits {
        max_blocks: 3,
        ..layout_limits()
    };
    assert_eq!(
        found(&few, &[("logo", Some(9))]),
        [at("layout/body", templates::TOO_COMPLEX)]
    );
    assert_eq!(
        found(&layout_limits(), &[]),
        [at("layout/body/7/asset", templates::REFERENCE)]
    );
    assert_eq!(asset_keys(&item), BTreeSet::from(["logo".to_owned()]));
}

// ---- The drawing -----------------------------------------------------------------------------

/// The renderer's answer for [`item`]: one box under the other.
fn output(item: &Map<String, Value>) -> Output {
    let boxes = region(of(item).unwrap(), "body")
        .into_iter()
        .filter(|node| node.role != Role::Statement)
        .enumerate()
        .map(|(index, node)| AnswerBox {
            pointer: node.pointer,
            page: 1,
            x: 40.0,
            y: 30.0 * index as f64,
            width: 200.0,
            height: 20.0,
        })
        .collect();
    Output {
        pdf: Some(b"%PDF-1.7".to_vec()),
        page_count: 1,
        pages: Vec::new(),
        values: Vec::new(),
        warnings: Vec::new(),
        boxes,
        overflows: Vec::new(),
    }
}

fn refused(change: impl FnOnce(&mut Output)) -> Vec<(String, String, Map<String, Value>)> {
    let mut output = output(&item());
    change(&mut output);
    let limits = Limits {
        max_pages: 2,
        max_source_bytes: 100,
        ..Limits::default()
    };
    accept(&item(), output, &limits)
        .unwrap_err()
        .into_iter()
        .map(|e| (e.field.clone().unwrap(), e.code().to_owned(), e.meta.clone()))
        .collect()
}

#[test]
fn what_a_signer_could_not_see_is_refused() {
    let one = |change: fn(&mut Output), pointer: &str, code: &str, member: &str, value: Value| {
        let found = refused(change);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].0.as_str(), found[0].1.as_str()), (pointer, code));
        assert_eq!(found[0].2[member], value);
    };
    let too_large = super::super::SOURCE_TOO_LARGE;
    one(|o| o.page_count = 3, "layout", too_large, "reason", json!("pages"));
    one(
        |o| o.pdf = Some(vec![0; 101]),
        "layout",
        too_large,
        "reason",
        json!("bytes"),
    );
    one(
        |o| {
            o.overflows.push(NodeOverflow {
                pointer: "/body/0".into(),
                reason: OverflowReason::Page,
            });
        },
        "layout/body/0",
        LAYOUT_OVERFLOW,
        "reason",
        json!("page"),
    );
    one(
        |o| o.boxes[1].y = 15.0,
        "layout/body/2/content/0",
        LAYOUT_INVALID,
        "reason",
        json!("overlaps"),
    );
    one(
        |o| {
            o.warnings.push(Warning {
                code: WarningCode::MissingGlyphs,
                count: 4,
            });
        },
        "layout",
        LAYOUT_GLYPHS,
        "count",
        json!(4),
    );
    // Boxes that touch, or stand on two pages, do not meet.
    let mut touching = output(&item());
    touching.boxes[1].y = 20.0;
    touching.boxes[2].y = 20.0;
    touching.boxes[2].page = 2;
    assert!(accept(&item(), touching, &Limits::default()).is_ok());
}

#[test]
fn each_render_failure_has_its_code() {
    let guest = |kind, pointer: Option<&str>| {
        RenderFailure::Guest(RenderError {
            kind,
            pointer: pointer.map(str::to_owned),
        })
    };
    for (failure, pointer, reason) in [
        (RenderFailure::Fuel, "layout", "limit"),
        (RenderFailure::Memory, "layout", "limit"),
        (RenderFailure::Deadline, "layout", "limit"),
        (RenderFailure::Stack, "layout", "limit"),
        (RenderFailure::InputTooLarge, "layout", "limit"),
        (RenderFailure::OutputTooLarge, "layout", "limit"),
        (RenderFailure::Trap, "layout", "layout"),
        (guest(ErrorKind::Image, Some("/body/3")), "layout/body/3", "image"),
        (guest(ErrorKind::Layout, Some("/header/0")), "layout/header/0", "layout"),
        (guest(ErrorKind::Layout, Some("/fileName")), "layout", "layout"),
        (guest(ErrorKind::Font, None), "layout", "layout"),
    ] {
        let error = not_drawable(&failure);
        assert_eq!(error.code(), LAYOUT_NOT_DRAWABLE);
        assert_eq!(error.field.as_deref(), Some(pointer), "{failure:?}");
        assert_eq!(error.meta["reason"], reason, "{failure:?}");
    }
}

#[test]
fn places_reach_their_field() {
    let mut item = item();
    body(&mut item)[1]["border"] = json!("comb");
    let (source, places) = accept(&item, output(&item), &Limits::default()).unwrap();
    let mut drawing = Drawing {
        source,
        places,
        pages: vec![(595.0, 842.0)],
        request_sha256: String::new(),
    };
    // What is stored reads back.
    drawing.places = serde_json::from_value(json!(drawing.places)).unwrap();
    let form = Form::of(&with_places(&item, &drawing).unwrap()).unwrap();
    let top = |place: &Option<Place>| place.as_ref().unwrap().y;
    let name = form.field("name").unwrap();
    assert_eq!(top(&name.place), 0.0);
    assert_eq!(name.place.as_ref().unwrap().border.as_deref(), Some("comb"));
    assert_eq!(top(&form.field("agree").unwrap().place), 30.0);
    let size = form.field("size").unwrap();
    assert!(size.place.is_none());
    assert_eq!((top(&size.options[0].place), top(&size.options[1].place)), (60.0, 90.0));
    assert_eq!(
        (top(&form.signature.place), top(&form.signature.date_place)),
        (120.0, 150.0)
    );
    // A box with no place would silently never be drawn.
    drawing.places.remove(0);
    assert!(with_places(&item, &drawing).is_err());
}

#[test]
fn a_layout_is_drawn_in_one_locale() {
    let light = crate::prepare::built_in_light();
    let ask = |item: &Map<String, Value>, light: &Map<String, Value>, data: &[u8]| {
        let asset = Asset {
            key: "logo".into(),
            media_type: "image/png".into(),
            data: data.to_vec(),
        };
        Request::of(item, light, vec![asset])
    };
    let mut item = item();
    let first = ask(&item, &light, b"a");
    assert_eq!(first.locale, LOCALE);
    assert_eq!(
        first.template["body"][4]["content"][0],
        json!({"type": "text", "text": "All of it is true."})
    );
    assert_eq!(first.template["style"]["color"], light["fg"]);
    // Nothing of a layout that is not drawn reaches the renderer.
    item["layout"]["redraw"] = json!(2);
    assert_eq!(ask(&item, &light, b"a").digest(), first.digest());
    // A reader's or a record's locale draws nothing.
    item.insert("locale".into(), json!({"source": "field", "field": "language"}));
    assert_eq!(ask(&item, &light, b"a").digest(), first.digest());
    // An image, a colour and the locale are in the digest.
    assert_ne!(ask(&item, &light, b"b").digest(), first.digest());
    let mut dark = light.clone();
    dark.insert("fg".into(), json!("#123456"));
    assert_ne!(ask(&item, &dark, b"a").digest(), first.digest());
    item.insert("locale".into(), json!({"source": "fixed", "value": "de_DE"}));
    let german = ask(&item, &light, b"a");
    assert_eq!(german.locale, "de_DE");
    assert_ne!(german.digest(), first.digest());
}
