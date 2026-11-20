//! Test support: a tenant's snapshot from a few rows.

#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;
use std::sync::Arc;

use core_metadata::config::{self, ConfigTypes, NoPlatformRows, PlatformRows, ProvenanceMap, ProvenanceRow, Snapshot};
use core_metadata::graph::NodeId;
use core_metadata::hooks::Hooks;
use core_metadata::store::Record;
use core_model::package::{CORE_FILES, CORE_VERSION};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{Package, SystemCollectionRegistry};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::bundle::Installed;
use crate::plan::{Inputs, Packaged, Packages, Plan, PlanError, compute};
use crate::tree::{Desired, Mode};

pub(crate) fn map(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

pub(crate) fn registry() -> Arc<SystemCollectionRegistry> {
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    Arc::new(SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap())
}

/// [`registry`], with `global-picklists.description` a sidecar of `md` (no core type has one).
pub(crate) fn registry_with_a_sidecar() -> Arc<SystemCollectionRegistry> {
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .map(|(path, text)| {
            if *path != "collections/global-picklists.json" {
                return (*path, *text);
            }
            let mut document: Value = serde_json::from_str(text).unwrap();
            let fields = document["fields"].as_array_mut().unwrap();
            let description = fields.iter_mut().find(|f| f["name"] == "description").unwrap();
            description["sidecar"] = json!({"extension": "md"});
            (*path, &*Box::leak(document.to_string().into_boxed_str()))
        })
        .collect();
    let package = Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    Arc::new(SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap())
}

#[derive(Default)]
pub(crate) struct NoPackages(pub(crate) BTreeMap<NodeId, Packaged>);

impl Packages for NoPackages {
    fn content(&self, _package: &str, node: &NodeId) -> Option<Packaged> {
        self.0.get(node).cloned()
    }
}

/// One tenant's rows.
pub(crate) struct World {
    pub(crate) types: ConfigTypes,
    pub(crate) rows: BTreeMap<String, Vec<Record>>,
    pub(crate) provenance: ProvenanceMap,
    pub(crate) packages: NoPackages,
    pub(crate) tenant: Uuid,
    pub(crate) max_steps: usize,
    ids: BTreeMap<(String, String), Uuid>,
}

impl World {
    pub(crate) fn new() -> Self {
        let mut world = Self {
            types: ConfigTypes::new(registry()),
            rows: BTreeMap::new(),
            provenance: ProvenanceMap::new(),
            packages: NoPackages::default(),
            tenant: Uuid::from_u128(1),
            max_steps: 10_000,
            ids: BTreeMap::new(),
        };
        // The catalog's rows, as the core package installs them: never in a tree.
        for key in ["STRING", "INTEGER", "LOOKUP"] {
            world.row("field-types", key, json!({"key": key, "storageType": key}));
            world.package("field-types", key, "core", false);
        }
        world
    }

    pub(crate) fn id(&self, kind: &str, key: &str) -> Uuid {
        *self.ids.get(&(kind.to_owned(), key.to_owned())).unwrap()
    }

    pub(crate) fn row(&mut self, kind: &str, key: &str, mut record: Value) -> Uuid {
        let id = Uuid::now_v7();
        record["id"] = json!(id.to_string());
        self.ids.insert((kind.to_owned(), key.to_owned()), id);
        self.rows.entry(kind.to_owned()).or_default().push(map(record));
        id
    }

    pub(crate) fn collection(&mut self, name: &str) -> Uuid {
        self.row(
            "collections",
            name,
            json!({"name": name, "displayName": name, "active": true, "ownerScope": "NONE"}),
        )
    }

    pub(crate) fn field(&mut self, collection: &str, name: &str, kind: &str) -> Uuid {
        let parent = self.id("collections", collection);
        self.row(
            "fields",
            &format!("{collection}.{name}"),
            json!({"collectionId": parent.to_string(), "name": name, "columnName": name, "fieldType": kind,
                   "fieldOrder": 0, "active": true}),
        )
    }

    pub(crate) fn lookup(&mut self, collection: &str, name: &str, target: &str) -> Uuid {
        let id = self.field(collection, name, "LOOKUP");
        let target_id = self.id("collections", target);
        let rows = self.rows.get_mut("fields").unwrap();
        let row = rows.last_mut().unwrap();
        row.insert("referenceCollectionId".into(), json!(target_id.to_string()));
        row.insert("referenceTarget".into(), json!(target));
        id
    }

    pub(crate) fn set(&mut self, kind: &str, key: &str, name: &str, value: Value) {
        let id = self.id(kind, key).to_string();
        let rows = self.rows.get_mut(kind).unwrap();
        let row = rows
            .iter_mut()
            .find(|r| r.get("id").and_then(Value::as_str) == Some(id.as_str()))
            .unwrap();
        row.insert(name.to_owned(), value);
    }

    pub(crate) fn package(&mut self, kind: &str, key: &str, package: &str, modified: bool) {
        let id = self.id(kind, key);
        let collection = self.types.collection(kind).unwrap();
        let row = self
            .rows
            .get(kind)
            .unwrap()
            .iter()
            .find(|r| r.get("id").and_then(Value::as_str) == Some(id.to_string().as_str()));
        let hash = core_metadata::provenance::content_hash(collection, row.unwrap());
        self.provenance.insert(
            (kind.to_owned(), id),
            ProvenanceRow {
                package: package.to_owned(),
                hash: Some(if modified { "other".to_owned() } else { hash }),
                ownership: Some(core_metadata::config::Ownership::Created),
            },
        );
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.snapshot_with(&NoPlatformRows)
    }

    pub(crate) fn snapshot_with(&self, platform: &dyn PlatformRows) -> Snapshot {
        config::build(
            &self.types,
            &Hooks::default(),
            platform,
            self.rows.clone(),
            &self.provenance,
        )
    }

    /// The tree an export of this world holds, as file contents by node.
    pub(crate) fn exported(&self) -> BTreeMap<NodeId, Map<String, Value>> {
        self.snapshot()
            .items
            .into_values()
            .filter(|i| i.in_tree)
            .map(|i| (i.node, i.content))
            .collect()
    }

    pub(crate) fn plan(&self, items: BTreeMap<NodeId, Map<String, Value>>, mode: Mode) -> Result<Plan, PlanError> {
        self.plan_with(items, mode, &NoPlatformRows)
    }

    pub(crate) fn plan_with(
        &self,
        items: BTreeMap<NodeId, Map<String, Value>>,
        mode: Mode,
        platform: &dyn PlatformRows,
    ) -> Result<Plan, PlanError> {
        self.plan_full(items, mode, platform, None, std::collections::BTreeSet::new(), None)
    }

    /// A sandbox copy's scoped plan (kn-dev spec p6/03 C18).
    pub(crate) fn plan_scoped(
        &self,
        items: BTreeMap<NodeId, Map<String, Value>>,
        scope: &crate::scope::Scope,
    ) -> Result<Plan, PlanError> {
        self.plan_full(
            items,
            Mode::Full,
            &NoPlatformRows,
            None,
            std::collections::BTreeSet::new(),
            Some(scope),
        )
    }

    /// A merge plan with named deletes (kn-dev spec p5/20 C3).
    pub(crate) fn plan_deletes(
        &self,
        items: BTreeMap<NodeId, Map<String, Value>>,
        deletes: std::collections::BTreeSet<NodeId>,
    ) -> Result<Plan, PlanError> {
        self.plan_full(items, Mode::Merge, &NoPlatformRows, None, deletes, None)
    }

    /// A bundle plan: always `merge` (spec p2/31 R2).
    pub(crate) fn plan_bundle(
        &self,
        items: BTreeMap<NodeId, Map<String, Value>>,
        installed: &Installed,
    ) -> Result<Plan, PlanError> {
        self.plan_full(
            items,
            Mode::Merge,
            &NoPlatformRows,
            Some(installed),
            std::collections::BTreeSet::new(),
            None,
        )
    }

    fn plan_full(
        &self,
        items: BTreeMap<NodeId, Map<String, Value>>,
        mode: Mode,
        platform: &dyn PlatformRows,
        bundle: Option<&Installed>,
        deletes: std::collections::BTreeSet<NodeId>,
        scope: Option<&crate::scope::Scope>,
    ) -> Result<Plan, PlanError> {
        let desired = Desired {
            items,
            mode,
            environment: "default".into(),
            tree_digest: "t".repeat(64),
            external: Vec::new(),
            deletes,
        };
        let snapshot = self.snapshot_with(platform);
        let catalog = self.types.registry().catalog().clone();
        compute(&Inputs {
            tenant: self.tenant,
            types: &self.types,
            catalog: &catalog,
            platform,
            snapshot: &snapshot,
            desired: &desired,
            packages: &self.packages,
            installs: Vec::new(),
            max_steps: self.max_steps,
            bundle,
            scope,
        })
    }
}

pub(crate) fn node(kind: &str, key: &str) -> NodeId {
    NodeId::new(kind, key)
}
