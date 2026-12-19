#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use core_config_tree::TreeFile;
use core_metadata::config::NoPlatformRows;
use serde_json::json;

use super::*;
use crate::testing::{World, node, registry_with_a_sidecar};

fn file(path: &str, content: &Value) -> TreeFile {
    TreeFile {
        path: path.to_owned(),
        content: content.to_string(),
    }
}

fn item(kind: &str, key: &str, content: &Value) -> TreeFile {
    file(&path::item(kind, key).unwrap(), content)
}

/// The edge's kind of setting: its value differs per environment.
struct EnvDefinition;

impl PlatformRows for EnvDefinition {
    fn row(&self, resource: &str, key: &str) -> Option<Value> {
        (resource == "setting-definitions" && key == "site.origins")
            .then(|| json!({"key": key, "schema": {"type": "array", "x-kn-env": true}}))
    }
}

fn hydrate_in(world: &World, files: Vec<TreeFile>, platform: &dyn PlatformRows) -> Result<Desired, PlanError> {
    let received = receive(files).unwrap();
    hydrate(
        &received,
        "dev",
        Some(Mode::Merge),
        &world.types,
        platform,
        &world.snapshot_with(platform),
    )
}

fn picklist(description: Value) -> Value {
    json!({"name": "colours", "values": [], "restricted": false, "description": description})
}

fn with_a_sidecar() -> World {
    let mut world = World::new();
    world.types = ConfigTypes::new(registry_with_a_sidecar());
    world
}

const POINTER: &str = "/description";

fn sidecar_path() -> String {
    path::sidecar("global-picklists", "colours", POINTER, "md").unwrap()
}

#[test]
fn legacy_and_readable_paths_cannot_duplicate_an_item() {
    let world = World::new();
    let value = json!({"name": "Example"});
    let old = file("profiles/k~%45xample.json", &value);
    let readable = item("profiles", "Example", &value);
    assert!(hydrate_in(&world, vec![old.clone()], &NoPlatformRows).is_ok());
    assert!(hydrate_in(&world, vec![readable.clone()], &NoPlatformRows).is_ok());
    assert!(matches!(
        hydrate_in(&world, vec![old, readable], &NoPlatformRows),
        Err(PlanError::TreeInvalid(_))
    ));
}

/// R5: a `$knFile` marker takes the text of its derived path, and the file must be that path,
/// must exist and must be used.
#[test]
fn authored_sidecar_positions() {
    let world = with_a_sidecar();
    let derived = sidecar_path();
    let marked = item("global-picklists", "colours", &picklist(json!({"$knFile": derived})));
    let text = TreeFile {
        path: derived.clone(),
        content: "# Colours\n".into(),
    };
    let desired = hydrate_in(&world, vec![marked.clone(), text.clone()], &NoPlatformRows).unwrap();
    assert_eq!(
        desired.items[&node("global-picklists", "colours")]["description"],
        json!("# Colours\n")
    );

    let refused = |files| {
        matches!(
            hydrate_in(&world, files, &NoPlatformRows),
            Err(PlanError::TreeInvalid(_))
        )
    };
    assert!(refused(vec![marked.clone()]), "the sidecar is missing");
    let plain = item("global-picklists", "colours", &picklist(json!("inline")));
    assert!(refused(vec![plain, text.clone()]), "nothing references the sidecar");
    let elsewhere = item(
        "global-picklists",
        "colours",
        &picklist(json!({"$knFile": "sidecars/s~0000.md"})),
    );
    assert!(refused(vec![elsewhere, text]), "the marker names another path");
}

/// R5: a marker where the schema has no annotation is an ordinary value.
#[test]
fn marker_at_unannotated_position_is_literal() {
    let world = World::new();
    let literal = json!({"$knFile": "sidecars/s~0000.md"});
    let key = "tenant:site.free";
    let content = json!({"scope": "tenant", "key": "site.free", "value": literal});
    let desired = hydrate_in(&world, vec![item("setting-values", key, &content)], &NoPlatformRows).unwrap();
    assert_eq!(desired.items[&node("setting-values", key)]["value"], literal);
}

fn origins(value: &Value) -> TreeFile {
    let content = json!({"scope": "tenant", "key": "site.origins", "value": value});
    item("setting-values", "tenant:site.origins", &content)
}

fn overlay(value: Value) -> TreeFile {
    let entry = json!({"type": "setting-values", "key": "tenant:site.origins", "pointer": "/value", "value": value});
    file(&path::environment("dev").unwrap(), &json!({"entries": [entry]}))
}

/// R4: an environment position takes its value from the selected overlay.
#[test]
fn an_overlay_fills_a_marked_position() {
    let world = World::new();
    let marked = origins(&json!({"$knEnv": "/value"}));
    let desired = hydrate_in(&world, vec![marked, overlay(json!(["a"]))], &EnvDefinition).unwrap();
    assert_eq!(
        desired.items[&node("setting-values", "tenant:site.origins")]["value"],
        json!(["a"])
    );
}

#[test]
fn an_overlay_must_match_the_positions() {
    let world = World::new();
    let marked = origins(&json!({"$knEnv": "/value"}));
    assert!(matches!(
        hydrate_in(&world, vec![marked], &EnvDefinition),
        Err(PlanError::OverlayMismatch { .. })
    ));
    assert!(matches!(
        hydrate_in(&world, vec![origins(&json!(["inline"]))], &EnvDefinition),
        Err(PlanError::EnvValueInBase { .. })
    ));
    let free = json!({"scope": "tenant", "key": "site.free", "value": 1});
    let unused = vec![item("setting-values", "tenant:site.free", &free), overlay(json!(["a"]))];
    assert!(matches!(
        hydrate_in(&world, unused, &EnvDefinition),
        Err(PlanError::OverlayMismatch { .. })
    ));
}

#[test]
fn receive_refuses_collisions() {
    let two = vec![
        TreeFile {
            path: "profiles/k~a.json".into(),
            content: "{}".into(),
        },
        TreeFile {
            path: "PROFILES/k~a.json".into(),
            content: "{}".into(),
        },
    ];
    assert!(matches!(receive(two), Err(PlanError::TreeInvalid(_))));
}

#[test]
fn an_empty_full_tree_is_refused() {
    let world = World::new();
    let received = receive(Vec::new()).unwrap();
    let hydrated = hydrate(
        &received,
        "dev",
        Some(Mode::Full),
        &world.types,
        &NoPlatformRows,
        &world.snapshot(),
    );
    assert!(matches!(hydrated, Err(PlanError::TreeEmpty)));
}

#[test]
fn an_authored_tree_names_its_mode() {
    let world = World::new();
    let received = receive(vec![item("profiles", "a", &json!({"name": "a"}))]).unwrap();
    let hydrated = hydrate(&received, "dev", None, &world.types, &NoPlatformRows, &world.snapshot());
    assert!(matches!(hydrated, Err(PlanError::Payload(_))));
}

mod limits {
    use super::*;

    fn tree(files: usize, bytes: usize) -> Received {
        receive(
            (0..files)
                .map(|i| TreeFile {
                    path: format!("profiles/k~{i}.json"),
                    content: "x".repeat(bytes),
                })
                .collect(),
        )
        .unwrap()
    }

    const OPEN: TreeLimits = TreeLimits {
        apply_files: 10,
        export_files: 10,
        export_content_bytes: 1000,
    };

    /// R45: each bound refuses before an item is parsed, and names itself.
    #[test]
    fn checked_while_reading() {
        assert!(tree(3, 10).check(&OPEN).is_ok());
        let apply = TreeLimits { apply_files: 2, ..OPEN };
        let export = TreeLimits {
            export_files: 2,
            ..OPEN
        };
        let bytes = TreeLimits {
            export_content_bytes: 20,
            ..OPEN
        };
        let named = |limits: &TreeLimits| match tree(3, 10).check(limits) {
            Err(PlanError::Limit(name)) => name,
            other => panic!("{other:?}"),
        };
        assert_eq!(named(&apply), "config.apply.max-files");
        assert_eq!(named(&export), "export.max-files");
        assert_eq!(named(&bytes), "export.max-content-bytes");
    }
}
