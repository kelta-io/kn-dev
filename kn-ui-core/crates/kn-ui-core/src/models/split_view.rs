//! `kn.split-view` 1.0.0 (kn-dev spec p2/45 R37–R40, p2/46 R48): a primary pane and a detail
//! pane that talk only through the view state entry `selectionState`. With nothing chosen the
//! detail slot is not projected, so nothing in it mounts or reads (R38). The model gives each
//! size class its layout (the renderer picks by its own width, p2/44 R2): compact shows one pane
//! (the detail once something is chosen, with Back), medium both at 0.4, expanded both at the
//! primary's ratio. The ratio is the user's choice in `ui.layout.split` under `<view>/<node>`,
//! else the `ratio` prop, else 0.35; the divider moves it 5 points of percent at a time between 20
//! and 60, and each move is kept and written by read-modify-write (`own_setting`, the newest 500
//! entries kept). Enter on the divider collapses and restores the primary (not stored).
//!
//! The model's `unsaved` is true when the detail holds input a change of selection would drop
//! (kn-dev spec p8/30 R14a), and `lastChosen` names the row last chosen, so a renderer can focus
//! it after Back (R17). `back` asks first then (p8/28's guard).
//!
//! Events: `back` (writes null), `divider {key}` (`ArrowLeft`, `ArrowRight`, `Home`, `End`,
//! `Enter`) and `resize {percent}` (a drag's end).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::io::{Io, Reply};
use crate::json::object;
use crate::models::own_setting::{self, Outcome};

pub(crate) const KEY: &str = "kn.split-view";
pub(crate) const LAYOUT_SPLIT: &str = "ui.layout.split";
const PREFIX: &str = "split";
const MAX_SPLITS: usize = 500;
const MIN_PERCENT: i64 = 20;
const MAX_PERCENT: i64 = 60;
const STEP_PERCENT: i64 = 5;
const MEDIUM_RATIO: f64 = 0.4;
const DEFAULT_RATIO: f64 = 0.35;

fn pref_key(controller: &Controller, node: &str) -> String {
    format!("{}/{node}", controller.view)
}

fn percent_of(ratio: f64) -> i64 {
    // A ratio is a share: its percent rounded to a whole point, within the divider's range.
    #[allow(clippy::cast_possible_truncation)]
    let percent = (ratio * 100.0).round() as i64;
    percent.clamp(MIN_PERCENT, MAX_PERCENT)
}

fn ratio_of(percent: i64) -> Value {
    // Two decimals from whole points: 35 → 0.35 exactly as JSON writes it.
    #[allow(clippy::cast_precision_loss)]
    let ratio = percent as f64 / 100.0;
    serde_json::Number::from_f64(ratio).map_or(Value::Null, Value::Number)
}

/// Whether the selection names something.
pub(crate) fn selected(controller: &Controller, props: &Map<String, Value>) -> bool {
    let Some(state) = props.get("selectionState").and_then(Value::as_str) else {
        return false;
    };
    match controller.state_value(state) {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

/// The primary's percent at expanded: the kept move, else the stored one, else the prop.
fn percent(controller: &Controller, env: &Env<'_>, node: &str, props: &Map<String, Value>) -> i64 {
    if let Some(kept) = controller.local(node, "percent").and_then(Value::as_i64) {
        return kept.clamp(MIN_PERCENT, MAX_PERCENT);
    }
    let stored = env
        .setting(LAYOUT_SPLIT)
        .and_then(|prefs| prefs.get(pref_key(controller, node)))
        .and_then(Value::as_f64);
    let ratio = stored
        .or_else(|| props.get("ratio").and_then(Value::as_f64))
        .unwrap_or(DEFAULT_RATIO);
    percent_of(ratio)
}

/// The divider's next percent after a key, or `None` for a key it ignores.
pub(crate) fn moved(percent: i64, key: &str) -> Option<i64> {
    let next = match key {
        "ArrowLeft" => percent - STEP_PERCENT,
        "ArrowRight" => percent + STEP_PERCENT,
        "Home" => MIN_PERCENT,
        "End" => MAX_PERCENT,
        _ => return None,
    };
    Some(next.clamp(MIN_PERCENT, MAX_PERCENT))
}

/// The stored value with `key` set to `ratio`, newest last, at most 500 entries.
pub(crate) fn with_split(stored: &Value, key: &str, ratio: &Value) -> Value {
    let mut entries: Vec<(String, Value)> = stored
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(each, value)| *each != key && value.is_number())
        .map(|(each, value)| (each.clone(), value.clone()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.push((key.to_owned(), ratio.clone()));
    let skip = entries.len().saturating_sub(MAX_SPLITS);
    Value::Object(entries.into_iter().skip(skip).collect())
}

/// `kn.split-view`'s model (`render-models/kn.split-view.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let resizable = props.get("resizable") != Some(&Value::Bool(false));
    let percent = percent(controller, env, node, props);
    let chosen = selected(controller, props);
    let mut model = object([
        ("selected", Value::Bool(chosen)),
        (
            "compact",
            object([(
                "pane",
                Value::from(if chosen { "detail" } else { "primary" }),
            )]),
        ),
        (
            "medium",
            object([
                ("ratio", ratio_of(percent_of(MEDIUM_RATIO))),
                ("resizable", Value::Bool(false)),
            ]),
        ),
        (
            "expanded",
            object([
                ("ratio", ratio_of(percent)),
                ("resizable", Value::Bool(resizable)),
            ]),
        ),
        ("percent", Value::from(percent)),
        ("min", Value::from(MIN_PERCENT)),
        ("max", Value::from(MAX_PERCENT)),
        (
            "collapsed",
            Value::Bool(controller.local(node, "collapsed") == Some(&Value::Bool(true))),
        ),
        (
            "unsaved",
            Value::Bool(controller.detail_unsaved(node, props)),
        ),
    ]);
    if let Some(last) = controller.local(node, "last").filter(|_| !chosen) {
        model["lastChosen"] = last.clone();
    }
    model
}

/// Runs in every reconcile: the row last chosen is kept for the focus after Back.
pub(crate) fn sync(controller: &mut Controller, io: &mut Io, node: &str) {
    let chosen = controller
        .block_props(node)
        .and_then(|props| props.get("selectionState"))
        .and_then(Value::as_str)
        .and_then(|state| controller.state_value(state))
        .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
        .cloned();
    if let Some(chosen) = chosen {
        controller.set_local(io, node, "last", chosen);
    }
}

fn store(controller: &mut Controller, io: &mut Io, node: &str, percent: i64) {
    controller.set_local(io, node, "percent", Value::from(percent));
    let busy = ["read", "reread", "create", "patch"]
        .iter()
        .any(|step| controller.block_busy(node, &format!("{PREFIX}:{step}")));
    if busy {
        // The write in flight sends the newest percent when it patches; one more follows it.
        controller.set_local(io, node, "again", Value::Bool(true));
        return;
    }
    // A failed write loses only the preference (ops/ui-portability R20).
    let _ = own_setting::start(controller, io, node, PREFIX, LAYOUT_SPLIT);
}

/// The split view's events; `true` when it took the event.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    match name {
        "back" => {
            if let Some(state) = props.get("selectionState").and_then(Value::as_str) {
                controller.back(io, env, node, state);
            }
        }
        "divider" => {
            let key = payload
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if key == "Enter" {
                let collapsed = controller.local(node, "collapsed") == Some(&Value::Bool(true));
                controller.set_local(io, node, "collapsed", Value::Bool(!collapsed));
                return true;
            }
            if props.get("resizable") == Some(&Value::Bool(false)) {
                return true;
            }
            let current = percent(controller, env, node, props);
            if let Some(next) = moved(current, key).filter(|next| *next != current) {
                store(controller, io, node, next);
            }
        }
        "resize" => {
            if props.get("resizable") == Some(&Value::Bool(false)) {
                return true;
            }
            let Some(asked) = payload.get("percent").and_then(Value::as_f64) else {
                return true;
            };
            #[allow(clippy::cast_possible_truncation)]
            let next = (asked.round() as i64).clamp(MIN_PERCENT, MAX_PERCENT);
            if next != percent(controller, env, node, props) {
                store(controller, io, node, next);
            }
        }
        _ => return false,
    }
    true
}

/// An answer of the setting's write.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if !own_setting::owns(PREFIX, step) {
        return;
    }
    let key = pref_key(controller, node);
    let ratio = ratio_of(
        controller
            .local(node, "percent")
            .and_then(Value::as_i64)
            .unwrap_or(35),
    );
    let update = move |stored: &Value| with_split(stored, &key, &ratio);
    let outcome = own_setting::answered(
        controller,
        io,
        node,
        PREFIX,
        LAYOUT_SPLIT,
        step,
        reply,
        &update,
    );
    if outcome != Outcome::Running && controller.local(node, "again") == Some(&Value::Bool(true)) {
        controller.set_local(io, node, "again", Value::Null);
        let _ = own_setting::start(controller, io, node, PREFIX, LAYOUT_SPLIT);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_divider_moves_by_five_points_within_its_range() {
        assert_eq!(moved(35, "ArrowLeft"), Some(30));
        assert_eq!(moved(35, "ArrowRight"), Some(40));
        assert_eq!(moved(20, "ArrowLeft"), Some(20));
        assert_eq!(moved(58, "ArrowRight"), Some(60));
        assert_eq!(moved(35, "Home"), Some(20));
        assert_eq!(moved(35, "End"), Some(60));
        assert_eq!(moved(35, "Tab"), None);
    }

    #[test]
    fn a_ratio_is_a_whole_percent_in_range() {
        assert_eq!(percent_of(0.35), 35);
        assert_eq!(percent_of(0.1), 20);
        assert_eq!(percent_of(0.9), 60);
        assert_eq!(ratio_of(35), json!(0.35));
        assert_eq!(ratio_of(40), json!(0.4));
    }

    #[test]
    fn splits_keep_the_newest_last() {
        let stored = json!({"v/b": 0.3, "v/a": 0.5, "v/bad": "x"});
        assert_eq!(
            with_split(&stored, "v/a", &json!(0.4)),
            json!({"v/b": 0.3, "v/a": 0.4})
        );
        let many: Map<String, Value> = (0..MAX_SPLITS)
            .map(|n| (format!("v/{n:04}"), json!(0.3)))
            .collect();
        let next = with_split(&Value::Object(many), "v/new", &json!(0.5));
        let entries = next.as_object().map(Map::len);
        assert_eq!(entries, Some(MAX_SPLITS));
        assert!(next.get("v/0000").is_none());
        assert_eq!(next["v/new"], json!(0.5));
    }
}
