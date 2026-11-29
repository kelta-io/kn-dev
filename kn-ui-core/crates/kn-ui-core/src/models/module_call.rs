//! A call of a module route from a block (kn-dev spec p4/12 C20, p4/16 G1, G9; p2/46 R44): the
//! request `kn.module-route-button` and `kn.data-table`'s `moduleRoute` row actions send, and what
//! its answer means. A route's redirect answer opens only an `https` URL on a host the route
//! declares (egress's `redirect_target`); a module error shows the module's message for its code
//! (`module.<module>.error.<CODE>`, each `_` as `-`), else the error's detail, else
//! `blocks.moduleRoute.failed`.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::egress::{Request, redirect_target};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};

pub(crate) const JSON_API: &str = "application/vnd.api+json";

/// A module route call: `Accept` JSON:API and a fresh `Idempotency-Key`; with a body, its
/// `Content-Type`. False when egress refused it.
pub(crate) fn send(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    method: &'static str,
    path: String,
    body: Option<Value>,
) -> bool {
    let mut headers = Map::new();
    headers.insert("Accept".into(), Value::from(JSON_API));
    headers.insert("Idempotency-Key".into(), Value::from(io.uuid()));
    if body.is_some() {
        headers.insert("Content-Type".into(), Value::from(JSON_API));
    }
    let request = Request {
        method,
        path,
        query: Vec::new(),
        headers,
        body,
        timeout_ms: REQUEST_TIMEOUT_MS,
    };
    controller.block_http(io, node, step, request)
}

/// What a module route's answer comes to.
pub(crate) enum Outcome {
    /// A redirect answer whose URL passed: the `openExternal` effect is out.
    Left,
    /// A `2xx` of a route without a redirect answer.
    Done,
    /// The text to show.
    Failed(String),
}

/// The first error's `code` (`[A-Z][A-Z0-9_]{0,99}`) and `detail` (trimmed non-empty, at most 500
/// characters) of an error document.
fn first_error(document: Option<&Value>) -> (Option<&str>, Option<String>) {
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
    (code, detail)
}

/// The text of a failed call: the module's message for its code, the detail, else the generic one.
pub(crate) fn failure_text(env: &Env<'_>, module: &str, reply: &Reply) -> String {
    let body = match reply {
        Reply::Answer { body, .. } => body.as_ref(),
        Reply::Failed(_) => None,
    };
    let (code, detail) = first_error(body);
    code.and_then(|code| {
        let key = format!("module.{module}.error.{}", code.replace('_', "-"));
        env.message(&key, &Map::new())
    })
    .or(detail)
    .unwrap_or_else(|| message(env, "blocks.moduleRoute.failed", &[]))
}

/// A call's answer. `redirect_only` (the button): only a `200` with a redirect that passes is a
/// success. Otherwise any `2xx`: a route with a redirect answer opens its URL, any other is done.
pub(crate) fn outcome(
    io: &mut Io,
    env: &Env<'_>,
    route: &Value,
    reply: &Reply,
    redirect_only: bool,
) -> Outcome {
    let module = str_of(route, "module").unwrap_or_default();
    let status = match reply {
        Reply::Answer { status, .. } => *status,
        Reply::Failed(_) => 0,
    };
    if (200..=299).contains(&status) && (!redirect_only || status == 200) {
        let redirects = route
            .get("answer")
            .is_some_and(|answer| str_of(answer, "kind") == Some("redirect"));
        if !redirects && !redirect_only {
            return Outcome::Done;
        }
        let url = reply
            .ok_body()
            .and_then(|body| body.pointer("/data/attributes/url"))
            .and_then(Value::as_str);
        if let Some(url) = url.and_then(|url| redirect_target(url, route))
            && io.open_external(url, false)
        {
            return Outcome::Left;
        }
        return Outcome::Failed(message(env, "blocks.moduleRoute.failed", &[]));
    }
    if (200..=299).contains(&status) {
        return Outcome::Failed(message(env, "blocks.moduleRoute.failed", &[]));
    }
    Outcome::Failed(failure_text(env, module, reply))
}

/// A confirmation the model shows before a call: the action's label as title and button, the
/// `confirm` key's text as its description.
pub(crate) fn confirm_model(env: &Env<'_>, label: &str, key: &str) -> Value {
    object([
        ("title", Value::from(label)),
        ("description", Value::from(message(env, key, &[]))),
        ("confirmLabel", Value::from(label)),
    ])
}
