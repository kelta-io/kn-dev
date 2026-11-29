//! `kn.html-document`'s model (kn-dev spec p4/16 G8, p2/46 R25): the frame document the renderer
//! shows (`egress::frame`, a security path), its height, and the parked remote images. Images
//! load for the document the reader asked about only: another one starts blocked again.

use serde_json::{Map, Value};

use crate::controller::Controller;
use crate::egress::frame::{frame_document, frame_height};
use crate::io::Io;
use crate::json::object;

fn blocked(props: &Map<String, Value>) -> u64 {
    props
        .get("blockedImages")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn content(props: &Map<String, Value>) -> &str {
    props
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The model (`render-models/kn.html-document.v1`).
pub(crate) fn html_document_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
) -> Value {
    let count = blocked(props);
    let loaded = count > 0
        && controller.local(node, "loadedFor").and_then(Value::as_str) == Some(content(props));
    object([
        (
            "document",
            Value::from(frame_document(content(props), loaded)),
        ),
        ("height", Value::from(frame_height(props.get("height")))),
        ("blockedImages", Value::from(count)),
        ("imagesLoaded", Value::Bool(loaded)),
    ])
}

/// `loadImages`: the parked images of this document load.
pub(crate) fn html_document_event(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    if name != "loadImages" {
        return false;
    }
    if blocked(props) > 0 {
        controller.set_local(io, node, "loadedFor", Value::from(content(props)));
    }
    true
}
