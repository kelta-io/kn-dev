//! `kn.image` (kn-dev spec p2/45 R20–R22): one image from a URL or a kn-files attachment. The core
//! decides what may load: a `url` only when it is `https` ([`image_url`]), so an `http:` URL never
//! reaches an `img`; an `attachment` (a kn-files attachment id) through kn-files' own routes, the
//! manifest's `kn-files` `attachment` (`GET`) and `download-links` (`POST`): a `STORED` attachment
//! of an image type gets a short-lived download link, which is the image's `src`.
//!
//! The link is asked for when the renderer first shows the image near the view (`show`), not on
//! mount, and marked `expired` at its `expiresAt`; the next `show` (the image scrolled back, the
//! zoom dialog opened, or a load failed on the old link) asks for a fresh one. A link is never
//! asked for on a timer alone: each one is an audit event in kn-files.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, JSON_API};
use crate::egress::{Request, image_url};
use crate::format::instant_of;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};

pub(crate) const KEY: &str = "kn.image";
/// The attachment types `kn.image` shows (R20); any other shows the fallback.
pub(crate) const IMAGE_TYPES: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/heic",
];
const MODULE: &str = "kn-files";
/// The shortest wait before a link is marked expired.
const MIN_EXPIRY_MS: i64 = 1_000;
/// The longest wait: a link that lives longer is marked expired after a day (a host timer holds
/// at most 2^31 − 1 ms, and kn-files' links live minutes).
const MAX_EXPIRY_MS: i64 = 86_400_000;

/// A kn-files attachment id: a UUID's text.
fn attachment_id(value: Option<&Value>) -> Option<&str> {
    let id = value?.as_str()?;
    let parts: Vec<&str> = id.split('-').collect();
    let shape = [8, 4, 4, 4, 12];
    (parts.len() == 5
        && parts
            .iter()
            .zip(shape)
            .all(|(part, len)| part.len() == len && part.bytes().all(|b| b.is_ascii_hexdigit())))
    .then_some(id)
}

fn routes<'a>(env: &'a Env<'_>) -> Option<(&'a Value, &'a Value)> {
    Some((
        env.module_route(MODULE, "attachment", "GET")?,
        env.module_route(MODULE, "download-links", "POST")?,
    ))
}

fn alt_of(props: &Map<String, Value>) -> Value {
    if props.get("decorative") == Some(&Value::Bool(true)) {
        return Value::from("");
    }
    props
        .get("alt")
        .and_then(Value::as_str)
        .map_or_else(|| Value::from(""), Value::from)
}

/// `kn.image`'s model (`render-models/kn.image.v1`): where the image comes from, where it stands
/// (`idle` until shown, `loading`, `ready` with its `src`, or `fallback`), and its alt text.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let alt = alt_of(props);
    let shaped = |source: &str, status: &str, src: Option<&str>, expired: bool| {
        object([
            ("source", Value::from(source)),
            ("status", Value::from(status)),
            ("src", src.map_or(Value::Null, Value::from)),
            ("expired", Value::Bool(expired)),
            ("alt", alt.clone()),
        ])
    };
    if props.contains_key("attachment") {
        if attachment_id(props.get("attachment")).is_none() || routes(env).is_none() {
            return shaped("attachment", "fallback", None, false);
        }
        let status = controller
            .local(node, "status")
            .and_then(Value::as_str)
            .unwrap_or("idle");
        let src = controller.local(node, "src").and_then(Value::as_str);
        let expired = controller.local(node, "expired") == Some(&Value::Bool(true));
        return shaped("attachment", status, src, expired);
    }
    match props.get("url").and_then(Value::as_str).and_then(image_url) {
        Some(src) => shaped("url", "ready", Some(src), false),
        None => shaped("url", "fallback", None, false),
    }
}

fn fallback(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.set_local(io, node, "status", Value::from("fallback"));
    controller.set_local(io, node, "src", Value::Null);
}

fn ask_link(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, id: &str) {
    let Some((_, link)) = routes(env) else {
        return fallback(controller, io, node);
    };
    let mut request = Request::post(
        env.module_path(link, &[id.to_owned()]),
        Value::Null,
        REQUEST_TIMEOUT_MS,
    );
    request.body = None;
    request
        .headers
        .insert("Accept".into(), Value::from(JSON_API));
    if !controller.block_http(io, node, "link", request) {
        fallback(controller, io, node);
    }
}

/// `show`: the image is near the view. An attachment not read yet reads; an expired link is
/// asked for again; anything else waits.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    if name != "show" {
        return false;
    }
    let Some(id) = attachment_id(props.get("attachment")).map(str::to_owned) else {
        return true;
    };
    if controller.block_busy(node, "attachment") || controller.block_busy(node, "link") {
        return true;
    }
    let status = controller
        .local(node, "status")
        .and_then(Value::as_str)
        .unwrap_or("idle")
        .to_owned();
    let expired = controller.local(node, "expired") == Some(&Value::Bool(true));
    match status.as_str() {
        "idle" => {
            let Some((attachment, _)) = routes(env) else {
                return true;
            };
            let mut request = Request::get(
                env.module_path(attachment, &[id]),
                Vec::new(),
                REQUEST_TIMEOUT_MS,
            );
            request
                .headers
                .insert("Accept".into(), Value::from(JSON_API));
            controller.set_local(io, node, "status", Value::from("loading"));
            if !controller.block_http(io, node, "attachment", request) {
                fallback(controller, io, node);
            }
        }
        "ready" if expired => ask_link(controller, io, env, node, &id),
        _ => {}
    }
    true
}

/// The attachment's read, then its link's.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(props) = controller.block_props(node).cloned() else {
        return;
    };
    let Some(id) = attachment_id(props.get("attachment")).map(str::to_owned) else {
        return;
    };
    let attributes = reply
        .ok_body()
        .and_then(|body| body.get("data"))
        .and_then(|data| data.get("attributes"));
    match step {
        "attachment" => {
            let shown = attributes.is_some_and(|attributes| {
                str_of(attributes, "status") == Some("STORED")
                    && str_of(attributes, "contentType").is_some_and(|kind| {
                        IMAGE_TYPES.contains(&kind.to_ascii_lowercase().as_str())
                    })
            });
            if shown {
                ask_link(controller, io, env, node, &id);
            } else {
                fallback(controller, io, node);
            }
        }
        "link" => {
            let Some(src) = attributes
                .and_then(|attributes| str_of(attributes, "url"))
                .and_then(image_url)
            else {
                return fallback(controller, io, node);
            };
            controller.set_local(io, node, "src", Value::from(src));
            controller.set_local(io, node, "status", Value::from("ready"));
            controller.set_local(io, node, "expired", Value::Bool(false));
            let now = instant_of(&Value::from(env.now));
            let expires = attributes
                .and_then(|attributes| attributes.get("expiresAt"))
                .and_then(instant_of);
            if let (Some(now), Some(expires)) = (now, expires) {
                let wait = (expires.as_millisecond() - now.as_millisecond())
                    .clamp(MIN_EXPIRY_MS, MAX_EXPIRY_MS);
                controller.block_timer(io, node, "expiry", u64::try_from(wait).unwrap_or(0));
            }
        }
        _ => {}
    }
}

/// The link's `expiresAt` passed: the next `show` asks for a new one.
pub(crate) fn fired(controller: &mut Controller, io: &mut Io, node: &str, step: &str) {
    if step == "expiry" {
        controller.set_local(io, node, "expired", Value::Bool(true));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_attachment_id_is_a_uuid() {
        assert_eq!(
            attachment_id(Some(&json!("0190a0c0-0000-7000-8000-000000000001"))),
            Some("0190a0c0-0000-7000-8000-000000000001")
        );
        for refused in [
            json!("../../api/users"),
            json!("0190a0c0-0000-7000-8000-00000000000"),
            json!("0190a0c0-0000-7000-8000-00000000000g"),
            json!("0190a0c0/0000-7000-8000-000000000001"),
            json!(42),
        ] {
            assert_eq!(attachment_id(Some(&refused)), None, "{refused}");
        }
    }
}
