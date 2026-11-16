//! The wasm contributor (kn-dev spec p4/11 → Capabilities in the manifest, Install checks,
//! Compilation): a manifest's `hooks[]`, `validators[]` and `wasmComponents[]` made bindings.
//!
//! - **Plan** ([`plan`]). The tenant checks of `extensions::check_declarations`: a capability
//!   names only user collections the tenant has; its principal's consented grants read every
//!   bound collection, every `reads` collection and every validator `fields` field, and write
//!   every `writes` field; a `writes` field is none the platform keeps to itself
//!   ([`core_model::module_bindings::unwritable`]): `WASM_DECLARATION_INVALID`. No collection
//!   gets more than `wasm.write.max-capabilities-per-collection` capabilities, counting every
//!   running install's and `*`: `WASM_CAPABILITY_LIMIT`. Each capability is a consent entry that
//!   shows its collections, events or operations, `reads` and `writes`, and whether its messages
//!   may disclose what it reads.
//! - **Apply** ([`Wasm`]). One `module_wasm_binding` row per capability and collection of an
//!   install that runs. Install, upgrade and enable replace the install's rows; disable, a failed
//!   settle and uninstall delete them. Every user collection the old or the new rows bind gets
//!   its definition version bumped in the same transaction, so a write on a stale pod reads the
//!   definition again before any guest runs (spec p1/08 C21).
//!
//! The code's own check (`core_wasm::check`) runs at fetch (`crate::fetch`) and again at the
//! plan, in the install API, which has the stored bytes.

use std::collections::{BTreeMap, BTreeSet};

use core_model::module_bindings::{EVERY_COLLECTION, unwritable};
use core_model::{BindingKind, BindingSpec, Collection};
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Contributor, Lifecycle, Planned, Target};
use crate::installs::Finding;
use crate::installs::grants::Catalog;
use crate::principals::{Grants, RecordAction, Visibility};

/// A capability names what its principal may not read or write, or a system collection.
pub const DECLARATION_INVALID: &str = "WASM_DECLARATION_INVALID";
/// The install would bind more capabilities to one collection than the tenant's limit.
pub const CAPABILITY_LIMIT: &str = "WASM_CAPABILITY_LIMIT";

/// A hook's `order` when the manifest names none.
pub const DEFAULT_ORDER: u32 = 1000;

/// One `wasmComponents[]` entry, as the bindings read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Its key.
    pub key: String,
    /// The code's path in the version.
    pub path: String,
    /// The code's SHA-256.
    pub sha256: String,
    /// Its `world`.
    pub world: String,
    /// `type` is `javascript`.
    pub javascript: bool,
    /// `limits.fuel`.
    pub fuel: Option<u64>,
    /// `limits.memoryMiB`.
    pub memory_mib: Option<u64>,
}

/// One `hooks[]` or `validators[]` entry with `runtime: wasm`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capability {
    /// A hook or a validator.
    pub kind: BindingKind,
    /// Its index in its manifest list: the pointer of its findings.
    pub index: usize,
    /// Its key.
    pub key: String,
    /// `collections`: names, or `*` alone.
    pub collections: Vec<String>,
    /// `wasm.component`.
    pub component: String,
    /// A hook's `order`.
    pub order: u32,
    /// The rest.
    pub spec: BindingSpec,
}

impl Capability {
    /// The manifest list it is declared in.
    pub fn list(&self) -> &'static str {
        match self.kind {
            BindingKind::Hook => "hooks",
            BindingKind::Validator => "validators",
        }
    }

    fn pointer(&self) -> String {
        format!("/{}/{}", self.list(), self.index)
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The manifest's wasm components, by key.
pub fn components(manifest: &Value) -> BTreeMap<String, Component> {
    manifest
        .get("wasmComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let key = entry.get("key")?.as_str()?.to_owned();
            Some((
                key.clone(),
                Component {
                    key,
                    path: entry.get("path")?.as_str()?.to_owned(),
                    sha256: entry.get("sha256")?.as_str()?.to_ascii_lowercase(),
                    world: entry.get("world")?.as_str()?.to_owned(),
                    javascript: entry.get("type").and_then(Value::as_str) == Some("javascript"),
                    fuel: entry.pointer("/limits/fuel").and_then(Value::as_u64),
                    memory_mib: entry.pointer("/limits/memoryMiB").and_then(Value::as_u64),
                },
            ))
        })
        .collect()
}

/// The manifest's wasm hooks and validators, in manifest order; an entry with no key or
/// component is skipped (the manifest check refused it).
pub fn declared(manifest: &Value) -> Vec<Capability> {
    let components = components(manifest);
    let mut out = Vec::new();
    for (kind, list) in [(BindingKind::Hook, "hooks"), (BindingKind::Validator, "validators")] {
        let entries = manifest.get(list).and_then(Value::as_array).into_iter().flatten();
        for (index, entry) in entries.enumerate() {
            if entry.get("runtime").and_then(Value::as_str) != Some("wasm") {
                continue;
            }
            let (Some(key), Some(component)) = (
                entry.get("key").and_then(Value::as_str),
                entry.pointer("/wasm/component").and_then(Value::as_str),
            ) else {
                continue;
            };
            let code = components.get(component);
            out.push(Capability {
                kind,
                index,
                key: key.to_owned(),
                collections: strings(entry.get("collections")),
                component: component.to_owned(),
                order: entry
                    .get("order")
                    .and_then(Value::as_u64)
                    .and_then(|order| u32::try_from(order).ok())
                    .unwrap_or(DEFAULT_ORDER),
                spec: BindingSpec {
                    events: strings(entry.get("events")),
                    operations: strings(entry.get("operations")),
                    ignore_failure: entry.get("failurePolicy").and_then(Value::as_str) == Some("ignore"),
                    fields: entry.get("fields").filter(|v| !v.is_null()).map(|v| strings(Some(v))),
                    reads: strings(entry.get("reads")),
                    writes: strings(entry.get("writes")),
                    timeout_ms: entry.get("timeoutMs").and_then(Value::as_u64),
                    fuel: code.and_then(|c| c.fuel),
                    memory_mib: code.and_then(|c| c.memory_mib),
                    world: code.map(|c| c.world.clone()).unwrap_or_default(),
                },
            });
        }
    }
    out
}

/// What the plan knows of the tenant besides its catalog and the consent's grants.
#[derive(Clone, Debug, Default)]
pub struct Tenant {
    /// The tenant's user collections the manifest names, resolved. A collection the package
    /// itself creates is not here yet: its field checks run at every call.
    pub collections: BTreeMap<String, Collection>,
    /// The capabilities every other running install binds, per collection name (`*` included).
    pub bound: BTreeMap<String, u64>,
    /// The tenant's user collection names: what `*` binds now.
    pub user_collections: BTreeSet<String>,
    /// `wasm.write.max-capabilities-per-collection`.
    pub max_per_collection: u64,
    /// Whether guests may create or edit records of a collection (its name): consent then asks
    /// explicitly about what a capability's messages disclose.
    pub guest_writable: BTreeSet<String>,
}

/// The plan of a version's wasm capabilities (R12; → Install checks, the last two codes).
pub fn plan(manifest: &Value, catalog: &Catalog, grants: &Grants, tenant: &Tenant) -> Planned {
    let mut out = Planned::default();
    let actions = |collection: &str, action: RecordAction| {
        grants
            .objects
            .iter()
            .any(|o| o.collection == collection && o.actions.contains(&action))
    };
    let visibility = |collection: &str, field: &str| {
        grants
            .fields
            .iter()
            .find(|f| f.collection == collection && f.field == field)
            .map(|f| f.visibility)
    };
    let invalid = |detail: String, at: &str| Finding::at(DECLARATION_INVALID, detail, at);
    let capabilities = declared(manifest);
    let mut added: BTreeMap<String, u64> = BTreeMap::new();
    for capability in &capabilities {
        let at = capability.pointer();
        let every = capability.collections.iter().any(|c| c == EVERY_COLLECTION);
        let named: Vec<&String> = capability
            .collections
            .iter()
            .filter(|c| c.as_str() != EVERY_COLLECTION)
            .collect();
        for (m, collection) in capability.collections.iter().enumerate() {
            *added.entry(collection.clone()).or_default() += 1;
            if collection == EVERY_COLLECTION {
                continue;
            }
            let at = format!("{at}/collections/{m}");
            match catalog.collections.get(collection) {
                None => out
                    .blockers
                    .push(invalid(format!("No collection named {collection}"), &at)),
                Some(facts) if facts.system => out.blockers.push(invalid(
                    format!("{collection} is a system collection: only user collections bind"),
                    &at,
                )),
                Some(_) if !actions(collection, RecordAction::Read) => out
                    .blockers
                    .push(invalid(format!("The module's grants do not read {collection}"), &at)),
                Some(_) => {}
            }
        }
        for (m, collection) in capability.spec.reads.iter().enumerate() {
            let at = format!("{at}/reads/{m}");
            if !catalog.collections.contains_key(collection) {
                out.blockers
                    .push(invalid(format!("No collection named {collection}"), &at));
            } else if !actions(collection, RecordAction::Read) {
                out.blockers
                    .push(invalid(format!("The module's grants do not read {collection}"), &at));
            }
        }
        for (m, field) in capability.spec.fields.iter().flatten().enumerate() {
            let at = format!("{at}/fields/{m}");
            for collection in &named {
                let known = catalog.collections.get(*collection);
                if known.is_some_and(|facts| !facts.system && !facts.fields.contains(field)) {
                    out.blockers
                        .push(invalid(format!("{collection} has no field named {field}"), &at));
                } else if visibility(collection, field) == Some(Visibility::Hidden) {
                    out.blockers.push(invalid(
                        format!("The module's grants do not read {collection}.{field}"),
                        &at,
                    ));
                }
            }
        }
        for (m, field) in capability.spec.writes.iter().enumerate() {
            let at = format!("{at}/writes/{m}");
            if every {
                // The manifest check refuses `writes` with `*` (`writesOnStar`).
                continue;
            }
            for collection in &named {
                let known = catalog.collections.get(*collection);
                if known.is_some_and(|facts| !facts.system && !facts.fields.contains(field)) {
                    out.blockers
                        .push(invalid(format!("{collection} has no field named {field}"), &at));
                    continue;
                }
                if !actions(collection, RecordAction::Edit) || visibility(collection, field).is_some() {
                    out.blockers.push(invalid(
                        format!("The module's grants do not write {collection}.{field}"),
                        &at,
                    ));
                    continue;
                }
                if let Some(why) = tenant
                    .collections
                    .get(*collection)
                    .and_then(|resolved| unwritable(resolved, field))
                {
                    out.blockers
                        .push(invalid(format!("A hook may not set {collection}.{field}: {why}"), &at));
                }
            }
        }
        let discloses = !capability.spec.reads.is_empty();
        let guests: Vec<&String> = named
            .iter()
            .copied()
            .filter(|c| tenant.guest_writable.contains(*c))
            .collect();
        let mut entry = json!({
            "kind": capability.kind.as_str(),
            "key": capability.key,
            "runtime": "wasm",
            "collections": capability.collections,
            "reads": capability.spec.reads,
            "writes": capability.spec.writes,
            // → What the client sees: the module's messages reach every caller who writes to the
            // bound collections, and may echo what its principal reads.
            "disclosesReads": discloses,
            "guestWritable": guests,
        });
        match capability.kind {
            BindingKind::Hook => {
                entry["events"] = json!(capability.spec.events);
                entry["order"] = json!(capability.order);
                entry["failurePolicy"] = json!(if capability.spec.ignore_failure {
                    "ignore"
                } else {
                    "fail"
                });
            }
            BindingKind::Validator => {
                entry["operations"] = json!(if capability.spec.operations.is_empty() {
                    vec!["create".to_owned(), "update".to_owned()]
                } else {
                    capability.spec.operations.clone()
                });
                entry["fields"] = json!(capability.spec.fields);
            }
        }
        out.capabilities.push(entry);
    }
    // WASM_CAPABILITY_LIMIT: every write runs every capability bound to its collection.
    let star_added = added.get(EVERY_COLLECTION).copied().unwrap_or(0);
    let star_bound = tenant.bound.get(EVERY_COLLECTION).copied().unwrap_or(0);
    let mut over: BTreeSet<&str> = BTreeSet::new();
    let names = added
        .keys()
        .map(String::as_str)
        .filter(|name| *name != EVERY_COLLECTION)
        .chain(
            tenant
                .user_collections
                .iter()
                .map(String::as_str)
                .filter(|_| star_added > 0),
        );
    for name in names {
        let total = added.get(name).copied().unwrap_or(0)
            + tenant.bound.get(name).copied().unwrap_or(0)
            + star_added
            + star_bound;
        if total > tenant.max_per_collection {
            over.insert(name);
        }
    }
    if star_added + star_bound > tenant.max_per_collection && star_added > 0 {
        over.insert(EVERY_COLLECTION);
    }
    for name in over {
        out.blockers.push(
            Finding::at(
                CAPABILITY_LIMIT,
                format!(
                    "{name} would run more than {} module capabilities on every write",
                    tenant.max_per_collection
                ),
                "/hooks",
            )
            .with_meta(json!({"collection": name, "limit": tenant.max_per_collection})),
        );
    }
    out
}

/// The collection names a manifest's capabilities, `reads` and `writes` name: what the plan
/// resolves before [`plan`].
pub fn named_collections(manifest: &Value) -> BTreeSet<String> {
    declared(manifest)
        .into_iter()
        .flat_map(|c| c.collections.into_iter().chain(c.spec.reads))
        .filter(|name| name != EVERY_COLLECTION)
        .collect()
}

const BOUND: &str = "SELECT collection, count(*) FROM module_wasm_binding \
     WHERE tenant_id = $1 AND tenant_module_id IS DISTINCT FROM $2 GROUP BY collection";
const OWN_COLLECTIONS: &str =
    "SELECT DISTINCT collection FROM module_wasm_binding WHERE tenant_id = $1 AND tenant_module_id = $2";
const DELETE_ROWS: &str = "DELETE FROM module_wasm_binding WHERE tenant_id = $1 AND tenant_module_id = $2";
const INSTALL: &str = "SELECT COALESCE(tenant_module_version_id, module_version_id), principal_id \
     FROM tenant_module WHERE tenant_id = $1 AND id = $2";
const INSERT_ROW: &str = "INSERT INTO module_wasm_binding \
     (tenant_id, tenant_module_id, kind, key, collection, module_id, version, version_id, principal_id, component, \
      path, sha256, code_type, run_order, spec, owner) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15::jsonb, $16)";

/// The capabilities every running install but `install` binds, per collection name.
///
/// # Errors
/// The database's.
pub async fn bound(tx: &mut TenantTx<'_>, install: Option<Uuid>) -> Result<BTreeMap<String, u64>, sqlx::Error> {
    let rows: Vec<(String, i64)> = sqlx::query_as(BOUND)
        .bind(tx.tenant().as_uuid())
        .bind(install)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows
        .into_iter()
        .map(|(collection, count)| (collection, u64::try_from(count).unwrap_or_default()))
        .collect())
}

/// The names of the tenant's user collections: what a `*` binding binds now.
///
/// # Errors
/// The database's.
pub async fn user_collections(tx: &mut TenantTx<'_>) -> Result<BTreeSet<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT name FROM collection WHERE tenant_id = $1 AND system_collection IS NOT TRUE",
    )
    .bind(tx.tenant().as_uuid())
    .fetch_all(tx.conn())
    .await?
    .into_iter()
    .collect())
}

/// Bumps the definition version of every user collection a binding to one of `collections`
/// binds: `*` is every user collection of the tenant.
async fn bump(tx: &mut TenantTx<'_>, collections: &BTreeSet<String>) -> Result<(), String> {
    let every = collections.contains(EVERY_COLLECTION);
    let mut ids: BTreeSet<Uuid> = BTreeSet::new();
    if every {
        ids.extend(
            core_storage::definition::bound_collections(tx, EVERY_COLLECTION)
                .await
                .map_err(|e| e.to_string())?,
        );
    } else {
        for collection in collections {
            ids.extend(
                core_storage::definition::bound_collections(tx, collection)
                    .await
                    .map_err(|e| e.to_string())?,
            );
        }
    }
    for id in ids {
        core_storage::definition::bump_version(tx, id)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Replaces the install's rows with the manifest's, or deletes them when it does not run, and
/// bumps every collection the old or the new rows bind.
///
/// # Errors
/// The database's, or an install row that is not there.
pub async fn replace(tx: &mut TenantTx<'_>, target: Target<'_>, runs: bool) -> Result<(), String> {
    let tenant = tx.tenant().as_uuid();
    let fail = |e: sqlx::Error| e.to_string();
    let mut touched: BTreeSet<String> = sqlx::query_scalar(OWN_COLLECTIONS)
        .bind(tenant)
        .bind(target.install_id)
        .fetch_all(tx.conn())
        .await
        .map_err(fail)?
        .into_iter()
        .collect();
    sqlx::query(DELETE_ROWS)
        .bind(tenant)
        .bind(target.install_id)
        .execute(tx.conn())
        .await
        .map_err(fail)?;
    let capabilities = if runs { declared(target.manifest) } else { Vec::new() };
    if !capabilities.is_empty() {
        let components = components(target.manifest);
        let (version_id, principal_id): (Uuid, Uuid) = sqlx::query_as(INSTALL)
            .bind(tenant)
            .bind(target.install_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(fail)?
            .ok_or_else(|| format!("install {} has no row", target.install_id))?;
        let owner = format!("module:{}@{}", target.module_id, target.version);
        for capability in &capabilities {
            let Some(component) = components.get(&capability.component) else {
                continue;
            };
            let spec = serde_json::to_string(&capability.spec).map_err(|e| e.to_string())?;
            for collection in &capability.collections {
                sqlx::query(INSERT_ROW)
                    .bind(tenant)
                    .bind(target.install_id)
                    .bind(capability.kind.as_str())
                    .bind(&capability.key)
                    .bind(collection)
                    .bind(target.module_id)
                    .bind(target.version)
                    .bind(version_id)
                    .bind(principal_id)
                    .bind(&component.key)
                    .bind(&component.path)
                    .bind(&component.sha256)
                    .bind(if component.javascript {
                        "javascript"
                    } else {
                        "component"
                    })
                    .bind(i32::try_from(capability.order).unwrap_or(i32::MAX))
                    .bind(&spec)
                    .bind(&owner)
                    .execute(tx.conn())
                    .await
                    .map_err(fail)?;
                touched.insert(collection.clone());
            }
        }
    }
    bump(tx, &touched).await
}

/// The check of a JavaScript bundle (kn-dev spec p4/11 → JavaScript): the engine's `compile`, in
/// the sandbox, under the tenant's compile limits. The sandbox is kn-core's; this crate only
/// asks. Without one a bundle is refused, so no install claims code nothing can run.
pub trait BundleCheck: Send + Sync {
    /// Compiles `bytes` on the engine for `tenant`: `Ok` when it compiles within the limits and
    /// exports a function, else the refusal with its check code.
    fn bundle<'a>(
        &'a self,
        tenant: kn_db::TenantId,
        bytes: bytes::Bytes,
        view: &'a kn_settings::View,
    ) -> BoxFuture<'a, Result<(), core_wasm::Refusal>>;
}

/// The wasm contributor.
#[derive(Clone, Copy, Debug)]
pub struct Wasm;

impl Contributor for Wasm {
    fn list(&self) -> &'static str {
        "hooks"
    }

    /// The checks need the tenant's collections and the consent: [`plan`] runs beside the list.
    fn plan(&self, _: &Value, _: Lifecycle) -> Planned {
        Planned::default()
    }

    fn apply<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        target: Target<'a>,
        lifecycle: Lifecycle,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        Box::pin(async move {
            let runs = target.runs && !matches!(lifecycle, Lifecycle::Disable | Lifecycle::Uninstall);
            replace(tx, target, runs).await?;
            Ok(Vec::new())
        })
    }
}

#[cfg(test)]
mod tests;
