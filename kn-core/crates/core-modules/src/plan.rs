//! The plan of an install, upgrade or uninstall (kn-dev spec p4/03 C2, C5–C13, C24–C28; Annex B):
//! the request, the package as a tree of config items (C6, C7), the module's own checks beside the
//! engine's (C8–C12), the consent, the widenings (C25), the steps and their decisions, and the
//! digest (C13).
//!
//! Everything here is pure. [`crate::installs::api`] reads the inputs in the plan's or the apply's
//! transaction and runs [`Assembly::finish`] on them, so a plan and its apply compute the same
//! document by the same code (R1).

use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use core_authz::error::ApiError;
use core_config::plan::{Action, Plan, PlanError};
use core_metadata::config::{ConfigTypes, Ownership, Snapshot};
use core_metadata::graph::NodeId;
use core_model::ModuleWrite;
use core_model::canonical::to_canonical_string;
use kn_routes::module::{Access, ModuleRoute, ModuleRoutesFile};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;
use uuid::Uuid;

use crate::installs::grants::{self, Catalog, Owned};
use crate::installs::{self, Finding};
use crate::package::{MODULE_ROUTES, TreeFile};
use crate::principals::Grants;

/// C13's domain.
pub const DOMAIN: &[u8] = b"kn-module-plan\0v1\0";

/// The note of an uninstall's `dataStays` (C27).
pub const DATA_STAYS_NOTE: &str = "Records the module wrote through the API into collections it did not create are the \
     tenant's data and stay.";

/// The plan's operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// A first install.
    Install,
    /// A move to another version of the installed module.
    Upgrade,
    /// The removal.
    Uninstall,
}

impl Operation {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Upgrade => "upgrade",
            Self::Uninstall => "uninstall",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "install" => Some(Self::Install),
            "upgrade" => Some(Self::Upgrade),
            "uninstall" => Some(Self::Uninstall),
            _ => None,
        }
    }
}

/// A plan or apply request (Annex A).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanRequest {
    /// What to do.
    pub operation: Operation,
    /// `moduleVersion`'s id, as sent.
    pub version: Option<String>,
    /// `tenantModule`'s id, as sent.
    pub install: Option<String>,
    /// C28 (uninstall only).
    pub remove_data: bool,
    /// The apply's digest.
    pub plan_digest: Option<String>,
    /// The apply's consent to destructive steps.
    pub allow_destructive: bool,
}

fn invalid(detail: impl Into<String>, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn relationship(relationships: &Map<String, Value>, name: &str, kind: &str) -> Result<Option<String>, ApiError> {
    let Some(value) = relationships.get(name) else {
        return Ok(None);
    };
    let pointer = format!("/data/relationships/{name}/data");
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(format!("{name} needs a resource identifier"), &pointer))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(invalid(format!("{name} must be a {kind}"), &format!("{pointer}/type")));
    }
    let id = data
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{name} needs an id"), &format!("{pointer}/id")))?;
    Ok(Some(id.to_owned()))
}

/// Parses a `tenant-module-plans` (`apply: false`) or `tenant-module-applies` body: the operation,
/// the relationships its rules name, `removeData`, and an apply's `planDigest` and
/// `allowDestructive`. Anything else is `400 INVALID_PAYLOAD` at its pointer.
///
/// # Errors
/// `400` for a body that is not such a document.
pub fn parse(bytes: &[u8], apply: bool) -> Result<PlanRequest, ApiError> {
    let kind = if apply { installs::APPLIES } else { installs::PLANS };
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(invalid(format!("The type must be {kind}"), "/data/type"));
    }
    if let Some(name) = data
        .keys()
        .find(|name| !matches!(name.as_str(), "type" | "attributes" | "relationships"))
    {
        return Err(invalid(format!("{kind} takes no {name}"), &format!("/data/{name}")));
    }
    let empty = Map::new();
    let attributes = match data.get("attributes") {
        Some(value) => value
            .as_object()
            .ok_or_else(|| invalid("The attributes are not an object", "/data/attributes"))?,
        None => &empty,
    };
    let allowed: &[&str] = if apply {
        &["operation", "removeData", "planDigest", "allowDestructive"]
    } else {
        &["operation", "removeData"]
    };
    if let Some(name) = attributes.keys().find(|name| !allowed.contains(&name.as_str())) {
        return Err(invalid(
            format!("{kind} takes no attribute {name}"),
            &format!("/data/attributes/{name}"),
        ));
    }
    let operation = attributes
        .get("operation")
        .and_then(Value::as_str)
        .and_then(Operation::parse)
        .ok_or_else(|| {
            invalid(
                "operation is install, upgrade or uninstall",
                "/data/attributes/operation",
            )
        })?;
    let flag = |name: &str| -> Result<bool, ApiError> {
        match attributes.get(name) {
            None => Ok(false),
            Some(Value::Bool(value)) => Ok(*value),
            Some(_) => Err(invalid(
                format!("{name} is a boolean"),
                &format!("/data/attributes/{name}"),
            )),
        }
    };
    let remove_data = flag("removeData")?;
    let allow_destructive = flag("allowDestructive")?;
    if attributes.contains_key("removeData") && operation != Operation::Uninstall {
        return Err(invalid("removeData is an uninstall's", "/data/attributes/removeData"));
    }
    let plan_digest = match attributes.get("planDigest") {
        None if apply => return Err(invalid("An apply needs planDigest", "/data/attributes/planDigest")),
        None => None,
        Some(Value::String(digest)) => Some(digest.clone()),
        Some(_) => return Err(invalid("planDigest is a string", "/data/attributes/planDigest")),
    };
    let relationships = match data.get("relationships") {
        Some(value) => value
            .as_object()
            .ok_or_else(|| invalid("The relationships are not an object", "/data/relationships"))?,
        None => &empty,
    };
    if let Some(name) = relationships
        .keys()
        .find(|name| !matches!(name.as_str(), "moduleVersion" | "tenantModule"))
    {
        return Err(invalid(
            format!("{kind} has no relationship {name}"),
            &format!("/data/relationships/{name}"),
        ));
    }
    let version = relationship(relationships, "moduleVersion", crate::api::TYPE)?;
    let install = relationship(relationships, "tenantModule", installs::TYPE)?;
    let (needs_version, needs_install) = match operation {
        Operation::Install => (true, false),
        Operation::Upgrade => (true, true),
        Operation::Uninstall => (false, true),
    };
    if needs_version != version.is_some() {
        let detail = if needs_version {
            format!("An {} names moduleVersion", operation.as_str())
        } else {
            "An uninstall names no moduleVersion".to_owned()
        };
        return Err(invalid(detail, "/data/relationships/moduleVersion"));
    }
    if needs_install != install.is_some() {
        let detail = if needs_install {
            format!("An {} names tenantModule", operation.as_str())
        } else {
            "An install names no tenantModule".to_owned()
        };
        return Err(invalid(detail, "/data/relationships/tenantModule"));
    }
    Ok(PlanRequest {
        operation,
        version,
        install,
        remove_data,
        plan_digest,
        allow_destructive,
    })
}

// ---------------------------------------------------------------------------------------------
// The package as a tree (C6, C7).

/// The package's items, where each came from, and the files it may not hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Items {
    /// By node, each in item form.
    pub items: BTreeMap<NodeId, Map<String, Value>>,
    /// Each item's package path.
    pub files: BTreeMap<NodeId, String>,
    /// C7's and C10's refusals of files and rows.
    pub blockers: Vec<Finding>,
}

/// The types a package's tree files write (`records/<type>.json`), before the type checks.
pub fn kinds(files: &[TreeFile]) -> Vec<String> {
    files
        .iter()
        .filter_map(|file| {
            file.path
                .strip_prefix("records/")
                .and_then(|rest| rest.strip_suffix(".json"))
                .filter(|kind| !kind.contains('/'))
                .map(str::to_owned)
        })
        .collect()
}

/// `acc-example` → `ACC_EXAMPLE__` (C7).
pub fn permission_prefix(module_id: &str) -> String {
    format!("{}__", module_id.to_uppercase().replace('-', "_"))
}

fn row_finding(code: &'static str, detail: String, kind: &str, key: &str, file: &str) -> Finding {
    Finding::new(code, detail).with_meta(json!({"type": kind, "key": key, "file": file}))
}

/// C7's rule for a permission row a module defines; the refusal's detail, if any.
fn module_permission_problem(prefix: &str, key: &str, row: &Map<String, Value>) -> Option<String> {
    if !key.starts_with(prefix) || key.len() == prefix.len() {
        return Some(format!("A module's permission is named {prefix}<NAME>"));
    }
    let empty = |name: &str| match row.get(name) {
        None | Some(Value::Null) => true,
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    };
    if !empty("dataActions") {
        return Some("A module's permission has no dataActions".to_owned());
    }
    if !empty("copies") {
        return Some("A module's permission has no copies".to_owned());
    }
    if row.get("platformOnly").and_then(Value::as_bool) == Some(true) {
        return Some("A module's permission is not platformOnly".to_owned());
    }
    if row.get("serviceGrantable").and_then(Value::as_bool) == Some(false) {
        return Some("A module's permission is serviceGrantable".to_owned());
    }
    None
}

/// The grants of system permissions a module package may hold (kn-dev spec p5/14 C7): a module
/// grants only a permission its own package declares, in its own namespace and not
/// `setupGrade`, so a package never widens what a profile may do beyond the module's own routes.
/// The rows are written as the module host, which the built-in profiles' lock admits (it binds
/// API callers); an uninstall removes them with the package's other rows.
pub const SYSTEM_GRANTS: &str = "profile-system-permissions";

/// The names of the permissions the package's `records/permissions.json` declares that a
/// package grant may name: in the module's namespace and not `setupGrade`.
fn grantable_own_permissions(files: &[TreeFile], prefix: &str) -> BTreeSet<String> {
    files
        .iter()
        .filter(|file| file.path == format!("records/{}.json", installs::PERMISSIONS))
        .filter_map(|file| serde_json::from_str::<Value>(&file.content).ok())
        .filter_map(|document| document.get("records").and_then(Value::as_array).cloned())
        .flatten()
        .filter(|row| row.get("setupGrade").and_then(Value::as_bool) != Some(true))
        .filter_map(|row| row.get("name").and_then(Value::as_str).map(str::to_owned))
        .filter(|name| name.starts_with(prefix) && name.len() > prefix.len())
        .collect()
}

fn module_grant_problem(prefix: &str, own: &BTreeSet<String>, row: &Map<String, Value>) -> Option<String> {
    let name = row.get("permissionName").and_then(Value::as_str).unwrap_or_default();
    (!own.contains(name))
        .then(|| format!("A module package grants only a permission it declares, named {prefix}<NAME>, not setupGrade"))
}

/// Kn-dev spec p4/08 C13: the namespace of a module's UI rows. A component's `key` and a view's,
/// route's and slot assignment's `name` start `<moduleId>.`; a message's `key` starts
/// `module.<moduleId>.`; a route's `path` is `/m/<moduleId>` or below it. The refusal's detail, if
/// any. Other types have no namespace rule here.
pub fn module_name_problem(kind: &str, row: &Map<String, Value>, module_id: &str) -> Option<String> {
    let text = |field: &str| row.get(field).and_then(Value::as_str).unwrap_or_default();
    let under = |name: &str, prefix: &str| name.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty());
    let dotted = format!("{module_id}.");
    match kind {
        "components" => (!under(text("key"), &dotted)).then(|| format!("A module's component key starts {dotted}")),
        "ui-views" | "ui-slot-assignments" => {
            (!under(text("name"), &dotted)).then(|| format!("A module's {kind} name starts {dotted}"))
        }
        "ui-routes" => {
            if !under(text("name"), &dotted) {
                return Some(format!("A module's route name starts {dotted}"));
            }
            let root = format!("/m/{module_id}");
            let path = text("path");
            let inside = path == root || path.strip_prefix(&root).is_some_and(|rest| rest.starts_with('/'));
            (!inside).then(|| format!("A module's route path is {root} or below it"))
        }
        "ui-messages" => {
            let prefix = format!("{}{module_id}.", core_metadata::ui_messages::MODULE_PREFIX);
            (!under(text("key"), &prefix)).then(|| format!("A module's message key starts {prefix}"))
        }
        _ => None,
    }
}

/// The types a module package's rows of are written as the module host (C7, C29): every config
/// type whose collection says `moduleWrite: host`, read from the catalog, so an uninstall or an
/// upgrade that drops a type's last row removes it as the writer that created it. A module's
/// grants of its own permissions ([`SYSTEM_GRANTS`]) are written the same way.
pub fn host_types(types: &ConfigTypes) -> BTreeSet<String> {
    types
        .names()
        .filter(|name| {
            *name == SYSTEM_GRANTS
                || types
                    .collection(name)
                    .is_some_and(|c| c.spec.module_write == Some(ModuleWrite::Host))
        })
        .map(str::to_owned)
        .collect()
}

/// The package's `records/<type>.json` files as config items (C6) under C7's allowlist: a
/// `moduleWrite` type only, never `collections/*.json` (system definitions) or a user collection's
/// records (data), and a permission only in the module's own namespace. `module-routes.json` is
/// the routes contributor's (spec p4/06 C5); the edge's `routes.json` is never a module's (C2).
pub fn items(files: &[TreeFile], module_id: &str, types: &ConfigTypes) -> Items {
    let mut out = Items::default();
    let prefix = permission_prefix(module_id);
    let own = grantable_own_permissions(files, &prefix);
    for file in files {
        let path = file.path.as_str();
        // `module-settings.json` is the settings contributor's (kn-dev spec p4/04 C19).
        if path == "package.json" || path == crate::module_settings::FILE {
            continue;
        }
        // The routes contributor serves it (spec p4/06 C5).
        if core_model::package::MODULE_FILES.contains(&path) {
            continue;
        }
        let Some(kind) = path
            .strip_prefix("records/")
            .and_then(|rest| rest.strip_suffix(".json"))
            .filter(|kind| !kind.contains('/'))
        else {
            out.blockers.push(
                Finding::new(
                    "PACKAGE_TYPE_NOT_ALLOWED",
                    format!("A module package cannot hold {path}"),
                )
                .with_meta(json!({"file": path})),
            );
            continue;
        };
        let writer = types
            .collection(kind)
            .and_then(|c| c.spec.module_write)
            .or_else(|| (kind == SYSTEM_GRANTS).then_some(ModuleWrite::Host));
        let (Some(collection), Some(_)) = (types.collection(kind), writer) else {
            out.blockers.push(
                Finding::new(
                    "PACKAGE_TYPE_NOT_ALLOWED",
                    format!("A module package cannot write {kind}"),
                )
                .with_meta(json!({"type": kind, "file": path})),
            );
            continue;
        };
        let rows = serde_json::from_str::<Value>(&file.content)
            .ok()
            .and_then(|v| v.get("records").and_then(Value::as_array).cloned());
        let Some(rows) = rows else {
            out.blockers.push(
                Finding::new("PACKAGE_TYPE_NOT_ALLOWED", format!("{path} holds no records"))
                    .with_meta(json!({"file": path})),
            );
            continue;
        };
        for row in rows {
            let Value::Object(row) = row else {
                continue;
            };
            let key = core_metadata::natural_key::natural_key(collection, &row, &mut |_, value| {
                value.as_str().map(str::to_owned)
            });
            let Some(key) = key else {
                out.blockers.push(
                    Finding::new("REFERENCE_UNRESOLVED", format!("A row of {path} has no natural key"))
                        .with_meta(json!({"type": kind, "file": path})),
                );
                continue;
            };
            if kind == installs::PERMISSIONS
                && let Some(detail) = module_permission_problem(&prefix, &key, &row)
            {
                out.blockers
                    .push(row_finding("MODULE_PERMISSION_NOT_ALLOWED", detail, kind, &key, path));
                continue;
            }
            if kind == SYSTEM_GRANTS
                && let Some(detail) = module_grant_problem(&prefix, &own, &row)
            {
                out.blockers
                    .push(row_finding("MODULE_PERMISSION_NOT_ALLOWED", detail, kind, &key, path));
                continue;
            }
            if let Some(detail) = module_name_problem(kind, &row, module_id) {
                out.blockers
                    .push(row_finding("MODULE_NAME_NOT_ALLOWED", detail, kind, &key, path));
                continue;
            }
            let node = NodeId::new(kind, &key);
            out.files.insert(node.clone(), path.to_owned());
            out.items.insert(node, row);
        }
    }
    out
}

/// The config type of a validation rule (spec p2/26).
pub const VALIDATION_RULES: &str = "validation-rules";

/// The blocker of a packaged validation rule on a collection the package does not create.
pub const COLLECTION_NOT_OWN: &str = "MODULE_COLLECTION_NOT_OWN";

/// Kn-dev spec p6/01 C9: a packaged validation rule (`moduleWrite: user`) names a collection the
/// same package creates (a row of its `records/collections.json`). A rule on a tenant collection,
/// a system collection or another module's collection would let a module refuse writes to data it
/// does not own, so it is the blocker [`COLLECTION_NOT_OWN`] with `meta.type`, `meta.key`,
/// `meta.file` and `meta.collection`.
pub fn packaged_rules(items: &Items) -> Vec<Finding> {
    let own: BTreeSet<&str> = items
        .items
        .keys()
        .filter(|node| node.kind == installs::COLLECTIONS)
        .map(|node| node.key.as_str())
        .collect();
    items
        .items
        .iter()
        .filter(|(node, _)| node.kind == VALIDATION_RULES)
        .filter_map(|(node, row)| {
            let collection = row.get("collectionId").and_then(Value::as_str).unwrap_or_default();
            if own.contains(collection) {
                return None;
            }
            let file = items.files.get(node).cloned().unwrap_or_default();
            Some(
                Finding::new(
                    COLLECTION_NOT_OWN,
                    format!(
                        "Validation rule {} names {collection}, which this package does not create",
                        node.key
                    ),
                )
                .with_meta(json!({"type": node.kind, "key": node.key, "file": file, "collection": collection})),
            )
        })
        .collect()
}

/// C8: a package row whose provenance is another package's is never adopted or written.
pub fn conflicts(items: &Items, snapshot: &Snapshot, key: &str) -> Vec<Finding> {
    let mut found = Vec::new();
    for node in items.items.keys() {
        let Some(item) = snapshot.items.get(node) else {
            continue;
        };
        let owner = item.provenance.as_str();
        if owner == "tenant" || owner == key {
            continue;
        }
        let file = items.files.get(node).map_or("", String::as_str);
        found.push(
            Finding::new(
                "MODULE_PACKAGE_CONFLICT",
                format!("{} {} belongs to {owner}", node.kind, node.key),
            )
            .with_meta(json!({"type": node.kind, "key": node.key, "file": file, "owner": owner})),
        );
    }
    found
}

// ---------------------------------------------------------------------------------------------
// The catalog C9 reads, and what this install owns (C8).

fn strings(value: Option<&Value>) -> BTreeSet<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn permission_facts(row: &Map<String, Value>) -> grants::PermissionFacts {
    grants::PermissionFacts {
        setup_grade: row.get("setupGrade").and_then(Value::as_bool) == Some(true),
        data_actions: strings(row.get("dataActions")),
        platform_only: row.get("platformOnly").and_then(Value::as_bool) == Some(true),
        service_grantable: row.get("serviceGrantable").and_then(Value::as_bool) != Some(false),
        delegation_grantable: row.get("delegationGrantable").and_then(Value::as_bool) != Some(false),
    }
}

/// The tenant's permissions, collections and fields as the plan reads them (the snapshot's items
/// and the registry's system collections), with the package's own rows laid over them.
pub fn catalog(snapshot: &Snapshot, items: &Items, registry: &core_model::SystemCollectionRegistry) -> Catalog {
    let mut catalog = Catalog::default();
    for collection in registry.collections() {
        catalog.collections.insert(
            collection.name().to_owned(),
            grants::CollectionFacts {
                system: true,
                fields: collection.fields.iter().map(|f| f.name().to_owned()).collect(),
                write_permission: collection.spec.write_permission.clone().unwrap_or_default(),
                writable_by_modules: collection.spec.writable_by == Some(core_model::WritableBy::Modules),
            },
        );
    }
    let forms = snapshot
        .items
        .iter()
        .map(|(node, item)| (node, &item.content))
        .chain(items.items.iter());
    let mut fields: Vec<(String, String)> = Vec::new();
    for (node, form) in forms {
        match node.kind.as_str() {
            installs::PERMISSIONS => {
                catalog.permissions.insert(node.key.clone(), permission_facts(form));
            }
            installs::COLLECTIONS => {
                catalog.collections.entry(node.key.clone()).or_default();
            }
            installs::FIELDS => {
                let collection = form.get("collectionId").and_then(Value::as_str);
                let name = form.get("name").and_then(Value::as_str);
                if let (Some(collection), Some(name)) = (collection, name) {
                    fields.push((collection.to_owned(), name.to_owned()));
                }
            }
            _ => {}
        }
    }
    for (collection, name) in fields {
        if let Some(facts) = catalog.collections.get_mut(&collection)
            && !facts.system
        {
            facts.fields.insert(name);
        }
    }
    catalog
}

/// C8's own rows: what this plan creates, and this install's `CREATED` rows.
pub fn owned(plan: Option<&Plan>, installed: &core_config::bundle::Installed) -> Owned {
    let mut owned = Owned::default();
    let mut add = |node: &NodeId| match node.kind.as_str() {
        installs::PERMISSIONS => {
            owned.permissions.insert(node.key.clone());
        }
        installs::COLLECTIONS => {
            owned.collections.insert(node.key.clone());
        }
        _ => {}
    };
    for (node, row) in &installed.provenance {
        if row.ownership == Ownership::Created {
            add(node);
        }
    }
    for step in plan.map(|p| p.steps.as_slice()).unwrap_or_default() {
        if step.action == Action::Create {
            add(&step.node);
        }
    }
    owned
}

// ---------------------------------------------------------------------------------------------
// The engine's refusals as blockers (C6).

/// The engine's refusal of the tree as blockers naming the file and the key.
pub fn refusal(error: &PlanError, items: &Items, host_types: &BTreeSet<String>) -> Vec<Finding> {
    let file = |node: &NodeId| items.files.get(node).cloned().unwrap_or_default();
    match error {
        PlanError::Unresolved(pairs) => pairs
            .iter()
            .map(|(from, to)| {
                Finding::new(
                    "REFERENCE_UNRESOLVED",
                    format!("{} {} references {} {}, which neither the package nor the tenant has", from.kind, from.key, to.kind, to.key),
                )
                .with_meta(json!({"type": from.kind, "key": from.key, "file": file(from), "target": {"type": to.kind, "key": to.key}}))
            })
            .collect(),
        PlanError::NotWritable(nodes) => nodes
            .iter()
            .map(|node| {
                row_finding(
                    "PACKAGE_TYPE_NOT_ALLOWED",
                    format!("{} {} cannot be written", node.kind, node.key),
                    &node.kind,
                    &node.key,
                    &file(node),
                )
            })
            .collect(),
        // Kn-dev spec p4/08 C18: a host row a surviving row references stays the module's.
        PlanError::InUse { node, dependants } if host_types.contains(&node.kind) => vec![
            Finding::new(
                "MODULE_ROW_IN_USE",
                format!(
                    "{} {} is still used by the tenant's rows: remove them, then plan again",
                    node.kind, node.key
                ),
            )
            .with_meta(json!({
                "type": node.kind,
                "key": node.key,
                "dependants": dependants.iter().map(|d| json!({"type": d.kind, "key": d.key})).collect::<Vec<_>>(),
            })),
        ],
        PlanError::InUse { node, dependants } => vec![
            row_finding(
                "REFERENCE_UNRESOLVED",
                format!("{} {} is still referenced", node.kind, node.key),
                &node.kind,
                &node.key,
                &file(node),
            )
            .with_meta(json!({
                "type": node.kind,
                "key": node.key,
                "file": file(node),
                "dependants": dependants.iter().map(|d| json!({"type": d.kind, "key": d.key})).collect::<Vec<_>>(),
            })),
        ],
        // Kn-dev spec p4/03 C6: a row the engine's tree checks refuse, one blocker per problem at
        // its file. A problem's index is the row's position in `items.items`: the apply builds
        // the engine's files in that order (core-authz `package_apply::desired`).
        PlanError::TreeInvalid(problems) => problems
            .iter()
            .map(|(index, detail)| match items.items.keys().nth(*index) {
                Some(node) => Finding::new("PACKAGE_ROW_INVALID", format!("{} {}: {detail}", node.kind, node.key))
                    .with_meta(json!({"type": node.kind, "key": node.key, "file": file(node), "detail": detail})),
                None => Finding::new("PACKAGE_ROW_INVALID", detail.clone()).with_meta(json!({"detail": detail})),
            })
            .collect(),
        other => vec![Finding::new("REFERENCE_UNRESOLVED", other.to_string())],
    }
}

// ---------------------------------------------------------------------------------------------
// Steps and their decisions (C8, C24, C27).

/// The provenance decision of an engine step.
pub fn decision(action: Action) -> &'static str {
    match action {
        Action::Create => "create",
        Action::Update | Action::Replace | Action::Reset => "update",
        Action::Delete => "delete",
        Action::Adopt => "adopt",
        Action::KeepModified => "keep-modified",
        Action::KeepDeleted => "keep-deleted",
        Action::Orphan => "orphan",
    }
}

/// One step as the plan shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownStep {
    /// The step's action.
    pub action: &'static str,
    /// The item.
    pub node: NodeId,
    /// Its decision.
    pub decision: &'static str,
    /// The desired item form's hash; empty for a delete or an orphan.
    pub item_hash: String,
    /// It loses tenant state.
    pub destructive: bool,
    /// What a delete takes with it: rows that name it by a cascading reference (kn-dev spec
    /// p4/04 C16: a tenant's schedules of a removed job type).
    pub cascade: Vec<NodeId>,
    /// A collection delete's record count (C28): `Some(None)` for a caller who cannot read it.
    pub records: Option<Option<i64>>,
}

/// The item form's hash (spec p2/31 R24's): SHA-256 of its canonical compact JSON, no domain.
pub fn item_hash(form: &Map<String, Value>) -> String {
    hex(&Sha256::digest(
        to_canonical_string(&Value::Object(form.clone())).as_bytes(),
    ))
}

fn hex(bytes: &[u8]) -> String {
    crate::hex(bytes)
}

/// The engine's steps, then a `keep` step for each package item the engine leaves as it is (an
/// unchanged row, an adopted one at an upgrade).
pub fn steps(plan: &Plan, items: &Items) -> Vec<ShownStep> {
    let mut shown: Vec<ShownStep> = plan
        .steps
        .iter()
        .map(|step| {
            let removes = matches!(step.action, Action::Delete | Action::Orphan);
            ShownStep {
                action: step.action.as_str(),
                node: step.node.clone(),
                decision: decision(step.action),
                item_hash: if removes { String::new() } else { step.item_hash.clone() },
                destructive: step.destructive,
                cascade: step.cascade.clone(),
                records: None,
            }
        })
        .collect();
    let stepped: BTreeSet<&NodeId> = plan.steps.iter().map(|s| &s.node).collect();
    let kept: Vec<ShownStep> = items
        .items
        .iter()
        .filter(|(node, _)| !stepped.contains(node))
        .map(|(node, form)| ShownStep {
            action: "keep",
            node: node.clone(),
            decision: "keep",
            item_hash: item_hash(form),
            destructive: false,
            cascade: Vec::new(),
            records: None,
        })
        .collect();
    shown.extend(kept);
    shown
}

/// Why a removal keeps a row (C27): `provenance::removal`'s reason for the row, or the plan's own.
pub fn kept_reason(
    node: &NodeId,
    installed: &core_config::bundle::Installed,
    snapshot: &Snapshot,
    reasons: &BTreeMap<NodeId, &'static str>,
) -> &'static str {
    if let Some(reason) = reasons.get(node) {
        return reason;
    }
    let row = installed.provenance.get(node);
    match row {
        Some(row) if row.ownership == Ownership::Adopted => "adopted",
        Some(row) if row.hash.is_none() => "unverifiable",
        _ if snapshot.items.get(node).is_some_and(|item| item.modified) => "modified",
        Some(_) => "modified",
        None => "adopted",
    }
}

/// The warnings the steps make (C8, C24): `ADOPTED`, `KEPT_TENANT_EDIT`, `KEPT_TENANT_DELETE`,
/// `ORPHANED`, each naming the row.
pub fn step_warnings(shown: &[ShownStep], items: &Items, operation: Operation) -> Vec<Finding> {
    let file = |node: &NodeId| items.files.get(node).cloned();
    shown
        .iter()
        .filter_map(|step| {
            let (code, detail) = match step.decision {
                "adopt" => ("ADOPTED", "The tenant's row is adopted as it is"),
                "keep-modified" => ("KEPT_TENANT_EDIT", "The tenant edited this row: it is kept as it is"),
                "keep-deleted" => ("KEPT_TENANT_DELETE", "The tenant deleted this row: it stays deleted"),
                "orphan" if operation != Operation::Uninstall => {
                    ("ORPHANED", "The new version drops this row: it stays as the tenant's")
                }
                _ => return None,
            };
            let mut meta = json!({"type": step.node.kind, "key": step.node.key});
            if let Some(file) = file(&step.node) {
                meta["file"] = json!(file);
            }
            Some(Finding::new(code, format!("{detail}: {} {}", step.node.kind, step.node.key)).with_meta(meta))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Consent besides the grants (C5, C10, C12).

/// `host:port` of a URL.
pub fn host_port(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    Some(format!("{}:{}", url.host_str()?, url.port_or_known_default()?))
}

/// The base URL's origin (scheme, host, port), the principal token's destination (C25).
pub fn origin(url: Option<&str>) -> Option<String> {
    let url = Url::parse(url?).ok()?;
    Some(url.origin().ascii_serialization())
}

/// Annex B's `consent.egress`: the base URL's host first, then `egress.hosts`, each once.
pub fn egress(manifest: &Value, base_url: Option<&str>) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    if let Some(host) = base_url.and_then(host_port) {
        hosts.push(host);
    }
    for host in manifest
        .pointer("/egress/hosts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !hosts.iter().any(|h| h == host) {
            hosts.push(host.to_owned());
        }
    }
    hosts
}

fn list<'a>(manifest: &'a Value, name: &str) -> &'a [Value] {
    manifest.get(name).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Annex B's `consent.credentials` and their `CREDENTIAL_MISSING` warnings; `present` holds the
/// tenant's credential names.
pub fn credentials(manifest: &Value, present: &BTreeSet<String>) -> (Vec<Value>, Vec<Finding>) {
    let mut shown = Vec::new();
    let mut warnings = Vec::new();
    for (i, entry) in list(manifest, "credentials").iter().enumerate() {
        let key = entry.get("key").and_then(Value::as_str).unwrap_or_default();
        let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
        let held = present.contains(key);
        if !held {
            warnings.push(Finding::at(
                "CREDENTIAL_MISSING",
                format!("No credential named {key} yet"),
                &format!("/credentials/{i}"),
            ));
        }
        shown.push(json!({"key": key, "type": kind, "present": held}));
    }
    (shown, warnings)
}

/// A port a version provides (kn-dev spec p4/07 C3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provided {
    /// The providing module's id.
    pub module: String,
    /// The port.
    pub port: String,
    /// The version it serves, and every version below (C1).
    pub version: u64,
    /// The port's `description`, shown in a requirer's consent.
    pub description: Option<String>,
}

/// The `provides` of a manifest.
pub fn provides(module_id: &str, manifest: &Value) -> Vec<Provided> {
    list(manifest, "provides")
        .iter()
        .filter_map(|entry| {
            Some(Provided {
                module: module_id.to_owned(),
                port: entry.get("port")?.as_str()?.to_owned(),
                version: entry.get("version")?.as_u64()?,
                description: entry.get("description").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect()
}

/// A port an enabled install requires (kn-dev spec p4/07 C5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Required {
    /// The requiring install.
    pub tenant_module: Uuid,
    /// Its module.
    pub module_id: String,
    /// The port.
    pub port: String,
    /// The least version it needs.
    pub version: u64,
    /// Whether it runs without the port.
    pub optional: bool,
}

/// The `requires` of an install's manifest.
pub fn required(tenant_module: Uuid, module_id: &str, manifest: &Value) -> Vec<Required> {
    list(manifest, "requires")
        .iter()
        .filter_map(|entry| {
            Some(Required {
                tenant_module,
                module_id: module_id.to_owned(),
                port: entry.get("port")?.as_str()?.to_owned(),
                version: entry.get("version").and_then(Value::as_u64).unwrap_or(1),
                optional: entry.get("optional").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect()
}

/// Spec p4/03 C12, kn-dev spec p4/07 C3: each `requires` entry with its provider, the module
/// named by the port's namespace (C1, C4), when one of `providers` (the tenant's enabled installs
/// and the non-withdrawn distribution versions) provides the port at the version or later. A
/// required port without one is the blocker `PORT_UNAVAILABLE` at `/requires/<n>`, an optional
/// one its warning. The consent entry is `{port, version, optional, provider, description}`.
pub fn requires(manifest: &Value, providers: &[Provided]) -> (Vec<Value>, Vec<Finding>, Vec<Finding>) {
    let mut shown = Vec::new();
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();
    for (i, entry) in list(manifest, "requires").iter().enumerate() {
        let port = entry.get("port").and_then(Value::as_str).unwrap_or_default();
        let version = entry.get("version").and_then(Value::as_u64).unwrap_or(1);
        let optional = entry.get("optional").and_then(Value::as_bool) == Some(true);
        let namespace = crate::manifest::port_namespace(port);
        let provider = providers
            .iter()
            .find(|p| p.module == namespace && p.port == port && p.version >= version);
        if provider.is_none() {
            let finding = Finding::at(
                "PORT_UNAVAILABLE",
                format!("Nothing provides {port} at version {version} or later"),
                &format!("/requires/{i}"),
            );
            if optional {
                warnings.push(finding);
            } else {
                blockers.push(finding);
            }
        }
        shown.push(json!({
            "port": port,
            "version": version,
            "optional": optional,
            "provider": provider.map(|p| p.module.clone()),
            "description": provider.and_then(|p| p.description.clone()),
        }));
    }
    (shown, blockers, warnings)
}

/// Kn-dev spec p4/07 C5: `MODULE_PORT_IN_USE`. The uninstall plan of a provider (`after` is
/// `None`) is blocked while an enabled install requires, without `optional`, a port the installed
/// version (`before`) provides; the upgrade plan when the new version drops such a port or
/// provides it at a version below the dependant's. `meta.dependants` lists
/// `{tenantModule, moduleId, port, version}`. Disabling is never refused: it is the kill switch.
pub fn in_use(module_id: &str, before: &Value, after: Option<&Value>, dependants: &[Required]) -> Option<Finding> {
    let old = provides(module_id, before);
    let new = after.map(|manifest| provides(module_id, manifest));
    let blocked: Vec<Value> = dependants
        .iter()
        .filter(|d| !d.optional && old.iter().any(|p| p.port == d.port))
        .filter(|d| match &new {
            None => true,
            Some(new) => !new.iter().any(|p| p.port == d.port && p.version >= d.version),
        })
        .map(|d| {
            json!({
                "tenantModule": d.tenant_module.to_string(),
                "moduleId": d.module_id,
                "port": d.port,
                "version": d.version,
            })
        })
        .collect();
    if blocked.is_empty() {
        return None;
    }
    let detail = if after.is_none() {
        "An enabled install requires a port this module provides"
    } else {
        "An enabled install requires a port this version drops or serves at a lower version"
    };
    Some(Finding::new("MODULE_PORT_IN_USE", detail).with_meta(json!({"dependants": blocked})))
}

/// The sentence a registered version's UI carries in its consent and its registration answer
/// (kn-dev spec p4/08 C2): what same-origin code can reach.
pub const UI_DISCLOSURE: &str = "This module's screens run inside Kelta with the full access of whoever opens them, in every workspace that person is signed in to, platform administration included.";

/// The sentence an isolated version's UI carries in its consent (kn-dev spec p4/14 C17, T6,
/// T11): what code in the sealed frame can reach.
pub const ISOLATED_DISCLOSURE: &str = "This module's screens run in a sealed frame, apart from your session. They see only what a view passes them, and whatever a view passes them can reach the module's server. They can call this module's own routes as the person using them. Their code is public: anyone with its address can download it.";

/// `consent.ui` (C5; kn-dev spec p4/08 C2, p4/14 C17): `null` without a `ui`. It lists the
/// package's `components` items in key order with the disclosure of how the UI runs: a registered
/// version's `same-origin`, a tenant version's `isolated`.
pub fn ui(manifest: &Value, ui_sha256: Option<&str>, platform: bool, items: &Items) -> Value {
    let (Some(_), Some(sha256)) = (manifest.get("ui"), ui_sha256) else {
        return Value::Null;
    };
    let components: Vec<Value> = items
        .items
        .iter()
        .filter(|(node, _)| node.kind == "components")
        .map(|(node, row)| {
            json!({
                "key": node.key,
                "displayName": row.get("displayName").cloned().unwrap_or(Value::String(node.key.clone())),
                "placements": row.get("placements").cloned().unwrap_or_else(|| json!([])),
            })
        })
        .collect();
    let (runs, disclosure) = if platform {
        ("same-origin", UI_DISCLOSURE)
    } else {
        ("isolated", ISOLATED_DISCLOSURE)
    };
    json!({
        "sha256": sha256,
        "runs": runs,
        "components": components,
        "disclosure": disclosure,
    })
}

// ---------------------------------------------------------------------------------------------
// Widening (C25).

/// What C25 compares of one version.
#[derive(Clone, Debug, PartialEq)]
pub struct Side<'a> {
    /// The manifest.
    pub manifest: &'a Value,
    /// Its normalized base URL.
    pub base_url: Option<&'a str>,
    /// The UI manifest's digest.
    pub ui_sha256: Option<&'a str>,
    /// `tenant` or `platform`.
    pub source: &'a str,
}

fn widening(kind: &str, pointer: String, before: Value, after: Value) -> Value {
    json!({"kind": kind, "pointer": pointer, "before": before, "after": after})
}

fn rank(visibility: Option<&str>) -> u8 {
    match visibility {
        Some("HIDDEN") => 2,
        Some("READ_ONLY") => 1,
        _ => 0,
    }
}

fn keyed<'a>(manifest: &'a Value, name: &str, key: &str) -> BTreeMap<String, &'a Value> {
    list(manifest, name)
        .iter()
        .filter_map(|entry| Some((entry.get(key)?.as_str()?.to_owned(), entry)))
        .collect()
}

/// C25's grant widenings of `new` over `old`, with pointers under `base`.
fn grant_widening(old: &crate::principals::Grants, new: &crate::principals::Grants, base: &str, out: &mut Vec<Value>) {
    for (i, name) in new.system.iter().enumerate() {
        if !old.system.contains(name) {
            out.push(widening(
                "system",
                format!("{base}/system/{i}"),
                Value::Null,
                json!(name),
            ));
        }
    }
    for (i, object) in new.objects.iter().enumerate() {
        let held: BTreeSet<_> = old
            .objects
            .iter()
            .filter(|o| o.collection == object.collection)
            .flat_map(|o| o.actions.iter().copied())
            .collect();
        if object.actions.iter().any(|a| !held.contains(a)) {
            let before_actions: Vec<&str> = held.iter().map(|a| a.as_str()).collect();
            out.push(widening(
                "object",
                format!("{base}/objects/{i}/actions"),
                if held.is_empty() {
                    Value::Null
                } else {
                    json!({"collection": object.collection, "actions": before_actions})
                },
                json!({
                    "collection": object.collection,
                    "actions": object.actions.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
                }),
            ));
        }
    }
    for field in &old.fields {
        let now = new
            .fields
            .iter()
            .position(|f| f.collection == field.collection && f.field == field.field);
        let after_visibility = now.and_then(|i| new.fields.get(i)).map(|f| f.visibility.as_str());
        if rank(after_visibility) < rank(Some(field.visibility.as_str())) {
            out.push(widening(
                "field",
                now.map_or_else(|| format!("{base}/fields"), |i| format!("{base}/fields/{i}")),
                json!({"collection": field.collection, "field": field.field, "visibility": field.visibility.as_str()}),
                json!({"collection": field.collection, "field": field.field, "visibility": after_visibility}),
            ));
        }
    }
}

/// Kn-dev spec p5/14 C5: `permissions.delegated.userCollections` added, or an action added to it,
/// widens (`kind: object`): every user collection, now and later, gets the new actions.
fn user_collections_widening(before: &Value, after: &Value, out: &mut Vec<Value>) {
    let old = grants::declared_delegated(before).user_collections;
    let new = grants::declared_delegated(after).user_collections;
    if new.iter().any(|action| !old.contains(action)) {
        let words = |actions: &[crate::principals::RecordAction]| json!({"actions": actions.iter().map(|a| a.as_str()).collect::<Vec<_>>()});
        out.push(widening(
            "object",
            "/permissions/delegated/userCollections/actions".to_owned(),
            if old.is_empty() { Value::Null } else { words(&old) },
            words(&new),
        ));
    }
}

/// Kn-dev spec p5/16 C6: an added `permissions.delegated.directActions` widens, as a system
/// grant does.
fn direct_actions_widening(before: &Value, after: &Value, out: &mut Vec<Value>) {
    let old = grants::declared_delegated(before).direct_actions;
    if grants::declared_delegated(after).direct_actions && !old {
        out.push(widening(
            "system",
            "/permissions/delegated/directActions".to_owned(),
            Value::Null,
            json!(true),
        ));
    }
}

/// Kn-dev spec p5/16 C1: whether `entry` differs from `previous` only by turning `direct` off,
/// which narrows: no widening.
fn only_direct_turned_off(previous: &Value, entry: &Value) -> bool {
    let direct = |value: &Value| value.get("direct").and_then(Value::as_bool) == Some(true);
    if !direct(previous) || direct(entry) {
        return false;
    }
    let without = |value: &Value| {
        let mut value = value.clone();
        if let Some(object) = value.as_object_mut() {
            object.remove("direct");
        }
        value
    };
    without(previous) == without(entry)
}

/// C25: each way `after` gives the module more than `before`, with a pointer into `after`'s
/// manifest.
pub fn widened(before: &Side<'_>, after: &Side<'_>) -> Vec<Value> {
    let mut out = Vec::new();
    grant_widening(
        &grants::declared(before.manifest),
        &grants::declared(after.manifest),
        "/permissions",
        &mut out,
    );
    // Kn-dev spec p5/01 C5: an added delegated system permission or object action, or a delegated
    // field whose visibility relaxes, widens too, at its `/permissions/delegated` pointer.
    grant_widening(
        &grants::declared_delegated(before.manifest),
        &grants::declared_delegated(after.manifest),
        "/permissions/delegated",
        &mut out,
    );
    user_collections_widening(before.manifest, after.manifest, &mut out);
    direct_actions_widening(before.manifest, after.manifest, &mut out);
    for name in ["actions", "jobs", "subscriptions", "hooks", "validators"] {
        let olds = keyed(before.manifest, name, "key");
        for (i, entry) in list(after.manifest, name).iter().enumerate() {
            let key = entry.get("key").and_then(Value::as_str).unwrap_or_default();
            let previous = olds.get(key).copied();
            // Kn-dev spec p5/16 C1: turning `direct` on or changing a direct action's
            // `permission` changes the entry, so it widens; turning `direct` off narrows.
            if previous.is_some_and(|previous| only_direct_turned_off(previous, entry)) {
                continue;
            }
            if previous != Some(entry) {
                out.push(widening(
                    "capability",
                    format!("/{name}/{i}"),
                    previous.cloned().unwrap_or(Value::Null),
                    entry.clone(),
                ));
            }
        }
    }
    let old_provides = keyed(before.manifest, "provides", "port");
    for (i, entry) in list(after.manifest, "provides").iter().enumerate() {
        let port = entry.get("port").and_then(Value::as_str).unwrap_or_default();
        let previous = old_provides.get(port).copied();
        if previous != Some(entry) {
            out.push(widening(
                "capability",
                format!("/provides/{i}"),
                previous.cloned().unwrap_or(Value::Null),
                entry.clone(),
            ));
        }
    }
    let old_hosts = egress(before.manifest, None);
    for (i, host) in list(after.manifest, "egress")
        .iter()
        .chain(
            after
                .manifest
                .pointer("/egress/hosts")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice),
        )
        .enumerate()
    {
        if let Some(host) = host.as_str()
            && !old_hosts.iter().any(|h| h == host)
        {
            out.push(widening(
                "egress",
                format!("/egress/hosts/{i}"),
                Value::Null,
                json!(host),
            ));
        }
    }
    let old_credentials = keyed(before.manifest, "credentials", "key");
    for (i, entry) in list(after.manifest, "credentials").iter().enumerate() {
        let key = entry.get("key").and_then(Value::as_str).unwrap_or_default();
        if !old_credentials.contains_key(key) {
            out.push(widening(
                "credential",
                format!("/credentials/{i}"),
                Value::Null,
                entry.clone(),
            ));
        }
    }
    let old_requires = keyed(before.manifest, "requires", "port");
    for (i, entry) in list(after.manifest, "requires").iter().enumerate() {
        let port = entry.get("port").and_then(Value::as_str).unwrap_or_default();
        if !old_requires.contains_key(port) {
            out.push(widening(
                "requires",
                format!("/requires/{i}"),
                Value::Null,
                entry.clone(),
            ));
        }
    }
    if after.manifest.get("ui").is_some() && after.ui_sha256 != before.ui_sha256 {
        out.push(widening(
            "ui",
            "/ui".to_owned(),
            json!(before.ui_sha256),
            json!(after.ui_sha256),
        ));
    }
    if origin(before.base_url) != origin(after.base_url) {
        out.push(widening(
            "baseUrl",
            "/baseUrl".to_owned(),
            json!(before.base_url),
            json!(after.base_url),
        ));
    }
    if before.source != after.source {
        out.push(widening(
            "source",
            String::new(),
            json!(before.source),
            json!(after.source),
        ));
    }
    out
}

/// Spec p4/06 C6: each way `after`'s `module-routes.json` gives the module's callers more than
/// `before`'s, as `capability` widenings with `file` and a pointer into `after`'s file. A route
/// is matched by its `key`. An added route widens, and so does a route that becomes `public`, a
/// changed `permission`, an added method, a changed `kind`, a changed `path` and a newly listed
/// request header (kn-dev spec p5/14 C4); `before` and
/// `after` hold the members that widen. A removed route or method, a route that stops being
/// `public`, and a changed `timeoutMs` or `maxBodyBytes` do not.
pub fn route_widening(before: Option<&ModuleRoutesFile>, after: Option<&ModuleRoutesFile>) -> Vec<Value> {
    let Some(after) = after else {
        return Vec::new();
    };
    let olds: BTreeMap<&str, &ModuleRoute> = before
        .map(|file| file.routes.iter().map(|route| (route.key.as_str(), route)).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for (n, route) in after.routes.iter().enumerate() {
        let (was, now) = match olds.get(route.key.as_str()) {
            None => {
                let mut now = json!({
                    "key": route.key, "path": route.path, "methods": route.methods, "kind": route.kind,
                    "auth": route.auth(), "permission": route.permission(),
                });
                if let Some(answer) = &route.answer {
                    now["answer"] = crate::routes::answer_json(answer);
                }
                if route.acts_for {
                    now["actsFor"] = json!("caller");
                }
                if !route.request_headers.is_empty() {
                    now["requestHeaders"] = json!(route.request_headers);
                }
                (Value::Null, now)
            }
            Some(old) => {
                let mut was = Map::new();
                let mut now = Map::new();
                let opened = route.access == Access::Public && old.access != Access::Public;
                let regranted = matches!(
                    (&old.access, &route.access),
                    (Access::Required { permission: a }, Access::Required { permission: b }) if a != b
                );
                if opened || regranted {
                    was.insert("auth".into(), json!(old.auth()));
                    was.insert("permission".into(), json!(old.permission()));
                    now.insert("auth".into(), json!(route.auth()));
                    now.insert("permission".into(), json!(route.permission()));
                }
                if route.methods.iter().any(|m| !old.methods.contains(m)) {
                    was.insert("methods".into(), json!(old.methods));
                    now.insert("methods".into(), json!(route.methods));
                }
                if route.kind != old.kind {
                    was.insert("kind".into(), json!(old.kind));
                    now.insert("kind".into(), json!(route.kind));
                }
                if route.path != old.path {
                    was.insert("path".into(), json!(old.path));
                    now.insert("path".into(), json!(route.path));
                }
                // Kn-dev spec p5/01 C5: a route that starts acting for its callers widens.
                if route.acts_for && !old.acts_for {
                    was.insert("actsFor".into(), Value::Null);
                    now.insert("actsFor".into(), json!("caller"));
                }
                // Kn-dev spec p5/14 C4: a request header the route did not list before widens; a
                // removed one does not. Names compare case-insensitively.
                if route
                    .request_headers
                    .iter()
                    .any(|name| !old.request_headers.iter().any(|had| had.eq_ignore_ascii_case(name)))
                {
                    was.insert("requestHeaders".into(), json!(old.request_headers));
                    now.insert("requestHeaders".into(), json!(route.request_headers));
                }
                // Kn-dev spec p4/12 C19: a new redirect answer, or a host it adds, widens at the
                // answer's own pointer; a removed answer or host does not.
                let hosts = |route: &ModuleRoute| route.answer.as_ref().map(|answer| answer.hosts().to_vec());
                if let Some(added) = hosts(route)
                    && added
                        .iter()
                        .any(|host| !hosts(old).is_some_and(|had| had.contains(host)))
                {
                    let mut entry = widening(
                        "capability",
                        format!("/routes/{n}/answer"),
                        json!(old.answer.as_ref().map(crate::routes::answer_json)),
                        json!(route.answer.as_ref().map(crate::routes::answer_json)),
                    );
                    entry["file"] = json!(MODULE_ROUTES);
                    out.push(entry);
                }
                if now.is_empty() {
                    continue;
                }
                (Value::Object(was), Value::Object(now))
            }
        };
        let mut entry = widening("capability", format!("/routes/{n}"), was, now);
        entry["file"] = json!(MODULE_ROUTES);
        out.push(entry);
    }
    out
}

/// The config types of the embedded core package, for tests of the plan's package items.
#[cfg(test)]
pub(crate) fn core_types() -> ConfigTypes {
    use core_model::package::{CORE_FILES, CORE_VERSION};
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    #[allow(clippy::unwrap_used)]
    let registry = core_model::SystemCollectionRegistry::build(
        core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap(),
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    ConfigTypes::new(std::sync::Arc::new(registry))
}

// ---------------------------------------------------------------------------------------------
// The digest (C13) and the document (Annex B).

/// The target version as the digest names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRef {
    /// Its id.
    pub id: Uuid,
    /// Its manifest digest.
    pub manifest_sha256: String,
    /// Its package digest.
    pub package_sha256: String,
}

/// The install as the digest names it.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallRef {
    /// Its id.
    pub id: Uuid,
    /// Its version.
    pub version: String,
    /// Enabled.
    pub enabled: bool,
    /// Its stored `grants`.
    pub grants: Value,
    /// Its stored delegated grants (kn-dev spec p5/01 C4), when it has any.
    pub delegated_grants: Option<Value>,
}

/// C13: the lower-case hex SHA-256 of [`DOMAIN`] and the canonical compact JSON of `input`.
pub fn digest(input: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(to_canonical_string(input).as_bytes());
    hex(&hasher.finalize())
}

/// Everything a plan document is made of.
#[derive(Clone, Debug)]
pub struct Assembly<'a> {
    /// The tenant.
    pub tenant_id: Uuid,
    /// What is planned.
    pub operation: Operation,
    /// The module.
    pub module_id: &'a str,
    /// The installed version, none for an install.
    pub from_version: Option<&'a str>,
    /// The target version, none for an uninstall.
    pub to_version: Option<&'a str>,
    /// The target (install, upgrade).
    pub version: Option<VersionRef>,
    /// The install (upgrade, uninstall).
    pub install: Option<InstallRef>,
    /// C28.
    pub remove_data: bool,
    /// Annex B's `consent`, null for an uninstall.
    pub consent: Value,
    /// The steps.
    pub steps: Vec<ShownStep>,
    /// Spec p2/31 R21's section as `{change, type, key}`.
    pub access: Vec<Value>,
    /// `package.adopted`, `package.kept`, `package.dataStays`.
    pub adopted: Vec<Value>,
    /// See [`Assembly::adopted`].
    pub kept: Vec<Value>,
    /// See [`Assembly::adopted`].
    pub data_stays: Value,
    /// Every blocker, the caller-bound ones included.
    pub blockers: Vec<Finding>,
    /// The warnings.
    pub warnings: Vec<Finding>,
    /// Nothing to write.
    pub empty: bool,
    /// The `settings` section (kn-dev spec p4/04 C20). It is outside the digest: an apply
    /// recomputes it, and a value the target refuses is a blocker there too.
    pub settings: Vec<Value>,
    /// The install's dead letters an uninstall deletes (kn-dev spec p4/05 C19); `0` otherwise.
    pub dead_letters: i64,
    /// The `user-entitlements` rows the module wrote that this plan deletes: an uninstall, or an
    /// upgrade whose consent drops every write grant on the collection (kn-dev spec p4/13 C3);
    /// `0` otherwise.
    pub entitlement_rows: i64,
}

/// The collection of an install's dead letters (kn-dev spec p4/05 C17).
pub const DEAD_LETTERS: &str = "tenant-module-dead-letters";

/// The collection of a member's entitlements (kn-dev spec p4/13 C1).
pub const USER_ENTITLEMENTS: &str = "user-entitlements";

/// A finished plan.
#[derive(Clone, Debug)]
pub struct Document {
    /// C13's digest.
    pub digest: String,
    /// Annex B's attributes.
    pub attributes: Value,
}

impl Assembly<'_> {
    /// The digest's input (kn-protocol `tenant-module-plan.v1` `digestInput`).
    pub fn digest_input(&self) -> Value {
        // The dead letters' count moves while a plan waits; their presence is what is consented to.
        let destructive: Vec<Value> = self
            .destructive()
            .into_iter()
            .map(|mut entry| {
                if let Some(entry) = entry.as_object_mut() {
                    entry.remove("count");
                }
                entry
            })
            .collect();
        json!({
            "tenantId": self.tenant_id,
            "operation": self.operation.as_str(),
            "version": self.version.as_ref().map(|v| json!({
                "id": v.id,
                "manifestSha256": v.manifest_sha256,
                "packageSha256": v.package_sha256,
            })),
            "install": self.install.as_ref().map(|i| {
                let mut install = json!({
                    "id": i.id,
                    "version": i.version,
                    "enabled": i.enabled,
                    "grantsDigest": grants::grants_digest(&i.grants),
                });
                // Kn-dev spec p5/01 C4: an install's delegated grants join the digest as its
                // grants do; an install with none keeps spec p4/03's input.
                if let Some(delegated) = &i.delegated_grants {
                    install["delegatedGrantsDigest"] = json!(grants::grants_digest(delegated));
                }
                install
            }),
            "removeData": self.remove_data,
            "consent": self.consent,
            "steps": self.steps.iter().map(|s| json!({
                "action": s.action,
                "type": s.node.kind,
                "key": s.node.key,
                "decision": s.decision,
                "itemHash": s.item_hash,
            })).collect::<Vec<_>>(),
            "access": self.access,
            "destructive": destructive,
            "blockers": self
                .blockers
                .iter()
                .filter(|b| !b.caller_bound())
                .map(Finding::to_json)
                .collect::<Vec<_>>(),
        })
    }

    /// The steps that lose tenant state, as `{type, key}`.
    pub fn destructive(&self) -> Vec<Value> {
        let deleted: BTreeSet<&NodeId> = self
            .steps
            .iter()
            .filter(|s| s.decision == "delete")
            .map(|s| &s.node)
            .collect();
        let mut listed: BTreeSet<&NodeId> = BTreeSet::new();
        let mut out = Vec::new();
        for step in self.steps.iter().filter(|s| s.destructive) {
            // A cascade member with no delete step of its own is a row the tenant added or
            // kept: it goes with the row it names (kn-dev spec p4/04 C16).
            let members = step.cascade.iter().filter(|m| !deleted.contains(m));
            for node in std::iter::once(&step.node).chain(members) {
                if listed.insert(node) {
                    out.push(json!({"type": node.kind, "key": node.key}));
                }
            }
        }
        // Kn-dev spec p4/05 C19: an uninstall deletes the install's dead letters.
        if let (Operation::Uninstall, Some(install)) = (self.operation, &self.install)
            && self.dead_letters > 0
        {
            out.push(json!({"type": DEAD_LETTERS, "key": install.id, "count": self.dead_letters}));
        }
        // Kn-dev spec p4/13 C3: the rows a module wrote go when it no longer holds the write grant.
        if self.entitlement_rows > 0 {
            out.push(json!({"type": USER_ENTITLEMENTS, "key": self.module_id, "count": self.entitlement_rows}));
        }
        out
    }

    /// The digest and Annex B's attributes.
    pub fn finish(&self) -> Document {
        let digest = digest(&self.digest_input());
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(|s| {
                let mut step = json!({
                    "action": s.action,
                    "type": s.node.kind,
                    "key": s.node.key,
                    "decision": s.decision,
                });
                if let Some(records) = s.records {
                    step["records"] = json!(records);
                }
                step
            })
            .collect();
        let attributes = json!({
            "operation": self.operation.as_str(),
            "digest": digest,
            "moduleId": self.module_id,
            "fromVersion": self.from_version,
            "toVersion": self.to_version,
            "empty": self.empty,
            "consent": self.consent,
            "package": {
                "steps": steps,
                "adopted": self.adopted,
                "kept": self.kept,
                "dataStays": self.data_stays,
            },
            "access": self.access,
            "destructive": self.destructive(),
            "blockers": self.blockers.iter().map(Finding::to_json).collect::<Vec<_>>(),
            "warnings": self.warnings.iter().map(Finding::to_json).collect::<Vec<_>>(),
            "settings": self.settings,
        });
        Document { digest, attributes }
    }
}

/// The counts an apply row records (Annex A): per decision.
pub fn counts(steps: &[ShownStep]) -> Value {
    let mut counts: BTreeMap<&str, u64> = ["create", "update", "adopt", "delete", "keep", "orphan"]
        .into_iter()
        .map(|k| (k, 0))
        .collect();
    for step in steps {
        let bucket = match step.decision {
            "keep-modified" | "keep-deleted" => "keep",
            other => other,
        };
        if let Some(n) = counts.get_mut(bucket) {
            *n += 1;
        }
    }
    json!(counts)
}

/// A version's module-declared grants for the principal (the consented ones; `API_ACCESS` is
/// added by the principal's functions).
pub fn principal_grants(manifest: &Value) -> Grants {
    grants::declared(manifest)
}

#[cfg(test)]
mod tests;

// ---- Kn-dev spec p4/08 C17: no breaking change under a kept key ----

/// The contract members of a component descriptor (spec p2/09 K8).
pub const CONTRACT_MEMBERS: [&str; 5] = ["propsSchema", "events", "slots", "placements", "testIds"];

/// What changed between two descriptors of one key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compat {
    /// The contract members that differ by canonical value.
    pub changed: Vec<&'static str>,
    /// Each breaking change, as a sentence.
    pub breaking: Vec<String>,
}

impl Compat {
    /// A module upgrade's rule: blocked when the contract changed without a higher `version`, or
    /// on any breaking change.
    pub fn blocked(&self, before: &Map<String, Value>, after: &Map<String, Value>) -> bool {
        let version = |row: &Map<String, Value>| {
            row.get("version")
                .and_then(Value::as_str)
                .and_then(|v| semver::Version::parse(v).ok())
        };
        let higher = match (version(before), version(after)) {
            (Some(before), Some(after)) => after > before,
            _ => false,
        };
        !self.breaking.is_empty() || (!self.changed.is_empty() && !higher)
    }
}

fn types_of(schema: &Value) -> Option<BTreeSet<String>> {
    match schema.get("type") {
        Some(Value::String(one)) => Some(BTreeSet::from([one.clone()])),
        Some(Value::Array(many)) => Some(many.iter().filter_map(Value::as_str).map(str::to_owned).collect()),
        _ => None,
    }
}

fn names_of<'a>(list: Option<&'a Value>, field: &str) -> Vec<&'a str> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| match item {
            Value::String(name) => Some(name.as_str()),
            other => other.get(field).and_then(Value::as_str),
        })
        .collect()
}

fn prop_changes(before: &Value, after: &Value, path: &str, out: &mut Vec<String>) {
    let required = |schema: &Value| -> BTreeSet<String> {
        names_of(schema.get("required"), "")
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    let (was, now) = (required(before), required(after));
    let props = |schema: &'_ Value| {
        schema
            .get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let (old, new) = (props(before), props(after));
    for (name, old_schema) in &old {
        let dotted = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}.{name}")
        };
        let Some(new_schema) = new.get(name) else {
            out.push(format!("prop {dotted} removed"));
            continue;
        };
        if now.contains(name) && !was.contains(name) {
            out.push(format!("prop {dotted} newly required"));
        }
        let (old_enum, new_enum) = (old_schema.get("enum"), new_schema.get("enum"));
        let narrowed_enum = match (old_enum.and_then(Value::as_array), new_enum.and_then(Value::as_array)) {
            (Some(old), Some(new)) => old.iter().any(|value| !new.contains(value)),
            (None, Some(_)) => true,
            _ => false,
        };
        if narrowed_enum {
            out.push(format!("prop {dotted}'s enum narrowed"));
        }
        let narrowed_type = match (types_of(old_schema), types_of(new_schema)) {
            (Some(old), Some(new)) => !old.is_subset(&new),
            (None, Some(_)) => true,
            _ => false,
        };
        if narrowed_type {
            out.push(format!("prop {dotted}'s type narrowed"));
        }
        prop_changes(old_schema, new_schema, &dotted, out);
    }
    for name in now.difference(&was) {
        if !old.contains_key(name) && path.is_empty() && new.contains_key(name) {
            // A new prop that is required at once.
            out.push(format!("prop {name} newly required"));
        }
    }
}

/// C17 (spec p2/09 K8's rules, kn-protocol's `component-compat-vectors.json`): the changes from
/// `before` to `after`, two descriptors of one key.
pub fn component_compat(before: &Map<String, Value>, after: &Map<String, Value>) -> Compat {
    let mut compat = Compat::default();
    for member in CONTRACT_MEMBERS {
        if before.get(member) != after.get(member) {
            compat.changed.push(member);
        }
    }
    let get = |row: &Map<String, Value>, name: &str| row.get(name).cloned().unwrap_or(Value::Null);
    prop_changes(
        &get(before, "propsSchema"),
        &get(after, "propsSchema"),
        "",
        &mut compat.breaking,
    );
    for (member, field, noun) in [
        ("events", "name", "event"),
        ("slots", "name", "slot"),
        ("placements", "", "placement"),
    ] {
        let now = names_of(after.get(member), field);
        for name in names_of(before.get(member), field) {
            if !now.contains(&name) {
                compat.breaking.push(format!("{noun} {name} removed"));
            }
        }
    }
    let (old_ids, new_ids) = (get(before, "testIds"), get(after, "testIds"));
    let now = names_of(new_ids.get("parts"), "id");
    for part in names_of(old_ids.get("parts"), "id") {
        if !now.contains(&part) {
            compat.breaking.push(format!("test-id part {part} removed"));
        }
    }
    let root = |ids: &Value| match ids.get("root") {
        Some(Value::String(root)) => root.clone(),
        _ => "null".to_owned(),
    };
    if old_ids.is_object() && root(&old_ids) != root(&new_ids) {
        compat.breaking.push(format!(
            "root test id changed from {} to {}",
            root(&old_ids),
            root(&new_ids)
        ));
    }
    compat
}

/// C17: each component the installed and the new package both hold, checked; a blocked one is
/// `MODULE_COMPONENT_BREAKING` with `meta.key` and `meta.changes`.
pub fn component_breaking(installed: &Items, next: &Items) -> Vec<Finding> {
    let components = |items: &Items| -> BTreeMap<String, Map<String, Value>> {
        items
            .items
            .iter()
            .filter(|(node, _)| node.kind == "components")
            .map(|(node, row)| (node.key.clone(), row.clone()))
            .collect()
    };
    let (old, new) = (components(installed), components(next));
    let mut out = Vec::new();
    for (key, before) in &old {
        let Some(after) = new.get(key) else {
            continue;
        };
        let compat = component_compat(before, after);
        if compat.blocked(before, after) {
            let changes: Vec<String> = if compat.breaking.is_empty() {
                compat
                    .changed
                    .iter()
                    .map(|member| format!("{member} changed without a higher version"))
                    .collect()
            } else {
                compat.breaking.clone()
            };
            out.push(
                Finding::new(
                    "MODULE_COMPONENT_BREAKING",
                    format!("{key} changes its contract under the same key: {}", changes.join("; ")),
                )
                .with_meta(json!({"key": key, "changes": changes})),
            );
        }
    }
    out
}
