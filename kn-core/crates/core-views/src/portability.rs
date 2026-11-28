//! Kn-dev spec ops/ui-portability R6–R9: what a component's `surface` and `renderers` allow a
//! non-setup row to name. One rule for the three writers that place code (`ui-views`,
//! `ui-routes`, `ui-slot-assignments`) and for the manifest's setup keys, so they cannot disagree.

use serde_json::{Map, Value};

/// The setting that names the renderers every runtime component a non-setup row names must have.
pub const REQUIRED_RENDERERS: &str = "ui.portability.required-renderers";

/// The renderer ids `component.v1` allows.
pub const RENDERERS: [&str; 4] = ["web", "apple", "android", "desktop"];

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

/// R7: the setting's value, which its schema already holds to a unique list of known renderers
/// that contains `web`. A value off that shape is an error the caller fails closed on.
pub fn required_renderers(value: &Value) -> Result<Vec<String>, String> {
    let list = value.as_array().ok_or("the required renderers are not a list")?;
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let id = item
            .as_str()
            .filter(|id| RENDERERS.contains(id))
            .ok_or("a required renderer is not a renderer id")?;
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
}
