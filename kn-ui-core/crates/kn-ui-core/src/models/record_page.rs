//! The record page blocks in `kn.record-detail`'s slots (kn-dev spec p2/34 R4–R9, p2/46 R27, R46;
//! the ports of `RecordField.tsx`, `RecordHeader.tsx`, `RecordSection.tsx`, `RelatedList.tsx`
//! and `section-content.ts`). Each reads the record of its nearest `kn.record-detail`, never its
//! own; a field's inline edit is the detail's (`record_detail::field_event`). A related list reads
//! its children with the child's own authorization: `filter[<field>][eq]=<record id>`.
//!
//! Related lists keep, per node and under a prefix (`""` for a `kn.related-list`, `related:<i>:`
//! for the detail's default lists): `<p>rows` (the page), `<p>status`, `<p>page`, `<p>plain`,
//! `<p>error`. A section keeps `collapsed` and its write of `ui.layout.collapsed`.

use serde_json::{Map, Value};
use std::borrow::Cow;

use crate::controller::{Catalog, Controller, Env, Resolved, encode_component};
use crate::display::{field_display, message, record_route};
use crate::egress::Request;
use crate::fields::{
    collection_label, display_value, field_label, field_value, field_visibility, is_sortable,
    list_columns, name_of, object_permission, readable_fields,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::line_grid::{self, Grid};
use crate::models::own_setting::{self, Outcome};
use crate::models::record_detail::{
    self, KEY as DETAIL_KEY, record_of, record_ref, references_of, schema_ref, schema_types,
    shown_field,
};
use crate::models::record_list::{error_of, link, pagination_model};
use crate::models::record_values::{self, Shown, Values};
use crate::models::{
    record_form, record_reports, record_when, record_write, related_record, report_block,
};

pub(crate) const SECTION_KEY: &str = "kn.record-section";
pub(crate) const FIELD_KEY: &str = "kn.record-field";
pub(crate) const RELATED_KEY: &str = "kn.related-list";
const CONTROL_KEY: &str = "kn.record-control";
const LAYOUT_COLLAPSED: &str = "ui.layout.collapsed";
const MAX_COLLAPSED: usize = 500;
const MAX_INCLUDE: usize = 10;
const DEFAULT_LIMIT: u64 = 5;

fn detail_of(controller: &Controller, node: &str) -> Option<String> {
    controller.ancestor(node, &[DETAIL_KEY])
}

fn text_prop<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    props.get(name).and_then(Value::as_str)
}

// ---- whether a section shows (`sectionContent`) ----

/// A child of a section as `sectionChildren` reads it: `None` when the view hides it.
enum Child {
    Field(String),
    /// A form's control of a field (`kn.record-control`, or a value input naming a `field`).
    Control(Option<String>),
    Related(String, String),
    Section(Vec<Child>),
    Block,
}

fn child_of(controller: &Controller, env: &Env<'_>, node: &Value) -> Option<Child> {
    match controller.visibility(node, env) {
        Resolved::Value(Value::Bool(true)) => {}
        Resolved::Pending => return Some(Child::Block),
        _ => return None,
    }
    let text = |name: &str| match node["props"].get(name) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(value) => match controller.resolve(value, env) {
            Resolved::Value(Value::String(text)) => Some(text),
            _ => None,
        },
        None => None,
    };
    match str_of(node, "type") {
        Some(SECTION_KEY) => Some(Child::Section(children_of(
            controller,
            env,
            node["slots"]["children"]
                .as_array()
                .map_or(&[], Vec::as_slice),
        ))),
        Some(FIELD_KEY) => Some(text("field").map_or(Child::Block, Child::Field)),
        Some(CONTROL_KEY) => Some(Child::Control(text("field"))),
        Some(key) if record_form::FIELD_CONTROLS.contains(&key) => {
            Some(text("field").map_or(Child::Block, |field| Child::Control(Some(field))))
        }
        Some(RELATED_KEY) => Some(match (text("collection"), text("field")) {
            (Some(collection), Some(field)) => Child::Related(collection, field),
            _ => Child::Block,
        }),
        // Kn-dev spec p11/07 R6: a section with only this block is not there while it has nothing.
        Some(record_reports::KEY)
            if !record_reports::present(controller, str_of(node, "id").unwrap_or_default()) =>
        {
            None
        }
        // R3: one the reader may not see takes its section with it.
        Some(report_block::KEY) if report_hidden(controller, env, node) => None,
        _ => Some(Child::Block),
    }
}

fn report_hidden(controller: &Controller, env: &Env<'_>, node: &Value) -> bool {
    let id = str_of(node, "id").unwrap_or_default();
    controller
        .block_props(id)
        .is_some_and(|props| report_block::model(controller, id, props, env)["status"] == "hidden")
}

fn children_of(controller: &Controller, env: &Env<'_>, nodes: &[Value]) -> Vec<Child> {
    nodes
        .iter()
        .filter_map(|node| child_of(controller, env, node))
        .collect()
}

/// The fields one record block serves the caller.
struct Served {
    collection: String,
    defined: Vec<String>,
    served: Vec<String>,
    /// Kn-dev spec p8/13 R20: the fields that do not apply to the record and are blank.
    off: Vec<String>,
}

fn served_of(controller: &Controller, env: &Env<'_>, detail: &str) -> Option<Served> {
    let empty = Map::new();
    let props = controller.block_props(detail).unwrap_or(&empty);
    let (schema, types) = schema_ref(controller, props)?;
    let off = record_ref(controller, detail).map_or_else(Vec::new, |record| {
        record_form::blank_not_applying(env, schema, &types, record)
    });
    Some(Served {
        off,
        collection: record_detail::collection_of(props)
            .unwrap_or_default()
            .to_owned(),
        defined: crate::fields::fields_of(schema)
            .iter()
            .map(|field| name_of(field).to_owned())
            .collect(),
        served: readable_fields(schema, env)
            .into_iter()
            .map(|field| name_of(field).to_owned())
            .collect(),
    })
}

fn field_shown(served: Option<&Served>, env: &Env<'_>, name: &str) -> bool {
    let Some(served) = served else {
        return true;
    };
    field_visibility(env, &served.collection, name) != "HIDDEN"
        && !served.off.iter().any(|each| each == name)
        && (served.served.iter().any(|each| each == name)
            || !served.defined.iter().any(|each| each == name))
}

/// `off`: the fields of the enclosing form that do not apply (kn-dev spec p8/13 R18).
fn shows(
    child: &Child,
    served: Option<&Served>,
    form: Option<(&Controller, &str)>,
    off: &[String],
    env: &Env<'_>,
) -> bool {
    match child {
        Child::Field(name) => field_shown(served, env, name),
        // The form's own controls come with kn.record-form; outside one a control shows. A
        // control of a field that does not apply is not drawn.
        Child::Control(field) => field
            .as_ref()
            .is_none_or(|field| !off.iter().any(|each| each == field)),
        // Kn-dev spec p8/32: in a form, a draft grid shows where the caller may add lines.
        Child::Related(collection, field) if served.is_none() && form.is_some() => form
            .is_some_and(|(controller, form)| {
                crate::models::draft_grid::shows(controller, env, form, (collection, field))
            }),
        Child::Related(collection, field) => {
            served.is_some()
                && object_permission(env, collection).read
                && field_visibility(env, collection, field) != "HIDDEN"
        }
        Child::Section(children) => children
            .iter()
            .any(|child| shows(child, served, form, off, env)),
        Child::Block => true,
    }
}

/// Whether a section node shows (R5): one of its children shows. A tab is offered only for a
/// section that shows, so an empty one is no tab at all, not an empty panel once chosen.
pub(crate) fn section_shows(controller: &Controller, env: &Env<'_>, section: &Value) -> bool {
    section["slots"]["children"]
        .as_array()
        .is_some_and(|children| any_shows(controller, env, children))
}

/// Whether one of `nodes` shows (a section's children, the detail's rail).
pub(crate) fn any_shows(controller: &Controller, env: &Env<'_>, nodes: &[Value]) -> bool {
    let first = nodes.first().and_then(|node| str_of(node, "id"));
    let detail = first.and_then(|id| detail_of(controller, id));
    let served = detail
        .as_deref()
        .and_then(|detail| served_of(controller, env, detail));
    let form = first.and_then(|id| controller.ancestor(id, &[record_form::KEY]));
    let off = form
        .as_deref()
        .map_or_else(Vec::new, |form| record_form::off_fields(controller, form));
    children_of(controller, env, nodes).iter().any(|child| {
        let form = form.as_deref().map(|form| (controller, form));
        shows(child, served.as_ref(), form, &off, env)
    })
}

// ---- kn.record-field ----

fn field_props<'a>(
    controller: &'a Controller,
    env: &Env<'_>,
    detail: &str,
    props: &Map<String, Value>,
) -> Option<(Cow<'a, Value>, bool)> {
    let empty = Map::new();
    let detail_props = controller.block_props(detail).unwrap_or(&empty);
    let (schema, _) = schema_ref(controller, detail_props)?;
    let name = text_prop(props, "field")?;
    let field = shown_field(
        schema,
        env,
        name,
        text_prop(props, "label"),
        props.get("required") == Some(&Value::Bool(true)),
    )?;
    Some((field, props.get("readOnly") != Some(&Value::Bool(true))))
}

pub(crate) fn field_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let Some(detail) = detail_of(controller, node) else {
        return object([("status", Value::from("noRecord"))]);
    };
    let empty = Map::new();
    let detail_props = controller.block_props(&detail).unwrap_or(&empty);
    let Some((schema, types)) = schema_ref(controller, detail_props) else {
        return object([("status", Value::from("loading"))]);
    };
    let Some(record) = record_ref(controller, &detail) else {
        return object([("status", Value::from("loading"))]);
    };
    let name = text_prop(props, "field").unwrap_or_default();
    let collection = str_of(schema, "name").unwrap_or_default();
    if field_visibility(env, collection, name) == "HIDDEN" {
        return object([("status", Value::from("hidden"))]);
    }
    // Kn-dev spec p8/13 R20: a field that does not apply and is blank is not shown; one that
    // still holds a stored value shows it.
    if record_form::blank_not_applying(env, schema, &types, record)
        .iter()
        .any(|each| each == name)
    {
        return object([("status", Value::from("hidden"))]);
    }
    let Some((field, editable)) = field_props(controller, env, &detail, props) else {
        let defined = crate::fields::field_named(schema, name).is_some();
        return if defined {
            object([("status", Value::from("hidden"))])
        } else {
            object([
                ("status", Value::from("unknown")),
                (
                    "errorText",
                    Value::from(message(env, "blocks.record.unknownField", &[])),
                ),
            ])
        };
    };
    // Kn-dev spec p8/14 R24: the node's `display` lies over the field's, member by member.
    let field = crate::display::with_display(&field, props.get("display"));
    let mut model = record_detail::field_model(controller, env, &detail, &field, editable);
    model["status"] = Value::from("ready");
    model["span"] = props.get("span").cloned().unwrap_or(Value::from(1));
    model["help"] = props.get("help").cloned().unwrap_or(Value::Null);
    model
}

pub(crate) fn field_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some(detail) = detail_of(controller, node) else {
        return false;
    };
    // Kn-dev spec p8/29 R16: the peek of this field's reference value.
    if matches!(name, "peek" | "peekClose")
        && let Some(field) = text_prop(props, "field")
    {
        related_record::toggle(controller, io, env, &detail, field, name == "peek");
        return true;
    }
    let Some((field, editable)) = field_props(controller, env, &detail, props) else {
        return true;
    };
    let field = field.into_owned();
    record_detail::field_event(
        controller, io, env, &detail, &field, editable, name, payload,
    )
}

// ---- kn.record-header ----

fn is_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

pub(crate) fn header_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let Some(detail) = detail_of(controller, node) else {
        return object([("status", Value::from("noRecord"))]);
    };
    let detail_props = controller.block_props(&detail).cloned().unwrap_or_default();
    let (Some((schema, types)), Some(record)) = (
        schema_ref(controller, &detail_props),
        record_ref(controller, &detail),
    ) else {
        return object([("status", Value::from("loading"))]);
    };
    let fields = readable_fields(schema, env);
    let record = &record;
    let pick = |names: &[String]| -> Vec<&Value> {
        names
            .iter()
            .flat_map(|name| {
                fields.iter().copied().filter(move |field| {
                    name_of(field) == name && !is_empty(field_value(record, name))
                })
            })
            .collect()
    };
    let references = references_of(controller, &detail);
    let values = Values {
        controller,
        env,
        detail: &detail,
        types: &types,
        references: &references,
    };
    let node_props = Value::Object(props.clone());
    // Kn-dev spec p8/40 R23: an own field, a related record's or a formula, each with a value.
    let shown = |list: &str, most: usize| -> Vec<Shown> {
        record_values::entries(&node_props, list)
            .into_iter()
            .take(most)
            .enumerate()
            .filter_map(|(index, entry)| values.shown(schema, record, entry, index, false))
            .collect()
    };
    let rows = |list: &str, most: usize| -> Value {
        Value::Array(shown(list, most).into_iter().map(Shown::row).collect())
    };
    let joined = shown("titleFields", usize::MAX)
        .into_iter()
        .map(|shown| shown.text)
        .collect::<Vec<_>>()
        .join(" ");
    let title = if joined.is_empty() {
        display_value(record, Some(schema))
    } else {
        joined
    };
    let avatar = props
        .get("avatarField")
        .and_then(Value::as_str)
        .map(|name| pick(&[name.to_owned()]))
        .unwrap_or_default();
    let entries = |fields: &[&Value]| -> Vec<Value> {
        fields
            .iter()
            .map(|field| {
                object([
                    ("field", Value::from(name_of(field))),
                    ("label", Value::from(field_label(field))),
                    (
                        "value",
                        record_detail::defined_display(controller, env, &detail, field, record)
                            .unwrap_or_else(|| {
                                field_display(
                                    env,
                                    controller.area,
                                    field,
                                    record,
                                    &types,
                                    &references,
                                    false,
                                    true,
                                    Some(schema),
                                )
                            }),
                    ),
                ])
            })
            .collect()
    };
    let mut model = object([
        ("status", Value::from("ready")),
        ("title", Value::from(title)),
        (
            "avatar",
            avatar.first().map_or(Value::Null, |field| {
                Value::from(crate::fields::as_text(field_value(record, name_of(field))))
            }),
        ),
        ("meta", rows("metaFields", usize::MAX)),
    ]);
    // Kn-dev spec p8/14 R10: the collection's icon, beside the object-type overline.
    if let Some(icon) = crate::display::collection_icon(Some(schema)) {
        model["icon"] = Value::from(icon);
    }
    // Kn-dev spec ops/ui-ledger R22 (1.2.0): each member only when its prop is given, so a 1.1.0
    // header's model is as it was.
    if let Some(name) = props.get("statusField").and_then(Value::as_str) {
        model["badge"] = entries(&pick(&[name.to_owned()]))
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
    }
    if props.contains_key("highlightFields") {
        model["highlights"] = rows("highlightFields", MAX_HIGHLIGHTS);
    }
    // Kn-dev spec p8/23 R20, R21: `actions` names code-registered keys and data-defined action
    // names alike; with no `actions` prop, the header draws the data-defined `primary` actions.
    let data = crate::models::record_actions::items(controller, env, &detail);
    if props.contains_key("actions") {
        model["actions"] = Value::Array(header_actions(
            controller,
            env,
            props,
            &detail,
            &detail_props,
            &data,
        ));
    } else if !data.is_empty() {
        let buttons = crate::models::record_actions::primary_models(controller, &detail, &data);
        if !buttons.is_empty() {
            model["actions"] = Value::Array(buttons);
        }
    }
    model
}

/// At most this many key fields under the title (kn-dev spec ops/ui-ledger R22).
const MAX_HIGHLIGHTS: usize = 6;

/// The header's `actions` (R22): each key its detail lists as a record action, or names as a
/// data-defined one (kn-dev spec p8/23 R20), in the header's order, with the detail's label.
fn header_actions(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
    detail: &str,
    detail_props: &Map<String, Value>,
    data: &[crate::models::record_actions::Item],
) -> Vec<Value> {
    // What the approval strip holds is not in the header too (kn-dev spec p8/36 R32).
    let listed = crate::models::approval_strip::other_actions(
        env,
        detail_props,
        record_detail::record_ref(controller, detail),
    );
    props
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|key| {
            listed
                .iter()
                .find(|action| action["key"] == key)
                .cloned()
                .or_else(|| {
                    data.iter().find(|item| item.name == key).map(|item| {
                        crate::models::record_actions::item_model(
                            controller,
                            detail,
                            item,
                            if item.primary { "primary" } else { "neutral" },
                        )
                    })
                })
        })
        .collect()
}

/// A header's `action {key}` (R22): the detail's own record action, when the header lists it;
/// a data-defined one is run by the core (kn-dev spec p8/23 R18).
pub(crate) fn header_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if name != "action" {
        return false;
    }
    let Some(detail) = detail_of(controller, node) else {
        return true;
    };
    let detail_props = controller.block_props(&detail).cloned().unwrap_or_default();
    let key = payload
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let data = crate::models::record_actions::items(controller, env, &detail);
    let drawn: Vec<String> = if props.contains_key("actions") {
        props
            .get("actions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    } else {
        crate::models::record_actions::primary(&data)
            .iter()
            .map(|item| item.name.clone())
            .collect()
    };
    if drawn.iter().any(|name| name == key)
        && data.iter().any(|item| item.name == key)
        && crate::models::record_actions::press(controller, io, env, &detail, key)
    {
        return true;
    }
    let shown = header_actions(controller, env, props, &detail, &detail_props, &data)
        .iter()
        .any(|action| action["key"] == key);
    if let (true, Some(record)) = (shown, record_of(controller, &detail)) {
        controller.record_action(io, &detail, key, record);
    }
    true
}

// ---- kn.record-section ----

fn pref_key(controller: &Controller, node: &str) -> String {
    format!("{}/{node}", controller.view)
}

/// A section whose children are all sections: in the detail's `tabs` slot it is a group of
/// tabs (its children), not one tab.
pub(crate) fn is_group(node: &Value) -> bool {
    let children = node["slots"]["children"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    str_of(node, "type") == Some(SECTION_KEY)
        && !children.is_empty()
        && children
            .iter()
            .all(|child| str_of(child, "type") == Some(SECTION_KEY))
}

/// Directly in the detail's `tabs` slot.
fn in_detail_tabs(controller: &Controller, node: &str) -> bool {
    controller.parent_of(node).is_some_and(|(parent, slot)| {
        slot == "tabs"
            && controller
                .node(parent)
                .and_then(|node| str_of(node, "type"))
                == Some(DETAIL_KEY)
    })
}

/// The group (a section in the detail's `tabs` slot) this section is a tab of.
fn group_of(controller: &Controller, node: &str) -> Option<String> {
    let (parent, slot) = controller.parent_of(node)?;
    (slot == "children"
        && in_detail_tabs(controller, parent)
        && controller.node(parent).is_some_and(is_group))
    .then(|| parent.to_owned())
}

/// A tab: a section in the detail's `tabs` slot that is not a group, or a group's section.
fn in_tabs(controller: &Controller, node: &str) -> bool {
    let grouped = controller.node(node).is_some_and(is_group);
    (in_detail_tabs(controller, node) && !grouped) || group_of(controller, node).is_some()
}

/// A group's tabs: its shown sections, by node id.
fn group_tabs(controller: &Controller, env: &Env<'_>, node: &str) -> Vec<Value> {
    controller
        .node(node)
        .and_then(|definition| definition["slots"]["children"].as_array())
        .into_iter()
        .flatten()
        .filter(|child| {
            matches!(
                controller.visibility(child, env),
                crate::controller::Resolved::Value(Value::Bool(true))
            ) && section_shows(controller, env, child)
        })
        .map(|child| {
            let id = str_of(child, "id").unwrap_or_default();
            object([
                ("name", Value::from(id)),
                (
                    "label",
                    Value::from(child["props"]["title"].as_str().unwrap_or(id)),
                ),
            ])
        })
        .collect()
}

/// The user's choice on this page, else the stored one, else the view's `collapsed`.
fn is_collapsed(controller: &Controller, node: &str, prop: Option<&Value>, env: &Env<'_>) -> bool {
    let stored = env
        .setting(LAYOUT_COLLAPSED)
        .and_then(|prefs| prefs.get(pref_key(controller, node)))
        .and_then(Value::as_bool);
    controller
        .local(node, "collapsed")
        .and_then(Value::as_bool)
        .or(stored)
        .unwrap_or(prop == Some(&Value::Bool(true)))
}

/// Opens every collapsed section around `node`, for this page only: the user's stored
/// `ui.layout.collapsed` stays as they chose it (kn-dev spec p2/34 R5a).
pub(crate) fn open_sections(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let mut current = node.to_owned();
    while let Some(section) = controller.ancestor(&current, &[SECTION_KEY]) {
        let prop = controller
            .node(&section)
            .and_then(|section| section["props"].get("collapsed"));
        if is_collapsed(controller, &section, prop, env) {
            controller.set_local(io, &section, "collapsed", Value::Bool(false));
        }
        current = section;
    }
}

pub(crate) fn section_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let title = props.get("title").and_then(Value::as_str);
    let columns = props
        .get("columns")
        .and_then(Value::as_u64)
        .filter(|n| (1..=4).contains(n))
        .unwrap_or(2);
    let children = controller
        .node(node)
        .and_then(|definition| definition["slots"]["children"].as_array())
        .cloned()
        .unwrap_or_default();
    let collapsed = is_collapsed(controller, node, props.get("collapsed"), env);
    let mut model = object([
        ("title", title.map_or(Value::Null, Value::from)),
        ("columns", Value::from(columns)),
        ("shows", Value::Bool(any_shows(controller, env, &children))),
    ]);
    if in_tabs(controller, node) {
        model["tab"] = Value::from(node);
        return model;
    }
    // A group in the detail's tabs: a collapsible section of its own tabs (today's vertical group).
    if in_detail_tabs(controller, node) {
        let tabs = group_tabs(controller, env, node);
        let names: Vec<&str> = tabs.iter().filter_map(|tab| str_of(tab, "name")).collect();
        let wanted = controller.local(node, "tab").and_then(Value::as_str);
        let shown = wanted
            .filter(|wanted| names.contains(wanted))
            .or_else(|| names.first().copied())
            .map_or(Value::Null, Value::from);
        model["groupTab"] = shown;
        model["groupTabs"] = Value::Array(tabs);
    }
    model["collapsed"] = Value::Bool(collapsed);
    if let Some(title) = title {
        model["toggleLabel"] = Value::from(message(
            env,
            if collapsed {
                "blocks.section.expand"
            } else {
                "blocks.section.collapse"
            },
            &[("section", Value::from(title))],
        ));
    }
    model
}

fn with_collapsed(stored: &Value, key: &str, collapsed: bool) -> Value {
    let mut entries: Vec<(String, Value)> = stored
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(each, value)| *each != key && value.is_boolean())
        .map(|(each, value)| (each.clone(), value.clone()))
        .collect();
    // By key, named: a map's order depends on the build's serde_json features.
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.push((key.to_owned(), Value::Bool(collapsed)));
    let skip = entries.len().saturating_sub(MAX_COLLAPSED);
    Value::Object(entries.into_iter().skip(skip).collect())
}

pub(crate) fn section_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if name == "groupTab" {
        if in_detail_tabs(controller, node) && !in_tabs(controller, node) {
            let tab = payload.get("name").cloned().unwrap_or(Value::Null);
            controller.set_local(io, node, "tab", tab);
        }
        return true;
    }
    if name != "toggle" || in_tabs(controller, node) || props.get("title").is_none() {
        return name == "toggle";
    }
    let model = section_model(controller, node, props, env);
    let next = model["collapsed"] != Value::Bool(true);
    controller.set_local(io, node, "collapsed", Value::Bool(next));
    // A failed write loses only the preference (ops/ui-portability R20).
    if !controller.block_busy(node, "collapse:read")
        && !controller.block_busy(node, "collapse:patch")
    {
        own_setting::start(controller, io, node, "collapse", LAYOUT_COLLAPSED);
    }
    true
}

pub(crate) fn section_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if !own_setting::owns("collapse", step) {
        return;
    }
    let key = pref_key(controller, node);
    let collapsed = controller
        .local(node, "collapsed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let update = move |stored: &Value| with_collapsed(stored, &key, collapsed);
    let _: Outcome = own_setting::answered(
        controller,
        io,
        node,
        "collapse",
        LAYOUT_COLLAPSED,
        step,
        reply,
        &update,
    );
}

// ---- related lists ----

/// What one related list shows: from a `kn.related-list`'s props or a definition's
/// `relatedLists` entry.
pub(crate) struct Related {
    pub(crate) collection: String,
    pub(crate) field: String,
    pub(crate) columns: Option<Vec<String>>,
    pub(crate) sort: Option<(String, bool)>,
    pub(crate) limit: u64,
    pub(crate) title: Option<String>,
    /// Kn-dev spec p8/15: the line grid's props (none on a definition's default list).
    pub(crate) grid: Grid,
    /// Kn-dev spec p8/24 R19: a definition entry's `visibleWhen`; a node's own is the node's.
    pub(crate) when: Option<String>,
}

pub(crate) fn related_of(props: &Map<String, Value>) -> Option<Related> {
    Some(Related {
        collection: text_prop(props, "collection")?.to_owned(),
        field: text_prop(props, "field")?.to_owned(),
        columns: props.get("columns").and_then(Value::as_array).map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        }),
        sort: text_prop(props, "sortField").map(|field| {
            (
                field.to_owned(),
                text_prop(props, "sortDirection") == Some("desc"),
            )
        }),
        limit: props
            .get("limit")
            .and_then(Value::as_u64)
            .filter(|n| (1..=200).contains(n))
            .unwrap_or(DEFAULT_LIMIT),
        title: text_prop(props, "title").map(str::to_owned),
        grid: Grid::of(props),
        when: text_prop(props, record_when::MEMBER).map(str::to_owned),
    })
}

/// The definition's `relatedLists` (kn-dev spec p8/23 R3: the entries the collection opted into
/// and the caller may read, with their columns, sort, limit and line grid), as a `kn.related-list`
/// reads its props; the entry's `displayName` is the title.
fn default_related(schema: &Value) -> Vec<Related> {
    schema["relatedLists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let mut props = entry.as_object()?.clone();
            if let Some(name) = props.get("displayName").cloned() {
                props.entry("title").or_insert(name);
            }
            related_of(&props)
        })
        .collect()
}

/// Kn-dev spec p8/24 R19: whether a default list's `visibleWhen` holds of the detail's record.
fn wanted(controller: &Controller, env: &Env<'_>, detail: &str, related: &Related) -> bool {
    related
        .when
        .as_deref()
        .is_none_or(|when| record_when::list_holds(controller, env, detail, when))
}

fn readable(env: &Env<'_>, related: &Related) -> bool {
    object_permission(env, &related.collection).read
        && field_visibility(env, &related.collection, &related.field) != "HIDDEN"
}

pub(crate) fn shown_columns(schema: &Value, env: &Env<'_>, related: &Related) -> Vec<Value> {
    let shown = list_columns(schema, env, related.columns.as_deref())
        .into_iter()
        .filter(|column| related.columns.is_some() || name_of(column) != related.field)
        .cloned()
        .collect();
    line_grid::must_supply_columns(schema, env, related, shown)
}

/// The `include` of a related list's reads: its readable reference columns (a self-reference
/// may point to primary data, which JSON:API leaves out of `included`), unless a read refused it.
fn include_of(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    prefix: &str,
    related: &Related,
    schema: &Value,
) -> Option<String> {
    let include: Vec<String> = shown_columns(schema, env, related)
        .iter()
        .filter(|column| {
            str_of(&column["reference"], "target").is_some_and(|target| {
                target != related.collection && object_permission(env, target).read
            })
        })
        .map(|column| name_of(column).to_owned())
        .take(MAX_INCLUDE)
        .collect();
    (!include.is_empty()
        && controller.local(node, &format!("{prefix}plain")) != Some(&Value::Bool(true)))
    .then(|| include.join(","))
}

/// The line grid's context of a `kn.related-list` (kn-dev spec p8/15).
fn grid_ctx<'a>(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    related: &'a Related,
    detail: &str,
) -> Option<line_grid::Ctx<'a>> {
    let schema = controller.schema_of(&related.collection)?.clone();
    let record = parent_id(controller, detail)?;
    let detail_props = controller.block_props(detail).cloned().unwrap_or_default();
    Some(line_grid::Ctx {
        columns: shown_columns(&schema, env, related),
        include: include_of(controller, env, node, "", related, &schema),
        types: controller.known_field_types(),
        schema,
        related,
        record,
        list_route: crate::models::record_list::route_name(&detail_props, "list")
            .map(str::to_owned),
    })
}

/// Reads one related list's page (`node` holds it under `prefix`).
fn related_read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    prefix: &str,
    related: &Related,
    parent: &str,
) {
    if !readable(env, related) {
        controller.set_local(io, node, &format!("{prefix}status"), Value::from("hidden"));
        return;
    }
    let schema = match controller.collection_schema(io, node, &related.collection) {
        Catalog::Pending => {
            controller.set_local(io, node, &format!("{prefix}status"), Value::from("loading"));
            return;
        }
        Catalog::Error(status) => {
            let hidden = matches!(status, Some(403 | 404));
            controller.set_local(
                io,
                node,
                &format!("{prefix}status"),
                Value::from(if hidden { "hidden" } else { "error" }),
            );
            controller.set_local(
                io,
                node,
                &format!("{prefix}error"),
                object([("status", status.map_or(Value::Null, Value::from))]),
            );
            return;
        }
        Catalog::Ready(schema) => schema,
    };
    let page = controller
        .local(node, &format!("{prefix}page"))
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let mut query = vec![(format!("filter[{}][eq]", related.field), parent.to_owned())];
    if let Some((field, desc)) = &related.sort
        && is_sortable(crate::fields::field_named(&schema, field))
    {
        query.push((
            "sort".to_owned(),
            if *desc {
                format!("-{field}")
            } else {
                field.clone()
            },
        ));
    }
    line_grid::page_query(related, &mut query);
    query.push(("page[number]".to_owned(), page.to_string()));
    query.push(("page[size]".to_owned(), related.limit.to_string()));
    if let Some(include) = include_of(controller, env, node, prefix, related, &schema) {
        query.push(("include".to_owned(), include));
    }
    if controller
        .local(node, &format!("{prefix}rows"))
        .is_none_or(Value::is_null)
    {
        controller.set_local(io, node, &format!("{prefix}status"), Value::from("loading"));
    }
    let path = format!("/api/{}", encode_component(&related.collection));
    if !controller.block_http(
        io,
        node,
        &format!("{prefix}rows"),
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, &format!("{prefix}status"), Value::from("error"));
    }
    // Kn-dev spec p8/15 R6, R7: the totals read with every page read.
    line_grid::read_totals(controller, io, env, node, related, parent);
}

#[allow(clippy::too_many_arguments)]
fn related_answer(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    prefix: &str,
    related: &Related,
    parent: &str,
    reply: &Reply,
) {
    let plain = format!("{prefix}plain");
    if record_write::include_refused(reply)
        && controller.local(node, &plain) != Some(&Value::Bool(true))
    {
        controller.set_local(io, node, &plain, Value::Bool(true));
        related_read(controller, io, env, node, prefix, related, parent);
        return;
    }
    match reply.ok_body().filter(|body| body["data"].is_array()) {
        Some(document) => {
            let document = document.clone();
            controller.set_local(io, node, &format!("{prefix}rows"), document);
            controller.set_local(io, node, &format!("{prefix}status"), Value::from("ready"));
            // Kn-dev spec p8/15 R5: the levels below the roots.
            if related.grid.parent.is_some()
                && let Some(schema) = controller.schema_of(&related.collection).cloned()
            {
                let include = include_of(controller, env, node, prefix, related, &schema);
                line_grid::roots_read(
                    controller,
                    io,
                    env,
                    node,
                    related,
                    parent,
                    include.as_deref(),
                );
            }
        }
        None => {
            // The child answered that the caller may not have it: as without read permission.
            let hidden = matches!(reply.error_status(), Some(403 | 404));
            controller.set_local(
                io,
                node,
                &format!("{prefix}status"),
                Value::from(if hidden { "hidden" } else { "error" }),
            );
            controller.set_local(io, node, &format!("{prefix}error"), error_of(reply));
        }
    }
}

fn parent_id(controller: &Controller, detail: &str) -> Option<String> {
    record_of(controller, detail).and_then(|record| str_of(&record, "id").map(str::to_owned))
}

/// The detail's default related lists, once its record is read.
pub(crate) fn start_default_related(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
) {
    let Some(parent) = parent_id(controller, node) else {
        return;
    };
    let defaults = if record_detail::has_body(controller, node) {
        Vec::new()
    } else {
        default_related(schema)
    };
    // A related list the view places elsewhere (kn-dev spec ops/ui-ledger R23) is not read twice.
    let placed = record_detail::Placed::of(controller, node).related;
    // Every related list's definition, in one read when there are several.
    let mut collections: Vec<String> = defaults
        .iter()
        .filter(|related| readable(env, related))
        .map(|related| related.collection.clone())
        .collect();
    for block in controller.block_nodes() {
        let is_related = controller
            .node(&block)
            .and_then(|definition| str_of(definition, "type"))
            == Some(RELATED_KEY);
        if is_related && detail_of(controller, &block).as_deref() == Some(node) {
            let props = controller.block_props(&block).cloned().unwrap_or_default();
            if let Some(related) = related_of(&props).filter(|related| readable(env, related)) {
                collections.push(related.collection);
            }
        }
    }
    controller.collection_schemas(io, collections.iter().map(String::as_str));
    for (index, related) in defaults.iter().enumerate() {
        if placed.contains(&(related.collection.clone(), related.field.clone()))
            || !wanted(controller, env, node, related)
        {
            continue;
        }
        related_read(
            controller,
            io,
            env,
            node,
            &format!("related:{index}:"),
            related,
            &parent,
        );
    }
    // The related lists in the slots read once the record is known.
    for block in controller.block_nodes() {
        let is_related = controller
            .node(&block)
            .and_then(|definition| str_of(definition, "type"))
            == Some(RELATED_KEY);
        if is_related && detail_of(controller, &block).as_deref() == Some(node) {
            let props = controller.block_props(&block).cloned().unwrap_or_default();
            related_start(controller, io, env, &block, &props);
        }
    }
}

/// A `related:<i>:rows` answer of the detail's default lists.
pub(crate) fn related_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) -> bool {
    let Some(index) = step
        .strip_prefix("related:")
        .and_then(|rest| rest.strip_suffix(":rows"))
        .and_then(|index| index.parse::<usize>().ok())
    else {
        return false;
    };
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let (Some((schema, _)), Some(parent)) = (
        schema_types(controller, &props),
        parent_id(controller, node),
    ) else {
        return true;
    };
    if let Some(related) = default_related(&schema).get(index) {
        related_answer(
            controller,
            io,
            env,
            node,
            &format!("related:{index}:"),
            related,
            &parent,
            reply,
        );
    }
    true
}

/// `relatedPage {list, number}` and `retryRelated {list}` of the detail's default lists.
pub(crate) fn related_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) -> bool {
    if !matches!(name, "relatedPage" | "retryRelated") {
        return false;
    }
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let (Some((schema, _)), Some(parent)) = (
        schema_types(controller, &props),
        parent_id(controller, node),
    ) else {
        return true;
    };
    let index = payload.get("list").and_then(Value::as_u64).unwrap_or(0) as usize;
    let Some(related) = default_related(&schema).into_iter().nth(index) else {
        return true;
    };
    let prefix = format!("related:{index}:");
    if name == "relatedPage" {
        let Some(number) = payload
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
        else {
            return true;
        };
        controller.set_local(io, node, &format!("{prefix}page"), Value::from(number));
    }
    related_read(controller, io, env, node, &prefix, &related, &parent);
    true
}

/// A related row's link when no manifest route names its collection's record page by target:
/// the enclosing detail's own record route, only when the manifest lists that route without a
/// target. The MCP view app's manifest lists an admin-written page's routes as `{name, path}`
/// alone (kn-dev spec p8/10 R18), so its rows open the record through the page's
/// `routes.detail`, as the header's Open in Kelta and "View all" do. A manifest whose routes
/// carry targets (the app's) decides by them alone, its permissions included.
fn untargeted_detail(
    env: &Env<'_>,
    detail_route: Option<&str>,
    collection: &str,
    id: &str,
) -> Option<Value> {
    let route = detail_route?;
    let untargeted = env.manifest["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| str_of(row, "name") == Some(route) && row.get("target").is_none());
    if !untargeted {
        return None;
    }
    let target = link(
        env,
        Some(route),
        Map::from_iter([
            ("collection".to_owned(), Value::from(collection)),
            ("id".to_owned(), Value::from(id)),
        ]),
    );
    (!target.is_null()).then_some(target)
}

fn related_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    prefix: &str,
    related: &Related,
    list_route: Option<&str>,
    detail_route: Option<&str>,
) -> Value {
    let status = controller
        .local(node, &format!("{prefix}status"))
        .and_then(Value::as_str)
        .unwrap_or(if readable(env, related) {
            "loading"
        } else {
            "hidden"
        });
    let mut model = object([("status", Value::from(status))]);
    let Some(schema) = controller.schema_of(&related.collection).cloned() else {
        return model;
    };
    let title = related
        .title
        .clone()
        .unwrap_or_else(|| collection_label(&schema));
    model["title"] = Value::from(title.clone());
    // Kn-dev spec p8/14 R10: the tab draws its collection's icon.
    if let Some(icon) = crate::display::collection_icon(Some(&schema)) {
        model["icon"] = Value::from(icon);
    }
    match status {
        "error" => {
            model["error"] = controller
                .local(node, &format!("{prefix}error"))
                .cloned()
                .unwrap_or_else(|| object([]));
            return model;
        }
        "ready" => {}
        _ => return model,
    }
    let document = controller
        .local(node, &format!("{prefix}rows"))
        .cloned()
        .unwrap_or(Value::Null);
    let records = document["data"].as_array().cloned().unwrap_or_default();
    let shown = shown_columns(&schema, env, related);
    let types = controller.known_field_types();
    let grid = related.grid.active() && prefix.is_empty();
    let references = if grid {
        crate::models::record_list::references_in(
            controller,
            node,
            &line_grid::merged(controller, node, &document),
        )
    } else {
        crate::models::record_list::references_in(controller, node, &document)
    };
    let display = str_of(&schema, "displayField");
    model["columns"] = Value::Array(
        shown
            .iter()
            .map(|column| {
                object([
                    ("field", Value::from(name_of(column))),
                    ("label", Value::from(field_label(column))),
                ])
            })
            .collect(),
    );
    let cells_of = |record: &Value| -> (Value, Vec<Value>) {
        let id = str_of(record, "id").unwrap_or_default();
        let target = record_route(env, controller.area, &related.collection, id)
            .or_else(|| untargeted_detail(env, detail_route, &related.collection, id));
        let cells: Vec<Value> = shown
            .iter()
            .enumerate()
            .map(|(position, column)| {
                if position == 0 && Some(name_of(column)) == display {
                    object([("text", Value::from(display_value(record, Some(&schema))))])
                } else {
                    field_display(
                        env,
                        controller.area,
                        column,
                        record,
                        &types,
                        &references,
                        false,
                        position != 0 || target.is_none(),
                        Some(&schema),
                    )
                }
            })
            .collect();
        (target.unwrap_or(Value::Null), cells)
    };
    model["rows"] = Value::Array(
        records
            .iter()
            .map(|record| {
                let (link, cells) = cells_of(record);
                object([
                    ("key", Value::from(str_of(record, "id").unwrap_or_default())),
                    ("link", link),
                    ("cells", Value::Array(cells)),
                ])
            })
            .collect(),
    );
    if records.is_empty() {
        model["emptyText"] = Value::from(message(env, "blocks.related.empty", &[]));
    }
    // Kn-dev spec p8/15: the line grid's rows (nested, with their drafts) and parts.
    if grid
        && let Some(record) =
            detail_of(controller, node).and_then(|detail| parent_id(controller, &detail))
    {
        let ctx = line_grid::Ctx {
            related,
            schema: schema.clone(),
            types: types.clone(),
            columns: shown.clone(),
            record,
            include: None,
            list_route: list_route.map(str::to_owned),
        };
        line_grid::model(
            controller,
            env,
            node,
            &ctx,
            &mut model,
            &references,
            &cells_of,
        );
    }
    let more = document["meta"]["page"]["totalPages"].as_u64().unwrap_or(1) > 1;
    if more {
        if let Some(pagination) = pagination_model(&document) {
            model["pagination"] = pagination;
        }
        let target = children_link(controller, env, node, related, list_route);
        if !target.is_null() {
            model["more"] = object([
                ("link", target),
                (
                    "label",
                    Value::from(message(
                        env,
                        "blocks.related.all",
                        &[("collection", Value::from(title))],
                    )),
                ),
            ]);
        }
    }
    model
}

/// The child collection's list filtered on the reference to this record (spec p2/34 R9): the list
/// route with `collection`, and the query `filter` of `<field> eq <record id>`. `node` is a
/// `kn.related-list` node or, for its default lists, the detail itself. Null when the manifest
/// does not list the route or the record is not read.
pub(crate) fn children_link(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    list_route: Option<&str>,
) -> Value {
    let detail = detail_of(controller, node).unwrap_or_else(|| node.to_owned());
    let Some(record) = parent_id(controller, &detail) else {
        return Value::Null;
    };
    crate::models::record_list::link_with_query(
        env,
        list_route,
        Map::from_iter([(
            "collection".to_owned(),
            Value::from(related.collection.as_str()),
        )]),
        crate::query::reference_query(&related.field, &record),
    )
}

/// The detail's default related lists' models.
pub(crate) fn default_related_models(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
) -> Vec<Value> {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let list = crate::models::record_list::route_name(&props, "list");
    let detail = crate::models::record_list::route_name(&props, "detail");
    let placed = record_detail::Placed::of(controller, node).related;
    default_related(schema)
        .iter()
        .enumerate()
        .filter(|(_, related)| readable(env, related))
        .filter(|(_, related)| {
            !placed.contains(&(related.collection.clone(), related.field.clone()))
                && wanted(controller, env, node, related)
        })
        .map(|(index, related)| {
            let mut model = related_model(
                controller,
                env,
                node,
                &format!("related:{index}:"),
                related,
                list,
                detail,
            );
            model["list"] = Value::from(index);
            model
        })
        .collect()
}

/// A `kn.related-list` in the detail's slots.
pub(crate) fn related_start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let (Some(related), Some(detail)) = (related_of(props), detail_of(controller, node)) else {
        return;
    };
    if related.grid.active() && readable(env, &related) {
        // Kn-dev spec p8/15 R7: a change of the child collection reads the grid again.
        controller.hold_collections(
            io,
            node,
            std::collections::BTreeSet::from([related.collection.clone()]),
        );
    }
    if let Some(parent) = parent_id(controller, &detail) {
        related_read(controller, io, env, node, "", &related, &parent);
    }
}

pub(crate) fn related_list_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let (Some(related), Some(detail)) = (related_of(&props), detail_of(controller, node)) else {
        return;
    };
    if step == "rows" {
        if let Some(parent) = parent_id(controller, &detail) {
            related_answer(controller, io, env, node, "", &related, &parent, reply);
        }
        if related.grid.active()
            && let Some(ctx) = grid_ctx(controller, env, node, &related, &detail)
        {
            line_grid::give_draft(controller, io, env, node, &ctx);
        }
        return;
    }
    if related.grid.active()
        && let Some(ctx) = grid_ctx(controller, env, node, &related, &detail)
    {
        match line_grid::answered(controller, io, env, node, &ctx, step, reply) {
            Some(true) => {
                line_grid::give_draft(controller, io, env, node, &ctx);
                return;
            }
            Some(false) => {
                // A level refused its `include`: everything reads again without it.
                controller.set_local(io, node, "plain", Value::Bool(true));
                let parent = ctx.record.clone();
                related_read(controller, io, env, node, "", &related, &parent);
                return;
            }
            None => {}
        }
    }
    crate::models::record_list::refs_answered(controller, io, node, step, reply);
}

pub(crate) fn related_list_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let (Some(related), Some(detail)) = (related_of(props), detail_of(controller, node)) else {
        return false;
    };
    let Some(parent) = parent_id(controller, &detail) else {
        return true;
    };
    if related.grid.active()
        && !matches!(name, "page" | "retry")
        && let Some(ctx) = grid_ctx(controller, env, node, &related, &detail)
    {
        return line_grid::event(controller, io, env, node, &ctx, name, payload);
    }
    match name {
        "page" => {
            let Some(number) = payload
                .get("number")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
            else {
                return true;
            };
            controller.set_local(io, node, "page", Value::from(number));
        }
        "retry" => {}
        _ => return false,
    }
    related_read(controller, io, env, node, "", &related, &parent);
    true
}

pub(crate) fn related_list_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let Some(detail) = detail_of(controller, node) else {
        return object([("status", Value::from("hidden"))]);
    };
    let Some(related) = related_of(props) else {
        return object([("status", Value::from("hidden"))]);
    };
    let detail_props = controller.block_props(&detail).cloned().unwrap_or_default();
    related_model(
        controller,
        env,
        node,
        "",
        &related,
        crate::models::record_list::route_name(&detail_props, "list"),
        crate::models::record_list::route_name(&detail_props, "detail"),
    )
}

/// A held child collection changed: the related list reads its page again.
/// A definition a `kn.related-list` waited on answered: a list already drawn keeps its rows (a line
/// grid's reference search that waited goes now, kn-dev spec p8/15); any other reads.
pub(crate) fn related_schema_resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
) {
    let drawn = controller
        .node(node)
        .and_then(|definition| str_of(definition, "type"))
        == Some(RELATED_KEY)
        && controller.local(node, "status").and_then(Value::as_str) == Some("ready");
    if drawn {
        line_grid::resume_searches(controller, io, node);
        return;
    }
    related_resume(controller, io, env, node);
}

pub(crate) fn related_resume(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if controller
        .node(node)
        .and_then(|definition| str_of(definition, "type"))
        == Some(DETAIL_KEY)
    {
        let (Some((schema, _)), Some(parent)) = (
            schema_types(controller, &props),
            parent_id(controller, node),
        ) else {
            return;
        };
        for (index, related) in default_related(&schema).iter().enumerate() {
            let prefix = format!("related:{index}:");
            let loading = controller
                .local(node, &format!("{prefix}status"))
                .and_then(Value::as_str)
                == Some("loading");
            if loading && !controller.block_busy(node, &format!("{prefix}rows")) {
                related_read(controller, io, env, node, &prefix, related, &parent);
            }
        }
        return;
    }
    if !controller.block_busy(node, "rows") {
        related_start(controller, io, env, node, &props);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapsed_keeps_the_newest_last() {
        let stored = serde_json::json!({"v/a": true, "v/b": "x", "v/c": false});
        assert_eq!(
            with_collapsed(&stored, "v/a", false),
            serde_json::json!({"v/c": false, "v/a": false})
        );
    }

    /// Kn-dev spec p8/13 R20: the slots fixture's record page with two conditional fields that
    /// do not apply (`code` is not `US`): `ssn` is blank and is not shown, nor the section that
    /// holds only it; `legacy` still holds a stored value and shows it. The generated body (the
    /// plain fixture's page) leaves the blank one out as well.
    #[test]
    fn detail_hides_blank_non_applicable_field() {
        use serde_json::json;

        fn find<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
            match value {
                Value::Object(map)
                    if map.get("id") == Some(&Value::from(id)) && map.contains_key("key") =>
                {
                    Some(value)
                }
                Value::Object(map) => map.values().find_map(|each| find(each, id)),
                Value::Array(items) => items.iter().find_map(|each| find(each, id)),
                _ => None,
            }
        }
        fn field(id: &str, name: &str) -> Value {
            json!({"componentVersion": "1.0.0", "events": {}, "id": id, "kind": "component",
                "props": {"field": name}, "slots": {}, "type": FIELD_KEY})
        }
        let conditional = json!([
            {"name": "ssn", "type": "string", "applicableWhen": "code = 'US'"},
            {"name": "legacy", "displayName": "Legacy", "type": "string", "applicableWhen": "code = 'US'"},
        ]);
        let drive = |file: &str, steps: usize, edit: &dyn Fn(&mut Value)| {
            let path = format!(
                "{}/../../../kn-protocol/ui/conformance/render/models/{file}",
                env!("CARGO_MANIFEST_DIR")
            );
            let mut fixture: Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("fixture"))
                    .expect("json");
            edit(&mut fixture);
            for step in fixture["steps"].as_array_mut().into_iter().flatten() {
                let Some(attributes) = step
                    .pointer_mut("/input/result/body/data/attributes")
                    .filter(|attributes| attributes.is_object())
                else {
                    continue;
                };
                if attributes["name"] == "items" {
                    attributes["formulaTimeZone"] = Value::from("UTC");
                    let fields = attributes["fields"].as_array_mut().expect("fields");
                    if !fields.iter().any(|each| each["name"] == "code") {
                        fields.push(json!({"name": "code", "type": "string"}));
                    }
                    fields.extend(conditional.as_array().into_iter().flatten().cloned());
                } else if attributes["code"].is_string() || attributes["name"] == "Alpha" {
                    attributes["legacy"] = Value::from("kept");
                    attributes["ssn"] = Value::Null;
                }
            }
            let now = fixture["context"]["now"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let mut core = crate::UiCore::new(
                &fixture["catalog"],
                fixture["manifest"].clone(),
                fixture["context"].clone(),
            );
            for step in fixture["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .take(steps)
            {
                core.handle(&step["input"], Some(&now));
            }
            core.tree("s1").expect("the session").clone()
        };

        let tree = drive("kn.record-detail.slots.json", 9, &|fixture| {
            let body = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
                ["nodes"][0]["slots"]["body"];
            let main = &mut body[0]["slots"]["children"];
            main.as_array_mut()
                .expect("children")
                .extend([field("f-ssn", "ssn"), field("f-legacy", "legacy")]);
            let only = json!({"componentVersion": "1.0.0", "events": {}, "id": "only",
                "kind": "component", "props": {"title": "Only"},
                "slots": {"children": [field("f-ssn-2", "ssn")]}, "type": SECTION_KEY});
            body.as_array_mut().expect("body").push(only);
        });
        let model = |id: &str| find(&tree, id).map(|node| node["model"].clone());
        assert_eq!(model("f-ssn"), Some(json!({"status": "hidden"})));
        let legacy = model("f-legacy").expect("f-legacy");
        assert_eq!(legacy["status"], "ready", "{legacy}");
        assert_eq!(legacy["value"]["text"], "kept", "{legacy}");
        assert_eq!(model("only").expect("only")["shows"], false);
        assert_eq!(model("main").expect("main")["shows"], true);

        // The generated body: every readable field but the blank one that does not apply.
        let tree = drive("kn.record-detail.json", 6, &|_| {});
        let detail = find(&tree, "detail").expect("the record page");
        let shown: Vec<&str> = detail["model"]["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|field| field["field"].as_str())
            .collect();
        assert!(shown.contains(&"legacy"), "{shown:?}");
        assert!(!shown.contains(&"ssn"), "{shown:?}");
    }

    // ---- kn-dev spec p8/15: the line grid ----

    fn grid_fixture(file: &str) -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{file}",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
    }

    /// The fixture's first `steps` inputs, each step's output in order; `read_only` opens the
    /// session read-only.
    fn grid_drive(fixture: &Value, steps: usize, read_only: bool) -> (crate::UiCore, Vec<Value>) {
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = crate::UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        let mut outputs = Vec::new();
        for step in fixture["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .take(steps)
        {
            let mut input = step["input"].clone();
            if read_only && input["kind"] == "open" {
                input["readOnly"] = Value::Bool(true);
            }
            outputs.push(core.handle(&input, Some(&now)).to_json());
        }
        (core, outputs)
    }

    fn grid_props(fixture: &mut Value) -> &mut Value {
        let nodes = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
            ["nodes"];
        &mut nodes[0]["slots"]["body"][0]["props"]
    }

    fn grid_model(core: &crate::UiCore, id: &str) -> Value {
        fn find<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
            match value {
                Value::Object(map)
                    if map.get("id") == Some(&Value::from(id)) && map.contains_key("key") =>
                {
                    Some(value)
                }
                Value::Object(map) => map.values().find_map(|each| find(each, id)),
                Value::Array(items) => items.iter().find_map(|each| find(each, id)),
                _ => None,
            }
        }
        let tree = core.tree("s1").expect("the session");
        find(tree, id)
            .map(|node| node["model"].clone())
            .expect("the node")
    }

    fn http_effects(output: &Value) -> Vec<Value> {
        output["effects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|effect| effect["kind"] == "http")
            .cloned()
            .collect()
    }

    fn event(core: &mut crate::UiCore, node: &str, name: &str, payload: Value) -> Value {
        let generation = core
            .tree("s1")
            .map(|tree| tree["generation"].clone())
            .unwrap_or(Value::from("2"));
        let input = serde_json::json!({"kind": "event", "session": "s1", "generation": generation,
            "node": node, "name": name, "payload": payload});
        core.handle(&input, Some("2026-03-31T12:00:00Z")).to_json()
    }

    /// Kn-dev spec p8/15 R5: levels read until `maxDepth` levels below the roots, then stop.
    #[test]
    fn descendants_stop_at_max_depth() {
        // maxDepth 3: the second level's last batch reads the third level; the third reads none.
        let fixture = grid_fixture("kn.related-list.nested.json");
        let (core, outputs) = grid_drive(&fixture, 13, false);
        assert_eq!(http_effects(&outputs[10]).len(), 2, "{}", outputs[10]);
        assert!(http_effects(&outputs[12]).is_empty(), "{}", outputs[12]);
        let rows = grid_model(&core, "tasks")["rows"].clone();
        let deepest = rows
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["depth"].as_u64())
            .max();
        assert_eq!(deepest, Some(3), "{rows}");
        // maxDepth 2: the second level reads nothing below it.
        let mut fixture = grid_fixture("kn.related-list.nested.json");
        grid_props(&mut fixture)["maxDepth"] = Value::from(2);
        let (core, outputs) = grid_drive(&fixture, 11, false);
        assert!(http_effects(&outputs[10]).is_empty(), "{}", outputs[10]);
        let rows = grid_model(&core, "tasks")["rows"].clone();
        let deepest = rows
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["depth"].as_u64())
            .max();
        assert_eq!(deepest, Some(2), "{rows}");
        assert!(
            rows.as_array()
                .into_iter()
                .flatten()
                .all(|row| row["actions"].get("addUnder").is_none()
                    || row["depth"].as_u64() < Some(2)),
            "{rows}"
        );
    }

    /// Kn-dev spec p8/15 R8: a column edits in place only with `edit`, the caller's edit
    /// permission and the field editable for the caller; never the list's own field or a
    /// system-maintained one.
    #[test]
    fn cell_editability() {
        let editable = |model: &Value| -> Vec<String> {
            model["columns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|column| column["editable"] == true)
                .filter_map(|column| column["field"].as_str().map(str::to_owned))
                .collect()
        };
        let fixture = grid_fixture("kn.related-list.edit.json");
        let (core, _) = grid_drive(&fixture, 8, false);
        assert_eq!(
            editable(&grid_model(&core, "lines")),
            ["name", "product", "quantity", "status"]
        );

        // Read-only for the caller, system-maintained, or the list's own field: not editable.
        let mut fixture = grid_fixture("kn.related-list.edit.json");
        fixture["manifest"]["principal"]["permissions"]["fieldPermissions"] =
            serde_json::json!({"quote-lines": {"quantity": "READ_ONLY"}});
        grid_props(&mut fixture)["columns"] =
            serde_json::json!(["name", "quantity", "updatedAt", "quote"]);
        let (mut core, _) = grid_drive(&fixture, 8, false);
        assert_eq!(editable(&grid_model(&core, "lines")), ["name"]);
        event(
            &mut core,
            "lines",
            "editCell",
            serde_json::json!({"key": "l1", "field": "name"}),
        );
        let cells = grid_model(&core, "lines")["rows"][0]["editing"]["cells"].clone();
        assert_eq!(
            cells
                .as_object()
                .map(|cells| cells.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["name".to_owned()]),
            "{cells}"
        );

        // Without `edit`, or without the edit permission: nothing edits, and a cell does not open.
        for edit in [
            |fixture: &mut Value| grid_props(fixture)["edit"] = Value::Bool(false),
            |fixture: &mut Value| {
                fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["quote-lines"]
                    ["canEdit"] = Value::Bool(false);
            },
        ] {
            let mut fixture = grid_fixture("kn.related-list.edit.json");
            edit(&mut fixture);
            let (mut core, _) = grid_drive(&fixture, 8, false);
            assert!(editable(&grid_model(&core, "lines")).is_empty());
            event(
                &mut core,
                "lines",
                "editCell",
                serde_json::json!({"key": "l1", "field": "name"}),
            );
            let row = grid_model(&core, "lines")["rows"][0].clone();
            assert!(row.get("editing").is_none(), "{row}");
        }
    }

    /// Kn-dev spec p8/15 R9: an open row's cells are `kn.record-form`'s controls of those fields.
    #[test]
    fn cell_control_is_the_forms() {
        let fixture = grid_fixture("kn.related-list.edit.json");
        let (core, _) = grid_drive(&fixture, 9, false);
        let cells = grid_model(&core, "lines")["rows"][0]["editing"]["cells"].clone();
        assert_eq!(
            cells["status"],
            serde_json::json!({"disabled": false, "error": null, "field": "status", "free": false, "help": null,
                "label": "status", "options": [{"disabled": false, "label": "Draft", "value": "draft"},
                {"disabled": false, "label": "Final", "value": "final"}], "renderer": "picklist",
                "required": false, "value": "draft"})
        );
        assert_eq!(
            cells["product"]["reference"],
            serde_json::json!({"collection": "products", "options": [], "placeholder": "Search products",
                "selectedLabel": "Anvil", "status": "idle"})
        );
        assert_eq!(cells["name"]["required"], true);
        assert_eq!(cells["quantity"]["renderer"], "number");
    }

    /// Kn-dev spec p8/15 R11: the row's field checks run before any write.
    #[test]
    fn row_checks_run_before_write() {
        let fixture = grid_fixture("kn.related-list.edit.json");
        let (core, outputs) = grid_drive(&fixture, 16, false);
        assert_eq!(fixture["steps"][15]["input"]["name"], "saveRow");
        assert!(http_effects(&outputs[15]).is_empty(), "{}", outputs[15]);
        let row = grid_model(&core, "lines")["rows"][1].clone();
        assert!(
            row["editing"]["cells"]["name"]["error"].is_string(),
            "{row}"
        );
    }

    /// Kn-dev spec p8/15 R16, R17: `add` only with `create`, the create permission and the list's
    /// field editable on create, and never in a read-only session.
    #[test]
    fn add_follows_permissions() {
        let offered = |edit: &dyn Fn(&mut Value), read_only: bool| {
            let mut fixture = grid_fixture("kn.related-list.edit.json");
            edit(&mut fixture);
            let (mut core, _) = grid_drive(&fixture, 8, read_only);
            let model = grid_model(&core, "lines");
            event(&mut core, "lines", "addRow", serde_json::json!({}));
            let drafted = grid_model(&core, "lines")["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|row| row["draft"] == true);
            assert_eq!(model.get("add").is_some(), drafted, "{model}");
            drafted
        };
        assert!(offered(&|_| {}, false));
        assert!(!offered(
            &|fixture| grid_props(fixture)["create"] = Value::Bool(false),
            false
        ));
        assert!(!offered(
            &|fixture| {
                fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["quote-lines"]
                    ["canCreate"] = Value::Bool(false);
            },
            false
        ));
        assert!(!offered(
            &|fixture| {
                fixture["manifest"]["principal"]["permissions"]["fieldPermissions"] =
                    serde_json::json!({"quote-lines": {"quote": "READ_ONLY"}});
            },
            false
        ));
        assert!(!offered(&|_| {}, true));
    }

    /// Kn-dev spec p8/15 R19: append, the midpoint per storage and the ends.
    #[test]
    fn positions() {
        use line_grid::Position;
        let read = |value: Value| Position::read(&value).expect("a position");
        let wire = |position: &Position, storage: &str| position.wire(storage);
        // Append: 1024 with no sibling, else the last plus 1024.
        assert_eq!(
            wire(&Position::after(None, "integer", 0), "integer"),
            Value::from(1024)
        );
        assert_eq!(
            wire(
                &Position::after(Some(&read(Value::from(2048))), "integer", 0),
                "integer"
            ),
            Value::from(3072)
        );
        assert_eq!(
            wire(
                &Position::after(Some(&read(Value::from(1.5))), "float", 0),
                "float"
            ),
            serde_json::json!(1025.5)
        );
        // Integer: the midpoint rounded down; no room between neighbours one apart.
        let between = |a: Value, b: Value, storage: &str, scale: u32| {
            Position::between(&read(a), &read(b), storage, scale).map(|p| p.wire(storage))
        };
        assert_eq!(
            between(Value::from(1024), Value::from(2048), "integer", 0),
            Some(Value::from(1536))
        );
        assert_eq!(
            between(Value::from(1), Value::from(4), "integer", 0),
            Some(Value::from(2))
        );
        assert_eq!(between(Value::from(1), Value::from(2), "integer", 0), None);
        // Decimal: the siblings' scale.
        assert_eq!(
            between(Value::from("1.00"), Value::from("1.10"), "decimal", 2),
            Some(serde_json::json!(1.05))
        );
        assert_eq!(
            between(Value::from("1.00"), Value::from("1.01"), "decimal", 2),
            None
        );
        // Float: as is, until it cannot split.
        assert_eq!(
            between(Value::from(1.0), Value::from(2.0), "float", 0),
            Some(serde_json::json!(1.5))
        );
        assert_eq!(
            between(
                Value::from(1.0),
                Value::from(1.0 + f64::EPSILON),
                "float",
                0
            ),
            None
        );
        // Before the first: the first minus 1024.
        assert_eq!(
            wire(
                &Position::before(&read(Value::from(1024)), "integer", 0),
                "integer"
            ),
            Value::from(0)
        );
        assert_eq!(
            line_grid::scale_of(
                "decimal",
                &[read(Value::from("1.5")), read(Value::from("2.25"))]
            ),
            2
        );
        assert_eq!(
            line_grid::scale_of("integer", &[read(Value::from("1.5"))]),
            0
        );
    }

    /// Kn-dev spec p8/15 R20: written one at a time, the renumbering keeps a valid order at
    /// every step (each written row after every unwritten one, in its new order) and ends in the
    /// new order.
    #[test]
    fn renumbering_keeps_order_at_every_step() {
        use line_grid::Position;
        for (storage, scale, values) in [
            (
                "integer",
                0,
                vec![
                    Value::from(1),
                    Value::from(2),
                    Value::from(3),
                    Value::from(4),
                ],
            ),
            (
                "decimal",
                2,
                vec![
                    Value::from("1.00"),
                    Value::from("1.01"),
                    Value::from("1.02"),
                    Value::from("1.03"),
                ],
            ),
            (
                "float",
                0,
                vec![
                    Value::from(1.0),
                    Value::from(1.0),
                    Value::from(2.0),
                    Value::from(3.0),
                ],
            ),
        ] {
            let keys = ["a", "b", "c", "d"];
            let mut current: Vec<(String, Position)> = keys
                .iter()
                .zip(&values)
                .map(|(key, value)| ((*key).to_owned(), Position::read(value).expect("position")))
                .collect();
            // d moves before b.
            let wanted = ["a", "d", "b", "c"];
            let order: Vec<(String, Option<Position>)> = wanted
                .iter()
                .map(|key| {
                    let position = current
                        .iter()
                        .find(|(each, _)| each == key)
                        .map(|(_, p)| p.clone());
                    ((*key).to_owned(), position)
                })
                .collect();
            let writes = line_grid::renumbering(&order, storage, scale);
            assert_eq!(writes.len(), 4, "{storage}: every sibling is written");
            let sorted = |current: &[(String, Position)]| -> Vec<String> {
                let mut rows = current.to_vec();
                rows.sort_by(|(a, pa), (b, pb)| {
                    if pa.gt(pb) {
                        std::cmp::Ordering::Greater
                    } else if pb.gt(pa) {
                        std::cmp::Ordering::Less
                    } else {
                        a.cmp(b)
                    }
                });
                rows.into_iter().map(|(key, _)| key).collect()
            };
            let mut written: Vec<String> = Vec::new();
            for (key, position) in writes {
                let slot = current
                    .iter_mut()
                    .find(|(each, _)| *each == key)
                    .expect("a sibling");
                slot.1 = Position::read(&position.wire(storage)).expect("stored");
                written.insert(0, key.clone());
                let now = sorted(&current);
                let tail: Vec<String> = now[now.len() - written.len()..].to_vec();
                assert_eq!(
                    tail, written,
                    "{storage}: the written rows sit last, in their new order: {now:?}"
                );
            }
            assert_eq!(sorted(&current), wanted, "{storage}");
        }
    }

    /// Kn-dev spec p8/15 R21: moves only when every root is on one page; otherwise the model says
    /// why and offers none, and a move event sends nothing.
    #[test]
    fn reorder_unavailable_past_one_page() {
        let fixture = grid_fixture("kn.related-list.edit.json");
        let (core, _) = grid_drive(&fixture, 8, false);
        assert_eq!(
            grid_model(&core, "lines")["reorder"],
            serde_json::json!({"available": true})
        );

        let mut fixture = grid_fixture("kn.related-list.edit.json");
        fixture["steps"][7]["input"]["result"]["body"]["meta"]["page"]["totalPages"] =
            Value::from(2);
        let (mut core, _) = grid_drive(&fixture, 8, false);
        let model = grid_model(&core, "lines");
        assert_eq!(model["reorder"]["available"], false, "{model}");
        assert!(model["reorder"]["reason"].is_string(), "{model}");
        for row in model["rows"].as_array().into_iter().flatten() {
            assert!(
                row["actions"].get("moveUp").is_none() && row["actions"].get("moveDown").is_none(),
                "{row}"
            );
        }
        let output = event(
            &mut core,
            "lines",
            "moveUp",
            serde_json::json!({"key": "l3"}),
        );
        assert!(http_effects(&output).is_empty(), "{output}");
        let output = event(
            &mut core,
            "lines",
            "move",
            serde_json::json!({"key": "l3", "before": "l1"}),
        );
        assert!(http_effects(&output).is_empty(), "{output}");
    }
}
