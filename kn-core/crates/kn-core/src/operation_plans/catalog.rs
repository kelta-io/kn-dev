//! The contract a plan is checked against (R9): kn-protocol's `generated/agent-tools.json`, embedded
//! at build time. A plan names an operation of it; its parameters and body are checked against the
//! operation's declared parameters and request schema, so a new plan-tier operation in the contract
//! needs no code here.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use core_catalogs::document_schema::{self, Resources};
use kn_service::operation_plan::DIGEST_MEMBER;
use serde::Deserialize;
use serde_json::{Map, Value};

/// The generated contract (kn-protocol `generated/agent-tools.json`), read in place.
pub(crate) const AGENT_TOOLS: &str = include_str!("../../../../../kn-protocol/generated/agent-tools.json");

/// The base URI the request schemas resolve against: every component lives under its `$defs`.
const BASE: &str = "urn:kn:agent-tools";

/// One operation of the contract.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Operation {
    pub(crate) operation_id: String,
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) tag: Tag,
    #[serde(default)]
    pub(crate) parameters: Vec<Parameter>,
    #[serde(default)]
    pub(crate) body: Option<Body>,
}

/// `x-kn-agent` as the contract lists it.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Tag {
    #[serde(default)]
    pub(crate) tier: Option<String>,
    #[serde(default)]
    pub(crate) gate: Option<Value>,
}

/// One declared parameter.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Parameter {
    pub(crate) name: String,
    #[serde(rename = "in")]
    pub(crate) location: String,
    #[serde(default)]
    pub(crate) required: bool,
    #[serde(default)]
    pub(crate) schema: Option<Value>,
}

/// The request body.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Body {
    #[serde(default)]
    pub(crate) required: bool,
    pub(crate) schema: Value,
}

#[derive(Deserialize)]
struct File {
    operations: Vec<Operation>,
    #[serde(default)]
    components: Map<String, Value>,
}

/// The parsed contract.
pub(crate) struct Catalog {
    operations: BTreeMap<String, Operation>,
    resources: Resources,
}

/// The contract, parsed once. A file that does not parse yields no operation (every plan is then
/// `OPERATION_NOT_PLANNABLE`), and `tests::the_contract_parses` fails the build.
pub(crate) static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    Catalog::parse(AGENT_TOOLS).unwrap_or_else(|| Catalog {
        operations: BTreeMap::new(),
        resources: Resources::default(),
    })
});

/// The records operations an agent may plan for a plan collection (R9).
pub(crate) const RECORD_OPERATIONS: [&str; 3] = ["createRecord", "patchRecord", "deleteRecord"];

/// `$ref` values rewritten to the root document's `$defs`; `$id` and `$schema` dropped, so a
/// component never changes the base its references resolve against.
fn rewrite(node: &Value, keys: &Map<String, Value>) -> Value {
    match node {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "$id" && key.as_str() != "$schema")
                .map(|(key, value)| {
                    let value = match (key.as_str(), value) {
                        ("$ref", Value::String(reference)) if keys.contains_key(reference) => {
                            Value::String(format!("#/$defs/{}", document_schema::escape(reference)))
                        }
                        ("enum" | "const" | "default" | "examples", other) => other.clone(),
                        (_, other) => rewrite(other, keys),
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| rewrite(item, keys)).collect()),
        other => other.clone(),
    }
}

impl Catalog {
    fn parse(text: &str) -> Option<Self> {
        let file: File = serde_json::from_str(text).ok()?;
        let defs: Map<String, Value> = file
            .components
            .iter()
            .map(|(key, schema)| (key.clone(), rewrite(schema, &file.components)))
            .collect();
        let root = serde_json::json!({ "$id": BASE, "$defs": defs });
        let operations = file
            .operations
            .into_iter()
            .map(|mut operation| {
                if let Some(body) = &mut operation.body {
                    body.schema = rewrite(&body.schema, &file.components);
                }
                for parameter in &mut operation.parameters {
                    if let Some(schema) = &parameter.schema {
                        parameter.schema = Some(rewrite(schema, &file.components));
                    }
                }
                (operation.operation_id.clone(), operation)
            })
            .collect();
        Some(Self {
            operations,
            resources: Resources::new([&root]),
        })
    }

    /// The operation `id`.
    pub(crate) fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.get(id)
    }

    /// How many operations the contract lists.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.operations.len()
    }

    /// The JSON pointers under `value` where `schema` fails (empty: valid).
    pub(crate) fn failures(&self, schema: &Value, value: &Value) -> Vec<String> {
        document_schema::validate(&self.resources, BASE, schema, value)
            .into_iter()
            .map(|failure| failure.path)
            .collect()
    }
}

/// Why an operation cannot be planned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotPlannable {
    /// No such operation in the contract.
    Unknown,
    /// Tagged otherwise than `plan` (a `never` operation included).
    Tier,
    /// A records operation whose `collection` names no plan collection.
    Collection,
}

/// The operation a plan of `id` with `parameters` carries out (R9): tier `plan` on any server, or a
/// records write of a system collection whose `agent.write` is `plan`.
pub(crate) fn plannable<'a>(
    catalog: &'a Catalog,
    id: &str,
    parameters: &Map<String, Value>,
) -> Result<&'a Operation, NotPlannable> {
    let operation = catalog.operation(id).ok_or(NotPlannable::Unknown)?;
    if RECORD_OPERATIONS.contains(&id) {
        let collection = parameters.get("collection").and_then(Value::as_str).unwrap_or("");
        return if core_authz::agent_tier::plan_collection(collection) {
            Ok(operation)
        } else {
            Err(NotPlannable::Collection)
        };
    }
    match operation.tag.tier.as_deref() {
        Some("plan") => Ok(operation),
        _ => Err(NotPlannable::Tier),
    }
}

/// The system permission an operation's `gate` names (`{system: NAME}`); `None` for `none` and for
/// a records gate, which [`super::gate`] decides from the collection.
pub(crate) fn gate_permission(operation: &Operation) -> Option<&str> {
    operation
        .tag
        .gate
        .as_ref()
        .and_then(|gate| gate.get("system"))
        .and_then(Value::as_str)
}

/// A parameter problem (R9): `400` at `/data/attributes/parameters/<name>`, or the tenant named as
/// a parameter (`422 CROSS_TENANT_PLAN`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ParameterProblem {
    /// Not a path or query parameter of the operation.
    Undeclared(String),
    /// A required path or query parameter without a value.
    Missing(String),
    /// A value its schema refuses.
    Invalid(String),
    /// `slug` or `tenantSlug`: the URL's tenant, never a parameter.
    Tenant(String),
}

/// The text a parameter value travels as.
pub(crate) fn parameter_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => kn_service::operation_plan::jcs(other),
    }
}

/// Checks `parameters` against `operation`'s declared path and query parameters, by name.
pub(crate) fn check_parameters(
    catalog: &Catalog,
    operation: &Operation,
    parameters: &Map<String, Value>,
) -> Result<(), ParameterProblem> {
    for (name, value) in parameters {
        if kn_service::operation_plan::TENANT_PARAMETERS.contains(&name.as_str()) {
            return Err(ParameterProblem::Tenant(name.clone()));
        }
        let Some(declared) = operation
            .parameters
            .iter()
            .find(|p| &p.name == name && (p.location == "path" || p.location == "query"))
        else {
            return Err(ParameterProblem::Undeclared(name.clone()));
        };
        if let Some(schema) = &declared.schema {
            // A request carries every parameter as text: the value or its text form may match.
            let text = Value::String(parameter_text(value));
            if !catalog.failures(schema, value).is_empty() && !catalog.failures(schema, &text).is_empty() {
                return Err(ParameterProblem::Invalid(name.clone()));
            }
        }
    }
    for declared in &operation.parameters {
        let is_tenant = kn_service::operation_plan::TENANT_PARAMETERS.contains(&declared.name.as_str());
        let carried = declared.location == "path" || (declared.location == "query" && declared.required);
        if carried && !is_tenant && !parameters.contains_key(&declared.name) {
            return Err(ParameterProblem::Missing(declared.name.clone()));
        }
    }
    Ok(())
}

/// A body problem: the JSON pointer under the body, or `None` for a body the operation takes none of
/// or requires and lacks.
pub(crate) fn check_body(catalog: &Catalog, operation: &Operation, body: &Value) -> Result<(), Option<String>> {
    match (&operation.body, body) {
        (None, Value::Null) => Ok(()),
        (None, _) => Err(None),
        (Some(declared), Value::Null) if declared.required => Err(None),
        (Some(_), Value::Null) => Ok(()),
        (Some(declared), body) => match catalog
            .failures(&declared.schema, &with_digest(&operation.operation_id, body))
            .into_iter()
            .next()
        {
            None => Ok(()),
            Some(pointer) => Err(Some(pointer)),
        },
    }
}

/// The operations whose digest only the person can plan (R11): the stored body leaves the digest
/// member out, and `kelta approve` plans the change as the person and sends that plan's digest.
const PLANNED_AT_APPROVAL: [&str; 1] = ["refreshSandbox"];

/// `body` as it is checked: a [`PLANNED_AT_APPROVAL`] operation's missing digest member is filled,
/// so the rest of the body is held to the operation's own schema.
fn with_digest<'a>(operation: &str, body: &'a Value) -> Cow<'a, Value> {
    let missing = PLANNED_AT_APPROVAL.contains(&operation)
        && body
            .pointer("/data/attributes")
            .and_then(Value::as_object)
            .is_some_and(|attributes| !attributes.contains_key(DIGEST_MEMBER));
    if !missing {
        return Cow::Borrowed(body);
    }
    let mut body = body.clone();
    if let Some(attributes) = body.pointer_mut("/data/attributes").and_then(Value::as_object_mut) {
        attributes.insert(DIGEST_MEMBER.to_owned(), Value::String("0".repeat(64)));
    }
    Cow::Owned(body)
}

/// The operations with a plan of their own (R11): their basis kind.
pub(crate) fn basis_kind(operation: &str) -> Option<&'static str> {
    match operation {
        "applyConfigTree" => Some("config"),
        "applyTenantModulePlan" => Some("tenant-module"),
        _ => None,
    }
}
