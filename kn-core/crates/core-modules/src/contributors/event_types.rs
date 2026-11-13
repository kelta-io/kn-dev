//! A module's own `event-types` rows (kn-dev spec p4/05 C20, C24): a package's
//! `records/event-types.json` declares the events the module publishes (`POST /api/module-events`).
//! `event-types` is `moduleWrite: host`, so the rows are written as the module host and read-only
//! to the tenant. The apply writes nothing more: the rows are the package's.
//!
//! - [`plan`]: each row is the module's (C20), else `MODULE_EVENT_TYPE_INVALID` (`meta.file`,
//!   `meta.key`, `meta.member`); a `readPermission` that resolves nowhere is `PERMISSION_UNKNOWN`.
//! - [`in_use`]: an entry the plan removes (every one of the module's on uninstall, those an
//!   upgrade's package drops) while a flow's trigger names it is `EVENT_TYPE_IN_USE` (C24).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::json_schema;
use core_metadata::graph::NodeId;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};

use super::Planned;
use super::subscriptions::{EVENT_TYPES, EVENTS_STREAM};
use crate::installs::Finding;
use crate::plan::Items;

/// The most rows a package declares.
pub const MAX_ROWS: usize = 50;

/// The largest serialized `inputSchema`.
pub const MAX_INPUT_SCHEMA_BYTES: usize = 16_384;

const BACKTRACK: usize = core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;

/// The members an audit entry has and a module's never does.
const AUDIT_ONLY: [&str; 4] = ["severity", "lane", "detailsSchema", "payloadSchema"];

/// The subject every module entry is published on (`kelta.event.<tenantId>.<eventType>`).
pub fn subject(name: &str) -> String {
    format!("kelta.event.<tenantId>.{name}")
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

fn row_problems(
    module_id: &str,
    row: &Map<String, Value>,
    permissions: &BTreeSet<String>,
) -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    let name = row.get("name").and_then(Value::as_str).unwrap_or_default();
    let owner = format!("module:{module_id}");
    let text = |member: &str| row.get(member).and_then(Value::as_str);
    let mut invalid = |member: &'static str, detail: String| out.push(("MODULE_EVENT_TYPE_INVALID", member, detail));
    if !name.starts_with(&format!("{module_id}.")) {
        invalid("name", format!("Event type {name} does not start with {module_id}."));
    }
    if text("owner") != Some(owner.as_str()) {
        invalid("owner", format!("Event type {name} is not owned by {owner}"));
    }
    if row.get("producers") != Some(&json!([owner])) {
        invalid("producers", format!("Event type {name} has the one producer {owner}"));
    }
    if text("category") != Some(module_id) {
        invalid("category", format!("Event type {name} has the category {module_id}"));
    }
    if text("scope") != Some("tenant") {
        invalid("scope", format!("Event type {name} has the scope tenant"));
    }
    if text("stream") != Some(EVENTS_STREAM) {
        invalid("stream", format!("Event type {name} is published on {EVENTS_STREAM}"));
    }
    if text("subject") != Some(subject(name).as_str()) {
        invalid(
            "subject",
            format!("Event type {name} is published on {}", subject(name)),
        );
    }
    if !matches!(row.get("audit"), None | Some(Value::Null | Value::Bool(false))) {
        invalid("audit", format!("Event type {name} of a module is not an audit entry"));
    }
    for member in AUDIT_ONLY {
        if !matches!(row.get(member), None | Some(Value::Null)) {
            invalid(member, format!("Event type {name} of a module has no {member}"));
        }
    }
    match row.get("inputSchema") {
        Some(schema @ Value::Object(_)) => {
            let bytes = schema.to_string().len();
            if schema.get("type").and_then(Value::as_str) != Some("object") {
                invalid(
                    "inputSchema",
                    format!("Event type {name}'s inputSchema is an object schema"),
                );
            } else if bytes > MAX_INPUT_SCHEMA_BYTES {
                invalid(
                    "inputSchema",
                    format!("Event type {name}'s inputSchema is {bytes} bytes, more than {MAX_INPUT_SCHEMA_BYTES}"),
                );
            } else if let Some(problem) = json_schema::check_schema(schema, BACKTRACK).into_iter().next() {
                invalid("inputSchema", format!("Event type {name}'s inputSchema: {problem}"));
            }
        }
        _ => invalid("inputSchema", format!("Event type {name} needs an inputSchema")),
    }
    if let Some(permission) = text("readPermission")
        && !permissions.contains(permission)
    {
        out.push((
            "PERMISSION_UNKNOWN",
            "readPermission",
            format!("No permission named {permission}"),
        ));
    }
    out
}

/// The plan of a package's `event-types` rows (C20). `permissions` are the names that resolve:
/// the tenant's catalog with the package's own rows.
pub fn plan(module_id: &str, items: &Items, permissions: &BTreeSet<String>) -> Planned {
    let mut out = Planned::default();
    let rows: Vec<(&NodeId, &Map<String, Value>)> = items
        .items
        .iter()
        .filter(|(node, _)| node.kind == EVENT_TYPES)
        .collect();
    if rows.len() > MAX_ROWS {
        let file = rows
            .first()
            .and_then(|(node, _)| items.files.get(*node))
            .cloned()
            .unwrap_or_default();
        out.blockers.push(
            Finding::new(
                "MODULE_EVENT_TYPE_INVALID",
                format!(
                    "A package declares at most {MAX_ROWS} event types; this one has {}",
                    rows.len()
                ),
            )
            .with_meta(json!({"type": EVENT_TYPES, "file": file})),
        );
    }
    for (node, row) in rows {
        for (code, member, detail) in row_problems(module_id, row, permissions) {
            out.blockers.push(row_finding(code, detail, items, node, Some(member)));
        }
    }
    out
}

/// The module's entries a plan removes: on uninstall every entry `installed` owns, on an upgrade
/// those the new package (`items`) no longer has.
pub fn removed(
    module_id: &str,
    installed: &BTreeMap<String, Map<String, Value>>,
    items: Option<&Items>,
) -> Vec<String> {
    let owner = format!("module:{module_id}");
    installed
        .iter()
        .filter(|(_, row)| row.get("owner").and_then(Value::as_str) == Some(owner.as_str()))
        .filter(|(name, _)| items.is_none_or(|items| !items.items.contains_key(&NodeId::new(EVENT_TYPES, name))))
        .map(|(name, _)| name.clone())
        .collect()
}

const FLOWS_NAMING: &str = "SELECT count(*) FROM flow \
     WHERE tenant_id = $1 AND trigger ->> 'type' = 'event' AND trigger -> 'config' ->> 'event' = $2";

/// C24: each of `names` that a flow's trigger names, as the blocker `EVENT_TYPE_IN_USE`.
///
/// # Errors
/// The database's.
pub async fn in_use(tx: &mut TenantTx<'_>, names: &[String]) -> Result<Vec<Finding>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let mut out = Vec::new();
    for name in names {
        let flows: i64 = sqlx::query_scalar(FLOWS_NAMING)
            .bind(tenant)
            .bind(name)
            .fetch_one(tx.conn())
            .await?;
        if flows > 0 {
            out.push(
                Finding::new(
                    "EVENT_TYPE_IN_USE",
                    format!("{flows} flow(s) start on {name}; change or delete them first"),
                )
                .with_meta(json!({"key": name, "flows": flows})),
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn valid(name: &str) -> Value {
        json!({
            "name": name,
            "displayName": "Paid",
            "description": "An invoice was paid.",
            "category": "acc-billing",
            "owner": "module:acc-billing",
            "producers": ["module:acc-billing"],
            "scope": "tenant",
            "stream": "KELTA_EVENTS",
            "subject": subject(name),
            "audit": false,
            "triggerable": true,
            "readPermission": "ACC_BILLING__READ",
            "inputSchema": {"type": "object", "properties": {"invoiceId": {"type": "string"}}},
        })
    }

    fn items(rows: &[Value]) -> Items {
        let mut items = Items::default();
        for row in rows {
            let node = NodeId::new(EVENT_TYPES, row["name"].as_str().unwrap());
            items.files.insert(node.clone(), "records/event-types.json".to_owned());
            items.items.insert(node, row.as_object().unwrap().clone());
        }
        items
    }

    fn permissions() -> BTreeSet<String> {
        ["ACC_BILLING__READ".to_owned()].into_iter().collect()
    }

    /// C20: a row that holds every rule plans clean.
    #[test]
    fn a_module_row_plans_clean() {
        let found = plan("acc-billing", &items(&[valid("acc-billing.paid")]), &permissions());
        assert!(found.blockers.is_empty(), "{:?}", found.blockers);
    }

    /// C20: each rule is the blocker at its member, with the file and key.
    #[test]
    fn each_rule_is_a_blocker_at_its_member() {
        let mut row = valid("other.paid");
        row["owner"] = json!("module:other");
        row["producers"] = json!(["kn-core"]);
        row["category"] = json!("billing");
        row["scope"] = json!("platform");
        row["stream"] = json!("KN_AUDIT");
        row["subject"] = json!("kelta.audit.other.paid");
        row["audit"] = json!(true);
        row["severity"] = json!("info");
        row["inputSchema"] = json!({"type": "string"});
        row["readPermission"] = json!("NOPE");
        let found = plan("acc-billing", &items(&[row]), &permissions());
        let members: Vec<(&str, &str)> = found
            .blockers
            .iter()
            .map(|b| (b.code, b.meta.as_ref().unwrap()["member"].as_str().unwrap()))
            .collect();
        assert_eq!(
            members,
            [
                ("MODULE_EVENT_TYPE_INVALID", "name"),
                ("MODULE_EVENT_TYPE_INVALID", "owner"),
                ("MODULE_EVENT_TYPE_INVALID", "producers"),
                ("MODULE_EVENT_TYPE_INVALID", "category"),
                ("MODULE_EVENT_TYPE_INVALID", "scope"),
                ("MODULE_EVENT_TYPE_INVALID", "stream"),
                ("MODULE_EVENT_TYPE_INVALID", "subject"),
                ("MODULE_EVENT_TYPE_INVALID", "audit"),
                ("MODULE_EVENT_TYPE_INVALID", "severity"),
                ("MODULE_EVENT_TYPE_INVALID", "inputSchema"),
                ("PERMISSION_UNKNOWN", "readPermission"),
            ]
        );
        let meta = found.blockers[0].meta.clone().unwrap();
        assert_eq!(meta["file"], "records/event-types.json");
        assert_eq!(meta["key"], "other.paid");
    }

    /// C20: `inputSchema` is required, an object schema of the subset, at most 16384 bytes.
    #[test]
    fn input_schema_rules() {
        let mut missing = valid("acc-billing.a");
        missing.as_object_mut().unwrap().remove("inputSchema");
        let mut outside = valid("acc-billing.b");
        outside["inputSchema"] = json!({"type": "object", "$ref": "#/x"});
        let mut large = valid("acc-billing.c");
        large["inputSchema"] = json!({"type": "object", "description": "x".repeat(MAX_INPUT_SCHEMA_BYTES)});
        let found = plan("acc-billing", &items(&[missing, outside, large]), &permissions());
        assert_eq!(found.blockers.len(), 3, "{:?}", found.blockers);
        assert!(
            found
                .blockers
                .iter()
                .all(|b| b.meta.as_ref().unwrap()["member"] == "inputSchema")
        );
    }

    /// C20: at most 50 rows.
    #[test]
    fn at_most_fifty_rows() {
        let rows: Vec<Value> = (0..=MAX_ROWS).map(|n| valid(&format!("acc-billing.e{n}"))).collect();
        let found = plan("acc-billing", &items(&rows), &permissions());
        assert_eq!(found.blockers.len(), 1);
        assert_eq!(found.blockers[0].code, "MODULE_EVENT_TYPE_INVALID");
    }

    /// C24: an uninstall removes every entry the module owns, an upgrade those its package drops.
    #[test]
    fn removed_entries() {
        let installed: BTreeMap<String, Map<String, Value>> = [
            ("acc-billing.paid", "module:acc-billing"),
            ("acc-billing.refunded", "module:acc-billing"),
            ("other.done", "module:other"),
        ]
        .into_iter()
        .map(|(name, owner)| (name.to_owned(), json!({"owner": owner}).as_object().unwrap().clone()))
        .collect();
        assert_eq!(
            removed("acc-billing", &installed, None),
            ["acc-billing.paid", "acc-billing.refunded"]
        );
        let kept = items(&[valid("acc-billing.paid")]);
        assert_eq!(
            removed("acc-billing", &installed, Some(&kept)),
            ["acc-billing.refunded"]
        );
    }
}
