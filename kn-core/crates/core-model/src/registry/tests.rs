//! The registry from the binary alone (C1).

#![allow(clippy::unwrap_used)]

use super::*;
use crate::package;

/// C1: `serve` builds the registry from the kernel and the embedded package; no database is
/// involved (this test has none).
#[test]
fn built_from_embedded_package_without_db() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let names: Vec<&str> = registry.collections().iter().map(Collection::name).collect();
    assert_eq!(
        names,
        [
            "tenants",
            "users",
            "profiles",
            "collections",
            "fields",
            "field-types",
            "setting-values",
            "profile-system-permissions",
            "ui-setup-categories",
            "ui-routes"
        ]
    );
    assert_eq!(registry.package().key(), "core");
    assert_eq!(registry.package().hash.len(), 64);
    let keys: Vec<&str> = registry.catalog().entries().map(|e| e.key.as_str()).collect();
    assert_eq!(keys.len(), 11);
    for collection in registry.collections() {
        let audit: Vec<&str> = collection.fields.iter().take(4).map(Field::name).collect();
        assert_eq!(
            audit,
            crate::spec::AUDIT_FIELDS,
            "{}: audit fields first (R2)",
            collection.name()
        );
        assert!(collection.fields.iter().take(4).all(|f| f.audit));
    }
    let collection_id = registry.get("fields").unwrap().field("collectionId").unwrap().clone();
    assert!(collection_id.required, "MASTER_DETAIL is required by default");
    assert_eq!(collection_id.column, "collection_id");
}

/// The package hash changes with the content and with the kernel.
#[test]
fn package_hash_follows_content() {
    let core = package::core().unwrap();
    let again = package::core().unwrap();
    assert_eq!(core.hash, again.hash);
    let mut files = package::CORE_FILES.to_vec();
    let profiles = files.iter_mut().find(|(p, _)| *p == "records/profiles.json").unwrap();
    let edited = profiles.1.replacen("Standard User", "Standard Users", 1);
    profiles.1 = &edited;
    let changed = Package::parse(&files, &kernel::collections(), package::CORE_VERSION).unwrap();
    assert_ne!(core.hash, changed.hash);
    let no_kernel = Package::parse(package::CORE_FILES, &[], package::CORE_VERSION).unwrap();
    assert_ne!(core.hash, no_kernel.hash);
}
