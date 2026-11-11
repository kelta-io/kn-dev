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
