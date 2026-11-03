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
            "components",
            "global-picklists",
            "setting-values",
            "permissions",
            "profile-system-permissions",
            "profile-object-permissions",
            "profile-field-permissions",
            "ui-setup-categories",
            "ui-routes"
        ]
    );
    assert_eq!(registry.package().key(), "core");
    assert_eq!(registry.package().hash.len(), 64);
    let keys: Vec<&str> = registry.catalog().entries().map(|e| e.key.as_str()).collect();
    assert_eq!(keys.len(), 22);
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

/// Spec p1/07: a user collection with no field of its own resolves to its four audit fields,
/// and the record engine serves it; a package collection still needs one (spec p1/03).
#[test]
fn user_collection_without_fields_resolves() {
    let registry = SystemCollectionRegistry::build(
        package::core_without_platform(),
        Vec::new(),
        &[],
        DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let mut spec = registry.get("profiles").unwrap().spec.clone();
    spec.name = "empty-things".to_owned();
    spec.table = "empty-things".to_owned();
    spec.fields.clear();
    spec.natural_key = None;
    spec.display_field = None;
    spec.immutable_fields.clear();
    spec.owner = None;
    let collection = registry.resolve_user(&spec).unwrap();
    let names: Vec<&str> = collection.fields.iter().map(Field::name).collect();
    assert_eq!(names, crate::spec::AUDIT_FIELDS);
    assert!(collection.fields.iter().all(|f| f.audit));

    let problems = resolve_problems(&registry, &spec, Origin::Package);
    assert!(
        problems.contains(&"collection empty-things: a collection needs at least one field".to_owned()),
        "{problems:?}"
    );
}

fn resolve_problems(registry: &SystemCollectionRegistry, spec: &CollectionSpec, origin: Origin) -> Vec<String> {
    let tenancy_of: BTreeMap<&str, Tenancy> = registry.collections.iter().map(|c| (c.name(), c.tenancy())).collect();
    let mut problems = Vec::new();
    resolve(
        spec,
        origin,
        &registry.catalog,
        &tenancy_of,
        &registry.backtrack_limit,
        &mut problems,
    );
    problems
}
