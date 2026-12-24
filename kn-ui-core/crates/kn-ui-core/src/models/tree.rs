//! The tree's row model (kn-dev spec p2/42 R18–R21, C10; p2/46 R48): the loaded tree is a map of
//! nodes and a map of child lists by parent key; `visible_rows` flattens what is expanded into
//! the rows a renderer draws, with the ARIA tree pattern's level, set size and position on each.
//! The port of `tree/model.ts`, on kn-protocol `ui/conformance/tree/*.json`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{Map, Value};

/// The root's parent key.
pub(crate) const ROOT: &str = "";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TreeNode {
    /// `<level>/<id>`: unique across levels, since two collections may share an id.
    pub(crate) key: String,
    pub(crate) level: String,
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) badge: Option<String>,
    pub(crate) status: Option<String>,
    /// The level can hold no children.
    pub(crate) leaf: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ChildList {
    /// Node keys, in the server's order.
    pub(crate) nodes: Vec<String>,
    /// A further page exists: the list ends in a "Show more" row.
    pub(crate) more: bool,
    pub(crate) loading: bool,
    /// The list's total, when the server said; `aria-setsize` takes it.
    pub(crate) total: Option<u64>,
    pub(crate) error: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct TreeData {
    pub(crate) nodes: BTreeMap<String, TreeNode>,
    pub(crate) children: BTreeMap<String, ChildList>,
    /// Child counts from `_aggregate`; absent means not known yet.
    pub(crate) counts: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RowKind {
    Node {
        expanded: bool,
        has_children: bool,
        loading: bool,
        setsize: usize,
        posinset: usize,
    },
    More {
        loading: bool,
    },
    Loading,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TreeRow {
    pub(crate) key: String,
    pub(crate) parent: String,
    /// `aria-level`: 1 for a root.
    pub(crate) depth: usize,
    pub(crate) kind: RowKind,
    /// The node's label (node rows only; `typeAhead` reads it).
    pub(crate) label: String,
}

pub(crate) fn node_key(level: &str, id: &str) -> String {
    format!("{level}/{id}")
}

#[cfg(test)]
fn text(value: &Value, name: &str) -> Option<String> {
    value.get(name).and_then(Value::as_str).map(str::to_owned)
}

impl TreeNode {
    #[cfg(test)]
    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let level = text(value, "level")?;
        let id = text(value, "id")?;
        Some(Self {
            key: text(value, "key").unwrap_or_else(|| node_key(&level, &id)),
            level,
            id,
            label: text(value, "label").unwrap_or_default(),
            badge: text(value, "badge"),
            status: text(value, "status"),
            leaf: value.get("leaf").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

impl ChildList {
    #[cfg(test)]
    pub(crate) fn from_json(value: &Value) -> Self {
        Self {
            nodes: value["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|key| key.as_str().map(str::to_owned))
                .collect(),
            more: value["more"].as_bool().unwrap_or(false),
            loading: value["loading"].as_bool().unwrap_or(false),
            total: value.get("total").and_then(Value::as_u64),
            error: value.get("error").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

impl TreeData {
    /// The fixtures' shape: `{nodes: [node…], children: {parent: list}, counts: {key: n}}`.
    #[cfg(test)]
    pub(crate) fn from_json(value: &Value) -> Self {
        Self {
            nodes: value["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(TreeNode::from_json)
                .map(|node| (node.key.clone(), node))
                .collect(),
            children: value["children"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(parent, list)| (parent.clone(), ChildList::from_json(list)))
                .collect(),
            counts: value["counts"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(key, count)| count.as_u64().map(|count| (key.clone(), count)))
                .collect(),
        }
    }

    /// Whether a node may have children: unknown counts keep the expander until the read says.
    pub(crate) fn has_children(&self, key: &str) -> bool {
        self.nodes
            .get(key)
            .is_some_and(|node| self.may_have_children(node, self.children.get(key)))
    }

    /// [`Self::has_children`] for a node and its child list already looked up.
    fn may_have_children(&self, node: &TreeNode, list: Option<&ChildList>) -> bool {
        if node.leaf {
            return false;
        }
        if let Some(list) = list
            && !list.loading
            && !list.more
            && !list.error
        {
            return !list.nodes.is_empty();
        }
        self.counts.get(&node.key).is_none_or(|count| *count > 0)
    }

    /// The visible rows, depth first: an expanded node's children follow it (R18). Keys in
    /// `hidden` are never shown, with everything under them.
    pub(crate) fn visible_rows(
        &self,
        expanded: &BTreeSet<String>,
        hidden: &BTreeSet<String>,
    ) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        self.walk(ROOT, 1, expanded, hidden, &mut seen, &mut rows);
        rows
    }

    fn walk<'a>(
        &'a self,
        parent: &str,
        depth: usize,
        expanded: &BTreeSet<String>,
        hidden: &BTreeSet<String>,
        seen: &mut HashSet<&'a str>,
        rows: &mut Vec<TreeRow>,
    ) {
        let status_row = |kind: RowKind, suffix: &str| TreeRow {
            key: format!("{parent}#{suffix}"),
            parent: parent.to_owned(),
            depth,
            kind,
            label: String::new(),
        };
        let Some(list) = self.children.get(parent) else {
            rows.push(status_row(RowKind::Loading, "loading"));
            return;
        };
        // Each row's node and child list are looked up once: a tree may show thousands of rows.
        let shown: Vec<(&'a str, &'a TreeNode)> = list
            .nodes
            .iter()
            .filter(|key| !hidden.contains(*key) && !seen.contains(key.as_str()))
            .filter_map(|key| self.nodes.get(key).map(|node| (key.as_str(), node)))
            .collect();
        if shown.is_empty() && list.loading {
            rows.push(status_row(RowKind::Loading, "loading"));
            return;
        }
        let missing = list.nodes.len() - shown.len();
        let total = usize::try_from(list.total.unwrap_or(0)).unwrap_or(usize::MAX);
        let setsize = shown.len().max(total.saturating_sub(missing));
        for (index, (key, node)) in shown.into_iter().enumerate() {
            // A cycle in loaded data never loops.
            seen.insert(key);
            let below = self.children.get(key);
            let children = self.may_have_children(node, below);
            let open = children && expanded.contains(key);
            rows.push(TreeRow {
                key: key.to_owned(),
                parent: parent.to_owned(),
                depth,
                kind: RowKind::Node {
                    expanded: open,
                    has_children: children,
                    loading: below.is_some_and(|list| list.loading),
                    setsize,
                    posinset: index + 1,
                },
                label: node.label.clone(),
            });
            if open {
                self.walk(key, depth + 1, expanded, hidden, seen, rows);
            }
        }
        if list.error {
            rows.push(status_row(RowKind::Error, "error"));
        } else if list.more {
            rows.push(status_row(
                RowKind::More {
                    loading: list.loading,
                },
                "more",
            ));
        }
    }

    /// Every loaded node under `key`, depth first (not `key` itself).
    pub(crate) fn loaded_descendants(&self, key: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::from([key.to_owned()]);
        let children_of = |key: &str| -> Vec<String> {
            self.children
                .get(key)
                .map(|list| list.nodes.iter().rev().cloned().collect())
                .unwrap_or_default()
        };
        let mut stack = children_of(key);
        while let Some(next) = stack.pop() {
            if !seen.insert(next.clone()) {
                continue;
            }
            stack.extend(children_of(&next));
            out.push(next);
        }
        out
    }

    /// True when `key` or a loaded node under it may have children that are not loaded.
    pub(crate) fn has_unloaded(&self, key: &str) -> bool {
        std::iter::once(key.to_owned())
            .chain(self.loaded_descendants(key))
            .any(|each| {
                self.has_children(&each)
                    && self
                        .children
                        .get(&each)
                        .is_none_or(|list| list.more || list.loading)
            })
    }

    /// A checkbox's state: `mixed` when some, not all, of its loaded subtree is checked.
    pub(crate) fn check_state(&self, checked: &BTreeSet<String>, key: &str) -> &'static str {
        let below = self.loaded_descendants(key);
        if below.is_empty() {
            return if checked.contains(key) {
                "checked"
            } else {
                "unchecked"
            };
        }
        let total = below.len() + 1;
        let count = usize::from(checked.contains(key))
            + below.iter().filter(|each| checked.contains(*each)).count();
        if count == total {
            "checked"
        } else if count == 0 {
            "unchecked"
        } else {
            "mixed"
        }
    }

    /// Checking a node checks its loaded descendants; unchecking clears them (R21). Returns the
    /// new set and whether it is `partial` (a checked node has descendants that are not loaded).
    pub(crate) fn toggle_check(
        &self,
        checked: &BTreeSet<String>,
        key: &str,
    ) -> (BTreeSet<String>, bool) {
        let mut next = checked.clone();
        let on = self.check_state(checked, key) != "checked";
        for each in std::iter::once(key.to_owned()).chain(self.loaded_descendants(key)) {
            if on {
                next.insert(each);
            } else {
                next.remove(&each);
            }
        }
        let partial = self.partial_of(&next);
        (next, partial)
    }

    pub(crate) fn partial_of(&self, checked: &BTreeSet<String>) -> bool {
        checked
            .iter()
            .any(|key| self.nodes.contains_key(key) && self.has_unloaded(key))
    }

    /// The ancestor keys of `key` in loaded data, root first.
    pub(crate) fn path_of(&self, key: &str) -> Vec<String> {
        let mut parents: BTreeMap<&str, &str> = BTreeMap::new();
        // The server's order of parents: `children` iterates in key order here, and a child under
        // two parents takes the first; a well-formed tree has one.
        for (parent, list) in &self.children {
            for child in &list.nodes {
                parents.entry(child.as_str()).or_insert(parent.as_str());
            }
        }
        let mut path = Vec::new();
        let mut seen: BTreeSet<&str> = BTreeSet::from([key]);
        let mut current = parents.get(key).copied();
        while let Some(step) = current {
            if step == ROOT || !seen.insert(step) {
                break;
            }
            path.insert(0, step.to_owned());
            current = parents.get(step).copied();
        }
        path
    }
}

/// What a key press does (the WAI-ARIA tree pattern, R19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyEffect {
    Focus(usize),
    Expand(String),
    Collapse(String),
    ExpandSiblings(Vec<String>),
    Activate(usize),
    None,
}

impl KeyEffect {
    #[cfg(test)]
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::Focus(index) => serde_json::json!({"type": "focus", "index": index}),
            Self::Expand(key) => serde_json::json!({"type": "expand", "key": key}),
            Self::Collapse(key) => serde_json::json!({"type": "collapse", "key": key}),
            Self::ExpandSiblings(keys) => {
                serde_json::json!({"type": "expandSiblings", "keys": keys})
            }
            Self::Activate(index) => serde_json::json!({"type": "activate", "index": index}),
            Self::None => serde_json::json!({"type": "none"}),
        }
    }
}

/// Up and Down move, Right expands or enters, Left collapses or goes to the parent, Home and End,
/// `*` expands the siblings, Enter and Space activate.
pub(crate) fn key_effect(rows: &[TreeRow], index: usize, key: &str) -> KeyEffect {
    let Some(row) = rows.get(index) else {
        return if !rows.is_empty() && (key == "ArrowDown" || key == "Home") {
            KeyEffect::Focus(0)
        } else {
            KeyEffect::None
        };
    };
    let node = match &row.kind {
        RowKind::Node {
            expanded,
            has_children,
            ..
        } => Some((*expanded, *has_children)),
        _ => None,
    };
    match key {
        "ArrowDown" if index + 1 < rows.len() => KeyEffect::Focus(index + 1),
        "ArrowUp" if index > 0 => KeyEffect::Focus(index - 1),
        "Home" => KeyEffect::Focus(0),
        "End" => KeyEffect::Focus(rows.len() - 1),
        "ArrowRight" => match node {
            Some((false, true)) => KeyEffect::Expand(row.key.clone()),
            Some((true, true))
                if rows
                    .get(index + 1)
                    .is_some_and(|next| next.parent == row.key) =>
            {
                KeyEffect::Focus(index + 1)
            }
            _ => KeyEffect::None,
        },
        "ArrowLeft" => {
            if node.is_some_and(|(expanded, _)| expanded) {
                return KeyEffect::Collapse(row.key.clone());
            }
            rows.iter()
                .position(|each| each.key == row.parent)
                .map_or(KeyEffect::None, KeyEffect::Focus)
        }
        "*" => {
            let keys: Vec<String> = rows
                .iter()
                .filter(|each| {
                    each.parent == row.parent
                        && matches!(
                            each.kind,
                            RowKind::Node {
                                has_children: true,
                                expanded: false,
                                ..
                            }
                        )
                })
                .map(|each| each.key.clone())
                .collect();
            if keys.is_empty() {
                KeyEffect::None
            } else {
                KeyEffect::ExpandSiblings(keys)
            }
        }
        "Enter" | " " => KeyEffect::Activate(index),
        _ => KeyEffect::None,
    }
}

/// The next node row after `from` whose label starts with `text` (case-folded), wrapping.
pub(crate) fn type_ahead(rows: &[TreeRow], from: usize, text: &str) -> Option<usize> {
    let wanted = text.to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    (1..=rows.len())
        .map(|step| (from + step) % rows.len())
        .find(|index| {
            let row = &rows[*index];
            matches!(row.kind, RowKind::Node { .. })
                && row.label.to_lowercase().starts_with(&wanted)
        })
}

/// The window of rows a virtualized list draws: the rows in view plus `overscan` each side.
pub(crate) fn row_window(
    count: usize,
    scroll_top: f64,
    viewport: f64,
    row_height: f64,
    overscan: usize,
) -> (usize, usize) {
    if count == 0 || row_height <= 0.0 || !row_height.is_finite() {
        return (0, 0);
    }
    // Non-negative and finite, so the casts saturate at the row count below.
    let first = (scroll_top.max(0.0) / row_height).floor() as usize;
    let last = ((scroll_top.max(0.0) + viewport.max(0.0)) / row_height).ceil() as usize;
    (
        first.saturating_sub(overscan),
        count.min(last.saturating_add(overscan)),
    )
}

/// Labels compared the way search results sort (R20): case-folded, then as written. The web's
/// `localeCompare` is the host's collation; the core has none, so every host sorts alike.
fn by_label(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// Search results (R20) as tree data: each hit under its fetched path, ancestors expanded.
pub(crate) fn search_data(hits: &[(TreeNode, Vec<TreeNode>)]) -> (TreeData, BTreeSet<String>) {
    let mut nodes: BTreeMap<String, TreeNode> = BTreeMap::new();
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut expanded = BTreeSet::new();
    for (node, path) in hits {
        let mut parent = ROOT.to_owned();
        for (index, step) in path.iter().chain(std::iter::once(node)).enumerate() {
            nodes.insert(step.key.clone(), step.clone());
            let list = children.entry(parent.clone()).or_default();
            if !list.contains(&step.key) {
                list.push(step.key.clone());
            }
            if index < path.len() {
                expanded.insert(step.key.clone());
            }
            parent.clone_from(&step.key);
        }
    }
    let label = |key: &String| {
        nodes
            .get(key)
            .map_or("", |node| node.label.as_str())
            .to_owned()
    };
    let mut lists: BTreeMap<String, ChildList> = children
        .into_iter()
        .map(|(parent, mut keys)| {
            keys.sort_by(|a, b| by_label(&label(a), &label(b)));
            (
                parent,
                ChildList {
                    nodes: keys,
                    ..ChildList::default()
                },
            )
        })
        .collect();
    lists.entry(ROOT.to_owned()).or_default();
    // Only the hits' paths are known: a node without a list here shows no children.
    let counts = nodes
        .keys()
        .map(|key| {
            (
                key.clone(),
                lists.get(key).map_or(0, |list| list.nodes.len() as u64),
            )
        })
        .collect();
    (
        TreeData {
            nodes,
            children: lists,
            counts,
        },
        expanded,
    )
}

impl TreeRow {
    /// The row as the fixtures compact it (and the model's row, R25).
    pub(crate) fn to_json(&self) -> Value {
        let mut row = Map::new();
        let kind = match &self.kind {
            RowKind::Node { .. } => "node",
            RowKind::More { .. } => "more",
            RowKind::Loading => "loading",
            RowKind::Error => "error",
        };
        row.insert("kind".into(), Value::from(kind));
        row.insert("key".into(), Value::from(self.key.clone()));
        row.insert("depth".into(), Value::from(self.depth));
        if let RowKind::Node {
            expanded,
            has_children,
            setsize,
            posinset,
            ..
        } = self.kind
        {
            row.insert("expanded".into(), Value::from(expanded));
            row.insert("hasChildren".into(), Value::from(has_children));
            row.insert("setsize".into(), Value::from(setsize));
            row.insert("posinset".into(), Value::from(posinset));
        }
        Value::Object(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/tree/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
    }

    fn set(value: &Value) -> BTreeSet<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn rows_vectors() {
        let file = fixture("rows.json");
        let data = TreeData::from_json(&file["data"]);
        for case in file["cases"].as_array().unwrap() {
            let rows = data.visible_rows(&set(&case["expanded"]), &set(&case["hidden"]));
            let rows: Vec<Value> = rows.iter().map(TreeRow::to_json).collect();
            assert_eq!(Value::Array(rows), case["expect"], "{}", case["name"]);
        }
        let cycle = &file["cycle"];
        let cyclic = TreeData::from_json(&cycle["data"]);
        let rows: Vec<Value> = cyclic
            .visible_rows(&set(&cycle["expanded"]), &BTreeSet::new())
            .iter()
            .map(TreeRow::to_json)
            .collect();
        assert_eq!(Value::Array(rows), cycle["expect"]);
        assert_eq!(data.path_of("task/k1"), vec!["template/t1", "stage/s1"]);
        assert!(data.path_of("template/t1").is_empty());
    }

    #[test]
    fn checkbox_vectors() {
        let file = fixture("checkbox.json");
        let data = TreeData::from_json(&file["data"]);
        for case in file["cases"].as_array().unwrap() {
            let mut checked = BTreeSet::new();
            let mut partial = false;
            for key in case["toggle"].as_array().unwrap() {
                (checked, partial) = data.toggle_check(&checked, key.as_str().unwrap());
            }
            assert_eq!(checked, set(&case["checked"]), "{}", case["name"]);
            assert_eq!(
                partial,
                case["partial"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
            for (key, state) in case["state"].as_object().unwrap() {
                assert_eq!(
                    data.check_state(&checked, key),
                    state,
                    "{}: {key}",
                    case["name"]
                );
            }
        }
    }

    #[test]
    fn keyboard_vectors() {
        let file = fixture("keyboard.json");
        let rows: Vec<TreeRow> = file["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let parent = row["parent"].as_str().unwrap().to_owned();
                TreeRow {
                    key: row["key"].as_str().unwrap().to_owned(),
                    depth: if parent.is_empty() { 1 } else { 2 },
                    parent,
                    kind: RowKind::Node {
                        expanded: row["expanded"].as_bool().unwrap(),
                        has_children: row["hasChildren"].as_bool().unwrap(),
                        loading: false,
                        setsize: 1,
                        posinset: 1,
                    },
                    label: row["label"].as_str().unwrap().to_owned(),
                }
            })
            .collect();
        for case in file["cases"].as_array().unwrap() {
            let from = usize::try_from(case["from"].as_u64().unwrap()).unwrap();
            let effect = key_effect(&rows, from, case["key"].as_str().unwrap());
            assert_eq!(
                effect.to_json(),
                case["effect"],
                "{} from {from}",
                case["key"]
            );
        }
        for case in file["typeAhead"].as_array().unwrap() {
            let from = usize::try_from(case["from"].as_u64().unwrap()).unwrap();
            let found = type_ahead(&rows, from, case["text"].as_str().unwrap())
                .map_or(-1, |index| i64::try_from(index).unwrap());
            assert_eq!(found, case["index"].as_i64().unwrap(), "{case}");
        }
        for case in file["window"].as_array().unwrap() {
            let (start, end) = row_window(
                usize::try_from(case["count"].as_u64().unwrap()).unwrap(),
                case["scrollTop"].as_f64().unwrap(),
                case["viewport"].as_f64().unwrap(),
                case["rowHeight"].as_f64().unwrap(),
                usize::try_from(case["overscan"].as_u64().unwrap()).unwrap(),
            );
            assert_eq!(
                (start as u64, end as u64),
                (
                    case["start"].as_u64().unwrap(),
                    case["end"].as_u64().unwrap()
                )
            );
        }
    }

    #[test]
    fn search_merges_hits_under_their_paths() {
        let node = |level: &str, id: &str, label: &str| TreeNode {
            key: node_key(level, id),
            level: level.into(),
            id: id.into(),
            label: label.into(),
            badge: None,
            status: None,
            leaf: level == "task",
        };
        let t1 = node("template", "t1", "Alpha");
        let s1 = node("stage", "s1", "Design");
        let (data, expanded) = search_data(&[
            (node("task", "k2", "Zeta"), vec![t1.clone(), s1.clone()]),
            (node("task", "k1", "Sketch"), vec![t1, s1]),
            (node("template", "t9", "Omega"), vec![]),
        ]);
        assert_eq!(
            data.children[ROOT].nodes,
            vec!["template/t1", "template/t9"]
        );
        assert_eq!(data.children["stage/s1"].nodes, vec!["task/k1", "task/k2"]);
        assert_eq!(
            expanded,
            BTreeSet::from(["template/t1".to_owned(), "stage/s1".to_owned()])
        );
        assert_eq!(data.counts["task/k1"], 0);
    }
}
