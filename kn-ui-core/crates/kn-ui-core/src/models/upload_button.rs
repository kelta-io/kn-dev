//! `kn.upload-button` (kn-dev spec p4/16 G7, p2/46 R25): one file to a module's object storage.
//! The port of `UploadButton.tsx` and `upload.ts`. `pick` asks the host for one file with its
//! SHA-256 (`files.pick`, digest `sha256`: the bytes never enter the core); the create `POST`s the
//! file's facts to the module's route; its answer's `meta.upload` (`presigned-upload.v1`) is the
//! one link the file goes to (`upload`, R44: HTTPS on an `edge.connect-origins` origin, only the
//! link's listed headers); then the complete route, and every source of the page reads again. A
//! file over the link's `maxBytes` is refused before any byte is sent. Shown only when the manifest
//! lists both routes for `POST`.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, JSON_API};
use crate::egress::{Request, UPLOAD_HEADERS};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};

const FAILED: &str = "blocks.upload.failed";
const TOO_LARGE: &str = "blocks.upload.tooLarge";
const DONE: &str = "blocks.upload.done";

/// The node's two routes, when the manifest lists both for `POST`.
fn routes<'a>(props: &Map<String, Value>, env: &'a Env<'_>) -> Option<(&'a Value, &'a Value)> {
    let module = props.get("module").and_then(Value::as_str)?;
    let create = env.module_route(module, props.get("route").and_then(Value::as_str)?, "POST")?;
    let finish = env.module_route(
        module,
        props.get("complete").and_then(Value::as_str)?,
        "POST",
    )?;
    Some((create, finish))
}

/// The type a file is declared as: its `type` lower case without parameters, else octet-stream.
pub(crate) fn declared_type(media: &str) -> String {
    let base = media
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if base.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        base
    }
}

/// `data.meta.upload` (the created resource's own `meta`, kn-dev spec p6/04) of a create answer: an absolute `https` URL (checked again by egress), method
/// `PUT` or absent, of its headers only the listed names with string values, and `maxBytes`.
pub(crate) fn upload_link(document: &Value) -> Option<(String, Map<String, Value>, Option<u64>)> {
    let upload = document.get("data")?.get("meta")?.get("upload")?;
    let url = str_of(upload, "url")?;
    if !url.starts_with("https://") {
        return None;
    }
    if upload.get("method").is_some_and(|method| method != "PUT") {
        return None;
    }
    let mut headers = Map::new();
    for (name, value) in upload
        .get("headers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let lower = name.to_ascii_lowercase();
        if value.is_string() && UPLOAD_HEADERS.contains(&lower.as_str()) {
            headers.insert(lower, value.clone());
        }
    }
    let max = upload.get("maxBytes").and_then(Value::as_u64);
    Some((url.to_owned(), headers, max))
}

/// The first error's `code` (`^[A-Z][A-Z0-9_]{0,99}$`) and `detail` (non-blank, at most 500
/// characters) of a JSON:API error document.
pub(crate) fn first_error(document: Option<&Value>) -> (Option<String>, Option<String>) {
    let Some(first) = document
        .and_then(|document| document.get("errors"))
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
    else {
        return (None, None);
    };
    let code = str_of(first, "code").filter(|code| {
        let mut chars = code.chars();
        code.len() <= 100
            && chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    });
    let detail = str_of(first, "detail")
        .filter(|detail| !detail.trim().is_empty())
        .map(|detail| detail.chars().take(500).collect());
    (code.map(str::to_owned), detail)
}

/// A failed create's or completion's failure: the module's message for its code when the catalog
/// has one, else its detail, else `blocks.upload.failed`.
fn module_failure(env: &Env<'_>, module: &str, body: Option<&Value>) -> Value {
    let (code, detail) = first_error(body);
    if let Some(code) = code {
        let key = format!("module.{module}.error.{}", code.replace('_', "-"));
        if let Some(text) = env.message(&key, &Map::new()) {
            return failure(Some(&key), Some(text));
        }
    }
    match detail {
        Some(detail) => failure(None, Some(detail)),
        None => failure(Some(FAILED), env.message(FAILED, &Map::new())),
    }
}

fn failure(key: Option<&str>, text: Option<String>) -> Value {
    object([
        ("key", key.map_or(Value::Null, Value::from)),
        ("text", text.map_or(Value::Null, Value::from)),
    ])
}

fn fail(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, key: &str) {
    let failed = failure(Some(key), env.message(key, &Map::new()));
    controller.set_local(io, node, "uploadFailure", failed);
    controller.set_local(io, node, "busy", Value::Bool(false));
}

/// `pick`: one file from the host. Nothing while an upload runs, or without both routes.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    if name != "pick" {
        return false;
    }
    if routes(props, env).is_none() || controller.local(node, "busy") == Some(&Value::Bool(true)) {
        return true;
    }
    let accept = props.get("accept").and_then(Value::as_str);
    controller.block_pick(io, node, "pick", accept);
    true
}

/// The picked file: its facts go to the create route. An empty answer (the user closed the
/// chooser) changes nothing; a file with no handle, size or digest fails.
pub(crate) fn picked(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    files: &[Value],
) {
    if let Some(props) = controller.block_props(node).cloned() {
        picked_with(controller, io, env, node, &props, files);
    }
}

/// [`picked`] with the upload's `props` given: `kn.record-composer`'s attach (kn-dev spec p8/25
/// R23). The node's `uploadFailure`, `busy`, `done`, `file` and `created` are the chain's.
pub(crate) fn picked_with(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    files: &[Value],
) {
    let Some(file) = files.first() else {
        return;
    };
    let Some((create, _)) = routes(props, env) else {
        return;
    };
    let create = create.clone();
    controller.set_local(io, node, "busy", Value::Bool(true));
    controller.set_local(io, node, "uploadFailure", Value::Null);
    controller.set_local(io, node, "done", Value::Null);
    let sha256 = str_of(file, "sha256").filter(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    let (Some(handle), Some(name), Some(size), Some(sha256)) = (
        str_of(file, "file"),
        str_of(file, "name"),
        file.get("size").and_then(Value::as_u64),
        sha256,
    ) else {
        return fail(controller, io, env, node, FAILED);
    };
    let mut attributes = props
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    attributes.insert("name".into(), Value::from(name));
    attributes.insert("size".into(), Value::from(size));
    attributes.insert(
        "declaredType".into(),
        Value::from(declared_type(str_of(file, "type").unwrap_or_default())),
    );
    attributes.insert("sha256".into(), Value::from(sha256));
    controller.set_local(
        io,
        node,
        "file",
        object([
            ("file", Value::from(handle)),
            ("name", Value::from(name)),
            ("size", Value::from(size)),
        ]),
    );
    let body = object([(
        "data",
        object([
            ("type", props.get("type").cloned().unwrap_or(Value::Null)),
            ("attributes", Value::Object(attributes)),
        ]),
    )]);
    let mut request = Request::post(env.module_path(&create, &[]), body, REQUEST_TIMEOUT_MS);
    request
        .headers
        .insert("Content-Type".into(), Value::from(JSON_API));
    request
        .headers
        .insert("Accept".into(), Value::from(JSON_API));
    request
        .headers
        .insert("Idempotency-Key".into(), Value::from(io.uuid()));
    if !controller.block_http(io, node, "create", request) {
        fail(controller, io, env, node, FAILED);
    }
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if let Some(props) = controller.block_props(node).cloned() {
        answered_with(controller, io, env, node, &props, step, reply);
    }
}

/// [`answered`] with the upload's `props` given.
pub(crate) fn answered_with(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    step: &str,
    reply: &Reply,
) {
    let Some((_, finish)) = routes(props, env) else {
        return fail(controller, io, env, node, FAILED);
    };
    let finish = finish.clone();
    let module = props
        .get("module")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let file = controller
        .local(node, "file")
        .cloned()
        .unwrap_or(Value::Null);
    let module_failed = |controller: &mut Controller, io: &mut Io, body: Option<&Value>| {
        controller.set_local(io, node, "uploadFailure", module_failure(env, module, body));
        controller.set_local(io, node, "busy", Value::Bool(false));
    };
    match step {
        "create" => {
            let Some(document) = reply.ok_body() else {
                let body = match reply {
                    Reply::Answer { body, .. } => body.as_ref(),
                    Reply::Failed(_) => None,
                };
                return module_failed(controller, io, body);
            };
            let id = document
                .get("data")
                .and_then(|data| str_of(data, "id"))
                .filter(|id| !id.is_empty());
            let (Some(id), Some((url, headers, max))) = (id, upload_link(document)) else {
                return fail(controller, io, env, node, FAILED);
            };
            let size = file.get("size").and_then(Value::as_u64).unwrap_or(0);
            if max.is_some_and(|max| size > max) {
                return fail(controller, io, env, node, TOO_LARGE);
            }
            controller.set_local(io, node, "created", Value::from(id));
            let handle = str_of(&file, "file").unwrap_or_default().to_owned();
            if !controller.block_upload(io, env, node, "put", (&url, headers, &handle)) {
                fail(controller, io, env, node, FAILED);
            }
        }
        "put" => {
            if reply.ok_body().is_none() {
                return fail(controller, io, env, node, FAILED);
            }
            let id = controller
                .local(node, "created")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let mut request = Request::post(
                env.module_path(&finish, &[id]),
                Value::Null,
                REQUEST_TIMEOUT_MS,
            );
            request.body = None;
            request
                .headers
                .insert("Accept".into(), Value::from(JSON_API));
            request
                .headers
                .insert("Idempotency-Key".into(), Value::from(io.uuid()));
            if !controller.block_http(io, node, "complete", request) {
                fail(controller, io, env, node, FAILED);
            }
        }
        "complete" => {
            if reply.ok_body().is_none() {
                let body = match reply {
                    Reply::Answer { body, .. } => body.as_ref(),
                    Reply::Failed(_) => None,
                };
                return module_failed(controller, io, body);
            }
            let name = file.get("name").cloned().unwrap_or(Value::Null);
            let mut values = Map::new();
            values.insert("name".into(), name.clone());
            let text = env.message(DONE, &values).map_or(Value::Null, Value::from);
            controller.set_local(io, node, "done", object([("name", name), ("text", text)]));
            controller.set_local(io, node, "busy", Value::Bool(false));
            controller.reread(io);
        }
        _ => {}
    }
}

/// The model (`render-models/kn.upload-button.v1`): `shown` (both routes listed), `busy` while a
/// pick's file uploads, `failure` (`{key, text}`: the message key, the text when there is one), and
/// `done` (`{name, text}`) after the last upload.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let local = |name: &str| controller.local(node, name).cloned().unwrap_or(Value::Null);
    object([
        ("shown", Value::Bool(routes(props, env).is_some())),
        ("busy", Value::Bool(local("busy") == Value::Bool(true))),
        ("failure", local("uploadFailure")),
        ("done", local("done")),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_link_keeps_only_https_put_and_the_listed_headers() {
        let document = json!({"data": {"meta": {"upload": {
            "url": "https://files.example.com/k?sig=1",
            "method": "PUT",
            "headers": {"Content-Type": "text/plain", "Authorization": "x", "x-amz-checksum-sha256": 3},
            "maxBytes": 10
        }}}});
        let (url, headers, max) = upload_link(&document).expect("a link");
        assert_eq!(url, "https://files.example.com/k?sig=1");
        assert_eq!(
            Value::Object(headers),
            json!({"content-type": "text/plain"})
        );
        assert_eq!(max, Some(10));
        for refused in [
            json!({"data": {"meta": {"upload": {"url": "http://files.example.com/k"}}}}),
            json!({"data": {"meta": {"upload": {"url": "https://files.example.com/k", "method": "POST"}}}}),
            json!({"data": {"meta": {}}}),
            json!({"meta": {"upload": {"url": "https://files.example.com/k"}}}),
        ] {
            assert!(upload_link(&refused).is_none(), "{refused}");
        }
    }

    #[test]
    fn declared_types_drop_parameters() {
        assert_eq!(declared_type("Text/Plain; charset=utf-8"), "text/plain");
        assert_eq!(declared_type(""), "application/octet-stream");
    }

    #[test]
    fn first_errors_take_a_code_and_a_bounded_detail() {
        let document = json!({"errors": [{"code": "TOO_BIG", "detail": "x".repeat(600)}]});
        let (code, detail) = first_error(Some(&document));
        assert_eq!(code.as_deref(), Some("TOO_BIG"));
        assert_eq!(detail.map(|d| d.len()), Some(500));
        let lower = json!({"errors": [{"code": "tooBig", "detail": "  "}]});
        assert_eq!(first_error(Some(&lower)), (None, None));
    }
}
