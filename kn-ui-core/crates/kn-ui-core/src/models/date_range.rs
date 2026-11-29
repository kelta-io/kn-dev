//! `kn.date-range-input`'s model and events (kn-dev spec p2/43 R27–R32, p2/46 R25): the presets it
//! offers with their text, which one is chosen, the custom range's editor texts and its problem.
//! The choice, the hand-set range's check and refresh are the core's; the renderer only draws.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::daterange::{
    Choice, Clock, bound_of, input_text, preset, range_entries, range_entry_names, start_preset,
};
use crate::io::Io;
use crate::json::object;

/// The presets a node offers when it names none (`DateRangeInput.tsx` `DEFAULT_KEYS`).
const DEFAULT_KEYS: [&str; 4] = ["24h", "7d", "30d", "90d"];
const CUSTOM: &str = "custom";
/// The problem of a hand-set range whose `from` is not before its `to` (R32).
const ORDER_PROBLEM: &str = "blocks.dateRange.order";

fn offered(props: &Map<String, Value>) -> Vec<&'static Value> {
    match props.get("presets").and_then(Value::as_array) {
        Some(keys) => keys
            .iter()
            .filter_map(Value::as_str)
            .filter_map(preset)
            .collect(),
        None => DEFAULT_KEYS.iter().filter_map(|key| preset(key)).collect(),
    }
}

fn date(props: &Map<String, Value>) -> bool {
    props.get("granularity").and_then(Value::as_str) == Some("date")
}

fn text<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    props.get(name).and_then(Value::as_str)
}

/// The chosen key: the preset entry's value, else the node's last choice, else its start preset.
fn selected(controller: &Controller, node: &str, props: &Map<String, Value>) -> Option<String> {
    if let Some(Value::String(key)) =
        text(props, "presetState").and_then(|name| controller.state_value(name))
    {
        return Some(key.clone());
    }
    if let Some(Value::String(key)) = controller.local(node, "chosen") {
        return Some(key.clone());
    }
    start_preset(props)
        .and_then(|preset| preset.get("key"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The model (`render-models/kn.date-range-input.v1`).
pub(crate) fn date_range_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let chosen = selected(controller, node, props);
    let presets: Vec<Value> = offered(props)
        .into_iter()
        .map(|preset| {
            let key = preset.get("key").cloned().unwrap_or(Value::Null);
            // A preset's label is the view's data copy; without it the renderer's
            // `blocks.dateRange.presetKey` names the key.
            let label = preset
                .get("label")
                .and_then(Value::as_str)
                .and_then(|label| env.message(label, &Map::new()))
                .map_or(Value::Null, Value::from);
            let selected = key.as_str().is_some() && key.as_str() == chosen.as_deref();
            object([
                ("key", key),
                ("text", label),
                ("selected", Value::Bool(selected)),
            ])
        })
        .collect();
    let inline = props
        .get("inlinePresets")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .min(presets.len() as u64);
    let bound = |name: &str| {
        let value = text(props, name).and_then(|state| controller.state_value(state));
        Value::from(input_text(
            value.and_then(Value::as_str),
            date(props),
            env.time_zone,
        ))
    };
    object([
        ("presets", Value::Array(presets)),
        ("inline", Value::from(inline)),
        ("selected", chosen.map_or(Value::Null, Value::from)),
        (
            "custom",
            Value::Bool(props.get("custom") != Some(&Value::Bool(false))),
        ),
        (
            "granularity",
            Value::from(if date(props) { "date" } else { "datetime" }),
        ),
        ("from", bound("fromState")),
        ("to", bound("toState")),
        (
            "problem",
            controller
                .local(node, "problem")
                .cloned()
                .unwrap_or(Value::Null),
        ),
    ])
}

/// The node's events: `choose {preset}`, `applyCustom {from, to}` (the editor's texts) and
/// `refresh`. `true` when the event was one of them.
pub(crate) fn date_range_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let clock = Clock {
        now: env.now,
        time_zone: env.time_zone,
        week_start: env.week_start,
    };
    match name {
        "choose" => {
            let wanted = payload.get("preset").and_then(Value::as_str);
            let Some(chosen) = offered(props)
                .into_iter()
                .find(|preset| preset.get("key").and_then(Value::as_str) == wanted)
            else {
                return true;
            };
            if let Some(entries) = range_entries(props, &Choice::Preset(chosen), &clock)
                && controller.write_all(io, &entries)
            {
                let key = chosen.get("key").cloned().unwrap_or(Value::Null);
                controller.set_local(io, node, "chosen", key);
                controller.set_local(io, node, "problem", Value::Null);
            }
            true
        }
        "applyCustom" => {
            if props.get("custom") == Some(&Value::Bool(false)) {
                return true;
            }
            let read = |member: &str| {
                payload
                    .get(member)
                    .and_then(Value::as_str)
                    .and_then(|text| bound_of(text, date(props), env.time_zone))
            };
            let entries = match (read("from"), read("to")) {
                (Some(from), Some(to)) => range_entries(
                    props,
                    &Choice::Custom {
                        from: &from,
                        to: &to,
                    },
                    &clock,
                ),
                _ => None,
            };
            // A range whose from is not before its to writes nothing (R32).
            match entries {
                Some(entries) if controller.write_all(io, &entries) => {
                    controller.set_local(io, node, "chosen", Value::from(CUSTOM));
                    controller.set_local(io, node, "problem", Value::Null);
                }
                _ => controller.set_local(io, node, "problem", Value::from(ORDER_PROBLEM)),
            }
            true
        }
        "refresh" => {
            if let Some(chosen) = selected(controller, node, props)
                .as_deref()
                .and_then(preset)
                && let Some(entries) = range_entries(props, &Choice::Preset(chosen), &clock)
            {
                controller.write_all(io, &entries);
            }
            controller.refresh_state(io, &range_entry_names(props));
            true
        }
        _ => false,
    }
}
