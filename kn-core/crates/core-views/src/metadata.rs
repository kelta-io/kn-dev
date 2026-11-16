//! Checks of core's seeded rows against the seeded catalog (kn-dev spec p4/09 C1: the modules
//! pages are rows whose views hold catalog blocks, never compiled pages).

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::Value;

    use crate::Descriptor;
    use crate::catalog::tests::{MODULE_ACTIONS, MODULE_BLOCKS, seeded};

    /// The modules views of Annex A.
    const VIEWS: [&str; 7] = [
        "core.modules",
        "core.modules.plan",
        "core.modules.detail",
        "core.modules.apply",
        "core.modules.dead-letter",
        "core.module-registry",
        "core.module-registry.version",
    ];

    fn walk<'a>(nodes: &'a Value, out: &mut Vec<&'a Value>) {
        for node in nodes.as_array().into_iter().flatten() {
            out.push(node);
            for slot in node["slots"].as_object().into_iter().flat_map(|slots| slots.values()) {
                walk(slot, out);
            }
        }
    }

    /// C1, C4: every node of every modules view is a catalog block placeable in a view, each
    /// record action it names is a catalog record action, the views are published setup views,
    /// and between them they place each of the six module blocks (so none is a dead entry).
    #[test]
    fn modules_views_hold_only_catalog_blocks() {
        let catalog: BTreeMap<String, Descriptor> = seeded()
            .iter()
            .filter_map(Descriptor::from_record)
            .map(|descriptor| (descriptor.key.clone(), descriptor))
            .collect();
        let file: Value = serde_json::from_str(include_str!("../../../metadata/system/records/ui-views.json")).unwrap();
        let views = file["records"].as_array().unwrap();
        let mut placed = BTreeSet::new();
        for name in VIEWS {
            let view = views
                .iter()
                .find(|view| view["name"] == name)
                .unwrap_or_else(|| panic!("view {name} is not seeded"));
            assert_eq!(view["area"], "setup", "{name}");
            assert_eq!(view["published"], true, "{name}");
            assert_eq!(view["active"], true, "{name}");
            let mut nodes = Vec::new();
            walk(&view["definition"]["nodes"], &mut nodes);
            assert!(!nodes.is_empty(), "{name} holds no block");
            for node in nodes {
                assert_eq!(node["kind"], "component", "{name}: {node}");
                let kind = node["type"].as_str().unwrap();
                let entry = catalog
                    .get(kind)
                    .unwrap_or_else(|| panic!("{name}: {kind} is not a catalog block"));
                assert!(
                    entry.placements.iter().any(|placement| placement == "view"),
                    "{name}: {kind} is not placeable in a view"
                );
                assert_eq!(
                    node["componentVersion"].as_str().unwrap().split('.').next(),
                    entry.version.split('.').next(),
                    "{name}: {kind} is seeded at another major version"
                );
                for action in node["props"]["actions"].as_array().into_iter().flatten() {
                    let key = action.as_str().unwrap();
                    let action = catalog
                        .get(key)
                        .unwrap_or_else(|| panic!("{name}: action {key} is not in the catalog"));
                    assert_eq!(action.placements, ["record-action"], "{name}: {key}");
                }
                placed.insert(kind.to_owned());
            }
        }
        for key in MODULE_BLOCKS {
            assert!(placed.contains(key), "{key} is placed by no modules view");
        }
        let dead_letter = views
            .iter()
            .find(|view| view["name"] == "core.modules.dead-letter")
            .unwrap();
        assert_eq!(
            dead_letter["definition"]["nodes"][0]["props"]["actions"],
            serde_json::json!(MODULE_ACTIONS)
        );
    }
}
