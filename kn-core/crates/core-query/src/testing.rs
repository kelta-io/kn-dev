//! Test support: a collection with one field per storage type a Phase 1 field type has.

#![allow(clippy::unwrap_used)]

use std::sync::OnceLock;

use core_model::package::{CORE_FILES, CORE_VERSION};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{Collection, Package, SystemCollectionRegistry};

/// `gadgets`: one field per Phase 1 field type, one server-only field.
pub(crate) const GADGETS: &str = r#"{
  "name": "gadgets", "displayName": "Gadgets", "table": "gadget",
  "fields": [
    {"name": "name", "type": "STRING", "required": true},
    {"name": "colour", "type": "STRING", "enum": ["RED", "BLUE"]},
    {"name": "notes", "type": "TEXT"},
    {"name": "size", "type": "INTEGER"},
    {"name": "big", "type": "LONG"},
    {"name": "ratio", "type": "DOUBLE"},
    {"name": "active", "type": "BOOLEAN"},
    {"name": "born", "type": "DATE"},
    {"name": "seen", "type": "DATETIME"},
    {"name": "data", "type": "JSON"},
    {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
    {"name": "token", "type": "STRING", "serverOnly": true}
  ]
}"#;

/// The core package's files without its platform files, plus `gadgets`.
pub(crate) fn registry() -> SystemCollectionRegistry {
    registry_with(&[])
}

/// [`registry`] with more collection files, `(path, json)`.
pub(crate) fn registry_with(extra: &[(&str, &str)]) -> SystemCollectionRegistry {
    let mut files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    files.push(("collections/gadgets.json", GADGETS));
    files.extend_from_slice(extra);
    let package = Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap()
}

/// `gadgets`, resolved.
pub(crate) fn gadgets() -> Collection {
    // Property tests vary request text, not metadata. Validate the immutable fixture once;
    // each caller still receives its own collection clone.
    static COLLECTION: OnceLock<Collection> = OnceLock::new();
    COLLECTION
        .get_or_init(|| registry().get("gadgets").unwrap().clone())
        .clone()
}

/// `tills`: a fixed-currency and a variable-currency `MONEY` field (kn-dev spec p10/03).
pub(crate) const TILLS: &str = r#"{
  "name": "tills", "displayName": "Tills", "table": "till",
  "fields": [
    {"name": "name", "type": "STRING", "required": true},
    {"name": "fixed", "type": "MONEY", "money": {"currency": {"mode": "fixed", "code": "USD"}}},
    {"name": "open", "type": "MONEY", "money": {"currency": {"mode": "variable"}}}
  ]
}"#;

/// `tills`, resolved.
pub(crate) fn tills() -> Collection {
    registry_with(&[("collections/tills.json", TILLS)])
        .get("tills")
        .unwrap()
        .clone()
}

/// `tickets`: a picklist whose option order is not the order of its values (kn-dev spec p8/36 R41).
pub(crate) const TICKETS: &str = r#"{
  "name": "tickets", "displayName": "Tickets", "table": "ticket",
  "fields": [
    {"name": "name", "type": "STRING", "required": true},
    {"name": "state", "type": "PICKLIST", "picklist": {"values": [
      {"value": "open"}, {"value": "in_review"}, {"value": "closed", "active": false}
    ]}}
  ]
}"#;

/// `tickets`, resolved.
pub(crate) fn tickets() -> Collection {
    registry_with(&[("collections/tickets.json", TICKETS)])
        .get("tickets")
        .unwrap()
        .clone()
}

/// Parameters from `(key, value)` pairs.
pub(crate) fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

/// `gadgets` resolved as a tenant's user collection (kn-dev spec p9/03 R16): it serves `orgNode`
/// and its `treeScope` is `node`.
pub(crate) fn user_gadgets() -> Collection {
    registry().resolve_user(&gadgets().spec).unwrap()
}
