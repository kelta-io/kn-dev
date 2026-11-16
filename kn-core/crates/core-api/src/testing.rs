//! Test support: a resolved test collection.

#![allow(clippy::unwrap_used)]

use core_model::package::{CORE_FILES, CORE_VERSION};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{Collection, Package, SystemCollectionRegistry};

const GADGETS: &str = r#"{
  "name": "gadgets", "displayName": "Gadgets", "table": "gadget",
  "fields": [
    {"name": "name", "type": "STRING", "required": true},
    {"name": "size", "type": "INTEGER"},
    {"name": "seen", "type": "DATETIME"},
    {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
    {"name": "token", "type": "STRING", "serverOnly": true}
  ]
}"#;

/// `gadgets`, resolved over the core package.
pub(crate) fn gadgets() -> Collection {
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    files.push(("collections/gadgets.json", GADGETS));
    let package = Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    let registry = SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
    registry.get("gadgets").unwrap().clone()
}
