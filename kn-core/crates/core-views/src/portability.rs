//! Kn-dev spec ops/ui-portability R6–R9: what a component's `surface` and `renderers` allow a
//! non-setup row to name. One rule for the three writers that place code (`ui-views`,
//! `ui-routes`, `ui-slot-assignments`) and for the manifest's setup keys, so they cannot disagree.

use serde_json::{Map, Value};

/// The setting that names the renderers every runtime component a non-setup row names must have.
pub const REQUIRED_RENDERERS: &str = "ui.portability.required-renderers";

/// The renderer ids `component.v1` allows.
pub const RENDERERS: [&str; 5] = ["web", "apple", "android", "desktop", "watch"];

/// The Apple Watch companion's renderer id (kn-dev spec p8/02 W1). It draws only watch views
/// (W3), so it is never a required renderer: no app view is refused for a key the watch lacks.
pub const WATCH: &str = "watch";

/// The `ui-views` `formFactor` of a watch view (kn-dev spec p8/02 W3).
pub const FORM_FACTOR_WATCH: &str = "watch";

/// What a non-setup row may not name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The component is `authoring`: its code ships to web setup only (R6). Checked first (R9).
    SetupCode,
    /// The component is `runtime` but lacks these required renderers, sorted (R8).
    RendererMissing(Vec<String>),
}

/// Whether a `components` row is authoring code. `surface` decides (R6). A row with no
/// `surface` is a module descriptor of R4a, which reads as runtime, unless it ships in the setup
/// bundle: component.v1 makes every setup-bundle entry authoring, so this only fails closed.
pub fn is_authoring(row: &Map<String, Value>) -> bool {
    match row.get("surface").and_then(Value::as_str) {
        Some(surface) => surface == "authoring",
        None => row.get("bundle").and_then(Value::as_str) == Some("setup"),
    }
}

/// The renderers that draw a `components` row; an omitted list reads as web only (R4a).
pub fn renderers_of(row: &Map<String, Value>) -> Vec<String> {
    match row.get("renderers").and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        None => vec!["web".to_owned()],
    }
}

/// R6–R9 for one named component of a non-setup row: `None` when it may be named.
pub fn refusal(row: &Map<String, Value>, required: &[String]) -> Option<Refusal> {
    refusal_of(is_authoring(row), &renderers_of(row), required)
}

/// [`refusal`] on the facts already read.
pub fn refusal_of(authoring: bool, renderers: &[String], required: &[String]) -> Option<Refusal> {
    if authoring {
        return Some(Refusal::SetupCode);
    }
    let mut missing: Vec<String> = required
        .iter()
        .filter(|renderer| !renderers.contains(renderer))
        .cloned()
        .collect();
    missing.sort_unstable();
    missing.dedup();
    (!missing.is_empty()).then_some(Refusal::RendererMissing(missing))
}

/// The detail of a [`Refusal::RendererMissing`].
pub fn missing_message(missing: &[String]) -> String {
    format!("This component has no {} renderer", missing.join(", "))
}

/// The renderers a view's nodes must claim (kn-dev spec p8/02 W3): a view of `formFactor: watch`
/// is checked against `watch` alone, every other row against the required renderers.
pub fn required_for(form_factor: Option<&str>, required: &[String]) -> Vec<String> {
    if form_factor == Some(FORM_FACTOR_WATCH) {
        vec![WATCH.to_owned()]
    } else {
        required.to_vec()
    }
}

/// R7: the setting's value, which its schema already holds to a unique list of known renderers
/// that contains `web` and never `watch` (p8/02 W1). A value off that shape is an error the
/// caller fails closed on.
pub fn required_renderers(value: &Value) -> Result<Vec<String>, String> {
    let list = value.as_array().ok_or("the required renderers are not a list")?;
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let id = item
            .as_str()
            .filter(|id| RENDERERS.contains(id))
            .ok_or("a required renderer is not a renderer id")?;
        if id == WATCH {
            return Err("watch is never a required renderer".to_owned());
        }
        if out.iter().any(|seen| seen == id) {
            return Err("a required renderer is listed twice".to_owned());
        }
        out.push(id.to_owned());
    }
    if !out.iter().any(|id| id == "web") {
        return Err("the required renderers do not hold web".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn surface_decides_and_an_omitted_pair_is_runtime_web() {
        assert!(is_authoring(&row(json!({"surface": "authoring"}))));
        assert!(!is_authoring(&row(json!({"surface": "runtime", "bundle": "setup"}))));
        assert!(!is_authoring(&row(json!({}))));
        assert!(is_authoring(&row(json!({"bundle": "setup"}))), "fails closed");
        assert_eq!(renderers_of(&row(json!({}))), ids(&["web"]));
        assert_eq!(
            renderers_of(&row(json!({"renderers": ["web", "apple"]}))),
            ids(&["web", "apple"])
        );
    }

    #[test]
    fn setup_code_before_renderer() {
        let authoring = row(json!({"surface": "authoring", "renderers": ["web"]}));
        assert_eq!(refusal(&authoring, &ids(&["web", "apple"])), Some(Refusal::SetupCode));
    }

    #[test]
    fn renderer_missing_names_each_missing_renderer() {
        let web = row(json!({"surface": "runtime", "renderers": ["web"]}));
        assert_eq!(refusal(&web, &ids(&["web"])), None);
        assert_eq!(
            refusal(&web, &ids(&["web", "desktop", "apple"])),
            Some(Refusal::RendererMissing(ids(&["apple", "desktop"])))
        );
        let both = row(json!({"surface": "runtime", "renderers": ["web", "apple"]}));
        assert_eq!(refusal(&both, &ids(&["web", "apple"])), None);
        assert_eq!(
            missing_message(&ids(&["apple"])),
            "This component has no apple renderer"
        );
    }

    #[test]
    fn the_setting_holds_web_and_known_ids_once() {
        assert_eq!(required_renderers(&json!(["web"])), Ok(ids(&["web"])));
        assert_eq!(required_renderers(&json!(["web", "apple"])), Ok(ids(&["web", "apple"])));
        assert!(required_renderers(&json!(["apple"])).is_err());
        assert!(required_renderers(&json!(["web", "web"])).is_err());
        assert!(required_renderers(&json!(["web", "tv"])).is_err());
        assert!(required_renderers(&json!("web")).is_err());
    }

    #[test]
    fn a_watch_in_required_renderers_is_refused() {
        assert_eq!(
            required_renderers(&json!(["web", "watch"])),
            Err("watch is never a required renderer".to_owned())
        );
        assert!(required_renderers(&json!(["web", "apple", "watch"])).is_err());
    }

    #[test]
    fn a_watch_view_checks_against_watch() {
        let required = ids(&["web", "apple"]);
        assert_eq!(required_for(Some("watch"), &required), ids(&["watch"]));
        assert_eq!(required_for(Some("standard"), &required), required);
        assert_eq!(required_for(None, &required), required);
        let web_apple = row(json!({"surface": "runtime", "renderers": ["web", "apple"]}));
        assert_eq!(
            refusal(&web_apple, &required_for(Some("watch"), &required)),
            Some(Refusal::RendererMissing(ids(&["watch"])))
        );
        let watch = row(json!({"surface": "runtime", "renderers": ["web", "watch"]}));
        assert_eq!(refusal(&watch, &required_for(Some("watch"), &required)), None);
        assert_eq!(
            missing_message(&ids(&["watch"])),
            "This component has no watch renderer"
        );
    }
}
