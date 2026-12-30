//! Manifest v2 (spec p4/01 C1–C7, Annex A): the schema, the cross-references and the rules of
//! the version's source, checked on the manifest's bytes alone.
//!
//! [`check`] runs, in order: JSON, the protocol version (`UNSUPPORTED_PROTOCOL_VERSION`), the `ui`
//! member (kn-dev spec p4/16 C1: [`UI_CODE_RETIRED`] at `/ui`, before the schema), kn-protocol's
//! `manifest.v2.schema.json` (one [`Problem::Invalid`] per violation, at its pointer, with the
//! keyword's constraint code), the cross-references (`unique`, `wasmComponentUnknown`,
//! `baseUrlRequired`, `baseUrl`'s form, spec p4/02 C15a's `permissions` keys: `unique`,
//! `apiAccessImplied`, and spec p4/07 C1's ports: the port and op patterns, `portNamespace`,
//! `portSelf`, and C19's job deadlines by runtime) and then [`Source`]'s rules (`TIER_NOT_ALLOWED`,
//! `RUNTIME_NOT_ALLOWED`, `MODULE_ID_RESERVED`). The schema is the contract: this module reads only
//! the members its rules need, so a later slice that amends the schema (p4/02 `permissions`, p4/11
//! the hook and validator fields) changes no code here.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde_json::Value;
use url::Url;

/// The protocol version this platform runs.
pub const PROTOCOL_VERSION: u64 = 2;

/// kn-protocol's `schemas/module/manifest.v2.schema.json`, vendored.
pub const SCHEMA: &str = include_str!("../../../schemas/module/manifest.v2.schema.json");

/// The id prefix only the platform's versions may use (C7).
pub const PLATFORM_PREFIX: &str = "kn-";

/// The module ids no source may use (kn-dev spec p4/08 C24): the component catalog's first-party
/// owner segments (`kn`, `core`, `shell`) and the tenant prefixes of the `ui-*` types (`tenant`,
/// `label`). A module's component keys and row names start with its id.
pub const CATALOG_OWNER_IDS: [&str; 5] = ["kn", "core", "shell", "tenant", "label"];

/// Whether `id` is one of [`CATALOG_OWNER_IDS`].
pub fn is_catalog_owner_id(id: &str) -> bool {
    CATALOG_OWNER_IDS.contains(&id)
}

/// The constraint code of a manifest's `ui` member (kn-dev spec p4/16 C1): module UI code is
/// retired.
pub const UI_CODE_RETIRED: &str = "uiCodeRetired";
/// The detail of [`UI_CODE_RETIRED`].
pub const UI_CODE_RETIRED_DETAIL: &str = "A module's UI is catalog views: ship ui-views, ui-routes, ui-slot-assignments and ui-messages in its package, with no UI code.";
/// The constraint code of an `http` capability without `baseUrl`.
pub const BASE_URL_REQUIRED: &str = "baseUrlRequired";
/// The constraint code of a `wasm.component` no `wasmComponents` entry declares.
pub const WASM_COMPONENT_UNKNOWN: &str = "wasmComponentUnknown";
/// The constraint code of a hook on `*` that declares `writes` (spec p4/11 → Capabilities).
pub const WRITES_ON_STAR: &str = "writesOnStar";
/// A calculator whose component is not of the world `kn:extension/calculation@1.0.0` (kn-dev spec
/// p10/06 R3).
pub const CALCULATOR_WORLD: &str = "calculatorWorld";
/// A pure action that is not a plain `http` action without a permission or async wait (kn-dev
/// spec p10/06 R2).
pub const PURE_ACTION: &str = "pureAction";
/// The calculation world (kn-dev spec p10/06 R3).
pub const CALCULATION_WORLD: &str = "kn:extension/calculation@1.0.0";
/// The constraint code of `API_ACCESS` in `permissions.system` (spec p4/02 C15a): every service
/// principal holds it, so it is never declared.
pub const API_ACCESS_IMPLIED: &str = "apiAccessImplied";
/// The permission every service principal holds (spec p4/02 C15a).
const API_ACCESS: &str = "API_ACCESS";
/// The constraint code of a provided port outside the module's namespace (kn-dev spec p4/07 C1):
/// a port's first segment is its provider's id.
pub const PORT_NAMESPACE: &str = "portNamespace";
/// The constraint code of a required port the module itself provides (kn-dev spec p4/07 C1).
pub const PORT_SELF: &str = "portSelf";
/// The constraint code of a direct action without `permission` (kn-dev spec p5/16 C1).
pub const DIRECT_NEEDS_PERMISSION: &str = "directNeedsPermission";
/// The constraint code of a direct action whose `permission` is not one of the module's own
/// (kn-dev spec p5/16 C1): outside its namespace, or not declared by its package.
pub const DIRECT_NEEDS_OWN_PERMISSION: &str = "directNeedsOwnPermission";
/// The constraint code of a direct action that declares `async` (kn-dev spec p5/16 C1).
pub const DIRECT_NOT_ASYNC: &str = "directNotAsync";
/// The constraint code of `quotas` declared by a source other than the operator's registration
/// (kn-dev spec p6/08 C16): a module quota is a platform limit.
pub const QUOTAS_NEED_REGISTRY: &str = "quotasNeedRegistry";
/// The most operations a provided port has (kn-dev spec p4/07 C1).
pub const MAX_PORT_OPERATIONS: usize = 50;
/// The bound of an `http` job's `timeoutMs` (kn-dev spec p4/07 C19).
pub const MAX_HTTP_JOB_TIMEOUT_MS: u64 = 120_000;
/// The bound of a `native` job's `timeoutMs` (kn-dev spec p4/07 C19).
pub const MAX_NATIVE_JOB_TIMEOUT_MS: u64 = 3_600_000;

/// Where a version comes from: what its manifest may declare (C7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The distribution's seed (`kn migrate`): any tier, `native` allowed.
    Seed,
    /// The platform operator's registration: `platform` or `tenant`, a `kn-` id allowed.
    Registered,
    /// A tenant admin's fetch: `tenant` only, no `kn-` id.
    Fetched,
}

/// A manifest's tier (C4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// The distribution's own modules.
    System,
    /// A platform module.
    Platform,
    /// A tenant-scoped module.
    Tenant,
}

impl Tier {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Platform => "platform",
            Self::Tenant => "tenant",
        }
    }

    /// The tier of `value`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "platform" => Some(Self::Platform),
            "tenant" => Some(Self::Tenant),
            _ => None,
        }
    }

    fn allowed(self, source: Source) -> bool {
        match source {
            Source::Seed => true,
            Source::Registered => self != Self::System,
            Source::Fetched => self == Self::Tenant,
        }
    }
}

/// A file the manifest pins: a path relative to the manifest's URL and its digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    /// The path, relative to the manifest's directory.
    pub path: String,
    /// Lower-case hex SHA-256.
    pub sha256: String,
}

/// A `wasmComponents[]` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WasmComponent {
    /// Its key, which a capability's `wasm.component` names.
    pub key: String,
    /// The pinned file.
    pub pin: Pin,
    /// `world`: the WIT world the code implements (spec p4/11).
    pub world: String,
    /// `type`: whether the bytes are a JavaScript bundle (`javascript`) or a component (the
    /// default). The host never guesses a kind from the bytes.
    pub javascript: bool,
}

/// A manifest that passed every check.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// `id`.
    pub id: String,
    /// `version`.
    pub version: String,
    /// `name`.
    pub name: String,
    /// `description`.
    pub description: Option<String>,
    /// `author`.
    pub author: Option<String>,
    /// `tier`.
    pub tier: Tier,
    /// `baseUrl`, normalized (C7): its WHATWG serialization without a trailing `/`.
    pub base_url: Option<String>,
    /// `package`.
    pub package: Pin,
    /// `wasmComponents`.
    pub wasm_components: Vec<WasmComponent>,
    /// The manifest as fetched, parsed.
    pub document: Value,
}

/// One refusal of a manifest; its pointer is into the manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// `422 INVALID_MANIFEST`: `constraint` at `pointer`.
    Invalid {
        /// The JSON pointer into the manifest.
        pointer: String,
        /// The constraint code (kn-protocol `errors.yaml` → constraints).
        constraint: &'static str,
        /// A static, value-free detail.
        detail: String,
    },
    /// `422 UNSUPPORTED_PROTOCOL_VERSION` at `/protocolVersion`.
    UnsupportedProtocol,
    /// `422 TIER_NOT_ALLOWED` at `/tier`.
    TierNotAllowed(Tier),
    /// `422 RUNTIME_NOT_ALLOWED` at the capability's `/runtime`.
    RuntimeNotAllowed {
        /// The capability's `runtime` member.
        pointer: String,
    },
    /// `422 MODULE_ID_RESERVED` at `/id`.
    IdReserved,
}

impl Problem {
    /// The error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid { .. } => "INVALID_MANIFEST",
            Self::UnsupportedProtocol => "UNSUPPORTED_PROTOCOL_VERSION",
            Self::TierNotAllowed(_) => "TIER_NOT_ALLOWED",
            Self::RuntimeNotAllowed { .. } => "RUNTIME_NOT_ALLOWED",
            Self::IdReserved => "MODULE_ID_RESERVED",
        }
    }

    /// The pointer into the manifest.
    pub fn pointer(&self) -> &str {
        match self {
            Self::Invalid { pointer, .. } | Self::RuntimeNotAllowed { pointer } => pointer,
            Self::UnsupportedProtocol => "/protocolVersion",
            Self::TierNotAllowed(_) => "/tier",
            Self::IdReserved => "/id",
        }
    }

    /// The detail: static, never a value of the manifest.
    pub fn detail(&self) -> String {
        match self {
            Self::Invalid { detail, .. } => detail.clone(),
            Self::UnsupportedProtocol => {
                format!("The manifest's protocolVersion is not {PROTOCOL_VERSION}, the version this platform runs")
            }
            Self::TierNotAllowed(tier) => format!("A module of tier {} cannot be added here", tier.as_str()),
            Self::RuntimeNotAllowed { .. } => "The native runtime is the platform's own code".to_owned(),
            Self::IdReserved => "This module id is reserved".to_owned(),
        }
    }

    fn invalid(pointer: impl Into<String>, constraint: &'static str, detail: impl Into<String>) -> Self {
        Self::Invalid {
            pointer: pointer.into(),
            constraint,
            detail: detail.into(),
        }
    }
}

/// The capability lists and the runtimes each allows (C3). Each entry is `(list, key member,
/// default runtime)`; a `None` default means `runtime` is required.
const CAPABILITIES: [(&str, &str, Option<&str>); 6] = [
    ("actions", "key", Some("http")),
    ("jobs", "key", Some("http")),
    ("subscriptions", "key", Some("http")),
    ("hooks", "key", None),
    ("validators", "key", None),
    ("calculators", "key", None),
];

fn validator() -> Result<&'static jsonschema::Validator, &'static str> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, String>> = OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let schema: Value = serde_json::from_str(SCHEMA).map_err(|e| e.to_string())?;
            jsonschema::draft202012::options()
                .build(&schema)
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|_| "the vendored manifest schema does not compile")
}

/// The constraint code of a schema keyword (kn-protocol `errors.yaml` → constraints).
fn constraint(kind: &jsonschema::error::ValidationErrorKind) -> &'static str {
    use jsonschema::error::ValidationErrorKind as K;
    match kind {
        K::Required { .. } => "required",
        K::AdditionalProperties { .. } | K::UnevaluatedProperties { .. } | K::FalseSchema => "additionalProperties",
        K::Pattern { .. } => "pattern",
        K::Enum { .. } | K::Constant { .. } => "enum",
        K::Maximum { .. } | K::ExclusiveMaximum { .. } => "maxValue",
        K::Minimum { .. } | K::ExclusiveMinimum { .. } => "minValue",
        K::MaxLength { .. } => "maxLength",
        K::MinLength { .. } => "minLength",
        K::MaxItems { .. } => "maxItems",
        K::MinItems { .. } => "minItems",
        K::UniqueItems => "uniqueItems",
        K::Format { .. } => "format",
        K::MultipleOf { .. } => "multipleOf",
        _ => "type",
    }
}

fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// The schema's violations of `document`, sorted by pointer, one per violation. An unexpected
/// member is reported at the member itself (Annex D: `unknown-field` at `/metadata`).
pub fn schema_problems(document: &Value) -> Vec<Problem> {
    let validator = match validator() {
        Ok(validator) => validator,
        Err(detail) => return vec![Problem::invalid("", "type", detail)],
    };
    let mut problems: Vec<Problem> = Vec::new();
    for error in validator.iter_errors(document) {
        let at = error.instance_path().to_string();
        let code = constraint(error.kind());
        match error.kind() {
            jsonschema::error::ValidationErrorKind::AdditionalProperties { unexpected } => {
                for name in unexpected {
                    problems.push(Problem::invalid(
                        format!("{at}/{}", escape(name)),
                        code,
                        "The manifest has a member the schema does not allow",
                    ));
                }
            }
            jsonschema::error::ValidationErrorKind::Required { .. } => {
                problems.push(Problem::invalid(at, code, "A required member is missing"));
            }
            _ => problems.push(Problem::invalid(at, code, "A value fails the manifest schema")),
        }
    }
    problems.sort_by(|a, b| a.pointer().cmp(b.pointer()));
    problems.dedup();
    problems
}

fn text(document: &Value, name: &str) -> Option<String> {
    document.get(name).and_then(Value::as_str).map(str::to_owned)
}

fn pin(value: Option<&Value>) -> Option<Pin> {
    let value = value?;
    Some(Pin {
        path: value.get("path")?.as_str()?.to_owned(),
        sha256: value.get("sha256")?.as_str()?.to_owned(),
    })
}

/// `baseUrl` normalized (C7), or `None` when it is no `https` URL without userinfo, query or
/// fragment.
pub fn normalize_base_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none_or(str::is_empty)
    {
        return None;
    }
    let mut serialized = url.to_string();
    while serialized.ends_with('/') {
        serialized.pop();
    }
    Some(serialized)
}

/// A capability entry's runtime: its `runtime`, or the list's default.
fn runtime<'a>(entry: &'a Value, default: Option<&'a str>) -> Option<&'a str> {
    entry.get("runtime").and_then(Value::as_str).or(default)
}

/// Each capability entry with its pointer, its runtime and whether it has a `runtime` member.
fn capabilities(document: &Value) -> Vec<(String, Option<&str>, bool, &Value)> {
    let mut entries = Vec::new();
    for (list, _, default) in CAPABILITIES {
        for (i, entry) in document
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            entries.push((
                format!("/{list}/{i}"),
                runtime(entry, default),
                entry.get("runtime").is_some(),
                entry,
            ));
        }
    }
    for (p, port) in document
        .get("provides")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (o, operation) in port
            .get("operations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            entries.push((
                format!("/provides/{p}/operations/{o}"),
                runtime(operation, Some("http")),
                operation.get("runtime").is_some(),
                operation,
            ));
        }
    }
    entries
}

/// Whether every capability of `document` (actions, jobs, subscriptions, hooks, validators and
/// provided operations) runs `native`: a manifest with none counts (kn-dev spec p5/17 C20).
pub fn all_native(document: &Value) -> bool {
    capabilities(document)
        .iter()
        .all(|(_, runtime, _, _)| *runtime == Some("native"))
}

/// The second occurrence of a key in `list` (by `member`), at its pointer.
fn duplicates(document: &Value, list: &str, member: &str, problems: &mut Vec<Problem>) {
    let mut seen = BTreeSet::new();
    for (i, entry) in document
        .get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(key) = entry.get(member).and_then(Value::as_str)
            && !seen.insert(key)
        {
            problems.push(Problem::invalid(
                format!("/{list}/{i}/{member}"),
                "unique",
                "Another entry of this list has the same key",
            ));
        }
    }
}

/// The `permissions` keys (spec p4/02 C15a): no `API_ACCESS` in `system`, one `objects` entry per
/// collection and one `fields` entry per field of a collection. The same keys hold in
/// `permissions.delegated` (kn-dev spec p5/01 C2), at its own pointers.
fn permission_problems(document: &Value, problems: &mut Vec<Problem>) {
    let Some(permissions) = document.get("permissions") else {
        return;
    };
    grant_set_problems(permissions, "/permissions", problems);
    if let Some(delegated) = permissions.get("delegated") {
        grant_set_problems(delegated, "/permissions/delegated", problems);
    }
}

/// [`permission_problems`] of one grant set at `base`.
fn grant_set_problems(permissions: &Value, base: &str, problems: &mut Vec<Problem>) {
    let list = |name: &str| {
        permissions
            .get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
    };
    for (i, name) in list("system") {
        if name.as_str() == Some(API_ACCESS) {
            problems.push(Problem::invalid(
                format!("{base}/system/{i}"),
                API_ACCESS_IMPLIED,
                "API_ACCESS is always granted and is never listed",
            ));
        }
    }
    let mut collections = BTreeSet::new();
    for (i, grant) in list("objects") {
        if let Some(collection) = grant.get("collection").and_then(Value::as_str)
            && !collections.insert(collection)
        {
            problems.push(Problem::invalid(
                format!("{base}/objects/{i}/collection"),
                "unique",
                "Another objects entry names this collection",
            ));
        }
    }
    let mut fields = BTreeSet::new();
    for (i, grant) in list("fields") {
        let key = (
            grant.get("collection").and_then(Value::as_str),
            grant.get("field").and_then(Value::as_str),
        );
        if let (Some(_), Some(_)) = key
            && !fields.insert(key)
        {
            problems.push(Problem::invalid(
                format!("{base}/fields/{i}/field"),
                "unique",
                "Another fields entry names this field",
            ));
        }
    }
}

/// `^[a-z][a-z0-9-]*$`: one segment of a port name.
fn is_segment(segment: &str) -> bool {
    let mut chars = segment.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A port name (kn-dev spec p4/07 C1): `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, at least two
/// segments.
pub fn is_port_name(name: &str) -> bool {
    let segments: Vec<&str> = name.split('.').collect();
    segments.len() >= 2 && segments.iter().all(|s| is_segment(s))
}

/// A port operation (kn-dev spec p4/07 C1): `^[a-z][a-z0-9-]{0,62}$`.
pub fn is_port_op(op: &str) -> bool {
    op.len() <= 63 && is_segment(op)
}

/// The namespace of a port: its first segment, the id of the one module that may provide it
/// (kn-dev spec p4/07 C1, C4).
pub fn port_namespace(port: &str) -> &str {
    port.split('.').next().unwrap_or(port)
}

/// Kn-dev spec p4/07 C1: the port and op patterns, at most [`MAX_PORT_OPERATIONS`] operations, a
/// provided port in the module's own namespace (`portNamespace`, no exception: the seed's too),
/// and no required port the module provides (`portSelf`). `unique` and `baseUrlRequired` are the
/// lists' and the capabilities' own checks.
fn port_problems(document: &Value, problems: &mut Vec<Problem>) {
    let id = document.get("id").and_then(Value::as_str).unwrap_or_default();
    let mut provided = BTreeSet::new();
    for (p, entry) in document
        .get("provides")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(port) = entry.get("port").and_then(Value::as_str) {
            provided.insert(port);
            if !is_port_name(port) {
                problems.push(Problem::invalid(
                    format!("/provides/{p}/port"),
                    "pattern",
                    "A port is named <module id>.<name>",
                ));
            } else if port_namespace(port) != id {
                problems.push(Problem::invalid(
                    format!("/provides/{p}/port"),
                    PORT_NAMESPACE,
                    "A module provides only ports named after its own id",
                ));
            }
        }
        let operations = entry.get("operations").and_then(Value::as_array);
        if operations.is_some_and(|o| o.len() > MAX_PORT_OPERATIONS) {
            problems.push(Problem::invalid(
                format!("/provides/{p}/operations"),
                "maxItems",
                format!("A port has at most {MAX_PORT_OPERATIONS} operations"),
            ));
        }
        for (o, operation) in operations.into_iter().flatten().enumerate() {
            if let Some(op) = operation.get("op").and_then(Value::as_str)
                && !is_port_op(op)
            {
                problems.push(Problem::invalid(
                    format!("/provides/{p}/operations/{o}/op"),
                    "pattern",
                    "An operation is a lower-case name of at most 63 characters",
                ));
            }
        }
    }
    for (r, entry) in document
        .get("requires")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let Some(port) = entry.get("port").and_then(Value::as_str) else {
            continue;
        };
        if !is_port_name(port) {
            problems.push(Problem::invalid(
                format!("/requires/{r}/port"),
                "pattern",
                "A port is named <module id>.<name>",
            ));
        } else if provided.contains(port) {
            problems.push(Problem::invalid(
                format!("/requires/{r}/port"),
                PORT_SELF,
                "A module does not require a port it provides",
            ));
        }
    }
}

/// Kn-dev spec p4/07 C19: a job's `timeoutMs` is 1–120000 for `http` and 1–3600000 for
/// `native`, whatever bound the schema states.
fn job_timeout_problems(document: &Value, problems: &mut Vec<Problem>) {
    for (j, job) in document
        .get("jobs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let Some(timeout) = job.get("timeoutMs").and_then(Value::as_u64) else {
            continue;
        };
        let bound = if runtime(job, Some("http")) == Some("native") {
            MAX_NATIVE_JOB_TIMEOUT_MS
        } else {
            MAX_HTTP_JOB_TIMEOUT_MS
        };
        if timeout > bound {
            problems.push(Problem::invalid(
                format!("/jobs/{j}/timeoutMs"),
                "maxValue",
                format!("This job's timeoutMs is at most {bound}"),
            ));
        }
    }
}

/// The direct actions of `document` (kn-dev spec p5/16 C1): `(index, entry)` of each action
/// whose `direct` is `true`.
pub fn direct_actions(document: &Value) -> impl Iterator<Item = (usize, &Value)> {
    document
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, action)| action.get("direct").and_then(Value::as_bool) == Some(true))
}

/// Kn-dev spec p5/16 C1, on the manifest alone: a direct action declares `permission`, in the
/// module's own namespace, and is not `async`. That the package declares the permission is
/// [`direct_package_problems`]'s, at fetch and seed.
/// Kn-dev spec p10/06 R2: a `pure` action is called outside any flow, so it is an `http` action
/// that holds no permission, is not direct and never waits for a task.
fn pure_problems(document: &Value, problems: &mut Vec<Problem>) {
    let actions = document.get("actions").and_then(Value::as_array).into_iter().flatten();
    for (i, action) in actions.enumerate() {
        if action.get("pure").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let plain = action.get("runtime").and_then(Value::as_str).unwrap_or("http") == "http"
            && action.get("permission").is_none()
            && action.get("async").is_none()
            && action.get("direct").and_then(Value::as_bool) != Some(true);
        if !plain {
            problems.push(Problem::invalid(
                format!("/actions/{i}/pure"),
                PURE_ACTION,
                "A pure action is an http action with no permission, no async wait and no direct call",
            ));
        }
    }
}

fn direct_problems(document: &Value, problems: &mut Vec<Problem>) {
    let prefix = crate::plan::permission_prefix(document.get("id").and_then(Value::as_str).unwrap_or_default());
    for (i, action) in direct_actions(document) {
        let pointer = format!("/actions/{i}/direct");
        match action.get("permission").and_then(Value::as_str) {
            None => problems.push(Problem::invalid(
                pointer.clone(),
                DIRECT_NEEDS_PERMISSION,
                "A direct action declares the permission a caller needs",
            )),
            Some(permission) if !(permission.starts_with(&prefix) && permission.len() > prefix.len()) => {
                problems.push(Problem::invalid(
                    pointer.clone(),
                    DIRECT_NEEDS_OWN_PERMISSION,
                    "A direct action's permission is one of the module's own",
                ));
            }
            Some(_) => {}
        }
        if action.get("async").is_some() {
            problems.push(Problem::invalid(
                pointer,
                DIRECT_NOT_ASYNC,
                "A direct action is not async",
            ));
        }
    }
}

/// Kn-dev spec p5/16 C1, with the package: a direct action's `permission` is one the module's
/// own package declares (`declared`, the names of its `records/permissions.json`). Run at fetch
/// and seed, after the package's own checks.
pub fn direct_package_problems(document: &Value, declared: &BTreeSet<String>) -> Vec<Problem> {
    direct_actions(document)
        .filter(|(_, action)| {
            action
                .get("permission")
                .and_then(Value::as_str)
                .is_some_and(|permission| !declared.contains(permission))
        })
        .map(|(i, _)| {
            Problem::invalid(
                format!("/actions/{i}/direct"),
                DIRECT_NEEDS_OWN_PERMISSION,
                "A direct action's permission is one its package declares",
            )
        })
        .collect()
}

/// The cross-references of a schema-valid manifest (C7): unique keys per list, a `wasm.component`
/// that a `wasmComponents` entry declares, `baseUrl` for an `http` capability, `baseUrl`'s form,
/// and the `permissions` keys (spec p4/02 C15a).
pub fn reference_problems(document: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (list, member, _) in CAPABILITIES {
        duplicates(document, list, member, &mut problems);
    }
    permission_problems(document, &mut problems);
    duplicates(document, "wasmComponents", "key", &mut problems);
    duplicates(document, "credentials", "key", &mut problems);
    duplicates(document, "quotas", "key", &mut problems);
    duplicates(document, "provides", "port", &mut problems);
    duplicates(document, "requires", "port", &mut problems);
    port_problems(document, &mut problems);
    job_timeout_problems(document, &mut problems);
    direct_problems(document, &mut problems);
    pure_problems(document, &mut problems);
    for (p, port) in document
        .get("provides")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut seen = BTreeSet::new();
        for (o, operation) in port
            .get("operations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(op) = operation.get("op").and_then(Value::as_str)
                && !seen.insert(op)
            {
                problems.push(Problem::invalid(
                    format!("/provides/{p}/operations/{o}/op"),
                    "unique",
                    "Another operation of this port has the same op",
                ));
            }
        }
    }
    let components: BTreeSet<&str> = document
        .get("wasmComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("key").and_then(Value::as_str))
        .collect();
    let worlds: std::collections::BTreeMap<&str, &str> = document
        .get("wasmComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c.get("key")?.as_str()?, c.get("world")?.as_str()?)))
        .collect();
    // Kn-dev spec p10/06 R3: a calculator runs a component of the calculation world, and no
    // other capability may run one (its imports are `log` only).
    for (pointer, _, _, entry) in capabilities(document) {
        let Some(component) = entry.pointer("/wasm/component").and_then(Value::as_str) else {
            continue;
        };
        let Some(world) = worlds.get(component) else { continue };
        if pointer.starts_with("/calculators/") != (*world == CALCULATION_WORLD) {
            problems.push(Problem::invalid(
                format!("{pointer}/wasm/component"),
                CALCULATOR_WORLD,
                "Only a calculator runs a component of the world kn:extension/calculation@1.0.0, and a calculator runs no other",
            ));
        }
    }
    let base_url = document.get("baseUrl").and_then(Value::as_str);
    if let Some(raw) = base_url
        && normalize_base_url(raw).is_none()
    {
        problems.push(Problem::invalid(
            "/baseUrl",
            "format",
            "baseUrl must be an https URL without userinfo, query or fragment",
        ));
    }
    for (pointer, runtime, explicit, entry) in capabilities(document) {
        if let Some(component) = entry.pointer("/wasm/component").and_then(Value::as_str)
            && !components.contains(component)
        {
            problems.push(Problem::invalid(
                format!("{pointer}/wasm/component"),
                WASM_COMPONENT_UNKNOWN,
                "No wasmComponents entry has this key",
            ));
        }
        if runtime == Some("http") && base_url.is_none() {
            let at = if explicit {
                format!("{pointer}/runtime")
            } else {
                pointer
            };
            problems.push(Problem::invalid(
                at,
                BASE_URL_REQUIRED,
                "An http capability needs the manifest's baseUrl",
            ));
        }
    }
    // Spec p4/11 → Capabilities: a field a hook sets is a field of every collection it lists, so
    // a hook on `*` sets none.
    for (i, hook) in document
        .get("hooks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let on_star = hook
            .get("collections")
            .and_then(Value::as_array)
            .is_some_and(|c| c.iter().any(|name| name == "*"));
        let writes = hook
            .get("writes")
            .and_then(Value::as_array)
            .is_some_and(|w| !w.is_empty());
        if on_star && writes {
            problems.push(Problem::invalid(
                format!("/hooks/{i}/writes"),
                WRITES_ON_STAR,
                "A hook on every collection cannot declare writes",
            ));
        }
    }
    problems.sort_by(|a, b| a.pointer().cmp(b.pointer()));
    problems
}

/// The rules of `source` (C7) on a manifest that passed the schema and its references.
pub fn source_problems(document: &Value, source: Source) -> Vec<Problem> {
    let mut problems = Vec::new();
    let tier = text(document, "tier")
        .as_deref()
        .and_then(Tier::parse)
        .unwrap_or(Tier::Tenant);
    if !tier.allowed(source) {
        problems.push(Problem::TierNotAllowed(tier));
    }
    if source != Source::Seed {
        for (pointer, runtime, _, _) in capabilities(document) {
            if runtime == Some("native") {
                problems.push(Problem::RuntimeNotAllowed {
                    pointer: format!("{pointer}/runtime"),
                });
            }
        }
        // Kn-dev spec p6/04 C6: core's record-access check is a distribution module's alone.
        if document.get("recordAccess").and_then(Value::as_bool) == Some(true) {
            problems.push(Problem::RuntimeNotAllowed {
                pointer: "/recordAccess".to_owned(),
            });
        }
    }
    // P6/15 B4: only the native Files platform distribution may claim this capability.
    // A public route declaration or an external module cannot gain Guest media authority.
    if document.get("publicMedia").and_then(Value::as_bool) == Some(true)
        && (source != Source::Seed
            || document.get("id").and_then(Value::as_str) != Some("kn-files")
            || tier != Tier::Platform
            || document.get("baseUrl").is_some()
            || !all_native(document))
    {
        problems.push(Problem::RuntimeNotAllowed {
            pointer: "/publicMedia".to_owned(),
        });
    }
    // Kn-dev spec p6/08 C16: only the operator's registration adds a platform limit; a
    // distribution module ships its quota definitions as package platform content.
    if source != Source::Registered
        && document
            .get("quotas")
            .and_then(Value::as_array)
            .is_some_and(|quotas| !quotas.is_empty())
    {
        problems.push(Problem::invalid(
            "/quotas",
            QUOTAS_NEED_REGISTRY,
            "Only the platform operator's registration declares module quotas",
        ));
    }
    let id = text(document, "id");
    let id = id.as_deref();
    if (source == Source::Fetched && id.is_some_and(|id| id.starts_with(PLATFORM_PREFIX)))
        || id.is_some_and(is_catalog_owner_id)
    {
        problems.push(Problem::IdReserved);
    }
    problems
}

/// Checks a fetched manifest's bytes for `source` (see the module docs). Every problem of the
/// first failing stage is listed.
pub fn check(bytes: &[u8], source: Source) -> Result<Manifest, Vec<Problem>> {
    let document: Value =
        serde_json::from_slice(bytes).map_err(|_| vec![Problem::invalid("", "type", "The manifest is not JSON")])?;
    if !document.is_object() {
        return Err(vec![Problem::invalid("", "type", "The manifest is not a JSON object")]);
    }
    if let Some(version) = document.get("protocolVersion").and_then(Value::as_u64)
        && version != PROTOCOL_VERSION
    {
        return Err(vec![Problem::UnsupportedProtocol]);
    }
    // Kn-dev spec p4/16 C1: a module's UI is catalog views. The member is refused before the
    // schema runs, with one error that says what to ship instead.
    if document.get("ui").is_some() {
        return Err(vec![Problem::invalid("/ui", UI_CODE_RETIRED, UI_CODE_RETIRED_DETAIL)]);
    }
    let problems = schema_problems(&document);
    if !problems.is_empty() {
        return Err(problems);
    }
    let problems = reference_problems(&document);
    if !problems.is_empty() {
        return Err(problems);
    }
    let problems = source_problems(&document, source);
    if !problems.is_empty() {
        return Err(problems);
    }
    typed(document)
}

/// The typed manifest of a document that passed every check.
fn typed(document: Value) -> Result<Manifest, Vec<Problem>> {
    let missing = || vec![Problem::invalid("", "required", "A required member is missing")];
    let package = pin(document.get("package")).ok_or_else(missing)?;
    let wasm_components = document
        .get("wasmComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(WasmComponent {
                key: entry.get("key")?.as_str()?.to_owned(),
                pin: pin(Some(entry))?,
                world: entry.get("world")?.as_str()?.to_owned(),
                javascript: entry.get("type").and_then(Value::as_str) == Some("javascript"),
            })
        })
        .collect();
    Ok(Manifest {
        id: text(&document, "id").ok_or_else(missing)?,
        version: text(&document, "version").ok_or_else(missing)?,
        name: text(&document, "name").ok_or_else(missing)?,
        description: text(&document, "description"),
        author: text(&document, "author"),
        tier: text(&document, "tier")
            .as_deref()
            .and_then(Tier::parse)
            .unwrap_or(Tier::Tenant),
        base_url: text(&document, "baseUrl").as_deref().and_then(normalize_base_url),
        package,
        wasm_components,
        document,
    })
}

#[cfg(test)]
mod tests;
