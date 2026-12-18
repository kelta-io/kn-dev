//! The rules of `apis` (kn-dev spec p6/10 C1, C3, C5, Annex A, Annex B): the outside HTTP APIs a
//! tenant's flows call, and the `flow-tools` rows derived from their operations. A security path
//! (`.github/security-paths.yaml`).
//!
//! The hook `api-rules`:
//!
//! - **normalizes** `baseUrl` to its WHATWG serialization without a default port or trailing
//!   slashes (spec p3/05 C7's normalization, so it compares with a credential's binding).
//! - **validates**: `baseUrl` is an absolute `https` URL without userinfo, query or fragment
//!   (`format`) whose `host:port` is an approved host (`egressHostNotApproved`); `operations`
//!   against `api-operations.v1`, at most `apis.max-operations` (`maxItems`), unique keys
//!   (`unique`), each operation's path template (`pathNotAllowed`, `pathParameterMismatch`),
//!   declared headers against the deny list and the API key credential's own header
//!   (`headerNotAllowed`), its kept response headers (lower case, no `set-cookie`), a body only
//!   with `POST`, `PUT` and `PATCH` (`bodyNotAllowed`), and every `timeoutSeconds` at most
//!   `apis.call.max-timeout-seconds` (`maximum`). A credential that is missing, of another tenant
//!   or of another type is the reference guard's `400 reference` (the field's `credentialTypes`);
//!   one that exists must be bound to this `baseUrl` (`credentialBindingMismatch`).
//! - **derives** (an effect): one `flow-tools` row per operation, key `api.<name>.<operation>`
//!   ([`derived_tool`], vectors `schemas/flows/api-tool-io-vectors.json`), written as the platform
//!   writer `API_TOOLS` through the pipeline in the same transaction, so each row gets its version
//!   and its `ConfigChanged` through the outbox (rule 3). The rows of a removed operation are
//!   deleted in the same write; a flow that names one makes that delete, and so the item's write,
//!   `409 IN_USE`. The item's delete takes its rows with it (the rows' `api` reference cascades).
//!   A derived row is the platform's ([`OwnershipCheck`]): in no tree and no bundle.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actor::PlatformWriter;
use crate::error::{FieldError, WriteError};
use crate::graph::NodeId;
use crate::hooks::{
    EffectHook, HookContext, HooksBuilder, NormalizeHook, OwnershipCheck, Rows, StoredRead, Trigger, ValidatorHook,
};
use crate::pipeline::Request;
use crate::store::{Record, Tx, on_conn};
use kn_outbox::PendingReceipt;

/// The collection.
pub const COLLECTION: &str = "apis";

/// The hook name in the binding snapshot.
pub const NAME: &str = "api-rules";

/// The `$id` of the `operations` schema.
pub const OPERATIONS_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/flows/api-operations.v1.schema.json";

/// The `flow-tools` kind of a derived row.
pub const TOOL_KIND: &str = "api-operation";
/// The key prefix of every derived row, and of no other.
pub const TOOL_PREFIX: &str = "api.";
/// The derived row's member naming its item.
pub const TOOL_API: &str = "api";
/// The derived row's member naming its operation.
pub const TOOL_OPERATION: &str = "operation";
/// The designer's group of api tools.
pub const TOOL_CATEGORY: &str = "api";

/// `400`: the base URL's `host:port` is not an approved host.
pub const EGRESS_HOST_NOT_APPROVED: &str = "egressHostNotApproved";
/// `400`: the credential is bound to another base URL.
pub const CREDENTIAL_BINDING_MISMATCH: &str = "credentialBindingMismatch";
/// `400`: a declared header is on the deny list or is the credential's own.
pub const HEADER_NOT_ALLOWED: &str = "headerNotAllowed";
/// `403`: a derived row written by anyone but its item.
pub const DERIVED_ROW: &str = "derivedRow";
/// `400`: a path template with a dot, empty or encoded-separator segment.
pub const PATH_NOT_ALLOWED: &str = "pathNotAllowed";
/// `400`: the template's placeholders and `parameters.path` differ.
pub const PATH_PARAMETER_MISMATCH: &str = "pathParameterMismatch";
/// `400`: a body on a method that sends none.
pub const BODY_NOT_ALLOWED: &str = "bodyNotAllowed";

/// The setting bounding an item's operations.
pub const MAX_OPERATIONS: &str = "apis.max-operations";
/// The setting bounding every timeout (C8).
pub const MAX_TIMEOUT: &str = "apis.call.max-timeout-seconds";
/// [`MAX_OPERATIONS`]' seeded default.
pub const DEFAULT_MAX_OPERATIONS: u64 = 100;
/// [`MAX_TIMEOUT`]'s seeded default.
pub const DEFAULT_MAX_TIMEOUT: u64 = 120;

/// The credential types an API may name (C6).
pub const CREDENTIAL_TYPES: [&str; 4] = [
    "api-key",
    "basic-auth",
    "bearer-token",
    core_vault::capabilities::OAUTH2_TYPE,
];

/// C11's error names, the derived row's `errors`, in this order.
pub const ERRORS: [&str; 10] = [
    "Api.ClientError",
    "Api.RateLimited",
    "Api.ServerError",
    "Api.UnexpectedStatus",
    "Api.Unreachable",
    "Api.DestinationBlocked",
    "Api.CredentialUnavailable",
    "Api.ResponseTooLarge",
    "Api.InvalidResponse",
    "Api.BudgetExceeded",
];

/// C5's deny list, core-vault's: the credentials' header names check it too.
pub use core_vault::headers::{DENIED_HEADER_PREFIXES, DENIED_HEADERS, header_denied};

/// Whether `name` is an RFC 9110 token.
pub fn token_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b))
}

/// `text` as a stored base URL: an absolute `https` URL with a host and without userinfo, query or
/// fragment, written with `https://` and its host, as its WHATWG serialization without a default
/// port and without trailing slashes. `None` when it is not one.
pub fn normalize_base_url(text: &str) -> Option<String> {
    if text.contains(['?', '#', '\\', '@']) || text.chars().any(char::is_control) {
        return None;
    }
    let rest = text.strip_prefix("https://")?;
    if rest.starts_with('/') {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    let fits = url.scheme() == "https"
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    fits.then(|| url.as_str().trim_end_matches('/').to_owned())
}

/// The `host` and `port` (443 when unset) of normalized base URL `base`.
pub fn host_port(base: &str) -> Option<(String, u16)> {
    let url = url::Url::parse(base).ok()?;
    Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
}

/// The tool key of operation `operation` of API `api`.
pub fn tool_key(api: &str, operation: &str) -> String {
    format!("{TOOL_PREFIX}{api}.{operation}")
}

/// The placeholders of path template `path`, in order, or why the template is refused
/// (`pathNotAllowed`): it starts with `/` and holds no `?` or `#`; a literal part of a segment is
/// not `.` or `..` in any encoding, holds no `%2f`, `%5c` or `\`, and no segment is empty (`/`
/// alone is the base URL itself); each `{name}` matches `^[A-Za-z_][A-Za-z0-9_]{0,62}$` and occurs
/// once, and braces pair.
pub fn placeholders(path: &str) -> Result<Vec<String>, String> {
    if !path.starts_with('/') || path.contains(['?', '#', '\\']) {
        return Err("A path starts with / and holds no ?, # or \\".to_owned());
    }
    if path == "/" {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = Vec::new();
    for segment in path[1..].split('/') {
        if segment.is_empty() {
            return Err("A path has no empty segment".to_owned());
        }
        let mut literal = String::new();
        let mut rest = segment;
        while let Some(open) = rest.find('{') {
            literal.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let close = after.find('}').ok_or("A path's { closes with }")?;
            let name = &after[..close];
            let name_ok = name.len() <= 63
                && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !name_ok {
                return Err(format!("'{{{name}}}' is not a placeholder name"));
            }
            if names.iter().any(|n| n == name) {
                return Err(format!("The placeholder {{{name}}} occurs more than once"));
            }
            names.push(name.to_owned());
            literal.push('\u{0}');
            rest = &after[close + 1..];
        }
        literal.push_str(rest);
        if literal.contains('}') {
            return Err("A path's } follows a {".to_owned());
        }
        let lower = literal.to_ascii_lowercase();
        if lower.contains("%2f") || lower.contains("%5c") {
            return Err("A path segment holds no encoded / or \\".to_owned());
        }
        // A literal segment that decodes to `.` or `..`, however its dots are written.
        if !lower.contains('\u{0}') {
            let decoded = lower.replace("%2e", ".");
            if decoded == "." || decoded == ".." {
                return Err("A path has no . or .. segment".to_owned());
            }
        }
    }
    Ok(names)
}

/// Whether an operation's calls are idempotent (C9): `GET`, `HEAD`, `PUT` and `DELETE`; `POST`
/// and `PATCH` only with `idempotencyKey: true`.
pub fn idempotent(operation: &Value) -> bool {
    match operation.get("method").and_then(Value::as_str) {
        Some("GET" | "HEAD" | "PUT" | "DELETE") => true,
        Some("POST" | "PATCH") => operation.get("idempotencyKey") == Some(&Value::Bool(true)),
        _ => false,
    }
}

/// C11's default retry of an idempotent row.
pub fn default_retry() -> Value {
    json!([{
        "errorEquals": ["Api.ServerError", "Api.RateLimited", "Api.Unreachable", "States.Timeout"],
        "maxRetries": 2,
        "intervalSeconds": 2,
        "backoffRate": 2
    }])
}

/// `schema` with `additionalProperties: false` (Annex B), and whether it requires a member.
fn closed(schema: &Value) -> (Value, bool) {
    let mut schema = schema.clone();
    if let Some(map) = schema.as_object_mut() {
        map.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    let requires = schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|r| !r.is_empty());
    (schema, requires)
}

/// The `flow-tools` row (item form) derived from `operation` of API `api` (C3, Annex B;
/// `schemas/flows/api-tool-io.v1.schema.json` states the rules, its vectors pin them).
pub fn derived_tool(api: &str, operation: &Value) -> Record {
    let key = operation.get("key").and_then(Value::as_str).unwrap_or_default();
    let mut properties = Map::new();
    let mut required: Vec<String> = Vec::new();
    let parameters = operation.get("parameters");
    for part in ["path", "query", "headers"] {
        if let Some(schema) = parameters.and_then(|p| p.get(part)).filter(|v| !v.is_null()) {
            let (schema, requires) = closed(schema);
            properties.insert(part.to_owned(), schema);
            if requires {
                required.push(part.to_owned());
            }
        }
    }
    if let Some(body) = operation.get("body").filter(|v| !v.is_null()) {
        properties.insert("body".to_owned(), body.clone());
        required.push("body".to_owned());
    }
    required.sort();
    let mut input = Map::from_iter([
        ("type".to_owned(), json!("object")),
        ("additionalProperties".to_owned(), Value::Bool(false)),
        ("properties".to_owned(), Value::Object(properties)),
    ]);
    if !required.is_empty() {
        input.insert("required".to_owned(), json!(required));
    }
    let body = operation
        .pointer("/response/schema")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let output = json!({
        "type": "object",
        "required": ["status", "headers", "body"],
        "properties": {
            "status": {"type": "integer"},
            "headers": {"type": "object", "additionalProperties": {"type": "string"}},
            "body": body
        }
    });
    let idempotent = idempotent(operation);
    let mut row = Map::from_iter([
        ("key".to_owned(), json!(tool_key(api, key))),
        ("kind".to_owned(), json!(TOOL_KIND)),
        ("owner".to_owned(), json!(crate::flows::CORE_OWNER)),
        ("category".to_owned(), json!(TOOL_CATEGORY)),
        (
            "displayName".to_owned(),
            operation.get("displayName").cloned().unwrap_or_else(|| json!(key)),
        ),
        (TOOL_API.to_owned(), json!(api)),
        (TOOL_OPERATION.to_owned(), json!(key)),
        ("inputSchema".to_owned(), Value::Object(input)),
        ("outputSchema".to_owned(), output),
        ("errors".to_owned(), json!(ERRORS)),
        ("idempotent".to_owned(), Value::Bool(idempotent)),
    ]);
    if let Some(description) = operation.get("description").filter(|v| !v.is_null()) {
        row.insert("description".to_owned(), description.clone());
    }
    match operation.get("retry").filter(|v| !v.is_null()) {
        Some(retry) => {
            row.insert("retry".to_owned(), retry.clone());
        }
        None if idempotent => {
            row.insert("retry".to_owned(), default_retry());
        }
        None => {}
    }
    row
}

/// The rows derived from every operation of `operations`, by key.
pub fn derived_tools(api: &str, operations: &Value) -> BTreeMap<String, Record> {
    operations
        .as_array()
        .into_iter()
        .flatten()
        .filter(|op| op.get("key").and_then(Value::as_str).is_some())
        .map(|op| {
            let row = derived_tool(api, op);
            let key = row.get("key").and_then(Value::as_str).unwrap_or_default().to_owned();
            (key, row)
        })
        .collect()
}

/// The limits an item is checked against, from the tenant's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `apis.max-operations`.
    pub max_operations: u64,
    /// `apis.call.max-timeout-seconds`.
    pub max_timeout_seconds: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_operations: DEFAULT_MAX_OPERATIONS,
            max_timeout_seconds: DEFAULT_MAX_TIMEOUT,
        }
    }
}

fn timeout_problem(at: &str, value: Option<&Value>, max: u64) -> Option<FieldError> {
    let seconds = value?.as_u64()?;
    (seconds > max).then(|| {
        FieldError::new(
            at,
            "maximum",
            format!("A timeout is at most {max} seconds (apis.call.max-timeout-seconds)"),
        )
    })
}

/// The problems of one operation at `at` (`operations/<i>`), past its schema; `credential_header`
/// is the API key credential's header `name`, when the API names one that goes in a header.
pub fn operation_problems(
    at: &str,
    operation: &Value,
    limits: Limits,
    credential_header: Option<&str>,
) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let method = operation.get("method").and_then(Value::as_str).unwrap_or_default();
    if let Some(path) = operation.get("path").and_then(Value::as_str) {
        match placeholders(path) {
            Err(why) => errors.push(FieldError::new(&format!("{at}/path"), PATH_NOT_ALLOWED, why)),
            Ok(names) => {
                let declared = operation.pointer("/parameters/path");
                let properties: BTreeSet<&str> = declared
                    .and_then(|p| p.get("properties"))
                    .and_then(Value::as_object)
                    .map(|p| p.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                let required: BTreeSet<&str> = declared
                    .and_then(|p| p.get("required"))
                    .and_then(Value::as_array)
                    .map(|r| r.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let named: BTreeSet<&str> = names.iter().map(String::as_str).collect();
                if named != properties || named != required {
                    errors.push(FieldError::new(
                        &format!("{at}/parameters/path"),
                        PATH_PARAMETER_MISMATCH,
                        "parameters.path declares exactly the template's placeholders, each required",
                    ));
                }
            }
        }
    }
    let headers = operation
        .pointer("/parameters/headers/properties")
        .and_then(Value::as_object);
    for name in headers.into_iter().flat_map(Map::keys) {
        let own = credential_header.is_some_and(|h| h.eq_ignore_ascii_case(name));
        if header_denied(name) || own || !token_ok(name) {
            errors.push(FieldError::new(
                &format!("{at}/parameters/headers/properties/{}", pointer_token(name)),
                HEADER_NOT_ALLOWED,
                format!("The header '{name}' cannot be set by a call"),
            ));
        }
    }
    let kept = operation.pointer("/response/headers").and_then(Value::as_array);
    for (j, name) in kept.into_iter().flatten().enumerate() {
        let fits = name
            .as_str()
            .is_some_and(|n| token_ok(n) && n == n.to_ascii_lowercase() && n != "set-cookie");
        if !fits {
            errors.push(FieldError::new(
                &format!("{at}/response/headers/{j}"),
                HEADER_NOT_ALLOWED,
                "A kept response header is a lower-case name other than set-cookie",
            ));
        }
    }
    let body = operation.get("body").is_some_and(|b| !b.is_null());
    if body && !matches!(method, "POST" | "PUT" | "PATCH") {
        errors.push(FieldError::new(
            &format!("{at}/body"),
            BODY_NOT_ALLOWED,
            format!("A {method} call sends no body"),
        ));
    }
    errors.extend(timeout_problem(
        &format!("{at}/timeoutSeconds"),
        operation.get("timeoutSeconds"),
        limits.max_timeout_seconds,
    ));
    errors
}

/// The field problems of `record` (the merged row) that read nothing stored, under `limits`.
pub fn problems(record: &Record, limits: Limits, credential_header: Option<&str>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if let Some(base) = record.get("baseUrl").and_then(Value::as_str)
        && normalize_base_url(base).is_none()
    {
        errors.push(FieldError::new(
            "baseUrl",
            "format",
            "The base URL is an https URL with a host and no userinfo, query or fragment",
        ));
    }
    errors.extend(timeout_problem(
        "timeoutSeconds",
        record.get("timeoutSeconds"),
        limits.max_timeout_seconds,
    ));
    let Some(operations) = record.get("operations").filter(|v| !v.is_null()) else {
        return errors;
    };
    let shape = crate::theme::shape("operations", OPERATIONS_SCHEMA_ID, operations);
    if !shape.is_empty() {
        errors.extend(shape);
        return errors;
    }
    let list = operations.as_array().map(Vec::as_slice).unwrap_or_default();
    if u64::try_from(list.len()).unwrap_or(u64::MAX) > limits.max_operations {
        errors.push(FieldError::new(
            "operations",
            "maxItems",
            format!(
                "An API has at most {} operations (apis.max-operations)",
                limits.max_operations
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    for (i, operation) in list.iter().enumerate() {
        let at = format!("operations/{i}");
        if let Some(key) = operation.get("key").and_then(Value::as_str)
            && !seen.insert(key)
        {
            errors.push(FieldError::new(
                &format!("{at}/key"),
                "unique",
                format!("The key '{key}' is used twice"),
            ));
        }
        errors.extend(operation_problems(&at, operation, limits, credential_header));
    }
    errors
}

/// A JSON pointer token (RFC 6901): `~` and `/` escaped.
fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// A tenant credential as an API checks it: its type and properties.
struct Credential {
    kind: String,
    properties: Value,
}

async fn credential(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Credential>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let name = name.to_owned();
    let found: Option<(String, Option<Value>)> = on_conn!(tx, |conn| {
        sqlx::query_as("SELECT credential_type, properties FROM credential WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(&name)
            .fetch_optional(conn)
            .await?
    });
    Ok(found.map(|(kind, properties)| Credential {
        kind,
        properties: properties.unwrap_or(Value::Null),
    }))
}

/// Whether the tenant approved `host` on `port`.
async fn approved(tx: &mut Tx<'_, '_>, host: &str, port: u16) -> Result<bool, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(false);
    };
    let host = host.to_owned();
    let found: Option<i32> = on_conn!(tx, |conn| {
        sqlx::query_scalar("SELECT 1 FROM egress_host WHERE tenant_id = $1 AND host = $2 AND port = $3")
            .bind(tenant.as_uuid())
            .bind(&host)
            .bind(i32::from(port))
            .fetch_optional(conn)
            .await?
    });
    Ok(found.is_some())
}

/// The derived rows of API `api` stored now: key to id.
async fn stored_tools(tx: &mut Tx<'_, '_>, api: &str) -> Result<BTreeMap<String, Uuid>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(BTreeMap::new());
    };
    let api = api.to_owned();
    let rows: Vec<(String, Uuid)> = on_conn!(tx, |conn| {
        sqlx::query_as("SELECT key, id FROM flow_tool WHERE tenant_id = $1 AND kind = $2 AND api = $3")
            .bind(tenant.as_uuid())
            .bind(TOOL_KIND)
            .bind(&api)
            .fetch_all(conn)
            .await?
    });
    Ok(rows.into_iter().collect())
}

/// The `apis` normalizer, validator, derivation effect and ownership check.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `apis` and the ownership of the derived `flow-tools` rows.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let rules = Arc::new(Self(settings.clone()));
        builder
            .normalize(COLLECTION, NAME, rules.clone())
            .validator(COLLECTION, NAME, rules.clone())
            .effect(COLLECTION, NAME, rules)
            .ownership(crate::flows::FLOW_TOOLS, NAME, Arc::new(DerivedTools))
    }

    async fn limits(&self, tx: &Tx<'_, '_>) -> Result<Limits, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("an API is written in a tenant transaction".into()))?;
        let view = self
            .0
            .tenant(tenant)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let seeded = Limits::default();
        Ok(Limits {
            max_operations: view.u64_or(MAX_OPERATIONS, seeded.max_operations),
            max_timeout_seconds: view.u64_or(MAX_TIMEOUT, seeded.max_timeout_seconds),
        })
    }
}

impl NormalizeHook for Rules {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if let Some(base) = body.get("baseUrl").and_then(Value::as_str)
            && let Some(normalized) = normalize_base_url(base)
        {
            body.insert("baseUrl".to_owned(), Value::String(normalized));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let limits = self.limits(tx).await?;
            // A credential that is missing or of another type is the reference guard's.
            let named = match after.get("credential").and_then(Value::as_str) {
                Some(name) => credential(tx, name)
                    .await?
                    .filter(|c| CREDENTIAL_TYPES.contains(&c.kind.as_str())),
                None => None,
            };
            let header = named.as_ref().and_then(|c| {
                let header = c.kind == "api-key"
                    && c.properties.get("in").and_then(Value::as_str).unwrap_or("header") == "header";
                header
                    .then(|| c.properties.get("name").and_then(Value::as_str))
                    .flatten()
            });
            let mut errors = problems(after, limits, header);
            let base = after
                .get("baseUrl")
                .and_then(Value::as_str)
                .and_then(normalize_base_url);
            if let Some(base) = &base {
                if let Some((host, port)) = host_port(base)
                    && !approved(tx, &host, port).await?
                {
                    errors.push(FieldError::new(
                        "baseUrl",
                        EGRESS_HOST_NOT_APPROVED,
                        format!("{host}:{port} is not an approved host"),
                    ));
                }
                if let Some(credential) = &named {
                    let binding = if credential.kind == core_vault::capabilities::OAUTH2_TYPE {
                        "apiBaseUrl"
                    } else {
                        "baseUrl"
                    };
                    let bound = credential
                        .properties
                        .get(binding)
                        .and_then(Value::as_str)
                        .and_then(normalize_base_url);
                    if bound.as_deref() != Some(base.as_str()) {
                        errors.push(FieldError::new(
                            "credential",
                            CREDENTIAL_BINDING_MISMATCH,
                            "The credential is bound to another base URL",
                        ));
                    }
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row.
        StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTION,
            &["baseUrl", "credential", "timeoutSeconds", "operations"],
        )
    }
}

impl EffectHook for Rules {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let api = stored
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| WriteError::Internal("an API without a name".into()))?;
            let wanted = derived_tools(api, stored.get("operations").unwrap_or(&Value::Null));
            let mut have = stored_tools(tx, api).await?;
            let tools = context
                .registry
                .get(crate::flows::FLOW_TOOLS)
                .ok_or_else(|| WriteError::Internal("no flow-tools collection".into()))?;
            let request = Request::platform(PlatformWriter::API_TOOLS, context.correlation_id, context.client);
            // In a config apply, the derived rows' `api` reference resolves through the apply's key
            // map (spec p2/31 R33), which learns of this item only after its step: tell it now.
            let apply = context.pipeline.apply();
            if let Some(apply) = apply {
                let id = stored
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .ok_or_else(|| WriteError::Internal("an API without an id".into()))?;
                apply.stored(NodeId::new(COLLECTION, api), id);
            }
            let mut pending = Vec::new();
            // Removed operations first: a flow that names one refuses the whole write (`IN_USE`).
            let removed: Vec<(String, Uuid)> = have
                .iter()
                .filter(|(key, _)| !wanted.contains_key(*key))
                .map(|(k, id)| (k.clone(), *id))
                .collect();
            for (key, id) in removed {
                have.remove(&key);
                let written = context.pipeline.delete(tx, &request, tools, id, true).await?;
                if let Some(apply) = apply {
                    apply.removed(crate::flows::FLOW_TOOLS, id);
                }
                pending.extend(written.pending);
            }
            for (key, mut row) in wanted {
                let written = match have.get(&key) {
                    Some(id) => {
                        // Immutable members stay as stored; every other member is the item's.
                        row.remove("key");
                        row.remove("kind");
                        for member in ["description", "retry"] {
                            row.entry(member.to_owned()).or_insert(Value::Null);
                        }
                        context.pipeline.update(tx, &request, tools, *id, row).await?
                    }
                    None => context.pipeline.create(tx, &request, tools, row).await?,
                };
                if let (Some(apply), Some(id)) = (apply, written.record.get("id").and_then(Value::as_str))
                    && let Ok(id) = Uuid::parse_str(id)
                {
                    apply.stored(NodeId::new(crate::flows::FLOW_TOOLS, &key), id);
                }
                pending.extend(written.pending);
            }
            Ok(pending)
        }
        .boxed()
    }
}

/// A derived row is the platform's (spec p2/08 → Tree membership): recomputed from its item, so
/// in no tree and no bundle.
#[derive(Debug, Default)]
pub struct DerivedTools;

impl OwnershipCheck for DerivedTools {
    fn platform_owned(&self, record: &Record, _rows: &dyn Rows) -> bool {
        crate::flows::is_derived(record.get("kind").and_then(Value::as_str))
    }
}

#[cfg(test)]
mod tests;
