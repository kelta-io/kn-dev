//! The package checks that need the validator or the database (spec p1/03 → Package checks).
//! Checks 1 to 6 and 9 run when the registry is built (`core_model`); this module adds:
//!
//! - check 7: every `default` passes its own field's validation, and so does every record of a
//!   record file and of a platform file (the build test and `migrate`);
//! - check 8: at migrate only, every table exists in `public` and every field's column exists
//!   with its storage type's column type.
//!
//! - spec p2/08's P10 to P15: the definition keys of config types (server-only fields,
//!   reference targets, `schema` and `schemaFrom`, `personalField`, the generated schema against
//!   the meta-schema, type-level cycles of required references).
//!
//! All report every problem, one line each. [`platform_package_problems`] runs checks 9 and 7 on a
//! system module's platform files; compiled module tenant content is validated by the registry.

use std::collections::{BTreeMap, BTreeSet};

use core_model::{Collection, Package, SystemCollectionRegistry};
use kn_db::PlatformTx;
use serde_json::{Map, Value};

use crate::error::FieldError;
use crate::validate::check_value;

/// Coerces, then checks `value` as `field` (no unique or reference check: a package record's
/// reference values are natural keys the registry checks, and unique is checked by natural key).
fn value_problems(collection: &Collection, field_name: &str, value: &Value) -> Vec<FieldError> {
    let Some(field) = collection.field(field_name) else {
        return Vec::new();
    };
    let coerced = field.coerce(value.clone());
    let mut errors = Vec::new();
    check_value(field, &coerced, &mut errors);
    errors
}

/// Check 7 for one record: the record with its defaults, every field checked.
fn record_problems(collection: &Collection, record: &Map<String, Value>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    for field in collection.fields.iter().filter(|f| !f.audit) {
        if field.entry.computed {
            if record.contains_key(field.name()) {
                errors.push(FieldError::new(
                    field.name(),
                    "computed",
                    "Computed formula attributes cannot be supplied",
                ));
            }
            continue;
        }
        if field.column == "tenant_id" && field.target().is_some() {
            // The declared tenant column is the transaction's tenant, never a package value.
            continue;
        }
        let value = record
            .get(field.name())
            .or(field.spec.default.as_ref())
            .unwrap_or(&Value::Null);
        if field.target().is_some() && !value.is_null() {
            // A reference value is a natural key, which the registry checks (spec p1/06 X1);
            // only its required check runs here, on the id the loader resolves it to.
            continue;
        }
        errors.extend(value_problems(collection, field.name(), value));
    }
    errors
}

fn describe(error: &FieldError) -> String {
    match &error.field {
        Some(field) => format!("{field}: {}", error.message),
        None => error.message.clone(),
    }
}

/// Check 7 over the whole package and its platform files.
pub fn package_problems(registry: &SystemCollectionRegistry) -> Vec<String> {
    let mut problems = Vec::new();
    let resources = registry.platform_resources().map(|(_, c)| c);
    for collection in registry.collections().iter().chain(resources) {
        if collection.fields.iter().any(|field| field.entry.computed) {
            let limits = core_formula::Limits {
                max_expression_bytes: 1_048_576,
                ..core_formula::Limits::default()
            };
            if let Err(errors) = crate::formulas::CollectionFormulas::compile(collection, limits) {
                problems.extend(errors.into_iter().map(|error| {
                    format!(
                        "collection {}: field {}: formula {}: {}",
                        collection.name(),
                        error.field,
                        error.diagnostic.code,
                        error.diagnostic.message
                    )
                }));
            }
        }
        for field in &collection.fields {
            if let Some(default) = &field.spec.default {
                for error in value_problems(collection, field.name(), default) {
                    problems.push(format!(
                        "collection {}: field {}: the default {default} fails its own validation: {}",
                        collection.name(),
                        field.name(),
                        error.message
                    ));
                }
            }
        }
    }
    let package = registry.package();
    for file in &package.records {
        let Some(collection) = registry.get(&file.collection) else {
            continue;
        };
        for (i, record) in file.records.iter().enumerate() {
            for error in record_problems(collection, record) {
                problems.push(format!(
                    "records/{}.json record {i}: {}",
                    file.collection,
                    describe(&error)
                ));
            }
        }
    }
    platform_record_problems(registry, package, &mut problems);
    problems
}

/// The platform credentials (spec p3/05 C11): only a platform-scope position may name one (C12).
pub const PLATFORM_CREDENTIALS: &str = "platform-credentials";
/// The tenant credentials (spec p3/05 C2).
pub const CREDENTIALS: &str = "credentials";

/// Spec p2/08's package checks P10 to P15 over every collection of `registry`. kn-core runs them
/// with [`package_problems`] wherever it builds its registry (the build test, `migrate`, `serve`).
pub fn config_type_problems(registry: &SystemCollectionRegistry) -> Vec<String> {
    use core_model::kernel::USERS;
    /// The org tree's nodes (kn-dev spec p9/01), a `nodeField`'s target.
    const ORG_NODES: &str = "org-nodes";
    let mut problems = Vec::new();
    let is_config = |c: &Collection| crate::schema::is_config_type(c);
    let meta = core_model::protocol::schema(core_model::protocol::META_SCHEMA_ID);
    // Type-level required references (P15): config type → the config types its required root
    // fields reference.
    let mut required: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for collection in registry.collections() {
        let name = collection.name();
        let mut report =
            |field: &str, problem: String| problems.push(format!("collection {name}: field {field}: {problem}"));
        // Spec p2/08: an `applyAfter` name is another config type, on a config type.
        for after in &collection.spec.apply_after {
            let known = registry.get(after).is_some_and(is_config);
            if !is_config(collection) || !known || after == name {
                report("applyAfter", format!("{after} is not another config type"));
            }
        }
        for field in &collection.fields {
            let fname = field.name();
            // Spec p2/21 R10, R14: a system collection has no `TenantTx`-bound identity to seal
            // under, and a package field cannot be a secret.
            if field.spec.encrypted {
                report(fname, "a package field cannot be encrypted".into());
            }
            if field.spec.classification == Some(core_model::Classification::Secret) {
                report(fname, "a package field cannot be secret (it keeps serverOnly)".into());
            }
            // P10.
            if is_config(collection) && field.spec.server_only {
                report(
                    fname,
                    "a config type has no serverOnly field (a secret is a vault credential referenced by key)".into(),
                );
            }
            // P11.
            if let Some(reference) = field.key_reference() {
                match (&reference.collection, &reference.resource) {
                    (Some(target), _) => match registry.get(target) {
                        None => report(
                            fname,
                            format!("reference collection {target} is not a known collection"),
                        ),
                        Some(t) if t.natural_key().is_empty() => {
                            report(fname, format!("reference collection {target} has no natural key"));
                        }
                        Some(t) => {
                            if field.required && is_config(collection) && is_config(t) {
                                required.entry(name).or_default().push(t.name());
                            }
                            // `within: "self"`: the target's key is (a reference to this
                            // collection, the value).
                            if reference.within.is_some() {
                                let key = t.natural_key();
                                let owner = match &reference.within {
                                    Some(core_model::Within::Attribute { attribute }) => collection
                                        .field(attribute)
                                        .and_then(|f| f.target().or_else(|| f.key_reference().map(|r| r.target()))),
                                    _ => Some(name),
                                };
                                let led_by_this = key.len() == 2
                                    && owner.is_some()
                                    && t.field(&key[0]).and_then(|f| f.target()) == owner;
                                if !led_by_this {
                                    report(
                                        fname,
                                        format!(
                                            "within self needs {target}'s natural key to be two parts, the first a \
                                             reference to {name}"
                                        ),
                                    );
                                }
                            }
                        }
                    },
                    (None, Some(resource)) => {
                        if registry.platform_resource(resource).is_none() {
                            report(
                                fname,
                                format!("reference resource {resource} is not a declared platform resource"),
                            );
                        }
                    }
                    (None, None) => {}
                }
            }
            // Spec p3/05 C12: a tenant writes every collection here, so no field may name a
            // platform credential: a tenant could make the platform open a platform secret for it.
            let names_platform_credentials = field.target() == Some(PLATFORM_CREDENTIALS)
                || field
                    .key_reference()
                    .is_some_and(|r| r.target() == PLATFORM_CREDENTIALS);
            if names_platform_credentials {
                report(
                    fname,
                    format!(
                        "a tenant position cannot reference {PLATFORM_CREDENTIALS} (only the platform names a platform credential)"
                    ),
                );
            }
            // Spec p3/05 C12: `credentialTypes` narrows a reference to credentials only.
            // (An empty list fails the meta-schema's `minItems`.)
            if let Some(reference) = &field.spec.reference
                && reference.credential_types.is_some()
                && !matches!(reference.target(), CREDENTIALS | PLATFORM_CREDENTIALS)
            {
                report(
                    fname,
                    format!("credentialTypes only narrows a reference to {CREDENTIALS} or {PLATFORM_CREDENTIALS}"),
                );
            }
            if let Some(target) = field.target()
                && field.required
                && is_config(collection)
                && registry.get(target).is_some_and(is_config)
            {
                required.entry(name).or_default().push(target);
            }
            // P12.
            if let Some(id) = &field.spec.schema
                && core_model::protocol::schema_node(id).is_none()
            {
                report(fname, format!("schema {id} is not an embedded kn-protocol schema"));
            }
            if let Some(from) = &field.spec.schema_from {
                let reference = collection
                    .field(&from.field)
                    .is_some_and(|f| f.key_reference().is_some() || f.target().is_some());
                if !reference {
                    report(
                        fname,
                        format!("schemaFrom.field {} is not a reference field of {name}", from.field),
                    );
                }
                if !(from.pointer.is_empty() || from.pointer.starts_with('/')) {
                    report(
                        fname,
                        format!("schemaFrom.pointer {} is not a JSON pointer", from.pointer),
                    );
                }
            }
        }
        // P13.
        if let Some(personal) = &collection.spec.personal_field {
            let lookup = collection.field(personal).is_some_and(|f| {
                f.relationship() == Some(core_catalogs::Relationship::Lookup) && f.target() == Some(USERS)
            });
            if !lookup {
                problems.push(format!(
                    "collection {name}: personalField {personal} is not a LOOKUP to {USERS}"
                ));
            }
        }
        // kn-dev spec p8/27 R27: `personalRead` needs a `personalField`, and its one value is `self`.
        if let Some(read) = &collection.spec.personal_read
            && (collection.spec.personal_field.is_none() || read != "self")
        {
            problems.push(format!(
                "collection {name}: personalRead needs a personalField and is `self`"
            ));
        }
        // kn-dev spec p9/08 C14: `nodeField` is a LOOKUP to `org-nodes`.
        if let Some(node) = &collection.spec.node_field {
            let lookup = collection.field(node).is_some_and(|f| {
                f.relationship() == Some(core_catalogs::Relationship::Lookup) && f.target() == Some(ORG_NODES)
            });
            if !lookup {
                problems.push(format!(
                    "collection {name}: nodeField {node} is not a LOOKUP to {ORG_NODES}"
                ));
            }
        }
        // P14.
        if is_config(collection)
            && let Some(meta) = meta
        {
            let schema = crate::schema::config_type_schema(collection, crate::config::CORE_PACKAGE);
            check_attribute_scopes(&schema, collection, registry, &mut problems);
            let resources = crate::schema::json::Resources::new([&meta.document]);
            for failure in crate::schema::json::validate(&resources, &meta.id, &meta.document, &schema) {
                problems.push(format!(
                    "collection {name}: the generated schema fails the meta-schema at {} ({})",
                    failure.path, failure.keyword
                ));
            }
        }
    }
    // P15.
    for cycle in required_cycles(&required) {
        problems.push(format!(
            "collections {}: every reference of this cycle is required, so no tenant could create the first item",
            cycle.join(" → ")
        ));
    }
    problems
}

/// The cycles of `edges` (each from its smallest type, closed), one per set of types.
fn required_cycles<'a>(edges: &BTreeMap<&'a str, Vec<&'a str>>) -> Vec<Vec<&'a str>> {
    let mut cycles: Vec<Vec<&str>> = Vec::new();
    let mut seen: std::collections::BTreeSet<Vec<&str>> = std::collections::BTreeSet::new();
    for &start in edges.keys() {
        // Depth-first paths from `start` that return to it through types not below it.
        let mut stack: Vec<Vec<&str>> = vec![vec![start]];
        while let Some(path) = stack.pop() {
            let last = path[path.len() - 1];
            for &next in edges.get(last).into_iter().flatten() {
                if next == start {
                    let mut members = path.clone();
                    members.sort_unstable();
                    if seen.insert(members) {
                        let mut cycle = path.clone();
                        cycle.push(start);
                        cycles.push(cycle);
                    }
                } else if next > start && !path.contains(&next) {
                    let mut longer = path.clone();
                    longer.push(next);
                    stack.push(longer);
                }
            }
        }
    }
    cycles
}

/// Check 7 of `package`'s platform files: every record passes its resource's field validation.
fn platform_record_problems(registry: &SystemCollectionRegistry, package: &Package, problems: &mut Vec<String>) {
    for file in &package.platform {
        let Some((_, collection)) = registry.platform_resource(&file.resource) else {
            continue;
        };
        for (i, record) in file.records.iter().enumerate() {
            for error in record_problems(collection, record) {
                problems.push(format!(
                    "platform/{}.json record {i}: {}",
                    file.resource,
                    describe(&error)
                ));
            }
        }
    }
}

/// Every problem of a system module's package (spec p1/04 Q5) before `migrate` applies it
/// against `registry`'s declared platform resources. Tenant content is allowed only when the
/// identical package was already checked in the compiled registry's content graph; this loader
/// applies its platform files only. Its key is not `core`, and checks 9 and 7 pass on its
/// platform files ([`SystemCollectionRegistry::platform_problems`]).
pub fn platform_package_problems(registry: &SystemCollectionRegistry, package: &Package) -> Vec<String> {
    let mut problems = Vec::new();
    if package.key() == core_model::package::CORE {
        problems.push("package.json: the id core is the core package's".to_owned());
    }
    if (!package.collections.is_empty() || !package.records.is_empty())
        && !registry
            .content_packages()
            .iter()
            .any(|compiled| compiled.key() == package.key() && compiled.hash == package.hash)
    {
        problems.push("system module tenant content must match a checked compiled registry package".to_owned());
    }
    problems.extend(registry.platform_problems(package));
    problems.extend(core_model::activity_sources::check(package));
    // Kn-dev spec p3/12 C9: a module's rows name enum attributes and messages it or core seeds.
    let mut messages = core_model::activity_sources::message_keys(registry.package());
    messages.extend(core_model::activity_sources::message_keys(package));
    problems.extend(core_model::activity_sources::copy_problems(
        package,
        &|collection, attribute| {
            let collection = registry.get(collection)?;
            Some(core_model::activity_sources::enum_values(collection, attribute))
        },
        &messages,
    ));
    platform_record_problems(registry, package, &mut problems);
    problems
}

/// Check 8: the tables and columns of every collection and platform resource, as the database
/// has them. A missing table is one line; a missing or mistyped column is one line each. A
/// read-only collection may read a view (kn-dev spec p4/05 C17: `tenant-module-dead-letters` over
/// `event_dead_letter`); any other collection's relation is a table.
pub async fn schema_problems(
    tx: &mut PlatformTx<'_>,
    registry: &SystemCollectionRegistry,
) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<(String, String, String, bool)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), c.relkind = 'v' \
         FROM pg_attribute a \
         JOIN pg_class c ON c.oid = a.attrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p', 'v') AND a.attnum > 0 AND NOT a.attisdropped",
    )
    .fetch_all(tx.conn())
    .await?;
    let mut tables: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut views: BTreeSet<String> = BTreeSet::new();
    for (table, column, column_type, view) in rows {
        if view {
            views.insert(table.clone());
        }
        tables.entry(table).or_default().insert(column, column_type);
    }
    let mut problems = Vec::new();
    let resources = registry.platform_resources().map(|(_, c)| c);
    for collection in registry.collections().iter().chain(resources) {
        let Some(columns) = tables.get(collection.table()) else {
            problems.push(format!(
                "collection {}: table {} does not exist in public",
                collection.name(),
                collection.table()
            ));
            continue;
        };
        if views.contains(collection.table()) && !collection.spec.read_only {
            problems.push(format!(
                "collection {}: {} is a view, and only a read-only collection reads one",
                collection.name(),
                collection.table()
            ));
        }
        // Kn-dev spec ops/tenant-provisioning A1, A2.
        if collection.shares_package_rows() {
            // A shared row has no tenant, so it cannot hold a tenant row's id.
            for field in collection
                .fields
                .iter()
                .filter(|f| !f.audit && f.spec.reference.is_some())
            {
                problems.push(format!(
                    "collection {}: field {}: a collection with shared package rows holds no reference",
                    collection.name(),
                    field.name()
                ));
            }
            for relation in [
                collection.read_table().into_owned(),
                collection.untouched_view(),
                collection.packaged_table(),
            ] {
                if !tables.contains_key(&relation) {
                    problems.push(format!(
                        "collection {}: {relation}, for its shared package rows, does not exist in public",
                        collection.name()
                    ));
                }
            }
        }
        for field in &collection.fields {
            let Some(expected) = field.column_type() else {
                continue;
            };
            match columns.get(&field.column) {
                None => problems.push(format!(
                    "collection {}: field {}: column {}.{} does not exist",
                    collection.name(),
                    field.name(),
                    collection.table(),
                    field.column
                )),
                Some(found) if *found != expected => problems.push(format!(
                    "collection {}: field {}: column {}.{} is {found}, the field type {} needs {expected}",
                    collection.name(),
                    field.name(),
                    collection.table(),
                    field.column,
                    field.entry.key
                )),
                Some(_) => {}
            }
        }
    }
    Ok(problems)
}

/// Embedded reference annotations are checked along reachable schema paths. Unused `$defs`
/// (such as a picklist dependency schema beside the global options fragment) are not owners.
fn check_attribute_scopes(
    schema: &serde_json::Value,
    owner: &Collection,
    registry: &SystemCollectionRegistry,
    problems: &mut Vec<String>,
) {
    let resources = core_catalogs::document_schema::Resources::new([schema]);
    let base = schema
        .get("$id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    check_scope_node(schema, base, &resources, &mut seen, owner, registry, problems);
}

fn check_scope_node(
    schema: &serde_json::Value,
    base: &str,
    resources: &core_catalogs::document_schema::Resources,
    seen: &mut std::collections::BTreeSet<String>,
    owner: &Collection,
    registry: &SystemCollectionRegistry,
    problems: &mut Vec<String>,
) {
    match schema {
        serde_json::Value::Object(map) => {
            let base = map.get("$id").and_then(serde_json::Value::as_str).unwrap_or(base);
            if let Some(reference) = map.get("$ref").and_then(serde_json::Value::as_str)
                && seen.insert(format!("{base}|{reference}"))
                && let Some((resolved_base, node)) = resources.resolve(base, reference)
            {
                check_scope_node(node, &resolved_base, resources, seen, owner, registry, problems);
            }
            if let Some(reference) = map.get("x-kn-ref")
                && let Some(attribute) = reference
                    .get("within")
                    .and_then(|w| w.get("attribute"))
                    .and_then(serde_json::Value::as_str)
            {
                let target = reference
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|t| registry.get(t));
                let target_key = target.map(Collection::natural_key).unwrap_or_default();
                let owner_target = owner
                    .field(attribute)
                    .and_then(|f| f.target().or_else(|| f.key_reference().map(|r| r.target())));
                let first_target = target
                    .and_then(|t| target_key.first().and_then(|key| t.field(key)))
                    .and_then(|f| f.target());
                if reference.get("by").and_then(serde_json::Value::as_str) != Some("key")
                    || reference.get("scope").and_then(serde_json::Value::as_str) != Some("tenant")
                    || target_key.len() != 2
                    || owner_target.is_none()
                    || owner_target != first_target
                {
                    problems.push(format!("collection {}: within attribute {attribute} must reference the first part of the target's two-part natural key, by key in tenant scope", owner.name()));
                }
            }
            for (key, value) in map {
                if key != "$defs"
                    && !key.starts_with("x-kn-")
                    && !matches!(key.as_str(), "enum" | "const" | "default" | "examples")
                {
                    check_scope_node(value, base, resources, seen, owner, registry, problems);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                check_scope_node(value, base, resources, seen, owner, registry, problems);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{package_with, registry_with};

    /// The platform resource `setting-values.key` names (kn-core declares the real one).
    fn setting_definitions() -> core_model::PlatformResource {
        core_model::PlatformResource {
            name: "setting-definitions".into(),
            table: "setting_definition".into(),
            natural_key: vec!["key".into()],
            fields: vec![core_model::FieldSpec::new("key", "STRING")],
            check: None,
            owner_field: None,
            lookups: Vec::new(),
        }
    }

    fn config_problems(files: &[(&str, &str)]) -> Vec<String> {
        config_type_problems(&registry_with(files, vec![setting_definitions()]))
    }

    /// Spec p2/08 P10.
    #[test]
    fn config_type_server_only_is_refused() {
        let file = r#"{"name": "vaults", "displayName": "Vaults", "table": "vault",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "secret", "type": "STRING", "serverOnly": true}]}"#;
        assert_eq!(
            config_problems(&[("collections/vaults.json", file)]),
            [
                "collection vaults: field secret: a config type has no serverOnly field (a secret is a vault credential \
              referenced by key)"
            ]
        );
        let data = file.replace(r#""table": "vault","#, r#""table": "vault", "kind": "data","#);
        assert!(
            config_problems(&[("collections/vaults.json", &data)]).is_empty(),
            "data collections may"
        );
    }

    /// Spec p2/08 P11.
    #[test]
    fn unknown_reference_target_is_refused() {
        let file = r#"{"name": "pins", "displayName": "Pins", "table": "pin",
            "fields": [{"name": "name", "type": "STRING"},
                       {"name": "where", "type": "STRING", "reference": {"resource": "nowhere"}},
                       {"name": "what", "type": "STRING", "reference": {"collection": "profiles"}}]}"#;
        assert_eq!(
            config_problems(&[("collections/pins.json", file)]),
            ["collection pins: field where: reference resource nowhere is not a declared platform resource"]
        );
    }

    /// Spec p3/05 C12 (`core_packages::checks::a_tenant_position_cannot_reference_platform_credentials`):
    /// a tenant collection's field cannot name a platform credential, by key or by id.
    #[test]
    fn a_tenant_position_cannot_reference_platform_credentials() {
        let file = r#"{"name": "relays", "displayName": "Relays", "table": "relay",
            "fields": [{"name": "name", "type": "STRING"},
                       {"name": "login", "type": "STRING", "reference": {"resource": "platform-credentials"}},
                       {"name": "other", "type": "STRING", "reference": {"collection": "platform-credentials"}},
                       {"name": "own", "type": "STRING", "reference": {"collection": "credentials"}}]}"#;
        let problems: Vec<String> = config_problems(&[("collections/relays.json", file)])
            .into_iter()
            .filter(|p| p.contains("a tenant position"))
            .collect();
        assert_eq!(
            problems,
            [
                "collection relays: field login: a tenant position cannot reference platform-credentials (only the \
                 platform names a platform credential)",
                "collection relays: field other: a tenant position cannot reference platform-credentials (only the \
                 platform names a platform credential)",
            ]
        );
    }

    /// Spec p3/05 C12.
    #[test]
    fn credential_types_narrow_only_a_credential_reference() {
        let file = r#"{"name": "relays", "displayName": "Relays", "table": "relay",
            "fields": [{"name": "name", "type": "STRING"},
                       {"name": "login", "type": "STRING",
                        "reference": {"collection": "credentials", "credentialTypes": ["github-token"]}},
                       {"name": "user", "type": "STRING",
                        "reference": {"collection": "users", "credentialTypes": ["github-token"]}},
                       {"name": "none", "type": "STRING",
                        "reference": {"collection": "credentials", "credentialTypes": []}}]}"#;
        let problems: Vec<String> = config_problems(&[("collections/relays.json", file)])
            .into_iter()
            .filter(|p| p.contains("credentialTypes"))
            .collect();
        assert_eq!(
            problems,
            [
                "collection relays: field user: credentialTypes only narrows a reference to credentials or \
                 platform-credentials",
                "collection relays: the generated schema fails the meta-schema at \
                 /properties/none/x-kn-ref/credentialTypes (minItems)",
            ]
        );
    }

    /// Spec p2/08 P12.
    #[test]
    fn schema_from_needs_a_reference_field() {
        let file = r#"{"name": "knobs", "displayName": "Knobs", "table": "knob",
            "fields": [{"name": "name", "type": "STRING"},
                       {"name": "value", "type": "JSON", "schemaFrom": {"field": "name", "pointer": "schema"}},
                       {"name": "target", "type": "JSON", "schema": "https://example.invalid/none.json"}]}"#;
        let problems: Vec<String> = config_problems(&[("collections/knobs.json", file)])
            .into_iter()
            .filter(|p| p.contains(": field "))
            .collect();
        assert_eq!(
            problems,
            [
                "collection knobs: field value: schemaFrom.field name is not a reference field of knobs",
                "collection knobs: field value: schemaFrom.pointer schema is not a JSON pointer",
                "collection knobs: field target: schema https://example.invalid/none.json is not an embedded \
                 kn-protocol schema",
            ]
        );
    }

    /// Spec p2/08 P13.
    #[test]
    fn personal_field_is_a_user_lookup() {
        let file = r#"{"name": "prefs", "displayName": "Prefs", "table": "pref", "personalField": "owner",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "owner", "type": "LOOKUP", "reference": {"collection": "profiles"}}]}"#;
        assert_eq!(
            config_problems(&[("collections/prefs.json", file)]),
            ["collection prefs: personalField owner is not a LOOKUP to users"]
        );
        let good = file.replace(r#""collection": "profiles""#, r#""collection": "users""#);
        assert!(config_problems(&[("collections/prefs.json", &good)]).is_empty());
    }

    /// Kn-dev spec p9/08 C14.
    #[test]
    fn node_field_is_an_org_node_lookup() {
        let file = r#"{"name": "prefs", "displayName": "Prefs", "table": "pref", "nodeField": "node",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "node", "type": "LOOKUP", "reference": {"collection": "profiles"}}]}"#;
        assert_eq!(
            config_problems(&[("collections/prefs.json", file)]),
            ["collection prefs: nodeField node is not a LOOKUP to org-nodes"]
        );
        let good = file.replace(r#""collection": "profiles""#, r#""collection": "org-nodes""#);
        assert!(config_problems(&[("collections/prefs.json", &good)]).is_empty());
    }

    /// Spec p2/08 P14: core's types pass (each failure would be one line).
    #[test]
    fn published_meta_schema_accepts_every_type() {
        assert_eq!(config_problems(&[]), Vec::<String>::new());
    }

    /// Spec p2/08 P15.
    #[test]
    fn all_required_type_cycle_is_refused() {
        let eggs = r#"{"name": "eggs", "displayName": "Eggs", "table": "egg",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "hen", "type": "STRING", "required": true, "reference": {"collection": "hens"}}]}"#;
        let hens = r#"{"name": "hens", "displayName": "Hens", "table": "hen",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "egg", "type": "LOOKUP", "required": true, "reference": {"collection": "eggs"}}]}"#;
        assert_eq!(
            config_problems(&[("collections/eggs.json", eggs), ("collections/hens.json", hens)]),
            [
                "collections eggs → hens → eggs: every reference of this cycle is required, so no tenant could create \
              the first item"
            ]
        );
        let optional = hens.replace(
            r#""required": true, "reference": {"collection": "eggs"}"#,
            r#""reference": {"collection": "eggs"}"#,
        );
        assert!(config_problems(&[("collections/eggs.json", eggs), ("collections/hens.json", &optional)]).is_empty());
    }

    /// Spec p2/08 P11 (`within`).
    #[test]
    fn within_self_needs_a_two_part_key_led_by_this_type() {
        let boards = r#"{"name": "boards", "displayName": "Boards", "table": "board",
            "fields": [{"name": "name", "type": "STRING"},
                       {"name": "lead", "type": "STRING", "reference": {"collection": "cards", "within": "self"}},
                       {"name": "other", "type": "STRING", "reference": {"collection": "profiles", "within": "self"}}]}"#;
        let cards = r#"{"name": "cards", "displayName": "Cards", "table": "card", "naturalKey": ["boardId", "name"],
            "fields": [{"name": "boardId", "type": "MASTER_DETAIL", "reference": {"collection": "boards"}}, {"name": "name", "type": "STRING"}]}"#;
        assert_eq!(
            config_problems(&[("collections/boards.json", boards), ("collections/cards.json", cards)]),
            [
                "collection boards: field other: within self needs profiles's natural key to be two parts, the first a \
              reference to boards"
            ]
        );
    }

    /// Check 7 on the core package: the build test (C10).
    #[test]
    fn core_package_passes_check_7() {
        let registry = registry_with(&[], Vec::new());
        assert_eq!(package_problems(&registry), Vec::<String>::new());
    }

    #[test]
    fn defaults_and_records_are_validated() {
        let bad = r#"{"name": "gadgets", "displayName": "Gadgets", "table": "gadget",
            "fields": [{"name": "name", "type": "STRING", "required": true},
                       {"name": "size", "type": "INTEGER", "default": 99, "validation": {"maxValue": 10}},
                       {"name": "colour", "type": "STRING", "default": "PINK", "enum": ["RED"]}]}"#;
        let records = r#"{"collection": "gadgets", "records": [{"name": "a"}, {"name": "b", "size": "x"}, {"name": "c", "size": 11}]}"#;
        let package = package_with(&[("collections/gadgets.json", bad), ("records/gadgets.json", records)]);
        let registry = match SystemCollectionRegistry::build(package, Vec::new(), &[], 1_000_000) {
            Ok(registry) => registry,
            Err(problems) => panic!("{problems:?}"),
        };
        insta::assert_snapshot!(package_problems(&registry).join("\n"));
    }

    /// Spec p2/21 R10: a package field cannot be a secret; it keeps `serverOnly`.
    #[test]
    fn package_secret_is_refused() {
        let file = r#"{"name": "vaults", "displayName": "Vaults", "table": "vault",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "pin", "type": "STRING", "classification": "secret"}]}"#;
        let problems = config_problems(&[("collections/vaults.json", file)]);
        assert!(problems.iter().any(|p| p.contains("cannot be secret")), "{problems:?}");
    }

    /// Spec p2/21 R14: no system collection holds an encrypted field.
    #[test]
    fn encrypted_on_a_system_collection_is_refused() {
        let file = r#"{"name": "vaults", "displayName": "Vaults", "table": "vault",
            "fields": [{"name": "name", "type": "STRING"}, {"name": "pin", "type": "STRING", "encrypted": true}]}"#;
        let problems = config_problems(&[("collections/vaults.json", file)]);
        assert!(
            problems.iter().any(|p| p.contains("cannot be encrypted")),
            "{problems:?}"
        );
    }
}
