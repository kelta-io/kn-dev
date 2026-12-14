//! Setting definitions as platform content (spec p1/04 → Definition contract): the definition
//! checks the loader and `package check` run on every package's `platform/setting-definitions.json`,
//! and the definitions compiled into the binary (the fallback before the registry loads).

use core_model::Package;
use core_model::package::CORE;
use core_model::platform::owner_of;
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use kn_settings::{Definition, Exposure, Registry, Scope};
use serde_json::{Map, Value};

use crate::schema::{self, CHECK_ANNOTATION};
use crate::value;

/// The platform resource that holds definitions.
pub const RESOURCE: &str = kn_settings::SETTING_DEFINITIONS;

/// The key grammar: a namespace and one to seven more segments.
pub const KEY_PATTERN: &str = r"^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*){1,7}$";

/// The longest key.
pub const KEY_MAX: usize = 128;

/// The unit suffixes of duration and size keys (C15).
pub const UNIT_SUFFIXES: [&str; 6] = ["-ms", "-seconds", "-minutes", "-hours", "-days", "-bytes"];

/// Words that mark a duration in a key's last segment: such a key must end in a unit (C15).
const DURATION_WORDS: [&str; 8] = [
    "timeout", "ttl", "delay", "interval", "age", "window", "backoff", "period",
];

/// Whether `key` follows [`KEY_PATTERN`] and is at most [`KEY_MAX`] characters.
pub fn key_is_valid(key: &str) -> bool {
    let segment = |s: &str| {
        let mut chars = s.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let segments: Vec<&str> = key.split('.').collect();
    key.len() <= KEY_MAX && (2..=8).contains(&segments.len()) && segments.iter().all(|s| segment(s))
}

/// The definition a platform-file record describes, owned by `owner`.
pub fn parse(record: &Map<String, Value>, owner: &str) -> Result<Definition, String> {
    let mut with_owner = record.clone();
    with_owner.insert("owner".into(), Value::String(owner.to_owned()));
    for flag in ["secret", "restartRequired"] {
        with_owner.remove(flag);
    }
    // The SDK reader drops a scope it does not know (kn-dev spec p9/08 C1, for older readers);
    // a package that names one is refused here.
    if let Some(Value::Array(scopes)) = record.get("allowedScopes") {
        for scope in scopes {
            if serde_json::from_value::<kn_settings::Scope>(scope.clone()).is_err() {
                return Err(format!("allowedScopes: {scope} is not a scope"));
            }
        }
    }
    serde_json::from_value(Value::Object(with_owner)).map_err(|e| e.to_string())
}

/// Definition checks 1 to 5 and 7 (a quota, spec p2/06) over one package's records (check 6, a
/// key owned by another package, is the loader's never-adopt rule). Each problem names the key.
pub fn check(package: &Package, records: &[Map<String, Value>]) -> Vec<String> {
    let owner = owner_of(package.key());
    let mut collections = package.collections.clone();
    if owner == CORE {
        collections.extend(core_model::kernel::collections());
    }
    let mut problems = Vec::new();
    for (i, record) in records.iter().enumerate() {
        let key = record.get("key").and_then(Value::as_str).unwrap_or("?");
        let mut report = |problem: String| problems.push(format!("setting {key} (record {i}): {problem}"));
        // Check 4.
        for flag in ["secret", "restartRequired"] {
            if record.get(flag).and_then(Value::as_bool) == Some(true) {
                report(format!(
                    "{flag} must be false: secrets are credentials, and every setting is live (C8)"
                ));
            }
        }
        let definition = match parse(record, &owner) {
            Ok(definition) => definition,
            Err(error) => {
                report(format!("not a definition: {error}"));
                continue;
            }
        };
        for problem in check_definition(&definition, &package.manifest.setting_namespaces) {
            report(problem);
        }
        // Check 7.
        if let Some(quota) = record.get("quota").filter(|q| !q.is_null()) {
            for problem in crate::quota::check_definition(quota, &definition, &collections) {
                report(problem);
            }
        }
        // Kn-dev spec p9/07 R28.
        for problem in node_admin_problems(record, &definition, records, &owner) {
            report(problem);
        }
    }
    problems
}

/// The definition member that lets a node admin write a setting's `org-node` values (kn-dev
/// spec p9/07 R28).
pub const NODE_ADMIN_EDITABLE: &str = "nodeAdminEditable";

/// The definition member that names the list setting of a marked key's choices (R28, R30).
pub const NODE_ADMIN_CHOICES: &str = "nodeAdminChoices";

/// Whether a definition record is marked [`NODE_ADMIN_EDITABLE`].
pub fn node_admin_editable(record: &Map<String, Value>) -> bool {
    record.get(NODE_ADMIN_EDITABLE).and_then(Value::as_bool) == Some(true)
}

/// Kn-dev spec p9/07 R28: `nodeAdminEditable` only on a definition that allows `org-node`, is
/// not `protected` and is not a quota (category `quota` or a `quota` member); `nodeAdminChoices`
/// only on a marked definition, naming a definition of `records` (the same package) whose schema
/// is an array of names and that allows `org-node`. Each problem is `notApplicable` at its member.
pub fn node_admin_problems(
    record: &Map<String, Value>,
    definition: &Definition,
    records: &[Map<String, Value>],
    owner: &str,
) -> Vec<String> {
    let mut problems = Vec::new();
    let marked = node_admin_editable(record);
    if let Some(flag) = record
        .get(NODE_ADMIN_EDITABLE)
        .filter(|v| !v.is_null() && !v.is_boolean())
    {
        problems.push(format!("/{NODE_ADMIN_EDITABLE}: {flag} is not a boolean"));
    }
    if marked {
        let quota = definition.category == "quota" || record.get("quota").is_some_and(|q| !q.is_null());
        if !definition.allows(Scope::OrgNode) {
            problems.push(format!(
                "/{NODE_ADMIN_EDITABLE}: notApplicable: a node admin writes org-node values, and \
                 allowedScopes lacks org-node"
            ));
        }
        if definition.protected {
            problems.push(format!(
                "/{NODE_ADMIN_EDITABLE}: notApplicable: a protected setting is the platform's"
            ));
        }
        if quota {
            problems.push(format!(
                "/{NODE_ADMIN_EDITABLE}: notApplicable: a quota is never a node admin's"
            ));
        }
    }
    let Some(choices) = record.get(NODE_ADMIN_CHOICES).filter(|v| !v.is_null()) else {
        return problems;
    };
    let Some(choices) = choices.as_str() else {
        problems.push(format!("/{NODE_ADMIN_CHOICES}: {choices} is not a setting key"));
        return problems;
    };
    if !marked {
        problems.push(format!(
            "/{NODE_ADMIN_CHOICES}: notApplicable: choices need {NODE_ADMIN_EDITABLE}"
        ));
    }
    let named = records
        .iter()
        .find(|r| r.get("key").and_then(Value::as_str) == Some(choices))
        .and_then(|r| parse(r, owner).ok());
    match named {
        None => problems.push(format!(
            "/{NODE_ADMIN_CHOICES}: {choices} is no setting of the same package"
        )),
        Some(list) => {
            if !is_name_list(&list.schema) || !list.allows(Scope::OrgNode) {
                problems.push(format!(
                    "/{NODE_ADMIN_CHOICES}: {choices} must be an array of names that allows org-node"
                ));
            }
        }
    }
    problems
}

/// Whether `schema` is an array of strings (a choices list, R30).
fn is_name_list(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("array")
        && schema
            .get("items")
            .and_then(|items| items.get("type"))
            .and_then(Value::as_str)
            == Some("string")
}

/// Checks 1 (key and namespace), 2 (schema), 3 (default), 5 (scopes) and the C15 unit rule of
/// one definition; `namespaces` are its package's `settingNamespaces`.
pub fn check_definition(definition: &Definition, namespaces: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    let key = &definition.key;
    if !key_is_valid(key) {
        problems.push(format!(
            "the key must match {KEY_PATTERN} and be at most {KEY_MAX} characters"
        ));
    }
    let namespace = key.split('.').next().unwrap_or_default();
    if !namespaces.iter().any(|n| n == namespace) {
        problems.push(format!(
            "namespace {namespace} is not one of its package's settingNamespaces ({})",
            namespaces.join(", ")
        ));
    }
    for (field, value, max) in [
        ("label", &definition.label, 200),
        ("description", &definition.description, 2000),
        ("category", &definition.category, 100),
        ("writePermission", &definition.write_permission, 100),
    ] {
        let length = value.chars().count();
        if length > max || (length == 0 && field != "description") {
            problems.push(format!("{field} must be 1 to {max} characters"));
        }
    }
    if definition.user_editable && !(definition.exposure == Exposure::Client && definition.allows(Scope::User)) {
        problems.push("userEditable needs exposure client and the scope user".to_owned());
    }
    let schema_problems = schema::check_schema(&definition.schema, DEFAULT_REGEX_BACKTRACK_LIMIT);
    let schema_ok = schema_problems.is_empty();
    problems.extend(schema_problems);
    if let Some(problem) = value::check_annotation(&definition.schema) {
        problems.push(format!("schema/{CHECK_ANNOTATION}: {problem}"));
    }
    if schema_ok {
        for violation in schema::validate(&definition.schema, &definition.default, DEFAULT_REGEX_BACKTRACK_LIMIT) {
            problems.push(format!(
                "default fails the schema at '{}': {} ({})",
                violation.path, violation.message, violation.code
            ));
        }
    }
    if definition.allowed_scopes.is_empty() {
        problems.push("allowedScopes must not be empty".to_owned());
    }
    let mut scopes: Vec<Scope> = definition.allowed_scopes.clone();
    scopes.sort();
    scopes.dedup();
    if scopes.len() != definition.allowed_scopes.len() {
        problems.push("allowedScopes lists a scope twice".to_owned());
    }
    problems.extend(unit_problem(definition));
    problems.extend(platform_credential_problem(definition));
    problems.extend(tenant_credential_problem(definition));
    problems.extend(local_problem(definition));
    problems.extend(combine_problem(definition));
    problems
}

/// The reference type of the platform's credentials (spec p3/05 C12).
pub const PLATFORM_CREDENTIALS: &str = "platform-credentials";

/// Spec p3/05 C12: only the platform names a platform credential, so a definition whose schema
/// references one (`x-kn-ref` of type [`PLATFORM_CREDENTIALS`]) allows the scope platform alone.
pub fn platform_credential_problem(definition: &Definition) -> Option<String> {
    fn references(value: &Value) -> bool {
        match value {
            Value::Object(map) => {
                map.get("x-kn-ref").and_then(|r| r.get("type")).and_then(Value::as_str) == Some(PLATFORM_CREDENTIALS)
                    || map.values().any(references)
            }
            Value::Array(items) => items.iter().any(references),
            _ => false,
        }
    }
    let tenant_position = definition.allowed_scopes.iter().any(|s| *s != Scope::Platform);
    (tenant_position && references(&definition.schema)).then(|| {
        format!(
            "a tenant position cannot reference {PLATFORM_CREDENTIALS}: a definition that names a \
             platform credential allows the scope platform alone (spec p3/05 C12)"
        )
    })
}

/// Spec p3/15 C1: a tenant credential is named only by its own tenant, so a definition whose
/// schema references one (`x-kn-ref` of type `credentials`) allows the scope tenant alone.
pub fn tenant_credential_problem(definition: &Definition) -> Option<String> {
    let reference = crate::service::tenant_credential_types(&definition.schema);
    (reference.is_some() && definition.allowed_scopes != [Scope::Tenant]).then(|| {
        format!(
            "a definition that names a tenant credential ({}) allows the scope tenant alone (spec p3/15 C1)",
            crate::service::TENANT_CREDENTIALS
        )
    })
}

/// Spec p3/15 C2: a local definition allows the scope tenant alone.
pub fn local_problem(definition: &Definition) -> Option<String> {
    (definition.local && definition.allowed_scopes != [Scope::Tenant])
        .then(|| "a local definition allows the scope tenant alone (spec p3/15 C2)".to_owned())
}

/// Kn-dev spec p9/09 R24, C15: `combine` folds `org-node` values with the base value, so it needs
/// that scope and no `profile` or `user` scope (whose values the fold never reads), and a schema
/// of the type its operator takes: an array for `intersect` and `union`, a boolean for `any`, a
/// number for `max` and `min-nonzero` (a `null` alternative allowed).
pub fn combine_problem(definition: &Definition) -> Option<String> {
    use kn_settings::Combine;
    let combine = definition.combine?;
    let scopes = &definition.allowed_scopes;
    if !scopes.contains(&Scope::OrgNode) || scopes.contains(&Scope::Profile) || scopes.contains(&Scope::User) {
        return Some(format!(
            "combine {} needs the scope org-node and neither profile nor user (kn-dev spec p9/09 C15)",
            combine.as_str()
        ));
    }
    let wanted: &[&str] = match combine {
        Combine::Intersect | Combine::Union => &["array"],
        Combine::Any => &["boolean"],
        Combine::Max | Combine::MinNonzero => &["integer", "number"],
    };
    let types: Vec<&str> = match definition.schema.get("type") {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let fits = types.iter().any(|t| wanted.contains(t)) && types.iter().all(|t| *t == "null" || wanted.contains(t));
    (!fits).then(|| {
        format!(
            "combine {} takes a schema of type {} (kn-dev spec p9/09 C15)",
            combine.as_str(),
            wanted.join(" or ")
        )
    })
}

/// C15: a key ending in a unit holds an integer, or a list of integers each in that unit (kn-dev
/// spec p4/05 C25's `modules.events.backoff-seconds`); a duration key ends in a unit.
pub fn unit_problem(definition: &Definition) -> Option<String> {
    let last = definition.key.rsplit('.').next().unwrap_or_default();
    let has_unit = UNIT_SUFFIXES.iter().any(|u| last.ends_with(u));
    let kind = |schema: &Value| schema.get("type").and_then(Value::as_str).map(str::to_owned);
    let schema = &definition.schema;
    let integer = kind(schema).as_deref() == Some("integer")
        || (kind(schema).as_deref() == Some("array")
            && schema.get("items").and_then(kind).as_deref() == Some("integer"));
    if has_unit && !integer {
        return Some(format!(
            "{last} names a unit, so its schema type must be integer or a list of integers (C15)"
        ));
    }
    let words: Vec<&str> = last.split('-').collect();
    if !has_unit && DURATION_WORDS.iter().any(|w| words.contains(w)) {
        return Some(format!(
            "{last} is a duration: end the key in a unit ({}) (C15)",
            UNIT_SUFFIXES.join(", ")
        ));
    }
    None
}

/// The definitions of the embedded core package. The package is checked at build time
/// (`kn_core::wiring::registry`), so a record that does not parse is left out here.
pub fn embedded() -> Vec<Definition> {
    let Ok(package) = core_model::package::core() else {
        return Vec::new();
    };
    of_package(&package)
}

/// The definitions of `package`'s `platform/setting-definitions.json`.
pub fn of_package(package: &Package) -> Vec<Definition> {
    let owner = owner_of(package.key());
    package
        .platform
        .iter()
        .filter(|file| file.resource == RESOURCE)
        .flat_map(|file| file.records.iter())
        .filter_map(|record| parse(record, &owner).ok())
        .collect()
}

/// The registry a process starts with: the embedded definitions, no values (spec p1/04 →
/// Cache and invalidation contract: before the first load a lookup answers the compiled default).
pub fn fallback_registry() -> Registry {
    Registry::fallback(embedded())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// A file of kn-notify's package document, read in place from kn-protocol (`kn-core/modules`; kn-notify
    /// registers its own version, kn-dev spec p4/07 C27).
    fn notify_file(path: &str) -> String {
        let document: serde_json::Value =
            serde_json::from_str(include_str!("../../../modules/kn-notify/kn-package.json")).unwrap();
        document["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["path"] == path)
            .and_then(|file| file["content"].as_str())
            .unwrap()
            .to_owned()
    }

    fn core() -> Package {
        core_model::package::core().unwrap()
    }

    fn record(edit: impl FnOnce(&mut Map<String, Value>)) -> Map<String, Value> {
        let mut record = json!({
            "key": "query.test-thing",
            "label": "Test",
            "category": "query",
            "schema": {"type": "integer", "minimum": 1},
            "default": 1,
            "allowedScopes": ["platform"],
            "exposure": "platform"
        })
        .as_object()
        .unwrap()
        .clone();
        edit(&mut record);
        record
    }

    fn problems(edit: impl FnOnce(&mut Map<String, Value>)) -> Vec<String> {
        check(&core(), &[record(edit)])
    }

    #[test]
    fn a_good_definition_passes() {
        assert_eq!(problems(|_| {}), Vec::<String>::new());
    }

    /// Kn-dev spec p9/09 R24, C15: `combine` needs the `org-node` scope, no `profile` or `user`
    /// scope, and a schema of its operator's type.
    #[test]
    fn combine_needs_the_node_scope_and_its_type() {
        let node = |record: &mut Map<String, Value>| {
            record.insert("allowedScopes".into(), json!(["platform", "tenant", "org-node"]));
            record.insert("exposure".into(), json!("admin"));
        };
        let passes = |edit: &dyn Fn(&mut Map<String, Value>)| {
            problems(|r| {
                node(r);
                edit(r);
            })
            .iter()
            .all(|p| !p.contains("combine"))
        };
        assert!(passes(&|r| {
            r.insert("combine".into(), json!("max"));
        }));
        assert!(passes(&|r| {
            r.insert("combine".into(), json!("any"));
            r.insert("schema".into(), json!({"type": "boolean"}));
            r.insert("default".into(), json!(false));
        }));
        assert!(passes(&|r| {
            r.insert("combine".into(), json!("intersect"));
            r.insert(
                "schema".into(),
                json!({"type": ["array", "null"], "items": {"type": "string"}}),
            );
            r.insert("default".into(), Value::Null);
        }));
        // The wrong type for the operator.
        assert!(!passes(&|r| {
            r.insert("combine".into(), json!("union"));
        }));
        // No org-node scope, or a profile scope beside it.
        let found = problems(|r| {
            r.insert("combine".into(), json!("max"));
        });
        assert!(
            found.iter().any(|p| p.contains("needs the scope org-node")),
            "{found:?}"
        );
        let found = problems(|r| {
            node(r);
            r.insert("allowedScopes".into(), json!(["tenant", "org-node", "profile"]));
            r.insert("combine".into(), json!("max"));
        });
        assert!(
            found.iter().any(|p| p.contains("needs the scope org-node")),
            "{found:?}"
        );
    }

    /// Kn-dev spec p9/07 R28: `nodeAdminEditable` only on an org-node, unprotected, non-quota
    /// definition; each refusal is `notApplicable` at `/nodeAdminEditable`.
    #[test]
    fn node_admin_editable_needs_org_node_scope() {
        let marked = |edit: fn(&mut Map<String, Value>)| {
            problems(move |r| {
                r.insert("category".into(), json!("ui"));
                r.insert("key".into(), json!("ui.test-thing"));
                r.insert("allowedScopes".into(), json!(["tenant", "org-node"]));
                r.insert("exposure".into(), json!("admin"));
                r.insert(NODE_ADMIN_EDITABLE.into(), json!(true));
                edit(r);
            })
        };
        assert_eq!(marked(|_| {}), Vec::<String>::new());
        let refused = |found: Vec<String>, why: &str| {
            assert!(
                found
                    .iter()
                    .any(|p| p.contains("/nodeAdminEditable: notApplicable") && p.contains(why)),
                "{found:?}"
            );
        };
        refused(
            marked(|r| {
                r.insert("allowedScopes".into(), json!(["tenant"]));
            }),
            "org-node",
        );
        refused(
            marked(|r| {
                r.insert("protected".into(), json!(true));
            }),
            "protected",
        );
        refused(
            marked(|r| {
                r.insert("category".into(), json!("quota"));
            }),
            "quota",
        );
        // An unmarked definition with any scope passes, and `false` is no mark.
        assert_eq!(
            problems(|r| {
                r.insert(NODE_ADMIN_EDITABLE.into(), json!(false));
            }),
            Vec::<String>::new()
        );
        assert!(
            problems(|r| {
                r.insert(NODE_ADMIN_EDITABLE.into(), json!("yes"));
            })
            .iter()
            .any(|p| p.contains("/nodeAdminEditable")),
        );
    }

    /// R28, R30: core marks exactly the four branding keys; three name their choices, which are
    /// unmarked org-node lists; `notify.from.name` and `notify.relay.from-address` stay unmarked.
    #[test]
    fn packaged_marked_keys() {
        let package = core();
        let records: Vec<&Map<String, Value>> = package
            .platform
            .iter()
            .filter(|file| file.resource == RESOURCE)
            .flat_map(|file| file.records.iter())
            .collect();
        let mut marked: Vec<(&str, Option<&str>)> = records
            .iter()
            .filter(|r| node_admin_editable(r))
            .map(|r| {
                (
                    r["key"].as_str().unwrap(),
                    r.get(NODE_ADMIN_CHOICES).and_then(Value::as_str),
                )
            })
            .collect();
        marked.sort_unstable();
        assert_eq!(
            marked,
            [
                ("ui.brand.name", None),
                ("ui.home.route", Some("ui.home.choices")),
                ("ui.messages.set", Some("ui.messages.choices")),
                ("ui.theme.active", Some("ui.theme.choices")),
            ]
        );
        for choices in ["ui.theme.choices", "ui.messages.choices", "ui.home.choices"] {
            let record = records.iter().find(|r| r["key"] == choices).unwrap();
            assert!(!node_admin_editable(record), "{choices} is the provider's");
            assert_eq!(record["default"], json!([]), "{choices}");
            assert_eq!(record["allowedScopes"], json!(["tenant", "org-node"]), "{choices}");
        }
        let notify: Vec<Map<String, Value>> =
            serde_json::from_str::<Value>(&notify_file("platform/setting-definitions.json")).unwrap()["records"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_object().unwrap().clone())
                .collect();
        for key in ["notify.from.name", "notify.relay.from-address"] {
            let record = notify.iter().find(|r| r["key"] == key).unwrap();
            assert!(!node_admin_editable(record), "{key} stays unmarked (§5 Q5)");
        }
        assert_eq!(check(&package, &package_records(&package)), Vec::<String>::new());
    }

    fn package_records(package: &Package) -> Vec<Map<String, Value>> {
        package
            .platform
            .iter()
            .filter(|file| file.resource == RESOURCE)
            .flat_map(|file| file.records.iter().cloned())
            .collect()
    }

    /// R28: `nodeAdminChoices` names an array-of-names setting of the same package that allows
    /// org-node, and only on a marked definition.
    #[test]
    fn node_admin_choices_names_a_list_setting() {
        let list = |schema: Value, scopes: Value| {
            record(move |r| {
                r.insert("key".into(), json!("ui.test-choices"));
                r.insert("category".into(), json!("ui"));
                r.insert("schema".into(), schema);
                r.insert("default".into(), json!([]));
                r.insert("allowedScopes".into(), scopes);
                r.insert("exposure".into(), json!("admin"));
            })
        };
        let marked = |choices: &str, editable: bool| {
            let choices = choices.to_owned();
            record(move |r| {
                r.insert("key".into(), json!("ui.test-thing"));
                r.insert("category".into(), json!("ui"));
                r.insert("schema".into(), json!({"type": ["string", "null"]}));
                r.insert("default".into(), Value::Null);
                r.insert("allowedScopes".into(), json!(["tenant", "org-node"]));
                r.insert("exposure".into(), json!("admin"));
                r.insert(NODE_ADMIN_EDITABLE.into(), json!(editable));
                r.insert(NODE_ADMIN_CHOICES.into(), json!(choices));
            })
        };
        let names = json!({"type": "array", "items": {"type": "string"}});
        let good = list(names.clone(), json!(["tenant", "org-node"]));
        assert_eq!(
            check(&core(), &[marked("ui.test-choices", true), good.clone()]),
            Vec::<String>::new()
        );
        let refused = |records: &[Map<String, Value>], why: &str| {
            let found = check(&core(), records);
            assert!(
                found.iter().any(|p| p.contains("/nodeAdminChoices") && p.contains(why)),
                "{why}: {found:?}"
            );
        };
        refused(
            &[marked("ui.test-missing", true), good.clone()],
            "no setting of the same package",
        );
        refused(&[marked("ui.test-choices", false), good], "need nodeAdminEditable");
        refused(
            &[
                marked("ui.test-choices", true),
                list(json!({"type": "integer"}), json!(["tenant", "org-node"])),
            ],
            "array of names",
        );
        refused(
            &[marked("ui.test-choices", true), list(names, json!(["tenant"]))],
            "array of names",
        );
    }

    /// Spec p3/05 C12: a definition a tenant, profile or user can set never references a platform
    /// credential; kn-notify's platform-only `notify.smtp.credential` passes.
    #[test]
    fn a_tenant_setting_cannot_reference_platform_credentials() {
        let refused = "a tenant position cannot reference platform-credentials";
        let referencing = |scopes: Value| {
            problems(move |r| {
                r.insert(
                    "schema".into(),
                    json!({"type": ["string", "null"], "x-kn-ref": {
                        "type": "platform-credentials", "by": "key", "scope": "platform",
                        "onDelete": "restrict"
                    }}),
                );
                r.insert("default".into(), Value::Null);
                r.insert("allowedScopes".into(), scopes);
            })
        };
        for scopes in [
            json!(["tenant"]),
            json!(["platform", "profile"]),
            json!(["platform", "user"]),
        ] {
            let p = referencing(scopes);
            assert!(p.iter().any(|p| p.contains(refused)), "{p:?}");
        }
        let p = referencing(json!(["platform"]));
        assert!(!p.iter().any(|p| p.contains(refused)), "{p:?}");
        let notify: Value = serde_json::from_str(&notify_file("platform/setting-definitions.json")).unwrap();
        let credential = notify["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "notify.smtp.credential")
            .unwrap();
        let definition = parse(credential.as_object().unwrap(), "module:kn-notify").unwrap();
        assert_eq!(platform_credential_problem(&definition), None);
    }

    /// Spec p2/23: a user value needs a definition a user can read and a scope that takes it.
    #[test]
    fn user_editable_needs_client_and_user() {
        let refused = "userEditable needs exposure client and the scope user";
        let editable = |exposure: &str, scopes: Value| {
            let exposure = exposure.to_owned();
            problems(move |r| {
                r.insert("userEditable".into(), json!(true));
                r.insert("exposure".into(), json!(exposure));
                r.insert("allowedScopes".into(), scopes);
            })
        };
        assert!(
            editable("client", json!(["tenant"]))
                .iter()
                .any(|p| p.contains(refused))
        );
        assert!(editable("admin", json!(["user"])).iter().any(|p| p.contains(refused)));
        assert!(!editable("client", json!(["user"])).iter().any(|p| p.contains(refused)));
    }

    /// C8.
    #[test]
    fn refuses_secret() {
        let p = problems(|r| {
            r.insert("secret".into(), json!(true));
        });
        assert!(p.iter().any(|p| p.contains("secret must be false")), "{p:?}");
    }

    /// C8, C17.
    #[test]
    fn refuses_restart_required() {
        let p = problems(|r| {
            r.insert("restartRequired".into(), json!(true));
        });
        assert!(p.iter().any(|p| p.contains("restartRequired must be false")), "{p:?}");
    }

    /// C15: the lint over every loaded definition, and the rule itself.
    #[test]
    fn duration_and_size_keys_end_in_a_unit() {
        let defs = embedded();
        assert!(!defs.is_empty());
        for d in &defs {
            assert_eq!(unit_problem(d), None, "{}", d.key);
        }
        let p = problems(|r| {
            r.insert("key".into(), json!("query.export-timeout"));
        });
        assert!(p.iter().any(|p| p.contains("is a duration")), "{p:?}");
        let p = problems(|r| {
            r.insert("key".into(), json!("query.export-timeout-ms"));
            r.insert("schema".into(), json!({"type": "string"}));
            r.insert("default".into(), json!("30s"));
        });
        assert!(p.iter().any(|p| p.contains("must be integer")), "{p:?}");
    }

    #[test]
    fn checks_key_namespace_schema_default_and_scopes() {
        for (edit, needle) in [
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("key".into(), json!("Query.Bad"));
                }) as Box<dyn FnOnce(&mut Map<String, Value>)>,
                "the key must match",
            ),
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("key".into(), json!("billing.thing"));
                }),
                "namespace billing is not one of",
            ),
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("schema".into(), json!({"type": "integer", "allOf": []}));
                }),
                "keyword allOf is not allowed",
            ),
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("default".into(), json!(0));
                }),
                "default fails the schema",
            ),
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("allowedScopes".into(), json!([]));
                }),
                "allowedScopes must not be empty",
            ),
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("allowedScopes".into(), json!(["galaxy"]));
                }),
                "not a definition",
            ),
            (
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("schema".into(), json!({"type": "string", "x-kn-check": "nope"}));
                    r.insert("default".into(), json!("a"));
                }),
                "x-kn-check",
            ),
        ] {
            let p = problems(edit);
            assert!(p.iter().any(|p| p.contains(needle)), "{needle}: {p:?}");
        }
    }

    fn quota(edit: impl FnOnce(&mut Map<String, Value>)) -> Vec<String> {
        problems(|r| {
            r.insert("key".into(), json!("quota.test-seats"));
            r.insert("category".into(), json!("quota"));
            r.insert("schema".into(), json!({"type": ["integer", "null"], "minimum": 0}));
            r.insert("default".into(), json!(5));
            r.insert("allowedScopes".into(), json!(["platform", "tier", "tenant"]));
            r.insert("exposure".into(), json!("admin"));
            r.insert("protected".into(), json!(true));
            r.insert(
                "quota".into(),
                json!({"counter": "count", "collection": "users", "where": {"status": ["ACTIVE"]}}),
            );
            edit(r);
        })
    }

    #[test]
    fn quota_field_checks() {
        assert_eq!(quota(|_| {}), Vec::<String>::new());
        assert_eq!(
            quota(|r| {
                r.insert("quota".into(), json!({"counter": "period", "period": "day"}));
            }),
            Vec::<String>::new()
        );
        assert_eq!(
            quota(|r| {
                r.insert(
                    "quota".into(),
                    json!({"counter": "count", "collection": "fields", "per": "collectionId"}),
                );
            }),
            Vec::<String>::new()
        );
        // Kn-dev spec p9/01 R23: a quota that is never unlimited is a plain integer.
        assert_eq!(
            quota(|r| {
                r.insert(
                    "schema".into(),
                    json!({"type": "integer", "minimum": 0, "maximum": 10000}),
                );
            }),
            Vec::<String>::new()
        );
        for (needle, edit) in [
            (
                "a quota's schema",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("schema".into(), json!({"type": "integer", "minimum": 1}));
                }) as Box<dyn FnOnce(&mut Map<String, Value>)>,
            ),
            (
                "allowedScopes are platform, tier and tenant",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("allowedScopes".into(), json!(["platform", "user"]));
                }),
            ),
            (
                "a quota is protected",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("protected".into(), json!(false));
                }),
            ),
            (
                "category is quota",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("category".into(), json!("query"));
                }),
            ),
            (
                "exposure is admin or platform",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("exposure".into(), json!("client"));
                }),
            ),
            (
                "is not a collection of its package",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert("quota".into(), json!({"counter": "count", "collection": "nope"}));
                }),
            ),
            (
                "not a field of users",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert(
                        "quota".into(),
                        json!({"counter": "count", "collection": "users", "where": {"nope": ["A"]}}),
                    );
                }),
            ),
            (
                "is not a string",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert(
                        "quota".into(),
                        json!({"counter": "count", "collection": "users", "where": {"status": [true]}}),
                    );
                }),
            ),
            (
                "not a LOOKUP or MASTER_DETAIL",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert(
                        "quota".into(),
                        json!({"counter": "count", "collection": "users", "per": "status"}),
                    );
                }),
            ),
            (
                "a period quota has no collection",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert(
                        "quota".into(),
                        json!({"counter": "period", "period": "day", "collection": "users"}),
                    );
                }),
            ),
            (
                "unknown field",
                Box::new(|r: &mut Map<String, Value>| {
                    r.insert(
                        "quota".into(),
                        json!({"counter": "count", "collection": "users", "extra": 1}),
                    );
                }),
            ),
        ] {
            let p = quota(edit);
            assert!(p.iter().any(|p| p.contains(needle)), "{needle}: {p:?}");
        }
    }

    #[test]
    fn keys() {
        assert!(key_is_valid("db.tenant-tx.statement-timeout-ms"));
        assert!(!key_is_valid("db"));
        assert!(!key_is_valid("a.b.c.d.e.f.g.h.i"));
        assert!(!key_is_valid("db.9x"));
        assert!(!key_is_valid(&format!("db.{}", "a".repeat(130))));
    }
}

/// The setting definitions as platform rows for config references (spec p2/08): a
/// `setting-values.key` names one, and its `/schema` is the value's `x-kn-schema-from` schema.
/// Read from the live settings registry, so a definition change reaches it with the registry.
#[derive(Clone)]
pub struct DefinitionRows {
    settings: kn_settings::Settings,
}

impl DefinitionRows {
    /// The definitions of `settings`.
    pub fn new(settings: kn_settings::Settings) -> Self {
        Self { settings }
    }
}

impl std::fmt::Debug for DefinitionRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefinitionRows").finish_non_exhaustive()
    }
}

impl core_metadata::config::PlatformRows for DefinitionRows {
    fn row(&self, resource: &str, key: &str) -> Option<serde_json::Value> {
        if resource != RESOURCE {
            return None;
        }
        let registry = self.settings.registry();
        let definition = registry.definition(key)?;
        Some(serde_json::json!({"key": definition.key, "schema": definition.schema}))
    }

    fn platform_managed(&self, kind: &str, record: &core_metadata::store::Record) -> bool {
        let registry = self.settings.registry();
        kind == kn_settings::SETTING_VALUES
            && record
                .get("key")
                .and_then(serde_json::Value::as_str)
                .and_then(|key| registry.definition(key))
                .is_some_and(|d| d.protected || d.local || d.exposure == kn_settings::Exposure::Platform)
    }

    fn guard_setting(&self, kind: &str, record: &core_metadata::store::Record) -> bool {
        let registry = self.settings.registry();
        kind == kn_settings::SETTING_VALUES
            && record
                .get("key")
                .and_then(serde_json::Value::as_str)
                .and_then(|key| registry.definition(key))
                .is_some_and(|d| d.guard)
    }
}
