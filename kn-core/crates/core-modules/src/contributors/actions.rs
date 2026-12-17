//! The `actions` contributor (kn-dev spec p4/04 C1, C2): a manifest `actions[]` entry and the
//! package's `flow-tools` row `<moduleId>.<key>` of kind `module` are one action. The plan checks
//! the pair; the apply writes nothing, because the row is the package's and the flow engine finds
//! the install at call time (C3).

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::graph::NodeId;
use serde_json::{Map, Value, json};

use super::Planned;
use crate::installs::Finding;
use crate::plan::Items;

/// The config type of an action's row.
pub const FLOW_TOOLS: &str = "flow-tools";

/// The kind of a module action's row.
pub const KIND: &str = "module";

/// An action's deadline when its manifest entry states none.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// The error name prefixes that are the engine's (C2): a module's row never lists one.
pub const ENGINE_PREFIXES: [&str; 4] = ["States.", "Flow.", "Port.", "Module."];

/// One manifest action, as the host reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// The manifest key.
    pub key: String,
    /// `http` or `native`.
    pub runtime: String,
    /// The call's deadline.
    pub timeout_ms: u64,
    /// An async action's longest wait, in seconds.
    pub max_duration_seconds: Option<u64>,
    /// The permission a run's identity needs (C7).
    pub permission: Option<String>,
    /// Kn-dev spec p5/16 C1: a user holding `permission` may call it outside any flow.
    pub direct: bool,
    /// Kn-dev spec p10/06 R2: a calculation may use it as its engine (`pure: true`): the same
    /// answer for the same input, no permission, no effect.
    pub pure_call: bool,
}

impl Action {
    /// Its `flow-tools` key: `<moduleId>.<key>`.
    pub fn tool_key(&self, module_id: &str) -> String {
        tool_key(module_id, &self.key)
    }

    /// The most a task's timeout may be, in seconds (C2): the deadline rounded up for a sync
    /// action, the longest wait for an async one.
    pub fn bound_seconds(&self) -> u64 {
        self.max_duration_seconds
            .unwrap_or_else(|| self.timeout_ms.div_ceil(1000))
    }
}

/// `<moduleId>.<key>`: a tool key has no colon and a module id no dot, so the first segment is
/// the module's namespace (C1).
pub fn tool_key(module_id: &str, key: &str) -> String {
    format!("{module_id}.{key}")
}

/// The module id and the action key of a module tool's key.
pub fn split_key(tool: &str) -> Option<(&str, &str)> {
    tool.split_once('.')
        .filter(|(module, key)| !module.is_empty() && !key.is_empty())
}

/// The manifest's actions; an entry the schema would refuse is skipped.
pub fn declared(manifest: &Value) -> Vec<Action> {
    manifest
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(Action {
                key: entry.get("key")?.as_str()?.to_owned(),
                runtime: entry
                    .get("runtime")
                    .and_then(Value::as_str)
                    .unwrap_or("http")
                    .to_owned(),
                timeout_ms: entry
                    .get("timeoutMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_TIMEOUT_MS),
                max_duration_seconds: entry.pointer("/async/maxDurationSeconds").and_then(Value::as_u64),
                permission: entry.get("permission").and_then(Value::as_str).map(str::to_owned),
                direct: entry.get("direct").and_then(Value::as_bool) == Some(true),
                pure_call: entry.get("pure").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect()
}

/// Kn-dev spec p5/16 C1: the consent's disclosure of a direct action that needs `permission`.
pub fn direct_disclosure(permission: &str) -> String {
    format!(
        "Users holding {permission} may call this action directly, outside a flow. It runs with this module's own access, and its answer goes to the caller."
    )
}

/// The manifest's action `key`.
pub fn find(manifest: &Value, key: &str) -> Option<Action> {
    declared(manifest).into_iter().find(|action| action.key == key)
}

fn row_finding(code: &'static str, detail: String, items: &Items, node: &NodeId, member: Option<&str>) -> Finding {
    let mut meta = Map::new();
    meta.insert("type".to_owned(), json!(node.kind));
    meta.insert("key".to_owned(), json!(node.key));
    meta.insert(
        "file".to_owned(),
        json!(items.files.get(node).cloned().unwrap_or_default()),
    );
    if let Some(member) = member {
        meta.insert("member".to_owned(), json!(member));
    }
    Finding::new(code, detail).with_meta(Value::Object(meta))
}

fn seconds(row: &Map<String, Value>, name: &str) -> Option<u64> {
    row.get(name).and_then(Value::as_u64)
}

/// C2's timeout and error-name rules of an action's row.
fn row_problems(action: &Action, row: &Map<String, Value>, items: &Items, node: &NodeId) -> Vec<Finding> {
    let mut found = Vec::new();
    let bound = action.bound_seconds();
    let max = seconds(row, "maxTimeoutSeconds");
    if let Some(max) = max.filter(|max| *max > bound) {
        found.push(row_finding(
            "MODULE_TOOL_INVALID",
            format!("Tool {} allows {max} s, more than its action's {bound} s", node.key),
            items,
            node,
            Some("maxTimeoutSeconds"),
        ));
    }
    let ceiling = max.unwrap_or(bound).min(bound);
    if let Some(timeout) = seconds(row, "timeoutSeconds").filter(|timeout| *timeout > ceiling) {
        found.push(row_finding(
            "MODULE_TOOL_INVALID",
            format!(
                "Tool {} defaults to {timeout} s, more than its limit of {ceiling} s",
                node.key
            ),
            items,
            node,
            Some("timeoutSeconds"),
        ));
    }
    let engine_name = row
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|name| ENGINE_PREFIXES.iter().any(|prefix| name.starts_with(prefix)));
    if let Some(name) = engine_name {
        found.push(row_finding(
            "MODULE_TOOL_INVALID",
            format!("Tool {} lists {name}, an error name of the engine", node.key),
            items,
            node,
            Some("errors"),
        ));
    }
    found
}

/// The plan of a version's actions (C2): each action has its row, each `flow-tools` row of the
/// package is a declared action's, the timeouts fit, the error names are the module's and a
/// declared `permission` resolves in `permissions` (the tenant's catalog with the package's own
/// rows). The consent lists each action. A `native` action (a distribution module's, C9) is
/// neither checked nor listed here: slice p4/07 moves those; a direct one is (kn-dev spec p5/16
/// C1), so its consent discloses who may call it.
pub fn plan(module_id: &str, manifest: &Value, items: &Items, permissions: &BTreeSet<String>) -> Planned {
    let mut out = Planned::default();
    let owner = format!("module:{module_id}");
    let all = declared(manifest);
    let by_tool: BTreeMap<String, (usize, &Action)> = all
        .iter()
        .enumerate()
        .map(|(n, action)| (action.tool_key(module_id), (n, action)))
        .collect();
    for (n, action) in all
        .iter()
        .enumerate()
        .filter(|(_, a)| a.runtime != "native" || a.direct)
    {
        let node = NodeId::new(FLOW_TOOLS, &action.tool_key(module_id));
        let row = items
            .items
            .get(&node)
            .filter(|row| row.get("kind").and_then(Value::as_str) == Some(KIND));
        match row {
            None => out.blockers.push(Finding::at(
                "MODULE_TOOL_MISSING",
                format!("Action {} has no flow-tools row {}", action.key, node.key),
                &format!("/actions/{n}"),
            )),
            Some(row) => out.blockers.extend(row_problems(action, row, items, &node)),
        }
        if let Some(permission) = action.permission.as_deref().filter(|p| !permissions.contains(*p)) {
            out.blockers.push(Finding::at(
                "PERMISSION_UNKNOWN",
                format!("Permission {permission} does not exist"),
                &format!("/actions/{n}/permission"),
            ));
        }
        let mut capability = json!({
            "kind": "action",
            "key": action.key,
            "runtime": action.runtime,
            "async": action.max_duration_seconds.is_some(),
            "permission": action.permission,
            "timeoutMs": action.timeout_ms,
        });
        // Kn-dev spec p5/16 C1: only a direct action carries `direct`, so every other action's
        // consent and digest stay spec p4/04's.
        if action.direct {
            capability["direct"] = json!(true);
            capability["disclosure"] = json!(direct_disclosure(action.permission.as_deref().unwrap_or_default()));
        }
        out.capabilities.push(capability);
    }
    for (node, row) in items.items.iter().filter(|(node, _)| node.kind == FLOW_TOOLS) {
        if row.get("kind").and_then(Value::as_str) != Some(KIND) {
            out.blockers.push(row_finding(
                "MODULE_TOOL_INVALID",
                format!("Tool {} is not of kind module", node.key),
                items,
                node,
                Some("kind"),
            ));
            continue;
        }
        let declared = by_tool.contains_key(&node.key);
        let owned = row.get("owner").and_then(Value::as_str) == Some(owner.as_str());
        if !declared || !owned {
            let why = if declared {
                format!("Tool {} is not owned by {owner}", node.key)
            } else {
                format!("Tool {} names no action of {module_id}", node.key)
            };
            out.blockers
                .push(row_finding("MODULE_TOOL_UNDECLARED", why, items, node, None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn items(rows: &[Value]) -> Items {
        let mut items = Items::default();
        for row in rows {
            let node = NodeId::new(FLOW_TOOLS, row["key"].as_str().unwrap());
            items.files.insert(node.clone(), "records/flow-tools.json".to_owned());
            items.items.insert(node, row.as_object().cloned().unwrap());
        }
        items
    }

    fn row(key: &str) -> Value {
        json!({"key": key, "kind": "module", "owner": "module:acc-example", "errors": ["Orders.NotFound"]})
    }

    fn codes(planned: &Planned) -> Vec<(&'static str, Option<String>)> {
        planned
            .blockers
            .iter()
            .map(|f| {
                let member = f
                    .meta
                    .as_ref()
                    .and_then(|m| m.get("member"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                (f.code, f.pointer.clone().or(member))
            })
            .collect()
    }

    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    #[test]
    fn an_action_and_its_row_are_one_capability() {
        let manifest = json!({"actions": [
            {"key": "sync-order", "timeoutMs": 5000, "permission": "ACC_EXAMPLE__SYNC"},
            {"key": "export", "async": {"maxDurationSeconds": 3600}}]});
        let rows = [row("acc-example.sync-order"), row("acc-example.export")];
        let permissions = BTreeSet::from(["ACC_EXAMPLE__SYNC".to_owned()]);
        let planned = plan("acc-example", &manifest, &items(&rows), &permissions);
        assert_eq!(planned.blockers, []);
        assert_eq!(
            planned.capabilities,
            [
                json!({"kind": "action", "key": "sync-order", "runtime": "http", "async": false,
                    "permission": "ACC_EXAMPLE__SYNC", "timeoutMs": 5000}),
                json!({"kind": "action", "key": "export", "runtime": "http", "async": true,
                    "permission": null, "timeoutMs": 30000}),
            ]
        );
    }

    #[test]
    fn an_action_without_its_row_is_missing() {
        let manifest = json!({"actions": [{"key": "sync-order"}, {"key": "export"}]});
        // A row of another kind under the action's key is not its row.
        let mut other = row("acc-example.export");
        other["kind"] = json!("port");
        let planned = plan("acc-example", &manifest, &items(&[other]), &none());
        assert_eq!(
            codes(&planned),
            [
                ("MODULE_TOOL_MISSING", Some("/actions/0".to_owned())),
                ("MODULE_TOOL_MISSING", Some("/actions/1".to_owned())),
                ("MODULE_TOOL_INVALID", Some("kind".to_owned())),
            ]
        );
    }

    #[test]
    fn a_row_without_its_action_is_undeclared() {
        let manifest = json!({"actions": [{"key": "sync-order"}]});
        let mut foreign = row("acc-example.sync-order");
        foreign["owner"] = json!("module:other");
        let rows = [foreign, row("acc-example.nope"), row("other.sync-order")];
        let planned = plan("acc-example", &manifest, &items(&rows), &none());
        let found: Vec<(&str, &str)> = planned
            .blockers
            .iter()
            .map(|f| (f.code, f.meta.as_ref().unwrap()["key"].as_str().unwrap()))
            .collect();
        assert_eq!(
            found,
            [
                ("MODULE_TOOL_UNDECLARED", "acc-example.nope"),
                ("MODULE_TOOL_UNDECLARED", "acc-example.sync-order"),
                ("MODULE_TOOL_UNDECLARED", "other.sync-order"),
            ]
        );
        assert_eq!(
            planned.blockers[0].meta.as_ref().unwrap()["file"],
            json!("records/flow-tools.json")
        );
    }

    #[test]
    fn timeouts_fit_the_action_and_absent_ones_take_its_bounds() {
        let manifest = json!({"actions": [
            {"key": "sync", "timeoutMs": 4500},
            {"key": "long", "async": {"maxDurationSeconds": 600}}]});
        // 4500 ms rounds up to 5 s; an async action's bound is its longest wait.
        let mut sync = row("acc-example.sync");
        sync["maxTimeoutSeconds"] = json!(5);
        sync["timeoutSeconds"] = json!(5);
        let mut long = row("acc-example.long");
        long["maxTimeoutSeconds"] = json!(600);
        assert_eq!(
            plan("acc-example", &manifest, &items(&[sync.clone(), long.clone()]), &none()).blockers,
            []
        );
        assert_eq!(
            plan(
                "acc-example",
                &manifest,
                &items(&[row("acc-example.sync"), row("acc-example.long")]),
                &none()
            )
            .blockers,
            []
        );

        sync["maxTimeoutSeconds"] = json!(6);
        sync["timeoutSeconds"] = json!(6);
        long["maxTimeoutSeconds"] = json!(601);
        let planned = plan("acc-example", &manifest, &items(&[sync, long]), &none());
        assert_eq!(
            codes(&planned),
            [
                ("MODULE_TOOL_INVALID", Some("maxTimeoutSeconds".to_owned())),
                ("MODULE_TOOL_INVALID", Some("timeoutSeconds".to_owned())),
                ("MODULE_TOOL_INVALID", Some("maxTimeoutSeconds".to_owned())),
            ]
        );
        // A default above the row's own limit, both within the action's.
        let mut tight = row("acc-example.sync");
        tight["maxTimeoutSeconds"] = json!(2);
        tight["timeoutSeconds"] = json!(3);
        let planned = plan(
            "acc-example",
            &manifest,
            &items(&[tight, row("acc-example.long")]),
            &none(),
        );
        assert_eq!(
            codes(&planned),
            [("MODULE_TOOL_INVALID", Some("timeoutSeconds".to_owned()))]
        );
    }

    #[test]
    fn reserved_error_names_are_refused() {
        let manifest = json!({"actions": [{"key": "sync"}]});
        for name in ["States.Timeout", "Flow.Failed", "Port.Failed", "Module.Unavailable"] {
            let mut bad = row("acc-example.sync");
            bad["errors"] = json!(["Orders.NotFound", name]);
            let planned = plan("acc-example", &manifest, &items(&[bad]), &none());
            assert_eq!(
                codes(&planned),
                [("MODULE_TOOL_INVALID", Some("errors".to_owned()))],
                "{name}"
            );
        }
    }

    #[test]
    fn an_unknown_permission_blocks_at_its_pointer() {
        let manifest = json!({"actions": [{"key": "sync", "permission": "NOPE"}]});
        let planned = plan("acc-example", &manifest, &items(&[row("acc-example.sync")]), &none());
        assert_eq!(
            codes(&planned),
            [("PERMISSION_UNKNOWN", Some("/actions/0/permission".to_owned()))]
        );
    }

    #[test]
    fn a_native_action_is_stored_and_ignored() {
        let manifest = json!({"actions": [{"key": "email", "runtime": "native"}]});
        let planned = plan("kn-notify", &manifest, &Items::default(), &none());
        assert_eq!(planned, Planned::default());
    }

    #[test]
    fn keys_split_at_the_first_dot() {
        assert_eq!(
            split_key("acc-example.orders.sync"),
            Some(("acc-example", "orders.sync"))
        );
        assert_eq!(split_key("record.create"), Some(("record", "create")));
        assert_eq!(split_key("nodot"), None);
        assert_eq!(tool_key("acc-example", "sync"), "acc-example.sync");
    }
}
