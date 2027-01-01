//! The dependency graph of a tenant's config items (spec p2/08 → API, Graph shapes): nodes are
//! `(type, key)`, edges the references the walker finds in each item form. Everything here is a
//! pure function of the nodes and edges, so one graph gives one answer:
//!
//! - [`Graph::order`]: the smallest topological order (dependencies first, ties by `(type, key)`
//!   in code-point order) over the edges minus the deferred ones, platform targets and missing
//!   targets; nodes left in a cycle end the list in `(type, key)` order.
//! - [`Graph::deferred`]: the optional edges inside a strongly connected component (Tarjan),
//!   never one on a replace-on-change attribute (spec p2/31 R16).
//! - [`Graph::cycles`]: the cycles of required edges (what the deferred edges cannot break).
//! - [`Graph::impact`]: the nodes within a depth of a node, either direction.
//! - [`Graph::cascade_set`] and [`Graph::restricting`]: guard G2's sets.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

use core_model::OnDelete;
use serde::Serialize;

use crate::schema::{Annotation, Found};

/// A node: an item of a config type, by its natural key (spec p2/08 C2).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct NodeId {
    /// The config type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The item's natural key.
    pub key: String,
}

impl NodeId {
    /// `(kind, key)`.
    pub fn new(kind: &str, key: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            key: key.to_owned(),
        }
    }
}

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} '{}'", self.kind, self.key)
    }
}

/// One reference of one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    /// The referencing item.
    pub from: NodeId,
    /// The target: an item, or a platform row when `platform`.
    pub to: NodeId,
    /// The target is a platform row (never a node).
    pub platform: bool,
    /// The JSON pointer of the reference in `from`'s item form.
    pub path: String,
    /// What a delete of the target does.
    pub on_delete: OnDelete,
    /// The reference is required (guard G5).
    pub required: bool,
    /// No such target exists.
    pub missing: bool,
    /// The reference holds the target's key (`by: "key"`), not its id (guard G4).
    pub by_key: bool,
    /// The attribute declares `x-kn-replace-on-change`: never deferred (spec p2/31 R16).
    pub replace_on_change: bool,
}

impl Edge {
    fn sort_key(&self) -> (&NodeId, &str) {
        (&self.from, &self.path)
    }

    /// Whether the edge joins two nodes (not a platform row, not missing).
    pub fn between_nodes(&self) -> bool {
        !self.platform && !self.missing
    }
}

/// The edges of item `from`, from the walker's annotations of its item form. `separator(type)`:
/// the natural-key separator of a type (a `within: "self"` target's key is `from`'s key, the
/// target type's separator and the value). Edges are sorted by path; `missing` is `false` until
/// [`Graph::new`] sets it.
pub fn edges_of(from: &NodeId, found: &[Found], separator: &dyn Fn(&str) -> String) -> Vec<Edge> {
    edges_of_item(from, found, separator, &serde_json::Map::new())
}

/// References scoped through an owning item attribute use its natural-key form.
pub fn edges_of_item(
    from: &NodeId,
    found: &[Found],
    separator: &dyn Fn(&str) -> String,
    item: &serde_json::Map<String, serde_json::Value>,
) -> Vec<Edge> {
    let mut edges: Vec<Edge> = found
        .iter()
        .filter_map(|f| match &f.annotation {
            Annotation::Ref {
                reference,
                value,
                required,
                replace_on_change,
                scope,
            } => {
                let key = if reference.within_self {
                    format!("{}{}{value}", from.key, separator(&reference.target))
                } else if let Some(attribute) = &reference.within_attribute {
                    let owner = item.get(attribute)?.as_str()?;
                    format!("{owner}{}{value}", separator(&reference.target))
                } else if reference.within_member.is_some() {
                    format!("{}{}{value}", scope.as_deref()?, separator(&reference.target))
                } else {
                    value.clone()
                };
                Some(Edge {
                    from: from.clone(),
                    to: NodeId::new(&reference.target, &key),
                    platform: reference.platform,
                    path: f.path.clone(),
                    on_delete: reference.on_delete,
                    required: *required,
                    missing: false,
                    by_key: !reference.by_id,
                    replace_on_change: *replace_on_change,
                })
            }
            _ => None,
        })
        .collect();
    edges.sort_by(|a, b| a.path.cmp(&b.path));
    edges
}

/// The components a view places (spec p2/08 D5, p2/41): one edge per component node of the item's
/// `definition`, at any slot depth. The definition is a JSON field, opaque to the schema walker,
/// so its node `type`s are read here. Whether each component exists and may be placed is the view
/// validator's (`VIEW_INVALID`); the graph adds restrict-delete and the dependants answer. A
/// `flow.launch` action's literal `flow` is an edge to `flows` too (kn-dev spec p3/12 C13), and a
/// `metric` source's `metric` one to `metrics` (kn-dev spec p8/09 R18), and a `kn.report`'s `report`
/// one to `reports` (kn-dev spec p11/07 R2).
pub fn view_edges(from: &NodeId, item: &serde_json::Map<String, serde_json::Value>) -> Vec<Edge> {
    fn nodes(list: &serde_json::Value, path: &str, out: &mut Vec<(String, String)>) {
        let Some(list) = list.as_array() else { return };
        for (index, node) in list.iter().enumerate() {
            let at = format!("{path}/{index}");
            if node.get("kind").and_then(serde_json::Value::as_str) != Some("component") {
                continue;
            }
            if let Some(kind) = node.get("type").and_then(serde_json::Value::as_str) {
                out.push((format!("{at}/type"), kind.to_owned()));
            }
            if let Some(slots) = node.get("slots").and_then(serde_json::Value::as_object) {
                for (name, children) in slots {
                    nodes(children, &format!("{at}/slots/{}", pointer_token(name)), out);
                }
            }
        }
    }
    if from.kind != "ui-views" {
        return Vec::new();
    }
    let mut found = Vec::new();
    if let Some(list) = item.get("definition").and_then(|d| d.get("nodes")) {
        nodes(list, "/definition/nodes", &mut found);
    }
    let mut flows = Vec::new();
    // Kn-dev spec p3/12 C13: a `flow.launch` action's literal flow, so deleting it is `409 IN_USE`.
    if let Some(actions) = item
        .get("definition")
        .and_then(|d| d.get("actions"))
        .and_then(serde_json::Value::as_object)
    {
        for (name, action) in actions {
            let launch = action.get("kind").and_then(serde_json::Value::as_str) == Some("invoke")
                && action.get("adapter").and_then(serde_json::Value::as_str) == Some("flow");
            if let Some(flow) = action.pointer("/input/flow").and_then(serde_json::Value::as_str)
                && launch
            {
                let path = format!("/definition/actions/{}/input/flow", pointer_token(name));
                flows.push((path, flow.to_owned()));
            }
        }
    }
    // Kn-dev spec p8/09 R18: a `metric` source's literal metric, so deleting it is `409 IN_USE`;
    // deactivating it is a plain update and stays allowed.
    let mut metrics = Vec::new();
    if let Some(sources) = item
        .get("definition")
        .and_then(|d| d.get("sources"))
        .and_then(serde_json::Value::as_object)
    {
        for (name, source) in sources {
            if source.get("kind").and_then(serde_json::Value::as_str) != Some("metric") {
                continue;
            }
            if let Some(metric) = source.get("metric").and_then(serde_json::Value::as_str) {
                let path = format!("/definition/sources/{}/metric", pointer_token(name));
                metrics.push((path, metric.to_owned()));
            }
        }
    }
    let reports: Vec<(String, String)> = item
        .get("definition")
        .map(core_views::report_blocks)
        .into_iter()
        .flatten()
        .map(|(path, name)| (format!("/definition{path}"), name.to_owned()))
        .collect();
    let reports = reports.into_iter().map(|(path, key)| (path, "reports", key));
    let components = found.into_iter().map(|(path, key)| (path, "components", key));
    let flows = flows.into_iter().map(|(path, key)| (path, "flows", key));
    let metrics = metrics.into_iter().map(|(path, key)| (path, "metrics", key));
    let mut edges: Vec<Edge> = components
        .chain(flows)
        .chain(metrics)
        .chain(reports)
        .map(|(path, kind, key)| Edge {
            from: from.clone(),
            to: NodeId::new(kind, &key),
            platform: false,
            path,
            on_delete: OnDelete::Restrict,
            required: false,
            missing: false,
            by_key: true,
            replace_on_change: false,
        })
        .collect();
    edges.sort_by(|a, b| a.path.cmp(&b.path));
    edges
}

/// Kn-dev spec p6/10 C2: an `apis` item's `baseUrl` is an edge to its host's `egress-hosts` item,
/// by key and restricting, so deleting or renaming an approved host an API uses is `409 IN_USE`,
/// and a plan orders the host before the API (and leaves the API unresolved without it). The
/// port is the API validator's (`egressHostNotApproved`).
pub fn api_edges(from: &NodeId, item: &serde_json::Map<String, serde_json::Value>) -> Vec<Edge> {
    // Kn-dev spec p10/12 R15: a model's `baseUrl` is the same edge to its approved host.
    if from.kind != crate::apis::COLLECTION && from.kind != crate::llm::MODELS {
        return Vec::new();
    }
    let host = item
        .get("baseUrl")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::apis::normalize_base_url)
        .and_then(|base| crate::apis::host_port(&base));
    host.map(|(host, _)| Edge {
        from: from.clone(),
        to: NodeId::new(crate::egress_hosts::COLLECTION, &host),
        platform: false,
        path: "/baseUrl".to_owned(),
        on_delete: OnDelete::Restrict,
        required: true,
        missing: false,
        by_key: true,
        replace_on_change: false,
    })
    .into_iter()
    .collect()
}

/// A JSON pointer token (RFC 6901): `~` and `/` escaped.
fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// Which way [`Graph::impact`] walks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The items that reference the node, transitively.
    Dependants,
    /// The items the node references, transitively.
    Dependencies,
}

/// A tenant's config graph.
#[derive(Clone, Debug, Default)]
pub struct Graph {
    nodes: BTreeSet<NodeId>,
    edges: Vec<Edge>,
    after: BTreeMap<String, Vec<String>>,
}

impl Graph {
    /// The graph of `nodes` and `edges`: edges sorted by (`from`, `path`); `missing` set on each
    /// edge whose target is not a node (a tenant target) or for which `platform_exists` answers
    /// `false` (a platform target).
    pub fn new(
        nodes: impl IntoIterator<Item = NodeId>,
        edges: impl IntoIterator<Item = Edge>,
        platform_exists: &dyn Fn(&NodeId) -> bool,
    ) -> Self {
        let nodes: BTreeSet<NodeId> = nodes.into_iter().collect();
        let mut edges: Vec<Edge> = edges
            .into_iter()
            .map(|mut e| {
                e.missing = if e.platform {
                    !platform_exists(&e.to)
                } else {
                    !nodes.contains(&e.to)
                };
                e
            })
            .collect();
        edges.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        Self {
            nodes,
            edges,
            after: BTreeMap::new(),
        }
    }

    /// The graph whose [`Self::order`] also puts each type after the types `after` names for it
    /// (`CollectionSpec::apply_after`).
    #[must_use]
    pub fn with_type_order(mut self, after: BTreeMap<String, Vec<String>>) -> Self {
        self.after = after;
        self
    }

    /// Every node, in `(type, key)` order.
    pub fn nodes(&self) -> impl Iterator<Item = &NodeId> {
        self.nodes.iter()
    }

    /// Whether `node` is a node.
    pub fn contains(&self, node: &NodeId) -> bool {
        self.nodes.contains(node)
    }

    /// Every edge, by (`from`, `path`).
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// The graph without the edges `drop` answers for: a reference hidden from the reader.
    #[must_use]
    pub fn without_edges(&self, drop: &dyn Fn(&Edge) -> bool) -> Self {
        Self {
            nodes: self.nodes.clone(),
            edges: self.edges.iter().filter(|edge| !drop(edge)).cloned().collect(),
            after: self.after.clone(),
        }
    }

    /// The graph restricted to `keep`'s nodes and the edges whose source it keeps (an edge to a
    /// dropped node is dropped too: the reader does not see that node).
    #[must_use]
    pub fn retain(&self, keep: &dyn Fn(&NodeId) -> bool) -> Self {
        let nodes: BTreeSet<NodeId> = self.nodes.iter().filter(|n| keep(n)).cloned().collect();
        let edges = self
            .edges
            .iter()
            .filter(|e| nodes.contains(&e.from) && (e.platform || e.missing || nodes.contains(&e.to)))
            .cloned()
            .collect();
        Self {
            nodes,
            edges,
            after: self.after.clone(),
        }
    }

    /// The strongly connected components over the edges between nodes (Tarjan) that `keep`
    /// keeps, each sorted; only components with more than one node or a self-edge.
    fn components(&self, keep: &dyn Fn(&Edge) -> bool) -> Vec<BTreeSet<NodeId>> {
        let index: BTreeMap<&NodeId, usize> = self.nodes.iter().enumerate().map(|(i, n)| (n, i)).collect();
        let names: Vec<&NodeId> = self.nodes.iter().collect();
        let mut out: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
        for e in self.edges.iter().filter(|e| e.between_nodes() && keep(e)) {
            if let (Some(&a), Some(&b)) = (index.get(&e.from), index.get(&e.to)) {
                out[a].push(b);
            }
        }
        let components = tarjan(&out);
        components
            .into_iter()
            .filter(|c| c.len() > 1 || out[c[0]].contains(&c[0]))
            .map(|c| c.into_iter().map(|i| names[i].clone()).collect())
            .collect()
    }

    /// The optional edges inside each strongly connected component, by (`from`, `path`).
    pub fn deferred(&self) -> Vec<&Edge> {
        let components = self.components(&|_| true);
        self.edges
            .iter()
            .filter(|e| e.between_nodes() && !e.required && !e.replace_on_change)
            .filter(|e| components.iter().any(|c| c.contains(&e.from) && c.contains(&e.to)))
            .collect()
    }

    /// The cycles left once the deferred edges are set aside: the components of the required
    /// and replace-on-change edges, each as its nodes in order; sorted.
    pub fn cycles(&self) -> Vec<Vec<NodeId>> {
        let mut cycles: Vec<Vec<NodeId>> = self
            .components(&|e| e.required || e.replace_on_change)
            .into_iter()
            .map(|c| c.into_iter().collect())
            .collect();
        cycles.sort();
        cycles
    }

    /// Every node, dependencies first: repeatedly the smallest node whose dependencies are all
    /// taken, over the edges between nodes minus the deferred ones; the nodes left (cycles and
    /// what depends on them) end the list in `(type, key)` order.
    ///
    /// A node also waits for every node of the types its own type comes after
    /// ([`Self::with_type_order`]). That wait is no edge: where the edges need the opposite order
    /// it gives way, first for a node another node waits for.
    pub fn order(&self) -> Vec<NodeId> {
        let deferred: BTreeSet<(&NodeId, &str)> = self.deferred().into_iter().map(Edge::sort_key).collect();
        let mut waiting: BTreeMap<&NodeId, BTreeSet<&NodeId>> =
            self.nodes.iter().map(|n| (n, BTreeSet::new())).collect();
        let mut dependants: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
        for e in self.edges.iter().filter(|e| e.between_nodes()) {
            if deferred.contains(&e.sort_key()) {
                continue;
            }
            if let Some(w) = waiting.get_mut(&e.from) {
                w.insert(&e.to);
            }
            dependants.entry(&e.to).or_default().push(&e.from);
        }
        let mut ready: BinaryHeap<Reverse<&NodeId>> = waiting
            .iter()
            .filter(|(_, w)| w.is_empty())
            .map(|(n, _)| Reverse(*n))
            .collect();
        let mut left: BTreeMap<&str, usize> = BTreeMap::new();
        for n in &self.nodes {
            *left.entry(&n.kind).or_default() += 1;
        }
        let held = |node: &NodeId, left: &BTreeMap<&str, usize>| {
            self.after.get(&node.kind).is_some_and(|types| {
                types
                    .iter()
                    .any(|t| *t != node.kind && left.get(t.as_str()).is_some_and(|n| *n > 0))
            })
        };
        let mut parked: BTreeSet<&NodeId> = BTreeSet::new();
        let mut taken: BTreeSet<&NodeId> = BTreeSet::new();
        let mut order = Vec::with_capacity(self.nodes.len());
        loop {
            let node = match ready.pop() {
                Some(Reverse(node)) if taken.contains(node) => continue,
                Some(Reverse(node)) if held(node, &left) => {
                    parked.insert(node);
                    continue;
                }
                Some(Reverse(node)) => node,
                None => {
                    let awaited =
                        |n: &&NodeId| dependants.get(*n).is_some_and(|d| d.iter().any(|d| !taken.contains(d)));
                    let Some(node) = parked.iter().copied().find(awaited).or_else(|| parked.first().copied()) else {
                        break;
                    };
                    parked.remove(node);
                    node
                }
            };
            taken.insert(node);
            order.push(node.clone());
            if let Some(n) = left.get_mut(node.kind.as_str()) {
                *n -= 1;
                if *n == 0 {
                    let freed: Vec<&NodeId> = parked.iter().copied().filter(|p| !held(p, &left)).collect();
                    for p in freed {
                        parked.remove(p);
                        ready.push(Reverse(p));
                    }
                }
            }
            for &d in dependants.get(node).map(Vec::as_slice).unwrap_or_default() {
                if let Some(w) = waiting.get_mut(d) {
                    w.remove(node);
                    if w.is_empty() && !taken.contains(d) && !parked.contains(d) {
                        ready.push(Reverse(d));
                    }
                }
            }
        }
        order.extend(self.nodes.iter().filter(|n| !taken.contains(n)).cloned());
        order
    }

    /// The nodes within `max_depth` (unlimited when `None`) of `node` in `direction`, without
    /// `node`, each with its distance; sorted by `(type, key)`.
    pub fn impact(&self, node: &NodeId, direction: Direction, max_depth: Option<usize>) -> Vec<(NodeId, usize)> {
        let mut next: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
        for e in self.edges.iter().filter(|e| e.between_nodes()) {
            let (a, b) = match direction {
                Direction::Dependants => (&e.to, &e.from),
                Direction::Dependencies => (&e.from, &e.to),
            };
            next.entry(a).or_default().push(b);
        }
        let mut distance: BTreeMap<&NodeId, usize> = BTreeMap::new();
        let mut queue = VecDeque::from([(node, 0usize)]);
        let mut seen = BTreeSet::from([node]);
        while let Some((at, d)) = queue.pop_front() {
            if max_depth.is_some_and(|m| d >= m) {
                continue;
            }
            for &n in next.get(at).map(Vec::as_slice).unwrap_or_default() {
                if seen.insert(n) {
                    distance.insert(n, d + 1);
                    queue.push_back((n, d + 1));
                }
            }
        }
        distance.into_iter().map(|(n, d)| (n.clone(), d)).collect()
    }

    /// The edges between `a` and `b`, either way (an impact answer's `meta.edges`).
    pub fn edges_between<'a>(&'a self, a: &'a NodeId, b: &'a NodeId) -> impl Iterator<Item = &'a Edge> {
        self.edges
            .iter()
            .filter(move |e| (&e.from == a && &e.to == b) || (&e.from == b && &e.to == a))
    }

    /// Guard G2's cascade set: `node` and every node that reaches it through `cascade` edges,
    /// transitively.
    pub fn cascade_set(&self, node: &NodeId) -> BTreeSet<NodeId> {
        let mut set = BTreeSet::from([node.clone()]);
        loop {
            let more: Vec<NodeId> = self
                .edges
                .iter()
                .filter(|e| e.between_nodes() && e.on_delete == OnDelete::Cascade)
                .filter(|e| set.contains(&e.to) && !set.contains(&e.from))
                .map(|e| e.from.clone())
                .collect();
            if more.is_empty() {
                return set;
            }
            set.extend(more);
        }
    }

    /// The `restrict` and `clear` edges into `set` from nodes outside it (guard G2's dependants),
    /// sorted by (`from`, `path`). A delete outside a plan empties the `clear` ones.
    pub fn restricting(&self, set: &BTreeSet<NodeId>) -> Vec<&Edge> {
        self.edges
            .iter()
            .filter(|e| e.between_nodes() && e.on_delete != OnDelete::Cascade)
            .filter(|e| set.contains(&e.to) && !set.contains(&e.from))
            .collect()
    }

    /// A path of required edges between nodes from `from` to `to` (both included), the
    /// shortest, ties by node order; `None` when there is none.
    pub fn required_path(&self, from: &NodeId, to: &NodeId) -> Option<Vec<NodeId>> {
        let mut next: BTreeMap<&NodeId, BTreeSet<&NodeId>> = BTreeMap::new();
        for e in self.edges.iter().filter(|e| e.between_nodes() && e.required) {
            next.entry(&e.from).or_default().insert(&e.to);
        }
        let mut parent: BTreeMap<&NodeId, &NodeId> = BTreeMap::new();
        let mut seen = BTreeSet::from([from]);
        let mut queue = VecDeque::from([from]);
        while let Some(at) = queue.pop_front() {
            if at == to {
                let mut path = vec![at.clone()];
                let mut cursor = at;
                while let Some(&p) = parent.get(cursor) {
                    path.push(p.clone());
                    cursor = p;
                }
                path.reverse();
                return Some(path);
            }
            for &n in next.get(at).into_iter().flatten() {
                if seen.insert(n) {
                    parent.insert(n, at);
                    queue.push_back(n);
                }
            }
        }
        None
    }
}

/// Tarjan's strongly connected components of a graph given as adjacency lists (iterative, so
/// a long chain cannot overflow the stack). Each component's indices are sorted.
fn tarjan(out: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = out.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut next = 0;
    let mut components = Vec::new();
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (v, ref mut i)) = work.last_mut() {
            if let Some(&w) = out[v].get(*i) {
                *i += 1;
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let mut component = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    component.push(w);
                    if w == v {
                        break;
                    }
                }
                component.sort_unstable();
                components.push(component);
            }
        }
    }
    components
}

#[cfg(test)]
mod tests;
