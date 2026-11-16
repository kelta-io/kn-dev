#![allow(clippy::unwrap_used)]

use super::*;
use crate::package::{self, RecordFile};
use crate::{Kind, SystemCollectionRegistry};
use serde_json::json;

fn core() -> Package {
    package::core().unwrap()
}
fn route_mut(package: &mut Package) -> &mut serde_json::Map<String, Value> {
    package
        .records
        .iter_mut()
        .find(|file| file.collection == "ui-routes")
        .unwrap()
        .records
        .iter_mut()
        .find(|r| r["target"]["kind"] == "component")
        .unwrap()
}

#[test]
fn components_validate_against_component_v1() {
    let package = core();
    assert!(check(&package, &[]).is_empty(), "{:?}", check(&package, &[]));
    for (field, broken) in [
        ("version", json!("latest")),
        ("placements", json!(["unknown"])),
        (
            "propsSchema",
            json!({"type":"object", "properties":{"links":{"type":"string"}}}),
        ),
    ] {
        let mut package = core();
        let component = &mut package
            .records
            .iter_mut()
            .find(|f| f.collection == COMPONENTS)
            .unwrap()
            .records[0];
        component.insert(field.into(), broken);
        assert!(!check(&package, &[]).is_empty(), "invalid {field} accepted");
    }
}

#[test]
fn component_targets_name_route_components() {
    for key in ["missing.component", "kn.button"] {
        let mut package = core();
        route_mut(&mut package)["target"]["ref"] = json!(key);
        assert!(
            check(&package, &[])
                .iter()
                .any(|p| p.contains(key) && p.contains("route placement"))
        );
    }
}

#[test]
fn record_actions_name_record_action_components() {
    let mut package = core();
    let route = route_mut(&mut package);
    route["target"] =
        json!({"kind":"component","ref":"kn.record-detail","params":{"actions":["kn.button","missing.action",12]}});
    let problems = check(&package, &[]);
    assert_eq!(
        problems
            .iter()
            .filter(|p| p.contains("record-action placement"))
            .count(),
        3
    );
}

#[test]
fn package_dependencies_supply_component_targets() {
    let dependency = core();
    let mut module = core();
    module.records = vec![RecordFile { collection: "ui-routes".into(), records: vec![
        json!({"name":"module.home","path":"/module","area":"app","chrome":"app","target":{"kind":"component","ref":"kn.record-list"}}).as_object().unwrap().clone()
    ]}];
    assert!(!check(&module, &[]).is_empty());
    assert!(check(&module, &[&dependency]).is_empty());
    module.records.push(dependency.records_of(COMPONENTS).unwrap().clone());
    assert!(
        check(&module, &[&dependency])
            .iter()
            .any(|p| p.contains("duplicate key"))
    );
}

#[test]
fn components_is_a_readonly_config_collection() {
    let registry = SystemCollectionRegistry::build(package::core_without_platform(), Vec::new(), &[], 100000).unwrap();
    let collection = registry.get(COMPONENTS).unwrap();
    assert_eq!(collection.kind(), Kind::Config);
    assert!(collection.spec.read_only);
    assert_eq!(collection.natural_key(), ["key"]);
    assert_eq!(collection.spec.display_field.as_deref(), Some("displayName"));
    assert!(collection.spec.read_permission.is_none());
}
