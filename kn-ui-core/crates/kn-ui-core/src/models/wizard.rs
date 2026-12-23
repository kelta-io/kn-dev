//! `kn.wizard` 2.0.0 and `kn.wizard-step` 2.0.0, the runtime wizard (kn-dev spec p2/45 R32–R36,
//! p2/46 R48). `wizard_state` is the pure step model (vectors: kn-protocol
//! `ui/conformance/wizard/state.json`). The rest is the wizard's flow in the core:
//!
//! - Only the current step is projected (`shown_step`), so only its children mount; the other
//!   steps' inputs keep their values in view state or the enclosing form's draft.
//! - `next` checks the current step: every required view input in it (`required` and a `state`
//!   entry) has a value, every field control in it (a node with a `field` prop inside a
//!   `kn.record-form`) passes the form's checks for that field (`record_form::check_fields`:
//!   `required`, the client checks and the client rules of that field), and the step's `valid`
//!   binding, when given, is `true`. A failure keeps the step and focuses the first invalid input
//!   (the `focus` effect). `back` never checks.
//! - `submit` on the last step checks it, then runs the node's `submit` actions in order; while
//!   they run the node is busy. When the run ends (`finished`), success runs `done`; a refused
//!   `submitForm` returns to the first step that holds a field with an error, and focuses it.
//!
//! Kept per node: `step` (the current step's key), `invalid` (the node ids of failed view inputs
//! and steps), `message` (`incomplete` or `invalid`), `refused` (a refused submit moved back).

use serde_json::Value;

use crate::controller::{Controller, Env, Resolved};
use crate::io::Io;
use crate::json::{object, str_of};
use crate::models::draft_grid;
use crate::models::record_form;
use crate::models::record_page::RELATED_KEY;

pub(crate) const KEY: &str = "kn.wizard";
pub(crate) const STEP_KEY: &str = "kn.wizard-step";

/// What the step model derives.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WizardState {
    /// The current step among the visible ones (0-based).
    pub(crate) index: usize,
    /// The visible steps.
    pub(crate) count: usize,
    /// The current step's key; `None` with no visible step.
    pub(crate) key: Option<String>,
    pub(crate) previous: Option<String>,
    pub(crate) next: Option<String>,
    /// Not the last step, and the current step's checks pass.
    pub(crate) can_next: bool,
    /// The last step, and its checks pass.
    pub(crate) can_submit: bool,
    /// The current step's first invalid input.
    pub(crate) first_invalid: Option<String>,
}

/// `wizardState(steps, visible, current, checks)`: `steps` are the step keys in slot order,
/// `visible` whether each shows, `current` the kept key (a hidden one falls back to the nearest
/// visible step before it, else after it; an unknown or missing one to the first), and `checks`
/// the invalid inputs of each step, in order.
pub(crate) fn wizard_state(
    steps: &[String],
    visible: &[bool],
    current: Option<&str>,
    checks: &[Vec<String>],
) -> WizardState {
    let shown: Vec<usize> = (0..steps.len())
        .filter(|at| visible.get(*at).copied().unwrap_or(false))
        .collect();
    let wanted = current.and_then(|key| steps.iter().position(|step| step == key));
    let at = match wanted {
        Some(wanted) => shown
            .iter()
            .rposition(|step| *step <= wanted)
            .or_else(|| (!shown.is_empty()).then_some(0)),
        None => (!shown.is_empty()).then_some(0),
    };
    let Some(index) = at else {
        return WizardState {
            index: 0,
            count: 0,
            key: None,
            previous: None,
            next: None,
            can_next: false,
            can_submit: false,
            first_invalid: None,
        };
    };
    let step = shown[index];
    let invalid = checks.get(step).map_or(&[][..], Vec::as_slice);
    let last = index + 1 == shown.len();
    WizardState {
        index,
        count: shown.len(),
        key: Some(steps[step].clone()),
        previous: index
            .checked_sub(1)
            .and_then(|before| shown.get(before))
            .map(|before| steps[*before].clone()),
        next: shown.get(index + 1).map(|after| steps[*after].clone()),
        can_next: !last && invalid.is_empty(),
        can_submit: last && invalid.is_empty(),
        first_invalid: invalid.first().cloned(),
    }
}

fn steps_of(node: &Value) -> Vec<&Value> {
    node["slots"]["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|step| str_of(step, "type") == Some(STEP_KEY))
        .collect()
}

fn step_key(step: &Value) -> String {
    str_of(&step["props"], "key")
        .or_else(|| str_of(step, "id"))
        .unwrap_or_default()
        .to_owned()
}

fn shows(controller: &Controller, env: &Env<'_>, node: &Value) -> bool {
    matches!(
        controller.visibility(node, env),
        Resolved::Value(Value::Bool(true))
    )
}

/// The wizard's steps and where it stands, with no checks run.
fn current(controller: &Controller, env: &Env<'_>, node: &str) -> (Vec<Value>, WizardState) {
    let definition = controller.node(node).cloned().unwrap_or(Value::Null);
    let steps: Vec<Value> = steps_of(&definition).into_iter().cloned().collect();
    let keys: Vec<String> = steps.iter().map(step_key).collect();
    let visible: Vec<bool> = steps
        .iter()
        .map(|step| shows(controller, env, step))
        .collect();
    let kept = controller.local(node, "step").and_then(Value::as_str);
    let state = wizard_state(&keys, &visible, kept, &[]);
    (steps, state)
}

fn step_named<'a>(steps: &'a [Value], key: Option<&str>) -> Option<&'a Value> {
    let key = key?;
    steps.iter().find(|step| step_key(step) == key)
}

/// The node id of the step the projection shows (the others are not mounted).
pub(crate) fn shown_step(controller: &Controller, env: &Env<'_>, node: &str) -> Option<String> {
    let (steps, state) = current(controller, env, node);
    step_named(&steps, state.key.as_deref())
        .and_then(|step| str_of(step, "id"))
        .map(str::to_owned)
}

/// The component nodes under `node`'s slots that show, depth first, in slot order.
fn descendants<'a>(
    controller: &Controller,
    env: &Env<'_>,
    node: &'a Value,
    out: &mut Vec<&'a Value>,
) {
    for (_, children) in node["slots"].as_object().into_iter().flatten() {
        for child in children.as_array().into_iter().flatten() {
            if str_of(child, "kind") != Some("component") || !shows(controller, env, child) {
                continue;
            }
            out.push(child);
            descendants(controller, env, child, out);
        }
    }
}

fn is_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

/// One failed check of a step.
#[derive(Debug, Clone, PartialEq)]
enum Invalid {
    /// A field control of a form: focus goes to the form's field.
    Field { form: String, field: String },
    /// A view input (`required` with a `state` entry) or the step's own `valid`.
    Node(String),
    /// A draft grid's line or `minRows` (kn-dev spec p8/32 R20).
    Line {
        form: String,
        at: draft_grid::Invalid,
    },
}

/// The draft grids among `nodes`, as `(form, list)`.
fn grids(controller: &Controller, nodes: &[&Value]) -> Vec<(String, String)> {
    nodes
        .iter()
        .filter(|node| str_of(node, "type") == Some(RELATED_KEY))
        .filter_map(|node| {
            let list = str_of(node, "id")?;
            Some((draft_grid::form_of(controller, list)?, list.to_owned()))
        })
        .collect()
}

/// The checks of one step (R33), in its nodes' order; `None` while a form it holds cannot check.
fn check_step(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    step: &Value,
) -> Option<Vec<Invalid>> {
    let mut nodes = Vec::new();
    descendants(controller, env, step, &mut nodes);
    // Field controls, by their form, in node order.
    let mut fields: Vec<(String, String, String)> = Vec::new();
    let mut inputs: Vec<(String, Option<String>)> = Vec::new();
    for node in &nodes {
        let id = str_of(node, "id").unwrap_or_default().to_owned();
        let props = &node["props"];
        if let Some(field) = str_of(props, "field")
            && let Some(form) = controller.ancestor(&id, &[record_form::KEY])
        {
            fields.push((id.clone(), form, field.to_owned()));
            inputs.push((id, None));
        } else if props["required"] == Value::Bool(true)
            && let Some(state) = str_of(props, "state")
        {
            let missing = is_empty(controller.state_value(state));
            inputs.push((id.clone(), missing.then(|| id.clone())));
        }
    }
    let mut forms: Vec<String> = Vec::new();
    for (_, form, _) in &fields {
        if !forms.contains(form) {
            forms.push(form.clone());
        }
    }
    let mut failed: Vec<(String, String)> = Vec::new();
    for form in forms {
        let names: Vec<String> = fields
            .iter()
            .filter(|(_, owner, _)| *owner == form)
            .map(|(_, _, field)| field.clone())
            .collect();
        for name in record_form::check_fields(controller, io, env, &form, &names)? {
            failed.push((form.clone(), name));
        }
    }
    let mut out = Vec::new();
    for (id, missing) in inputs {
        if let Some((_, form, field)) = fields.iter().find(|(node, _, _)| *node == id) {
            if failed.iter().any(|(f, name)| f == form && name == field) {
                out.push(Invalid::Field {
                    form: form.clone(),
                    field: field.clone(),
                });
            }
        } else if let Some(id) = missing {
            out.push(Invalid::Node(id));
        }
    }
    for (form, list) in grids(controller, &nodes) {
        let checked = draft_grid::check_one(controller, io, env, &form, &list);
        if checked.waiting {
            return None;
        }
        if let Some(at) = checked.invalid {
            out.push(Invalid::Line { form, at });
        }
    }
    if let Some(valid) = step["props"].get("valid")
        && !matches!(
            controller.resolve(valid, env),
            Resolved::Value(Value::Bool(true))
        )
    {
        out.push(Invalid::Node(
            str_of(step, "id").unwrap_or_default().to_owned(),
        ));
    }
    Some(out)
}

fn focus(controller: &mut Controller, io: &mut Io, env: &Env<'_>, invalid: &Invalid) {
    let effect = match invalid {
        Invalid::Line { form, at } => {
            draft_grid::focus(controller, io, env, form, at);
            return;
        }
        Invalid::Field { form, field } => object([
            ("kind", Value::from("focus")),
            ("node", Value::from(form.as_str())),
            ("field", Value::from(field.as_str())),
        ]),
        Invalid::Node(node) => object([
            ("kind", Value::from("focus")),
            ("node", Value::from(node.as_str())),
        ]),
    };
    io.push(effect);
}

fn clear(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.set_local(io, node, "invalid", Value::Null);
    controller.set_local(io, node, "message", Value::Null);
    controller.set_local(io, node, "refused", Value::Null);
}

/// Runs the current step's checks; `true` when they all pass. A failure is kept and focused.
fn passes(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &Value,
) -> bool {
    let Some(invalid) = check_step(controller, io, env, step) else {
        return false;
    };
    if invalid.is_empty() {
        clear(controller, io, node);
        return true;
    }
    let nodes: Vec<Value> = invalid
        .iter()
        .filter_map(|each| match each {
            Invalid::Node(id) => Some(Value::from(id.as_str())),
            Invalid::Field { .. } | Invalid::Line { .. } => None,
        })
        .collect();
    let step_id = str_of(step, "id").unwrap_or_default();
    let only_valid = invalid.len() == 1 && invalid[0] == Invalid::Node(step_id.to_owned());
    controller.set_local(io, node, "invalid", Value::Array(nodes));
    controller.set_local(
        io,
        node,
        "message",
        Value::from(if only_valid { "invalid" } else { "incomplete" }),
    );
    if let Some(first) = invalid
        .iter()
        .find(|each| !matches!(each, Invalid::Node(id) if id == step_id))
    {
        focus(controller, io, env, first);
    }
    false
}

/// The wizard's events: `next`, `back` and `submit`; `true` when it took the event.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
) -> bool {
    if !matches!(name, "next" | "back" | "submit") {
        return false;
    }
    // R34: the steps are locked while the submit's actions run.
    if controller.is_pending(node, "submit") {
        return true;
    }
    let (steps, state) = current(controller, env, node);
    let Some(step) = step_named(&steps, state.key.as_deref()).cloned() else {
        return true;
    };
    match name {
        "back" => {
            if let Some(previous) = state.previous {
                clear(controller, io, node);
                controller.set_local(io, node, "step", Value::from(previous));
            }
        }
        "next" => {
            if let Some(next) = state.next
                && passes(controller, io, env, node, &step)
            {
                controller.set_local(io, node, "step", Value::from(next));
            }
        }
        _ => {
            if state.next.is_none() && passes(controller, io, env, node, &step) {
                controller.dispatch(io, env, node, "submit");
            }
        }
    }
    true
}

/// Whether a `kn.wizard` is placed anywhere under `node` (a form it is over).
pub(crate) fn holds_wizard(node: Option<&Value>) -> bool {
    fn walk(node: &Value, depth: usize) -> bool {
        depth < crate::check::MAX_WALK_DEPTH
            && node["slots"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(_, children)| {
                    children
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|child| str_of(child, "type") == Some(KEY) || walk(child, depth + 1))
                })
    }
    node.is_some_and(|node| walk(node, 0))
}

/// The fields each step's controls show, by step key in slot order.
fn step_fields(
    controller: &Controller,
    env: &Env<'_>,
    steps: &[Value],
) -> Vec<(String, Vec<(String, String)>)> {
    steps
        .iter()
        .filter(|step| shows(controller, env, step))
        .map(|step| {
            let mut nodes = Vec::new();
            descendants(controller, env, step, &mut nodes);
            let fields = nodes
                .iter()
                .filter_map(|node| {
                    let field = str_of(&node["props"], "field")?;
                    let form = controller.ancestor(str_of(node, "id")?, &[record_form::KEY])?;
                    Some((form, field.to_owned()))
                })
                .collect();
            (step_key(step), fields)
        })
        .collect()
}

/// The first step holding a field with an error, and that field, by step key.
pub(crate) fn first_with_error(
    steps: &[(String, Vec<(String, String)>)],
    has_error: impl Fn(&str, &str) -> bool,
) -> Option<(String, String, String)> {
    steps.iter().find_map(|(key, fields)| {
        fields
            .iter()
            .find(|(form, field)| has_error(form, field))
            .map(|(form, field)| (key.clone(), form.clone(), field.clone()))
    })
}

/// An action run of the wizard ended (R34): `submit` that succeeded runs `done`; one that a
/// form refused returns to the first step holding an error and focuses it.
pub(crate) fn finished(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    event: &str,
    ok: bool,
) {
    if event != "submit" {
        return;
    }
    if ok {
        let wired = controller
            .node(node)
            .and_then(|definition| definition["events"].get("done"))
            .is_some();
        if wired {
            controller.dispatch(io, env, node, "done");
        }
        return;
    }
    let (steps, _) = current(controller, env, node);
    let fields = step_fields(controller, env, &steps);
    let found = first_with_error(&fields, |form, field| {
        controller
            .local(form, "errors")
            .and_then(|errors| errors.get(field))
            .is_some()
    })
    .map(|(key, form, field)| (key, Invalid::Field { form, field }));
    // The first step with an error, a parent field's or a line's (kn-dev spec p8/32 R20).
    let line = steps
        .iter()
        .filter(|step| shows(controller, env, step))
        .find_map(|step| {
            let mut nodes = Vec::new();
            descendants(controller, env, step, &mut nodes);
            grids(controller, &nodes)
                .into_iter()
                .find_map(|(form, list)| {
                    let at = draft_grid::error_of_grid(controller, &form, &list)?;
                    Some((step_key(step), Invalid::Line { form, at }))
                })
        });
    let place = |key: &str| fields.iter().position(|(step, _)| step == key);
    let found = match (found, line) {
        (Some(field), Some(line)) if place(&line.0) < place(&field.0) => Some(line),
        (field, line) => field.or(line),
    };
    if let Some((key, invalid)) = found {
        controller.set_local(io, node, "step", Value::from(key));
        controller.set_local(io, node, "refused", Value::Bool(true));
        controller.set_local(io, node, "message", Value::from("incomplete"));
        focus(controller, io, env, &invalid);
    }
}

/// `kn.wizard`'s model (`render-models/kn.wizard.v1`).
pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let (steps, state) = current(controller, env, node);
    let shown: Vec<Value> = steps
        .iter()
        .filter(|step| shows(controller, env, step))
        .enumerate()
        .map(|(at, step)| {
            let title = match step["props"]
                .get("title")
                .map(|t| controller.resolve(t, env))
            {
                Some(Resolved::Value(Value::String(title))) => title,
                _ => step_key(step),
            };
            let place = match at.cmp(&state.index) {
                std::cmp::Ordering::Less => "done",
                std::cmp::Ordering::Equal => "current",
                std::cmp::Ordering::Greater => "upcoming",
            };
            object([
                ("key", Value::from(step_key(step))),
                ("node", step.get("id").cloned().unwrap_or(Value::Null)),
                ("title", Value::from(title)),
                ("state", Value::from(place)),
            ])
        })
        .collect();
    let title = shown
        .get(state.index)
        .map_or(Value::Null, |step| step["title"].clone());
    object([
        ("steps", Value::Array(shown)),
        ("index", Value::from(state.index)),
        ("count", Value::from(state.count)),
        ("key", state.key.map_or(Value::Null, Value::from)),
        ("title", title),
        ("last", Value::Bool(state.next.is_none() && state.count > 0)),
        ("first", Value::Bool(state.previous.is_none())),
        (
            "invalid",
            controller
                .local(node, "invalid")
                .filter(|value| value.is_array())
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        (
            "message",
            controller
                .local(node, "message")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        (
            "refused",
            Value::Bool(controller.local(node, "refused") == Some(&Value::Bool(true))),
        ),
    ])
}

/// `kn.wizard-step`'s model: its place in the wizard.
pub(crate) fn step_model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let Some((wizard, _)) = controller.parent_of(node) else {
        return Value::Null;
    };
    let wizard = wizard.to_owned();
    let model = model(controller, &wizard, env);
    let index = model["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .position(|step| step["node"] == node);
    object([
        ("index", index.map_or(Value::Null, Value::from)),
        ("count", model["count"].clone()),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    fn json_of(state: &WizardState) -> Value {
        json!({
            "index": state.index,
            "count": state.count,
            "key": state.key,
            "previous": state.previous,
            "next": state.next,
            "canNext": state.can_next,
            "canSubmit": state.can_submit,
            "firstInvalid": state.first_invalid,
        })
    }

    #[test]
    fn state_vectors() {
        let cases = crate::models::tests::vectors("wizard/state.json");
        assert!(cases.len() >= 6);
        for case in cases {
            let steps = strings(&case["steps"]);
            let visible: Vec<bool> = case["visible"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|each| each == &json!(true))
                .collect();
            let checks: Vec<Vec<String>> = steps
                .iter()
                .map(|key| strings(&case["checks"][key]))
                .collect();
            let state = wizard_state(&steps, &visible, case["current"].as_str(), &checks);
            assert_eq!(json_of(&state), case["expected"], "{}", case["name"]);
        }
    }

    #[test]
    fn a_refused_submit_returns_to_the_first_step_with_an_error() {
        let steps = vec![
            (
                "basics".to_owned(),
                vec![("form".to_owned(), "name".to_owned())],
            ),
            (
                "details".to_owned(),
                vec![("form".to_owned(), "level".to_owned())],
            ),
        ];
        assert_eq!(
            first_with_error(&steps, |_, field| field == "level"),
            Some(("details".to_owned(), "form".to_owned(), "level".to_owned()))
        );
        assert_eq!(
            first_with_error(&steps, |_, _| true).map(|found| found.0),
            Some("basics".to_owned())
        );
        assert_eq!(first_with_error(&steps, |_, _| false), None);
    }

    #[test]
    fn empty_values_fail_required() {
        assert!(is_empty(None));
        assert!(is_empty(Some(&json!(" "))));
        assert!(is_empty(Some(&json!([]))));
        assert!(!is_empty(Some(&json!(false))));
        assert!(!is_empty(Some(&json!(0))));
    }

    #[test]
    fn lines_block_next_and_refused_submit() {
        use crate::models::lines_harness as lines;

        let mut page = lines::open_wizard(&lines::edit());
        let wizard = |page: &crate::models::entry_harness::Page| page.model("kn.wizard");
        assert_eq!(wizard(&page)["key"], "lines");
        // `minRows` holds Next back.
        page.event("kn.wizard", "next", json!({}));
        assert_eq!(wizard(&page)["key"], "lines", "{}", wizard(&page));
        assert_eq!(lines::grid(&page)["problem"], "Lines: add at least 1");
        lines::add_line(&mut page, None, "Bolt", "1");
        page.event("kn.wizard", "next", json!({}));
        assert_eq!(wizard(&page)["key"], "done");
        // The last step's Submit runs the form's: the parent is incomplete and a line is sent
        // nowhere. The server's refusal of the line goes back to its step.
        lines::number(&mut page, "A-1");
        let effects = page.event("kn.wizard", "submit", json!({}));
        let post = crate::models::entry_harness::http(&effects, "POST")[0].clone();
        page.answer(
            &post["id"].clone(),
            422,
            json!({"errors": [{"status": "422", "code": "VALIDATION_FAILED", "detail": "No",
                "source": {"pointer": "/atomic:operations/1/data/attributes/product"}}]}),
        );
        let model = wizard(&page);
        assert_eq!(model["key"], "lines", "{model}");
        assert_eq!(model["refused"], true);
        assert_eq!(
            lines::grid(&page)["rows"][0]["problems"]["cells"]["product"],
            "No"
        );
    }
}
