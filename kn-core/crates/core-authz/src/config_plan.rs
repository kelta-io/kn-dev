//! `POST /api/admin/config/plans`, `…/applies`, `…/approvals` and the apply log (spec p2/31;
//! kn-protocol `openapi/core/config-plans.yaml`): the routes and the one apply coordinator.
//!
//! A plan reads under p2/20's snapshot program and writes nothing. An apply is one connection, one
//! physical transaction and one deadline, in the universal lock order: catalog guard `SHARE`,
//! tenant guard `ACCESS EXCLUSIVE`, the UI fence, the metadata fence exclusive, then the
//! administrator lock only when the plan touches that footprint. It admits the caller under those
//! locks, narrows keeping DDL, recomputes the plan, and runs it through the pipeline as the caller.
//! `core_config` holds the engine; this module holds who may run it and in what transaction.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use crate::records::UserWritePlan;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::body::{Target, resource_object};
use core_config::bundle::{self, Bundle, BundleError, Installed, SeedAction};
use core_config::plan::{AccessEntry, Action, Inputs, Packaged, Packages, Plan, PlanError, Step, compute};
use core_config::run::{self, RunError};
use core_config::tree::{self, Desired, Mode, Received, TreeLimits, items};
use core_config_tree::{TreeFile, path};
use core_metadata::apply::ApplyContext;
use core_metadata::config::{ConfigTypes, Snapshot};
use core_metadata::error::WriteError;
use core_metadata::graph::NodeId;
use core_metadata::natural_key::natural_key;
use core_metadata::pipeline::Request;
use core_metadata::store::{self, Tx};
use core_metadata::{Actor, export, fields, loader};
use core_model::SystemCollectionRegistry;
use core_settings::api::RequestHead;
use core_settings::authz::VIEW_SETUP;
use kn_db::{DbError, TenantTx};
use kn_jsonapi::{LinkBuilder, Policy, QueryParams, page_meta};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::Row as _;
use uuid::Uuid;

use crate::access::{self, Inputs as AccessInputs};
use crate::api::AuthzState;
use crate::caller::Caller;
use crate::config_export::{EXPORT_INCOMPLETE_VISIBILITY, Frozen, check_packages, read_facts, sees_all};
use crate::error::{ApiError, created, document, meta};
use crate::principal;
use crate::profiles::{FIELD_GRANTS, OBJECT_GRANTS, SYSTEM_GRANTS};
use core_identity_data::me::Principal;

/// The plan's resource type.
pub const CONFIG_PLANS: &str = "config-plans";
/// The log's resource type.
pub const CONFIG_APPLIES: &str = "config-applies";
/// The approval's resource type.
pub const CONFIG_APPROVALS: &str = "config-approvals";

/// `config.apply.max-steps`.
pub(crate) const MAX_STEPS: &str = "config.apply.max-steps";
/// `config.apply.max-files`.
pub(crate) const MAX_FILES: &str = "config.apply.max-files";
/// `config.apply.public-ddl-lock-timeout-ms`.
pub(crate) const PUBLIC_DDL_LOCK_TIMEOUT: &str = "config.apply.public-ddl-lock-timeout-ms";
/// `config.apply.admin-deadline-seconds`.
pub(crate) const ADMIN_DEADLINE: &str = "config.apply.admin-deadline-seconds";
/// `config.apply.approval-ttl-seconds`.
pub(crate) const APPROVAL_TTL: &str = "config.apply.approval-ttl-seconds";
const LOCK_TIMEOUT: &str = "config.apply.lock-timeout-ms";
pub(crate) const DEADLINE: &str = "config.apply.deadline-seconds";
/// Kn-dev spec p8/13 Q2: the records a plan reads per added or changed field condition.
const CONDITION_CHECK_MAX: &str = "config.plan.condition-check-max-records";
const DESTRUCTIVE_BY_PAT: &str = "config.apply.destructive-by-pat";
const DDL_LOCK_TIMEOUT: &str = "metadata.ddl.lock-timeout-ms";

const DEFAULT_ENVIRONMENT: &str = "default";
const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";
const API_ACCESS: &str = "API_ACCESS";
const SYSTEM_PERMISSIONS: &str = "profile-system-permissions";
const PROFILES: &str = "profiles";
const RETRY_AFTER_SECS: u32 = 2;

/// The plan and apply routes take no query parameter.
pub(crate) const POLICY: Policy = Policy::NONE;
/// The log is paged.
pub(crate) const LOG_POLICY: Policy = Policy::new().page();

const REQUIRED: &str = "Planning the config needs the VIEW_SETUP permission";
const APPLY_REQUIRED: &str = "Applying the config needs the VIEW_SETUP and CUSTOMIZE_APPLICATION permissions";

pub(crate) const INSTALLS: &str =
    "SELECT package_key, version, package_hash FROM package_install WHERE tenant_id = $1 ORDER BY package_key";
/// The apply's actor; its profile is its bound assignment's `$3` (kn-dev spec p9/02 R26), live.
const ACTOR: &str = "SELECT u.status, u.user_type, \
     (SELECT oa.profile_id FROM org_assignment oa WHERE oa.tenant_id = u.tenant_id AND oa.user_id = u.id \
       AND oa.id = $3 AND oa.status = 'ACTIVE'), a.revision, t.status FROM platform_user u \
     JOIN authz_revision a ON a.tenant_id = u.tenant_id JOIN tenant t ON t.id = u.tenant_id \
     WHERE u.tenant_id = $1 AND u.id = $2";
const INSERT_APPLY: &str = "INSERT INTO config_apply (id, tenant_id, environment, mode, tree_digest, plan_digest, \
     base_digest, outcome, error_code, counts, destructive_count, self_lockout, actor_id, approver_id, request_id, \
     started_at, finished_at, bundle_name, bundle_version, actor_via_id, origin) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, \
     $9, $10, $11, $12, $13, $14, $15, $16::timestamptz, clock_timestamp(), $17, $18, $19, $20)";
const READ_ONE: &str = "SELECT id, environment, mode, tree_digest, plan_digest, base_digest, outcome, error_code, \
     counts, destructive_count, self_lockout, actor_id, approver_id, request_id, bundle_name, bundle_version, actor_via_id, \
     to_json(started_at) #>> '{}' AS started_at, to_json(finished_at) #>> '{}' AS finished_at FROM config_apply \
     WHERE tenant_id = $1 AND id = $2";
const READ_PAGE: &str = "SELECT id, environment, mode, tree_digest, plan_digest, base_digest, outcome, error_code, \
     counts, destructive_count, self_lockout, actor_id, approver_id, request_id, bundle_name, bundle_version, actor_via_id, \
     to_json(started_at) #>> '{}' AS started_at, to_json(finished_at) #>> '{}' AS finished_at FROM config_apply \
     WHERE tenant_id = $1 ORDER BY config_apply.started_at DESC, id DESC LIMIT $2 OFFSET $3";
const COUNT: &str = "SELECT count(*) FROM config_apply WHERE tenant_id = $1";
const LIVE_APPROVAL: &str = "SELECT id, approver_id FROM config_plan_approval WHERE tenant_id = $1 \
     AND plan_digest = $2 AND consumed_at IS NULL AND expires_at > now() FOR UPDATE";
const CONSUME_APPROVAL: &str = "UPDATE config_plan_approval SET consumed_at = now() WHERE tenant_id = $1 AND id = $2";
const INSERT_APPROVAL: &str = "INSERT INTO config_plan_approval (id, tenant_id, plan_digest, approver_id, expires_at) \
     VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5)) \
     ON CONFLICT (tenant_id, plan_digest) WHERE consumed_at IS NULL \
     DO UPDATE SET approver_id = EXCLUDED.approver_id, expires_at = EXCLUDED.expires_at RETURNING id, to_json(expires_at) #>> '{}' AS expires_at";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAttribute {
    path: String,
    content: String,
}

/// An item entry of the items form (kn-dev spec p5/20 C1).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ItemAttribute {
    config_type: String,
    content: Value,
}

/// A delete entry of the items form: kn-protocol's `ItemReference`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteAttribute {
    #[serde(rename = "type")]
    kind: String,
    key: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attributes {
    environment: Option<String>,
    mode: Option<Mode>,
    files: Option<Vec<FileAttribute>>,
    items: Option<Vec<ItemAttribute>>,
    deletes: Option<Vec<DeleteAttribute>>,
    plan_digest: Option<String>,
    allow_destructive: Option<bool>,
    touches_administrators: Option<bool>,
    bundle: Option<Value>,
}

/// What a request sends: a tree's files, or the items form (kn-dev spec p5/20 C1), which only
/// becomes a tree once the types and the snapshot are read (C2).
#[derive(Debug)]
enum Source {
    Files(Received),
    Items {
        items: Vec<items::ItemEntry>,
        deletes: Vec<items::DeleteEntry>,
    },
}

/// A request that passed the checks that need no data.
#[derive(Debug)]
struct TreeRequest {
    source: Source,
    environment: String,
    mode: Option<Mode>,
    plan_digest: Option<String>,
    allow_destructive: bool,
    touches_administrators: bool,
    /// A bundle's manifest and seed records (kn-dev spec p2/36 R6).
    bundle: Option<Bundle>,
    /// A sandbox copy (kn-dev spec p6/03): server-set, never from a body.
    sandbox: Option<SandboxCopy>,
}

/// What makes a plan a sandbox copy (kn-dev spec p6/03 → Create step 4, Refresh): its scope (C10,
/// C18), the owner's sandbox email the rebinding names (C11), and for a create's copy its provision
/// run (N3, C12).
#[derive(Clone, Debug)]
pub(crate) struct SandboxCopy {
    pub(crate) scope: core_config::scope::Scope,
    pub(crate) owner_email: String,
    pub(crate) create_run: Option<Uuid>,
}

impl TreeRequest {
    /// The digest of the files sent; the items form's tree is derived later (C2), so a log row of
    /// an apply refused before its plan has none.
    fn tree_digest(&self) -> &str {
        match &self.source {
            Source::Files(received) => &received.digest,
            Source::Items { .. } => "",
        }
    }
}

/// `config.managed-by-git`.
use crate::hooks::{CONFIG_MANAGED_BY_GIT, MANAGED_BY_GIT};
/// A seed record's provenance `resource_type` is this and its collection (R17).
pub(crate) const SEED_TYPE_PREFIX: &str = "seed:";
pub(crate) const BUNDLE_PROVENANCE: &str = "SELECT resource_type, natural_key, resource_id, ownership, content_hash \
     FROM package_resource WHERE tenant_id = $1 AND package_key = $2";
const MARK_PARTIAL: &str =
    "UPDATE config_apply SET outcome = 'partial', error_code = $3 WHERE tenant_id = $1 AND id = $2";

fn bundle_error(error: BundleError) -> ApiError {
    let detail = error.to_string();
    match error {
        BundleError::Payload(detail) => ApiError::invalid(detail),
        BundleError::Invalid(problems) => problem("BUNDLE_INVALID", problems.first().cloned().unwrap_or(detail))
            .with_meta(meta(&[("problems", json!(problems))])),
        BundleError::Unmet(requirement) => problem("BUNDLE_REQUIREMENT_UNMET", requirement.clone())
            .with_meta(meta(&[("requirement", json!(requirement))])),
    }
}

fn parse(bytes: &[u8], kind: &str) -> Result<TreeRequest, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not JSON"))?;
    if document
        .as_object()
        .is_some_and(|d| d.keys().any(|k| k != "data" && k != "jsonapi"))
    {
        return Err(ApiError::invalid("The document has an unknown member"));
    }
    let mut data = resource_object(bytes, Target::Create(kind))?;
    if data.keys().any(|k| k != "type" && k != "attributes") {
        return Err(ApiError::invalid("The resource has an unknown member"));
    }
    let attributes = data
        .remove("attributes")
        .ok_or_else(|| ApiError::invalid("The resource has no attributes"))?;
    let attributes: Attributes =
        serde_json::from_value(attributes).map_err(|_| ApiError::invalid("The attributes are not a tree request"))?;
    let environment = attributes.environment.unwrap_or_else(|| DEFAULT_ENVIRONMENT.to_owned());
    path::environment(&environment).map_err(|_| ApiError::invalid("The environment is not a label"))?;
    if kind != CONFIG_PLANS && attributes.plan_digest.is_none() {
        return Err(ApiError::invalid("The request needs a planDigest"));
    }
    let items_form = attributes.items.is_some() || attributes.deletes.is_some();
    // Kn-dev spec p5/20 C1: a request holds files or the items form, never both; the items form is
    // always merge and never a bundle.
    if items_form {
        if attributes.files.is_some() {
            return Err(ApiError::invalid("A request holds files or items, never both"));
        }
        if attributes.mode.is_some_and(|m| m != Mode::Merge) {
            return Err(ApiError::invalid("An items request is always merge"));
        }
        if attributes.bundle.is_some() {
            return Err(ApiError::invalid("An items request carries no bundle"));
        }
        let items: Vec<items::ItemEntry> = attributes
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|i| items::ItemEntry {
                config_type: i.config_type,
                content: i.content,
            })
            .collect();
        let deletes: Vec<items::DeleteEntry> = attributes
            .deletes
            .unwrap_or_default()
            .into_iter()
            .map(|d| items::DeleteEntry {
                kind: d.kind,
                key: d.key,
            })
            .collect();
        if items.is_empty() && deletes.is_empty() {
            return Err(PlanError::TreeEmpty.into());
        }
        return Ok(TreeRequest {
            source: Source::Items { items, deletes },
            environment,
            mode: Some(Mode::Merge),
            plan_digest: attributes.plan_digest,
            allow_destructive: attributes.allow_destructive.unwrap_or(false),
            touches_administrators: attributes.touches_administrators.unwrap_or(false),
            bundle: None,
            sandbox: None,
        });
    }
    let Some(files) = attributes.files else {
        return Err(ApiError::invalid("The request needs files or items"));
    };
    let bundle = attributes.bundle.map(bundle::parse).transpose().map_err(bundle_error)?;
    // R5: a bundle never deletes what it does not name.
    if bundle.is_some() && attributes.mode.is_some_and(|m| m != Mode::Merge) {
        return Err(ApiError::invalid("A bundle's request is always merge"));
    }
    let received = tree::receive(
        files
            .into_iter()
            .map(|f| TreeFile {
                path: f.path,
                content: f.content,
            })
            .collect(),
    )
    .map_err(ApiError::from)?;
    if bundle.is_some() && !received.sealed() {
        return Err(problem("TREE_INVALID", "A bundle's tree must be sealed"));
    }
    Ok(TreeRequest {
        source: Source::Files(received),
        environment,
        mode: attributes.mode,
        plan_digest: attributes.plan_digest,
        allow_destructive: attributes.allow_destructive.unwrap_or(false),
        touches_administrators: attributes.touches_administrators.unwrap_or(false),
        bundle,
        sandbox: None,
    })
}

fn problem(code: &str, detail: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, detail)
}

pub(crate) fn conflict(code: &str, detail: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

fn node_json(node: &NodeId) -> Value {
    json!({"type": node.kind, "key": node.key})
}

fn nodes_json<'n>(nodes: impl IntoIterator<Item = &'n NodeId>) -> Value {
    Value::Array(nodes.into_iter().map(node_json).collect())
}

impl From<PlanError> for ApiError {
    fn from(error: PlanError) -> Self {
        let detail = error.to_string();
        match error {
            PlanError::Payload(detail) => ApiError::invalid(detail),
            PlanError::TreeInvalid(problems) => {
                let pointer = format!("/data/attributes/files/{}", problems.first().map_or(0, |(i, _)| *i));
                let listed: Vec<Value> = problems
                    .iter()
                    .map(|(i, what)| json!({"pointer": format!("/data/attributes/files/{i}"), "detail": what}))
                    .collect();
                let first = problems
                    .first()
                    .map_or_else(|| detail.clone(), |(_, what)| what.clone());
                ApiError::at(StatusCode::UNPROCESSABLE_ENTITY, "TREE_INVALID", first, &pointer)
                    .with_meta(meta(&[("problems", Value::Array(listed))]))
            }
            PlanError::TreeEmpty => problem("TREE_EMPTY", detail),
            PlanError::OverlayMismatch { node, pointer } => problem("OVERLAY_MISMATCH", detail).with_meta(meta(&[
                ("type", json!(node.kind)),
                ("key", json!(node.key)),
                ("pointer", json!(pointer)),
            ])),
            PlanError::EnvValueInBase { node, pointer } => problem("ENV_VALUE_IN_BASE", detail).with_meta(meta(&[
                ("type", json!(node.kind)),
                ("key", json!(node.key)),
                ("pointer", json!(pointer)),
            ])),
            PlanError::NotWritable(items) => {
                let entries: Vec<Unwritable> = items
                    .into_iter()
                    .map(|node| Unwritable {
                        node,
                        reason: Reason::ReadOnly,
                    })
                    .collect();
                problem("ITEM_NOT_WRITABLE", detail).with_meta(meta(&[("items", unwritable_json(&entries))]))
            }
            PlanError::Unresolved(pairs) => {
                let listed: Vec<Value> = pairs
                    .iter()
                    .map(|(from, to)| json!({"from": node_json(from), "to": node_json(to)}))
                    .collect();
                problem("REFERENCE_UNRESOLVED", detail).with_meta(meta(&[("references", Value::Array(listed))]))
            }
            PlanError::Cycle(cycles) => {
                let listed: Vec<Value> = cycles.iter().map(nodes_json).collect();
                problem("REFERENCE_CYCLE", detail).with_meta(meta(&[("cycles", Value::Array(listed))]))
            }
            PlanError::ExcludedInCascade { node, dependants } => conflict("EXCLUDED_ITEM_IN_CASCADE", detail)
                .with_meta(meta(&[
                    ("node", node_json(&node)),
                    ("dependants", nodes_json(&dependants)),
                ])),
            PlanError::InUse { node, dependants } => conflict("IN_USE", detail).with_meta(meta(&[
                ("item", node_json(&node)),
                ("dependants", nodes_json(&dependants)),
            ])),
            PlanError::ReplacePublic(node) => {
                conflict("REPLACE_PUBLIC_REFERENCE", detail).with_meta(meta(&[("item", node_json(&node))]))
            }
            PlanError::Limit(limit) => limit_error(limit),
            PlanError::Items { code, problems } => {
                let pointer = problems
                    .first()
                    .map_or_else(|| "/data/attributes/items".to_owned(), |(p, _)| p.clone());
                let listed: Vec<Value> = problems
                    .iter()
                    .map(|(at, what)| json!({"pointer": at, "detail": what}))
                    .collect();
                let first = problems
                    .first()
                    .map_or_else(|| detail.clone(), |(_, what)| what.clone());
                ApiError::at(StatusCode::UNPROCESSABLE_ENTITY, code, first, &pointer)
                    .with_meta(meta(&[("problems", Value::Array(listed))]))
            }
        }
    }
}

fn limit_error(limit: &str) -> ApiError {
    problem(
        "APPLY_LIMIT_EXCEEDED",
        format!("The tree passes {limit}; nothing was changed"),
    )
    .with_meta(meta(&[("limit", json!(limit))]))
}

pub(crate) fn schema_busy() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        core_metadata::definitions::SCHEMA_BUSY,
        "Another configuration change holds this tenant; retry",
    )
    .with_retry_after(RETRY_AFTER_SECS)
}

pub(crate) fn lock_error(error: DbError) -> ApiError {
    match error {
        DbError::LockTimeout => schema_busy(),
        other => ApiError::busy(&other),
    }
}

/// The packaged content of a row: the embedded package, by natural key.
pub(crate) struct Embedded<'a>(pub(crate) &'a SystemCollectionRegistry);

impl Packages for Embedded<'_> {
    fn content(&self, package: &str, node: &NodeId) -> Option<Packaged> {
        let registry = self.0;
        let collection = registry.get(&node.kind)?;
        let packages = std::iter::once(registry.package()).chain(registry.content_packages());
        let found = packages
            .into_iter()
            .find(|p| core_metadata::config::package_provenance(p.key()) == package)?;
        let record = found.records_of(&node.kind)?.records.iter().find(|record| {
            natural_key(collection, record, &mut |_, value| value.as_str().map(str::to_owned)).as_deref()
                == Some(node.key.as_str())
        })?;
        Some(Packaged {
            form: loader::packaged_form(collection, record),
            package: found.key().to_owned(),
            version: found.version.clone(),
        })
    }
}

/// R11: the caller may read every item the plan compares, or the whole plan is refused. A hidden
/// row must never read as a delete. Without a `plan` (a module package's check before its plan)
/// the rule covers the whole tree; with one, [`compared_kinds`] decides (kn-dev spec p5/15 C11).
pub(crate) fn check_visibility(
    inputs: &AccessInputs,
    types: &ConfigTypes,
    snapshot: &Snapshot,
    desired: &Desired,
    plan: Option<&Plan>,
) -> Result<(), ApiError> {
    for kind in compared_kinds(snapshot, desired, plan.map(|plan| plan.steps.as_slice())) {
        if !sees_all(inputs, types, kind) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                EXPORT_INCOMPLETE_VISIBILITY,
                format!("The caller cannot read all of {kind}"),
            ));
        }
    }
    Ok(())
}

/// The types a plan compares (kn-dev spec p5/15 C11, amending spec p2/31 R11). A `merge` plan (the
/// items form, a merge tree, a bundle) acts only on what it names: the types of its items, its
/// deletes, and every step and cascade member it lists. A `full` plan deletes what it omits, so
/// it compares every type with an in-tree item in the tenant too.
pub(crate) fn compared_kinds<'a>(
    snapshot: &'a Snapshot,
    desired: &'a Desired,
    steps: Option<&'a [Step]>,
) -> std::collections::BTreeSet<&'a str> {
    let mut kinds: std::collections::BTreeSet<&str> = desired
        .items
        .keys()
        .chain(desired.deletes.iter())
        .map(|node| node.kind.as_str())
        .collect();
    match steps {
        Some(steps) if desired.mode == Mode::Merge => {
            for step in steps {
                kinds.insert(step.node.kind.as_str());
                kinds.extend(step.cascade.iter().map(|member| member.kind.as_str()));
            }
        }
        _ => kinds.extend(
            snapshot
                .items
                .values()
                .filter(|item| item.in_tree)
                .map(|item| item.node.kind.as_str()),
        ),
    }
    kinds
}

/// Why a step is unwritable for its caller (kn-dev spec p5/15 C8, amending spec p2/31 R49): the
/// `reason` of an `unwritable` entry and of `ITEM_NOT_WRITABLE`'s `meta.items[]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reason {
    /// R49's settings rule: the definition's `writePermission`, or a protected definition.
    Setting,
    /// The caller's write decision on the type's collection refuses the step's action.
    Permission,
    /// A delegated caller never writes this type ([`crate::delegated::REFUSED_TYPES`]), or a check
    /// cannot be decided on the meet (C7).
    Delegated,
    /// A delegated save would switch a flow or schedule on (C9 (a)).
    ActivationNeedsSession,
    /// The engine's own refusal: a package, platform or read-only row (spec p2/31).
    ReadOnly,
}

impl Reason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Setting => "setting",
            Self::Permission => "permission",
            Self::Delegated => "delegated",
            Self::ActivationNeedsSession => "activation-needs-session",
            Self::ReadOnly => "read-only",
        }
    }
}

/// One unwritable step of a plan.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Unwritable {
    pub(crate) node: NodeId,
    pub(crate) reason: Reason,
}

fn unwritable_json(entries: &[Unwritable]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| json!({"type": e.node.kind, "key": e.node.key, "reason": e.reason.as_str()}))
            .collect(),
    )
}

/// `422 ITEM_NOT_WRITABLE` of `entries`, each with its reason (C8).
pub(crate) fn not_writable(entries: &[Unwritable]) -> ApiError {
    let nodes: Vec<NodeId> = entries.iter().map(|e| e.node.clone()).collect();
    let detail = PlanError::NotWritable(nodes).to_string();
    problem("ITEM_NOT_WRITABLE", detail).with_meta(meta(&[("items", unwritable_json(entries))]))
}

/// What a plan's caller-dependent fields say (R22, R24, R49), outside the digest.
#[derive(Debug, Default)]
struct ForCaller {
    self_lockout: bool,
    unwritable: Vec<Unwritable>,
    /// Kn-dev spec p5/15 C9 (b): a delegated step that switches a flow or schedule off. Each is
    /// destructive for this caller.
    deactivations: Vec<NodeId>,
}

impl ForCaller {
    fn destructive(&self, plan: &Plan) -> bool {
        plan.destructive() || self.self_lockout || !self.deactivations.is_empty()
    }
}

/// Whether `record` switches its flow or schedule on.
fn active(record: Option<&Map<String, Value>>) -> bool {
    record
        .and_then(|r| r.get(crate::delegated::ACTIVE))
        .and_then(Value::as_bool)
        == Some(true)
}

/// The access action a step writes, `None` for a step that writes no row of its type.
fn written_action(action: Action) -> Option<access::Action> {
    match action {
        Action::Create => Some(access::Action::Create),
        Action::Update | Action::Reset => Some(access::Action::Edit),
        Action::Replace | Action::Delete => Some(access::Action::Delete),
        Action::Adopt | Action::KeepModified | Action::KeepDeleted | Action::Orphan => None,
    }
}

/// R22: the permissions admission rests on, read from the grant types' definitions.
fn admission_permissions(types: &ConfigTypes) -> Vec<String> {
    let mut needed = vec![
        API_ACCESS.to_owned(),
        VIEW_SETUP.to_owned(),
        CUSTOMIZE_APPLICATION.to_owned(),
    ];
    for t in types.iter() {
        if let Some(collection) = types.collection(&t.name).filter(|c| c.spec.grants) {
            needed.extend(collection.spec.read_permission.iter().flatten().cloned());
            needed.extend(collection.spec.write_permission.iter().flatten().cloned());
        }
    }
    needed
}

fn for_caller(
    plan: &Plan,
    snapshot: &Snapshot,
    types: &ConfigTypes,
    principal: &Principal,
    inputs: &AccessInputs,
    frozen: &Frozen,
) -> ForCaller {
    let delegated = principal.delegation.is_some();
    let needed = admission_permissions(types);
    let own_profile = principal
        .profile_id
        .and_then(|id| snapshot.key_of(PROFILES, &id.to_string()).map(str::to_owned));
    let removes_own = |node: &NodeId| {
        node.kind == SYSTEM_PERMISSIONS
            && snapshot.items.get(node).is_some_and(|item| {
                item.content.get("profileId").and_then(Value::as_str) == own_profile.as_deref()
                    && item
                        .content
                        .get("permissionName")
                        .and_then(Value::as_str)
                        .is_some_and(|p| needed.iter().any(|n| n == p))
            })
    };
    let self_lockout = plan
        .steps
        .iter()
        .any(|step| (step.action == Action::Delete && removes_own(&step.node)) || step.cascade.iter().any(removes_own));
    let mut unwritable: Vec<Unwritable> = Vec::new();
    let mut deactivations = Vec::new();
    // Kn-dev spec p4/02 C15: a grant of a platform-owned profile (a module's service profile) is
    // the platform's, like the profile itself, so no plan adds, edits or removes one.
    let platform_profile = |record: &Map<String, Value>| {
        record.get("profileId").and_then(Value::as_str).is_some_and(|profile| {
            snapshot
                .items
                .get(&NodeId::new(PROFILES, profile))
                .is_some_and(|item| item.provenance == core_metadata::config::PLATFORM)
        })
    };
    for step in &plan.steps {
        let kind = step.node.kind.as_str();
        let desired = desired_or_stored(plan, snapshot, &step.node);
        let stored = snapshot.items.get(&step.node).map(|item| &item.content);
        let reason = if delegated && crate::delegated::REFUSED_TYPES.contains(&kind) {
            // C7 (a): never decided one-sided on the caller's own profile.
            Some(Reason::Delegated)
        } else if kind == kn_settings::SETTING_VALUES
            && desired
                .as_ref()
                .and_then(|r| frozen.definition_of(r))
                .is_some_and(|definition| {
                    !principal.has_write(&definition.write_permission)
                        || (definition.protected && !principal.platform_admin)
                })
        {
            Some(Reason::Setting)
        } else if kind == crate::hooks::ORG_NODE_TEMPLATES
            && desired.as_ref().is_some_and(|r| {
                crate::hooks::template_setting_keys(r).iter().any(|key| {
                    frozen.definition_named(key).is_some_and(|definition| {
                        !principal.has_write(&definition.write_permission)
                            || (definition.protected && !principal.platform_admin)
                    })
                })
            })
        {
            // Kn-dev spec p9/12 R3: a template writes no node value its author could not.
            Some(Reason::Setting)
        } else if [SYSTEM_GRANTS, OBJECT_GRANTS, FIELD_GRANTS].contains(&kind)
            && (desired.as_ref().is_some_and(platform_profile) || stored.is_some_and(platform_profile))
        {
            Some(Reason::Permission)
        } else if written_action(step.action).is_some_and(|action| !writes(inputs, kind, action)) {
            // C8: the caller's write decision on the collection, as the record API decides it.
            Some(Reason::Permission)
        } else if delegated
            && crate::delegated::DRAFT_TYPES.contains(&kind)
            && step.action != Action::Delete
            && written_action(step.action).is_some()
            && active(plan.expected.get(&step.node).and_then(Option::as_ref))
        {
            // C9 (a): the hook writes it inactive, so the plan would not converge.
            Some(Reason::ActivationNeedsSession)
        } else {
            None
        };
        if let Some(reason) = reason {
            unwritable.push(Unwritable {
                node: step.node.clone(),
                reason,
            });
            continue;
        }
        // C9 (b): an agent never switches off a running flow or schedule on its own.
        if delegated
            && crate::delegated::DRAFT_TYPES.contains(&kind)
            && matches!(step.action, Action::Update | Action::Replace | Action::Reset)
            && active(stored)
            && !active(plan.expected.get(&step.node).and_then(Option::as_ref))
        {
            deactivations.push(step.node.clone());
        }
    }
    ForCaller {
        self_lockout,
        unwritable,
        deactivations,
    }
}

/// Whether the caller's write decision on `kind`'s collection admits `action`.
fn writes(inputs: &AccessInputs, kind: &str, action: access::Action) -> bool {
    inputs
        .collections
        .iter()
        .find(|c| c.name == kind)
        .is_some_and(|c| access::allowed(&inputs.grants, &inputs.catalog, c, action))
}

fn desired_or_stored(plan: &Plan, snapshot: &Snapshot, node: &NodeId) -> Option<Map<String, Value>> {
    plan.expected
        .get(node)
        .cloned()
        .flatten()
        .or_else(|| snapshot.items.get(node).map(|item| item.content.clone()))
}

/// What a plan was computed from, besides the request.
struct Computed {
    plan: Plan,
    snapshot: Snapshot,
    desired: Desired,
    installed: Option<Installed>,
    /// A sandbox copy's rebound values (kn-dev spec p6/03 C11).
    rebound: Vec<core_config::copy::Rebound>,
    /// The problems of the checks the computation runs (kn-dev spec p8/09 R5, p8/14 R4): each
    /// caller refuses on any, the plan route with its own checks' problems (kn-dev spec p8/17 R12).
    problems: Vec<PlanProblem>,
}

/// The sandbox's `ACTIVE` users' emails, lower-cased (kn-dev spec p6/03 C11).
const ACTIVE_EMAILS: &str = "SELECT lower(email) FROM platform_user WHERE tenant_id = $1 AND status = 'ACTIVE'";

/// Kn-dev spec p6/03 C12: the sandbox holds nothing but its package: no `config-applies` row and no
/// version of a config item written by anything but a platform writer.
const PRISTINE: &str = "SELECT NOT EXISTS (SELECT 1 FROM config_apply WHERE tenant_id = $1 AND outcome = 'applied') \
     AND NOT EXISTS (SELECT 1 FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id \
     AND c.id = v.collection_id WHERE v.tenant_id = $1 AND v.change_source <> 'SYSTEM' AND c.name = ANY($2))";

/// Kn-dev spec p6/03 N3: the committed copy of a create's provision run.
const COPIED: &str =
    "SELECT id FROM config_apply WHERE tenant_id = $1 AND request_id = $2 AND outcome = 'applied' LIMIT 1";

/// `sandbox-refresh-plans`.
pub(crate) const SANDBOX_REFRESH_PLANS: &str = "sandbox-refresh-plans";
/// `sandbox-refreshes`.
pub(crate) const SANDBOX_REFRESHES: &str = "sandbox-refreshes";
/// The sandbox tenant is not `ACTIVE` under the guard (S5).
pub(crate) const SANDBOX_ARCHIVED: &str = "SANDBOX_ARCHIVED";
/// The sandbox changed before its create's copy (C12).
pub(crate) const SANDBOX_CHANGED_BEFORE_COPY: &str = "SANDBOX_CHANGED_BEFORE_COPY";
/// `config_apply.origin` of a sandbox copy.
const SANDBOX_OWNER_ORIGIN: &str = "sandbox-owner";

/// R16 of p2/37: under `block`, a bundle is refused like any other config write outside a tree.
async fn check_not_managed(state: &AuthzState, tx: &TenantTx<'_>) -> Result<(), ApiError> {
    let mode = state
        .settings
        .tenant(tx.tenant())
        .await
        .map_err(|e| ApiError::busy(&e))?
        .get_or(MANAGED_BY_GIT, "off".to_owned());
    if mode == "block" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            CONFIG_MANAGED_BY_GIT,
            "This tenant's configuration is managed by git; a bundle is installed through the repository",
        ));
    }
    Ok(())
}

/// What a bundle plan reads (p2/36 R8, R10, R14, R17): the requirement against the installs,
/// the bundle's provenance rows and the seed records that already exist.
async fn read_installed(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    types: &ConfigTypes,
    snapshot: &Snapshot,
    desired: &Desired,
    bundle: &Bundle,
    installs: &[(String, String, String)],
) -> Result<Installed, ApiError> {
    check_not_managed(state, tx).await?;
    let key = bundle::package_key(&bundle.manifest.name);
    let versions: BTreeMap<String, String> = installs.iter().map(|(k, v, _)| (k.clone(), v.clone())).collect();
    bundle::check_requires(
        &bundle.manifest,
        &state.pipeline.registry().package().version,
        &versions,
    )
    .map_err(bundle_error)?;
    let collection_named = |name: &str| NodeId::new("collections", name);
    let mut problems = Vec::new();
    for record in &bundle.seed {
        if let Some(field) = record.relationships.get("field")
            && field.is_definition_field(&record.collection, "field")
        {
            let node = NodeId::new("fields", &field.key);
            if !snapshot.items.contains_key(&node) && !desired.items.contains_key(&node) {
                problems.push(format!("{}: no definition field named {}", record.key, field.key));
            }
        }
        let node = collection_named(&record.collection);
        if !snapshot.items.contains_key(&node) && !desired.items.contains_key(&node) {
            problems.push(format!(
                "{} is no collection of this tenant or the tree",
                record.collection
            ));
        }
    }
    if !problems.is_empty() {
        return Err(bundle_error(BundleError::Invalid(problems)));
    }
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(String, String, Uuid, String, Option<String>)> = sqlx::query_as(BUNDLE_PROVENANCE)
        .bind(tenant)
        .bind(&key)
        .fetch_all(tx.conn())
        .await?;
    let mut provenance = BTreeMap::new();
    let mut recorded = std::collections::BTreeSet::new();
    for (kind, natural, id, ownership, hash) in rows {
        if kind.starts_with(SEED_TYPE_PREFIX) {
            recorded.insert(id);
        } else if types.collection(&kind).is_some()
            && let Some(ownership) = core_metadata::config::Ownership::parse(&ownership)
        {
            provenance.insert(NodeId::new(&kind, &natural), bundle::ProvenanceRow { ownership, hash });
        }
    }
    let order = bundle::insert_order(&bundle.seed).map_err(bundle_error)?;
    let mut by_collection: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    for record in &bundle.seed {
        // A collection the tree creates holds no row yet.
        if snapshot.items.contains_key(&collection_named(&record.collection)) {
            by_collection
                .entry(record.collection.as_str())
                .or_default()
                .push(bundle::seed_id(&bundle.manifest.name, &record.collection, &record.key));
        }
    }
    let mut present = std::collections::BTreeSet::new();
    for (collection, ids) in by_collection {
        let sql = match collection {
            core_metadata::defined_sets::SETS => {
                Some("SELECT id FROM field_definition_set WHERE tenant_id = $1 AND id = ANY($2)")
            }
            core_metadata::defined_sets::ITEMS => {
                Some("SELECT id FROM field_definition WHERE tenant_id = $1 AND id = ANY($2)")
            }
            _ => None,
        };
        if let Some(sql) = sql {
            present.extend(
                sqlx::query_scalar::<_, Uuid>(sql)
                    .bind(tenant)
                    .bind(ids)
                    .fetch_all(tx.conn())
                    .await?,
            );
        } else {
            present.extend(core_storage::engine::existing_ids(tx, collection, &ids).await?);
        }
    }
    let seed = bundle::decide_seed(&bundle.manifest.name, &bundle.seed, &order, &present, &recorded);
    let install = installs
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, version, hash)| (version.clone(), hash.clone()));
    Ok(Installed {
        key,
        bundle: bundle.clone(),
        install,
        provenance,
        seed,
        keep: std::collections::BTreeSet::new(),
        host_types: std::collections::BTreeSet::new(),
        grants_follow: false,
    })
}

/// Hydration, then the comparison, in `tx` under whichever guards its program took.
async fn compute_plan(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    frozen: &Frozen,
    types: &ConfigTypes,
    request: &TreeRequest,
) -> Result<Computed, ApiError> {
    let limits = TreeLimits {
        apply_files: frozen.limit(MAX_FILES)?,
        export_files: frozen.limit(crate::config_export::MAX_FILES)?,
        export_content_bytes: frozen.limit(crate::config_export::MAX_CONTENT_BYTES)?,
    };
    match &request.source {
        Source::Files(received) => received.check(&limits)?,
        // C1: at most `config.apply.max-files` entries of each list, checked before any read.
        Source::Items { items, deletes } => {
            if items.len() > limits.apply_files || deletes.len() > limits.apply_files {
                return Err(PlanError::Limit(MAX_FILES).into());
            }
        }
    }
    check_packages(state, tx, frozen).await?;
    let snapshot = export::load(
        &mut Tx::Tenant(tx),
        types,
        state.pipeline.hooks(),
        frozen,
        frozen.bounds()?,
    )
    .await?;
    let mut desired = match &request.source {
        Source::Files(received) => {
            // Kn-dev spec p6/03 C18: a sandbox copy's sealed tree excludes types, yet its plan is
            // a scoped full one (`Scope::narrow` below sets the mode).
            let mode = if request.sandbox.is_some() { None } else { request.mode };
            tree::hydrate(received, &request.environment, mode, types, frozen, &snapshot)?
        }
        Source::Items {
            items: entries,
            deletes,
        } => {
            // Kn-dev spec p5/20 C2, C3: the authored merge tree the items stand for, then its deletes.
            let derived = items::derive(entries, &request.environment, types, frozen, &snapshot)?;
            derived.received.check(&limits)?;
            let mut desired = tree::hydrate(
                &derived.received,
                &request.environment,
                Some(Mode::Merge),
                types,
                frozen,
                &snapshot,
            )
            .map_err(|e| items::relocate(e, derived.items))?;
            desired.deletes = items::deletes(deletes, &desired.items, types, &snapshot)?;
            desired
        }
    };
    if request.bundle.is_some() {
        // R5: whatever the sealed selection derives, a bundle merges.
        desired.mode = Mode::Merge;
    }
    let tenant = tx.tenant().as_uuid();
    let mut rebound = Vec::new();
    if let Some(copy) = &request.sandbox {
        // Kn-dev spec p6/03 C18: a scoped full plan; C11: the principals rebound to the owner.
        copy.scope.narrow(&mut desired);
        let present: Vec<String> = sqlx::query_scalar(ACTIVE_EMAILS)
            .bind(tenant)
            .fetch_all(tx.conn())
            .await?;
        let present = present.into_iter().collect();
        rebound = core_config::copy::rebind(&mut desired, types, frozen, &snapshot, &present, &copy.owner_email);
    }
    let catalog = fields::tenant_catalog(state.pipeline.registry(), &mut Tx::Tenant(tx)).await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(INSTALLS).bind(tenant).fetch_all(tx.conn()).await?;
    let installed = match &request.bundle {
        Some(bundle) => Some(read_installed(state, tx, types, &snapshot, &desired, bundle, &rows).await?),
        None => None,
    };
    let installs = rows
        .into_iter()
        .map(|(key, version, hash)| json!({"key": key, "version": version, "hash": hash}))
        .collect();
    let plan = compute(&Inputs {
        tenant,
        types,
        catalog: &catalog,
        platform: frozen,
        snapshot: &snapshot,
        desired: &desired,
        packages: &Embedded(state.pipeline.registry()),
        installs,
        max_steps: frozen.limit(MAX_STEPS)?,
        bundle: installed.as_ref(),
        scope: request.sandbox.as_ref().map(|copy| &copy.scope),
    })?;
    // Kn-dev spec p8/09 R5: a metric's write check runs in the plan too, so a plan shows it.
    let removed = removed_nodes(&plan.steps, &plan.cascades, &desired);
    let end = core_metadata::plan_checks::EndState::new(&snapshot, &desired.items, &removed);
    let mut problems = metric_problems(state, tx, &request.source, &desired, &snapshot, &end).await?;
    // Kn-dev spec p8/14 R4: so does the icon check.
    problems.extend(icon_problems(
        state.pipeline.registry(),
        types,
        &request.source,
        &desired,
        &snapshot,
    ));
    Ok(Computed {
        plan,
        snapshot,
        desired,
        installed,
        rebound,
        problems,
    })
}

/// Kn-dev spec p8/09 R5: the write check of each `metrics` item the plan writes (one that differs
/// from the tenant's), against the plan's end state (kn-dev spec p8/17 R10): one `METRIC_INVALID`
/// problem per problem, at the item's `content` pointer (kn-dev spec p8/17 R12).
async fn metric_problems(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    source: &Source,
    desired: &Desired,
    snapshot: &Snapshot,
    end: &core_metadata::plan_checks::EndState<'_>,
) -> Result<Vec<PlanProblem>, ApiError> {
    let written: Vec<(String, Map<String, Value>)> = desired
        .items
        .iter()
        .filter(|(node, item)| {
            node.kind == crate::metrics::METRICS
                && snapshot.items.get(*node).is_none_or(|stored| &stored.content != *item)
        })
        .map(|(node, item)| (node.key.clone(), item.clone()))
        .collect();
    let found = crate::metrics::plan_problems(state.pipeline.registry(), &state.settings, tx, end, written).await?;
    let registry = state.pipeline.registry();
    let mut problems = Vec::new();
    for (key, errors) in &found {
        let node = NodeId::new(crate::metrics::METRICS, key);
        let content = content_pointer(registry, source, &node);
        for error in errors {
            let field = error.field.clone().unwrap_or_default();
            let object = json!({
                "code": crate::metrics::METRIC_INVALID,
                "detail": error.message,
                "source": {"pointer": format!("/data/attributes/{field}")},
            });
            problems.push(PlanProblem::located(&node, content.as_deref(), object));
        }
    }
    Ok(problems)
}

/// `422 ICON_UNKNOWN` (kn-dev spec p8/14 R4).
pub const ICON_UNKNOWN: &str = "ICON_UNKNOWN";

/// The `content` pointer of `node`'s entry in the items form; `None` in the files form.
fn content_pointer(registry: &SystemCollectionRegistry, source: &Source, node: &NodeId) -> Option<String> {
    let Source::Items { items, .. } = source else {
        return None;
    };
    items
        .iter()
        .position(|entry| {
            entry.config_type == node.kind
                && registry.get(&node.kind).is_some_and(|collection| {
                    entry.content.as_object().is_some_and(|content| {
                        natural_key(collection, content, &mut |_, value| value.as_str().map(str::to_owned)).as_deref()
                            == Some(node.key.as_str())
                    })
                })
        })
        .map(|index| format!("/data/attributes/items/{index}/content"))
}

/// Kn-dev spec p8/14 R4: the icon check of each item the plan writes (one that differs from the
/// tenant's): an icon member that names no icon of the set is one `ICON_UNKNOWN` problem at the
/// member's pointer. A name the stored item already holds at the same pointer is not judged again.
fn icon_problems(
    registry: &SystemCollectionRegistry,
    types: &ConfigTypes,
    source: &Source,
    desired: &Desired,
    snapshot: &Snapshot,
) -> Vec<PlanProblem> {
    let mut problems = Vec::new();
    for (node, item) in &desired.items {
        let stored = snapshot.items.get(node).map(|stored| &stored.content);
        if stored == Some(item) {
            continue;
        }
        let found = core_metadata::icons::item_problems(types, &node.kind, item, stored);
        if found.is_empty() {
            continue;
        }
        let content = content_pointer(registry, source, node);
        for error in found {
            let field = error.field.clone().unwrap_or_default();
            let object = json!({
                "code": ICON_UNKNOWN,
                "detail": error.message,
                "source": {"pointer": format!("/data/attributes/{field}")},
            });
            problems.push(PlanProblem::located(node, content.as_deref(), object));
        }
    }
    problems
}

/// `config.plan.max-problems` (kn-dev spec p8/17 R12).
const MAX_PROBLEMS: &str = "config.plan.max-problems";

/// One problem of a refused plan (kn-dev spec p8/17 R12): a JSON:API error object with the code
/// the apply would give, its `source.pointer` into the request and `meta.item`.
#[derive(Clone, Debug)]
pub(crate) struct PlanProblem(Value);

impl PlanProblem {
    /// `error`, an error object whose `source.pointer` is under `/data/attributes` of the item's
    /// own row, located in the request: under `content` in the items form, at `files` (the item
    /// and attribute named in `detail`) in the files form.
    fn located(node: &NodeId, content: Option<&str>, mut error: Value) -> Self {
        let pointer = error["source"]["pointer"].as_str().unwrap_or_default().to_owned();
        let rest = pointer.strip_prefix("/data/attributes").unwrap_or(&pointer).to_owned();
        match content {
            Some(content) => error["source"] = json!({"pointer": format!("{content}{rest}")}),
            None => {
                let detail = error["detail"].as_str().unwrap_or_default().to_owned();
                error["detail"] = json!(format!("{} '{}' {rest}: {detail}", node.kind, node.key));
                error["source"] = json!({"pointer": "/data/attributes/files"});
            }
        }
        error["status"] = json!("422");
        error["title"] = json!("Unprocessable Content");
        let item = json!({"type": node.kind, "key": node.key});
        match error.get_mut("meta").and_then(Value::as_object_mut) {
            Some(meta) => {
                meta.insert("item".into(), item);
            }
            None => error["meta"] = json!({"item": item}),
        }
        Self(error)
    }
}

/// A plan refused for `problems` (kn-dev spec p8/17 R12): `422`, one error per problem, at most
/// `max`; past it the last kept error says `meta.truncated: true`.
fn refused(mut problems: Vec<PlanProblem>, max: usize) -> ApiError {
    let truncated = problems.len() > max;
    problems.truncate(max);
    let mut errors: Vec<Value> = problems.into_iter().map(|problem| problem.0).collect();
    if truncated && let Some(last) = errors.last_mut() {
        last["meta"]["truncated"] = json!(true);
    }
    ApiError::many(StatusCode::UNPROCESSABLE_ENTITY, errors)
}

/// The refusal of a computation's problems, if any.
fn refuse(state: &AuthzState, problems: Vec<PlanProblem>) -> Result<(), ApiError> {
    if problems.is_empty() {
        return Ok(());
    }
    let max = state.settings.platform().get::<u64>(MAX_PROBLEMS).unwrap_or(200);
    Err(refused(problems, usize::try_from(max).unwrap_or(200)))
}

/// The steps whose items the plan checks (kn-dev spec p8/17 R9, R13, R15): a created, updated or
/// replaced `ui-views` or `fields` item that is writable and differs from the stored one. Empty
/// means the plan reads nothing more.
fn checked_steps<'p>(
    steps: &'p [Step],
    snapshot: &Snapshot,
    desired: &Desired,
    unwritable: &[Unwritable],
) -> Vec<&'p Step> {
    steps
        .iter()
        .filter(|step| matches!(step.action, Action::Create | Action::Update | Action::Replace))
        .filter(|step| {
            step.node.kind == "ui-views"
                || step.node.kind == core_model::kernel::FIELDS
                || step.node.kind == core_model::VALIDATION_RULES
                || step.node.kind == core_metadata::decisions::DECISION_TABLES
                || step.node.kind == core_metadata::flows::FLOWS
        })
        .filter(|step| !unwritable.iter().any(|entry| entry.node == step.node))
        .filter(|step| {
            desired
                .items
                .get(&step.node)
                .is_some_and(|content| snapshot.items.get(&step.node).map(|stored| &stored.content) != Some(content))
        })
        .collect()
}

/// Kn-dev spec p8/17 R9-R13: the save checks of every `ui-views`, `fields`, `validation-rules`,
/// `decision-tables` and (its scripts only) `flows` item the plan writes
/// (created, updated or replaced; an item equal to the stored one is not checked), against the
/// plan's end state, as the planning caller. A step `for_caller` already found unwritable is not
/// checked. Each problem is the apply's error, located in the request.
#[allow(clippy::too_many_arguments)]
async fn save_problems(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    source: &Source,
    plan: &Plan,
    snapshot: &Snapshot,
    desired: &Desired,
    unwritable: &[Unwritable],
    ceilings: &core_metadata::ViewCeilings,
) -> Result<Vec<PlanProblem>, ApiError> {
    const VIEWS: &str = "ui-views";
    let checked = checked_steps(&plan.steps, snapshot, desired, unwritable);
    if checked.is_empty() {
        return Ok(Vec::new());
    }
    let removed = removed_nodes(&plan.steps, &plan.cascades, desired);
    let end_state = core_metadata::plan_checks::EndState::new(snapshot, &desired.items, &removed);
    let stored: BTreeMap<String, core_storage::definition::UserCollection> = core_storage::definition::load_all(tx)
        .await?
        .into_iter()
        .map(|collection| (collection.name.clone(), collection))
        .collect();
    let registry = state.pipeline.registry();
    let tenant = tx.tenant();
    let mut problems = Vec::new();
    let judged = [core_model::kernel::FIELDS, core_model::VALIDATION_RULES];
    if checked.iter().any(|step| judged.contains(&step.node.kind.as_str())) {
        let catalog = {
            let mut write = Tx::Tenant(&mut *tx);
            fields::tenant_catalog(registry, &mut write).await?
        };
        let limits = core_metadata::formulas::FormulaOptions::resolve(&state.settings, Some(tenant))
            .await?
            .limits;
        let mut host = state.pipeline.host_data(tenant).await.unwrap_or_default();
        host.related = Some(end_state.related(&stored, &catalog, registry));
        let inputs = core_metadata::plan_checks::FieldInputs {
            registry,
            catalog: &catalog,
            stored: &stored,
            limits,
            api: true,
            host: Some(&host),
        };
        for step in checked
            .iter()
            .filter(|step| step.node.kind == core_model::kernel::FIELDS)
        {
            let Some(content) = desired.items.get(&step.node) else {
                continue;
            };
            let before = (step.action == Action::Update)
                .then(|| snapshot.items.get(&step.node))
                .flatten();
            let found =
                core_metadata::plan_checks::field_problems(&end_state, &inputs, &step.node.key, content, before);
            let errors = match found {
                Ok(errors) if errors.is_empty() => continue,
                Ok(errors) => WriteError::Validation(errors),
                Err(error) => error,
            };
            problems.extend(write_problems(registry, source, &step.node, errors)?);
        }
        for step in checked
            .iter()
            .filter(|step| step.node.kind == core_model::VALIDATION_RULES)
        {
            let Some(content) = desired.items.get(&step.node) else {
                continue;
            };
            let mut write = Tx::Tenant(&mut *tx);
            let errors = core_metadata::rules::plan_problems(&mut write, &end_state, &inputs, content).await;
            if !errors.is_empty() {
                problems.extend(write_problems(
                    registry,
                    source,
                    &step.node,
                    WriteError::Validation(errors),
                )?);
            }
        }
    }
    // Kn-dev spec p10/05 R34: a decision table's tests run on the plan as on the save.
    let tables: Vec<&&Step> = checked
        .iter()
        .filter(|step| step.node.kind == core_metadata::decisions::DECISION_TABLES)
        .collect();
    if !tables.is_empty() {
        let view = state
            .settings
            .tenant(tenant)
            .await
            .map_err(|_| ApiError::internal(&"decision settings unavailable"))?;
        let limits = core_metadata::decisions::limits_of(&view);
        for step in tables {
            let Some(content) = desired.items.get(&step.node) else {
                continue;
            };
            let mut attributes = (step.action == Action::Update)
                .then(|| snapshot.items.get(&step.node))
                .flatten()
                .map(|item| item.record.clone())
                .unwrap_or_default();
            for (name, value) in content {
                attributes.insert(name.clone(), value.clone());
            }
            let currencies = core_catalogs::money::CurrencyTable::current();
            if let Err(refusal) = core_metadata::decisions::check(&attributes, &limits, currencies) {
                problems.extend(write_problems(registry, source, &step.node, refusal.into())?);
            }
        }
    }
    // Kn-dev spec p8/42 R20: a flow's scripts compile on the plan as on the save.
    if let Some(scripts) = &state.flow_scripts {
        for step in checked
            .iter()
            .filter(|step| step.node.kind == core_metadata::flows::FLOWS)
        {
            if let Some(content) = desired.items.get(&step.node)
                && let Err(refusal) = scripts.check(tenant, content).await
            {
                problems.extend(write_problems(registry, source, &step.node, refusal)?);
            }
        }
    }
    let views: Vec<&&Step> = checked.iter().filter(|step| step.node.kind == VIEWS).collect();
    if let (false, Some(collection)) = (views.is_empty(), registry.get(VIEWS)) {
        let end = crate::views::PlanEnd {
            state: end_state,
            stored: &stored,
        };
        let platform = state.authorization.as_ref().and_then(|a| a.platform_module_routes());
        let plan_views = crate::views::PlanViews {
            ceilings,
            // R13: the apply's hook learns module operations with `MODULE_OPERATIONS_READ`
            // (`VIEW_SETUP`) on the writer's profile; a planner holds `VIEW_SETUP` on the meet,
            // so on its own profile too, or `planned` refused it.
            operations: true,
            platform: platform.map(|routes| &**routes),
            modules: &state.view_modules,
        };
        for step in views {
            let Some(content) = desired.items.get(&step.node) else {
                continue;
            };
            let before = (step.action == Action::Update)
                .then(|| snapshot.items.get(&step.node))
                .flatten()
                .map(|item| &item.record);
            let mut after = before.cloned().unwrap_or_default();
            for (name, value) in content {
                after.insert(name.clone(), value.clone());
            }
            let mut write = Tx::Tenant(&mut *tx);
            let judged =
                crate::views::plan_problems(&mut write, registry, collection, &plan_views, &end, before, &after).await;
            if let Err(error) = judged {
                problems.extend(write_problems(registry, source, &step.node, error)?);
            }
        }
    }
    Ok(problems)
}

/// The nodes a plan removes: its deletes and their cascade members, less what it writes again.
fn removed_nodes(
    steps: &[Step],
    cascades: &BTreeMap<NodeId, Vec<NodeId>>,
    desired: &Desired,
) -> std::collections::BTreeSet<NodeId> {
    steps
        .iter()
        .filter(|step| step.action == Action::Delete)
        .flat_map(|step| std::iter::once(&step.node).chain(step.cascade.iter()))
        .chain(cascades.values().flatten())
        .filter(|node| !desired.items.contains_key(*node))
        .cloned()
        .collect()
}

/// A check's refusal as plan problems: the apply's error objects, located in the request. An
/// error no save check gives (a read that failed) refuses the plan as it is.
fn write_problems(
    registry: &SystemCollectionRegistry,
    source: &Source,
    node: &NodeId,
    error: WriteError,
) -> Result<Vec<PlanProblem>, ApiError> {
    if !matches!(
        error,
        WriteError::Validation(_) | WriteError::View { .. } | WriteError::Forbidden(_)
    ) {
        return Err(error.into());
    }
    let content = content_pointer(registry, source, node);
    Ok(ApiError::from(error)
        .errors()
        .iter()
        .map(|object| PlanProblem::located(node, content.as_deref(), object.clone()))
        .collect())
}

/// The record counts of a plan's drops, for information only (R18).
pub(crate) async fn annotate_counts(tx: &mut TenantTx<'_>, plan: &mut Plan) -> Result<(), ApiError> {
    for step in &mut plan.steps {
        for line in &mut step.ddl {
            let Some(table) = line.table.clone() else { continue };
            let columns: Vec<String> = match (line.op.as_str(), &line.column) {
                ("DropTable", _) => Vec::new(),
                ("DropColumn", Some(column)) => vec![column.clone()],
                _ => continue,
            };
            line.count = core_storage::engine::count(tx, &table, &columns).await.ok();
        }
    }
    Ok(())
}

/// Kn-dev spec p8/13 Q2: for each `fields` step that adds or changes an `applicableWhen`, how many
/// stored records break it now: `{type, key, count, complete}`, no ids. A condition that does not
/// compile, or a collection that is not the tenant's own, has no entry (the plan's save check names
/// why). Information only: it never blocks a plan.
async fn condition_violations(state: &AuthzState, tx: &mut TenantTx<'_>, plan: &Plan) -> Result<Vec<Value>, ApiError> {
    let attribute = format!("/{}", core_metadata::conditions::ATTRIBUTE);
    let planned: Vec<(&Step, &str)> = plan
        .steps
        .iter()
        .filter(|step| {
            step.node.kind == core_model::kernel::FIELDS && matches!(step.action, Action::Create | Action::Update)
        })
        .filter_map(|step| {
            let condition = step
                .changes
                .iter()
                .find(|change| change.pointer == attribute)?
                .after
                .as_ref()?
                .as_str()
                .filter(|condition| !condition.trim().is_empty())?;
            Some((step, condition))
        })
        .collect();
    if planned.is_empty() {
        return Ok(Vec::new());
    }
    let max = state
        .settings
        .platform()
        .get::<u64>(CONDITION_CHECK_MAX)
        .map_err(|e| ApiError::busy(&e))?;
    let mut found = Vec::new();
    for (step, condition) in planned {
        let Some((collection, field)) = step.node.key.split_once('.') else {
            continue;
        };
        let required = step
            .changes
            .iter()
            .find(|change| change.pointer == "/required")
            .and_then(|change| change.after.as_ref())
            .and_then(Value::as_bool);
        let mut write = core_metadata::store::Tx::Tenant(&mut *tx);
        let counted = core_metadata::conditions::violations(
            &mut write,
            state.pipeline.registry(),
            &state.settings,
            collection,
            field,
            condition,
            required,
            max,
        )
        .await?;
        if let Some(counted) = counted {
            found.push(json!({
                "type": step.node.kind,
                "key": step.node.key,
                "count": counted.count,
                "complete": counted.complete,
            }));
        }
    }
    Ok(found)
}

fn step_json(step: &Step, caller: &ForCaller) -> Value {
    let ddl: Vec<Value> = step
        .ddl
        .iter()
        .map(|line| {
            let mut value = Map::new();
            value.insert("op".into(), json!(line.op));
            if let Some(table) = &line.table {
                value.insert("table".into(), json!(table));
            }
            if let Some(column) = &line.column {
                value.insert("column".into(), json!(column));
            }
            if let Some(count) = line.count {
                value.insert("count".into(), json!(count));
            }
            Value::Object(value)
        })
        .collect();
    let changes: Vec<Value> = step
        .changes
        .iter()
        .map(|change| {
            let mut value = Map::new();
            value.insert("pointer".into(), json!(change.pointer));
            if let Some(before) = &change.before {
                value.insert("before".into(), before.clone());
            }
            if let Some(after) = &change.after {
                value.insert("after".into(), after.clone());
            }
            Value::Object(value)
        })
        .collect();
    let mut value = json!({
        "action": step.action.as_str(),
        "type": step.node.kind,
        "key": step.node.key,
        "phase": step.phase,
        "destructive": step.destructive || caller.deactivations.contains(&step.node),
        "blocked": step.blocked,
        "sharedLock": step.shared_lock,
        "ddl": ddl,
        "cascade": nodes_json(&step.cascade),
        "changes": changes,
    });
    // Kn-dev spec p5/02 C3: the code a blocked step's apply would answer.
    if let (Some(code), Value::Object(object)) = (step.blocked_by, &mut value) {
        object.insert("blockedBy".into(), json!(code));
    }
    value
}

fn access_json(entry: &AccessEntry) -> Value {
    json!({
        "change": entry.change,
        "type": entry.node.kind,
        "key": entry.node.key,
        "widens": entry.widens,
        "attributes": entry.attributes,
    })
}

fn bundle_json(installed: &Installed) -> Value {
    let manifest = &installed.bundle.manifest;
    let seed = &installed.seed;
    json!({
        "name": manifest.name,
        "version": manifest.version,
        "installedVersion": installed.install.as_ref().map(|(version, _)| version),
        "digest": installed.bundle.digest,
        "install": installed.install_changes(),
        "seed": {
            "create": seed.count(SeedAction::Create),
            "keep": seed.count(SeedAction::Keep),
            "keepDeleted": seed.count(SeedAction::KeepDeleted),
            "record": seed.count(SeedAction::Record),
        },
    })
}

fn plan_document(plan: &Plan, caller: &ForCaller, installed: Option<&Installed>) -> Value {
    let mut document = json!({"data": {
        "type": CONFIG_PLANS,
        "id": plan.digest,
        "attributes": {
            "digest": plan.digest,
            "treeDigest": plan.tree_digest,
            "baseDigest": plan.base_digest,
            "environment": plan.environment,
            "mode": plan.mode.as_str(),
            "empty": plan.is_empty(),
            "destructive": caller.destructive(plan),
            "touchesAdministrators": plan.touches_administrators,
            "selfLockout": caller.self_lockout,
            "steps": plan.steps.iter().map(|step| step_json(step, caller)).collect::<Vec<_>>(),
            "access": plan.access.iter().map(access_json).collect::<Vec<_>>(),
            "blocked": nodes_json(plan.blocked()),
            "unwritable": unwritable_json(&caller.unwritable),
        },
    }});
    if let Some(installed) = installed {
        document["data"]["attributes"]["bundle"] = bundle_json(installed);
    }
    document
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

pub(crate) async fn active_principal(
    tx: &mut TenantTx<'_>,
    caller: &Caller,
    platform_admin: bool,
) -> Result<Principal, ApiError> {
    // Kn-dev spec p5/01 C11: a delegated caller is read two-sided again, never raw.
    principal::read_caller(
        tx,
        caller.principal.user_id,
        platform_admin,
        caller.principal.via(),
        crate::records::Bound::Assignment(caller.binding.assignment),
    )
    .await?
    .filter(|p| p.status == "ACTIVE" && crate::caller::bound_live(p, &caller.binding))
    .ok_or_else(ApiError::unauthorized)
}

pub(crate) fn bounds(state: &AuthzState) -> Result<(Duration, Duration), ApiError> {
    let platform = state.settings.platform();
    let lock = platform.get::<u64>(LOCK_TIMEOUT).map_err(|e| ApiError::busy(&e))?;
    let deadline = platform.get::<u64>(DEADLINE).map_err(|e| ApiError::busy(&e))?;
    Ok((Duration::from_millis(lock), Duration::from_secs(deadline)))
}

/// `POST /api/admin/config/plans`.
pub(crate) async fn plan(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let request = parse(&bytes, CONFIG_PLANS)?;
    let body = plan_with(&state, &caller, &request).await?;
    Ok(no_store(document(StatusCode::OK, body)))
}

/// A plan of `request` for `caller`, in its own read transaction: what `POST …/plans` answers.
async fn plan_with(state: &AuthzState, caller: &Caller, request: &TreeRequest) -> Result<Value, ApiError> {
    let (authority, _) = state
        .export
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"the export snapshot is unavailable"))?;
    let (lock_budget, budget) = bounds(state)?;
    let deadline = tokio::time::Instant::now() + budget;
    let scope = caller.tenant.scope();
    let types = state.config_types.get(state);
    let mut prepared = authority
        .begin_budgeted(&scope, lock_budget, deadline)
        .await
        .map_err(lock_error)?;
    let tenant = scope.id().as_uuid();
    let user = caller.principal.user_id;
    let frozen: Frozen = plan_facts(&mut prepared, tenant, user).await?;
    prepared.security_metadata_shared().await.map_err(lock_error)?;
    // Kn-dev spec p8/17 R9: the view checks' platform ceilings, read as the apply reads them.
    let ceilings = crate::views::apply_ceilings(prepared.conn()).await?;
    let mut tx = prepared
        .narrow(kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let done = planned(state, &mut tx, caller, &frozen, &types, &ceilings, request).await;
    let body = match done {
        Ok(body) => body,
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    };
    tx.commit().await?;
    Ok(body)
}

// ---- Sandbox copies (kn-dev spec p6/03) ----------------------------------------------------

/// The copy request of a sandbox: the parent's exported `files`, the owner's scope, planned `full`
/// onto the sandbox (C18).
fn sandbox_request(
    files: Vec<TreeFile>,
    copy: SandboxCopy,
    plan_digest: Option<String>,
    touches_administrators: bool,
    allow_destructive: bool,
) -> Result<TreeRequest, ApiError> {
    Ok(TreeRequest {
        source: Source::Files(tree::receive(files).map_err(ApiError::from)?),
        environment: "default".to_owned(),
        mode: Some(Mode::Full),
        plan_digest,
        allow_destructive,
        touches_administrators,
        bundle: None,
        sandbox: Some(copy),
    })
}

/// Refresh step 2's plan (kn-dev spec p6/03): `owner` is the owner evidence's caller in the
/// sandbox. Writes nothing. The document is spec p2/31's with type `sandbox-refresh-plans`, plus
/// `rebound`, `excludedTypes` and `excludedSettings`.
pub(crate) async fn sandbox_plan(
    state: &AuthzState,
    owner: &Caller,
    files: Vec<TreeFile>,
    copy: SandboxCopy,
) -> Result<Value, ApiError> {
    let request = sandbox_request(files, copy, None, false, false)?;
    plan_with(state, owner, &request).await
}

/// What a sandbox copy's apply did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SandboxApplied {
    /// The plan was empty: nothing written.
    NoChanges,
    /// The sandbox's `config-applies` row of the committed copy.
    Applied(Uuid),
}

/// A sandbox copy's apply (kn-dev spec p6/03 → Create step 4, Refresh step 3) as `owner`, through
/// spec p2/31's admission and apply: the owner's pinned sandbox grants decide, every item goes
/// through the write pipeline, and the `config-applies` row says `origin: sandbox-owner`. A
/// create's copy (`copy.create_run`) skips the digest, consents only on a pristine sandbox (C12),
/// and is found again by its run id (N3). The sandbox tenant must be `ACTIVE` under the guard (S5).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn sandbox_apply(
    state: &AuthzState,
    owner: &Caller,
    files: Vec<TreeFile>,
    copy: SandboxCopy,
    plan_digest: Option<String>,
    touches_administrators: bool,
    allow_destructive: bool,
    request_id: String,
) -> Result<SandboxApplied, ApiError> {
    let create = copy.create_run.is_some();
    let request = sandbox_request(
        files,
        copy,
        plan_digest,
        touches_administrators || create,
        allow_destructive || create,
    )?;
    let (lock_budget, budget) = bounds(state)?;
    // A full plan may touch the administrators (R30): a refresh says so from its plan, a create's
    // copy always takes the lock.
    let touches = request.touches_administrators;
    let budget = if touches {
        let admin = state
            .settings
            .platform()
            .get::<u64>(ADMIN_DEADLINE)
            .map_err(|e| ApiError::busy(&e))?;
        budget.min(Duration::from_secs(admin))
    } else {
        budget
    };
    let deadline = tokio::time::Instant::now() + budget;
    let scope = owner.tenant.scope();
    let types = state.config_types.get(state);
    let admission = admit(
        state,
        owner,
        &types,
        types.names().map(str::to_owned),
        (lock_budget, deadline),
        touches,
        |principal| principal.has(VIEW_SETUP) && principal.has(CUSTOMIZE_APPLICATION),
        APPLY_REQUIRED,
    )
    .await
    // S5: the admission reads the tenant's status under the guard; a sandbox that is not
    // `ACTIVE` there was archived.
    .map_err(|error| {
        if error.status() == StatusCode::UNAUTHORIZED {
            conflict(SANDBOX_ARCHIVED, "The sandbox is archived")
        } else {
            error
        }
    })?;
    let Admission {
        mut tx,
        frozen,
        platform_admins,
        definitions,
        principal,
        evidence,
        admissions,
    } = admission;
    let tenant = tx.tenant().as_uuid();
    if create {
        let copied: Option<Uuid> = sqlx::query_scalar(COPIED)
            .bind(tenant)
            .bind(&request_id)
            .fetch_optional(tx.conn())
            .await?;
        if let Some(id) = copied {
            tx.rollback().await?;
            return Ok(SandboxApplied::Applied(id));
        }
    }
    let initial_invitation = match request.sandbox.as_ref().and_then(|copy| copy.create_run) {
        Some(run) => {
            crate::sandboxes::initial_copy_invitation(&mut tx, run, owner.principal.user_id, &platform_admins).await?
        }
        None => None,
    };
    let admitted = Admitted {
        platform_admins,
        admissions,
        state,
        caller: owner,
        frozen: &frozen,
        types: &types,
        request: &request,
        principal,
        evidence,
        definitions,
        request_id: Some(request_id.clone()),
    };
    let mut started = Started {
        apply_id: Uuid::now_v7(),
        started: jiff::Timestamp::now(),
        plan: None,
        self_lockout: false,
        approver: None,
        installed: None,
    };
    match apply_in(&admitted, &mut tx, &mut started).await {
        Ok(pending) => {
            let applied = pending.is_some();
            let mut pending = pending.unwrap_or_default();
            if let Some(permit) = initial_invitation
                && let Some(receipt) = crate::sandboxes::finish_initial_copy_invitation(state, &mut tx, permit).await?
            {
                pending.push(receipt);
            }
            if !applied && pending.is_empty() {
                tx.rollback().await?;
                return Ok(SandboxApplied::NoChanges);
            }
            let receipts = state
                .pipeline
                .emitter()
                .outbox()
                .commit(tx, pending)
                .await
                .map_err(|e| past_deadline(ApiError::internal(&e), deadline))?;
            state.echo(&receipts).await;
            Ok(if applied {
                SandboxApplied::Applied(started.apply_id)
            } else {
                SandboxApplied::NoChanges
            })
        }
        Err(error) => {
            let error = past_deadline(error, deadline);
            tx.rollback().await?;
            record_failure(
                state,
                &scope,
                &started,
                &request,
                (owner.principal.user_id, None),
                Some(&request_id),
                &error,
            )
            .await;
            Err(error)
        }
    }
}

/// The sandbox's `config-applies` resource of a sandbox copy, typed `sandbox-refreshes`.
pub(crate) async fn sandbox_apply_resource(
    state: &AuthzState,
    scope: &kn_db::TenantScope,
    id: Uuid,
    links: &LinkBuilder,
) -> Result<Value, ApiError> {
    let mut resource = read_one(state, scope, id, links).await?;
    resource["type"] = json!(SANDBOX_REFRESHES);
    Ok(resource)
}

pub(crate) async fn plan_facts(
    prepared: &mut kn_db::ExportPreparingRead<'_>,
    tenant: Uuid,
    user: Uuid,
) -> Result<Frozen, ApiError> {
    read_facts!(prepared, tenant, user)
}

#[allow(clippy::too_many_arguments)]
async fn planned(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    caller: &Caller,
    frozen: &Frozen,
    types: &ConfigTypes,
    ceilings: &core_metadata::ViewCeilings,
    request: &TreeRequest,
) -> Result<Value, ApiError> {
    let principal = active_principal(tx, caller, frozen.platform_admin).await?;
    if principal.user_type == "PORTAL" || !principal.has(VIEW_SETUP) {
        return Err(ApiError::forbidden(REQUIRED));
    }
    let inputs = access::load(tx, state.pipeline.registry(), &principal).await?;
    let Computed {
        mut plan,
        snapshot,
        desired,
        installed,
        rebound,
        mut problems,
    } = compute_plan(state, tx, frozen, types, request).await?;
    check_visibility(&inputs, types, &snapshot, &desired, Some(&plan))?;
    let for_this = for_caller(&plan, &snapshot, types, &principal, &inputs, frozen);
    // Kn-dev spec p8/17 R9: the view and field save checks, with the metric and icon problems.
    let saved = save_problems(
        state,
        tx,
        &request.source,
        &plan,
        &snapshot,
        &desired,
        &for_this.unwritable,
        ceilings,
    )
    .await?;
    problems.extend(saved);
    for step in &plan.steps {
        if step.node.kind != core_model::kernel::COLLECTIONS
            || !matches!(step.action, Action::Update | Action::Replace)
            || for_this.unwritable.iter().any(|entry| entry.node == step.node)
        {
            continue;
        }
        let (Some(before), Some(after)) = (snapshot.items.get(&step.node), desired.items.get(&step.node)) else {
            continue;
        };
        let registry = state.pipeline.registry();
        let errors =
            core_metadata::range_keys::plan_problems(tx, registry, &step.node.key, &before.content, after).await?;
        if !errors.is_empty() {
            problems.extend(write_problems(
                registry,
                &request.source,
                &step.node,
                WriteError::Validation(errors),
            )?);
        }
    }
    refuse(state, problems)?;
    annotate_counts(tx, &mut plan).await?;
    let violations = condition_violations(state, tx, &plan).await?;
    let mut document = plan_document(&plan, &for_this, installed.as_ref());
    if !violations.is_empty() {
        document["meta"] = json!({"conditionViolations": violations});
    }
    if let Some(copy) = &request.sandbox {
        // Kn-dev spec p6/03 → Refresh step 3.
        document["data"]["type"] = json!(SANDBOX_REFRESH_PLANS);
        let attributes = &mut document["data"]["attributes"];
        attributes["rebound"] = json!(rebound);
        attributes["excludedTypes"] = json!(copy.scope.excluded_types);
        attributes["excludedSettings"] = json!(copy.scope.excluded_settings);
    }
    Ok(document)
}

// ---- Apply --------------------------------------------------------------------------------

/// R30: a true flag must name a footprint type before it may hold the platform-wide lock. A
/// `full` tree can remove footprint items it does not name, so only `merge` is decided here;
/// R31 refuses the rest.
fn may_touch_administrators(request: &TreeRequest) -> bool {
    if request.mode != Some(Mode::Merge) && request.bundle.is_none() {
        return true;
    }
    match &request.source {
        Source::Files(received) => received
            .paths()
            .any(|file| path::parse_item(file).is_ok_and(|(kind, _)| store::administrator_footprint(&kind))),
        Source::Items { items, deletes } => items
            .iter()
            .map(|i| i.config_type.as_str())
            .chain(deletes.iter().map(|d| d.kind.as_str()))
            .any(store::administrator_footprint),
    }
}

struct Admitted<'a> {
    state: &'a AuthzState,
    caller: &'a Caller,
    frozen: &'a Frozen,
    types: &'a ConfigTypes,
    request: &'a TreeRequest,
    principal: Principal,
    platform_admins: Vec<Uuid>,
    admissions: core_metadata::Admissions,
    evidence: Arc<dyn core_metadata::UserAuthorization>,
    definitions: Arc<FrozenApply>,
    request_id: Option<String>,
}

/// The definitions an apply froze: the export's facts, and the registry `setting-access` and the
/// value validator read (R30).
#[derive(Debug)]
pub(crate) struct FrozenApply {
    facts: Arc<Frozen>,
    registry: Arc<kn_settings::Registry>,
}

impl core_metadata::config::PlatformRows for FrozenApply {
    fn row(&self, resource: &str, key: &str) -> Option<Value> {
        self.facts.row(resource, key)
    }

    fn platform_managed(&self, kind: &str, record: &core_metadata::store::Record) -> bool {
        self.facts.platform_managed(kind, record)
    }

    fn guard_setting(&self, kind: &str, record: &core_metadata::store::Record) -> bool {
        self.facts.guard_setting(kind, record)
    }
}

impl core_metadata::apply::FrozenDefinitions for FrozenApply {
    fn registry(&self) -> Arc<kn_settings::Registry> {
        self.registry.clone()
    }
}

/// What a refused apply records (R39).
struct Started {
    apply_id: Uuid,
    started: jiff::Timestamp,
    plan: Option<Plan>,
    self_lockout: bool,
    approver: Option<Uuid>,
    /// A bundle's install as the apply's plan read it (p2/36).
    installed: Option<Installed>,
}

/// Whether the caller is not on a signed-in session: a PAT, a service principal's token (spec
/// p4/02 C18) or a caller whose method is unknown.
pub(crate) fn is_pat(caller: &Caller) -> bool {
    !matches!(caller.amr, Some(kn_service::assertion::Amr::Oidc))
}

/// R32 and R50: the consent of a destructive plan on this credential. Returns the approval spent.
/// Kn-dev spec p5/15 C10: a delegated caller consumes only an approval its own person gave, and
/// `config.apply.destructive-by-pat` never covers it.
#[allow(clippy::too_many_arguments)]
async fn consent(
    tx: &mut TenantTx<'_>,
    admitted: &Admitted<'_>,
    plan: &Plan,
    snapshot: &Snapshot,
    desired: &Desired,
    guards: bool,
    for_this: &ForCaller,
) -> Result<Option<(Uuid, Uuid)>, ApiError> {
    if !for_this.destructive(plan) {
        return Ok(None);
    }
    if !admitted.request.allow_destructive {
        let steps: Vec<&NodeId> = plan
            .steps
            .iter()
            .filter(|s| s.destructive || for_this.deactivations.contains(&s.node))
            .map(|s| &s.node)
            .collect();
        return Err(conflict(
            "DESTRUCTIVE_NOT_ALLOWED",
            "The plan has destructive steps and allowDestructive is not set",
        )
        .with_meta(meta(&[("steps", nodes_json(steps))])));
    }
    if !is_pat(admitted.caller) {
        return Ok(None);
    }
    let delegated = admitted.principal.delegation.is_some();
    let tenant = tx.tenant().as_uuid();
    let approval: Option<(Uuid, Uuid)> = sqlx::query_as(LIVE_APPROVAL)
        .bind(tenant)
        .bind(&plan.digest)
        .fetch_optional(tx.conn())
        .await?;
    // C10: a person approves for their own agent, never for another user's.
    let approval = approval.filter(|(_, approver)| !delegated || *approver == admitted.principal.user_id);
    if let Some((id, approver)) = approval {
        // R50: the approver is rechecked at consumption, as themself.
        let platform_admin = admitted.platform_admins.contains(&approver);
        let current = principal::read(tx, approver, platform_admin).await?.filter(|p| {
            p.status == "ACTIVE" && p.user_type != "PORTAL" && p.has(VIEW_SETUP) && p.has(CUSTOMIZE_APPLICATION)
        });
        if let Some(current) = current {
            let state = admitted.state;
            let inputs = access::load(tx, state.pipeline.registry(), &current).await?;
            if check_visibility(&inputs, admitted.types, snapshot, desired, Some(plan)).is_ok() {
                let unwritable =
                    for_caller(plan, snapshot, admitted.types, &current, &inputs, admitted.frozen).unwritable;
                if !unwritable.is_empty() {
                    return Err(not_writable(&unwritable));
                }
                return Ok(Some((id, approver)));
            }
        }
    }
    let by_pat = admitted
        .state
        .settings
        .tenant(tx.tenant())
        .await
        .map_err(|e| ApiError::busy(&e))?
        .get_or(DESTRUCTIVE_BY_PAT, false);
    // The tenant's opt-in is for PATs: it never extends to a service principal's token (spec
    // p4/02 C18) or a delegated token (kn-dev spec p5/01 C12, p5/15 C10).
    if by_pat && !guards && !delegated && admitted.caller.amr == Some(kn_service::assertion::Amr::Pat) {
        return Ok(None);
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "DESTRUCTIVE_NEEDS_SESSION",
        if delegated {
            "A destructive plan of an agent needs its person's approval of this digest"
        } else {
            "A destructive plan needs a signed-in session or an approval of this digest"
        },
    ))
}

fn counts(plan: &Plan) -> Value {
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    for step in &plan.steps {
        *counts.entry(step.action.as_str()).or_default() += 1;
    }
    json!(counts)
}

#[allow(clippy::too_many_arguments)]
async fn record(
    tx: &mut TenantTx<'_>,
    tenant: Uuid,
    started: &Started,
    request: &TreeRequest,
    (actor, via): (Uuid, Option<Uuid>),
    request_id: Option<&str>,
    outcome: &str,
    error_code: Option<&str>,
) -> Result<(), sqlx::Error> {
    let plan = started.plan.as_ref();
    let destructive = plan.map_or(0, |p| p.steps.iter().filter(|s| s.destructive).count());
    sqlx::query(INSERT_APPLY)
        .bind(started.apply_id)
        .bind(tenant)
        .bind(&request.environment)
        .bind(plan.map_or_else(|| request.mode.map_or("merge", Mode::as_str), |p| p.mode.as_str()))
        .bind(plan.map_or_else(|| request.tree_digest().to_owned(), |p| p.tree_digest.clone()))
        .bind(plan.map_or_else(|| request.plan_digest.clone().unwrap_or_default(), |p| p.digest.clone()))
        .bind(plan.map_or("", |p| p.base_digest.as_str()))
        .bind(outcome)
        .bind(error_code)
        .bind(plan.map_or_else(|| json!({}), counts))
        .bind(i32::try_from(destructive).unwrap_or(i32::MAX))
        .bind(started.self_lockout)
        .bind(actor)
        .bind(started.approver)
        .bind(request_id)
        .bind(started.started.to_string())
        .bind(request.bundle.as_ref().map(|b| b.manifest.name.as_str()))
        .bind(request.bundle.as_ref().map(|b| b.manifest.version.as_str()))
        .bind(via)
        .bind(request.sandbox.as_ref().map(|_| SANDBOX_OWNER_ORIGIN))
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub(crate) fn write_error(error: WriteError) -> ApiError {
    error.into()
}

/// Everything from the recomputation to just before commit. `started` keeps what a failure
/// records.
async fn apply_in(
    admitted: &Admitted<'_>,
    tx: &mut TenantTx<'_>,
    started: &mut Started,
) -> Result<Option<Vec<kn_outbox::PendingReceipt>>, ApiError> {
    let (state, frozen, types, request) = (admitted.state, admitted.frozen, admitted.types, admitted.request);
    let principal = &admitted.principal;
    let inputs = access::load(tx, state.pipeline.registry(), principal).await?;
    let Computed {
        plan,
        snapshot,
        desired,
        installed,
        problems,
        ..
    } = compute_plan(state, tx, frozen, types, request).await?;
    refuse(state, problems)?;
    check_visibility(&inputs, types, &snapshot, &desired, Some(&plan))?;
    started.installed = installed;
    // Kn-dev spec p6/03 → Create step 4: a create's copy plans and applies in one transaction; no
    // one saw a plan, so there is no digest to compare (C12 decides its consent).
    let create_copy = request.sandbox.as_ref().is_some_and(|copy| copy.create_run.is_some());
    if !create_copy
        && (request.plan_digest.as_deref() != Some(plan.digest.as_str())
            || request.touches_administrators != plan.touches_administrators)
    {
        return Err(
            conflict("PLAN_STALE", "The tenant changed since the plan was made; plan again")
                .with_meta(meta(&[("currentPlanDigest", json!(plan.digest))])),
        );
    }
    started.plan = Some(plan.clone());
    if plan.is_empty() {
        return Ok(None);
    }
    // Kn-dev spec p5/02 C3: a plan whose end state locks every user out is refused with the
    // lockout guard's own code, before any write.
    if plan
        .steps
        .iter()
        .any(|s| s.blocked_by == Some(core_metadata::auth_methods::LOCKOUT))
    {
        return Err(ApiError::from(core_metadata::auth_methods::lockout_error()));
    }
    if !plan.blocked().is_empty() {
        return Err(conflict(
            "PLAN_BLOCKED",
            "A reset in the plan cannot run; keep the item in the tree",
        )
        .with_meta(meta(&[("items", nodes_json(plan.blocked()))])));
    }
    let for_this = for_caller(&plan, &snapshot, types, principal, &inputs, frozen);
    started.self_lockout = for_this.self_lockout;
    // C8: writability before destructive consent.
    if !for_this.unwritable.is_empty() {
        return Err(not_writable(&for_this.unwritable));
    }
    let guards = plan.steps.iter().any(|step| {
        desired_or_stored(&plan, &snapshot, &step.node)
            .is_some_and(|r| core_metadata::config::PlatformRows::guard_setting(frozen, &step.node.kind, &r))
    });
    if create_copy && for_this.destructive(&plan) {
        // Kn-dev spec p6/03 C12: the create consents on its own authority only to a pristine sandbox,
        // decided here, under the tenant guard.
        let names: Vec<String> = types.names().map(str::to_owned).collect();
        let pristine: bool = sqlx::query_scalar(PRISTINE)
            .bind(tx.tenant().as_uuid())
            .bind(&names)
            .fetch_one(tx.conn())
            .await?;
        if !pristine {
            return Err(conflict(
                SANDBOX_CHANGED_BEFORE_COPY,
                "The sandbox changed before its copy; refresh it to see the plan",
            ));
        }
    }
    let approval = consent(tx, admitted, &plan, &snapshot, &desired, guards, &for_this).await?;
    started.approver = approval.map(|(_, approver)| approver);
    let ids = snapshot.items.values().map(|item| (item.node.clone(), item.id));
    let apply = Arc::new(
        ApplyContext::new(
            started.apply_id,
            ids.collect::<HashMap<_, _>>(),
            plan.cascades.clone(),
            plan.public.clone(),
        )
        .with_definitions(admitted.definitions.clone()),
    );
    // Kn-dev spec p5/15 C9 (c): a delegated apply's writes name the install as `via`.
    let actor = Actor::User {
        tenant_id: admitted.caller.tenant.id,
        user_id: admitted.caller.principal.user_id,
        via: admitted.principal.via(),
        credential: Default::default(),
    };
    let pipeline = state
        .pipeline
        .with_user_authorization(Some(admitted.evidence.clone()))
        .with_apply(apply.clone());
    let write_request = Request::caller(
        &actor,
        &admitted.admissions,
        admitted.request_id.as_deref(),
        admitted.caller.client.as_ref(),
    );
    let pending = run::writes(&pipeline, &mut Tx::Tenant(tx), &write_request, types, &plan, &apply)
        .await
        .map_err(write_error)?;
    let catalog = fields::tenant_catalog(state.pipeline.registry(), &mut Tx::Tenant(tx)).await?;
    run::converge(&mut Tx::Tenant(tx), types, &pipeline, frozen, &catalog, &plan.expected)
        .await
        .map_err(|error| match error {
            RunError::Write(error) => write_error(error),
            RunError::NotConverged(node) => ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "APPLY_NOT_CONVERGED",
                format!("{node} did not converge; nothing was changed"),
            ),
        })?;
    if let (Some(writes), Some(installed)) = (&plan.bundle, &started.installed) {
        bundle_writes(state, tx, types, frozen, writes, installed).await?;
    }
    // Kn-dev spec p5/02 C3, p5/06: the lockout guard, once, on the apply's end state, when the
    // apply wrote a type it reads.
    let mut written: Vec<String> = Vec::new();
    for step in &plan.steps {
        written.push(step.node.kind.clone());
        written.extend(step.cascade.iter().map(|member| member.kind.clone()));
    }
    core_metadata::auth_methods::guard_in(tx, written.iter().map(String::as_str))
        .await
        .map_err(write_error)?;
    pipeline.check_security_commit(tx).await.map_err(write_error)?;
    let public = apply.take_public();
    let timeout = Duration::from_millis(frozen.limit(PUBLIC_DDL_LOCK_TIMEOUT)? as u64);
    core_storage::engine::apply_public(tx, timeout, &public)
        .await
        .map_err(|error| match error {
            core_storage::StorageError::Db(DbError::LockTimeout) => schema_busy(),
            other => ApiError::internal(&other),
        })?;
    if let Some((id, _)) = approval {
        sqlx::query(CONSUME_APPROVAL)
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .execute(tx.conn())
            .await?;
    }
    let tenant = tx.tenant().as_uuid();
    record(
        tx,
        tenant,
        started,
        request,
        (admitted.caller.principal.user_id, admitted.principal.via()),
        admitted.request_id.as_deref(),
        "applied",
        None,
    )
    .await?;
    Ok(Some(pending))
}

/// p2/36 R7, R8, R9: after convergence, the bundle's provenance rows and its install, in the
/// apply's transaction. A stamp hashes the row as it now stands.
async fn bundle_writes(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    types: &ConfigTypes,
    frozen: &Frozen,
    writes: &core_config::plan::BundleWrites,
    installed: &Installed,
) -> Result<(), ApiError> {
    let manifest = &installed.bundle.manifest;
    let key = bundle::package_key(&manifest.name);
    let mut ctx = Tx::Tenant(tx);
    if !writes.stamps.is_empty() {
        let now = export::load(&mut ctx, types, state.pipeline.hooks(), frozen, frozen.bounds()?).await?;
        for (node, ownership) in &writes.stamps {
            let (Some(item), Some(collection)) = (now.items.get(node), types.collection(&node.kind)) else {
                return Err(ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "APPLY_NOT_CONVERGED",
                    format!("{node} did not converge; nothing was changed"),
                ));
            };
            let hash = core_metadata::provenance::content_hash(collection, &item.record);
            core_metadata::provenance::stamp(
                &mut ctx,
                &key,
                &manifest.version,
                &node.kind,
                &node.key,
                item.id,
                *ownership,
                Some(&hash),
            )
            .await
            .map_err(write_error)?;
        }
    }
    for node in writes.orphans.iter().chain(&writes.stale) {
        core_metadata::provenance::drop_package_row(&mut ctx, &key, &node.kind, &node.key)
            .await
            .map_err(write_error)?;
    }
    if writes.install {
        core_metadata::provenance::record_install(&mut ctx, &key, &manifest.version, &installed.bundle.digest)
            .await
            .map_err(write_error)?;
    }
    Ok(())
}

/// What the seed step did (p2/36 R15, R17, R18).
enum Seeded {
    None,
    Done { created: usize, recorded: usize },
    Failed { code: String, detail: String },
}

/// The seed records after the config commit: inserted through the record engine as the caller,
/// then their provenance rows in a transaction of their own. A failure leaves the config applied
/// and the apply `partial`; the next apply of the same bundle resumes (R18).
async fn seed(
    state: &AuthzState,
    head: &RequestHead,
    scope: &kn_db::TenantScope,
    installed: &Installed,
    deadline: tokio::time::Instant,
) -> Seeded {
    let bundle = &installed.bundle;
    let name = &bundle.manifest.name;
    let pick = |action: SeedAction| {
        installed
            .seed
            .decisions
            .iter()
            .filter(move |(_, _, a)| *a == action)
            .filter_map(|(i, id, _)| bundle.seed.get(*i).map(|record| (record, *id)))
    };
    let writes: Vec<core_api::records::SeedWrite> = pick(SeedAction::Create)
        .map(|(record, id)| core_api::records::SeedWrite {
            collection: record.collection.clone(),
            id,
            body: bundle::seed_body(name, record),
            definition_field: record
                .relationships
                .get("field")
                .filter(|target| target.is_definition_field(&record.collection, "field"))
                .map(|target| target.key.clone()),
        })
        .collect();
    let recorded = pick(SeedAction::Record).count();
    if writes.is_empty() && recorded == 0 {
        return Seeded::None;
    }
    if !writes.is_empty() {
        let Some(records) = state.records.as_ref() else {
            return Seeded::Failed {
                code: "SERVICE_UNAVAILABLE".into(),
                detail: "The record engine is unavailable".into(),
            };
        };
        if let Err(error) = core_api::records::seed(records, head, &writes, deadline).await {
            let detail = error
                .errors()
                .first()
                .and_then(|e| e.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("A seed record was refused")
                .to_owned();
            return Seeded::Failed {
                code: error.code().to_owned(),
                detail,
            };
        }
    }
    let stamped: Result<(), ApiError> = async {
        let key = bundle::package_key(name);
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-authz:config_plan"))
            .await?;
        let mut ctx = Tx::Tenant(&mut tx);
        for (record, id) in pick(SeedAction::Create).chain(pick(SeedAction::Record)) {
            core_metadata::provenance::stamp(
                &mut ctx,
                &key,
                &bundle.manifest.version,
                &format!("{SEED_TYPE_PREFIX}{}", record.collection),
                &record.key,
                id,
                core_metadata::config::Ownership::Created,
                None,
            )
            .await
            .map_err(write_error)?;
        }
        tx.commit().await?;
        Ok(())
    }
    .await;
    match stamped {
        Ok(()) => Seeded::Done {
            created: writes.len(),
            recorded,
        },
        Err(error) => Seeded::Failed {
            code: error.code().to_owned(),
            detail: "The seed records' provenance was not written".into(),
        },
    }
}

/// `POST /api/admin/config/applies`.
/// What an apply's admission holds (R30): the narrowed transaction, under every lock of the apply
/// program, and the caller's facts and evidence read under them.
pub(crate) struct Admission<'db> {
    pub(crate) tx: TenantTx<'db>,
    pub(crate) frozen: Arc<Frozen>,
    pub(crate) platform_admins: Vec<Uuid>,
    pub(crate) definitions: Arc<FrozenApply>,
    pub(crate) principal: Principal,
    pub(crate) evidence: Arc<dyn core_metadata::UserAuthorization>,
    pub(crate) admissions: core_metadata::Admissions,
}

/// Why an admission did not admit.
pub(crate) enum Refusal {
    /// The tenant's served bundle is not the one at the authorization revision read under the
    /// locks (`head`), or is being rebuilt: an apply that just committed changed it.
    Behind(i64),
    /// Any other refusal, as answered.
    Api(ApiError),
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<DbError> for Refusal {
    fn from(error: DbError) -> Self {
        Self::Api(error.into())
    }
}

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        Self::Api(error.into())
    }
}

/// R30's admission, shared by the config apply and the module apply (kn-dev spec p4/03 C14): the
/// apply transaction in the universal lock order, the caller read again under those locks
/// (active, internal, its tenant active, its authorization revision current, then `admitted`),
/// the transaction narrowed keeping DDL, the DDL lock, and the caller's write evidence for
/// `written`, every type the apply may write. A bundle behind the revision is `503`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn admit<'db>(
    state: &'db AuthzState,
    caller: &Caller,
    types: &ConfigTypes,
    written: impl IntoIterator<Item = String>,
    waits: (Duration, tokio::time::Instant),
    touches: bool,
    admitted: impl Fn(&Principal) -> bool,
    refusal: &'static str,
) -> Result<Admission<'db>, ApiError> {
    let written: Vec<String> = written.into_iter().collect();
    match admit_once(state, caller, types, &written, waits, touches, &admitted, refusal).await {
        Ok(admission) => Ok(admission),
        Err(Refusal::Behind(_)) => Err(ApiError::busy(&"authorization revision changed")),
        Err(Refusal::Api(error)) => Err(error),
    }
}

/// [`admit`] that waits out a bundle behind the revision (kn-dev spec p4/03 C30): it rolls the
/// attempt back, waits for the tenant's bundle to reach the revision it read (spec p2/14 →
/// Read-your-writes across replicas) and admits again, until `deadline`. So the second of two
/// applies that serialized on the tenant guard recomputes against the first's result, as C30
/// says, rather than answering `503` while the first's `ConfigChanged` compiles.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn admit_converged<'db>(
    state: &'db AuthzState,
    caller: &Caller,
    types: &ConfigTypes,
    written: impl IntoIterator<Item = String>,
    (lock_budget, deadline): (Duration, tokio::time::Instant),
    touches: bool,
    admitted: impl Fn(&Principal) -> bool,
    refusal: &'static str,
) -> Result<Admission<'db>, ApiError> {
    let written: Vec<String> = written.into_iter().collect();
    let tenant = caller.tenant.scope().id();
    loop {
        let head = match admit_once(
            state,
            caller,
            types,
            &written,
            (lock_budget, deadline),
            touches,
            &admitted,
            refusal,
        )
        .await
        {
            Ok(admission) => return Ok(admission),
            Err(Refusal::Api(error)) => return Err(error),
            Err(Refusal::Behind(head)) => head,
        };
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let authorization = state
            .authorization
            .as_ref()
            .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
        if left.is_zero() || !authorization.at_least(tenant, head, left).await {
            return Err(ApiError::busy(&"authorization revision changed"));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn admit_once<'db>(
    state: &'db AuthzState,
    caller: &Caller,
    types: &ConfigTypes,
    written: &[String],
    (lock_budget, deadline): (Duration, tokio::time::Instant),
    touches: bool,
    admitted: &impl Fn(&Principal) -> bool,
    refusal: &'static str,
) -> Result<Admission<'db>, Refusal> {
    let authority = state
        .preparation
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"security preparation unavailable"))?;
    let scope = caller.tenant.scope();
    let tenant = scope.id();
    let user = caller.principal.user_id;
    let mut preparing = authority
        .begin_apply(&scope, lock_budget, deadline)
        .await
        .map_err(lock_error)?;
    {
        let platform = preparing.platform();
        platform.security_metadata_exclusive(tenant).await.map_err(lock_error)?;
    }
    let mixed = UserWritePlan::for_apply(&mut preparing, tenant, written.iter().cloned(), touches)
        .await
        .map_err(|error| {
            if error.is_busy() {
                schema_busy()
            } else {
                write_error(error)
            }
        })?;
    let actor: Option<(String, String, Option<Uuid>, i64, String)> = sqlx::query_as(ACTOR)
        .bind(tenant.as_uuid())
        .bind(user)
        .bind(caller.binding.assignment)
        .fetch_optional(preparing.conn())
        .await?;
    let Some((status, kind, Some(profile), head_revision, tenant_status)) = actor else {
        return Err(ApiError::unauthorized().into());
    };
    if status != "ACTIVE" || kind != "INTERNAL" || tenant_status != "ACTIVE" {
        return Err(ApiError::unauthorized().into());
    }
    let frozen: Frozen = apply_facts(&mut preparing, tenant.as_uuid(), user).await?;
    // Read here: the narrowed transaction cannot see the grant, and R50 rechecks an approver.
    let platform_admins: Vec<Uuid> = sqlx::query_scalar(crate::records::GRANTEES)
        .bind(tenant.as_uuid())
        .fetch_all(preparing.conn())
        .await?;
    let view_ceilings = crate::views::apply_ceilings(preparing.conn()).await?;
    let frozen = Arc::new(frozen);
    let layers = core_settings::layers::read_platform(preparing.platform())
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let definitions = Arc::new(FrozenApply {
        facts: frozen.clone(),
        registry: Arc::new(kn_settings::Registry::from_layers(layers)),
    });
    let authorization = state
        .authorization
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"authorization unavailable"))?;
    let Some((version, _)) = authorization.identity_security_write(tenant, profile, PROFILES) else {
        return Err(Refusal::Behind(head_revision));
    };
    if i64::try_from(version.generation).ok() != Some(head_revision) {
        return Err(Refusal::Behind(head_revision));
    }
    let mut tx = preparing
        .narrow_for_apply(kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let principal = active_principal(&mut tx, caller, frozen.platform_admin).await?;
    if principal.user_type == "PORTAL" || !admitted(&principal) {
        tx.rollback().await?;
        return Err(ApiError::forbidden(refusal).into());
    }
    let lock = state.settings.platform().millis_or(DDL_LOCK_TIMEOUT, lock_budget);
    core_storage::engine::lock(&mut tx, lock)
        .await
        .map_err(|_| schema_busy())?;
    let evidence = crate::records::apply_evidence(&principal, version, caller.amr, mixed, Some(view_ceilings));
    let collections: Vec<&core_model::Collection> = written.iter().filter_map(|name| types.collection(name)).collect();
    let Some(admissions) = authorization.admissions_of(&principal, version, &collections) else {
        return Err(Refusal::Behind(head_revision));
    };
    Ok(Admission {
        tx,
        frozen,
        platform_admins,
        definitions,
        principal,
        evidence,
        admissions,
    })
}

pub(crate) async fn apply(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let principal_now = &caller.principal;
    if !principal_now.has(VIEW_SETUP) || !principal_now.has(CUSTOMIZE_APPLICATION) {
        return Err(ApiError::forbidden(APPLY_REQUIRED));
    }
    let request = parse(&bytes, CONFIG_APPLIES)?;
    let (lock_budget, budget) = bounds(&state)?;
    let touches = request.touches_administrators && may_touch_administrators(&request);
    if request.touches_administrators && !touches {
        return Err(conflict(
            "PLAN_STALE",
            "The tree names no administrator item; plan again",
        ));
    }
    let budget = if touches {
        let admin = state
            .settings
            .platform()
            .get::<u64>(ADMIN_DEADLINE)
            .map_err(|e| ApiError::busy(&e))?;
        budget.min(Duration::from_secs(admin))
    } else {
        budget
    };
    let deadline = tokio::time::Instant::now() + budget;
    let scope = caller.tenant.scope();
    let user = caller.principal.user_id;
    let types = state.config_types.get(&state);
    let admission = admit(
        &state,
        &caller,
        &types,
        types.names().map(str::to_owned),
        (lock_budget, deadline),
        touches,
        |principal| principal.has(VIEW_SETUP) && principal.has(CUSTOMIZE_APPLICATION),
        APPLY_REQUIRED,
    )
    .await?;
    let Admission {
        mut tx,
        frozen,
        platform_admins,
        definitions,
        principal,
        evidence,
        admissions,
    } = admission;
    let admitted = Admitted {
        platform_admins,
        admissions,
        state: &state,
        caller: &caller,
        frozen: &frozen,
        types: &types,
        request: &request,
        principal,
        evidence,
        definitions,
        request_id: Some(core_settings::api::request_id(&head.headers)),
    };
    let mut started = Started {
        apply_id: Uuid::now_v7(),
        started: jiff::Timestamp::now(),
        plan: None,
        self_lockout: false,
        approver: None,
        installed: None,
    };
    match apply_in(&admitted, &mut tx, &mut started).await {
        Ok(None) => {
            tx.rollback().await?;
            Ok(document(
                StatusCode::OK,
                json!({"data": null, "meta": {"outcome": "no-changes"}}),
            ))
        }
        Ok(Some(pending)) => {
            let receipts = state
                .pipeline
                .emitter()
                .outbox()
                .commit(tx, pending)
                .await
                .map_err(|e| past_deadline(ApiError::internal(&e), deadline))?;
            state.echo(&receipts).await;
            let Some(installed) = started.installed.as_ref() else {
                let resource = read_one(&state, &scope, started.apply_id, &LinkBuilder::new(&slug)).await?;
                return Ok(created(json!({"data": resource})));
            };
            let seeded = seed(&state, &head, &scope, installed, tokio::time::Instant::now() + budget).await;
            let meta = match seeded {
                Seeded::None => json!({"outcome": "applied", "seed": {"created": 0, "recorded": 0}}),
                Seeded::Done { created, recorded } => {
                    json!({"outcome": "applied", "seed": {"created": created, "recorded": recorded}})
                }
                Seeded::Failed { code, detail } => {
                    mark_partial(&state, &scope, started.apply_id, &code).await;
                    json!({
                        "outcome": "seed-failed",
                        "seed": {"created": 0, "recorded": 0},
                        "error": {"code": code, "detail": detail},
                    })
                }
            };
            let resource = read_one(&state, &scope, started.apply_id, &LinkBuilder::new(&slug)).await?;
            Ok(created(json!({"data": resource, "meta": meta})))
        }
        Err(error) => {
            let error = past_deadline(error, deadline);
            tx.rollback().await?;
            let request_id = core_settings::api::request_id(&head.headers);
            record_failure(
                &state,
                &scope,
                &started,
                &request,
                (user, caller.principal.via()),
                Some(&request_id),
                &error,
            )
            .await;
            Err(error)
        }
    }
}

/// R30: past its deadline a transaction refuses every statement, so what failed last says nothing
/// of why. The apply has rolled back: the answer is the deadline's, and a retry may pass.
fn past_deadline(error: ApiError, deadline: tokio::time::Instant) -> ApiError {
    if tokio::time::Instant::now() >= deadline {
        ApiError::busy(&"the apply passed its deadline")
    } else {
        error
    }
}

pub(crate) async fn apply_facts(
    preparing: &mut kn_db::SecurityPreparingTx<'_>,
    tenant: Uuid,
    user: Uuid,
) -> Result<Frozen, ApiError> {
    read_facts!(preparing, tenant, user)
}

/// p2/36 R18: the config is applied, its seed records are not. Best effort: the response says so
/// either way.
async fn mark_partial(state: &AuthzState, scope: &kn_db::TenantScope, id: Uuid, code: &str) {
    let result: Result<(), ApiError> = async {
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-authz:config_plan"))
            .await?;
        sqlx::query(MARK_PARTIAL)
            .bind(scope.id().as_uuid())
            .bind(id)
            .bind(code)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(failure) = result {
        tracing::warn!(code = failure.code(), "a partial apply was not marked");
    }
}

/// R39: an admitted caller's refused apply, in a new transaction, best effort.
async fn record_failure(
    state: &AuthzState,
    scope: &kn_db::TenantScope,
    started: &Started,
    request: &TreeRequest,
    actor: (Uuid, Option<Uuid>),
    request_id: Option<&str>,
    error: &ApiError,
) {
    let result: Result<(), ApiError> = async {
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-authz:config_plan"))
            .await?;
        record(
            &mut tx,
            scope.id().as_uuid(),
            started,
            request,
            actor,
            request_id,
            "failed",
            Some(error.code()),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(failure) = result {
        tracing::warn!(code = failure.code(), "a refused apply was not recorded");
    }
}

// ---- The log (R40) ------------------------------------------------------------------------

fn resource(row: &sqlx::postgres::PgRow, links: &LinkBuilder) -> Result<Value, sqlx::Error> {
    let id: Uuid = row.try_get("id")?;
    let text = |name: &str| row.try_get::<Option<String>, _>(name);
    let uuid = |name: &str| row.try_get::<Option<Uuid>, _>(name);
    Ok(json!({
        "type": CONFIG_APPLIES,
        "id": id,
        "links": {"self": links.path(&["admin", "config", "applies", id.to_string().as_str()])},
        "attributes": {
            "environment": text("environment")?,
            "mode": text("mode")?,
            "treeDigest": text("tree_digest")?,
            "planDigest": text("plan_digest")?,
            "baseDigest": text("base_digest")?,
            "outcome": text("outcome")?,
            "errorCode": text("error_code")?,
            "counts": row.try_get::<Value, _>("counts")?,
            "destructiveCount": row.try_get::<i32, _>("destructive_count")?,
            "selfLockout": row.try_get::<bool, _>("self_lockout")?,
            "actorId": uuid("actor_id")?,
            "approverId": uuid("approver_id")?,
            "bundle": match (text("bundle_name")?, text("bundle_version")?) {
                (Some(name), Some(version)) => json!({"name": name, "version": version}),
                _ => Value::Null,
            },
            "requestId": text("request_id")?,
            "startedAt": text("started_at")?,
            "finishedAt": text("finished_at")?,
        },
        // Kn-dev spec p5/15 C9 (c): the install a delegated apply acted through.
        "relationships": {
            "actorVia": {"data": uuid("actor_via_id")?.map(|id| json!({"type": "users", "id": id}))},
        },
    }))
}

async fn read_one(
    state: &AuthzState,
    scope: &kn_db::TenantScope,
    id: Uuid,
    links: &LinkBuilder,
) -> Result<Value, ApiError> {
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let row = sqlx::query(READ_ONE)
        .bind(scope.id().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    tx.commit().await?;
    let row = row.ok_or_else(|| ApiError::not_found("No such apply"))?;
    Ok(resource(&row, links)?)
}

async fn reader(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    if !caller.principal.has(VIEW_SETUP) {
        return Err(ApiError::forbidden(REQUIRED));
    }
    Ok(caller)
}

/// `GET /api/admin/config/applies`, newest first.
pub(crate) async fn list_applies(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let number = crate::config_api::page_number(&query)?;
    let (size, requested) = crate::config_api::page_size(&query)?;
    let scope = caller.tenant.scope();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let total: i64 = sqlx::query_scalar(COUNT)
        .bind(scope.id().as_uuid())
        .fetch_one(tx.conn())
        .await?;
    let rows = sqlx::query(READ_PAGE)
        .bind(scope.id().as_uuid())
        .bind(i64::try_from(size).unwrap_or(i64::MAX))
        .bind(i64::try_from(size.saturating_mul(number.saturating_sub(1))).unwrap_or(i64::MAX))
        .fetch_all(tx.conn())
        .await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let data = rows
        .iter()
        .map(|row| resource(row, &links))
        .collect::<Result<Vec<_>, _>>()?;
    let total = u64::try_from(total).unwrap_or(0);
    let pages = total.div_ceil(size);
    let path = links.path(&["admin", "config", "applies"]);
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": {"page": page_meta(number, size, total, pages, requested)},
            "links": LinkBuilder::page_links(&path, query.pairs(), number, size, pages),
        }),
    ))
}

/// `GET /api/admin/config/applies/{id}`.
pub(crate) async fn one_apply(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found("No such apply"))?;
    let resource = read_one(&state, &caller.tenant.scope(), id, &LinkBuilder::new(&slug)).await?;
    Ok(document(StatusCode::OK, json!({"data": resource})))
}

// ---- State (p2/37 R19, R20) -----------------------------------------------------------------

/// The state's resource type.
pub const CONFIG_STATES: &str = "config-states";
const LAST_APPLY: &str = "WITH last AS (SELECT id, plan_digest, finished_at FROM config_apply \
     WHERE tenant_id = $1 AND outcome = 'applied' ORDER BY finished_at DESC, id DESC LIMIT 1) \
     SELECT last.id, last.plan_digest, to_json(last.finished_at) #>> '{}' AS finished_at, \
     (SELECT count(*) FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
      WHERE v.tenant_id = $1 AND v.change_source <> 'APPLY' AND c.name = ANY($2) AND v.created_at > last.finished_at) \
     AS changes FROM last";

/// `GET /api/admin/config/state`: the mode, the last apply, and the config writes since that
/// were not an apply's. `warn` shows these as the drift, without computing a tree.
pub(crate) async fn state(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let scope = caller.tenant.scope();
    let mode: String = state
        .settings
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::busy(&e))?
        .get_or(MANAGED_BY_GIT, "off".to_owned());
    let types = state.config_types.get(&state);
    let names: Vec<String> = types.names().map(str::to_owned).collect();
    let tenant = scope.id().as_uuid();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let last = sqlx::query(LAST_APPLY)
        .bind(tenant)
        .bind(&names)
        .fetch_optional(tx.conn())
        .await?;
    let (last_apply, changes) = match last {
        Some(row) => {
            let id: Uuid = row.try_get("id")?;
            let last = json!({
                "id": id,
                "finishedAt": row.try_get::<Option<String>, _>("finished_at")?,
                "planDigest": row.try_get::<Option<String>, _>("plan_digest")?,
            });
            (last, json!(row.try_get::<i64, _>("changes")?))
        }
        // R20: no apply yet.
        None => (Value::Null, Value::Null),
    };
    tx.commit().await?;
    Ok(no_store(document(
        StatusCode::OK,
        json!({"data": {
            "type": CONFIG_STATES,
            "id": "current",
            "links": {"self": LinkBuilder::new(&slug).path(&["admin", "config", "state"])},
            "attributes": {"mode": mode, "lastApply": last_apply, "changesSinceApply": changes},
        }}),
    )))
}

// ---- Approvals (R50) ----------------------------------------------------------------------

/// `POST /api/admin/config/approvals`: a person approves one plan digest, on a session only.
pub(crate) async fn approve(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    if is_pat(&caller) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "DESTRUCTIVE_NEEDS_SESSION",
            "An approval needs a signed-in session",
        ));
    }
    let request = parse(&bytes, CONFIG_APPROVALS)?;
    let (authority, _) = state
        .export
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"the export snapshot is unavailable"))?;
    let (lock_budget, budget) = bounds(&state)?;
    let deadline = tokio::time::Instant::now() + budget;
    let scope = caller.tenant.scope();
    let tenant = scope.id().as_uuid();
    let user = caller.principal.user_id;
    let types = state.config_types.get(&state);
    let mut prepared = authority
        .begin_budgeted(&scope, lock_budget, deadline)
        .await
        .map_err(lock_error)?;
    let frozen = plan_facts(&mut prepared, tenant, user).await?;
    prepared.security_metadata_shared().await.map_err(lock_error)?;
    let mut tx = prepared
        .narrow(kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let checked = approved_plan(&state, &mut tx, &caller, &frozen, &types, &request).await;
    tx.rollback().await?;
    let digest = checked?;
    let ttl = frozen.limit(APPROVAL_TTL)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("core-authz:config_plan"))
        .await?;
    let row = sqlx::query(INSERT_APPROVAL)
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(&digest)
        .bind(user)
        .bind(ttl as f64)
        .fetch_one(tx.conn())
        .await?;
    tx.commit().await?;
    let id: Uuid = row.try_get("id")?;
    let expires: String = row.try_get("expires_at")?;
    Ok(created(json!({"data": {
        "type": CONFIG_APPROVALS,
        "id": id,
        "attributes": {"planDigest": digest, "approver": user, "expiresAt": expires},
    }})))
}

async fn approved_plan(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    caller: &Caller,
    frozen: &Frozen,
    types: &ConfigTypes,
    request: &TreeRequest,
) -> Result<String, ApiError> {
    let principal = active_principal(tx, caller, frozen.platform_admin).await?;
    if principal.user_type == "PORTAL" || !principal.has(VIEW_SETUP) || !principal.has(CUSTOMIZE_APPLICATION) {
        return Err(ApiError::forbidden(APPLY_REQUIRED));
    }
    let inputs = access::load(tx, state.pipeline.registry(), &principal).await?;
    let Computed {
        plan,
        snapshot,
        desired,
        problems,
        ..
    } = compute_plan(state, tx, frozen, types, request).await?;
    refuse(state, problems)?;
    check_visibility(&inputs, types, &snapshot, &desired, Some(&plan))?;
    if request.plan_digest.as_deref() != Some(plan.digest.as_str()) {
        return Err(
            conflict("PLAN_STALE", "The tenant changed since the plan was made; plan again")
                .with_meta(meta(&[("currentPlanDigest", json!(plan.digest))])),
        );
    }
    let for_this = for_caller(&plan, &snapshot, types, &principal, &inputs, frozen);
    if !for_this.unwritable.is_empty() {
        return Err(not_writable(&for_this.unwritable));
    }
    Ok(plan.digest)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::http::StatusCode;
    use axum::response::IntoResponse as _;

    use super::*;

    #[test]
    fn past_the_deadline_the_answer_is_busy() {
        let refused = || ApiError::internal(&"a statement of the failed transaction");
        let now = tokio::time::Instant::now();
        let status = |error: ApiError| error.into_response().status();
        assert_eq!(status(past_deadline(refused(), now)), StatusCode::SERVICE_UNAVAILABLE);
        let later = now + Duration::from_secs(3600);
        assert_eq!(
            status(past_deadline(refused(), later)),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    fn body(attributes: &Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": CONFIG_PLANS, "attributes": attributes}})).unwrap()
    }

    fn refusal(attributes: &Value) -> (StatusCode, String) {
        let error = parse(&body(attributes), CONFIG_PLANS).unwrap_err();
        (error.status(), error.code().to_owned())
    }

    fn entry() -> Value {
        json!({"configType": "global-picklists", "content": {"name": "colours"}})
    }

    /// Kn-dev spec p5/20 C1.
    #[test]
    fn items_or_files_never_both() {
        let both = refusal(&json!({"items": [entry()], "files": []}));
        assert_eq!(both, (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD".to_owned()));
        let deletes_and_files = refusal(&json!({"deletes": [{"type": "a", "key": "b"}], "files": []}));
        assert_eq!(deletes_and_files.0, StatusCode::BAD_REQUEST);
        let neither = refusal(&json!({"mode": "merge"}));
        assert_eq!(neither.0, StatusCode::BAD_REQUEST);
        let parsed = parse(&body(&json!({"items": [entry()]})), CONFIG_PLANS).unwrap();
        assert!(matches!(parsed.source, Source::Items { ref items, .. } if items.len() == 1));
    }

    #[test]
    fn items_are_merge_only() {
        let full = refusal(&json!({"items": [entry()], "mode": "full"}));
        assert_eq!(full, (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD".to_owned()));
        let parsed = parse(&body(&json!({"items": [entry()]})), CONFIG_PLANS).unwrap();
        assert_eq!(parsed.mode, Some(Mode::Merge));
        assert_eq!(parsed.environment, DEFAULT_ENVIRONMENT);
        let explicit = parse(&body(&json!({"items": [entry()], "mode": "merge"})), CONFIG_PLANS).unwrap();
        assert_eq!(explicit.mode, Some(Mode::Merge));
    }

    #[test]
    fn items_with_a_bundle_are_refused() {
        let bundle = refusal(&json!({"items": [entry()], "bundle": {"manifest": {}}}));
        assert_eq!(bundle, (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD".to_owned()));
    }

    #[test]
    fn empty_items_form_is_tree_empty() {
        let empty = refusal(&json!({"items": [], "deletes": []}));
        assert_eq!(empty, (StatusCode::UNPROCESSABLE_ENTITY, "TREE_EMPTY".to_owned()));
        let deletes_only = parse(&body(&json!({"deletes": [{"type": "a", "key": "b"}]})), CONFIG_PLANS).unwrap();
        assert!(matches!(deletes_only.source, Source::Items { ref deletes, .. } if deletes.len() == 1));
    }

    fn node(kind: &str, key: &str) -> NodeId {
        NodeId {
            kind: kind.to_owned(),
            key: key.to_owned(),
        }
    }

    fn desired(mode: Mode, items: &[NodeId], deletes: &[NodeId]) -> Desired {
        Desired {
            items: items.iter().map(|n| (n.clone(), Map::new())).collect(),
            mode,
            environment: DEFAULT_ENVIRONMENT.to_owned(),
            tree_digest: String::new(),
            external: Vec::new(),
            deletes: deletes.iter().cloned().collect(),
        }
    }

    fn step(node: NodeId, cascade: Vec<NodeId>) -> Step {
        Step {
            action: Action::Delete,
            node,
            phase: 0,
            item_hash: String::new(),
            destructive: true,
            blocked: false,
            blocked_by: None,
            shared_lock: false,
            ddl: Vec::new(),
            cascade,
            changes: Vec::new(),
        }
    }

    fn snapshot(items: &[(NodeId, bool)]) -> Snapshot {
        let mut snapshot = Snapshot::default();
        for (node, in_tree) in items {
            snapshot.items.insert(
                node.clone(),
                core_metadata::config::Item {
                    node: node.clone(),
                    id: uuid::Uuid::nil(),
                    record: Map::new(),
                    content: Map::new(),
                    provenance: "tenant".to_owned(),
                    ownership: None,
                    modified: false,
                    package_update: false,
                    personal: false,
                    in_tree: *in_tree,
                    found: Vec::new(),
                },
            );
        }
        snapshot
    }

    #[test]
    fn end_state_overlays_desired_and_drops_deletes() {
        // Kn-dev spec p8/17 R10: a stored view the plan changes reads as planned, a deleted field and
        // its cascade member are gone, and an item the plan deletes and writes again (a replace) stays.
        let view = node("ui-views", "orders.board");
        let gone = node("fields", "orders.old");
        let member = node("ui-views", "orders.old-board");
        let replaced = node("fields", "orders.kept");
        let mut stored = snapshot(&[(view.clone(), true), (gone.clone(), true), (member.clone(), true)]);
        for item in stored.items.values_mut() {
            item.content = json!({"name": item.node.key, "label": "stored"})
                .as_object()
                .unwrap()
                .clone();
        }
        let mut wanted = desired(
            Mode::Merge,
            &[view.clone(), replaced.clone()],
            std::slice::from_ref(&gone),
        );
        wanted.items.insert(
            view.clone(),
            json!({"name": view.key, "label": "planned"})
                .as_object()
                .unwrap()
                .clone(),
        );
        let steps = vec![
            step(gone.clone(), vec![member.clone()]),
            step(replaced.clone(), Vec::new()),
        ];
        let cascades = BTreeMap::from([(gone.clone(), vec![member.clone()])]);
        let removed = removed_nodes(&steps, &cascades, &wanted);
        assert_eq!(
            removed,
            std::collections::BTreeSet::from([gone.clone(), member.clone()])
        );
        let end = core_metadata::plan_checks::EndState::new(&stored, &wanted.items, &removed);
        assert_eq!(end.content("ui-views", "orders.board").unwrap()["label"], "planned");
        assert!(end.content("fields", "orders.old").is_none());
        assert!(end.content("ui-views", "orders.old-board").is_none());
        assert!(end.content("fields", "orders.kept").is_some());
        let (present, removed_names) = end.names("ui-views");
        assert!(present.contains("orders.board"));
        assert!(removed_names.contains("orders.old-board"));
    }

    /// Kn-dev spec p8/17 R15: a plan with no `ui-views` or `fields` item checks nothing, so it
    /// reads nothing more; an unchanged or unwritable view is not checked either.
    #[test]
    fn a_plan_without_views_or_fields_checks_nothing() {
        let collection = node("collections", "orders");
        let picklist = node("global-picklists", "levels");
        let view = node("ui-views", "orders.board");
        let other = node("ui-views", "orders.other");
        let wanted = desired(Mode::Merge, &[collection.clone(), picklist.clone()], &[]);
        let create = |node: &NodeId| Step {
            action: Action::Create,
            ..step(node.clone(), Vec::new())
        };
        let steps = vec![create(&collection), create(&picklist)];
        assert!(checked_steps(&steps, &snapshot(&[]), &wanted, &[]).is_empty());

        let mut stored = snapshot(&[(view.clone(), true)]);
        let mut wanted = desired(Mode::Merge, &[view.clone(), other.clone()], &[]);
        let same = json!({"name": "orders.board"}).as_object().unwrap().clone();
        stored.items.get_mut(&view).unwrap().content = same.clone();
        wanted.items.insert(view.clone(), same);
        wanted.items.insert(
            other.clone(),
            json!({"name": "orders.other"}).as_object().unwrap().clone(),
        );
        let steps = vec![
            create(&view),
            create(&other),
            step(node("ui-views", "orders.gone"), Vec::new()),
        ];
        let checked = checked_steps(&steps, &stored, &wanted, &[]);
        assert_eq!(
            checked.iter().map(|s| s.node.clone()).collect::<Vec<_>>(),
            std::slice::from_ref(&other)
        );
        let unwritable = [Unwritable {
            node: other.clone(),
            reason: Reason::Delegated,
        }];
        assert!(checked_steps(&steps, &stored, &wanted, &unwritable).is_empty());
    }

    /// Kn-dev spec p8/14 R4: a plan refuses an icon member that names no icon of the set, at the
    /// member's pointer under the item's content; a stored name it keeps is not judged again.
    #[test]
    fn plan_refuses_unknown_icon() {
        use core_model::package::{CORE_FILES, CORE_VERSION};
        let files: Vec<_> = CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
        let registry = Arc::new(
            SystemCollectionRegistry::build(
                package,
                Vec::new(),
                &[],
                core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
            )
            .unwrap(),
        );
        let types = ConfigTypes::new(registry.clone());
        let menu = json!({"name": "ops", "label": "Ops", "icon": "flag:de", "items": [
            {"key": "a", "label": "A", "icon": "house"},
            {"key": "b", "label": "B", "icon": "not-an-icon"}
        ]});
        let route = json!({"name": "ops.home", "icon": "Briefcase"});
        let entries = vec![
            items::ItemEntry {
                config_type: "ui-routes".into(),
                content: route.clone(),
            },
            items::ItemEntry {
                config_type: "ui-menus".into(),
                content: menu.clone(),
            },
        ];
        let mut wanted = desired(Mode::Merge, &[], &[]);
        wanted
            .items
            .insert(node("ui-menus", "ops"), menu.as_object().unwrap().clone());
        wanted
            .items
            .insert(node("ui-routes", "ops.home"), route.as_object().unwrap().clone());
        let source = Source::Items {
            items: entries,
            deletes: Vec::new(),
        };
        let problems = icon_problems(&registry, &types, &source, &wanted, &Snapshot::default());
        assert!(!problems.is_empty(), "an unknown icon passes the plan");
        assert!(problems.iter().all(|problem| problem.0["code"] == ICON_UNKNOWN));
        let pointers: Vec<&str> = problems
            .iter()
            .map(|problem| problem.0["source"]["pointer"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            pointers,
            [
                "/data/attributes/items/1/content/items/1/icon",
                "/data/attributes/items/0/content/icon"
            ]
        );
        // The files form names the item; a stored name the plan keeps is not judged again.
        let mut stored = snapshot(&[(node("ui-menus", "ops"), true)]);
        if let Some(item) = stored.items.get_mut(&node("ui-menus", "ops")) {
            item.content = json!({"name": "ops", "items": [{"key": "b", "label": "B", "icon": "not-an-icon"}]})
                .as_object()
                .unwrap()
                .clone();
        }
        wanted.items.remove(&node("ui-routes", "ops.home"));
        assert!(!icon_problems(&registry, &types, &source, &wanted, &stored).is_empty());
        let mut kept = menu.clone();
        kept["items"] = json!([{"key": "b", "label": "B", "icon": "not-an-icon"}]);
        wanted
            .items
            .insert(node("ui-menus", "ops"), kept.as_object().unwrap().clone());
        assert!(icon_problems(&registry, &types, &source, &wanted, &stored).is_empty());
        let files = Source::Files(tree::receive(Vec::new()).unwrap());
        wanted
            .items
            .insert(node("ui-routes", "ops.home"), route.as_object().unwrap().clone());
        let problems = icon_problems(&registry, &types, &files, &wanted, &stored);
        assert_eq!(problems.len(), 1);
        let error = &problems[0].0;
        assert_eq!(error["source"]["pointer"], "/data/attributes/files");
        assert_eq!(error["meta"]["item"], json!({"type": "ui-routes", "key": "ops.home"}));
        let detail = error["detail"].as_str().unwrap_or_default();
        assert!(detail.starts_with("ui-routes 'ops.home' /icon: "), "{detail}");
    }

    /// Kn-dev spec p5/15 C11: a merge plan compares the types it names, its steps' and their
    /// cascades', never an unrelated in-tree type.
    #[test]
    fn merge_visibility_covers_named_and_cascade_types() {
        let snapshot = snapshot(&[(node("profiles", "Admin"), true), (node("fields", "acc:notes"), true)]);
        let wanted = desired(Mode::Merge, &[node("ui-views", "home")], &[node("collections", "acc")]);
        let steps = [step(node("collections", "acc"), vec![node("fields", "acc:notes")])];
        let kinds = compared_kinds(&snapshot, &wanted, Some(&steps));
        assert_eq!(
            kinds.into_iter().collect::<Vec<_>>(),
            ["collections", "fields", "ui-views"]
        );
    }

    /// Kn-dev spec p5/15 C11: a full plan, and a check before the plan, compare every in-tree type.
    #[test]
    fn full_visibility_covers_the_tree() {
        let snapshot = snapshot(&[(node("profiles", "Admin"), true), (node("users", "a"), false)]);
        let full = desired(Mode::Full, &[node("ui-views", "home")], &[]);
        let kinds = compared_kinds(&snapshot, &full, Some(&[]));
        assert_eq!(kinds.into_iter().collect::<Vec<_>>(), ["profiles", "ui-views"]);
        let merge = desired(Mode::Merge, &[node("ui-views", "home")], &[]);
        let before_plan = compared_kinds(&snapshot, &merge, None);
        assert_eq!(before_plan.into_iter().collect::<Vec<_>>(), ["profiles", "ui-views"]);
    }

    /// Kn-dev spec p5/15 C8: every reason has its wire name, and `ITEM_NOT_WRITABLE` lists each
    /// item with its reason.
    #[test]
    fn unwritable_carries_its_reason() {
        let names: Vec<_> = [
            Reason::Setting,
            Reason::Permission,
            Reason::Delegated,
            Reason::ActivationNeedsSession,
            Reason::ReadOnly,
        ]
        .iter()
        .map(|reason| reason.as_str())
        .collect();
        assert_eq!(
            names,
            [
                "setting",
                "permission",
                "delegated",
                "activation-needs-session",
                "read-only"
            ]
        );
        let refused = [Unwritable {
            node: node("flows", "f"),
            reason: Reason::ActivationNeedsSession,
        }];
        assert_eq!(
            unwritable_json(&refused),
            json!([{"type": "flows", "key": "f", "reason": "activation-needs-session"}])
        );
        let error = not_writable(&refused);
        assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error.code(), "ITEM_NOT_WRITABLE");
    }
}
