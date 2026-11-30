//! kn-dev spec p2/45 R1–R4: the core reaches the camera, the location and the ink renderer only
//! through effects a host offered. Every render fixture is replayed twice: as recorded, where the
//! fixtures that offer `scanner`, `location` and `ink` ask for `scanner.scan`, `location.locate`
//! and `ink.render`; and with the context's `capabilities` removed, where no step asks for any of
//! them. Uploads are R4's: they are the core's `upload` effect, gated by p2/46 R44's egress.

#![allow(clippy::expect_used)] // a missing fixture is the test's own failure

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kn_ui_core::UiCore;
use serde_json::Value;

const PORT_EFFECTS: [&str; 3] = ["scanner.scan", "location.locate", "ink.render"];

fn fixtures() -> Vec<(String, Value)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("the fixtures")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "json") {
                out.push(path);
            }
        }
    }
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kn-protocol/ui/conformance/render");
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    paths
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("a fixture");
            let name = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .display()
                .to_string();
            (name, serde_json::from_str(&text).expect("JSON"))
        })
        .collect()
}

/// The port effects a replay of `fixture` under `context` asks for.
fn port_effects(fixture: &Value, context: Value) -> BTreeSet<String> {
    let mut core = UiCore::new(&fixture["catalog"], fixture["manifest"].clone(), context);
    let mut asked = BTreeSet::new();
    for step in fixture["steps"].as_array().into_iter().flatten() {
        let output = core.handle(&step["input"], None);
        for effect in output.effects {
            if let Some(kind) = effect["kind"]
                .as_str()
                .filter(|kind| PORT_EFFECTS.contains(kind))
            {
                asked.insert(kind.to_owned());
            }
        }
    }
    asked
}

#[test]
fn a_port_is_asked_for_only_when_the_host_offers_it() {
    let mut offered = BTreeSet::new();
    for (name, fixture) in fixtures() {
        offered.extend(port_effects(&fixture, fixture["context"].clone()));
        let mut context = fixture["context"].clone();
        if let Some(members) = context.as_object_mut() {
            members.remove("capabilities");
        }
        let asked = port_effects(&fixture, context);
        assert!(
            asked.is_empty(),
            "{name}: asked for {asked:?} with no capability offered"
        );
    }
    // Not vacuous: the fixtures that offer each port do ask for it.
    let every: BTreeSet<String> = PORT_EFFECTS.iter().map(|kind| (*kind).to_owned()).collect();
    assert_eq!(offered, every);
}
