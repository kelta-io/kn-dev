#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::schema::{config_type_schema, walk};

/// R3's grammar, before the list is read.
#[test]
fn grammar() {
    for good in ["house", "a-arrow-down", "chart-column", "flag:de", "x"] {
        assert!(is_well_formed(good), "{good}");
    }
    for bad in [
        "",
        "House",
        "-house",
        "house-",
        "chart--column",
        "chart_column",
        "flag:DE",
        "flag:deu",
        "flag:",
        "flag:d1",
        "icon:house",
        &"a".repeat(51),
    ] {
        assert!(!is_well_formed(bad), "{bad}");
        assert!(!is_valid(bad), "{bad}");
    }
    assert!(is_well_formed(&"a".repeat(MAX_LENGTH)));
    // Well formed, but no name of the set.
    assert!(!is_valid("not-an-icon"));
}

/// R3: an alias is valid as itself (renderers draw its target).
#[test]
fn alias_resolves() {
    let set: Value = serde_json::from_str(include_str!("../../../../../kn-protocol/ui/icons/icon-set.json")).unwrap();
    let aliases = set["aliases"].as_object().unwrap();
    assert!(!aliases.is_empty());
    for (alias, target) in aliases {
        assert!(is_valid(alias), "alias {alias}");
        assert!(is_valid(target.as_str().unwrap()), "target {target} of {alias}");
    }
    assert!(is_valid("home") && is_valid("house"));
}

/// R3: `flag:<code>` only for a listed code.
#[test]
fn unknown_flag_refused() {
    let set: Value = serde_json::from_str(include_str!("../../../../../kn-protocol/ui/icons/icon-set.json")).unwrap();
    let flags: Vec<&str> = set["flags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    for code in &flags {
        assert!(is_valid(&format!("flag:{code}")), "{code}");
    }
    assert!(flags.contains(&"de"));
    assert!(!flags.contains(&"zz"));
    assert!(!is_valid("flag:zz"));
    // A code is lower case only; a flag name is no plain icon.
    assert!(!is_valid("flag:DE") && !is_valid("de"));
}

fn registry() -> core_model::SystemCollectionRegistry {
    crate::testing::registry_with(&[], Vec::new())
}

/// R4: each icon member's own pointer, through the embedded kn-protocol schemas.
#[test]
fn unknown_icons_are_refused_at_their_pointers() {
    let registry = registry();
    let attributes = icon_attributes(&registry);
    for (kind, expected) in [
        ("ui-menus", vec!["icon", "items"]),
        ("ui-routes", vec!["icon"]),
        ("ui-setup-categories", vec!["icon"]),
        ("ui-hierarchies", vec!["levels"]),
        ("collections", vec!["icon"]),
        ("fields", vec!["display", "picklist"]),
        ("global-picklists", vec!["values"]),
    ] {
        assert_eq!(
            attributes.get(kind),
            Some(&expected.iter().map(|s| (*s).to_owned()).collect()),
            "{kind}"
        );
    }
    let check = |kind: &str, item: Value, before: Option<Value>| {
        let collection = registry.get(kind).unwrap();
        let schema = config_type_schema(collection, "core");
        let found = walk(&schema, &item, &|_, _, _| None);
        problems(&found, before.as_ref())
            .into_iter()
            .map(|e| (e.pointer(), e.code().to_owned()))
            .collect::<Vec<_>>()
    };
    let menu = json!({"name": "m", "icon": "home", "items": [
        {"key": "a", "label": "A", "icon": "house"},
        {"key": "b", "label": "B", "icon": "flag:de"},
        {"key": "c", "label": "C", "icon": "Briefcase"},
    ]});
    assert_eq!(
        check("ui-menus", menu.clone(), None),
        [("/data/attributes/items/2/icon".to_owned(), ICON_UNKNOWN.to_owned())]
    );
    // A name the stored item already holds at that pointer is not judged again.
    assert!(check("ui-menus", menu.clone(), Some(menu)).is_empty());
    assert_eq!(
        check("collections", json!({"name": "deals", "icon": "flag:zz"}), None),
        [("/data/attributes/icon".to_owned(), ICON_UNKNOWN.to_owned())]
    );
    assert!(check("collections", json!({"name": "deals", "icon": "briefcase"}), None).is_empty());
    assert_eq!(
        check(
            "fields",
            json!({"name": "stage", "picklist": {"values": [{"value": "a"}, {"value": "b", "icon": "not-an-icon"}]}}),
            None
        ),
        [(
            "/data/attributes/picklist/values/1/icon".to_owned(),
            ICON_UNKNOWN.to_owned()
        )]
    );
    assert_eq!(
        check(
            "global-picklists",
            json!({"name": "countries", "values": [{"value": "ZZ", "icon": "flag:zz"}]}),
            None
        ),
        [("/data/attributes/values/0/icon".to_owned(), ICON_UNKNOWN.to_owned())]
    );
    assert_eq!(
        check(
            "ui-hierarchies",
            json!({"name": "h", "levels": [{"key": "a", "collection": "accounts", "icon": "nope-nope"}]}),
            None
        ),
        [("/data/attributes/levels/0/icon".to_owned(), ICON_UNKNOWN.to_owned())]
    );
}

fn json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            json_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
}

fn icons_in(value: &Value, at: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (key, member) in map {
                let here = format!("{at}/{key}");
                if key == "icon"
                    && let Value::String(name) = member
                {
                    out.push((here.clone(), name.clone()));
                }
                icons_in(member, &here, out);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                icons_in(item, &format!("{at}/{i}"), out);
            }
        }
        _ => {}
    }
}

/// C2: every `icon` string of core's built-in metadata (the component catalog's descriptors too,
/// through its link) and of the distribution modules' packages is a name of the set.
#[test]
fn built_in_metadata_uses_set_names() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    json_files(&root.join("kn-core/metadata"), &mut files);
    json_files(&root.join("kn-protocol/modules"), &mut files);
    let mut bad = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let mut icons = Vec::new();
        icons_in(&value, "", &mut icons);
        bad.extend(
            icons
                .into_iter()
                .filter(|(_, name)| !is_valid(name))
                .map(|(at, name)| format!("{}{at}: {name}", file.strip_prefix(&root).unwrap_or(&file).display())),
        );
    }
    assert!(bad.is_empty(), "icon names outside the set:\n{}", bad.join("\n"));
}
