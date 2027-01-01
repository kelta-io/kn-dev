//! The projection (kn-dev spec p2/46 R20–R27): the mounted view as `render-tree.v1` nodes, and
//! what each mounted node holds (its consumer sources).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::check::{
    compatible, contract_broken, is_authoring, is_split_state, source_refs, source_refs_broken,
    state_refs_broken,
};
use crate::controller::{Controller, Env, Resolved};
use crate::json::{is_binding, is_token, members, object, str_of, text_of};
use crate::models::chart::{SourceData, chart_model};
use crate::models::data_table::{PagingState, data_table_model};
use crate::models::date_range::date_range_model;
use crate::models::interval_tree::interval_tree_model;
use crate::models::property_list::property_list_model;
use crate::models::stat::{Compare, stat_model};
use crate::values::{Patterns, value_problem};

/// The keys whose `change` event writes the view state entry their `state` prop names.
pub(crate) const STATE_INPUTS: [&str; 3] = ["kn.text-input", "kn.choice-input", "kn.record-input"];
/// Props the core resolves into the model instead (R24).
const DEFERRED: [(&str, &str); 1] = [("kn.stat", "compare")];

pub(crate) struct Projection {
    pub(crate) children: Vec<Value>,
    pub(crate) holds: BTreeMap<String, Vec<String>>,
    /// The ready nodes of keys with their own reads, with their key and resolved props.
    pub(crate) blocks: BTreeMap<String, (String, Map<String, Value>)>,
}

struct Context<'a, 'b> {
    controller: &'a Controller,
    env: &'a Env<'b>,
    renderer: &'a str,
    setup: bool,
    /// Whether component models are drawn: the settle loop needs only the holds and blocks.
    models: bool,
    holds: BTreeMap<String, Vec<String>>,
    blocks: BTreeMap<String, (String, Map<String, Value>)>,
}

/// `toRenderTree`: the top-level nodes, as `$root`'s `children`.
pub(crate) fn project(
    controller: &Controller,
    env: &Env<'_>,
    renderer: &str,
    setup: bool,
) -> Projection {
    project_with(controller, env, renderer, setup, true)
}

/// The projection's holds and blocks without the component models, which are pure reads of the
/// controller (R58: a settle pass does not format a 1,000-row table it never draws).
pub(crate) fn project_holds(
    controller: &Controller,
    env: &Env<'_>,
    renderer: &str,
    setup: bool,
) -> Projection {
    project_with(controller, env, renderer, setup, false)
}

fn project_with(
    controller: &Controller,
    env: &Env<'_>,
    renderer: &str,
    setup: bool,
    models: bool,
) -> Projection {
    let mut context = Context {
        controller,
        env,
        renderer,
        setup,
        models,
        holds: BTreeMap::new(),
        blocks: BTreeMap::new(),
    };
    let nodes = controller.top_nodes();
    let mut children = if controller.framed && !setup {
        framed_list(nodes, &mut context)
    } else {
        node_list(nodes, &mut context)
    };
    // Kn-dev spec p8/28 R15: the composed create panel, while it is open.
    if let Some(panel) = controller.panel_node()
        && let Some(shaped) = node_of(&panel, &mut context)
    {
        children.push(shaped);
    }
    Projection {
        children,
        holds: context.holds,
        blocks: context.blocks,
    }
}

fn node_list(nodes: &[Value], context: &mut Context<'_, '_>) -> Vec<Value> {
    nodes
        .iter()
        .filter_map(|node| node_of(node, context))
        .collect()
}

/// The key an implicit page frame draws with.
const PAGE: &str = "kn.page";

/// Where a top-level node of a page stands (kn-dev spec p8/35 R7).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In the implicit frame of its run.
    Framed,
    /// It frames itself, which its descriptor's `framesPage` says.
    Own,
    /// A dialog target: drawn over the page, so it stands beside the frame.
    Beside,
}

fn place_of(node: &Value, context: &Context<'_, '_>) -> Place {
    if context
        .controller
        .is_dialog_target(str_of(node, "id").unwrap_or_default())
    {
        return Place::Beside;
    }
    let own = str_of(node, "type")
        .and_then(|key| context.env.catalog.get(key))
        .and_then(|entry| entry.get("framesPage"))
        == Some(&Value::Bool(true));
    if own { Place::Own } else { Place::Framed }
}

/// Whether a shaped node puts anything on the page: not a failed guard, nor a hidden block.
fn shows(shaped: &Value) -> bool {
    shaped["error"]["code"] != "VIEW_VISIBILITY_FAILED" && shaped["model"]["status"] != "hidden"
}

/// Kn-dev spec p8/35 R7: a page's top-level nodes, each run of consecutive nodes that do not frame
/// themselves inside one implicit `kn.page`. The runs come from the definition, so a frame and its
/// id stay while a node of it shows or hides. A self-framing block that is not ready draws only a
/// placeholder, so it gets a frame of its own until it is.
fn framed_list(nodes: &[Value], context: &mut Context<'_, '_>) -> Vec<Value> {
    let Some(version) = context
        .env
        .catalog
        .get(PAGE)
        .and_then(|entry| str_of(entry, "version"))
        .map(str::to_owned)
    else {
        return node_list(nodes, context);
    };
    let page = object([
        ("kind", Value::from("component")),
        ("type", Value::from(PAGE)),
        ("componentVersion", Value::from(version)),
    ]);
    if usable_entry(&page, context).is_none() {
        return node_list(nodes, context);
    }
    let mut out = Vec::new();
    let mut run: Vec<Value> = Vec::new();
    let mut run_id = String::new();
    for node in nodes {
        let place = place_of(node, context);
        let shaped = node_of(node, context);
        match place {
            Place::Framed => {
                if run_id.is_empty() {
                    str_of(node, "id")
                        .unwrap_or_default()
                        .clone_into(&mut run_id);
                }
                run.extend(shaped);
                continue;
            }
            // A dialog ends no run: it is drawn over the page.
            Place::Beside => {
                out.extend(shaped);
                continue;
            }
            Place::Own => {}
        }
        close_run(&mut out, &mut run, &mut run_id, &page);
        if let Some(shaped) = shaped {
            if shaped["status"] == "ready" {
                out.push(shaped);
            } else {
                let mut own = str_of(node, "id").unwrap_or_default().to_owned();
                close_run(&mut out, &mut vec![shaped], &mut own, &page);
            }
        }
    }
    close_run(&mut out, &mut run, &mut run_id, &page);
    out
}

/// Ends a run: its nodes in one frame, or as they are when none of them shows.
fn close_run(out: &mut Vec<Value>, run: &mut Vec<Value>, id: &mut String, page: &Value) {
    let children = std::mem::take(run);
    let id = std::mem::take(id);
    if !children.iter().any(shows) {
        out.extend(children);
        return;
    }
    let mut node = page.clone();
    node["id"] = Value::from(format!("$page.{id}"));
    let mut shaped = bare(&node, "ready", None, "none");
    // Not `view-node-…`: a host (the builder's stage) takes each of those for a node of the view.
    shaped["testId"] = Value::from(format!("view-frame-{id}"));
    shaped["slots"] = object([("children", Value::Array(children))]);
    out.push(shaped);
}

/// Kn-dev spec p8/27 R3: a `kn.section` whose children all draw nothing (a block's model
/// `status` is `hidden`) is not drawn. A section with no child keeps drawing.
fn only_hidden_children(section: &Value) -> bool {
    let children = section["slots"]["children"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    !children.is_empty()
        && children
            .iter()
            .all(|child| child["model"]["status"] == "hidden")
}

fn test_id(node: &Value) -> Value {
    Value::from(format!(
        "view-node-{}",
        str_of(node, "id").unwrap_or_default()
    ))
}

fn bare(node: &Value, status: &str, error: Option<Value>, role: &str) -> Value {
    let id = node.get("id").cloned().unwrap_or(Value::Null);
    let mut out = if str_of(node, "kind") == Some("text") {
        object([
            ("id", id),
            ("kind", Value::from("text")),
            ("status", Value::from(status)),
            ("text", Value::from("")),
            ("testId", test_id(node)),
        ])
    } else {
        let a11y = if role == "unsupported" {
            object([
                ("role", Value::from(role)),
                ("label", node.get("type").cloned().unwrap_or(Value::Null)),
                ("traits", Value::Array(Vec::new())),
            ])
        } else {
            object([
                ("role", Value::from(role)),
                ("traits", Value::Array(Vec::new())),
            ])
        };
        object([
            ("id", id),
            ("kind", Value::from("component")),
            ("key", node.get("type").cloned().unwrap_or(Value::Null)),
            (
                "version",
                node.get("componentVersion").cloned().unwrap_or(Value::Null),
            ),
            ("status", Value::from(status)),
            ("props", Value::Object(Map::new())),
            ("slots", Value::Object(Map::new())),
            ("events", event_names(node)),
            ("busy", Value::Bool(false)),
            ("a11y", a11y),
            ("testId", test_id(node)),
        ])
    };
    if let (Some(error), Some(map)) = (error, out.as_object_mut()) {
        map.insert("error".to_owned(), error);
    }
    out
}

fn event_names(node: &Value) -> Value {
    Value::Array(
        members(node.get("events"))
            .map(|(name, _)| Value::from(name.as_str()))
            .collect(),
    )
}

fn error(code: &str, retryable: bool) -> Value {
    object([
        ("code", Value::from(code)),
        ("retryable", Value::Bool(retryable)),
    ])
}

fn source_error(controller: &Controller, node: &Value) -> Value {
    let denied = controller
        .sources_of(node)
        .iter()
        .any(|name| controller.denied(name));
    error(
        if denied {
            "VIEW_SOURCE_DENIED"
        } else {
            "VIEW_SOURCE_FAILED"
        },
        true,
    )
}

/// The entry a node renders with, when it is usable here.
fn usable_entry<'a>(node: &Value, context: &Context<'a, '_>) -> Option<&'a Value> {
    let entry = context.env.catalog.get(str_of(node, "type")?)?;
    if !compatible(
        str_of(entry, "version").unwrap_or_default(),
        node.get("componentVersion"),
    ) {
        return None;
    }
    if is_authoring(entry) && !context.setup {
        return None;
    }
    // R26: a key whose renderers lack the session's renderer is unsupported.
    if let Some(renderers) = entry.get("renderers").and_then(Value::as_array)
        && !renderers
            .iter()
            .any(|renderer| renderer == context.renderer)
    {
        return None;
    }
    Some(entry)
}

fn role_of(entry: &Value) -> String {
    entry
        .get("a11y")
        .and_then(|a11y| a11y.get("pattern"))
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_owned()
}

enum Value3 {
    Value(Option<Value>),
    Pending,
    Error,
}

/// Whether `schema` names null among its values: a schema that says nothing of its type does not.
fn takes_null(patterns: &Patterns, schema: &Value) -> bool {
    ["type", "anyOf", "enum", "const"]
        .iter()
        .any(|keyword| schema.get(*keyword).is_some())
        && value_problem(patterns, schema, &Value::Null).is_none()
}

/// `resolveValue`: every binding a prop schema allows, resolved. A binding that finds null where
/// the schema has no null found nothing: it is missing (kn-dev spec p2/46 R24).
fn resolve_value(context: &Context<'_, '_>, schema: &Value, value: &Value) -> Value3 {
    if is_token(value) {
        return Value3::Value(Some(value.clone()));
    }
    if is_binding(value) {
        return match context.controller.resolve(value, context.env) {
            Resolved::Value(Value::Null)
                if value_problem(&context.controller.patterns, schema, &Value::Null).is_some() =>
            {
                Value3::Value(None)
            }
            Resolved::Value(value) => Value3::Value(Some(value)),
            Resolved::Missing => Value3::Value(None),
            Resolved::Pending => Value3::Pending,
            Resolved::Error => Value3::Error,
        };
    }
    match value {
        Value::Array(items) => {
            let inner = schema
                .get("items")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            let mut out = Vec::new();
            for item in items {
                match resolve_value(context, &inner, item) {
                    Value3::Value(resolved) => out.push(resolved.unwrap_or(Value::Null)),
                    other => return other,
                }
            }
            Value3::Value(Some(Value::Array(out)))
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (name, member) in map {
                let inner = schema
                    .get("properties")
                    .and_then(|properties| properties.get(name))
                    .or_else(|| schema.get("additionalProperties"))
                    .filter(|inner| inner.is_object())
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new()));
                match resolve_value(context, &inner, member) {
                    Value3::Value(Some(resolved)) => {
                        out.insert(name.clone(), resolved);
                    }
                    Value3::Value(None) => {}
                    other => return other,
                }
            }
            Value3::Value(Some(Value::Object(out)))
        }
        other => Value3::Value(Some(other.clone())),
    }
}

enum Outcome {
    Props(Map<String, Value>),
    Pending,
    Binding,
    Invalid,
}

/// `resolveProps`, telling a failed binding from an invalid value. A missing binding drops its
/// prop; a required prop whose schema takes null is null instead, so a tile over no row shows no
/// value and not an error (kn-dev spec p2/46 R24).
fn resolve_props(context: &Context<'_, '_>, entry: &Value, node: &Value) -> Outcome {
    let declared = entry.get("props").and_then(|props| props.get("properties"));
    let key = str_of(node, "type").unwrap_or_default();
    let required: Vec<&str> = entry
        .get("props")
        .and_then(|props| props.get("required"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut props = Map::new();
    let mut pending = false;
    for (name, value) in members(node.get("props")) {
        if DEFERRED
            .iter()
            .any(|(deferred_key, prop)| *deferred_key == key && prop == name)
        {
            continue;
        }
        let schema = declared
            .and_then(|declared| declared.get(name))
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        match resolve_value(context, &schema, value) {
            Value3::Error => return Outcome::Binding,
            Value3::Pending => pending = true,
            Value3::Value(None) => {
                if required.contains(&name.as_str())
                    && takes_null(&context.controller.patterns, &schema)
                {
                    props.insert(name.clone(), Value::Null);
                }
            }
            Value3::Value(Some(resolved)) => {
                if !is_split_state(&schema, &resolved)
                    && value_problem(&context.controller.patterns, &schema, &resolved).is_some()
                {
                    return Outcome::Invalid;
                }
                props.insert(name.clone(), resolved);
            }
        }
    }
    if pending {
        return Outcome::Pending;
    }
    if required.iter().all(|name| props.contains_key(*name)) {
        Outcome::Props(props)
    } else {
        Outcome::Invalid
    }
}

fn label_of(entry: &Value, props: &Map<String, Value>) -> Option<String> {
    let from = entry
        .get("a11y")
        .and_then(|a11y| a11y.get("labelFrom"))
        .and_then(Value::as_str)
        .unwrap_or("label");
    [from, "title"]
        .iter()
        .find_map(|name| props.get(*name).and_then(Value::as_str).map(str::to_owned))
}

fn failure_of(failure: &Value, env: &Env<'_>) -> Value {
    let mut out = object([
        ("code", failure.get("code").cloned().unwrap_or(Value::Null)),
        (
            "retryable",
            failure
                .get("retryable")
                .cloned()
                .unwrap_or(Value::Bool(false)),
        ),
    ]);
    if let (Some(own), Some(map)) = (failure.get("message"), out.as_object_mut()) {
        let key = str_of(own, "key").unwrap_or_default();
        let mut message = object([
            ("key", Value::from(key)),
            (
                "fallback",
                own.get("fallback").cloned().unwrap_or(Value::Null),
            ),
            (
                "values",
                own.get("values")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new())),
            ),
        ]);
        if let (Some(text), Some(inner)) = (env.message(key, &Map::new()), message.as_object_mut())
        {
            inner.insert("text".to_owned(), Value::String(text));
        }
        map.insert("message".to_owned(), message);
    }
    out
}

/// A block's own source (an `x-kn-source` prop) as its model sees it.
pub(crate) fn source_data<'a>(controller: &'a Controller, name: Option<&Value>) -> SourceData<'a> {
    match name
        .and_then(Value::as_str)
        .map(|name| controller.source_ref(name))
    {
        Some(Ok(value)) => SourceData::Ready(value),
        Some(Err(Resolved::Pending)) => SourceData::Pending,
        _ => SourceData::Error,
    }
}

fn component_node(node: &Value, context: &mut Context<'_, '_>) -> Value {
    let Some(entry) = usable_entry(node, context) else {
        return bare(node, "unsupported", None, "unsupported");
    };
    let controller = context.controller;
    let sources = controller.source_map();
    let broken = contract_broken(&context.controller.patterns, node, entry)
        || state_refs_broken(node, entry, &controller.state_map())
        || source_refs_broken(node, entry, sources);
    let id = str_of(node, "id").unwrap_or_default().to_owned();
    let mut said = None;
    if !broken {
        let mut held = controller.sources_of(node);
        for name in source_refs(node, entry, sources) {
            if !held.contains(&name) {
                held.push(name);
            }
        }
        // Kn-dev spec p8/31 R14: a timeline's lanes source is named inside `move`.
        if let Some(name) = node["props"]["move"]["lanes"]["source"]
            .as_str()
            .filter(|name| sources.contains_key(*name))
            && !held.iter().any(|each| each == name)
        {
            held.push(name.to_owned());
        }
        if !held.is_empty() {
            // Kn-dev spec p11/02 R36: what a report's block has to say about its data.
            said = crate::report::said(controller, context.env, &held);
            context.holds.insert(id.clone(), held);
        }
    }
    if let Some(said) = said.as_ref().filter(|said| said["stopped"].is_object()) {
        let mut out = bare(
            node,
            "error",
            Some(error("VIEW_SOURCE_FAILED", false)),
            &role_of(entry),
        );
        out["report"] = said.clone();
        return out;
    }
    let outcome = if broken {
        Outcome::Invalid
    } else {
        resolve_props(context, entry, node)
    };
    let role = role_of(entry);
    let props = match outcome {
        Outcome::Pending => return bare(node, "pending", None, &role),
        Outcome::Invalid => {
            return bare(
                node,
                "error",
                Some(error("VIEW_PROPS_INVALID", true)),
                &role,
            );
        }
        Outcome::Binding => {
            return bare(node, "error", Some(source_error(controller, node)), &role);
        }
        Outcome::Props(props) => props,
    };
    let mut slots = Map::new();
    for slot in entry
        .get("slots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = str_of(slot, "name") else {
            continue;
        };
        // Only the selected tab's panel and the open items' children mount (spec p2/44 R11, R16);
        // on paper all do.
        if name == "children" && !context.env.paper() {
            let own = str_of(node, "type").unwrap_or_default();
            if (own == crate::models::layout::TAB
                && !crate::models::layout::tab_mounted(controller, context.env, &id))
                || (own == crate::models::layout::ACCORDION_ITEM
                    && !crate::models::layout::item_open(controller, context.env, &id))
            {
                continue;
            }
        }
        if let Some(children) = node
            .get("slots")
            .and_then(|slots| slots.get(name))
            .and_then(Value::as_array)
        {
            let shown = composite_children(context, node, &props, name, children);
            let children = shown.as_deref().unwrap_or(children);
            slots.insert(name.to_owned(), Value::Array(node_list(children, context)));
        }
    }
    let key = str_of(node, "type").unwrap_or_default();
    let mut model = Map::new();
    // A record detail or form without its own routes (or actions) takes its record page's (R25).
    let block_props = crate::models::record_detail::with_page_fallbacks(
        context.env,
        controller.area,
        key,
        &props,
    );
    if crate::models::blocks::has_reads(key) {
        context
            .blocks
            .insert(id.clone(), (key.to_owned(), block_props.clone()));
    }
    if context.models {
        draw_model(node, &id, key, &block_props, context, &mut model);
    }
    let busy = members(node.get("events")).any(|(event, _)| controller.is_pending(&id, event));
    let label = label_of(entry, &props);
    let mut a11y = object([
        ("role", Value::from(role)),
        ("traits", Value::Array(Vec::new())),
    ]);
    if let (Some(label), Some(map)) = (label, a11y.as_object_mut()) {
        map.insert("label".to_owned(), Value::String(label));
    }
    let mut out = object([
        ("id", Value::from(id.as_str())),
        ("kind", Value::from("component")),
        ("key", Value::from(key)),
        (
            "version",
            node.get("componentVersion").cloned().unwrap_or(Value::Null),
        ),
        ("status", Value::from("ready")),
        ("props", Value::Object(props)),
        ("slots", Value::Object(slots)),
        ("events", event_names(node)),
        ("busy", Value::Bool(busy)),
        ("a11y", a11y),
        ("testId", test_id(node)),
    ]);
    if let Some(map) = out.as_object_mut() {
        if !model.is_empty() {
            map.insert("model".to_owned(), Value::Object(model));
        }
        if let Some(failure) = controller.action_failure(&id) {
            map.insert("failure".to_owned(), failure_of(failure, context.env));
        }
        if let Some(said) = said {
            map.insert("report".to_owned(), said);
        }
    }
    out
}

/// Spec p2/45: a wizard projects only its current step (R35), a split view its detail only once
/// something is chosen (R38), so nothing else in them mounts or reads. `None`: every child.
fn composite_children(
    context: &Context<'_, '_>,
    node: &Value,
    props: &Map<String, Value>,
    slot: &str,
    children: &[Value],
) -> Option<Vec<Value>> {
    let id = str_of(node, "id").unwrap_or_default();
    match (str_of(node, "type")?, slot) {
        (crate::models::wizard::KEY, "steps") => {
            let shown = crate::models::wizard::shown_step(context.controller, context.env, id);
            Some(
                children
                    .iter()
                    .filter(|child| str_of(child, "id") == shown.as_deref())
                    .cloned()
                    .collect(),
            )
        }
        (crate::models::split_view::KEY, "detail") => Some(
            if crate::models::split_view::selected(context.controller, props) {
                children.to_vec()
            } else {
                Vec::new()
            },
        ),
        _ => None,
    }
}

/// A component's model (`render-models/<key>`): pure reads of the controller.
fn draw_model(
    node: &Value,
    id: &str,
    key: &str,
    props: &Map<String, Value>,
    context: &mut Context<'_, '_>,
    model: &mut Map<String, Value>,
) {
    let controller = context.controller;
    let id = id.to_owned();
    // Kn-dev spec p11/02 R41: a report's columns say how its figures read.
    let dressed = crate::report::with_columns(controller, node, key, props);
    let props = dressed.as_ref().unwrap_or(props);
    if STATE_INPUTS.contains(&key)
        && let Some(state) = props.get("state").and_then(Value::as_str)
    {
        model.insert(
            "value".to_owned(),
            controller
                .state_value(state)
                .cloned()
                .unwrap_or(Value::Null),
        );
        // A text input takes at most the smaller of its prop and its entry schema's `maxLength`.
        if key == "kn.text-input" {
            let entry = controller
                .definition
                .get("state")
                .and_then(|entries| entries.get(state))
                .and_then(|entry| entry.get("schema"))
                .and_then(|schema| schema.get("maxLength"))
                .and_then(Value::as_u64);
            let own = props.get("maxLength").and_then(Value::as_u64);
            if let Some(limit) = own.into_iter().chain(entry).min() {
                model.insert("maxLength".to_owned(), Value::from(limit));
            }
        }
    }
    if crate::models::blocks::has_reads(key)
        && let Value::Object(block) =
            crate::models::blocks::block_model(controller, &id, key, props, context.env)
    {
        model.extend(block);
    }
    if key == "kn.stat" {
        let compare = match node.get("props").and_then(|props| props.get("compare")) {
            None => Compare::None,
            Some(value) if is_binding(value) => match controller.resolve(value, context.env) {
                Resolved::Value(value) => Compare::Value(value),
                Resolved::Pending => Compare::Pending,
                // A failed or missing comparison hides only the delta (p2/43 R26).
                Resolved::Missing | Resolved::Error => Compare::Error,
            },
            Some(value) => Compare::Value(value.clone()),
        };
        // Kn-dev spec p8/14 R30: a currency format with no code takes the tenant's default.
        let defaulted = crate::display::with_currency_default(props, context.env);
        let stat = stat_model(
            defaulted.as_ref().unwrap_or(props),
            compare,
            context.env.time_zone,
            context.env.locale,
        );
        if let Value::Object(stat) = stat {
            model.extend(stat);
        }
    }
    if key == "kn.chart" {
        let data = source_data(controller, props.get("source"));
        let bucket = match &data {
            SourceData::Ready(result) => result
                .pointer("/data/attributes/timeBucket")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| crate::report::bucket_of(controller, props)),
            _ => None,
        };
        let defaulted = crate::display::with_currency_default(props, context.env);
        // Kn-dev spec p8/36 R40: the picklist's own order, over the aggregate's collection.
        let options = props
            .get("source")
            .and_then(Value::as_str)
            .and_then(|name| controller.source_map().get(name))
            .filter(|source| str_of(source, "kind") == Some("aggregate"))
            .and_then(|source| str_of(source, "collection"))
            .and_then(|collection| {
                crate::models::chart::x_options(props, controller.schema_of(collection))
            });
        let mut chart = chart_model(
            defaulted.as_ref().unwrap_or(props),
            data,
            options.as_deref(),
            crate::report::additive_of(controller, props),
            context.env.time_zone,
            context.env.locale,
        );
        if chart["data"] == "ready" {
            let hidden = crate::models::chart_axes::hidden_of(controller.local(&id, "hidden"));
            crate::models::chart_axes::with_axes(
                &mut chart,
                props,
                bucket.as_deref(),
                &hidden,
                context.env.time_zone,
                context.env.locale,
            );
        }
        if chart["data"] == "ready"
            && crate::models::report_drill::point_opens(controller, context.env, props)
        {
            chart["drill"] = Value::Bool(true);
        }
        if let Value::Object(chart) = chart {
            model.extend(chart);
        }
    }
    if key == "kn.interval-tree" {
        let selected = props
            .get("select")
            .and_then(Value::as_str)
            .and_then(|state| controller.state_value(state));
        let data = source_data(controller, props.get("source"));
        let tree = if crate::models::interval_tree::move_of(props).is_some() {
            crate::models::interval_tree::move_model(
                controller,
                context.env,
                &id,
                props,
                data,
                selected,
            )
        } else {
            interval_tree_model(
                props,
                data,
                selected,
                context.env.time_zone,
                context.env.locale,
            )
        };
        if let Value::Object(tree) = tree {
            model.extend(tree);
        }
    }
    if key == "kn.data-table" {
        let source = props
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (more, loading, failed) = controller.paging(source);
        let selected = props
            .get("select")
            .and_then(Value::as_str)
            .and_then(|state| controller.state_value(state));
        let table = data_table_model(
            props,
            source_data(controller, props.get("source")),
            selected,
            &PagingState {
                more,
                loading,
                failed,
            },
            context.env.time_zone,
            context.env.locale,
            context.env.cells,
            &crate::display::message(context.env, "blocks.reference.unavailable", &[]),
        );
        if let Value::Object(table) = table {
            model.extend(table);
        }
        crate::models::row_actions::with_row_actions(
            controller,
            &id,
            props,
            context.env,
            source_data(controller, props.get("source")),
            model,
        );
    }
    if key == "kn.date-range-input"
        && let Value::Object(range) = date_range_model(controller, &id, props, context.env)
    {
        model.extend(range);
    }
    if key == "kn.html-document"
        && let Value::Object(document) =
            crate::models::html_document::html_document_model(controller, &id, props)
    {
        model.extend(document);
    }
    if key == "kn.text" {
        // Kn-dev spec p11/04 R33: only a document whose links and nodes the check accepts.
        let content = props.get("content").unwrap_or(&Value::Null);
        let document = kn_rich_text::check(content)
            .map(|document| kn_rich_text::to_value(&kn_rich_text::canonicalize(document)));
        model.insert("document".to_owned(), document.unwrap_or(Value::Null));
    }
    if key == crate::models::layout::PROGRESS
        && let Value::Object(progress) = crate::models::layout::progress_view(
            props,
            context.env,
            context.env.time_zone,
            context.env.locale,
        )
    {
        model.extend(progress);
    }
    if key == "kn.property-list"
        && let Value::Object(list) = property_list_model(props.get("value"))
    {
        model.extend(list);
    }
    // Spec p2/45 R35, R42: a wizard step's place, a dashboard's placements, a tile's title.
    let composite = match key {
        crate::models::wizard::STEP_KEY => {
            crate::models::wizard::step_model(controller, &id, context.env)
        }
        crate::models::dashboard::KEY => {
            crate::models::dashboard::model(controller, context.env, node, props)
        }
        crate::models::dashboard::TILE_KEY => {
            crate::models::dashboard::tile_model(controller, context.env, node, props)
        }
        _ => Value::Null,
    };
    if let Value::Object(composite) = composite {
        model.extend(composite);
    }
}

fn text_node(node: &Value, context: &mut Context<'_, '_>) -> Value {
    let controller = context.controller;
    let held = controller.sources_of(node);
    if !held.is_empty() {
        context
            .holds
            .insert(str_of(node, "id").unwrap_or_default().to_owned(), held);
    }
    match controller.resolve(node.get("value").unwrap_or(&Value::Null), context.env) {
        Resolved::Pending => bare(node, "pending", None, "none"),
        Resolved::Error => bare(node, "error", Some(source_error(controller, node)), "none"),
        Resolved::Value(value) => object([
            ("id", node.get("id").cloned().unwrap_or(Value::Null)),
            ("kind", Value::from("text")),
            ("status", Value::from("ready")),
            ("text", Value::String(text_of(Some(&value)))),
            ("testId", test_id(node)),
        ]),
        Resolved::Missing => object([
            ("id", node.get("id").cloned().unwrap_or(Value::Null)),
            ("kind", Value::from("text")),
            ("status", Value::from("ready")),
            ("text", Value::from("")),
            ("testId", test_id(node)),
        ]),
    }
}

/// `NodeView`: visibility first, then a dialog target's open state.
fn node_of(node: &Value, context: &mut Context<'_, '_>) -> Option<Value> {
    let controller = context.controller;
    // Kn-dev spec p8/36 R22: a split list draws as the split view that holds it.
    if let Some(split) = controller.split_for(node) {
        return node_of(&split, context);
    }
    let id = str_of(node, "id").unwrap_or_default();
    match controller.visibility(node, context.env) {
        Resolved::Value(Value::Bool(true)) => {}
        Resolved::Error => {
            return Some(bare(
                node,
                "error",
                Some(error("VIEW_VISIBILITY_FAILED", false)),
                "none",
            ));
        }
        Resolved::Pending => {
            let role = if str_of(node, "kind") == Some("component") {
                str_of(node, "type")
                    .and_then(|key| context.env.catalog.get(key))
                    .map_or_else(|| "none".to_owned(), role_of)
            } else {
                "none".to_owned()
            };
            return Some(bare(node, "pending", None, &role));
        }
        _ => return None,
    }
    let target = controller.is_dialog_target(id);
    if target && !controller.dialog_open(id) {
        return None;
    }
    let mut shaped = if str_of(node, "kind") == Some("text") {
        text_node(node, context)
    } else {
        component_node(node, context)
    };
    if str_of(node, "type") == Some("kn.section") && only_hidden_children(&shaped) {
        return None;
    }
    if target {
        let title = if str_of(node, "kind") == Some("component") {
            match controller.resolve(
                node.get("props")
                    .and_then(|props| props.get("title"))
                    .unwrap_or(&Value::Null),
                context.env,
            ) {
                Resolved::Value(Value::String(title)) => Value::String(title),
                _ => Value::Null,
            }
        } else {
            Value::Null
        };
        let mut dialog = object([("title", title)]);
        if controller.is_drawer(id) {
            dialog["presentation"] = Value::from("drawer");
            dialog["size"] = Value::from(controller.drawer_size(id));
        }
        if let Some(map) = shaped.as_object_mut() {
            map.insert("dialog".to_owned(), dialog);
        }
    }
    Some(shaped)
}
