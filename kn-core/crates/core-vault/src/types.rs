//! The `credential-types` catalog in memory (spec p3/05 C1): immutable, built once from the
//! embedded package records (core's `github-token`, kn-notify's `smtp-login`). Each type knows its
//! binding properties (C7), its scopes (C8) and whether it has a test (C15), and validates a
//! credential's `properties` and a secret.
//!
//! A secret's refusal is a [`SecretError`]: a pointer below `/data/attributes/secret`, the
//! constraint code and a static detail. It never holds the value, the schema's `pattern`, an
//! `enum`, an example or the name of a member the type does not define (C3).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::json_schema::{self, Violation};
use serde_json::{Map, Value};

use crate::SecretValue;
use crate::seal::{BindingDigest, Normalization, jcs};

/// The annotation that marks a binding property (C7).
pub const BINDING: &str = "x-kn-secret-binding";

/// The most members a type's `propertiesSchema` or `secretSchema` defines.
const MAX_MEMBERS: usize = 16;

/// The keywords a member of a type's schema may use (kn-protocol
/// `schemas/vault/credential-type-schema.v1.schema.json`).
const MEMBER_KEYWORDS: [&str; 10] = [
    "type",
    "title",
    "description",
    "minLength",
    "maxLength",
    "pattern",
    "format",
    "default",
    "writeOnly",
    BINDING,
];

/// Where a credential lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// A tenant's `credentials` row.
    Tenant,
    /// A `platform-credentials` row.
    Platform,
}

impl Scope {
    /// `tenant` or `platform`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tenant => "tenant",
            Self::Platform => "platform",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "tenant" => Some(Self::Tenant),
            "platform" => Some(Self::Platform),
            _ => None,
        }
    }
}

/// A binding property: its name and how its value is normalized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The property's name.
    pub name: String,
    /// Its normalization, by its `format`.
    pub normalization: Normalization,
}

/// One `credential-types` entry.
#[derive(Clone, Debug)]
pub struct CredentialType {
    key: String,
    owner: String,
    scopes: BTreeSet<Scope>,
    properties_schema: Value,
    secret_schema: Value,
    testable: bool,
    bindings: Vec<Binding>,
}

/// A refused secret member: the pointer below `/data/attributes/secret` (`""` for the secret
/// itself), the constraint code and a static detail. No member holds a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretError {
    /// A JSON pointer below the secret, made only of names the type's schema defines.
    pub pointer: String,
    /// The constraint (spec p1/03 R9): `type`, `required`, `additionalProperties`,
    /// `minLength`, `maxLength`, `pattern`, `format`, `enum`, `maxBytes`.
    pub code: &'static str,
    /// What failed, the same words for every value.
    pub detail: &'static str,
}

impl CredentialType {
    /// The key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// `core` or `module:<id>`: the package that runs the type's test.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Whether a credential of this type may live in `scope` (C8: else `credentialTypeNotAllowed`).
    pub fn allows(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    /// Whether the type has a test (C15: else `422 CREDENTIAL_TYPE_NOT_TESTABLE`).
    pub fn testable(&self) -> bool {
        self.testable
    }

    /// The JSON Schema of `properties`.
    pub fn properties_schema(&self) -> &Value {
        &self.properties_schema
    }

    /// The binding properties, by name.
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// The binding property names.
    pub fn binding_names(&self) -> BTreeSet<&str> {
        self.bindings.iter().map(|b| b.name.as_str()).collect()
    }

    /// The normalized values of the binding properties of `properties`; `None` when one is not
    /// a string, or a `uri` does not parse. An absent property is absent from the map.
    pub fn binding_values(&self, properties: &Value) -> Option<BTreeMap<String, String>> {
        let mut values = BTreeMap::new();
        for binding in &self.bindings {
            match properties.get(&binding.name) {
                None | Some(Value::Null) => {}
                Some(Value::String(text)) => {
                    values.insert(binding.name.clone(), binding.normalization.apply(text)?);
                }
                Some(_) => return None,
            }
        }
        Some(values)
    }

    /// The binding digest of `properties` (C5's AAD member), `None` as [`Self::binding_values`].
    pub fn binding_digest(&self, properties: &Value) -> Option<BindingDigest> {
        self.binding_values(properties).map(|values| BindingDigest::of(&values))
    }

    /// Whether `after` changes a binding property of `before` (C7: a write that does without a
    /// new secret clears the secret). Compared normalized, so a respelling is no change.
    pub fn binding_changed(&self, before: &Value, after: &Value) -> bool {
        self.binding_values(before) != self.binding_values(after)
    }

    /// Every failing keyword of `properties` under the type's `propertiesSchema`, pointers below
    /// `properties`. A property is not secret, so a detail may name the rule.
    ///
    /// An `api-key` sent in a header (kn-dev spec p6/10 C6) also refuses a `name` on the header
    /// deny list ([`crate::headers`]) with `headerNotAllowed` at `/name`.
    pub fn validate_properties(&self, properties: &Value, backtrack_limit: usize) -> Vec<Violation> {
        let mut violations = json_schema::validate(&self.properties_schema, properties, backtrack_limit);
        if self.key == API_KEY
            && properties.get("in").and_then(Value::as_str) == Some("header")
            && let Some(name) = properties.get("name").and_then(Value::as_str)
            && crate::headers::header_denied(name)
        {
            violations.push(Violation {
                path: "/name".to_owned(),
                code: HEADER_NOT_ALLOWED,
                message: "is a header the platform sets itself".to_owned(),
            });
        }
        violations
    }

    /// Every refusal of `secret` under the type's `secretSchema`, plus its size against
    /// `max_bytes` (`vault.secret.max-bytes`, its RFC 8785 form), with static details only.
    pub fn validate_secret(&self, secret: &SecretValue, max_bytes: usize, backtrack_limit: usize) -> Vec<SecretError> {
        let value = secret.expose();
        let Value::Object(members) = value else {
            return vec![SecretError {
                pointer: String::new(),
                code: "type",
                detail: "must be an object",
            }];
        };
        let defined = self.secret_schema.get("properties").and_then(Value::as_object);
        let mut errors = Vec::new();
        // A member the type does not define is reported at the secret, never by its name: a
        // client may have put a secret in the name.
        if members
            .keys()
            .any(|name| !defined.is_some_and(|d| d.contains_key(name)))
        {
            errors.push(SecretError {
                pointer: String::new(),
                code: "additionalProperties",
                detail: "has a member this credential type's secret does not define",
            });
        }
        for violation in json_schema::validate(&self.secret_schema, value, backtrack_limit) {
            if violation.code == "additionalProperties" {
                continue;
            }
            let pointer = defined_pointer(&violation.path, defined);
            errors.push(SecretError {
                pointer,
                code: violation.code,
                detail: static_detail(violation.code),
            });
        }
        if errors.is_empty() && jcs(value).is_none_or(|text| text.len() > max_bytes) {
            errors.push(SecretError {
                pointer: String::new(),
                code: "maxBytes",
                detail: "is too large",
            });
        }
        errors
    }
}

/// The `api-key` type (kn-dev spec p6/10 C6).
pub const API_KEY: &str = "api-key";
/// `400`: an `api-key` header name on the deny list.
pub const HEADER_NOT_ALLOWED: &str = "headerNotAllowed";

/// The pointer of a violation, kept only when its first token is a member the schema defines.
fn defined_pointer(path: &str, defined: Option<&Map<String, Value>>) -> String {
    let token = path.trim_start_matches('/').split('/').next().unwrap_or_default();
    match defined {
        Some(defined) if !token.is_empty() && defined.contains_key(token) => format!("/{token}"),
        _ => String::new(),
    }
}

/// The detail of a refused secret member, by constraint: the same words for every value.
fn static_detail(code: &str) -> &'static str {
    match code {
        "required" => "is required",
        "type" | "nullable" => "has the wrong type",
        "minLength" => "is too short",
        "maxLength" => "is too long",
        "pattern" | "format" => "does not have the required form",
        "enum" => "is not an allowed value",
        _ => "is not valid",
    }
}

/// The catalog: every type by key, built once and never changed.
#[derive(Clone, Debug, Default)]
pub struct CredentialTypes {
    by_key: BTreeMap<String, CredentialType>,
}

impl CredentialTypes {
    /// The catalog of `records` (the `credential-types` records of every package, in apply
    /// order). Every problem of every record, one line each; a key twice is a problem.
    pub fn from_records<'a>(
        records: impl IntoIterator<Item = &'a Map<String, Value>>,
        backtrack_limit: usize,
    ) -> Result<Self, Vec<String>> {
        let mut by_key = BTreeMap::new();
        let mut problems = Vec::new();
        for record in records {
            match entry(record, backtrack_limit) {
                Ok(entry) => {
                    if by_key.contains_key(&entry.key) {
                        problems.push(format!("credential type {}: listed twice", entry.key));
                    } else {
                        by_key.insert(entry.key.clone(), entry);
                    }
                }
                Err(more) => {
                    let key = record.get("key").and_then(Value::as_str).unwrap_or_default();
                    problems.extend(more.into_iter().map(|p| format!("credential type {key}: {}", p.detail)));
                }
            }
        }
        if problems.is_empty() {
            Ok(Self { by_key })
        } else {
            Err(problems)
        }
    }

    /// The type `key` names.
    pub fn get(&self, key: &str) -> Option<&CredentialType> {
        self.by_key.get(key)
    }

    /// Every type, by key.
    pub fn iter(&self) -> impl Iterator<Item = &CredentialType> {
        self.by_key.values()
    }
}

/// One problem of a `credential-types` record against the entry contract: the JSON pointer of
/// the member at fault below the record (`/propertiesSchema/properties/since/format`) and what is
/// wrong. A schema value is not secret, so the detail may name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryProblem {
    /// The pointer below the record, made of RFC 6901 tokens.
    pub pointer: String,
    /// What is wrong, the part of the schema first (`propertiesSchema: member since: …`).
    pub detail: String,
}

/// The problems of one `credential-types` record against the entry contract (C1 and kn-protocol
/// `credential-type-schema.v1`), one line each, naming the key.
pub fn entry_problems(record: &Map<String, Value>, backtrack_limit: usize) -> Vec<String> {
    let key = record.get("key").and_then(Value::as_str).unwrap_or_default();
    entry_findings(record, backtrack_limit)
        .into_iter()
        .map(|p| format!("credential type {key}: {}", p.detail))
        .collect()
}

/// The problems of one `credential-types` record against the entry contract, each at its
/// pointer: what a write of the record (a package apply, a module install's plan) refuses, so a
/// type the catalog cannot read is never stored.
pub fn entry_findings(record: &Map<String, Value>, backtrack_limit: usize) -> Vec<EntryProblem> {
    entry(record, backtrack_limit).err().unwrap_or_default()
}

fn entry(record: &Map<String, Value>, backtrack_limit: usize) -> Result<CredentialType, Vec<EntryProblem>> {
    let key = record.get("key").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut problems = Vec::new();
    let mut problem = |pointer: &str, detail: String| {
        problems.push(EntryProblem {
            pointer: pointer.to_owned(),
            detail,
        });
    };
    let well_formed_key = !key.is_empty()
        && key.len() <= 100
        && key.starts_with(|c: char| c.is_ascii_lowercase())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !well_formed_key {
        problem("/key", "key must match ^[a-z][a-z0-9-]*$ (at most 100)".into());
    }
    let owner = record
        .get("owner")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let module = owner.strip_prefix("module:");
    let well_formed_owner = owner == "core"
        || module.is_some_and(|id| {
            id.starts_with(|c: char| c.is_ascii_lowercase())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if !well_formed_owner {
        problem("/owner", "owner must be core or module:<id>".into());
    }
    let mut scopes = BTreeSet::new();
    match record.get("scopes").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => {
            for item in items {
                match item.as_str().and_then(Scope::parse) {
                    Some(scope) if scopes.insert(scope) => {}
                    _ => problem("/scopes", "scopes holds tenant and platform at most once each".into()),
                }
            }
        }
        _ => problem("/scopes", "scopes must be a non-empty array".into()),
    }
    let properties_schema = record.get("propertiesSchema").cloned().unwrap_or(Value::Null);
    let secret_schema = record.get("secretSchema").cloned().unwrap_or(Value::Null);
    for (part, schema, name) in [
        (Part::Properties, &properties_schema, "propertiesSchema"),
        (Part::Secret, &secret_schema, "secretSchema"),
    ] {
        for (at, text) in schema_problems(schema, part, backtrack_limit) {
            problem(&format!("/{name}{at}"), format!("{name}: {text}"));
        }
    }
    let testable = match record.get("testable") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            problem("/testable", "testable must be a boolean".into());
            false
        }
    };
    if !problems.is_empty() {
        return Err(problems);
    }
    let bindings = binding_members(&properties_schema)
        .map(|(name, member)| Binding {
            name: name.clone(),
            normalization: Normalization::of_format(member.get("format").and_then(Value::as_str)),
        })
        .collect();
    Ok(CredentialType {
        key,
        owner,
        scopes,
        properties_schema,
        secret_schema,
        testable,
        bindings,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Properties,
    Secret,
}

fn binding_members(schema: &Value) -> impl Iterator<Item = (&String, &Value)> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, member)| member.get(BINDING) == Some(&Value::Bool(true)))
}

/// The binding property names of a record's `propertiesSchema` (C1's check compares them).
pub fn binding_set(record: &Map<String, Value>) -> BTreeSet<String> {
    record
        .get("propertiesSchema")
        .map(|schema| binding_members(schema).map(|(name, _)| name.clone()).collect())
        .unwrap_or_default()
}

/// C1: an installed entry's binding set never changes. `Some(problem)` when `incoming` (the
/// package's record) binds other properties than `installed` (the stored row): a different set
/// is a new key, so a catalog update never orphans a sealed secret.
pub fn binding_set_change(installed: &Map<String, Value>, incoming: &Map<String, Value>) -> Option<String> {
    let before = binding_set(installed);
    let after = binding_set(incoming);
    (before != after).then(|| {
        let list = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join(", ");
        format!(
            "the binding properties of an installed credential type never change ([{}] → [{}]); a different set is a new key",
            list(&before),
            list(&after)
        )
    })
}

/// An RFC 6901 token.
fn token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// A problem's pointer below the schema (`""` for the schema itself) and its text.
type Problem = (String, String);

fn schema_problems(schema: &Value, part: Part, backtrack_limit: usize) -> Vec<Problem> {
    let mut problems: Vec<Problem> = Vec::new();
    let mut problem = |at: &str, text: String| problems.push((at.to_owned(), text));
    let Some(object) = schema.as_object() else {
        problem("", "must be an object".into());
        return problems;
    };
    for keyword in object.keys() {
        if !["type", "additionalProperties", "required", "properties"].contains(&keyword.as_str()) {
            problem(
                &format!("/{}", token(keyword)),
                format!("keyword {keyword} is not allowed"),
            );
        }
    }
    if object.get("type") != Some(&Value::String("object".into())) {
        problem("/type", "type must be object".into());
    }
    if object.get("additionalProperties") != Some(&Value::Bool(false)) {
        problem("/additionalProperties", "additionalProperties must be false".into());
    }
    let Some(members) = object.get("properties").and_then(Value::as_object) else {
        problem("/properties", "properties must be an object".into());
        return problems;
    };
    if members.is_empty() || members.len() > MAX_MEMBERS {
        problem("/properties", format!("properties defines 1 to {MAX_MEMBERS} members"));
    }
    if let Some(required) = object.get("required") {
        let names: Option<Vec<&str>> = required.as_array().and_then(|a| a.iter().map(Value::as_str).collect());
        match names {
            Some(names) => {
                let unique: BTreeSet<&str> = names.iter().copied().collect();
                if unique.len() != names.len() || names.iter().any(|n| !members.contains_key(*n)) {
                    problem("/required", "required names each defined member at most once".into());
                }
            }
            None => problem("/required", "required must be an array of member names".into()),
        }
    }
    for (name, member) in members {
        let at = format!("/properties/{}", token(name));
        let well_formed = name.len() <= 64
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.bytes().all(|b| b.is_ascii_alphanumeric());
        if !well_formed {
            problem(
                &at,
                format!("member {name}: the name must match ^[a-z][A-Za-z0-9]{{0,63}}$"),
            );
        }
        for (below, text) in member_problems(member, part, backtrack_limit) {
            problem(&format!("{at}{below}"), format!("member {name}: {text}"));
        }
    }
    problems
}

/// The formats a member may use: the two a binding is normalized by (C7).
const MEMBER_FORMATS: [&str; 2] = ["uri", "hostname"];

fn member_problems(member: &Value, part: Part, backtrack_limit: usize) -> Vec<Problem> {
    let mut problems: Vec<Problem> = Vec::new();
    let mut problem = |at: &str, text: String| problems.push((at.to_owned(), text));
    let Some(object) = member.as_object() else {
        problem("", "must be an object".into());
        return problems;
    };
    for keyword in object.keys() {
        if !MEMBER_KEYWORDS.contains(&keyword.as_str()) {
            problem(
                &format!("/{}", token(keyword)),
                format!("keyword {keyword} is not allowed"),
            );
        }
    }
    if object.get("type") != Some(&Value::String("string".into())) {
        problem("/type", "type must be string".into());
    }
    if let Some(format) = object.get("format")
        && !format.as_str().is_some_and(|f| MEMBER_FORMATS.contains(&f))
    {
        problem(
            "/format",
            format!(
                "format {format} is not supported: a credential type's member uses {}",
                MEMBER_FORMATS.join(" or ")
            ),
        );
    }
    for flag in ["writeOnly", BINDING] {
        if object.get(flag).is_some_and(|v| v != &Value::Bool(true)) {
            problem(&format!("/{flag}"), format!("{flag} is only true"));
        }
    }
    match part {
        Part::Properties => {
            if object.contains_key("writeOnly") {
                problem(
                    "/writeOnly",
                    "a property is not writeOnly: a secret member belongs in secretSchema".into(),
                );
            }
        }
        Part::Secret => {
            if object.get("writeOnly") != Some(&Value::Bool(true)) {
                problem("/writeOnly", "a secret member is writeOnly".into());
            }
            if object.contains_key(BINDING) {
                problem(
                    &format!("/{BINDING}"),
                    format!("{BINDING} marks a property, never a secret member"),
                );
            }
            if object.contains_key("default") {
                problem("/default", "a secret member has no default".into());
            }
        }
    }
    // The JSON Schema rules themselves (lengths, the pattern compiles), as core-catalogs checks
    // them; `default`, `writeOnly` and the binding annotation are not validation keywords. The
    // format is checked above, so a refused one is named once.
    let rules: Map<String, Value> = object
        .iter()
        .filter(|(k, _)| !["default", "writeOnly"].contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let rules = Value::Object(rules);
    let checked: Map<String, Value> = rules
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() != "format")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for text in json_schema::check_schema(&Value::Object(checked), backtrack_limit) {
        problem("", text);
    }
    if let Some(default) = object.get("default")
        && !json_schema::validate(&rules, default, backtrack_limit).is_empty()
    {
        problem("/default", "default does not pass the member's own rules".into());
    }
    problems
}

#[cfg(test)]
mod tests;
