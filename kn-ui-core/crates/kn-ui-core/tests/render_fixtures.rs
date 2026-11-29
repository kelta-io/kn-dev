//! The Rust runner of the render fixtures (kn-dev spec p2/46 R54): every file in kn-protocol
//! `ui/conformance/render/` replayed on the core, each step's patches and effects compared with the
//! file, and the tree those patches build compared with the core's own.

use std::path::{Path, PathBuf};

use kn_ui_core::UiCore;
use serde_json::{Map, Value};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kn-protocol/ui/conformance/render")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "json") {
            out.push(path);
        }
    }
}

fn find<'a>(node: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    if node.get("id").and_then(Value::as_str) == Some(id) {
        return Some(node);
    }
    let slots = node.get_mut("slots")?.as_object_mut()?;
    for children in slots.values_mut() {
        for child in children.as_array_mut()?.iter_mut() {
            if let Some(found) = find(child, id) {
                return Some(found);
            }
        }
    }
    None
}

/// The parent's slot list holding the node `id`, and its index there.
fn locate(node: &Value, id: &str) -> Option<(String, String, usize)> {
    for (slot, children) in node.get("slots")?.as_object()? {
        for (index, child) in children.as_array()?.iter().enumerate() {
            if child.get("id").and_then(Value::as_str) == Some(id) {
                return Some((node["id"].as_str()?.to_owned(), slot.clone(), index));
            }
            if let Some(found) = locate(child, id) {
                return Some(found);
            }
        }
    }
    None
}

fn slot_list<'a>(root: &'a mut Value, parent: &str, slot: &str) -> &'a mut Vec<Value> {
    let node = find(root, parent).unwrap_or_else(|| panic!("no parent {parent}"));
    let slots = node["slots"]
        .as_object_mut()
        .unwrap_or_else(|| panic!("{parent} has no slots"));
    slots
        .entry(slot.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .unwrap_or_else(|| panic!("slot"))
}

/// Applies a patch to a tree, as a renderer's store does (`applyPatch`).
fn apply(tree: &mut Option<Value>, patch: &Value) {
    for op in patch["ops"].as_array().into_iter().flatten() {
        let kind = op["op"].as_str().unwrap_or_default();
        let id = op.get("id").and_then(Value::as_str).unwrap_or_default();
        if kind == "replace" && id == "$root" && op.get("node").is_some() {
            let view = patch
                .get("view")
                .cloned()
                .or_else(|| tree.as_ref().map(|t| t["view"].clone()))
                .unwrap_or(Value::Null);
            let mut doc = Map::new();
            doc.insert("contractVersion".into(), Value::from(1));
            doc.insert("session".into(), patch["session"].clone());
            doc.insert("generation".into(), patch["generation"].clone());
            doc.insert("view".into(), view);
            doc.insert("root".into(), op["node"].clone());
            *tree = Some(Value::Object(doc));
            continue;
        }
        let root = &mut tree
            .as_mut()
            .unwrap_or_else(|| panic!("a patch before any tree"))["root"];
        match (kind, op.get("path")) {
            ("insert", _) => {
                let list = slot_list(
                    root,
                    op["parent"].as_str().unwrap_or_default(),
                    op["slot"].as_str().unwrap_or_default(),
                );
                let index = op["index"].as_u64().unwrap_or(0) as usize;
                list.insert(index.min(list.len()), op["node"].clone());
            }
            ("remove" | "move", None) => {
                let (parent, slot, index) =
                    locate(root, id).unwrap_or_else(|| panic!("no node {id}"));
                let node = slot_list(root, &parent, &slot).remove(index);
                if kind == "move" {
                    let list = slot_list(
                        root,
                        op["parent"].as_str().unwrap_or_default(),
                        op["slot"].as_str().unwrap_or_default(),
                    );
                    let index = op["index"].as_u64().unwrap_or(0) as usize;
                    list.insert(index.min(list.len()), node);
                }
            }
            ("replace", None) => {
                let (parent, slot, index) =
                    locate(root, id).unwrap_or_else(|| panic!("no node {id}"));
                slot_list(root, &parent, &slot)[index] = op["node"].clone();
            }
            (other, None) => panic!("an op {other} without a path"),
            (_, Some(path)) => {
                let target = find(root, id).unwrap_or_else(|| panic!("no node {id}"));
                let segments: Vec<String> = path
                    .as_str()
                    .unwrap_or_default()
                    .split('/')
                    .skip(1)
                    .map(|s| s.replace("~1", "/").replace("~0", "~"))
                    .collect();
                let (last, init) = segments
                    .split_last()
                    .unwrap_or_else(|| panic!("empty path"));
                let mut parent = target;
                for segment in init {
                    parent = match parent {
                        Value::Array(items) => &mut items[segment.parse::<usize>().unwrap_or(0)],
                        other => &mut other[segment.as_str()],
                    };
                }
                match parent {
                    Value::Array(items) => match kind {
                        "add" if last == "-" => items.push(op["value"].clone()),
                        "add" => items.insert(last.parse().unwrap_or(0), op["value"].clone()),
                        "remove" => {
                            items.remove(last.parse().unwrap_or(0));
                        }
                        _ => items[last.parse::<usize>().unwrap_or(0)] = op["value"].clone(),
                    },
                    Value::Object(map) => {
                        if kind == "remove" {
                            map.remove(last);
                        } else {
                            map.insert(last.clone(), op["value"].clone());
                        }
                    }
                    _ => panic!("{id}: path {path} into a scalar"),
                }
            }
        }
    }
    if let Some(doc) = tree.as_mut() {
        doc["generation"] = patch["generation"].clone();
    }
}

fn first_difference(path: &str, expected: &Value, actual: &Value) -> Option<String> {
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for name in a.keys().chain(b.keys()) {
                match (a.get(name), b.get(name)) {
                    (Some(x), Some(y)) => {
                        if let Some(found) = first_difference(&format!("{path}/{name}"), x, y) {
                            return Some(found);
                        }
                    }
                    (x, y) => return Some(format!("{path}/{name}: expected {x:?}, got {y:?}")),
                }
            }
            None
        }
        (Value::Array(a), Value::Array(b)) => {
            for (index, (x, y)) in a.iter().zip(b).enumerate() {
                if let Some(found) = first_difference(&format!("{path}/{index}"), x, y) {
                    return Some(found);
                }
            }
            (a.len() != b.len()).then(|| {
                format!(
                    "{path}: expected {} items, got {}: {}",
                    a.len(),
                    b.len(),
                    Value::Array(b.clone())
                )
            })
        }
        _ => (expected != actual).then(|| format!("{path}: expected {expected}, got {actual}")),
    }
}

/// Replays one fixture; `Err` names the first step that differs.
fn replay(file: &Value) -> Result<(), String> {
    let mut core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    let mut built: Option<Value> = None;
    for (index, step) in file["steps"].as_array().into_iter().flatten().enumerate() {
        let note = step.get("note").and_then(Value::as_str).unwrap_or_default();
        let output = core
            .handle(&step["input"], step.get("now").and_then(Value::as_str))
            .to_json();
        let expected = serde_json::json!({"patches": step["expect"]["patches"], "effects": step["expect"]["effects"]});
        if let Some(difference) = first_difference("", &expected, &output) {
            return Err(format!("step {index} ({note}): {difference}"));
        }
        for patch in output["patches"].as_array().into_iter().flatten() {
            apply(&mut built, patch);
        }
        let tree = core.tree("s1").cloned();
        if tree.is_some() && built != tree {
            return Err(format!(
                "step {index} ({note}): the patches do not build the core's tree"
            ));
        }
        if let Some(want) = step["expect"].get("tree")
            && Some(want) != tree.as_ref()
        {
            return Err(format!("step {index} ({note}): the tree differs"));
        }
    }
    Ok(())
}

/// `KN_WRITE_CORE_FIXTURES=1`: each `runners: ["core"]` file's `expect` recorded from the core
/// (its inputs are written by hand; review a rewrite like code, R52).
fn record(path: &Path, file: &mut Value) {
    let mut core = UiCore::new(
        &file["catalog"],
        file["manifest"].clone(),
        file["context"].clone(),
    );
    for step in file["steps"].as_array_mut().into_iter().flatten() {
        let now = step.get("now").and_then(Value::as_str).map(str::to_owned);
        let output = core.handle(&step["input"], now.as_deref()).to_json();
        let keep_tree = step["expect"].get("tree").is_some();
        let mut expect =
            serde_json::json!({"patches": output["patches"], "effects": output["effects"]});
        if keep_tree {
            expect["tree"] = core.tree("s1").cloned().unwrap_or(Value::Null);
        }
        step["expect"] = expect;
    }
    let text = serde_json::to_string_pretty(file).unwrap_or_else(|error| panic!("{error}"));
    std::fs::write(path, format!("{text}\n"))
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

fn core_only(file: &Value) -> bool {
    file.get("runners") == Some(&serde_json::json!(["core"]))
}

#[test]
fn every_render_fixture() {
    let mut paths = Vec::new();
    files(&fixtures_dir(), &mut paths);
    // `KN_FIXTURE=<part of a path>` replays only the matching files.
    if let Ok(only) = std::env::var("KN_FIXTURE") {
        paths.retain(|path| path.to_string_lossy().contains(&only));
    }
    assert!(!paths.is_empty(), "no render fixtures");
    let mut failures = Vec::new();
    for path in &paths {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let mut file: Value = serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        if std::env::var("KN_WRITE_CORE_FIXTURES").as_deref() == Ok("1") && core_only(&file) {
            record(path, &mut file);
        }
        let name = path
            .strip_prefix(fixtures_dir())
            .unwrap_or(path)
            .display()
            .to_string();
        if let Err(problem) = replay(&file) {
            failures.push(format!("{name}: {problem}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} fixtures differ:\n{}",
        failures.len(),
        paths.len(),
        failures.join("\n")
    );
}
