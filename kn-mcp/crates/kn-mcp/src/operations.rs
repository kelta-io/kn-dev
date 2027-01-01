//! The operation tools (kn-dev spec p8/05 C1–C9, as p8/06 R7 and R17 amend them): one MCP tool for
//! each operation of kn-protocol's `generated/agent-tools.json` that is tagged with a toolset, is
//! tier `read` or `write`, is served under `/{tenantSlug}/api/`, below the slug of kn-identity's
//! issuer base (never `/{slug}/modules/`), or is a `GET` read of a module this install's manifest
//! consents to in `permissions.delegated.moduleRoutes` (`/{tenantSlug}/modules/<id>`, p8/05 C9: the
//! platform admits only the consented `delegatedCallers` routes), and that no hand-written tool
//! claims ([`CLAIMS`]); and one draft
//! tool, `draft_<name>`, for each `plan`-tier operation in a toolset, whose call is always
//! `POST /api/operation-plans` (p8/06 R9): it stores a plan the person carries out with
//! `kelta approve`, and changes nothing else.
//!
//! The file is embedded through the link `crates/kn-mcp/agent` (kn-protocol `generated/`) and
//! parsed once per process: each tool's name is the snake_case `operationId`, its input schema is
//! built from the operation's parameters and JSON:API body, each shared definition once under
//! `$defs` ([`crate::describe`]), and its hints come from the tier, the method and the tag's
//! `destructive`. Per request the catalog keeps the tools whose `gate` the caller's meet
//! (`/api/me/permissions`) holds, in the install's enabled toolsets, up to `max-operation-tools`.
//! A call is one request as the caller; the platform decides it, and its answer is the result.
//!
//! Two checks are compiled in and hold whatever the tags say (C8): a `plan`-tier operation is never
//! called directly (its draft tool sends only the plan), and an operation in a security area (kn-protocol
//! `schemas/agent/security-areas.json`, through the link `crates/kn-mcp/agent-schemas`) is never a
//! direct-call tool unless it is tier `read`.
//!
//! A module route whose success is not JSON (a file's bytes) answers one embedded `resource` item:
//! `blob` base64, `mimeType` the answer's `Content-Type` exactly, `uri`
//! `kn://operations/<operationId>/<path parameters>` (a label: `resources/read` of it is `-32002`),
//! and `structuredContent` `{mediaType, bytes}`; its bytes are bounded at
//! `floor(max-result-bytes × 3 / 4)` (p8/05 C5).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use base64::Engine as _;
use http::Method;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::describe::{self, Bundler, Checked, Contract, Definition};
use crate::metrics::Metrics;
use crate::platform::{Api, ApiCall, Base};
use crate::results::Over;
use crate::schema_deref::Components;
use crate::servers::Address;
use crate::tools::{ToolResult, filter_pairs, invalid, platform_error, sized};

/// kn-protocol `generated/agent-tools.json`.
pub const AGENT_TOOLS: &str = include_str!("../agent/agent-tools.json");
/// kn-protocol `schemas/agent/security-areas.json` (spec p8/04 R11).
pub const SECURITY_AREAS: &str = include_str!("../agent-schemas/security-areas.json");
/// kn-protocol `schemas/agent/toolsets.json` (C7).
pub const TOOLSETS: &str = include_str!("../agent-schemas/toolsets.json");
/// kn-mcp's own manifest (kn-protocol `modules/kn-mcp/kn-module.json`): its
/// `permissions.delegated.moduleRoutes` names the modules whose routes it may read (p8/05 C9).
pub const MANIFEST: &str = include_str!("../module/kn-module.json");
/// The prefix of a module route's server (p8/05 C9): `/{tenantSlug}/modules/<id>`.
pub const MODULE_SERVER_PREFIX: &str = "/{tenantSlug}/modules/";
/// The prefix of a blob's `uri` (p8/05 C5): a label, never a resource kn-mcp serves.
pub const BLOB_URI_PREFIX: &str = "kn://operations/";

/// The default of the module setting `max-operation-tools` (C7), per address: it cuts no list
/// (kn-dev spec p8/41 R30).
pub const DEFAULT_MAX_OPERATION_TOOLS: usize = 200;
/// The most characters of a tool's title (C2).
pub const MAX_TITLE_CHARS: usize = 200;
/// The tenant's server (C1): operations under its `/api/**` are generated.
pub const TENANT_SERVER: &str = "/{tenantSlug}";
/// kn-identity's issuer base (spec p8/06 R18): operations below its `/{slug}/` are generated,
/// never one under `/{slug}/modules/`.
pub const ISSUER_SERVER: &str = "{issuer}";
/// The prefix of a draft tool's name (spec p8/06 R17).
pub const DRAFT_PREFIX: &str = "draft_";
/// How every draft tool's description starts (spec p8/06 R17).
pub const DRAFT_LEAD: &str =
    "Drafts this change for your person to approve: nothing changes until they do.";
/// What every direct write's description ends with (kn-dev spec p8/41 R13).
pub const WRITE_LINE: &str = "Changes data as you.";
/// The error code of a plan-tier operation refused to an agent (spec p8/06 R8).
pub const OPERATION_NEEDS_APPROVAL: &str = "OPERATION_NEEDS_APPROVAL";
/// The two operations whose plan carries the digest of an existing plan, its `basis` (spec p8/06
/// R11): the operation, the basis kind and the body member that holds the digest.
pub const BASES: &[(&str, &str, &str)] = &[
    ("applyConfigTree", "config", "planDigest"),
    ("applyTenantModulePlan", "tenant-module", "planDigest"),
];
/// The operations whose digest only the person can plan (spec p8/06 R11): the operation and the
/// body member. The draft takes no digest: `kelta approve` plans the change as the person and
/// sends that plan's.
const PLANNED_AT_APPROVAL: &[(&str, &str)] = &[("refreshSandbox", "planDigest")];
/// The JSON:API media type.
pub const JSON_API: &str = "application/vnd.api+json";

/// What a blob over its bound says (C5).
const BLOB_HINT: &str =
    "The file is larger than this install's max-result-bytes allows; open it in the app instead.";

/// The modules whose routes this install's manifest consents to read
/// (`permissions.delegated.moduleRoutes[].module`, p8/05 C9).
pub static CONSENTED_MODULES: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(MANIFEST)
        .ok()
        .and_then(|manifest| {
            manifest
                .pointer("/permissions/delegated/moduleRoutes")
                .and_then(Value::as_array)
                .map(|grants| {
                    grants
                        .iter()
                        .filter_map(|grant| grant.get("module").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
        })
        .unwrap_or_default()
});

/// A module id: `^[a-z][a-z0-9-]{1,62}$` (kn-protocol `manifest.v2`).
fn is_module_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && (2..=63).contains(&id.len())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The bytes a blob may have so that its base64 stays within `max_bytes` (C5).
pub fn blob_bound(max_bytes: usize) -> usize {
    max_bytes / 4 * 3 + (max_bytes % 4) * 3 / 4
}

/// Every hand-written tool and the operations it serves (C6). A claimed operation gets no
/// operation tool: the hand-written one adds an enum from the catalog read, a wait, a pairing
/// check, the plan digest or one tool per action. The module-action tools (`<module>.<key>`,
/// spec p5/16 C17) claim the three module-action operations, so no generic action call can bypass
/// `max-action-tools`. `describe_flow` claims the launchable-flows reads (kn-dev spec p8/19 R24;
/// with `run_flow` they serve them). `seed_records` claims nothing: it composes record calls.
pub const CLAIMS: &[(&str, &[&str])] = &[
    ("list_collections", &["listCollectionDefinitions"]),
    ("describe_collection", &["getCollectionDefinition"]),
    ("list_records", &["listRecords"]),
    ("get_record", &["getRecord"]),
    ("create_record", &["createRecord"]),
    ("update_record", &["patchRecord"]),
    ("delete_record", &["deleteRecord"]),
    ("list_config_types", &["listConfigTypes"]),
    ("describe_config_type", &["getConfigType"]),
    ("list_config_items", &["listConfigItems"]),
    ("get_config_item", &["listConfigItems"]),
    ("describe_view_components", &["listConfigItems"]),
    ("plan_config", &["planConfigTree"]),
    ("apply_config", &["applyConfigTree"]),
    ("export_config", &["exportConfigTree"]),
    (
        "describe_flow",
        &["listLaunchableFlows", "getLaunchableFlow"],
    ),
    ("run_flow", &["createFlowRun"]),
    ("get_flow_run", &["getFlowRun", "listFlowRunSteps"]),
    ("list_flow_runs", &["listFlowRuns"]),
    ("submit_for_approval", &["createApprovalRequest"]),
    (
        "list_approvals",
        &["listApprovalRequests", "listApprovalAssignments"],
    ),
    ("search", &["search"]),
    // Kn-dev spec p8/10 R20: the offered views and a record page, never relayable.
    ("show_view", &["listAgentViews", "getAgentView"]),
    ("show_record", &["getAgentRecordPage"]),
    // Kn-dev spec p11/03 R2: a collection's source card, never relayable.
    (
        crate::reports::DESCRIBE_REPORT_FORMAT,
        &[crate::reports::SOURCE],
    ),
    // Kn-dev spec p11/03 R6: a saved report's page, or the page of a definition that checks.
    (crate::reports::SHOW_REPORT, &["getRecord", "checkReport"]),
    (
        crate::automation::MODULE_ACTION,
        &[
            "listModuleActions",
            "getModuleAction",
            "createModuleActionCall",
        ],
    ),
];

/// Attributes of an operation's body that no assistant sends, so its tool does not name them: kn-dev
/// spec p11/03 R30, a report's summary is for the page, and core refuses a delegated caller's; kn-dev
/// spec p11/07 R5, nothing is kept or reused for an assistant.
const NOT_FOR_AGENTS: &[(&str, &[&str])] = &[(crate::reports::RUN, &["summary", "maxAgeSeconds"])];

/// Whether a hand-written tool serves `operation_id` (C6).
pub fn claimed(operation_id: &str) -> bool {
    CLAIMS
        .iter()
        .any(|(_, operations)| operations.contains(&operation_id))
}

/// An operation's tier (spec p8/04 R2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Reads only.
    Read,
    /// Changes data, done directly as the caller.
    Write,
    /// Drafted by the agent and applied by a person's approval (never called directly, C8; its
    /// draft tool stores an operation plan, spec p8/06 R17).
    Plan,
}

/// A record action of a collection gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `canRead`.
    Read,
    /// `canCreate`.
    Create,
    /// `canEdit`.
    Edit,
    /// `canDelete`.
    Delete,
}

impl Action {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "read" => Self::Read,
            "create" => Self::Create,
            "edit" => Self::Edit,
            "delete" => Self::Delete,
            _ => return None,
        })
    }

    fn key(self) -> &'static str {
        match self {
            Self::Read => "canRead",
            Self::Create => "canCreate",
            Self::Edit => "canEdit",
            Self::Delete => "canDelete",
        }
    }

    fn held(self, actions: crate::catalog::Actions) -> bool {
        match self {
            Self::Read => actions.read,
            Self::Create => actions.create,
            Self::Edit => actions.edit,
            Self::Delete => actions.delete,
        }
    }
}

/// The collection a collection gate names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateCollection {
    /// A collection by name.
    Named(String),
    /// `{collection}`: the operation's own `{collection}` path parameter (an enum per caller).
    PathParameter,
}

/// The permission a caller's meet must hold for the tool to be listed (C4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    /// A system permission.
    pub system: Option<String>,
    /// A record action on a collection.
    pub collection: Option<(GateCollection, Action)>,
}

impl Gate {
    fn of(tag: &Value) -> Option<Self> {
        match tag {
            Value::String(none) if none == "none" => Some(Self::default()),
            Value::Object(members) => {
                let system = members
                    .get("system")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let collection = match (members.get("collection"), members.get("action")) {
                    (None, None) => None,
                    (Some(Value::String(name)), Some(Value::String(action))) => Some((
                        if name == "{collection}" {
                            GateCollection::PathParameter
                        } else {
                            GateCollection::Named(name.clone())
                        },
                        Action::of(action)?,
                    )),
                    _ => return None,
                };
                (system.is_some() || collection.is_some()).then_some(Self { system, collection })
            }
            _ => None,
        }
    }
}

/// The JSON:API families an operation admits (spec p2/40), as tool arguments (C3).
#[derive(Clone, Debug, Default, PartialEq)]
struct Families {
    /// `filter`: the listed `filter[…]` names; open when one is templated.
    filter: Option<FilterFamily>,
    sort: bool,
    fields: Option<FieldsFamily>,
    include: bool,
    /// The `page[…]` members, by name (`number`, `size`, `after`).
    page: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum FilterFamily {
    /// `filter[{field}]` or `filter[{field}][{op}]`: spec p5/14 C12's open object.
    Open,
    /// Listed names: each `[field]` or `[field][op]`, with its schema and whether it is required.
    Listed(Vec<(Vec<String>, Value, bool)>),
}

#[derive(Clone, Debug, PartialEq)]
enum FieldsFamily {
    /// `fields[{type}]` of an operation with a `{collection}` path parameter: an array, sent as
    /// `fields[<collection>]` (spec p5/14 C12's member).
    Collection,
    /// `fields[{type}]` elsewhere: `{type: [field, …]}`.
    ByType,
    /// One literal `fields[<type>]`.
    Literal(String),
}

/// One relationship of a JSON:API body.
#[derive(Clone, Debug, PartialEq)]
struct Relationship {
    name: String,
    /// The linkage's `type` (the schema's `const`).
    target: Option<String>,
    many: bool,
}

/// A JSON:API request body (C3).
#[derive(Clone, Debug, PartialEq)]
struct Body {
    /// `data.type`'s `const`; `None` when the type is an argument.
    type_const: Option<String>,
    /// `data.id` is part of the body: the path's `id`.
    id: bool,
    relationships: Vec<Relationship>,
    /// The whole body schema: a built body is checked against it, which checks every combinator
    /// the published arguments leave out.
    contract: Arc<Contract>,
}

/// A path or plain query parameter.
#[derive(Clone, Debug, PartialEq)]
struct Parameter {
    name: String,
    path: bool,
}

/// One tagged operation of `agent-tools.json`, ready to list and call.
#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    /// The tool's name: the snake_case `operationId` (C2).
    pub name: String,
    /// The draft tool's name, `draft_<name>` (spec p8/06 R17).
    pub draft_name: String,
    /// The `operationId`.
    pub operation_id: String,
    /// The tag's `toolset` (C7).
    pub toolset: Option<String>,
    /// The tag's tier.
    pub tier: Tier,
    /// The tag's `gate` (C4).
    pub gate: Gate,
    /// The tag's `destructive`.
    pub destructive: Option<bool>,
    /// The operation's server (`/{tenantSlug}`, a module route's, `{issuer}`).
    pub server: String,
    /// The method.
    pub method: Method,
    /// The path template.
    pub path: String,
    /// The OpenAPI file it is in.
    pub file: String,
    /// The module of a module route (`/{tenantSlug}/modules/<id>`, p8/05 C9).
    pub module: Option<String>,
    /// Its success is not JSON:API (a file's bytes): the result is a blob (C5).
    pub blob: bool,
    /// The security area it is in (spec p8/04 R11), by name.
    pub security_area: Option<String>,
    /// `title`.
    pub title: String,
    /// `description`.
    pub description: String,
    /// The summary and the description, without the tier line (a draft tool's text).
    about: String,
    /// Where the path's segments start: `/api/` or, on the issuer base, the slug.
    base: Base,
    parameters: Vec<Parameter>,
    families: Families,
    body: Option<Body>,
    /// The input schema (the collection enum is the caller's own, beside it), a draft's `note`
    /// included.
    contract: Arc<Contract>,
}

/// Why an operation of `agent-tools.json` gets no tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exclusion {
    /// It has no toolset (C7).
    NoToolset,
    /// Its tier is `plan` (C8): no direct tool, only its draft tool (p8/06 R17).
    Plan,
    /// Its server is neither the tenant's `/api/**`, below the issuer base's slug (C1, p8/06 R18)
    /// nor a `GET` read of a module this install consents to (C9).
    Server,
    /// A hand-written tool serves it (C6).
    Claimed,
    /// A write in a security area (C8).
    SecurityArea,
}

impl Operation {
    /// Why it gets no tool, `None` when it is generated.
    pub fn exclusion(&self) -> Option<Exclusion> {
        if self.tier == Tier::Plan {
            return Some(Exclusion::Plan);
        }
        if self.security_area.is_some() && self.tier != Tier::Read {
            return Some(Exclusion::SecurityArea);
        }
        if !self.served() {
            return Some(Exclusion::Server);
        }
        if claimed(&self.operation_id) {
            return Some(Exclusion::Claimed);
        }
        if self.toolset.is_none() {
            return Some(Exclusion::NoToolset);
        }
        None
    }

    /// Whether its server and path are ones this build calls (C1, spec p8/06 R18): the tenant's
    /// `/api/**`, kn-identity's issuer base below `/{slug}/` but never `/{slug}/modules/`, or a
    /// `GET` read of a module route of a module the manifest consents to (C9). A JSON:API answer
    /// or a blob; any other success of the tenant's or the issuer's server is JSON:API.
    pub fn served(&self) -> bool {
        if let Some(module) = &self.module {
            return self.method == Method::GET
                && self.tier == Tier::Read
                && self.body.is_none()
                && CONSENTED_MODULES.contains(module);
        }
        if self.blob {
            return false;
        }
        match self.server.as_str() {
            TENANT_SERVER => self.path.starts_with("/api/"),
            ISSUER_SERVER => {
                self.path.starts_with("/{slug}/") && !self.path.starts_with("/{slug}/modules/")
            }
            _ => false,
        }
    }

    /// Whether it gets a draft tool (spec p8/06 R17): a `plan`-tier operation in a toolset, served
    /// by this build. A claim or a security area never keeps the draft out: a draft performs
    /// nothing.
    pub fn drafted(&self) -> bool {
        self.tier == Tier::Plan && self.toolset.is_some() && self.served()
    }

    /// The draft tool's annotations (spec p8/06 R17): it stores a plan and changes nothing else.
    pub fn draft_annotations() -> Value {
        json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false,
        })
    }

    /// The draft tool's description: [`DRAFT_LEAD`], then what the operation does.
    pub fn draft_description(&self) -> String {
        format!("{DRAFT_LEAD}\n\n{}", self.about)
    }

    /// The tool's annotations (C2).
    pub fn annotations(&self) -> Value {
        if self.tier == Tier::Read {
            return json!({"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false});
        }
        let destructive = self
            .destructive
            .unwrap_or(self.method == Method::PATCH || self.method == Method::DELETE);
        json!({
            "readOnlyHint": false,
            "destructiveHint": destructive,
            "idempotentHint": self.method == Method::PATCH,
            "openWorldHint": false,
        })
    }

    /// The input schema a call is checked against, before the caller's collection enum: its
    /// shared definitions under `$defs` (kn-dev spec p8/41 R6).
    pub fn input(&self) -> &Value {
        self.contract.schema()
    }

    /// Whether a query parameter `name` is one this operation's input declares (kn-dev spec p8/08
    /// R14.3): a plain query parameter by its name, or a member of a JSON:API family the
    /// operation declares (`filter[…]`, `sort`, `fields[…]`, `include`, `page[…]`).
    pub fn admits_query(&self, name: &str) -> bool {
        if self.parameters.iter().any(|p| !p.path && p.name == name) {
            return true;
        }
        let family = name.split('[').next().unwrap_or_default();
        let members = brackets(name);
        let bracketed = name.len() > family.len() && !members.is_empty();
        match family {
            "sort" => self.families.sort && !bracketed && name == "sort",
            "include" => self.families.include && name == "include",
            "page" => bracketed && members.len() == 1 && self.families.page.contains(&members[0]),
            "fields" => match &self.families.fields {
                None => false,
                Some(FieldsFamily::Literal(literal)) => bracketed && members.join("") == *literal,
                Some(FieldsFamily::ByType | FieldsFamily::Collection) => {
                    bracketed && members.len() == 1
                }
            },
            "filter" => match &self.families.filter {
                None => false,
                Some(FilterFamily::Open) => bracketed && (1..=2).contains(&members.len()),
                Some(FilterFamily::Listed(listed)) => {
                    bracketed && listed.iter().any(|(names, _, _)| *names == members)
                }
            },
            _ => false,
        }
    }

    /// The arguments that make its result smaller (kn-dev spec p8/41 R19).
    pub fn narrowing(&self) -> Vec<&'static str> {
        let mut arguments = Vec::new();
        if self.families.fields.is_some() {
            arguments.push("fields");
        }
        if self.families.page.iter().any(|member| member == "size") {
            arguments.push("page.size");
        }
        if self.families.filter.is_some() {
            arguments.push("filter");
        }
        arguments
    }

    fn collection_parameter(&self) -> bool {
        self.parameters
            .iter()
            .any(|p| p.path && p.name == "collection")
    }

    /// The parsed entry of `agent-tools.json`.
    ///
    /// # Errors
    /// What the entry lacks, for the generator's tests.
    pub fn of(entry: &Value, components: &Map<String, Value>) -> Result<Self, String> {
        let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default();
        let operation_id = text("operationId").to_owned();
        let tag = entry.get("tag").ok_or("no tag")?;
        let tier = match tag.get("tier").and_then(Value::as_str) {
            Some("read") => Tier::Read,
            Some("write") => Tier::Write,
            Some("plan") => Tier::Plan,
            _ => return Err(format!("{operation_id}: no tier")),
        };
        let gate = tag
            .get("gate")
            .and_then(Gate::of)
            .ok_or_else(|| format!("{operation_id}: no gate"))?;
        let method = Method::from_bytes(text("method").as_bytes())
            .map_err(|_| format!("{operation_id}: method"))?;
        let path = text("path").to_owned();
        let file = text("file").to_owned();
        let resolver = Components(components);
        let mut bundle = Bundler::new(&resolver);
        let unresolved = || format!("{operation_id}: a $ref does not resolve");
        let mut properties = Map::new();
        let mut required: Vec<String> = Vec::new();
        let mut parameters = Vec::new();
        let mut families = Families::default();
        let mut filters = Vec::new();
        let mut open_filter = false;
        let empty = Vec::new();
        for parameter in entry
            .get("parameters")
            .and_then(Value::as_array)
            .unwrap_or(&empty)
        {
            let name = parameter
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let location = parameter
                .get("in")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let is_required = parameter.get("required").and_then(Value::as_bool) == Some(true);
            let mut schema = bundle
                .copy(parameter.get("schema").unwrap_or(&json!({})), "components")
                .ok_or_else(unresolved)?;
            if let (Some(description), Value::Object(members)) = (
                parameter.get("description").and_then(Value::as_str),
                &mut schema,
            ) {
                members.insert("description".into(), json!(description.trim()));
            }
            match (location, parameter.get("family").and_then(Value::as_str)) {
                // The issuer base's slug is the caller's tenant, never an argument (R18).
                ("path", _) if name == "slug" && text("server") == ISSUER_SERVER => {}
                ("path", _) => {
                    let mut property = json!({"type": "string", "minLength": 1, "maxLength": 512});
                    if let Some(description) = parameter.get("description").and_then(Value::as_str)
                    {
                        property["description"] = json!(description.trim());
                    }
                    properties.insert(name.to_owned(), property);
                    required.push(name.to_owned());
                    parameters.push(Parameter {
                        name: name.to_owned(),
                        path: true,
                    });
                }
                ("query", None) => {
                    properties.insert(name.to_owned(), schema);
                    if is_required {
                        required.push(name.to_owned());
                    }
                    parameters.push(Parameter {
                        name: name.to_owned(),
                        path: false,
                    });
                }
                ("query", Some("filter")) => {
                    if name.contains('{') {
                        open_filter = true;
                    } else {
                        filters.push((brackets(name), schema, is_required));
                    }
                }
                ("query", Some("sort")) => families.sort = true,
                ("query", Some("include")) => families.include = true,
                ("query", Some("page")) => {
                    families.page.extend(brackets(name));
                }
                ("query", Some("fields")) => {
                    families.fields = Some(if name.contains('{') {
                        FieldsFamily::ByType
                    } else {
                        FieldsFamily::Literal(brackets(name).join(""))
                    });
                }
                // A header or a cookie is not an argument (an `If-Match`: kn-mcp sends none).
                _ => {}
            }
        }
        families.filter = if open_filter {
            Some(FilterFamily::Open)
        } else if filters.is_empty() {
            None
        } else {
            Some(FilterFamily::Listed(filters))
        };
        let collection_parameter = parameters.iter().any(|p| p.path && p.name == "collection");
        if collection_parameter && families.fields == Some(FieldsFamily::ByType) {
            families.fields = Some(FieldsFamily::Collection);
        }
        family_properties(&families, &mut properties, &mut required);
        let body = match entry.get("body") {
            Some(Value::Object(body)) => {
                let media = body
                    .get("mediaType")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if media != JSON_API {
                    return Err(format!("{operation_id}: a {media} body is not generated"));
                }
                let schema = bundle
                    .copy(body.get("schema").unwrap_or(&json!({})), "components")
                    .ok_or_else(unresolved)?;
                let mut schema = unwrapped(&schema, bundle.defs(), &["data"]);
                let mut hidden: Vec<String> = Vec::new();
                for (id, member) in PLANNED_AT_APPROVAL {
                    if *id == operation_id {
                        hidden.push((*member).to_owned());
                    }
                }
                for (id, members) in NOT_FOR_AGENTS {
                    if *id == operation_id {
                        hidden.extend(members.iter().map(|member| (*member).to_owned()));
                    }
                }
                if !hidden.is_empty() {
                    under(&mut schema, "data", &mut |data| {
                        under(data, "attributes", &mut |attributes| {
                            strip(attributes, &hidden);
                        });
                    });
                }
                Some(body_arguments(
                    &operation_id,
                    schema,
                    bundle.defs(),
                    &mut properties,
                    &mut required,
                )?)
            }
            _ => None,
        };
        if tier == Tier::Plan {
            properties.insert("note".into(), note());
        }
        let mut input = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": properties,
        });
        if !required.is_empty() {
            input["required"] = json!(required);
        }
        let input = describe::with_defs(input, bundle.defs());
        let contract = Arc::new(if body.is_some() {
            Contract::of_body(input)
        } else {
            Contract::new(input)
        });
        let summary = text("summary").trim();
        // Kn-dev spec p8/41 R13: the tag's own words for an agent, else the summary and the
        // description. That a tool only reads is its `readOnlyHint`.
        let about = match tag.get("about").and_then(Value::as_str) {
            Some(about) => about.trim().to_owned(),
            None => {
                let mut about = summary.to_owned();
                let detail = text("description").trim();
                if !detail.is_empty() {
                    about.push_str("\n\n");
                    about.push_str(detail);
                }
                about
            }
        };
        let description = match tier {
            Tier::Read => about.clone(),
            Tier::Write | Tier::Plan => format!("{about}\n\n{WRITE_LINE}"),
        };
        let module = text("server")
            .strip_prefix(MODULE_SERVER_PREFIX)
            .filter(|id| is_module_id(id))
            .map(str::to_owned);
        let base = if module.is_some() {
            Base::Module
        } else if text("server") == ISSUER_SERVER {
            Base::Issuer
        } else {
            Base::Api
        };
        // A `204` names no media type: no blob.
        let blob = !matches!(text("successMediaType"), "" | JSON_API);
        let security_area = security_area_of(&file, &path);
        Ok(Self {
            name: text("name").to_owned(),
            draft_name: format!("{DRAFT_PREFIX}{}", text("name")),
            about,
            base,
            toolset: tag
                .get("toolset")
                .and_then(Value::as_str)
                .map(str::to_owned),
            tier,
            gate,
            destructive: tag.get("destructive").and_then(Value::as_bool),
            server: text("server").to_owned(),
            method,
            // An operation without a summary is titled by its operationId.
            title: if summary.is_empty() {
                operation_id.chars().take(MAX_TITLE_CHARS).collect()
            } else {
                summary.chars().take(MAX_TITLE_CHARS).collect()
            },
            description,
            parameters,
            families,
            body,
            contract,
            security_area,
            path,
            file,
            module,
            blob,
            operation_id,
        })
    }
}

/// The bracket contents of a family parameter: `filter[recordId][eq]` → `[recordId, eq]`.
fn brackets(name: &str) -> Vec<String> {
    name.split('[')
        .skip(1)
        .map(|part| part.trim_end_matches(']').to_owned())
        .collect()
}

/// Spec p5/14 C12's `filter` member (and its description), for a templated filter.
fn open_filter() -> Value {
    json!({
        "type": "object",
        "description": "Conditions by field: {field: value} for equality, {field: {operator: value}} for another operator of the record API (eq, neq, gt, gte, lt, lte, in, isnull, contains, starts, ends, icontains, ...). An array value is joined with commas (for in)."
    })
}

fn strings(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "string", "minLength": 1}, "description": description})
}

/// The family members of the input schema (C3).
fn family_properties(
    families: &Families,
    properties: &mut Map<String, Value>,
    required: &mut Vec<String>,
) {
    match &families.filter {
        Some(FilterFamily::Open) => {
            properties.insert("filter".into(), open_filter());
        }
        Some(FilterFamily::Listed(listed)) => {
            let mut fields = Map::new();
            let mut needed: Vec<String> = Vec::new();
            for (path, schema, is_required) in listed {
                let Some(field) = path.first() else { continue };
                if *is_required && !needed.contains(field) {
                    needed.push(field.clone());
                }
                match path.get(1) {
                    None if !fields.contains_key(field) => {
                        fields.insert(field.clone(), schema.clone());
                    }
                    Some(operator) => {
                        let entry = fields.entry(field.clone()).or_insert_with(
                            || json!({"type": "object", "additionalProperties": false, "properties": {}}),
                        );
                        match entry.get_mut("properties").and_then(Value::as_object_mut) {
                            Some(operators) => {
                                operators.insert(operator.clone(), schema.clone());
                            }
                            // `filter[x]` and `filter[x][op]` both: a value or an operator object.
                            None => *entry = json!({}),
                        }
                    }
                    // `filter[x]` after `filter[x][op]`: a value or an operator object.
                    None => {
                        fields.insert(field.clone(), json!({}));
                    }
                }
            }
            let mut filter = json!({
                "type": "object",
                "additionalProperties": false,
                "properties": fields,
                "description": "Conditions by field: {field: value}, or {field: {operator: value}} for a listed operator.",
            });
            if !needed.is_empty() {
                filter["required"] = json!(needed);
                required.push("filter".into());
            }
            properties.insert("filter".into(), filter);
        }
        None => {}
    }
    if families.sort {
        properties.insert(
            "sort".into(),
            strings("Field names to sort by; a leading - sorts descending."),
        );
    }
    match &families.fields {
        Some(FieldsFamily::Collection) => {
            properties.insert(
                "fields".into(),
                strings("Field names to return (a sparse fieldset of the collection)."),
            );
        }
        Some(FieldsFamily::Literal(_)) => {
            properties.insert(
                "fields".into(),
                strings("Field names to return (a sparse fieldset)."),
            );
        }
        Some(FieldsFamily::ByType) => {
            properties.insert(
                "fields".into(),
                json!({
                    "type": "object",
                    "additionalProperties": {"type": "array", "items": {"type": "string", "minLength": 1}},
                    "description": "Sparse fieldsets by resource type: {type: [field, ...]}."
                }),
            );
        }
        None => {}
    }
    if families.include {
        properties.insert(
            "include".into(),
            strings("Relationship paths to include, e.g. createdBy."),
        );
    }
    if !families.page.is_empty() {
        let mut page = Map::new();
        for member in &families.page {
            page.insert(
                member.clone(),
                if member == "after" {
                    json!({"type": "string", "minLength": 1, "description": "The cursor of the next page (links.next)."})
                } else {
                    json!({"type": "integer", "minimum": 1})
                },
            );
        }
        properties.insert(
            "page".into(),
            json!({"type": "object", "additionalProperties": false, "properties": page}),
        );
    }
}

/// The members of `schema`'s object `properties`, merged through `allOf` (required joined) and
/// `oneOf`/`anyOf` (every branch's properties optional): `(properties, required)`.
fn merged(schema: &Value) -> (Map<String, Value>, Vec<String>) {
    let mut properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut required: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for member in schema
        .get("allOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (p, r) = merged(member);
        for (k, v) in p {
            properties.entry(k).or_insert(v);
        }
        for name in r {
            if !required.contains(&name) {
                required.push(name);
            }
        }
    }
    for keyword in ["oneOf", "anyOf"] {
        for member in schema
            .get(keyword)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (p, _) = merged(member);
            for (k, v) in p {
                properties.entry(k).or_insert(v);
            }
        }
    }
    (properties, required)
}

/// The linkage type and to-many-ness of a relationship's schema (`{data: …}`).
fn linkage(schema: &Value) -> (Option<String>, bool) {
    let (properties, _) = merged(schema);
    let Some(data) = properties.get("data") else {
        return (None, false);
    };
    let type_const = |node: &Value| {
        let (p, _) = merged(node);
        p.get("type")
            .and_then(|t| t.get("const"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let is_array = |node: &Value| match node.get("type") {
        Some(Value::String(t)) => t == "array",
        Some(Value::Array(types)) => types.iter().any(|t| t == "array"),
        _ => node.get("items").is_some(),
    };
    if is_array(data) {
        return (data.get("items").and_then(type_const), true);
    }
    if let Some(found) = type_const(data) {
        return (Some(found), false);
    }
    for keyword in ["oneOf", "anyOf"] {
        for branch in data
            .get(keyword)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(found) = type_const(branch) {
                return (Some(found), is_array(branch));
            }
        }
    }
    (None, false)
}

/// Adds a JSON:API body's arguments (`attributes`, `relationships`, `type`) to the input schema.
fn body_arguments(
    operation_id: &str,
    schema: Value,
    defs: &Map<String, Value>,
    properties: &mut Map<String, Value>,
    required: &mut Vec<String>,
) -> Result<Body, String> {
    let (top, _) = merged(&schema);
    let data = top
        .get("data")
        .ok_or_else(|| format!("{operation_id}: the body has no data"))?;
    let (members, data_required) = merged(data);
    let clash = |name: &str, properties: &Map<String, Value>| {
        if properties.contains_key(name) {
            Err(format!(
                "{operation_id}: the body member {name} clashes with a parameter"
            ))
        } else {
            Ok(())
        }
    };
    let type_schema = members.get("type").cloned().unwrap_or(json!({}));
    let type_const = type_schema
        .get("const")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if type_const.is_none() {
        clash("type", properties)?;
        let mut argument = json!({"type": "string", "minLength": 1, "description": "The resource type of the body."});
        if let Some(choices) = type_schema.get("enum") {
            argument["enum"] = choices.clone();
        }
        properties.insert("type".into(), argument);
        required.push("type".into());
    }
    if let Some(attributes) = members.get("attributes") {
        clash("attributes", properties)?;
        let mut attributes = attributes.clone();
        if let Value::Object(object) = &mut attributes {
            object
                .entry("description")
                .or_insert(json!("The resource's attributes."));
        }
        properties.insert("attributes".into(), attributes);
        if data_required.iter().any(|r| r == "attributes") {
            required.push("attributes".into());
        }
    }
    let mut relationships = Vec::new();
    if let Some(schema) = members.get("relationships") {
        clash("relationships", properties)?;
        let (rels, rels_required) = merged(schema);
        let mut arguments = Map::new();
        for (name, rel) in &rels {
            let (target, many) = linkage(rel);
            let id = json!({"type": "string", "pattern": crate::automation::WIRE_ID_PATTERN});
            arguments.insert(
                name.clone(),
                if many {
                    json!({"type": "array", "items": id, "description": format!("The ids of the related {}.", target.as_deref().unwrap_or("resources"))})
                } else {
                    json!({"type": ["string", "null"], "pattern": crate::automation::WIRE_ID_PATTERN, "description": format!("The id of the related {}, or null to clear it.", target.as_deref().unwrap_or("resource"))})
                },
            );
            relationships.push(Relationship {
                name: name.clone(),
                target,
                many,
            });
        }
        let mut argument = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": arguments,
            "description": "Relationships by name: the related resource's id (an array of ids for a to-many), or null.",
        });
        if !rels_required.is_empty() {
            argument["required"] = json!(rels_required);
        }
        properties.insert("relationships".into(), argument);
        if data_required.iter().any(|r| r == "relationships") {
            required.push("relationships".into());
        }
    }
    // A reference field is a relationship on the wire, but a generated `*-attributes` schema may
    // also list it as a (required) attribute: it is only a relationship argument, so the published
    // attributes and the checked body leave it out (spec p8/05 §10 N8).
    let names: Vec<String> = relationships.iter().map(|r| r.name.clone()).collect();
    let mut schema = schema;
    if !names.is_empty() {
        if let Some(attributes) = properties.get_mut("attributes") {
            strip(attributes, &names);
        }
        under(&mut schema, "data", &mut |data| {
            under(data, "attributes", &mut |attributes| {
                strip(attributes, &names)
            });
        });
    }
    Ok(Body {
        type_const,
        id: members.contains_key("id"),
        relationships,
        contract: Arc::new(Contract::new(describe::with_defs(schema, defs))),
    })
}

/// `node`, a level of a JSON:API document, with its own references opened (through its
/// combinators), so that its members can be read and moved: `data`, then its `attributes`, whose
/// members keep theirs, and its `type` and `relationships` whole.
fn unwrapped(node: &Value, defs: &Map<String, Value>, members: &[&str]) -> Value {
    let mut node = describe::opened(node, defs);
    for keyword in ["allOf", "oneOf", "anyOf"] {
        if let Some(Value::Array(branches)) = node.get_mut(keyword) {
            for branch in branches {
                *branch = unwrapped(branch, defs, members);
            }
        }
    }
    if let Some(Value::Object(properties)) = node.get_mut("properties") {
        for member in members {
            let Some(property) = properties.get_mut(*member) else {
                continue;
            };
            *property = match *member {
                "data" => unwrapped(property, defs, &["type", "attributes", "relationships"]),
                "attributes" => unwrapped(property, defs, &[]),
                _ => describe::copied_whole(property, defs).unwrap_or_else(|| property.clone()),
            };
        }
    }
    node
}

/// Calls `f` on every `properties.<member>` of `node`, through `allOf`, `oneOf` and `anyOf`.
fn under(node: &mut Value, member: &str, f: &mut dyn FnMut(&mut Value)) {
    if let Some(found) = node.get_mut("properties").and_then(|p| p.get_mut(member)) {
        f(found);
    }
    for keyword in ["allOf", "oneOf", "anyOf"] {
        if let Some(Value::Array(branches)) = node.get_mut(keyword) {
            for branch in branches {
                under(branch, member, f);
            }
        }
    }
}

/// Removes `names` from `schema`'s `properties` and `required`, through its combinators.
fn strip(schema: &mut Value, names: &[String]) {
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        for name in names {
            properties.remove(name);
        }
    }
    if let Some(Value::Array(required)) = schema.get_mut("required") {
        required.retain(|r| !names.iter().any(|name| r == name));
    }
    for keyword in ["allOf", "oneOf", "anyOf"] {
        if let Some(Value::Array(branches)) = schema.get_mut(keyword) {
            for branch in branches {
                strip(branch, names);
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct Area {
    name: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    collections: Vec<String>,
}

static AREAS: LazyLock<Vec<Area>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(SECURITY_AREAS)
        .ok()
        .and_then(|doc| serde_json::from_value(doc.get("areas")?.clone()).ok())
        .unwrap_or_default()
});

/// The security area an operation of `file` at `path` is in (spec p8/04 R11: the file, or a path
/// prefix on whole segments), by name.
pub fn security_area_of(file: &str, path: &str) -> Option<String> {
    AREAS
        .iter()
        .find(|area| {
            area.files.iter().any(|f| f == file)
                || area
                    .paths
                    .iter()
                    .any(|p| path == p || path.starts_with(&format!("{p}/")))
        })
        .map(|area| area.name.clone())
}

/// Whether a concrete `path` is one of a security area's `paths` or under one (kn-dev spec p8/08
/// R14.4: the relay checks the path it would send, not only the operation's template).
pub fn path_in_security_area(path: &str) -> bool {
    AREAS.iter().any(|area| {
        area.paths
            .iter()
            .any(|p| path == p || path.starts_with(&format!("{p}/")))
    })
}

/// Whether collection `name` is one of a security area's `collections` (kn-dev spec p8/08 R14.4).
pub fn collection_in_security_area(name: &str) -> bool {
    AREAS
        .iter()
        .any(|area| area.collections.iter().any(|c| c == name))
}

/// The toolsets whose tools are listed smaller than the install's `max-listed-tool-bytes`: their
/// `maxToolBytes` (kn-dev spec p11/01 R47a).
static TOOL_BYTES: LazyLock<BTreeMap<String, usize>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(TOOLSETS)
        .ok()
        .as_ref()
        .and_then(|doc| doc["toolsets"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|set| {
            let most = usize::try_from(set["maxToolBytes"].as_u64()?).ok()?;
            Some((set["name"].as_str()?.to_owned(), most))
        })
        .collect()
});

/// The toolset names of kn-protocol's `toolsets.json`, in order (C7).
pub static TOOLSET_NAMES: LazyLock<Vec<String>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(TOOLSETS)
        .ok()
        .and_then(|doc| {
            Some(
                doc.get("toolsets")?
                    .as_array()?
                    .iter()
                    .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
                    .collect(),
            )
        })
        .unwrap_or_default()
});

/// Each toolset's metric label, `operation:<toolset>` (C12): a closed set, built once.
static LABELS: LazyLock<Vec<(String, &'static str)>> = LazyLock::new(|| {
    TOOLSET_NAMES
        .iter()
        .map(|name| {
            let label: &'static str = Box::leak(format!("operation:{name}").into_boxed_str());
            (name.clone(), label)
        })
        .collect()
});

/// The metric label of an operation tool of `toolset` (C12); `operation` for an unknown one.
pub fn label_of(toolset: &str) -> &'static str {
    LABELS
        .iter()
        .find(|(name, _)| name == toolset)
        .map_or("operation", |(_, label)| label)
}

/// Every operation of `agent-tools.json`, parsed (an entry that does not parse is an `Err`, which
/// the tests refuse).
pub static ALL: LazyLock<Vec<Result<Operation, String>>> = LazyLock::new(|| {
    let Ok(doc) = serde_json::from_str::<Value>(AGENT_TOOLS) else {
        return vec![Err("agent-tools.json does not parse".into())];
    };
    let empty = Map::new();
    let components = doc
        .get("components")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    doc.get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| Operation::of(entry, components))
        .collect()
});

/// The generated operations, in toolset order, then by name (C7).
pub static GENERATED: LazyLock<Vec<&'static Operation>> = LazyLock::new(|| {
    let mut generated: Vec<&'static Operation> = ALL
        .iter()
        .filter_map(|op| op.as_ref().ok())
        .filter(|op| op.exclusion().is_none())
        .collect();
    generated.sort_by_key(|op| (toolset_rank(op.toolset.as_deref()), op.name.clone()));
    generated
});

fn toolset_rank(toolset: Option<&str>) -> usize {
    toolset
        .and_then(|t| TOOLSET_NAMES.iter().position(|name| name == t))
        .unwrap_or(usize::MAX)
}

/// The generated operation tool `name`.
pub fn generated(name: &str) -> Option<&'static Operation> {
    GENERATED.iter().copied().find(|op| op.name == name)
}

/// The drafted operations (spec p8/06 R17), in toolset order, then by name.
pub static DRAFTS: LazyLock<Vec<&'static Operation>> = LazyLock::new(|| {
    let mut drafts: Vec<&'static Operation> = ALL
        .iter()
        .filter_map(|op| op.as_ref().ok())
        .filter(|op| op.drafted())
        .collect();
    drafts.sort_by_key(|op| (toolset_rank(op.toolset.as_deref()), op.draft_name.clone()));
    drafts
});

/// The draft tool `name` (`draft_<snake operationId>`), its operation.
pub fn draft(name: &str) -> Option<&'static Operation> {
    DRAFTS.iter().copied().find(|op| op.draft_name == name)
}

/// The draft tool of `operation_id`, when it has one.
pub fn draft_of(operation_id: &str) -> Option<&'static Operation> {
    DRAFTS
        .iter()
        .copied()
        .find(|op| op.operation_id == operation_id)
}

/// Every tool candidate, direct and draft, in toolset order, then by tool name (C7).
static CANDIDATES: LazyLock<Vec<(&'static Operation, bool)>> = LazyLock::new(|| {
    let mut all: Vec<(&'static Operation, bool)> = GENERATED
        .iter()
        .map(|op| (*op, false))
        .chain(DRAFTS.iter().map(|op| (*op, true)))
        .collect();
    all.sort_by_key(|(op, draft)| {
        (
            toolset_rank(op.toolset.as_deref()),
            if *draft {
                op.draft_name.clone()
            } else {
                op.name.clone()
            },
        )
    });
    all
});

/// Every system permission a generated or a draft tool's gate names.
#[cfg(test)]
pub(crate) fn gate_permissions() -> Vec<String> {
    GENERATED
        .iter()
        .chain(DRAFTS.iter())
        .filter_map(|op| op.gate.system.clone())
        .collect()
}

/// Whether one of `errors` is a plan-tier refusal ([`OPERATION_NEEDS_APPROVAL`]).
pub fn needs_approval(errors: &[Value]) -> bool {
    errors
        .iter()
        .any(|error| error.get("code").and_then(Value::as_str) == Some(OPERATION_NEEDS_APPROVAL))
}

/// A plan-tier refusal says how the change is made (spec p8/06 R17; kn-dev spec p8/41 R31): each
/// error object of code [`OPERATION_NEEDS_APPROVAL`] whose `meta.operation` has a draft tool names
/// that tool when this caller's list has it (`meta.draftTool`), and on the user address, which
/// has none, the operation and the admin address (`admin`, its URL).
pub fn name_draft_tools(errors: &mut [Value], operations: &Operations, admin: Option<&str>) {
    for error in errors {
        if error.get("code").and_then(Value::as_str) != Some(OPERATION_NEEDS_APPROVAL) {
            continue;
        }
        let Some(op) = error
            .pointer("/meta/operation")
            .and_then(Value::as_str)
            .and_then(draft_of)
        else {
            continue;
        };
        let advice = match admin {
            Some(url) => format!(
                "{} is drafted for approval at this workspace's {} server, at {url}.",
                op.operation_id,
                Address::Admin.server_title()
            ),
            None if operations.listed(&op.draft_name).is_some() => format!(
                "Draft it with {} instead: your person carries it out with kelta approve.",
                op.draft_name
            ),
            None => continue,
        };
        let detail = match error.get("detail").and_then(Value::as_str) {
            Some(detail) if !detail.is_empty() => format!("{detail} {advice}"),
            _ => advice,
        };
        error["detail"] = json!(detail);
        if admin.is_none()
            && let Some(meta) = error.get_mut("meta").and_then(Value::as_object_mut)
        {
            meta.insert("draftTool".into(), json!(op.draft_name));
        }
    }
}

/// The install's operation-tool settings (C7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `operation-toolsets`: the enabled toolsets.
    pub toolsets: Vec<String>,
    /// `max-operation-tools`.
    pub max_operation_tools: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            toolsets: TOOLSET_NAMES.clone(),
            max_operation_tools: DEFAULT_MAX_OPERATION_TOOLS,
        }
    }
}

impl Limits {
    /// Whether `address`'s generated tools of the enabled toolsets are more than
    /// `max-operation-tools`,
    /// so some caller's list may be cut (the instructions say so, C7).
    pub fn may_cut(&self, address: Address) -> bool {
        CANDIDATES
            .iter()
            .filter(|(op, draft)| address.admits(if *draft { &op.draft_name } else { &op.name }))
            .filter(|(op, _)| {
                op.toolset
                    .as_ref()
                    .is_some_and(|t| self.toolsets.contains(t))
            })
            .count()
            > self.max_operation_tools
    }
}

/// One listed operation tool with the caller's schema.
#[derive(Clone, Debug, PartialEq)]
struct Listed {
    op: &'static Operation,
    checked: Checked,
    /// The draft tool of a plan-tier operation (spec p8/06 R17).
    draft: bool,
}

impl Listed {
    fn name(&self) -> &'static str {
        if self.draft {
            self.op.draft_name.as_str()
        } else {
            self.op.name.as_str()
        }
    }
}

/// The caller's operation tools.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Operations {
    listed: Vec<Listed>,
    truncated: bool,
}

/// Whether the meet holds system permission `name`; with `read_only_counts` (a `read` operation,
/// or a draft, spec p8/06 R4, R9, R17) the read-only set counts too.
fn holds_system(permissions: &Value, name: &str, read_only_counts: bool) -> bool {
    let held = |member: &str| {
        permissions
            .get(member)
            .and_then(|set| set.get(name))
            .and_then(Value::as_bool)
            == Some(true)
    };
    held("systemPermissions") || (read_only_counts && held("readOnlySystemPermissions"))
}

/// The `note` argument of a draft tool (spec p8/06 R9).
fn note() -> Value {
    json!({
        "type": "string",
        "maxLength": 2000,
        "description": "Your explanation of the change, shown to your person as your words."
    })
}

/// Whether the meet holds `action` on collection `name`; a missing entry reads as allowed (spec
/// p5/14 design call 10).
fn holds_action(permissions: &Value, name: &str, action: Action) -> bool {
    match permissions
        .get("objectPermissions")
        .and_then(|o| o.get(name))
    {
        None => true,
        Some(entry) => entry.get(action.key()).and_then(Value::as_bool) == Some(true),
    }
}

impl Operations {
    /// The operation tools of `catalog`'s caller (its meet and its collections), within `limits`.
    pub fn of(catalog: &Catalog, limits: &Limits) -> Self {
        let permissions = catalog.permissions();
        let mut listed = Vec::new();
        for (op, draft) in CANDIDATES.iter().copied() {
            let name = if draft { &op.draft_name } else { &op.name };
            if !catalog.address().admits(name) {
                continue;
            }
            if !op
                .toolset
                .as_ref()
                .is_some_and(|t| limits.toolsets.contains(t))
            {
                continue;
            }
            if let Some(system) = &op.gate.system
                && !holds_system(permissions, system, draft || op.tier == Tier::Read)
            {
                continue;
            }
            let mut own = Value::Null;
            match &op.gate.collection {
                None => {}
                Some((GateCollection::Named(name), action)) => {
                    if !holds_action(permissions, name, *action) {
                        continue;
                    }
                }
                Some((GateCollection::PathParameter, action)) => {
                    let names: Vec<&str> = catalog
                        .collections()
                        .iter()
                        .filter(|c| !c.system && action.held(c.actions))
                        .map(|c| c.name.as_str())
                        .collect();
                    if names.is_empty() || !op.collection_parameter() {
                        continue;
                    }
                    own = json!({"properties": {"collection": {
                        "enum": names, "description": "The collection's name."}}});
                }
            }
            let checked = Checked::packaged(op.contract.clone(), own);
            listed.push(Listed { op, checked, draft });
        }
        let truncated = listed.len() > limits.max_operation_tools;
        listed.truncate(limits.max_operation_tools);
        Self { listed, truncated }
    }

    /// Whether `max-operation-tools` cut this caller's list.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The listed tool names, in order.
    pub fn names(&self) -> Vec<&'static str> {
        self.listed.iter().map(Listed::name).collect()
    }

    /// Every tool with the whole schema it is checked against.
    #[cfg(test)]
    pub(crate) fn tools(&self) -> Vec<Value> {
        self.definitions().map(|d| d.whole()).collect()
    }

    /// `tool` with the whole schema it is checked against.
    #[cfg(test)]
    pub(crate) fn tool(&self, tool: &str) -> Option<Value> {
        self.definition(tool).map(|d| d.whole())
    }

    /// `tools/list`'s operation tools, in toolset order, then by name.
    pub fn definitions(&self) -> impl Iterator<Item = Definition> + '_ {
        self.listed.iter().map(definition)
    }

    /// The listed operation tool `name`.
    pub fn definition(&self, name: &str) -> Option<Definition> {
        self.listed(name).map(definition)
    }

    fn listed(&self, name: &str) -> Option<&Listed> {
        self.listed.iter().find(|l| l.name() == name)
    }

    /// The listed operation tool of `operation_id` and the caller's own part of its input schema
    /// (kn-dev spec p8/08 R14.3: its collection enum).
    pub fn listed_operation(&self, operation_id: &str) -> Option<(&'static Operation, &Value)> {
        self.listed
            .iter()
            .find(|l| l.op.operation_id == operation_id)
            .map(|l| (l.op, l.checked.own_part()))
    }
}

fn definition(listed: &Listed) -> Definition {
    let op = listed.op;
    let head = if listed.draft {
        let title: String = format!("Draft: {}", op.title)
            .chars()
            .take(MAX_TITLE_CHARS)
            .collect();
        json!({
            "name": op.draft_name,
            "title": title,
            "description": op.draft_description(),
            "annotations": Operation::draft_annotations(),
        })
    } else {
        json!({
            "name": op.name,
            "title": op.title,
            "description": op.description,
            "annotations": op.annotations(),
        })
    };
    let most = op.toolset.as_ref().and_then(|set| TOOL_BYTES.get(set));
    Definition::fixed(head, listed.checked.clone()).within(most.copied())
}

/// The request of `op` with `arguments` (checked against its schema already, C5).
///
/// # Errors
/// The tool error of an argument the schema cannot say is wrong (a filter value, a body the
/// contract's combinators refuse).
pub fn request_of(op: &Operation, arguments: &Value) -> Result<ApiCall, ToolResult> {
    if op.tier == Tier::Plan {
        return Err(invalid(
            "",
            "a plan-tier operation is never called directly",
        ));
    }
    build(op, arguments)
}

/// The request `arguments` name for `op`, whatever its tier: a direct call sends it
/// ([`request_of`]), a draft stores its parameters and body in a plan ([`plan_request`]).
fn build(op: &Operation, arguments: &Value) -> Result<ApiCall, ToolResult> {
    let value = |name: &str| arguments.get(name);
    let rest = match op.base {
        Base::Api => op.path.strip_prefix("/api/"),
        Base::Issuer => op.path.strip_prefix("/{slug}/"),
        Base::Module => op.path.strip_prefix('/'),
    }
    .unwrap_or(&op.path);
    let mut segments = Vec::new();
    if op.base == Base::Module {
        segments.push(op.module.clone().unwrap_or_default());
    }
    for segment in rest
        .split('/')
        .filter(|s| !(op.base == Base::Module && s.is_empty()))
    {
        match segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(name) => segments.push(scalar(value(name)).unwrap_or_default()),
            None => segments.push(segment.to_owned()),
        }
    }
    let collection = value("collection")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut query = Vec::new();
    for parameter in op.parameters.iter().filter(|p| !p.path) {
        if let Some(text) = scalar(value(&parameter.name)) {
            query.push((parameter.name.clone(), text));
        }
    }
    if let Some(filter) = value("filter").and_then(Value::as_object) {
        query.extend(filter_pairs(filter)?);
    }
    if let Some(sort) = joined(value("sort")) {
        query.push(("sort".into(), sort));
    }
    match (&op.families.fields, value("fields")) {
        (Some(FieldsFamily::Collection), Some(fields)) => {
            if let Some(names) = joined(Some(fields)) {
                query.push((format!("fields[{collection}]"), names));
            }
        }
        (Some(FieldsFamily::Literal(kind)), Some(fields)) => {
            if let Some(names) = joined(Some(fields)) {
                query.push((format!("fields[{kind}]"), names));
            }
        }
        (Some(FieldsFamily::ByType), Some(Value::Object(by_type))) => {
            for (kind, fields) in by_type {
                if let Some(names) = joined(Some(fields)) {
                    query.push((format!("fields[{kind}]"), names));
                }
            }
        }
        _ => {}
    }
    if let Some(include) = joined(value("include")) {
        query.push(("include".into(), include));
    }
    if let Some(page) = value("page").and_then(Value::as_object) {
        for member in &op.families.page {
            if let Some(text) = scalar(page.get(member)) {
                query.push((format!("page[{member}]"), text));
            }
        }
    }
    let body = match &op.body {
        None => None,
        Some(body) => Some(body_of(body, arguments)?),
    };
    Ok(ApiCall {
        method: op.method.clone(),
        base: op.base,
        segments,
        query,
        body,
    })
}

/// The request of a draft of `op` (spec p8/06 R9, R17): always `POST /api/operation-plans`, never
/// the operation. Its attributes are the operation, its path and query parameters by name (never
/// `slug`), its request document as [`request_of`] would build it (checked the same way; `null`
/// without a body), the `basis` of an apply that carries out an existing plan ([`BASES`]: the
/// body's digest member) and the agent's `note`.
///
/// # Errors
/// The tool error of an argument the request build refuses, or an apply without its digest.
pub fn plan_request(op: &Operation, arguments: &Value) -> Result<ApiCall, ToolResult> {
    let mut given = arguments.clone();
    let note = given
        .as_object_mut()
        .and_then(|members| members.remove("note"));
    let call = build(op, &given)?;
    let mut parameters = Map::new();
    for parameter in op.parameters.iter().filter(|p| p.path) {
        if let Some(text) = scalar(given.get(&parameter.name)) {
            parameters.insert(parameter.name.clone(), json!(text));
        }
    }
    for (name, text) in &call.query {
        parameters.insert(name.clone(), json!(text));
    }
    let body = call.body.unwrap_or(Value::Null);
    let mut attributes = Map::new();
    attributes.insert("operation".into(), json!(op.operation_id));
    attributes.insert("parameters".into(), Value::Object(parameters));
    if let Some((_, kind, member)) = BASES.iter().find(|(id, _, _)| *id == op.operation_id) {
        let Some(digest) = body
            .pointer(&format!("/data/attributes/{member}"))
            .and_then(Value::as_str)
        else {
            return Err(invalid(
                &format!("/attributes/{member}"),
                format!(
                    "{}: the digest of the plan this apply carries out is required",
                    op.draft_name
                ),
            ));
        };
        attributes.insert("basis".into(), json!({"kind": kind, "digest": digest}));
    }
    attributes.insert("body".into(), body);
    if let Some(note) = note {
        attributes.insert("note".into(), note);
    }
    Ok(ApiCall::new(
        Method::POST,
        &["operation-plans"],
        Vec::new(),
        Some(json!({"data": {"type": "operation-plans", "attributes": attributes}})),
    ))
}

/// A JSON:API body: `{data: {type, id?, attributes?, relationships?}}`, checked against the
/// contract's body schema (C3: the combinators the published arguments leave out).
fn body_of(body: &Body, arguments: &Value) -> Result<Value, ToolResult> {
    let mut data = Map::new();
    let kind = body
        .type_const
        .clone()
        .or_else(|| {
            arguments
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    data.insert("type".into(), json!(kind));
    if body.id
        && let Some(id) = arguments.get("id").and_then(Value::as_str)
    {
        data.insert("id".into(), json!(id));
    }
    if let Some(attributes) = arguments.get("attributes") {
        data.insert("attributes".into(), attributes.clone());
    }
    if let Some(given) = arguments.get("relationships").and_then(Value::as_object) {
        let mut out = Map::new();
        for relationship in &body.relationships {
            let Some(value) = given.get(&relationship.name) else {
                continue;
            };
            let target = relationship.target.as_deref().unwrap_or_default();
            let linkage = match value {
                Value::Null => Value::Null,
                Value::Array(ids) if relationship.many => Value::Array(
                    ids.iter()
                        .map(|id| json!({"type": target, "id": id}))
                        .collect(),
                ),
                id => json!({"type": target, "id": id}),
            };
            out.insert(relationship.name.clone(), json!({"data": linkage}));
        }
        data.insert("relationships".into(), Value::Object(out));
    }
    let document = json!({"data": data});
    let problems = body
        .contract
        .problems(&document)
        .into_iter()
        .map(|(pointer, detail)| (argument_pointer(&pointer), detail))
        .collect();
    match describe::refusal(problems) {
        Some(refused) => Err(refused),
        None => Ok(document),
    }
}

/// The argument pointer of a body pointer: `/data/attributes/x` → `/attributes/x`,
/// `/data/relationships/r/data…` → `/relationships/r`, `/data/type` → `/type`.
fn argument_pointer(pointer: &str) -> String {
    let rest = pointer.strip_prefix("/data").unwrap_or(pointer);
    if let Some(relationship) = rest.strip_prefix("/relationships/") {
        let name = relationship.split('/').next().unwrap_or_default();
        return format!("/relationships/{name}");
    }
    rest.to_owned()
}

/// A query or path value: a string as it is, a number or a boolean as its text.
fn scalar(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// An array of strings joined with commas.
fn joined(value: Option<&Value>) -> Option<String> {
    let items: Vec<&str> = value?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    (!items.is_empty()).then(|| items.join(","))
}

/// One `tools/call` of an operation tool (C5): `None` when `name` is no operation tool of this
/// caller's catalog (JSON-RPC `-32602`), else the result.
pub async fn call(
    operations: &Operations,
    api: &dyn Api,
    name: &str,
    arguments: &Value,
    max_bytes: usize,
    metrics: &Metrics,
) -> Option<ToolResult> {
    let listed = operations.listed(name)?;
    let started = Instant::now();
    let result = run(listed, api, arguments, max_bytes).await;
    metrics.tool_call(
        label_of(listed.op.toolset.as_deref().unwrap_or_default()),
        result.outcome,
        started.elapsed(),
    );
    Some(result)
}

async fn run(listed: &Listed, api: &dyn Api, arguments: &Value, max_bytes: usize) -> ToolResult {
    let op = listed.op;
    tracing::Span::current().record("mcp.operation", op.operation_id.as_str());
    if let Some(refused) = describe::refusal(listed.checked.problems(arguments)) {
        return refused;
    }
    if listed.draft {
        return run_draft(op, api, arguments, max_bytes).await;
    }
    let request = match request_of(op, arguments) {
        Ok(request) => request,
        Err(result) => return result,
    };
    if op.blob {
        return match api.bytes(request, blob_bound(max_bytes)).await {
            Ok(file) => sized(
                blob(op, arguments, &file),
                max_bytes,
                &Over::hint(BLOB_HINT),
            ),
            Err(error) => platform_error(error, max_bytes, &Over::hint(BLOB_HINT)),
        };
    }
    let over = Over::of(&op.name, arguments);
    match api.send(request).await {
        // `204`: the platform answered no document.
        Ok(Value::Null) => {
            let mut done = Map::new();
            done.insert("operation".into(), json!(op.operation_id));
            if let Some(id) = arguments.get("id").and_then(Value::as_str) {
                done.insert("id".into(), json!(id));
            }
            ToolResult::ok(json!({"done": done}))
        }
        Ok(document) => sized(ToolResult::ok(document), max_bytes, &over),
        Err(error) => platform_error(error, max_bytes, &over),
    }
}

/// A non-JSON success as one embedded `resource` item (C5): `blob` base64, `mimeType` the
/// answer's `Content-Type` exactly (`application/octet-stream` without one), `uri`
/// `kn://operations/<operationId>/<path parameters>`; `structuredContent` `{mediaType, bytes}`.
fn blob(op: &Operation, arguments: &Value, file: &kn_module::client::ModuleBytes) -> ToolResult {
    let media_type = file
        .content_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    let ids: Vec<String> = op
        .parameters
        .iter()
        .filter(|p| p.path)
        .map(|p| scalar(arguments.get(&p.name)).unwrap_or_default())
        .collect();
    let uri = format!(
        "{BLOB_URI_PREFIX}{}{}",
        op.operation_id,
        crate::platform::encoded_path(&ids)
    );
    let mut result = ToolResult::ok(json!({"mediaType": media_type, "bytes": file.body.len()}));
    result.content = Some(Box::new(json!([{
        "type": "resource",
        "resource": {
            "uri": uri,
            "mimeType": media_type,
            "blob": base64::engine::general_purpose::STANDARD.encode(&file.body),
        }
    }])));
    result
}

/// A draft's call (spec p8/06 R17): the created plan, plus `approval: {command}`, the command the
/// person runs (the plan's `approveCommand`).
async fn run_draft(
    op: &Operation,
    api: &dyn Api,
    arguments: &Value,
    max_bytes: usize,
) -> ToolResult {
    let request = match plan_request(op, arguments) {
        Ok(request) => request,
        Err(result) => return result,
    };
    let over = Over::of(&op.draft_name, arguments);
    match api.send(request).await {
        Ok(mut document) => {
            let command = document
                .pointer("/data/attributes/approveCommand")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    document
                        .pointer("/data/id")
                        .and_then(Value::as_str)
                        .map(|id| format!("kelta approve {id}"))
                });
            if let (Some(members), Some(command)) = (document.as_object_mut(), command) {
                members.insert("approval".into(), json!({"command": command}));
            }
            sized(ToolResult::ok(document), max_bytes, &over)
        }
        Err(error) => platform_error(error, max_bytes, &over),
    }
}

#[cfg(test)]
#[path = "operations_tests.rs"]
mod tests;
