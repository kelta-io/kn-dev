//! The layout and display controls of kn-dev spec p2/44: `kn.tabs` and `kn.tab` (R10–R14),
//! `kn.accordion` and `kn.accordion-item` (R15–R18), `kn.card` (R19, R20), `kn.alert` (R21–R24)
//! and `kn.progress` (R37–R39). The rules that decide data (the selected tab, the open items, the
//! progress fraction and tone) are pure functions here, checked on kn-protocol
//! `ui/conformance/{tabs,accordion,progress}/`. The projection mounts only the selected tab's
//! panel and the open items' children (R11, R16), so a hidden panel's reads never start.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, Resolved};
use crate::display::message;
use crate::format::{Locale, MISSING, format_value};
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::own_setting::{self, Outcome};
use kn_value_format::{Decimal, Rounding};

pub(crate) const TABS: &str = "kn.tabs";
pub(crate) const TAB: &str = "kn.tab";
pub(crate) const ACCORDION: &str = "kn.accordion";
pub(crate) const ACCORDION_ITEM: &str = "kn.accordion-item";
pub(crate) const ALERT: &str = "kn.alert";
pub(crate) const CARD: &str = "kn.card";
pub(crate) const STAT: &str = "kn.stat";
pub(crate) const PROGRESS: &str = "kn.progress";

const LAYOUT_COLLAPSED: &str = "ui.layout.collapsed";
const LAYOUT_DISMISSED: &str = "ui.layout.dismissed";
/// The newest entries a layout preference keeps (ops/ui-portability R20).
const MAX_ENTRIES: usize = 500;

// ---- tabs ----

/// R11: the state value when it names a visible tab, else `defaultTab` when visible, else the
/// first visible tab.
pub(crate) fn selected_tab(
    visible: &[&str],
    state: Option<&str>,
    default_tab: Option<&str>,
) -> Option<String> {
    state
        .filter(|key| visible.contains(key))
        .or_else(|| default_tab.filter(|key| visible.contains(key)))
        .or_else(|| visible.first().copied())
        .map(str::to_owned)
}

fn slot_children(controller: &Controller, node: &str, slot: &str) -> Vec<Value> {
    controller
        .node(node)
        .and_then(|definition| definition["slots"][slot].as_array())
        .cloned()
        .unwrap_or_default()
}

fn shows(controller: &Controller, env: &Env<'_>, child: &Value) -> bool {
    matches!(
        controller.visibility(child, env),
        Resolved::Value(Value::Bool(true))
    )
}

fn resolved_text(controller: &Controller, env: &Env<'_>, value: Option<&Value>) -> Value {
    match value.map(|value| controller.resolve(value, env)) {
        Some(Resolved::Value(Value::Null)) | None => Value::Null,
        Some(Resolved::Value(Value::String(text))) => Value::String(text),
        Some(Resolved::Value(other)) => Value::from(crate::fields::as_text(Some(&other))),
        Some(_) => Value::Null,
    }
}

/// The visible tabs of a `kn.tabs` node, in order: `{key, label, badge, icon, node}`.
fn visible_tabs(controller: &Controller, env: &Env<'_>, tabs: &str) -> Vec<Value> {
    slot_children(controller, tabs, "tabs")
        .iter()
        .filter(|child| str_of(child, "type") == Some(TAB) && shows(controller, env, child))
        .filter_map(|child| {
            let props = &child["props"];
            let key = str_of(props, "key")?;
            Some(object([
                ("key", Value::from(key)),
                ("label", resolved_text(controller, env, props.get("label"))),
                ("badge", resolved_text(controller, env, props.get("badge"))),
                ("icon", props.get("icon").cloned().unwrap_or(Value::Null)),
                ("node", child.get("id").cloned().unwrap_or(Value::Null)),
            ]))
        })
        .collect()
}

fn tabs_selected(controller: &Controller, env: &Env<'_>, tabs: &str) -> Option<String> {
    let definition = controller.node(tabs)?;
    let props = &definition["props"];
    let list = visible_tabs(controller, env, tabs);
    let keys: Vec<&str> = list.iter().filter_map(|tab| str_of(tab, "key")).collect();
    let state = str_of(props, "state")
        .and_then(|name| controller.state_value(name))
        .and_then(Value::as_str)
        .or_else(|| controller.local(tabs, "selected").and_then(Value::as_str));
    selected_tab(&keys, state, str_of(props, "defaultTab"))
}

/// Whether a `kn.tab`'s panel is mounted: it is its parent's selected tab.
pub(crate) fn tab_mounted(controller: &Controller, env: &Env<'_>, tab: &str) -> bool {
    let Some((parent, _)) = controller.parent_of(tab) else {
        return false;
    };
    let key = controller
        .node(tab)
        .and_then(|definition| str_of(&definition["props"], "key"));
    key.is_some() && tabs_selected(controller, env, parent).as_deref() == key
}

pub(crate) fn tabs_model(controller: &Controller, env: &Env<'_>, node: &str) -> Value {
    let selected = tabs_selected(controller, env, node);
    let tabs: Vec<Value> = visible_tabs(controller, env, node)
        .into_iter()
        .map(|mut tab| {
            let key = str_of(&tab, "key").map(str::to_owned);
            tab["selected"] = Value::Bool(key.is_some() && key == selected);
            tab
        })
        .collect();
    object([
        ("tabs", Value::Array(tabs)),
        ("selected", selected.map_or(Value::Null, Value::from)),
        (
            "selectLabel",
            Value::from(message(env, "blocks.tabs.section", &[])),
        ),
    ])
}

pub(crate) fn tab_model(controller: &Controller, env: &Env<'_>, node: &str) -> Value {
    object([("selected", Value::Bool(tab_mounted(controller, env, node)))])
}

fn tabs_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    payload: &Value,
) {
    let Some(key) = payload.get("key").and_then(Value::as_str) else {
        return;
    };
    let list = visible_tabs(controller, env, node);
    if !list.iter().any(|tab| str_of(tab, "key") == Some(key)) {
        return;
    }
    let value = Value::from(key);
    match props.get("state").and_then(Value::as_str) {
        Some(state) => {
            controller.write_state(io, state, value);
        }
        None => controller.set_local(io, node, "selected", value),
    }
    controller.dispatch(io, env, node, "change");
}

// ---- accordion ----

fn pref_key(controller: &Controller, accordion: &str, item: &str) -> String {
    format!("{}/{accordion}/{item}", controller.view)
}

/// One item as the open-state rule reads it.
pub(crate) struct Item<'a> {
    pub(crate) key: &'a str,
    pub(crate) default_open: bool,
    /// The stored preference: `Some(true)` when the user collapsed it.
    pub(crate) collapsed: Option<bool>,
}

/// R16: the open keys, from the kept choice, else the stored preference, else `defaultOpen`;
/// with `multiple: false`, at most the first open one.
pub(crate) fn open_items(
    items: &[Item<'_>],
    kept: Option<&[String]>,
    multiple: bool,
) -> Vec<String> {
    let open: Vec<String> = items
        .iter()
        .filter(|item| match kept {
            Some(kept) => kept.iter().any(|key| key == item.key),
            None => item
                .collapsed
                .map_or(item.default_open, |collapsed| !collapsed),
        })
        .map(|item| item.key.to_owned())
        .collect();
    if multiple {
        open
    } else {
        open.into_iter().take(1).collect()
    }
}

/// R16: the open keys after the user toggled `key`.
pub(crate) fn toggled(open: &[String], key: &str, multiple: bool) -> Vec<String> {
    if open.iter().any(|each| each == key) {
        open.iter().filter(|each| *each != key).cloned().collect()
    } else if multiple {
        let mut next = open.to_vec();
        next.push(key.to_owned());
        next
    } else {
        vec![key.to_owned()]
    }
}

fn accordion_open(controller: &Controller, env: &Env<'_>, node: &str) -> Vec<String> {
    let Some(definition) = controller.node(node) else {
        return Vec::new();
    };
    let props = &definition["props"];
    let persist = props.get("persist") == Some(&Value::Bool(true));
    let multiple = props.get("multiple") == Some(&Value::Bool(true));
    let stored = persist.then(|| env.setting(LAYOUT_COLLAPSED)).flatten();
    let children = slot_children(controller, node, "items");
    let keys: Vec<(String, bool)> = children
        .iter()
        .filter(|child| str_of(child, "type") == Some(ACCORDION_ITEM))
        .filter_map(|child| {
            let key = str_of(&child["props"], "key")?.to_owned();
            Some((key, child["props"]["defaultOpen"] == Value::Bool(true)))
        })
        .collect();
    let prefs: Vec<Option<bool>> = keys
        .iter()
        .map(|(key, _)| {
            stored
                .and_then(|prefs| prefs.get(pref_key(controller, node, key)))
                .and_then(Value::as_bool)
        })
        .collect();
    let items: Vec<Item<'_>> = keys
        .iter()
        .zip(prefs)
        .map(|((key, default_open), collapsed)| Item {
            key,
            default_open: *default_open,
            collapsed,
        })
        .collect();
    let kept: Option<Vec<String>> = controller
        .local(node, "open")
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    open_items(&items, kept.as_deref(), multiple)
}

/// Whether an `kn.accordion-item`'s children are mounted: its parent has it open.
pub(crate) fn item_open(controller: &Controller, env: &Env<'_>, item: &str) -> bool {
    let Some((parent, _)) = controller.parent_of(item) else {
        return false;
    };
    let Some(key) = controller
        .node(item)
        .and_then(|definition| str_of(&definition["props"], "key"))
    else {
        return false;
    };
    accordion_open(controller, env, parent)
        .iter()
        .any(|open| open == key)
}

pub(crate) fn accordion_model(controller: &Controller, env: &Env<'_>, node: &str) -> Value {
    let open = accordion_open(controller, env, node);
    let count = slot_children(controller, node, "items").len();
    object([
        (
            "open",
            Value::Array(open.into_iter().map(Value::from).collect()),
        ),
        // The pattern advises no region past six panels (R17).
        ("regions", Value::Bool(count <= 6)),
    ])
}

pub(crate) fn item_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Value {
    let level = props
        .get("headingLevel")
        .and_then(Value::as_u64)
        .filter(|level| (2..=6).contains(level))
        .unwrap_or(3);
    let regions = controller
        .parent_of(node)
        .is_none_or(|(parent, _)| slot_children(controller, parent, "items").len() <= 6);
    object([
        ("open", Value::Bool(item_open(controller, env, node))),
        ("headingLevel", Value::from(level)),
        ("region", Value::Bool(regions)),
    ])
}

/// A stored object with `entries` set, the newest `MAX_ENTRIES` kept; `keep` says which stored
/// values are well-formed.
fn with_entries(stored: &Value, entries: &[(String, Value)], keep: fn(&Value) -> bool) -> Value {
    let mut kept: Vec<(String, Value)> = stored
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, value)| keep(value) && !entries.iter().any(|(each, _)| each == *key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    // By key, named: a map's order depends on the build's serde_json features.
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    kept.extend(entries.iter().cloned());
    let skip = kept.len().saturating_sub(MAX_ENTRIES);
    Value::Object(kept.into_iter().skip(skip).collect())
}

fn item_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
) -> bool {
    if name != "toggle" {
        return false;
    }
    let Some((parent, _)) = controller
        .parent_of(node)
        .map(|(p, s)| (p.to_owned(), s.to_owned()))
    else {
        return true;
    };
    let Some(key) = controller
        .node(node)
        .and_then(|definition| str_of(&definition["props"], "key"))
        .map(str::to_owned)
    else {
        return true;
    };
    let props = controller
        .node(&parent)
        .map(|definition| definition["props"].clone())
        .unwrap_or(Value::Null);
    let multiple = props["multiple"] == Value::Bool(true);
    let open = accordion_open(controller, env, &parent);
    let next = toggled(&open, &key, multiple);
    controller.set_local(
        io,
        &parent,
        "open",
        Value::Array(next.into_iter().map(Value::from).collect()),
    );
    // A failed write loses only the preference (ops/ui-portability R20).
    if props["persist"] == Value::Bool(true)
        && !controller.block_busy(&parent, "open:read")
        && !controller.block_busy(&parent, "open:patch")
    {
        own_setting::start(controller, io, &parent, "open", LAYOUT_COLLAPSED);
    }
    true
}

fn accordion_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if !own_setting::owns("open", step) {
        return;
    }
    let open = accordion_open(controller, env, node);
    let entries: Vec<(String, Value)> = slot_children(controller, node, "items")
        .iter()
        .filter_map(|child| str_of(&child["props"], "key"))
        .map(|key| {
            (
                pref_key(controller, node, key),
                Value::Bool(!open.iter().any(|each| each == key)),
            )
        })
        .collect();
    let update = move |stored: &Value| with_entries(stored, &entries, Value::is_boolean);
    let _: Outcome = own_setting::answered(
        controller,
        io,
        node,
        "open",
        LAYOUT_COLLAPSED,
        step,
        reply,
        &update,
    );
}

// ---- alert ----

/// R22: `info` and `success` are a status, `warning` and `danger` an alert.
pub(crate) fn alert_role(tone: &str) -> &'static str {
    match tone {
        "warning" | "danger" => "alert",
        _ => "status",
    }
}

fn tone_of(props: &Map<String, Value>) -> &str {
    match props.get("tone").and_then(Value::as_str) {
        Some(tone @ ("success" | "warning" | "danger")) => tone,
        _ => "info",
    }
}

fn dismiss_key(controller: &Controller, node: &str) -> String {
    format!("{}/{node}", controller.view)
}

pub(crate) fn alert_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Value {
    let tone = tone_of(props);
    let stored = props.get("persistDismiss") == Some(&Value::Bool(true))
        && env
            .setting(LAYOUT_DISMISSED)
            .and_then(|prefs| prefs.get(dismiss_key(controller, node)))
            .is_some_and(Value::is_string);
    let state = props
        .get("dismissState")
        .and_then(Value::as_str)
        .and_then(|name| controller.state_value(name))
        == Some(&Value::Bool(true));
    let kept = controller.local(node, "dismissed") == Some(&Value::Bool(true));
    let dismissible = props.get("dismissible") == Some(&Value::Bool(true));
    object([
        ("tone", Value::from(tone)),
        ("role", Value::from(alert_role(tone))),
        (
            "toneLabel",
            Value::from(message(env, &format!("blocks.alert.tone.{tone}"), &[])),
        ),
        ("dismissible", Value::Bool(dismissible)),
        (
            "dismissLabel",
            Value::from(message(env, "blocks.alert.dismiss", &[])),
        ),
        // A preview shows a dismissed alert (R8).
        (
            "dismissed",
            Value::Bool(!controller.preview() && (kept || state || stored)),
        ),
    ])
}

fn alert_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    if name != "dismiss" {
        return false;
    }
    if props.get("dismissible") != Some(&Value::Bool(true)) {
        return true;
    }
    controller.set_local(io, node, "dismissed", Value::Bool(true));
    if let Some(state) = props.get("dismissState").and_then(Value::as_str) {
        controller.write_state(io, state, Value::Bool(true));
    }
    if props.get("persistDismiss") == Some(&Value::Bool(true))
        && !controller.block_busy(node, "dismiss:read")
        && !controller.block_busy(node, "dismiss:patch")
    {
        controller.set_local(io, node, "dismissedAt", Value::from(env.now));
        own_setting::start(controller, io, node, "dismiss", LAYOUT_DISMISSED);
    }
    controller.dispatch(io, env, node, "dismiss");
    true
}

fn alert_answered(controller: &mut Controller, io: &mut Io, node: &str, step: &str, reply: &Reply) {
    if !own_setting::owns("dismiss", step) {
        return;
    }
    let key = dismiss_key(controller, node);
    let at = controller
        .local(node, "dismissedAt")
        .cloned()
        .unwrap_or(Value::Null);
    let update = move |stored: &Value| dismissed_with(stored, &key, &at);
    let _: Outcome = own_setting::answered(
        controller,
        io,
        node,
        "dismiss",
        LAYOUT_DISMISSED,
        step,
        reply,
        &update,
    );
}

/// R23: the stored dismissals with `key` at `at`, the newest 500 by time.
pub(crate) fn dismissed_with(stored: &Value, key: &str, at: &Value) -> Value {
    let mut entries: Vec<(String, Value)> = stored
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(each, value)| *each != key && value.is_string())
        .map(|(each, value)| (each.clone(), value.clone()))
        .collect();
    entries.sort_by(|a, b| a.1.as_str().cmp(&b.1.as_str()).then(a.0.cmp(&b.0)));
    entries.push((key.to_owned(), at.clone()));
    let skip = entries.len().saturating_sub(MAX_ENTRIES);
    Value::Object(entries.into_iter().skip(skip).collect())
}

// ---- card ----

/// The one link of a block with `route` and `params`; null when the caller may not open it.
fn route_link(env: &Env<'_>, props: &Map<String, Value>) -> Value {
    let params = props
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    crate::models::record_list::link(env, props.get("route").and_then(Value::as_str), params)
}

pub(crate) fn card_model(env: &Env<'_>, props: &Map<String, Value>) -> Value {
    let level = props
        .get("headingLevel")
        .and_then(Value::as_u64)
        .filter(|level| (2..=6).contains(level))
        .unwrap_or(3);
    object([
        ("link", route_link(env, props)),
        ("headingLevel", Value::from(level)),
    ])
}

fn card_event(io: &mut Io, env: &Env<'_>, props: &Map<String, Value>, name: &str) -> bool {
    if name != "open" {
        return false;
    }
    if let Some(route) = props.get("route").and_then(Value::as_str) {
        let params = props
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        io.navigate(env.manifest, route, params, false);
    }
    true
}

// ---- progress ----

/// R38: the fraction of the range (clamped, 12 digits), its tone and its state.
pub(crate) fn progress_model(
    value: &Value,
    min: &Value,
    max: &Value,
    thresholds: Option<&Value>,
) -> Value {
    let invalid = || {
        object([
            ("state", Value::from("invalid")),
            ("fraction", Value::Null),
            ("tone", Value::from("neutral")),
        ])
    };
    let (Some(low), Some(high)) = (Decimal::from_json(min), Decimal::from_json(max)) else {
        return invalid();
    };
    if high <= low {
        return invalid();
    }
    if value.is_null() {
        return object([
            ("state", Value::from("indeterminate")),
            ("fraction", Value::Null),
            ("tone", Value::from("neutral")),
        ]);
    }
    let Some(current) = Decimal::from_json(value) else {
        return invalid();
    };
    let span = high.subtract(&low);
    let fraction = current
        .subtract(&low)
        .divide(&span, 12, Rounding::HalfEven)
        .unwrap_or_else(Decimal::zero);
    let one = Decimal::from_int(1);
    let fraction = if fraction.is_negative() {
        Decimal::zero()
    } else if fraction > one {
        one
    } else {
        fraction
    };
    let mut tone = "neutral".to_owned();
    for threshold in thresholds.and_then(Value::as_array).into_iter().flatten() {
        if let (Some(from), Some(name)) = (
            threshold.get("from").and_then(Decimal::from_json),
            str_of(threshold, "tone"),
        ) && from <= fraction
        {
            tone = name.to_owned();
        }
    }
    object([
        ("state", Value::from("determinate")),
        ("fraction", Value::from(fraction.text())),
        ("tone", Value::from(tone)),
    ])
}

/// The model with its texts: the shown value, the tone's words and the aria values (R39).
pub(crate) fn progress_view(
    props: &Map<String, Value>,
    env: &Env<'_>,
    time_zone: &str,
    locale: &dyn Locale,
) -> Value {
    let value = props.get("value").cloned().unwrap_or(Value::Null);
    let min = props.get("min").cloned().unwrap_or_else(|| Value::from(0));
    let max = props
        .get("max")
        .cloned()
        .unwrap_or_else(|| Value::from(100));
    let mut model = progress_model(&value, &min, &max, props.get("thresholds"));
    let text = match model["state"].as_str() {
        Some("determinate") => match props.get("format") {
            Some(format) => format_value(&value, Some(format), time_zone, locale),
            None => format_value(
                &Value::from(
                    Decimal::parse(model["fraction"].as_str().unwrap_or("0"))
                        .map_or_else(|| "0".to_owned(), |fraction| fraction.text()),
                ),
                Some(&object([
                    ("kind", Value::from("percent")),
                    ("digits", Value::from(0)),
                ])),
                time_zone,
                locale,
            ),
        },
        Some("invalid") => MISSING.to_owned(),
        _ => String::new(),
    };
    let tone = model["tone"].as_str().unwrap_or("neutral").to_owned();
    model["valueText"] = Value::from(text);
    model["toneText"] = if matches!(tone.as_str(), "warning" | "danger") {
        Value::from(message(env, &format!("blocks.progress.tone.{tone}"), &[]))
    } else {
        Value::Null
    };
    model["invalidText"] = if model["state"] == "invalid" {
        Value::from(message(env, "blocks.progress.notANumber", &[]))
    } else {
        Value::Null
    };
    model["min"] = min;
    model["max"] = max;
    model["value"] = if model["state"] == "determinate" {
        value
    } else {
        Value::Null
    };
    model
}

// ---- dispatch ----

/// The model of one of this module's keys, if `key` is one.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Option<Value> {
    Some(match key {
        TABS => tabs_model(controller, env, node),
        TAB => tab_model(controller, env, node),
        ACCORDION => accordion_model(controller, env, node),
        ACCORDION_ITEM => item_model(controller, env, node, props),
        ALERT => alert_model(controller, env, node, props),
        CARD => card_model(env, props),
        // Kn-dev spec p8/36 R36: a stat with a route links as a card does; the rest of its model
        // is `models/stat.rs`.
        STAT if props.contains_key("route") => object([("link", route_link(env, props))]),
        PROGRESS => progress_view(props, env, env.time_zone, env.locale),
        _ => return None,
    })
}

/// An event of one of this module's keys; `true` when taken.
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
    match key {
        TABS if name == "select" => {
            tabs_event(controller, io, env, node, props, payload);
            true
        }
        ACCORDION_ITEM => item_event(controller, io, env, node, name),
        ALERT => alert_event(controller, io, env, node, props, name),
        CARD | STAT => card_event(io, env, props, name),
        _ => false,
    }
}

/// An answer of one of this module's keys.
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
        ACCORDION => accordion_answered(controller, io, env, node, step, reply),
        ALERT => alert_answered(controller, io, node, step, reply),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::models::tests::vectors;

    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn tabs_vectors() {
        for case in vectors("tabs/selection.json") {
            let visible = strings(&case["visible"]);
            let visible: Vec<&str> = visible.iter().map(String::as_str).collect();
            let got = selected_tab(
                &visible,
                case["state"].as_str(),
                case["defaultTab"].as_str(),
            );
            assert_eq!(
                got.map_or(Value::Null, Value::from),
                case["expect"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn accordion_vectors() {
        for case in vectors("accordion/open.json") {
            let rows: Vec<(String, bool, Option<bool>)> = case["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    (
                        item["key"].as_str().unwrap_or_default().to_owned(),
                        item["defaultOpen"] == Value::Bool(true),
                        item["collapsed"].as_bool(),
                    )
                })
                .collect();
            let items: Vec<Item<'_>> = rows
                .iter()
                .map(|(key, default_open, collapsed)| Item {
                    key,
                    default_open: *default_open,
                    collapsed: *collapsed,
                })
                .collect();
            let kept = case.get("kept").map(strings);
            let open = open_items(&items, kept.as_deref(), case["multiple"] == true);
            assert_eq!(open, strings(&case["expect"]), "{}", case["name"]);
            if let Some(toggle) = case["toggle"].as_str() {
                let next = toggled(&open, toggle, case["multiple"] == true);
                assert_eq!(next, strings(&case["afterToggle"]), "{}", case["name"]);
            }
        }
    }

    #[test]
    fn progress_vectors() {
        for case in vectors("progress/model.json") {
            let got = progress_model(
                &case["value"],
                &case["min"],
                &case["max"],
                case.get("thresholds"),
            );
            assert_eq!(got, case["expect"], "{}", case["name"]);
        }
    }

    #[test]
    fn alert_roles() {
        assert_eq!(alert_role("info"), "status");
        assert_eq!(alert_role("success"), "status");
        assert_eq!(alert_role("warning"), "alert");
        assert_eq!(alert_role("danger"), "alert");
    }

    #[test]
    fn dismissals_keep_the_newest() {
        let stored =
            json!({"v/a": "2026-01-02T00:00:00Z", "v/b": "2026-01-01T00:00:00Z", "v/c": 3});
        let next = dismissed_with(&stored, "v/d", &json!("2026-01-03T00:00:00Z"));
        let keys: Vec<&String> = next
            .as_object()
            .map(|map| map.keys().collect())
            .unwrap_or_default();
        assert_eq!(keys.len(), 3);
        assert!(next.get("v/c").is_none());
        assert_eq!(next["v/d"], "2026-01-03T00:00:00Z");
    }

    #[test]
    fn collapsed_entries_replace_their_keys() {
        let stored = json!({"v/x/one": false, "v/x/two": "bad"});
        let next = with_entries(
            &stored,
            &[
                ("v/x/one".to_owned(), json!(true)),
                ("v/x/two".to_owned(), json!(false)),
            ],
            Value::is_boolean,
        );
        assert_eq!(next, json!({"v/x/one": true, "v/x/two": false}));
    }
}
