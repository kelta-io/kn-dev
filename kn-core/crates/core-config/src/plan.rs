//! The plan (spec p2/31 R7–R28): the comparison of a hydrated tree with a tenant's snapshot, the
//! steps in R17's order and the digests. Pure: every read is in [`Inputs`], so the plan route and
//! the apply coordinator compute the same value from what their guards hold still.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use core_catalogs::FieldTypeCatalog;
use core_metadata::apply::PublicDdl;
use core_metadata::config::{self, ConfigTypes, Item, Ownership, PlatformRows, Snapshot};
use core_metadata::graph::{Edge, Graph, NodeId, edges_of_item};
use core_metadata::schema::{Annotation, Found, SchemaFrom};
use core_metadata::store;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::spec::{AUDIT_FIELDS, OnDelete};
use core_model::{Collection, Field};
use core_storage::naming::{column_name, is_system_column};
use core_storage::{UserField, plan as storage};
use kn_db::{DdlOp, ReferenceTarget};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::bundle::Installed;
use crate::digest;
use crate::resolve::desired_form;
use crate::tree::{Desired, Mode};

/// Why a plan cannot be made. Each answers as spec p2/31 §7's error of the same name.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PlanError {
    /// `400 INVALID_PAYLOAD`.
    #[error("{0}")]
    Payload(String),
    /// `422 TREE_INVALID`: `(index of the file, what is wrong)`.
    #[error("the tree is invalid")]
    TreeInvalid(Vec<(usize, String)>),
    /// `422 TREE_EMPTY`.
    #[error("a full tree holds no item")]
    TreeEmpty,
    /// `422 OVERLAY_MISMATCH`.
    #[error("the overlay does not match {node} at {pointer}")]
    OverlayMismatch {
        /// The item.
        node: NodeId,
        /// The position.
        pointer: String,
    },
    /// `422 ENV_VALUE_IN_BASE`.
    #[error("{node} holds an environment value at {pointer}")]
    EnvValueInBase {
        /// The item.
        node: NodeId,
        /// The position.
        pointer: String,
    },
    /// `422 ITEM_NOT_WRITABLE`.
    #[error("the tree names items that are not writable")]
    NotWritable(Vec<NodeId>),
    /// `422 REFERENCE_UNRESOLVED`: `(from, to)`.
    #[error("a reference resolves to nothing")]
    Unresolved(Vec<(NodeId, NodeId)>),
    /// `422 REFERENCE_CYCLE`.
    #[error("a required reference cycle")]
    Cycle(Vec<Vec<NodeId>>),
    /// `409 IN_USE`.
    #[error("an item is in use")]
    InUse {
        /// What the plan removes.
        node: NodeId,
        /// What still points at it.
        dependants: Vec<NodeId>,
    },
    /// `409 REPLACE_PUBLIC_REFERENCE`.
    #[error("{0} cannot be replaced: it references a shared table")]
    ReplacePublic(NodeId),
    /// `422 APPLY_LIMIT_EXCEEDED`, naming the setting.
    #[error("limit reached: {0}")]
    Limit(&'static str),
    /// A refusal of an items request (kn-dev spec p5/20 C2, C3): `422` with `code`
    /// (`TREE_INVALID` or `ITEM_NOT_WRITABLE`) and `(pointer into the request, what is wrong)`.
    #[error("the request's items are refused")]
    Items {
        /// The error code.
        code: &'static str,
        /// Each problem at its pointer.
        problems: Vec<(String, String)>,
    },
    /// `409 EXCLUDED_ITEM_IN_CASCADE` (kn-dev spec p6/03 C18): a scoped plan's delete or replace
    /// whose cascade reaches an item the scope leaves out.
    #[error("{node}'s cascade reaches items the sandbox's copy leaves out")]
    ExcludedInCascade {
        /// The delete or replace.
        node: NodeId,
        /// The excluded items its cascade reaches.
        dependants: Vec<NodeId>,
    },
}

/// What a row's packaged content is, for a `reset` (R23).
#[derive(Clone, Debug, PartialEq)]
pub struct Packaged {
    /// The item form.
    pub form: Map<String, Value>,
    /// The package's key.
    pub package: String,
    /// The package's version.
    pub version: String,
}

/// Reads the embedded packages.
pub trait Packages: Send + Sync {
    /// The packaged content of `node`, in `package`; `None` when this binary does not hold it.
    fn content(&self, package: &str, node: &NodeId) -> Option<Packaged>;
}

/// Everything a plan reads.
pub struct Inputs<'a> {
    /// The tenant.
    pub tenant: Uuid,
    /// The config types.
    pub types: &'a ConfigTypes,
    /// The tenant's field-type catalog, read in the transaction.
    pub catalog: &'a FieldTypeCatalog,
    /// The platform rows.
    pub platform: &'a dyn PlatformRows,
    /// The target.
    pub snapshot: &'a Snapshot,
    /// The tree.
    pub desired: &'a Desired,
    /// Packaged content.
    pub packages: &'a dyn Packages,
    /// `package_install` as `{key, version, hash}`, sorted.
    pub installs: Vec<Value>,
    /// `config.apply.max-steps`.
    pub max_steps: usize,
    /// A bundle install (spec p2/36): items are decided by its provenance.
    pub bundle: Option<&'a Installed>,
    /// A sandbox copy's scope (kn-dev spec p6/03 C18): the comparison leaves its items out and the
    /// digest binds it. `None` on every other plan.
    pub scope: Option<&'a crate::scope::Scope>,
}

/// A step's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    /// Not in the target.
    Create,
    /// In the target, differs, no replace-on-change attribute changed.
    Update,
    /// Deleted and created again.
    Replace,
    /// In the target, not in a `full` tree.
    Delete,
    /// A modified package row a `full` tree lacks.
    Reset,
    /// A bundle item present without provenance: only its provenance row is written (p2/36 R6).
    Adopt,
    /// A bundle item the tenant changed: nothing is written.
    KeepModified,
    /// A bundle item the tenant deleted: never re-created.
    KeepDeleted,
    /// An item the installed version had, the new one lacks and that is kept: its provenance
    /// row is dropped, so it becomes the tenant's (p2/36 R7).
    Orphan,
}

impl Action {
    /// The wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Create => "create",
            Action::Update => "update",
            Action::Replace => "replace",
            Action::Delete => "delete",
            Action::Reset => "reset",
            Action::Adopt => "adopt",
            Action::KeepModified => "keep-modified",
            Action::KeepDeleted => "keep-deleted",
            Action::Orphan => "orphan",
        }
    }

    /// Whether a step of this action writes anything: the two `keep-` decisions do not.
    pub fn writes(self) -> bool {
        !matches!(self, Action::KeepModified | Action::KeepDeleted)
    }
}

/// One DDL operation as the plan shows it. `count` is outside the digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DdlLine {
    /// The closed `DdlOp` name.
    pub op: String,
    /// The table.
    pub table: Option<String>,
    /// The column.
    pub column: Option<String>,
    /// Records affected now.
    pub count: Option<i64>,
}

/// One attribute's change (R26).
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The JSON pointer.
    pub pointer: String,
    /// Absent when the attribute was not set.
    pub before: Option<Value>,
    /// Absent when the attribute is cleared.
    pub after: Option<Value>,
}

/// One entry of the plan's `access` section (R21).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessEntry {
    /// `added`, `removed` or `changed`.
    pub change: &'static str,
    /// The item.
    pub node: NodeId,
    /// Removal of a `HIDDEN` or restricting row.
    pub widens: bool,
    /// The `x-kn-access` attributes changed.
    pub attributes: Vec<String>,
}

/// One planned step.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The action.
    pub action: Action,
    /// The item.
    pub node: NodeId,
    /// R17's order group.
    pub phase: u8,
    /// The hash of the desired item form; empty for a delete.
    pub item_hash: String,
    /// R18, without `selfLockout`.
    pub destructive: bool,
    /// R23.
    pub blocked: bool,
    /// Why a step is blocked besides R23: the code its apply would answer (kn-dev spec p5/02:
    /// `AUTH_METHODS_LOCKOUT` on every `auth-methods` step of a plan whose end state locks every
    /// user out). `None` for R23's blocked reset.
    pub blocked_by: Option<&'static str>,
    /// The DDL touches a shared `public` table.
    pub shared_lock: bool,
    /// The DDL.
    pub ddl: Vec<DdlLine>,
    /// What this step removes with it.
    pub cascade: Vec<NodeId>,
    /// The attribute changes.
    pub changes: Vec<Change>,
}

/// One write of an apply, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `update` of `body`, by key: a release, a planned update or a deferred attribute.
    Update {
        /// The item.
        node: NodeId,
        /// The attributes to write, nulls clearing.
        body: Map<String, Value>,
    },
    /// `create` of `body`, by key.
    Create {
        /// The item.
        node: NodeId,
        /// The attributes.
        body: Map<String, Value>,
    },
    /// `delete` of a cascade root.
    Remove {
        /// The item.
        node: NodeId,
        /// The plan flagged it, so the delete may be confirmed.
        destructive: bool,
    },
    /// `update` back to packaged content, then its provenance.
    Reset {
        /// The item.
        node: NodeId,
        /// The attributes to write.
        body: Map<String, Value>,
        /// The package.
        package: String,
        /// Its version.
        version: String,
    },
}

/// What an apply writes for a bundle besides its steps' items (p2/36 R7, R9).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BundleWrites {
    /// The bundle digest.
    pub digest: String,
    /// Items whose provenance row is written after the steps, with the row as written.
    pub stamps: Vec<(NodeId, Ownership)>,
    /// Orphans: their provenance rows are dropped.
    pub orphans: Vec<NodeId>,
    /// Provenance rows of items that are gone and the new version lacks: dropped.
    pub stale: Vec<NodeId>,
    /// `package_install` changes.
    pub install: bool,
    /// A seed record is still to create or record.
    pub seed_pending: bool,
}

/// What the convergence pass compares (R37): the file a live row must equal by R12's classes,
/// or `None` for an item that must be gone.
pub type Expected = BTreeMap<NodeId, Option<Map<String, Value>>>;

/// A plan: what is shown, what is hashed, and what an apply runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The digest.
    pub digest: String,
    /// The tree's digest.
    pub tree_digest: String,
    /// The base digest.
    pub base_digest: String,
    /// The overlay.
    pub environment: String,
    /// The mode.
    pub mode: Mode,
    /// A step writes a type of the administrator footprint.
    pub touches_administrators: bool,
    /// The steps, in order.
    pub steps: Vec<Step>,
    /// The access section.
    pub access: Vec<AccessEntry>,
    /// The writes, in order.
    pub ops: Vec<Op>,
    /// What R37 compares.
    pub expected: Expected,
    /// Each root's cascade members, dependants first.
    pub cascades: BTreeMap<NodeId, Vec<NodeId>>,
    /// Step 7's DDL.
    pub public: PublicDdl,
    /// A bundle plan's writes besides the steps.
    pub bundle: Option<BundleWrites>,
}

impl Plan {
    /// Nothing to write: no step that writes and, for a bundle, no install or seed work.
    pub fn is_empty(&self) -> bool {
        !self.steps.iter().any(|s| s.action.writes())
            && self.bundle.as_ref().is_none_or(|b| !b.install && !b.seed_pending)
    }

    /// Some step needs consent.
    pub fn destructive(&self) -> bool {
        self.steps.iter().any(|s| s.destructive)
    }

    /// The blocked steps' items.
    pub fn blocked(&self) -> Vec<&NodeId> {
        self.steps.iter().filter(|s| s.blocked).map(|s| &s.node).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Keep,
    Create,
    Update,
    Replace,
}

/// Kn-dev spec p4/03 C27: for each row of `removed` (a package's removals) and each member of its
/// cascade set, the grant rows that name it by a restricting reference. They go with it as cascade
/// members, and the access section lists them; a grant row is no package's row, so without this a
/// removed permission would be in use by every profile that holds it.
fn grant_followers(
    inputs: &Inputs<'_>,
    graph: &Graph,
    removed: &BTreeSet<NodeId>,
) -> BTreeMap<NodeId, BTreeSet<NodeId>> {
    let members: BTreeSet<NodeId> = removed.iter().flat_map(|node| graph.cascade_set(node)).collect();
    let mut out: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
    for edge in graph
        .edges()
        .iter()
        .filter(|e| e.between_nodes() && e.on_delete == OnDelete::Restrict)
        .filter(|e| members.contains(&e.to) && !members.contains(&e.from))
    {
        if inputs.types.collection(&edge.from.kind).is_some_and(|c| c.spec.grants) {
            out.entry(edge.to.clone()).or_default().insert(edge.from.clone());
        }
    }
    out
}

/// A removal root: the root and what it takes with it, itself included.
#[derive(Clone, Debug)]
struct Root {
    node: NodeId,
    members: BTreeSet<NodeId>,
}

fn attribute(path: &str) -> &str {
    path.trim_start_matches('/').split('/').next().unwrap_or_default()
}

fn text<'m>(content: &'m Map<String, Value>, name: &str) -> Option<&'m str> {
    content.get(name).and_then(Value::as_str)
}

fn flag(content: &Map<String, Value>, name: &str) -> bool {
    content.get(name).and_then(Value::as_bool).unwrap_or(false)
}

/// R7, R14: what a tree may not hold.
fn check_writable(inputs: &Inputs<'_>) -> Result<(), PlanError> {
    let mut refused = Vec::new();
    for (node, file) in &inputs.desired.items {
        let collection = inputs.types.collection(&node.kind);
        // A personal row (spec p2/22) or an org node's (kn-dev spec p9/08 C14).
        let personal = collection.is_some_and(|c| {
            c.spec
                .row_owner_fields()
                .any(|f| file.get(f).is_some_and(|v| !v.is_null()))
        });
        let platform = inputs
            .snapshot
            .items
            .get(node)
            .is_some_and(|item| item.personal || item.provenance == config::PLATFORM);
        let managed = inputs.platform.platform_managed(&node.kind, file);
        // kn-dev spec p4/03 C7: a module writes its `moduleWrite: host` types as the module host.
        let host = inputs.bundle.is_some_and(|b| b.host_types.contains(&node.kind));
        if collection.is_none_or(|c| c.spec.read_only && !host) || personal || platform || managed {
            refused.push(node.clone());
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(PlanError::NotWritable(refused))
    }
}

pub(crate) fn is_audit_row(item: &Item) -> bool {
    item.node.kind == FIELDS
        && text(&item.content, "name").is_some_and(|n| AUDIT_FIELDS.contains(&n))
        && text(&item.record, "columnName").is_some_and(is_system_column)
}

/// An audit field named by a tree whose collection does not exist yet.
fn is_audit_of_created(node: &NodeId, file: &Map<String, Value>, inputs: &Inputs<'_>) -> bool {
    node.kind == FIELDS
        && text(file, "name").is_some_and(|n| AUDIT_FIELDS.contains(&n))
        && table_of(file).is_some_and(|t| !inputs.snapshot.items.contains_key(&NodeId::new(COLLECTIONS, t)))
}

/// Whether a difference between `stored` and `form` needs a delete and a create (R16).
fn replaces(collection: &Collection, stored: &Map<String, Value>, form: &Map<String, Value>) -> bool {
    collection
        .fields
        .iter()
        .filter(|f| config::in_item_form(f))
        .filter(|f| f.spec.replace_on_change || collection.is_immutable(f.name()))
        .any(|f| stored.get(f.name()) != form.get(f.name()))
}

fn walked(
    inputs: &Inputs<'_>,
    contents: &BTreeMap<NodeId, Map<String, Value>>,
    node: &NodeId,
    content: &Map<String, Value>,
) -> Vec<Found> {
    let item = |target: &str, value: &str, by_id: bool| -> Option<Value> {
        let key = if by_id {
            inputs.snapshot.key_of(target, value).unwrap_or(value)
        } else {
            value
        };
        contents.get(&NodeId::new(target, key)).cloned().map(Value::Object)
    };
    let source = config::source(inputs.platform, &item);
    config::walk(inputs.types, &node.kind, content, &source)
}

/// Kn-dev spec p6/10 C15 (amending spec p2/31 R18): a step that adds an approved host, or changes
/// one's `host` or `port`, opens a destination, so it is destructive and asks a PAT's consent.
/// Removing one only narrows.
fn opens_egress(
    action: Action,
    node: &NodeId,
    stored: Option<&Map<String, Value>>,
    form: Option<&Map<String, Value>>,
) -> bool {
    if node.kind == core_metadata::llm::MODELS {
        // Kn-dev spec p10/12 R15: a model names a destination and the credential sent to it.
        return core_metadata::llm::opens_destination(matches!(action, Action::Create | Action::Replace), stored, form);
    }
    if node.kind != core_metadata::egress_hosts::COLLECTION {
        return false;
    }
    let port = |content: Option<&Map<String, Value>>| content.and_then(core_metadata::egress_hosts::port_of);
    match action {
        Action::Create | Action::Replace => true,
        Action::Update | Action::Reset => {
            stored.and_then(|s| s.get("host")) != form.and_then(|f| f.get("host")) || port(stored) != port(form)
        }
        _ => false,
    }
}

/// Kn-dev spec p6/10 C3: an API's `flow-tools` rows are derived from it, in no tree, so the plan's
/// contents hold the rows its planned `apis` items derive (in memory) in place of the stored ones.
/// A flow naming a tool of a new operation resolves; one naming a removed operation is
/// unresolved; an API's delete takes its rows (their `api` reference cascades).
fn derive_api_tools(contents: &mut BTreeMap<NodeId, Map<String, Value>>, changed: &mut BTreeSet<NodeId>) {
    use core_metadata::apis;
    let tools = core_metadata::flows::FLOW_TOOLS;
    let derived = |content: &Map<String, Value>| content.get("kind").and_then(Value::as_str) == Some(apis::TOOL_KIND);
    let stale: Vec<NodeId> = contents
        .iter()
        .filter(|(node, content)| node.kind == tools && derived(content))
        .map(|(node, _)| node.clone())
        .collect();
    let mut stored: BTreeMap<NodeId, Map<String, Value>> = BTreeMap::new();
    for node in stale {
        if let Some(content) = contents.remove(&node) {
            stored.insert(node, content);
        }
    }
    let planned: Vec<(String, Value)> = contents
        .iter()
        .filter(|(node, _)| node.kind == apis::COLLECTION)
        .filter_map(|(_, content)| {
            let name = content.get("name")?.as_str()?.to_owned();
            Some((name, content.get("operations").cloned().unwrap_or(Value::Null)))
        })
        .collect();
    for (name, operations) in planned {
        for (key, row) in apis::derived_tools(&name, &operations) {
            let node = NodeId::new(tools, &key);
            let same = stored
                .get(&node)
                .is_some_and(|old| row.iter().all(|(k, v)| old.get(k) == Some(v)));
            if !same {
                changed.insert(node.clone());
            }
            contents.insert(node, row);
        }
    }
}

/// The graph of what survives the plan, each item as the plan leaves it.
fn desired_graph(
    inputs: &Inputs<'_>,
    contents: &BTreeMap<NodeId, Map<String, Value>>,
    changed: &BTreeSet<NodeId>,
) -> Graph {
    let types = inputs.types;
    let mut edges = Vec::new();
    for (node, content) in contents {
        let found = match inputs.snapshot.items.get(node) {
            Some(item) if !changed.contains(node) => item.found.clone(),
            _ => walked(inputs, contents, node, content),
        };
        edges.extend(edges_of_item(node, &found, &|t| types.separator(t), content));
        edges.extend(core_metadata::formulas::reference_edges(
            node,
            content,
            &types.separator(FIELDS),
        ));
        edges.extend(core_metadata::graph::view_edges(node, content));
        edges.extend(core_metadata::graph::api_edges(node, content));
        edges.extend(core_metadata::config::lookup_edges(types, node, content, &|n| {
            contents.get(n)
        }));
    }
    Graph::new(contents.keys().cloned(), edges, &|to| {
        inputs.platform.row(&to.kind, &to.key).is_some()
    })
    .with_type_order(types.apply_after())
}

fn rank(order: &[NodeId]) -> HashMap<&NodeId, usize> {
    order.iter().enumerate().map(|(i, n)| (n, i)).collect()
}

/// R17: the roots an update must release first, and every root after one in `ordered`.
fn late_roots(ordered: &[Root], waiting: &BTreeSet<&NodeId>) -> BTreeSet<NodeId> {
    let first = ordered
        .iter()
        .position(|root| root.members.iter().any(|m| waiting.contains(m)));
    first.map_or_else(BTreeSet::new, |at| {
        ordered.iter().skip(at).map(|root| root.node.clone()).collect()
    })
}

/// R17's removal order: each root contracted with its members, a root that references another
/// before it, ties by reverse `Graph::order`. A cycle promotes a referencing member to a root of
/// its own; a member its root's attributes name is released first, and only if every candidate
/// is. Returns the order and those releases, `(root, attribute)`.
fn removal_order(mut roots: Vec<Root>, graph: &Graph) -> (Vec<Root>, BTreeSet<(NodeId, String)>) {
    let order = graph.order();
    let positions = rank(&order);
    let position = |n: &NodeId| positions.get(n).copied().unwrap_or(0);
    let mut releases = BTreeSet::new();
    loop {
        let owner: HashMap<&NodeId, usize> = roots
            .iter()
            .enumerate()
            .flat_map(|(i, r)| r.members.iter().map(move |m| (m, i)))
            .collect();
        let mut before: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); roots.len()];
        let mut crossing: Vec<&Edge> = Vec::new();
        for edge in graph.edges().iter().filter(|e| e.between_nodes()) {
            if let (Some(&a), Some(&b)) = (owner.get(&edge.from), owner.get(&edge.to))
                && a != b
            {
                if let Some(set) = before.get_mut(b) {
                    set.insert(a);
                }
                crossing.push(edge);
            }
        }
        let mut taken: Vec<usize> = Vec::with_capacity(roots.len());
        let mut left: BTreeSet<usize> = (0..roots.len()).collect();
        while !left.is_empty() {
            let next = left
                .iter()
                .copied()
                .filter(|i| before.get(*i).is_some_and(|b| b.iter().all(|a| !left.contains(a))))
                .max_by_key(|i| roots.get(*i).map_or(0, |r| position(&r.node)));
            match next {
                Some(i) => {
                    left.remove(&i);
                    taken.push(i);
                }
                None => break,
            }
        }
        if left.is_empty() {
            let mut ordered = Vec::with_capacity(roots.len());
            for i in taken {
                if let Some(root) = roots.get(i) {
                    ordered.push(root.clone());
                }
            }
            return (ordered, releases);
        }
        // A cycle among what is left: the smallest member reference that leaves its root.
        let mut candidates: Vec<(&NodeId, usize)> = crossing
            .iter()
            .filter_map(|e| {
                let a = *owner.get(&e.from)?;
                let b = *owner.get(&e.to)?;
                let root = &roots.get(a)?.node;
                (left.contains(&a) && left.contains(&b) && e.from != *root).then_some((&e.from, a))
            })
            .collect();
        candidates.sort();
        candidates.dedup();
        let named = |candidate: &NodeId, owner_index: usize| {
            roots
                .get(owner_index)
                .is_some_and(|root| graph.edges().iter().any(|e| e.from == root.node && e.to == *candidate))
        };
        let chosen = candidates
            .iter()
            .find(|(n, a)| !named(n, *a))
            .or_else(|| candidates.first())
            .map(|(n, a)| ((*n).clone(), *a));
        let Some((promoted, owner_index)) = chosen else {
            // Roots only: nothing to promote, and PostgreSQL decides at the drop.
            let mut ordered = Vec::with_capacity(roots.len());
            for i in taken.into_iter().chain(left) {
                if let Some(root) = roots.get(i) {
                    ordered.push(root.clone());
                }
            }
            return (ordered, releases);
        };
        if let Some(root) = roots.get(owner_index) {
            for edge in graph.edges().iter().filter(|e| e.from == root.node && e.to == promoted) {
                releases.insert((root.node.clone(), attribute(&edge.path).to_owned()));
            }
        }
        let cascade = graph.cascade_set(&promoted);
        if let Some(root) = roots.get_mut(owner_index) {
            root.members.retain(|m| !cascade.contains(m));
        }
        roots.push(Root {
            node: promoted,
            members: cascade,
        });
    }
}

fn user_field(content: &Map<String, Value>, inputs: &Inputs<'_>) -> UserField {
    let name = text(content, "name").unwrap_or_default();
    let type_key = text(content, "fieldType").unwrap_or_default();
    let type_key = inputs.catalog.resolve(type_key).map_or(type_key, |e| e.key.as_str());
    UserField {
        id: Uuid::nil(),
        name: name.to_owned(),
        column: column_name(name),
        type_key: type_key.to_owned(),
        unique: flag(content, "uniqueConstraint"),
        active: true,
        required: flag(content, "required"),
        order: None,
        reference_target: text(content, "referenceCollectionId")
            .or_else(|| text(content, "referenceTarget"))
            .map(str::to_owned),
        attributes: Default::default(),
    }
}

/// The stored column of a field row: `columnName` is set once, so a new one is derived.
fn field_of_row(item: &Item, inputs: &Inputs<'_>) -> UserField {
    let mut field = user_field(&item.content, inputs);
    if let Some(column) = text(&item.record, "columnName") {
        column.clone_into(&mut field.column);
    }
    field.reference_target = text(&item.record, "referenceTarget")
        .map(str::to_owned)
        .or(field.reference_target);
    field
}

/// The table of a field item: its parent's name, when the parent is a tenant's collection.
fn table_of(content: &Map<String, Value>) -> Option<&str> {
    text(content, "collectionId")
}

fn is_public(op: &DdlOp) -> bool {
    matches!(
        op,
        DdlOp::AddReference {
            target: ReferenceTarget::PublicTable(_),
            ..
        }
    )
}

fn add_ops(field: &UserField, table: &str, inputs: &Inputs<'_>) -> Vec<DdlOp> {
    let plans = storage::column_plans(inputs.types.registry(), inputs.catalog, field).unwrap_or_default();
    let (columns, objects): (Vec<DdlOp>, Vec<DdlOp>) = plans
        .iter()
        .flat_map(|p| storage::add_field(table, p))
        .partition(|op| matches!(op, DdlOp::AddColumn { .. }));
    columns.into_iter().chain(objects).collect()
}

fn drop_ops(field: &UserField, table: &str, inputs: &Inputs<'_>) -> Vec<DdlOp> {
    if field.is_audit() {
        return Vec::new();
    }
    storage::drop_field_columns(table, inputs.catalog.get(&field.type_key), &field.column)
}

fn unique_ops(table: &str, before: Option<&Map<String, Value>>, after: &Map<String, Value>) -> Vec<DdlOp> {
    let items = |content: Option<&Map<String, Value>>| {
        content
            .and_then(core_metadata::unique_constraints::items)
            .unwrap_or_default()
    };
    let (old, new) = (items(before), items(Some(after)));
    let columns = |item: &core_model::UniqueItem| item.fields.iter().map(|f| column_name(f)).collect::<Vec<_>>();
    let removed = old.iter().filter(|o| !new.contains(o)).map(|i| DdlOp::DropUniqueKey {
        table: table.to_owned(),
        columns: columns(i),
        scope: storage::unique_scope(i.scope),
    });
    let added = new.iter().filter(|n| !old.contains(n)).map(|i| DdlOp::CreateUniqueKey {
        table: table.to_owned(),
        columns: columns(i),
        scope: storage::unique_scope(i.scope),
    });
    removed.chain(added).collect()
}

/// Kn-dev spec p10/04 R6: a ledger collection's create (or replace, which drops the table and
/// makes it again) shows its guards as DDL: the append-only triggers, the balance trigger and the
/// two indexes `reconcile` installs.
fn ledger_ops(
    action: Action,
    table: &str,
    before: Option<&Map<String, Value>>,
    after: &Map<String, Value>,
) -> Vec<DdlOp> {
    let ledger = |content: Option<&Map<String, Value>>| {
        content
            .and_then(|c| c.get("ledger"))
            .and_then(core_model::Ledger::from_value)
    };
    let (old, new) = (ledger(before), ledger(Some(after)));
    let Some(new) = new else {
        return Vec::new();
    };
    if old.is_some() && !matches!(action, Action::Create | Action::Replace) {
        return Vec::new();
    }
    let amount = column_name(&new.amount);
    let mut balance_index: Vec<String> = new.key_fields().into_iter().map(column_name).collect();
    balance_index.push(storage::money_currency_column(&amount));
    balance_index.push(column_name(&new.effective_date));
    vec![DdlOp::CreateLedgerGuards {
        table: table.to_owned(),
        currency_column: storage::money_currency_column(&amount),
        amount_column: amount,
        posting_key_column: column_name(core_model::ledger::POSTING_KEY),
        entry_group_column: column_name(core_model::ledger::ENTRY_GROUP),
        line_column: column_name(core_model::ledger::LINE),
        balance_index,
    }]
}

/// Kn-dev spec p2/48 R15: the range keys a collection change adds and drops, as the DDL of its
/// line (`unique_ops`' sibling). The date type is read from the stored `from` field's item; a
/// field the same plan creates reads as `DATE`, which only the line's name and table show.
fn range_ops(
    inputs: &Inputs<'_>,
    table: &str,
    before: Option<&Map<String, Value>>,
    after: &Map<String, Value>,
) -> Vec<DdlOp> {
    let items =
        |content: Option<&Map<String, Value>>| content.and_then(core_metadata::range_keys::items).unwrap_or_default();
    let (old, new) = (items(before), items(Some(after)));
    let kind = |from: &str| {
        let stored = inputs
            .snapshot
            .items
            .get(&NodeId::new(FIELDS, &format!("{table}.{from}")));
        let storage = stored
            .and_then(|item| text(&item.content, "fieldType"))
            .or_else(|| stored.and_then(|item| text(&item.record, "fieldType")))
            .and_then(|key| inputs.catalog.get(key))
            .and_then(|entry| entry.storage_type);
        match storage {
            Some(core_catalogs::StorageType::Datetime) => kn_db::RangeKind::DateTime,
            _ => kn_db::RangeKind::Date,
        }
    };
    let parts = |item: &core_model::RangeItem| {
        (
            item.key.iter().map(|f| column_name(f)).collect::<Vec<_>>(),
            column_name(&item.from),
            column_name(&item.to),
            kind(&item.from),
            storage::unique_scope(item.scope),
        )
    };
    let removed = old.iter().filter(|o| !new.contains(o)).map(|i| {
        let (key, from, to, kind, scope) = parts(i);
        DdlOp::DropRangeKey {
            table: table.to_owned(),
            key,
            from,
            to,
            kind,
            scope,
        }
    });
    let added = new.iter().filter(|n| !old.contains(n)).map(|i| {
        let (key, from, to, kind, scope) = parts(i);
        DdlOp::CreateRangeKey {
            table: table.to_owned(),
            key,
            from,
            to,
            kind,
            scope,
        }
    });
    removed.chain(added).collect()
}

/// The DDL a step will run, from `core_storage::plan` (R18).
fn ddl_of(
    inputs: &Inputs<'_>,
    action: Action,
    node: &NodeId,
    form: Option<&Map<String, Value>>,
    is_member: &dyn Fn(&NodeId) -> bool,
) -> Vec<DdlOp> {
    let stored = inputs.snapshot.items.get(node);
    let mut ops = Vec::new();
    if node.kind == COLLECTIONS {
        let name = form.and_then(|f| text(f, "name")).unwrap_or(&node.key);
        let tree = form.map(core_metadata::tree_scope::tree_of).unwrap_or_default();
        match action {
            Action::Create => ops.extend(storage::create_table(name, tree)),
            Action::Delete => ops.push(storage::drop_table(name)),
            Action::Replace => {
                ops.push(storage::drop_table(name));
                ops.extend(storage::create_table(name, tree));
            }
            // Kn-dev spec p9/03 R11: a change of tree settings swaps the policy set.
            Action::Update | Action::Reset
                if stored.map(|s| core_metadata::tree_scope::tree_of(&s.content)) != Some(tree) =>
            {
                ops.push(DdlOp::ReplaceTreePolicies {
                    table: name.to_owned(),
                    scope: storage::tree_policies(tree),
                });
            }
            _ => {}
        }
        if let Some(form) = form.filter(|_| action != Action::Delete) {
            ops.extend(unique_ops(name, stored.map(|s| &s.content), form));
            ops.extend(range_ops(inputs, name, stored.map(|s| &s.content), form));
            ops.extend(ledger_ops(action, name, stored.map(|s| &s.content), form));
        }
    } else if node.kind == FIELDS {
        let old = stored.map(|s| field_of_row(s, inputs));
        let new = form.map(|f| user_field(f, inputs));
        let table = form
            .and_then(table_of)
            .or_else(|| stored.and_then(|s| table_of(&s.content)))
            .unwrap_or_default();
        let parent_goes = is_member(&NodeId::new(COLLECTIONS, table));
        match (action, &old, &new) {
            (Action::Create, _, Some(new)) => ops.extend(add_ops(new, table, inputs)),
            // Only a root has a delete step: a promoted field drops its column ahead of its table.
            (Action::Delete, Some(old), _) => ops.extend(drop_ops(old, table, inputs)),
            (Action::Replace, old, Some(new)) => {
                if !parent_goes {
                    ops.extend(old.iter().flat_map(|o| drop_ops(o, table, inputs)));
                }
                ops.extend(add_ops(new, table, inputs));
            }
            (Action::Update | Action::Reset, Some(old), Some(new)) if old.unique != new.unique => {
                let unique = inputs.catalog.get(&new.type_key).is_some_and(|e| e.is_unique());
                if !unique && !new.is_audit() {
                    ops.push(storage::set_unique(table, &old.column, new.unique));
                }
            }
            _ => {}
        }
    }
    ops
}

/// Kn-dev spec p10/17 R32: the DDL an `analytics-schemas` item's apply runs, each view and cursor
/// index a line (as `unique_ops` and `range_ops` list a collection's keys): the schema, one view
/// per declared view, one cursor index per collection read. The apply itself plans the columns.
fn analytics_lines(node: &NodeId, action: Action, form: Option<&Map<String, Value>>) -> Vec<DdlLine> {
    if node.kind != "analytics-schemas" || matches!(action, Action::Delete | Action::Orphan) {
        return Vec::new();
    }
    let Some(form) = form else { return Vec::new() };
    let line = |op: &str, table: Option<&str>| DdlLine {
        op: op.to_owned(),
        table: table.map(str::to_owned),
        column: None,
        count: None,
    };
    if text(form, "status") == Some("retired") {
        return vec![line("AnalyticsDropSchema", None)];
    }
    let mut lines = vec![line("AnalyticsCreateSchema", None)];
    let views: Vec<&Map<String, Value>> = form
        .get("views")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect();
    let mut collections = BTreeSet::new();
    for view in &views {
        lines.push(line("AnalyticsCreateView", text(view, "name")));
        if let Some(collection) = text(view, "collection")
            && collections.insert(collection)
        {
            lines.push(line("AnalyticsCreateCursorIndex", Some(collection)));
        }
    }
    lines
}

fn ddl_line(op: &DdlOp) -> DdlLine {
    let debug = format!("{op:?}");
    let name = debug.split([' ', '(', '{']).next().unwrap_or_default().to_owned();
    let (table, column) = match op {
        DdlOp::CreateSchema => (None, None),
        DdlOp::CreateTable { table }
        | DdlOp::CreateCreationOrderIndex { table }
        | DdlOp::DropTable { table }
        | DdlOp::EnableRls { table }
        | DdlOp::CreatePolicy { table, .. }
        | DdlOp::AddKey { table, .. }
        | DdlOp::AddSystemColumn { table, .. }
        | DdlOp::CreateUniqueKey { table, .. }
        | DdlOp::DropUniqueKey { table, .. }
        | DdlOp::CreateRangeKey { table, .. }
        | DdlOp::DropRangeKey { table, .. }
        | DdlOp::AddOrgNodeColumn { table }
        | DdlOp::CreateNodeOrderIndex { table }
        | DdlOp::ReplaceTreePolicies { table, .. }
        | DdlOp::CreateFrozenTrigger { table }
        | DdlOp::LockTableShare { table }
        | DdlOp::AddNodeMeter { table }
        | DdlOp::DropNodeMeter { table }
        | DdlOp::CreateLedgerGuards { table, .. }
        | DdlOp::DropLedgerGuards { table }
        | DdlOp::RebuildNodeMeter { table, .. } => (Some(table.clone()), None),
        DdlOp::RebuildSeatMeters | DdlOp::Analytics(_) => (None, None),
        DdlOp::AddColumn { table, column, .. }
        | DdlOp::DropColumn { table, column }
        | DdlOp::RenameColumn { table, column, .. }
        | DdlOp::AddReference { table, column, .. }
        | DdlOp::CreateIndex { table, column, .. }
        | DdlOp::CreateExpressionIndex { table, column, .. }
        | DdlOp::DropExpressionIndex { table, column, .. }
        | DdlOp::DropIndex { table, column, .. } => (Some(table.clone()), Some(column.clone())),
    };
    DdlLine {
        op: name,
        table,
        column,
        count: None,
    }
}

/// What R30 runs last: every removed column with a `public` target, every table holding one, and
/// the tables those drops still reference, closed transitively (R17).
fn public_ddl(inputs: &Inputs<'_>, removed: &BTreeSet<NodeId>, tables_gone: &BTreeSet<String>) -> PublicDdl {
    let mut public = PublicDdl::default();
    let mut references: Vec<(String, String, String)> = Vec::new();
    for node in removed.iter().filter(|n| n.kind == FIELDS) {
        let Some(item) = inputs.snapshot.items.get(node) else {
            continue;
        };
        let Some(table) = table_of(&item.content) else {
            continue;
        };
        let field = field_of_row(item, inputs);
        let plans = storage::column_plans(inputs.types.registry(), inputs.catalog, &field).unwrap_or_default();
        for plan in plans {
            match plan.reference.as_ref().map(|(target, _)| target) {
                Some(ReferenceTarget::PublicTable(_)) if tables_gone.contains(table) => {
                    public.tables.insert(table.to_owned());
                }
                Some(ReferenceTarget::PublicTable(_)) => {
                    public.columns.insert((table.to_owned(), plan.column.clone()));
                }
                Some(ReferenceTarget::UserTable(target)) => {
                    references.push((table.to_owned(), plan.column.clone(), target.clone()));
                }
                None => {}
            }
        }
    }
    loop {
        let mut grew = false;
        for (table, column, target) in &references {
            let holds = public.tables.contains(table) || public.columns.contains(&(table.clone(), column.clone()));
            if holds && tables_gone.contains(target) && public.tables.insert(target.clone()) {
                grew = true;
            }
        }
        if !grew {
            return public;
        }
    }
}

fn changes(stored: Option<&Item>, form: Option<&Map<String, Value>>, found: &[Found]) -> Vec<Change> {
    let empty = Map::new();
    let before = stored.map_or(&empty, |s| &s.content);
    let after = form.unwrap_or(&empty);
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let hidden = |name: &str| {
        found
            .iter()
            .chain(stored.iter().flat_map(|s| s.found.iter()))
            .any(|f| matches!(f.annotation, Annotation::Sidecar(_)) && attribute(&f.path) == name)
    };
    let shown = |name: &str, value: Option<&Value>| {
        value.map(|v| match v {
            Value::String(s) if hidden(name) => json!({"sha256": digest::text(s)}),
            other => other.clone(),
        })
    };
    names
        .into_iter()
        .filter(|n| before.get(*n) != after.get(*n))
        .map(|n| Change {
            pointer: format!("/{}", n.replace('~', "~0").replace('/', "~1")),
            before: shown(n, before.get(n)),
            after: shown(n, after.get(n)),
        })
        .collect()
}

/// Whether `form` changes a value that `x-kn-secret-binding` marks in `stored` or in `form`
/// (`found`), each compared in its normalized form (kn-dev spec p3/05 C7).
fn rebinds(stored: &Item, form: Option<&Map<String, Value>>, found: &[Found]) -> bool {
    let Some(form) = form else {
        return false;
    };
    let bindings: BTreeMap<&str, Option<&str>> = stored
        .found
        .iter()
        .chain(found)
        .filter_map(|f| match &f.annotation {
            Annotation::SecretBinding { format } => Some((f.path.as_str(), format.as_deref())),
            _ => None,
        })
        .collect();
    if bindings.is_empty() {
        return false;
    }
    let before = Value::Object(stored.content.clone());
    let after = Value::Object(form.clone());
    let normalized = |value: Option<&Value>, format: Option<&str>| match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(Value::String(
            core_vault::seal::Normalization::of_format(format)
                .apply(text)
                .unwrap_or_else(|| text.clone()),
        )),
        Some(other) => Some(other.clone()),
    };
    bindings
        .iter()
        .any(|(path, format)| normalized(before.pointer(path), *format) != normalized(after.pointer(path), *format))
}

/// The attributes of `collection` that declare `x-kn-access` and differ from `before` (R21). On a
/// create, `before` is the field's default.
fn access_attributes(
    collection: &Collection,
    before: Option<&Map<String, Value>>,
    after: Option<&Map<String, Value>>,
) -> Vec<String> {
    let default = |field: &Field| field.spec.default.clone().filter(|v| !v.is_null());
    collection
        .fields
        .iter()
        .filter(|f| f.spec.access.is_declared())
        .filter(|f| {
            let old = before.map_or_else(|| default(f), |b| b.get(f.name()).cloned());
            let new = after.and_then(|a| a.get(f.name()).cloned());
            let (old, new) = (old.or_else(|| default(f)), new.or_else(|| default(f)));
            f.spec.access.changes(old.as_ref(), new.as_ref())
        })
        .map(|f| f.name().to_owned())
        .collect()
}

/// A removed grant that restricted access reads as a widening.
fn restricting(content: &Map<String, Value>) -> bool {
    content
        .values()
        .any(|v| *v == Value::Bool(false) || v.as_str() == Some("HIDDEN"))
}

/// The schema `from` resolves to for `item`: the row its sibling reference names, in the target
/// or on the platform.
fn source_schema(inputs: &Inputs<'_>, item: &Item, from: &SchemaFrom) -> Option<Value> {
    let (reference, value) = item.found.iter().find_map(|f| match &f.annotation {
        Annotation::Ref { reference, value, .. } if attribute(&f.path) == from.reference => Some((reference, value)),
        _ => None,
    })?;
    let row = if reference.platform {
        inputs.platform.row(&reference.target, value)?
    } else {
        let target = inputs.snapshot.items.get(&NodeId::new(&reference.target, value))?;
        Value::Object(target.content.clone())
    };
    config::schema_at(&row, &from.pointer)
}

/// The base object (R24), unfiltered: the caller's view never reaches it.
fn base(inputs: &Inputs<'_>) -> Value {
    let mut items = Vec::new();
    let mut sources = BTreeSet::new();
    // Kn-dev spec p6/03 C18: a scoped plan binds only the state within its scope, so a write to
    // an excluded item (a sandbox's inherited limits) does not make the plan stale.
    let excluded: BTreeSet<NodeId> = inputs
        .scope
        .map(|scope| scope.excluded(inputs.snapshot))
        .unwrap_or_default();
    for item in inputs
        .snapshot
        .items
        .values()
        .filter(|i| !i.personal && !excluded.contains(&i.node))
    {
        items.push(json!({
            "type": item.node.kind,
            "key": item.node.key,
            "provenance": item.provenance,
            "modified": item.modified,
            "contentHash": digest::content(&Value::Object(item.content.clone())),
        }));
        for found in &item.found {
            let Annotation::SchemaFrom(from) = &found.annotation else {
                continue;
            };
            if let Some(schema) = source_schema(inputs, item, from) {
                sources.insert(digest::content(&json!({
                    "type": item.node.kind,
                    "key": item.node.key,
                    "pointer": found.path,
                    "schema": schema,
                })));
            }
        }
    }
    let schemas: Vec<Value> = inputs
        .types
        .iter()
        .map(|t| json!({"type": t.name, "schemaHash": t.schema_hash}))
        .collect();
    json!({
        "items": items,
        "schemas": schemas,
        "sources": sources.into_iter().collect::<Vec<_>>(),
        "packages": inputs.installs,
    })
}

/// A bundle item's provenance decision (p2/36 R6).
enum Decision {
    /// Planned as p2/31 plans it; a written item takes provenance of this ownership.
    Write(Option<Ownership>),
    /// Not written: a decision step, or none (an adopted row the bundle never writes).
    Hold(Option<Action>),
}

/// `provenance::decide` on the tree form (R6): R12's comparison is the "content differs" test,
/// since a tree form has no `provenance::content_hash`.
fn bundle_decision(installed: &Installed, node: &NodeId, stored: Option<&Item>, class: Class) -> Decision {
    let own = installed.key.as_str();
    match (stored, installed.provenance.get(node)) {
        // Another package's row: p2/31's comparison.
        (Some(item), None) if item.provenance != config::TENANT && item.provenance != own => Decision::Write(None),
        (None, None) => Decision::Write(Some(Ownership::Created)),
        (Some(_), None) => Decision::Hold(Some(Action::Adopt)),
        (None, Some(_)) => Decision::Hold(Some(Action::KeepDeleted)),
        (Some(item), Some(row)) => {
            if item.modified || row.hash.is_none() {
                Decision::Hold(Some(Action::KeepModified))
            } else if row.ownership == Ownership::Adopted {
                Decision::Hold(None)
            } else if class == Class::Keep {
                Decision::Write(None)
            } else {
                Decision::Write(Some(Ownership::Created))
            }
        }
    }
}

/// The plan of `inputs`.
///
/// # Errors
/// Each refusal of R7, R8, R14, R16, R17, R19 and R45.
pub fn compute(inputs: &Inputs<'_>) -> Result<Plan, PlanError> {
    check_writable(inputs)?;
    let desired = inputs.desired;
    let snapshot = inputs.snapshot;
    let mut classes: BTreeMap<NodeId, Class> = BTreeMap::new();
    let mut forms: BTreeMap<NodeId, Map<String, Value>> = BTreeMap::new();
    // A bundle's provenance decisions that write no item (p2/36 R6), with the tree's form.
    let mut decided: BTreeMap<NodeId, (Action, Map<String, Value>)> = BTreeMap::new();
    let mut stamps: Vec<(NodeId, Ownership)> = Vec::new();
    for (node, file) in &desired.items {
        let Some(collection) = inputs.types.collection(&node.kind) else {
            return Err(PlanError::NotWritable(vec![node.clone()]));
        };
        let stored = snapshot.items.get(node);
        let form = desired_form(collection, inputs.catalog, file, stored.map(|s| &s.content));
        let class = match stored {
            // The collection's create writes it: the tree only names it.
            None if is_audit_of_created(node, file, inputs) => Class::Keep,
            None => Class::Create,
            Some(stored) if stored.content == form => Class::Keep,
            Some(stored) if replaces(collection, &stored.content, &form) => Class::Replace,
            Some(_) => Class::Update,
        };
        if let Some(bundle) = inputs.bundle {
            match bundle_decision(bundle, node, stored, class) {
                Decision::Write(ownership) => {
                    if let Some(ownership) = ownership {
                        stamps.push((node.clone(), ownership));
                    }
                }
                Decision::Hold(action) => {
                    if let Some(action) = action {
                        if action == Action::Adopt {
                            stamps.push((node.clone(), Ownership::Adopted));
                        }
                        decided.insert(node.clone(), (action, form));
                    }
                    continue;
                }
            }
        }
        classes.insert(node.clone(), class);
        forms.insert(node.clone(), form);
    }
    // R13: what a full tree lacks; a scoped plan (kn-dev spec p6/03 C18) only within its scope.
    let excluded: BTreeSet<NodeId> = inputs.scope.map(|scope| scope.excluded(snapshot)).unwrap_or_default();
    let mut deletes: BTreeSet<NodeId> = BTreeSet::new();
    let mut resets: BTreeMap<NodeId, Option<Packaged>> = BTreeMap::new();
    if desired.mode == Mode::Full {
        for item in snapshot
            .items
            .values()
            .filter(|i| i.in_tree && !desired.items.contains_key(&i.node) && !excluded.contains(&i.node))
        {
            if is_audit_row(item) {
                // A collection's own: it goes with its parent, and no tree needs to name it.
                continue;
            }
            if item.provenance == config::TENANT {
                deletes.insert(item.node.clone());
                continue;
            }
            let packaged = (item.ownership != Some(Ownership::Adopted) && !item.provenance.starts_with("bundle:"))
                .then(|| inputs.packages.content(&item.provenance, &item.node))
                .flatten();
            resets.insert(item.node.clone(), packaged);
        }
    }
    // Kn-dev spec p5/20 C3: a merge request's named deletes, checked before the plan.
    deletes.extend(desired.deletes.iter().cloned());
    // p2/36 R7: what the installed version had and this one lacks.
    let mut orphans: Vec<NodeId> = Vec::new();
    let mut stale: Vec<NodeId> = Vec::new();
    let mut removed: BTreeSet<NodeId> = BTreeSet::new();
    if let Some(bundle) = inputs.bundle {
        for (node, row) in bundle
            .provenance
            .iter()
            .filter(|(n, _)| !desired.items.contains_key(*n))
        {
            let item = snapshot.items.get(node);
            let current_matches = item.is_some_and(|i| !i.modified);
            let recorded = row.hash.as_deref();
            let current = current_matches.then_some(recorded).flatten();
            match core_metadata::provenance::removal(row.ownership, item.is_some(), recorded, current) {
                core_metadata::provenance::Removal::Remove if bundle.keep.contains(node) => orphans.push(node.clone()),
                core_metadata::provenance::Removal::Remove => {
                    deletes.insert(node.clone());
                    removed.insert(node.clone());
                }
                core_metadata::provenance::Removal::Keep(_) => orphans.push(node.clone()),
                core_metadata::provenance::Removal::Nothing => stale.push(node.clone()),
            }
        }
    }
    // R16: a replace expands to its cascade set.
    let graph = &snapshot.graph;
    let replaced: Vec<NodeId> = classes
        .iter()
        .filter(|(_, c)| **c == Class::Replace)
        .map(|(n, _)| n.clone())
        .collect();
    for node in &replaced {
        let mut lost = Vec::new();
        for member in graph.cascade_set(node).into_iter().filter(|m| m != node) {
            if desired.items.contains_key(&member) {
                classes.insert(member, Class::Replace);
            } else if !deletes.contains(&member) {
                lost.push(member);
            }
        }
        if !lost.is_empty() {
            return Err(PlanError::InUse {
                node: node.clone(),
                dependants: lost,
            });
        }
    }
    // The contents the plan leaves.
    let mut contents: BTreeMap<NodeId, Map<String, Value>> = BTreeMap::new();
    let mut changed: BTreeSet<NodeId> = BTreeSet::new();
    // Kn-dev spec p4/03 C27: the grant rows that name a removed row go with it.
    let followers = if inputs.bundle.is_some_and(|b| b.grants_follow) {
        grant_followers(inputs, &snapshot.graph, &removed)
    } else {
        BTreeMap::new()
    };
    let following: BTreeSet<&NodeId> = followers.values().flatten().collect();
    for item in snapshot
        .items
        .values()
        .filter(|i| !deletes.contains(&i.node) && !following.contains(&i.node))
    {
        contents.insert(item.node.clone(), item.content.clone());
    }
    for (node, packaged) in &resets {
        if let Some(packaged) = packaged {
            contents.insert(node.clone(), packaged.form.clone());
            changed.insert(node.clone());
        }
    }
    for (node, form) in &forms {
        contents.insert(node.clone(), form.clone());
        if classes.get(node).is_some_and(|c| *c != Class::Keep) {
            changed.insert(node.clone());
        }
    }
    derive_api_tools(&mut contents, &mut changed);
    let wanted = desired_graph(inputs, &contents, &changed);
    // The roots: deletes and replaces no other one removes.
    let removing: BTreeSet<NodeId> = deletes
        .iter()
        .cloned()
        .chain(
            classes
                .iter()
                .filter(|(_, c)| **c == Class::Replace)
                .map(|(n, _)| n.clone()),
        )
        .collect();
    let mut gone: BTreeSet<NodeId> = BTreeSet::new();
    let mut sets: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
    for node in &removing {
        let mut set = graph.cascade_set(node);
        for member in set.clone() {
            for follower in followers.get(&member).into_iter().flatten() {
                set.extend(graph.cascade_set(follower));
            }
        }
        // Kn-dev spec p6/03 C18: a scoped plan never removes what its scope leaves out.
        let reached: Vec<NodeId> = set
            .iter()
            .filter(|member| excluded.contains(*member))
            .cloned()
            .collect();
        if !reached.is_empty() {
            return Err(PlanError::ExcludedInCascade {
                node: node.clone(),
                dependants: reached,
            });
        }
        gone.extend(set.iter().cloned());
        sets.insert(node.clone(), set);
    }
    let roots: Vec<Root> = removing
        .iter()
        .filter(|node| {
            !sets.iter().any(|(other, set)| {
                other != *node && set.contains(*node) && !sets.get(*node).is_some_and(|s| s.contains(other))
            })
        })
        .map(|node| Root {
            node: node.clone(),
            members: sets.get(node).cloned().unwrap_or_default(),
        })
        .collect();
    // R19: judged against the desired graph.
    let kept: BTreeSet<(&NodeId, &str, &NodeId)> = wanted
        .edges()
        .iter()
        .map(|e| (&e.from, e.path.as_str(), &e.to))
        .collect();
    let mut in_use: BTreeMap<&NodeId, BTreeSet<NodeId>> = BTreeMap::new();
    let mut waiting: BTreeSet<&NodeId> = BTreeSet::new();
    let mut release: BTreeMap<NodeId, BTreeSet<String>> = BTreeMap::new();
    for edge in graph
        .edges()
        .iter()
        .filter(|e| e.between_nodes() && e.on_delete == OnDelete::Restrict)
    {
        if !gone.contains(&edge.to) || gone.contains(&edge.from) {
            continue;
        }
        if kept.contains(&(&edge.from, edge.path.as_str(), &edge.to)) {
            in_use.entry(&edge.to).or_default().insert(edge.from.clone());
        } else if edge.required {
            waiting.insert(&edge.to);
        } else {
            release
                .entry(edge.from.clone())
                .or_default()
                .insert(attribute(&edge.path).to_owned());
        }
    }
    if let Some((node, dependants)) = in_use.into_iter().next() {
        return Err(PlanError::InUse {
            node: node.clone(),
            dependants: dependants.into_iter().collect(),
        });
    }
    // R8.
    let names_tree = |n: &NodeId| desired.items.contains_key(n) || changed.contains(n);
    let mut unresolved: Vec<(NodeId, NodeId)> = wanted
        .edges()
        .iter()
        .filter(|e| e.missing && names_tree(&e.from))
        .map(|e| (e.from.clone(), e.to.clone()))
        .collect();
    for external in &desired.external {
        if !wanted.contains(external) && inputs.platform.row(&external.kind, &external.key).is_none() {
            unresolved.push((external.clone(), external.clone()));
        }
    }
    if !unresolved.is_empty() {
        unresolved.sort();
        unresolved.dedup();
        return Err(PlanError::Unresolved(unresolved));
    }
    let cycles = wanted.cycles();
    if !cycles.is_empty() {
        return Err(PlanError::Cycle(cycles));
    }
    // R17's removal order, then early and late.
    let (ordered, promoted_releases) = removal_order(roots, graph);
    for (node, name) in promoted_releases {
        release.entry(node).or_default().insert(name);
    }
    let late = late_roots(&ordered, &waiting);
    if let Some(root) = late.iter().find(|n| classes.get(*n) == Some(&Class::Replace)) {
        return Err(PlanError::InUse {
            node: root.clone(),
            dependants: waiting.iter().map(|n| (*n).clone()).collect(),
        });
    }
    // R16's public refusals and R30's step 7.
    let tables_gone: BTreeSet<String> = gone
        .iter()
        .filter(|n| n.kind == COLLECTIONS && deletes.contains(*n))
        .map(|n| n.key.clone())
        .collect();
    let dropped: BTreeSet<NodeId> = gone.iter().filter(|n| deletes.contains(*n)).cloned().collect();
    let public = public_ddl(inputs, &dropped, &tables_gone);
    let member_of = |n: &NodeId| gone.contains(n);
    for (node, class) in &classes {
        let Some(form) = forms.get(node) else { continue };
        match class {
            Class::Replace => {
                let ops = ddl_of(inputs, Action::Replace, node, Some(form), &member_of);
                let stored = snapshot.items.get(node);
                let old_public = stored.filter(|_| node.kind == FIELDS).is_some_and(|item| {
                    let field = field_of_row(item, inputs);
                    table_of(&item.content).is_some_and(|t| add_ops(&field, t, inputs).iter().any(is_public))
                });
                if old_public || ops.iter().any(is_public) {
                    return Err(PlanError::ReplacePublic(node.clone()));
                }
            }
            Class::Create if node.kind == FIELDS => {
                let field = user_field(form, inputs);
                let table = table_of(form).unwrap_or_default();
                if public.columns.contains(&(table.to_owned(), field.column.clone())) {
                    return Err(PlanError::ReplacePublic(node.clone()));
                }
            }
            _ => {}
        }
    }
    let order = wanted.order();
    let held: BTreeMap<&NodeId, BTreeSet<&str>> = {
        let mut held: BTreeMap<&NodeId, BTreeSet<&str>> = BTreeMap::new();
        for edge in wanted.deferred() {
            let creates = matches!(classes.get(&edge.to), Some(Class::Create | Class::Replace))
                || !snapshot.items.contains_key(&edge.to);
            if creates {
                held.entry(&edge.from).or_default().insert(attribute(&edge.path));
            }
        }
        held
    };
    let later = |node: &NodeId| matches!(classes.get(node), Some(Class::Create | Class::Replace));
    // Writes.
    let mut ops: Vec<Op> = Vec::new();
    for (node, names) in &release {
        let Some(form) = contents.get(node) else { continue };
        let mut body = Map::new();
        for name in names {
            let stays = wanted
                .edges()
                .iter()
                .filter(|e| e.from == *node && attribute(&e.path) == name)
                .all(|e| !later(&e.to));
            let value = form.get(name).filter(|_| stays).cloned().unwrap_or(Value::Null);
            body.insert(name.clone(), value);
        }
        ops.push(Op::Update {
            node: node.clone(),
            body,
        });
    }
    for root in ordered.iter().filter(|r| !late.contains(&r.node)) {
        ops.push(Op::Remove {
            node: root.node.clone(),
            destructive: true,
        });
    }
    let mut deferred_ops = Vec::new();
    for node in &order {
        let (Some(class), Some(form)) = (classes.get(node), forms.get(node)) else {
            continue;
        };
        let holds = held.get(node);
        let is_held = |name: &str| holds.is_some_and(|h| h.contains(name));
        match class {
            Class::Keep => {}
            Class::Create | Class::Replace => {
                let body: Map<String, Value> = form
                    .iter()
                    .filter(|(k, _)| !is_held(k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                ops.push(Op::Create {
                    node: node.clone(),
                    body,
                });
            }
            Class::Update => {
                let stored = snapshot.items.get(node).map(|s| &s.content);
                let names: BTreeSet<&String> = form.keys().chain(stored.into_iter().flat_map(Map::keys)).collect();
                let body: Map<String, Value> = names
                    .into_iter()
                    .filter(|n| stored.and_then(|s| s.get(*n)) != form.get(*n) && !is_held(n))
                    .map(|n| (n.clone(), form.get(n).cloned().unwrap_or(Value::Null)))
                    .collect();
                if !body.is_empty() {
                    ops.push(Op::Update {
                        node: node.clone(),
                        body,
                    });
                }
            }
        }
        if let Some(holds) = holds {
            let body: Map<String, Value> = holds
                .iter()
                .filter_map(|n| form.get(*n).map(|v| ((*n).to_owned(), v.clone())))
                .collect();
            if !body.is_empty() {
                deferred_ops.push(Op::Update {
                    node: node.clone(),
                    body,
                });
            }
        }
    }
    ops.extend(deferred_ops);
    for (node, packaged) in &resets {
        let (Some(packaged), Some(item)) = (packaged, snapshot.items.get(node)) else {
            continue;
        };
        let names: BTreeSet<&String> = packaged.form.keys().chain(item.content.keys()).collect();
        let body: Map<String, Value> = names
            .into_iter()
            .filter(|n| item.content.get(*n) != packaged.form.get(*n))
            .map(|n| (n.clone(), packaged.form.get(n).cloned().unwrap_or(Value::Null)))
            .collect();
        ops.push(Op::Reset {
            node: node.clone(),
            body,
            package: packaged.package.clone(),
            version: packaged.version.clone(),
        });
    }
    for root in ordered.iter().filter(|r| late.contains(&r.node)) {
        ops.push(Op::Remove {
            node: root.node.clone(),
            destructive: true,
        });
    }
    // Steps.
    let pre_order = graph.order();
    let positions = rank(&pre_order);
    let by_root: BTreeMap<&NodeId, &Root> = ordered.iter().map(|r| (&r.node, r)).collect();
    let cascade_of = |node: &NodeId| -> Vec<NodeId> {
        let Some(root) = by_root.get(node) else {
            return Vec::new();
        };
        let mut members: Vec<NodeId> = root.members.iter().filter(|m| *m != node).cloned().collect();
        members.sort_by_key(|m| std::cmp::Reverse(positions.get(m).copied().unwrap_or(0)));
        members
    };
    let cascades: BTreeMap<NodeId, Vec<NodeId>> =
        ordered.iter().map(|r| (r.node.clone(), cascade_of(&r.node))).collect();
    let mut steps: Vec<Step> = Vec::new();
    let mut access: Vec<AccessEntry> = Vec::new();
    let created = |node: &NodeId| classes.get(node) == Some(&Class::Create);
    let on_created = |node: &NodeId| wanted.edges().iter().any(|e| e.from == *node && created(&e.to));
    let mut note_access =
        |node: &NodeId, action: Action, before: Option<&Item>, after: Option<&Map<String, Value>>| -> bool {
            let Some(collection) = inputs.types.collection(&node.kind) else {
                return false;
            };
            let attributes = access_attributes(collection, before.map(|b| &b.content), after);
            let grant = collection.spec.grants && !(action == Action::Create && on_created(node));
            if !grant && attributes.is_empty() {
                return false;
            }
            let removed = after.is_none();
            access.push(AccessEntry {
                change: match action {
                    Action::Create => "added",
                    Action::Delete => "removed",
                    _ => "changed",
                },
                node: node.clone(),
                widens: removed && before.is_some_and(|b| restricting(&b.content)),
                attributes,
            });
            true
        };
    let mut push = |action: Action,
                    node: &NodeId,
                    phase: u8,
                    form: Option<&Map<String, Value>>,
                    found: Vec<Found>,
                    blocked: bool| {
        let stored = snapshot.items.get(node);
        let cascade = cascade_of(node);
        let ops = ddl_of(inputs, action, node, form, &member_of);
        let mut in_access = note_access(node, action, stored, form);
        for member in &cascade {
            in_access |= note_access(member, Action::Delete, snapshot.items.get(member), None);
        }
        let guard = inputs
            .platform
            .guard_setting(&node.kind, form.or(stored.map(|s| &s.content)).unwrap_or(&Map::new()));
        let dropping = ops
            .iter()
            .any(|o| matches!(o, DdlOp::DropColumn { .. } | DdlOp::DropTable { .. }));
        // Kn-dev spec p3/05 C7: an update that changes a credential's binding property clears its
        // secret, whatever `secretSet` is.
        let rebinds = action == Action::Update && stored.is_some_and(|stored| rebinds(stored, form, &found));
        let opens = opens_egress(action, node, stored.map(|s| &s.content), form);
        let destructive = matches!(action, Action::Delete | Action::Replace | Action::Reset)
            || !cascade.is_empty()
            || dropping
            || in_access
            || guard
            || rebinds
            || opens;
        let shared_lock = ops.iter().any(|o| is_public(o) || public.holds(o));
        steps.push(Step {
            action,
            node: node.clone(),
            phase,
            item_hash: form.map_or_else(String::new, |f| digest::content(&Value::Object(f.clone()))),
            destructive,
            blocked,
            blocked_by: None,
            shared_lock,
            ddl: ops
                .iter()
                .map(ddl_line)
                .chain(analytics_lines(node, action, form))
                .collect(),
            cascade,
            changes: changes(stored, form, &found),
        });
    };
    for root in ordered
        .iter()
        .filter(|r| !late.contains(&r.node) && deletes.contains(&r.node))
    {
        push(Action::Delete, &root.node, 2, None, Vec::new(), false);
    }
    for node in &order {
        let (Some(class), Some(form)) = (classes.get(node), forms.get(node)) else {
            continue;
        };
        let found = walked(inputs, &contents, node, form);
        match class {
            Class::Keep => {}
            Class::Create => push(Action::Create, node, 3, Some(form), found, false),
            Class::Update => push(Action::Update, node, 3, Some(form), found, false),
            Class::Replace => push(Action::Replace, node, 3, Some(form), found, false),
        }
    }
    for (node, packaged) in &resets {
        let form = packaged.as_ref().map(|p| &p.form);
        push(Action::Reset, node, 5, form, Vec::new(), packaged.is_none());
    }
    for root in ordered
        .iter()
        .filter(|r| late.contains(&r.node) && deletes.contains(&r.node))
    {
        push(Action::Delete, &root.node, 6, None, Vec::new(), false);
    }
    // p2/36: the provenance decisions write no item, so they take no DDL, access or consent.
    let mut decision = |action: Action, node: &NodeId, form: Option<&Map<String, Value>>, phase: u8| {
        let stored = snapshot.items.get(node);
        steps.push(Step {
            action,
            node: node.clone(),
            phase,
            item_hash: form.map_or_else(String::new, |f| digest::content(&Value::Object(f.clone()))),
            destructive: false,
            blocked: false,
            blocked_by: None,
            shared_lock: false,
            ddl: Vec::new(),
            cascade: Vec::new(),
            changes: form.map_or_else(Vec::new, |f| changes(stored, Some(f), &[])),
        });
    };
    for (node, (action, form)) in &decided {
        decision(*action, node, Some(form), 3);
    }
    for node in &orphans {
        decision(Action::Orphan, node, None, 6);
    }
    if steps.len() > inputs.max_steps {
        return Err(PlanError::Limit("config.apply.max-steps"));
    }
    let touches_administrators = steps.iter().any(|s| {
        store::administrator_footprint(&s.node.kind)
            || s.cascade.iter().any(|m| store::administrator_footprint(&m.kind))
    });
    let mut expected: Expected = desired
        .items
        .iter()
        .filter(|(node, _)| !decided.contains_key(*node))
        .map(|(node, file)| (node.clone(), Some(file.clone())))
        .collect();
    for node in &deletes {
        expected.insert(node.clone(), None);
    }
    for (node, packaged) in &resets {
        if let Some(packaged) = packaged {
            expected.insert(node.clone(), Some(packaged.form.clone()));
        }
    }
    lockout(&snapshot.items, &expected, &mut steps);
    let base_digest = digest::base(&base(inputs));
    let hashed: Vec<Value> = steps.iter().map(step_digest).collect();
    let mut framed = json!({
        "tenantId": inputs.tenant.to_string(),
        "treeDigest": desired.tree_digest,
        "baseDigest": base_digest,
        "environment": desired.environment,
        "mode": desired.mode.as_str(),
        "touchesAdministrators": touches_administrators,
        "steps": hashed,
    });
    if let (Some(installed), Value::Object(object)) = (inputs.bundle, &mut framed) {
        object.insert("bundleDigest".into(), json!(installed.bundle.digest));
    }
    // Kn-dev spec p6/03 C18: a scoped plan binds its scope, under the v2 domain; every other plan
    // keeps v1's framing and digest.
    let digest = match (inputs.scope, &mut framed) {
        (Some(scope), Value::Object(object)) => {
            object.insert("scope".into(), scope.json());
            digest::scoped_plan(&framed)
        }
        _ => digest::plan(&framed),
    };
    let bundle = inputs.bundle.map(|installed| BundleWrites {
        digest: installed.bundle.digest.clone(),
        stamps,
        orphans,
        stale,
        install: installed.install_changes(),
        seed_pending: installed.seed.pending(),
    });
    Ok(Plan {
        digest,
        tree_digest: desired.tree_digest.clone(),
        base_digest,
        environment: desired.environment.clone(),
        mode: desired.mode,
        touches_administrators,
        steps,
        access,
        ops,
        expected,
        cascades,
        public,
        bundle,
    })
}

/// Kn-dev spec p5/02 C3: the lockout guard over the plan's end state. When a step writes
/// `auth-methods` and the rows the apply would leave hold no enabled `INTERNAL` method, every
/// `auth-methods` step is blocked with `AUTH_METHODS_LOCKOUT`, so the lockout shows at plan time and
/// the apply refuses the plan before it writes.
fn lockout(stored: &BTreeMap<NodeId, Item>, expected: &Expected, steps: &mut [Step]) {
    let kind = core_metadata::auth_methods::COLLECTION;
    if !steps.iter().any(|s| s.node.kind == kind && s.action.writes()) {
        return;
    }
    let mut end: BTreeMap<&NodeId, &Map<String, Value>> = stored
        .iter()
        .filter(|(node, _)| node.kind == kind)
        .map(|(node, item)| (node, &item.content))
        .collect();
    for (node, file) in expected.iter().filter(|(node, _)| node.kind == kind) {
        match file {
            Some(file) => end.insert(node, file),
            None => end.remove(node),
        };
    }
    if !core_metadata::auth_methods::locks_out(end.into_values()) {
        return;
    }
    for step in steps.iter_mut().filter(|s| s.node.kind == kind) {
        step.blocked = true;
        step.blocked_by = Some(core_metadata::auth_methods::LOCKOUT);
    }
}

fn step_digest(step: &Step) -> Value {
    let ddl: Vec<Value> = step
        .ddl
        .iter()
        .map(|line| json!({"op": line.op, "table": line.table, "column": line.column}))
        .collect();
    let cascade: Vec<Value> = step
        .cascade
        .iter()
        .map(|n| json!({"type": n.kind, "key": n.key}))
        .collect();
    json!({
        "action": step.action.as_str(),
        "type": step.node.kind,
        "key": step.node.key,
        "itemHash": step.item_hash,
        "destructive": step.destructive,
        "blocked": step.blocked,
        "sharedLock": step.shared_lock,
        "ddlHash": digest::content(&Value::Array(ddl)),
        "cascadeHash": digest::content(&Value::Array(cascade)),
    })
}

#[cfg(test)]
mod tests;
