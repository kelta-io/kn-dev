//! A module's wasm capability bound to a user collection (kn-dev spec p4/11 → Where calls run):
//! one `hooks[]` or `validators[]` entry of an enabled install's manifest. A user collection's
//! resolved definition carries its bindings, as it carries its validation rules (spec p2/26), so
//! a change of them moves the collection's definition version and a stale pod retries.
//!
//! This is the shape only. `core_storage::definition` reads the rows, the wasm contributor
//! (`core_modules::contributors::wasm`) writes them, and kn-core's `extensions` runs them.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The collection name of a binding to every user collection of the tenant.
pub const EVERY_COLLECTION: &str = "*";

/// The config collection whose `ConfigChanged` says a tenant's installs, and so its bindings,
/// changed (rule 3).
pub const TENANT_MODULES: &str = "tenant-modules";

/// What a binding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BindingKind {
    /// A `hooks[]` entry: before-save and before-delete.
    Hook,
    /// A `validators[]` entry.
    Validator,
}

impl BindingKind {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Validator => "validator",
        }
    }

    /// The kind of a stored value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "hook" => Some(Self::Hook),
            "validator" => Some(Self::Validator),
            _ => None,
        }
    }
}

/// A capability as its manifest declares it: the stored `spec` of a binding row. Every member
/// has the manifest's default, so a row written by an older contributor still reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BindingSpec {
    /// A hook's `events`: `beforeCreate`, `beforeUpdate`, `beforeDelete`.
    pub events: Vec<String>,
    /// A validator's `operations`: `create`, `update`; empty is both.
    pub operations: Vec<String>,
    /// A hook's `failurePolicy` is `ignore`.
    pub ignore_failure: bool,
    /// A validator's `fields`: it runs only when one of them changes. `None`: every write.
    pub fields: Option<Vec<String>>,
    /// The collections the capability may read.
    pub reads: Vec<String>,
    /// The fields a hook's `change` may set.
    pub writes: Vec<String>,
    /// The capability's `timeoutMs`.
    pub timeout_ms: Option<u64>,
    /// The component's `limits.fuel`.
    pub fuel: Option<u64>,
    /// The component's `limits.memoryMiB`.
    pub memory_mib: Option<u64>,
    /// The component's `world`.
    pub world: String,
}

/// One capability of one enabled install, bound to one collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleBinding {
    /// The install (`tenant-modules` id).
    pub install: Uuid,
    /// The install's service principal (kn-dev spec p4/02).
    pub principal: Uuid,
    /// The module's id.
    pub module: String,
    /// The installed version.
    pub version: String,
    /// The stored version the code is read from.
    pub version_id: Uuid,
    /// A hook or a validator.
    pub kind: BindingKind,
    /// The capability's `key`.
    pub key: String,
    /// Whether the row binds `*` rather than this collection by name.
    pub every: bool,
    /// The `wasmComponents[].key` of its code.
    pub component: String,
    /// The code's path in the version.
    pub path: String,
    /// The code's SHA-256, lower-case hex.
    pub sha256: String,
    /// Whether the code is a JavaScript bundle, run on the engine.
    pub javascript: bool,
    /// A hook's `order`.
    pub order: u32,
    /// The rest of the declaration.
    pub spec: BindingSpec,
}

impl ModuleBinding {
    /// Whether a hook runs on `event` (`beforeCreate`, `beforeUpdate`, `beforeDelete`).
    pub fn on_event(&self, event: &str) -> bool {
        self.kind == BindingKind::Hook && self.spec.events.iter().any(|e| e == event)
    }

    /// Whether a validator runs on `operation` (`create`, `update`).
    pub fn on_operation(&self, operation: &str) -> bool {
        self.kind == BindingKind::Validator
            && (self.spec.operations.is_empty() || self.spec.operations.iter().any(|o| o == operation))
    }
}

/// `bindings` in the order they run (kn-dev spec p4/11 R2): the collection's own first, then the
/// `*` ones, each by ascending `order`, then module id, then key.
pub fn in_run_order(mut bindings: Vec<ModuleBinding>) -> Vec<ModuleBinding> {
    bindings.sort_by(|a, b| {
        (a.every, a.order, &a.module, &a.key, a.kind).cmp(&(b.every, b.order, &b.module, &b.key, b.kind))
    });
    bindings
}

/// Why a hook's `change` may never set `field` of `collection` (kn-dev spec p4/11 → Capabilities,
/// the `writes` row): a protected field (encrypted, secret or server-only, spec p2/21), the
/// collection's owner field (spec p2/25), a computed field (formula, rollup, auto-number), or a
/// system, identity, audit or tenant field. `None`: a hook may set it, if its `writes` names it and
/// its principal may write it. The plan checks it, and every call checks it again, since a field
/// can change type after an install.
pub fn unwritable(collection: &crate::Collection, field: &str) -> Option<&'static str> {
    let Some(found) = collection.field(field) else {
        return Some("no such field");
    };
    let owner = collection.spec.owner.as_ref().is_some_and(|owner| owner.field == field);
    if found.companion_of.is_some() {
        Some("a companion of another field")
    } else if found.spec.encrypted || found.spec.server_only {
        Some("a protected field")
    } else if owner {
        Some("the collection's owner field")
    } else if found.entry.is_platform_derived()
        || found.spec.formula.is_some()
        || found.spec.rollup.is_some()
        || found.spec.auto_number.is_some()
    {
        Some("a computed field")
    } else if found.audit || found.spec.system_maintained || field == "id" || field == "tenantId" {
        Some("a system field")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(module: &str, key: &str, order: u32, every: bool) -> ModuleBinding {
        ModuleBinding {
            install: Uuid::nil(),
            principal: Uuid::nil(),
            module: module.into(),
            version: "1.0.0".into(),
            version_id: Uuid::nil(),
            kind: BindingKind::Hook,
            key: key.into(),
            every,
            component: "c".into(),
            path: "c.wasm".into(),
            sha256: "0".repeat(64),
            javascript: false,
            order,
            spec: BindingSpec::default(),
        }
    }

    #[test]
    fn collection_hooks_run_before_star_hooks_each_by_order() {
        let ordered = in_run_order(vec![
            binding("b", "late", 5, true),
            binding("b", "first", 2000, false),
            binding("a", "tie", 10, false),
            binding("a", "also", 10, false),
            binding("a", "star", 1, true),
        ]);
        let keys: Vec<&str> = ordered.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, ["also", "tie", "first", "star", "late"]);
    }

    #[test]
    fn a_stored_spec_reads_with_defaults() {
        let spec: BindingSpec = serde_json::from_str(r#"{"events":["beforeCreate"],"reads":["orders"]}"#).unwrap();
        assert_eq!(spec.events, ["beforeCreate"]);
        assert!(!spec.ignore_failure);
        assert_eq!(spec.fields, None);
    }
}
