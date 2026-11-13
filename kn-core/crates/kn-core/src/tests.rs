//! Crate-wide checks of generated contracts.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::Arc;

use core_metadata::config::ConfigTypes;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const TYPES: &str = "schemas/config/types";

/// Spec p2/08 → Publishing: `schemas/config/types/<type>.v1.schema.json`, kn-protocol's published
/// copy (`scripts/vendor-protocol-schemas.sh`), is each core config type's generated schema in
/// canonical pretty form, and nothing else is there. `KN_UPDATE_DOCS=1` writes the generated
/// files, to copy to kn-protocol before this change ships.
#[test]
fn published_config_schemas_are_generated() {
    let types = ConfigTypes::new(Arc::new(crate::wiring::registry().unwrap()));
    let dir = format!("{ROOT}/{TYPES}");
    let update = std::env::var_os("KN_UPDATE_DOCS").is_some();
    if update {
        std::fs::create_dir_all(&dir).unwrap();
    }
    let mut expected = BTreeSet::new();
    for t in types.iter() {
        let name = format!("{}.v{}.schema.json", t.name, core_metadata::schema::VERSION);
        let generated = core_model::canonical::to_canonical_pretty(&t.schema);
        let path = format!("{dir}/{name}");
        if update {
            std::fs::write(&path, &generated).unwrap();
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            on_disk == generated,
            "{TYPES}/{name} differs from the generated schema: run KN_UPDATE_DOCS=1 cargo test -p kn-core \
             published_config_schemas, copy it to kn-protocol, then run scripts/vendor-protocol-schemas.sh"
        );
        expected.insert(name);
    }
    let present: BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(present, expected, "{TYPES} holds exactly the config types' schemas");
}

/// Spec p4/07 C13: the two port call settings, each a platform-scoped guard setting with its
/// range and default, and the broker's readers clamp to the same bounds.
#[test]
fn module_port_settings_definitions() {
    let definitions = core_settings::definitions::embedded();
    for (key, min, max, default) in [
        ("modules.ports.max-calls-per-minute", 1, 60_000, 600),
        ("modules.ports.max-payload-bytes", 1024, 4_194_304, 262_144),
    ] {
        let definition = definitions
            .iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("{key} is not defined"));
        assert_eq!(definition.schema["type"], serde_json::json!("integer"), "{key}");
        assert_eq!(definition.schema["minimum"], serde_json::json!(min), "{key}");
        assert_eq!(definition.schema["maximum"], serde_json::json!(max), "{key}");
        assert_eq!(definition.default, serde_json::json!(default), "{key}");
        assert_eq!(definition.allowed_scopes, vec![kn_settings::Scope::Platform], "{key}");
        assert!(definition.guard, "{key} is a guard setting");
        assert!(!definition.protected, "{key}");
    }
    assert_eq!(
        core_modules::ports::MAX_CALLS_PER_MINUTE,
        "modules.ports.max-calls-per-minute"
    );
    assert_eq!(
        core_modules::ports::MAX_PAYLOAD_BYTES,
        "modules.ports.max-payload-bytes"
    );
}
