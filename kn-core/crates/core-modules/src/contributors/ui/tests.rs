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
    isolation: bool,
    budget: Budget,
    /// Packaged rows beside the components: `(type, key, row)`.
    rows: Vec<(&'static str, String, Value)>,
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
            isolation: false,
            rows: Vec::new(),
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
        for (kind, key, row) in &self.rows {
            let node = NodeId::new(kind, key);
            items.files.insert(node.clone(), format!("records/{kind}.json"));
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
            isolation: self.isolation,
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

/// Kn-dev spec p4/14: a tenant version that fits the frame: one block, nothing shared, with the
/// isolated origin set.
fn isolated() -> Fixture {
    let mut fixture = Fixture::good();
    fixture.registered = false;
    fixture.isolation = true;
    fixture.ui["shared"] = json!({});
    fixture.ui["exposes"].as_object_mut().unwrap().remove("acc-plans.renew");
    fixture.ui["files"].as_object_mut().unwrap().remove("assets/renew.js");
    fixture.components.retain(|c| c["key"] == "acc-plans.card");
    fixture.files.retain(|f| f.path != "ui/assets/renew.js");
    fixture
}

/// Kn-dev spec p4/14 C1, C17: a tenant version's UI is no longer `MODULE_CAPABILITY_UNSUPPORTED`;
/// it plans as isolated, its consent with the components and the isolated disclosure, the
/// vendored plan schema's `const`.
#[test]
fn tenant_version_runs_isolated() {
    let fixture = isolated();
    assert_eq!(fixture.plan(), Vec::new());
    let consent = crate::plan::ui(&fixture.manifest, Some(&"a".repeat(64)), false, &fixture.items());
    assert_eq!(consent["runs"], "isolated");
    assert_eq!(
        consent["components"],
        json!([{"key": "acc-plans.card", "displayName": "Card", "placements": ["view", "slot"]}])
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../schemas/modules/tenant-module-plan.v1.schema.json"
    ))
    .unwrap();
    let text = serde_json::to_string(&schema).unwrap();
    assert!(
        text.contains(&serde_json::to_string(crate::plan::ISOLATED_DISCLOSURE).unwrap()),
        "the disclosure is the plan schema's const"
    );
    assert_eq!(consent["disclosure"], crate::plan::ISOLATED_DISCLOSURE);
}

/// C2, C17: while isolated UI is off, the one blocker, whatever the bundle holds.
#[test]
fn isolation_unavailable_without_origin() {
    let mut fixture = isolated();
    fixture.isolation = false;
    fixture.ui["exposes"]["acc-plans.card"]["kind"] = json!("page");
    let found = fixture.plan();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, ISOLATION_UNAVAILABLE);
    // A registered version never reads it.
    let mut registered = Fixture::good();
    registered.isolation = false;
    assert!(registered.plan().is_empty());
}

/// Annex D I1–I4, each with its members.
#[test]
fn i1_to_i4() {
    // I1 and I2: the good fixture's action, now in a tenant version.
    let mut fixture = Fixture::good();
    fixture.registered = false;
    fixture.isolation = true;
    fixture.ui["shared"] = json!({});
    let problems = fixture.problems();
    assert!(
        problems.contains(&json!({"problem": "ISOLATED_KIND", "key": "acc-plans.renew"})),
        "{problems:?}"
    );
    assert!(
        problems.contains(&json!({"problem": "ISOLATED_PLACEMENT", "key": "acc-plans.renew"})),
        "{problems:?}"
    );
    // I3
    let mut fixture = isolated();
    fixture
        .component("acc-plans.card")
        .insert("slots".into(), json!([{"name": "children"}]));
    assert_eq!(
        fixture.problems(),
        [json!({"problem": "ISOLATED_SLOTS", "key": "acc-plans.card"})]
    );
    // I4
    let mut fixture = isolated();
    fixture.ui["shared"] = json!({"react": {"range": "^1.0", "imports": ["useState"]}});
    assert_eq!(
        fixture.problems(),
        [json!({"problem": "ISOLATED_SHARED", "specifiers": ["react"]})]
    );
}

/// U3–U5 do not apply to an isolated bundle: a shared specifier off the surface, an unknown name
/// and a range the surface misses are I4 alone.
#[test]
fn u3_to_u5_do_not_apply_to_isolated() {
    let mut fixture = isolated();
    fixture.ui["shared"] = json!({
        "left-pad": {"range": "^1.0", "imports": []},
        "react": {"range": "^9.0", "imports": ["nope"]},
    });
    let problems = fixture.problems();
    assert_eq!(
        problems,
        [json!({"problem": "ISOLATED_SHARED", "specifiers": ["left-pad", "react"]})]
    );
    // And U1, U2, U6–U10 still do.
    let mut fixture = isolated();
    fixture.ui["exposes"]["acc-plans.card"]["kind"] = json!("page");
    assert!(
        fixture
            .problems()
            .contains(&json!({"problem": "EXPOSE_KIND", "key": "acc-plans.card"}))
    );
    let mut fixture = isolated();
    fixture
        .component("acc-plans.card")
        .insert("codeExport".into(), json!("Card"));
    assert_eq!(
        fixture.problems(),
        [json!({"problem": "DESCRIPTOR_CODE", "key": "acc-plans.card"})]
    );
}

/// I5: each data binding kind in a view and in a slot assignment, nested in an object or an array
/// prop, and an event wiring; literals and `$message` pass; another module's block is not I5's.
#[test]
fn i5_packaged_bindings_and_events() {
    let view = |props: Value, events: Value| {
        json!({"name": "acc-plans.home", "displayName": "Home", "definition": {"schemaVersion": 1, "nodes": [
            {"kind": "component", "id": "s", "type": "kn.section", "slots": {"children": [
                {"kind": "component", "id": "c", "type": "acc-plans.card", "props": props, "events": events}
            ]}}
        ]}})
    };
    let at = "/definition/nodes/0/slots/children/0";
    for binding in DATA_BINDINGS {
        for (props, pointer) in [
            (json!({"label": {binding: "x"}}), format!("{at}/props/label")),
            (
                json!({"filter": {"nested": {binding: "x"}}}),
                format!("{at}/props/filter/nested"),
            ),
            (json!({"items": ["a", {binding: "x"}]}), format!("{at}/props/items/1")),
        ] {
            let mut fixture = isolated();
            fixture
                .rows
                .push((UI_VIEWS, "acc-plans.home".into(), view(props, json!({}))));
            assert_eq!(
                fixture.problems(),
                [
                    json!({"problem": "ISOLATED_BINDING", "key": "acc-plans.card", "type": "ui-views",
                        "name": "acc-plans.home", "pointer": pointer})
                ],
                "{binding}"
            );
        }
        // A slot assignment's params.
        let mut fixture = isolated();
        fixture.rows.push((
            UI_SLOT_ASSIGNMENTS,
            "acc-plans.rail".into(),
            json!({"name": "acc-plans.rail", "slot": "detail.rail",
                   "target": {"kind": "component", "ref": "acc-plans.card", "params": {"label": {binding: "id"}}}}),
        ));
        assert_eq!(
            fixture.problems(),
            [
                json!({"problem": "ISOLATED_BINDING", "key": "acc-plans.card", "type": "ui-slot-assignments",
                    "name": "acc-plans.rail", "pointer": "/target/params/label"})
            ]
        );
    }
    // An event wiring.
    let mut fixture = isolated();
    fixture.rows.push((
        UI_VIEWS,
        "acc-plans.home".into(),
        view(json!({}), json!({"selected": ["save"]})),
    ));
    assert_eq!(
        fixture.problems(),
        [
            json!({"problem": "ISOLATED_BINDING", "key": "acc-plans.card", "type": "ui-views",
                "name": "acc-plans.home", "pointer": format!("{at}/events/selected")})
        ]
    );
    // Literals and `$message` pass; another module's block is not I5's.
    let mut fixture = isolated();
    fixture.rows.push((
        UI_VIEWS,
        "acc-plans.home".into(),
        view(
            json!({"label": {"$message": "module.acc-plans.title"}, "size": 3, "tags": ["a"]}),
            json!({}),
        ),
    ));
    fixture.rows.push((
        UI_SLOT_ASSIGNMENTS,
        "acc-plans.other".into(),
        json!({"name": "acc-plans.other", "slot": "detail.rail",
               "target": {"kind": "component", "ref": "acc-other.card", "params": {"label": {"$route": "id"}}}}),
    ));
    assert_eq!(fixture.problems(), Vec::<Value>::new());
}

/// Spec p4/03 C23: an enable plans again, so isolated UI turned off after the install is the
/// blocker at enable.
#[test]
fn enable_reruns_the_isolated_checks() {
    let mut fixture = isolated();
    assert!(fixture.plan().is_empty(), "the install passes");
    fixture.isolation = false;
    assert_eq!(fixture.plan()[0].0, ISOLATION_UNAVAILABLE);
    let source = include_str!("../../installs/api.rs");
    assert_eq!(source.matches("contributors::ui::plan(").count(), 1);
    assert!(source.contains("isolation: state.isolated_origin().is_some()"));
}

/// C17: an upgrade of a tenant version to one whose UI digest differs lists a `ui` widening, and
/// its consent names the new digest.
#[test]
fn upgrade_widens_ui_on_a_new_digest() {
    let manifest = json!({"id": MODULE, "ui": {"path": "ui/ui-manifest.json", "sha256": "b".repeat(64)}});
    let old = "a".repeat(64);
    let new = "b".repeat(64);
    let side = |sha: &str| -> Vec<Value> {
        let before = crate::plan::Side {
            manifest: &manifest,
            base_url: None,
            ui_sha256: Some(sha),
            source: "tenant",
        };
        let after = crate::plan::Side {
            ui_sha256: Some(&new),
            ..before.clone()
        };
        crate::plan::widened(&before, &after)
    };
    let widened = side(&old);
    assert!(
        widened
            .iter()
            .any(|w| w["kind"] == "ui" && w["before"] == old && w["after"] == new),
        "{widened:?}"
    );
    assert!(side(&new).iter().all(|w| w["kind"] != "ui"));
    let consent = crate::plan::ui(&manifest, Some(&new), false, &Items::default());
    assert_eq!(consent["sha256"], new);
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
