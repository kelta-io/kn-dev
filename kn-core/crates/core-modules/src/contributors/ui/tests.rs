use core_metadata::graph::NodeId;
use serde_json::{Map, Value, json};

use super::*;

const MODULE: &str = "acc-plans";

/// A version that fits: one block and one action, each with its descriptor.
struct Fixture {
    manifest: Value,
    ui: Value,
    components: Vec<Value>,
    files: Vec<FileEntry>,
    registered: bool,
    budget: Budget,
}

fn file(kind: Kind, path: &str, bytes: u64) -> FileEntry {
    FileEntry {
        kind,
        path: path.to_owned(),
        sha256: "0".repeat(64),
        bytes,
    }
}

impl Fixture {
    fn good() -> Self {
        Self {
            manifest: json!({"id": MODULE, "ui": {"path": "ui/ui-manifest.json", "sha256": "a".repeat(64)}}),
            ui: json!({
                "name": MODULE,
                "version": "1.0.0",
                "shared": {
                    "react": {"range": "^1.0", "imports": ["createElement", "useState"]},
                    "@kn/sdk": {"range": "1.0.0", "imports": ["ApiError"]},
                },
                "exposes": {
                    "acc-plans.card": {"kind": "block", "file": "assets/card.js", "export": "Card", "imports": []},
                    "acc-plans.renew": {"kind": "action", "file": "assets/renew.js", "export": "Renew", "imports": []},
                },
                "files": {"assets/card.js": "sha256-x", "assets/renew.js": "sha256-y"},
            }),
            components: vec![
                json!({"key": "acc-plans.card", "displayName": "Card", "placements": ["view", "slot"],
                       "codeExport": null, "bundle": null}),
                json!({"key": "acc-plans.renew", "displayName": "Renew", "placements": ["record-action"],
                       "codeExport": null, "bundle": null}),
            ],
            files: vec![
                file(Kind::UiManifest, "ui/ui-manifest.json", 400),
                file(Kind::UiAsset, "ui/assets/card.js", 1000),
                file(Kind::UiAsset, "ui/assets/renew.js", 1000),
            ],
            registered: true,
            budget: Budget {
                file_bytes: 5_242_880,
                bytes: 20_971_520,
                files: 500,
            },
        }
    }

    fn items(&self) -> Items {
        let mut items = Items::default();
        for row in &self.components {
            let key = row["key"].as_str().unwrap();
            let node = NodeId::new(COMPONENTS, key);
            items.files.insert(node.clone(), "records/components.json".to_owned());
            items.items.insert(node, row.as_object().unwrap().clone());
        }
        items
    }

    /// The blockers' `(code, meta)`.
    fn plan(&self) -> Vec<(String, Value)> {
        self.plan_with(&self.budget)
    }

    fn plan_with(&self, budget: &Budget) -> Vec<(String, Value)> {
        let bytes = serde_json::to_vec(&self.ui).unwrap();
        let items = self.items();
        let planned = plan(&Input {
            module_id: MODULE,
            manifest: &self.manifest,
            registered: self.registered,
            ui: Some(&bytes),
            files: &self.files,
            items: &items,
            budget: *budget,
            surface: Surface::platform(),
        });
        assert!(planned.warnings.is_empty() && planned.capabilities.is_empty());
        planned
            .blockers
            .into_iter()
            .map(|b| {
                if b.code == INVALID {
                    assert_eq!(b.pointer.as_deref(), Some("/ui"));
                }
                (b.code.to_owned(), b.meta.unwrap_or(Value::Null))
            })
            .collect()
    }

    fn problems(&self) -> Vec<Value> {
        self.plan()
            .into_iter()
            .map(|(code, meta)| {
                assert_eq!(code, INVALID);
                meta
            })
            .collect()
    }

    fn component(&mut self, key: &str) -> &mut Map<String, Value> {
        self.components
            .iter_mut()
            .find(|c| c["key"] == key)
            .unwrap()
            .as_object_mut()
            .unwrap()
    }
}

/// Annex D: one failing fixture per problem, each with its members.
#[test]
fn u1_to_u10() {
    assert_eq!(Fixture::good().plan(), Vec::new());
    type Change = fn(&mut Fixture);
    let cases: [(&str, Change, Value); 13] = [
        (
            "U1",
            |f| f.ui["exposes"]["acc-plans.card"]["kind"] = json!("page"),
            json!([{"problem": "EXPOSE_KIND", "key": "acc-plans.card"}]),
        ),
        (
            "U2",
            |f| {
                let expose = f.ui["exposes"]["acc-plans.card"].take();
                f.ui["exposes"].as_object_mut().unwrap().remove("acc-plans.card");
                f.ui["exposes"]["acc-other.card"] = expose;
                f.component("acc-plans.card")
                    .insert("key".into(), json!("acc-other.card"));
            },
            json!([{"problem": "EXPOSE_KEY", "key": "acc-other.card"}]),
        ),
        (
            "U3",
            |f| f.ui["shared"]["left-pad"] = json!({"range": "^1.0", "imports": ["default"]}),
            json!([{"problem": "SHARED_SPECIFIER", "specifier": "left-pad"}]),
        ),
        (
            "U4",
            |f| f.ui["shared"]["react"]["imports"] = json!(["useState", "useWhatever", "createPortal2"]),
            json!([{"problem": "SHARED_NAME", "specifier": "react", "names": ["createPortal2", "useWhatever"]}]),
        ),
        (
            "U5",
            |f| f.ui["shared"]["react"]["range"] = json!("^2.0"),
            json!([{"problem": "SHARED_RANGE", "specifier": "react", "range": "^2.0", "surfaceVersion": "1.0.0"}]),
        ),
        (
            "U5 exact",
            |f| f.ui["shared"]["@kn/sdk"]["range"] = json!("1.0.1"),
            json!([{"problem": "SHARED_RANGE", "specifier": "@kn/sdk", "range": "1.0.1", "surfaceVersion": "1.0.0"}]),
        ),
        (
            "U6",
            |f| f.components.retain(|c| c["key"] != "acc-plans.renew"),
            json!([{"problem": "DESCRIPTOR_MISSING", "key": "acc-plans.renew"}]),
        ),
        (
            "U7",
            |f| {
                f.components
                    .push(json!({"key": "acc-plans.extra", "displayName": "Extra", "placements": ["view"]}));
            },
            json!([{"problem": "EXPOSE_MISSING", "key": "acc-plans.extra", "file": "records/components.json"}]),
        ),
        (
            "U8 route",
            |f| {
                f.component("acc-plans.card")
                    .insert("placements".into(), json!(["view", "route"]));
            },
            json!([{"problem": "PLACEMENT", "key": "acc-plans.card"}]),
        ),
        (
            "U8 action mixed",
            |f| {
                f.component("acc-plans.renew")
                    .insert("placements".into(), json!(["record-action", "view"]));
            },
            json!([{"problem": "PLACEMENT", "key": "acc-plans.renew"}]),
        ),
        (
            "U8 kind",
            |f| {
                f.component("acc-plans.card")
                    .insert("placements".into(), json!(["record-action"]));
            },
            json!([{"problem": "PLACEMENT", "key": "acc-plans.card"}]),
        ),
        (
            "U9",
            |f| {
                f.component("acc-plans.card").insert("codeExport".into(), json!("Card"));
            },
            json!([{"problem": "DESCRIPTOR_CODE", "key": "acc-plans.card"}]),
        ),
        (
            "U10",
            |f| f.budget.bytes = 2000,
            json!([{"problem": "BUNDLE_BUDGET", "limit": "modules.ui.max-bytes"}]),
        ),
    ];
    for (name, change, expected) in cases {
        let mut fixture = Fixture::good();
        change(&mut fixture);
        assert_eq!(Value::Array(fixture.problems()), expected, "{name}");
    }
    // U7 for a package with components and no ui, of either source.
    for registered in [true, false] {
        let mut fixture = Fixture::good();
        fixture.registered = registered;
        fixture.manifest.as_object_mut().unwrap().remove("ui");
        let problems: Vec<Value> = fixture
            .plan()
            .into_iter()
            .map(|(_, meta)| meta["problem"].clone())
            .collect();
        assert_eq!(problems, ["EXPOSE_MISSING", "EXPOSE_MISSING"], "{registered}");
    }
    // The other two U10 bounds.
    let fixture = Fixture::good();
    let limits = |budget: Budget| -> Vec<Value> {
        fixture
            .plan_with(&budget)
            .into_iter()
            .map(|(_, meta)| meta["limit"].clone())
            .collect()
    };
    assert_eq!(
        limits(Budget {
            files: 1,
            ..fixture.budget
        }),
        [json!("modules.ui.max-files")]
    );
    assert_eq!(
        limits(Budget {
            file_bytes: 999,
            ..fixture.budget
        }),
        [json!("modules.ui.max-file-bytes")]
    );
}

/// C1, C15: a tenant version's `ui` is `MODULE_CAPABILITY_UNSUPPORTED` alone; a registered one is
/// checked and, when it fits, is no blocker.
#[test]
fn only_registered_versions_lift_the_blocker() {
    let mut fixture = Fixture::good();
    fixture.registered = false;
    // Even a bundle that would fail every check gets the one blocker.
    fixture.ui["exposes"]["acc-plans.card"]["kind"] = json!("page");
    let found = fixture.plan();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "MODULE_CAPABILITY_UNSUPPORTED");
    assert!(Fixture::good().plan().is_empty());
}

/// C12: the checks read kn-protocol's `ui/module-surface.json`, vendored byte for byte.
#[test]
fn checks_read_the_vendored_surface() {
    let surface = Surface::platform();
    let document: Value = serde_json::from_str(SURFACE).unwrap();
    let specifiers = document["specifiers"].as_object().unwrap();
    assert_eq!(
        surface.specifiers.keys().collect::<Vec<_>>(),
        specifiers.keys().collect::<Vec<_>>()
    );
    for (name, entry) in specifiers {
        let ours = &surface.specifiers[name];
        assert_eq!(ours.version.to_string(), entry["version"].as_str().unwrap());
        assert_eq!(ours.exports.len(), entry["exports"].as_array().unwrap().len());
    }
    assert!(surface.specifiers["react"].exports.contains("useState"));
    assert!(satisfies("^1.0", &semver::Version::new(1, 4, 0)));
    assert!(!satisfies("^1.5", &semver::Version::new(1, 4, 0)));
    assert!(satisfies("1.0.0", &semver::Version::new(1, 0, 0)));
    assert!(!satisfies("1.0.0", &semver::Version::new(1, 0, 1)));
    assert!(!satisfies("^0.1", &semver::Version::new(0, 2, 0)));
}

/// C15, spec p4/03 C23: an enable plans again with the values of that moment, so a bound lowered
/// after the install is the blocker at enable; nothing from the install's plan is reused.
#[test]
fn enable_reruns_the_checks() {
    let fixture = Fixture::good();
    assert!(fixture.plan().is_empty(), "the install passes");
    let lowered = Budget {
        bytes: 100,
        ..fixture.budget
    };
    let problems: Vec<Value> = fixture.plan_with(&lowered).into_iter().map(|(_, meta)| meta).collect();
    assert_eq!(
        problems,
        [json!({"problem": "BUNDLE_BUDGET", "limit": "modules.ui.max-bytes"})]
    );
    // The install API calls this contributor from the one plan assembly that install, upgrade and
    // enable share.
    let source = include_str!("../../installs/api.rs");
    assert_eq!(source.matches("contributors::ui::plan(").count(), 1);
}

/// C15: the contributor writes nothing at apply: it has no apply hook.
#[test]
fn apply_writes_nothing() {
    let lists: Vec<&str> = crate::contributors::contributors().iter().map(|c| c.list()).collect();
    assert!(!lists.contains(&"ui"), "{lists:?}");
    assert!(
        crate::contributors::UNSUPPORTED.iter().all(|(list, _)| *list != "ui"),
        "the ui list is served"
    );
}
