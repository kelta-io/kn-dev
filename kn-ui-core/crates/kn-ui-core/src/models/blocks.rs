//! Blocks with their own reads (kn-dev spec p2/46 R25): the keys whose model the core keeps from
//! requests of their own, not from a view source. Each mounted node starts its reads once
//! (`Controller::mount_blocks`), its answers come back by node and step, and its events are the
//! core's. A block's requests go through egress (R44), so a refused path emits nothing.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::io::{Io, Reply};
use crate::models::{favorites, upload_button};

/// Whether `key` keeps a model from requests of its own (reads, or a flow such as an upload).
pub(crate) fn has_reads(key: &str) -> bool {
    matches!(key, "kn.favorite-toggle" | "kn.upload-button")
}

/// The block's model members.
pub(crate) fn block_model(
    controller: &Controller,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    match key {
        "kn.favorite-toggle" => favorites::model(controller, node, props, env),
        "kn.upload-button" => upload_button::model(controller, node, props, env),
        _ => Value::Null,
    }
}

/// A newly shown block's first reads.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
) {
    if key == "kn.favorite-toggle" {
        favorites::start(controller, io, env, node, props);
    }
}

/// A block's answer.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    reply: &Reply,
) {
    match key {
        "kn.favorite-toggle" => favorites::answered(controller, io, env, node, step, reply),
        "kn.upload-button" => upload_button::answered(controller, io, env, node, step, reply),
        _ => {}
    }
}

/// A block's `files.pick` answer.
pub(crate) fn picked(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    files: &[Value],
) {
    if key == "kn.upload-button" && step == "pick" {
        upload_button::picked(controller, io, env, node, files);
    }
}

/// A block's event; `true` when the block took it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let _ = payload;
    match key {
        "kn.favorite-toggle" => favorites::event(controller, io, env, node, props, name),
        "kn.upload-button" => upload_button::event(controller, io, env, node, props, name),
        _ => false,
    }
}
