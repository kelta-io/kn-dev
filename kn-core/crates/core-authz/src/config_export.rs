//! `POST /api/admin/config/exports` (spec p2/20 and its snapshot annex; kn-protocol
//! `openapi/core/config-exports.yaml`): the tenant's configuration as one exact file set.
//!
//! One read-only transaction from the first lock to the last hash, in the annex's order: the two
//! SHARE guards, the frozen platform facts, the shared metadata fence, the narrowing, then
//! admission, rows, selection and the tree, all in that snapshot. Nothing is cached, written or
//! partly answered: a caller who cannot see everything selected gets a refusal, not less.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::body::{Target, resource_object};
use core_config_git::drift::DriftExport;
use core_config_tree::{Closure, ItemRef, Limits, Selection, Tree, TreeError, TreeFile};
use core_identity_data::me::Principal;
use core_metadata::config::{ConfigTypes, PlatformRows};
use core_metadata::export::{self, Bounds, ExportError};
use core_metadata::graph::NodeId;
use core_metadata::store::{Record, Tx};
use core_model::kernel::FIELDS;
use core_settings::api::RequestHead;
use core_settings::authz::VIEW_SETUP;
use kn_db::{ExportPreparingRead, TenantScope, TenantTx};
use kn_jsonapi::Policy;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::access::{self, Action, Inputs, Visibility};
use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document, meta};
use crate::principal;

/// The operation's resource type.
pub const CONFIG_EXPORTS: &str = "config-exports";
/// `503`: a bound was passed; `meta.limit` names the setting.
pub const EXPORT_LIMIT_EXCEEDED: &str = "EXPORT_LIMIT_EXCEEDED";
/// `422`: a key or a reference does not resolve.
pub const EXPORT_REFERENCE_UNRESOLVED: &str = "EXPORT_REFERENCE_UNRESOLVED";
/// `422`: a natural key has no portable path.
pub const EXPORT_PATH_UNREPRESENTABLE: &str = "EXPORT_PATH_UNREPRESENTABLE";
/// `403`: the caller cannot see all of the selection.
pub const EXPORT_INCOMPLETE_VISIBILITY: &str = "EXPORT_INCOMPLETE_VISIBILITY";
/// `422`: an existing root outside the tenant's tree.
pub const ROOT_NOT_EXPORTABLE: &str = "ROOT_NOT_EXPORTABLE";

/// The `403` detail of a caller who may not export.
pub const EXPORT_REQUIRED: &str =
    "Exporting the config needs the API_ACCESS, VIEW_SETUP and CUSTOMIZE_APPLICATION permissions";
const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";
const API_ACCESS: &str = "API_ACCESS";

const FORMAT_VERSION: u32 = 1;
const DEFAULT_ENVIRONMENT: &str = "default";
const PLATFORM_EXPOSURE: &str = "platform";

/// The route takes no query parameter.
pub(crate) const POLICY: Policy = Policy::NONE;

pub(crate) const MAX_FILES: &str = "export.max-files";
pub(crate) const MAX_CONTENT_BYTES: &str = "export.max-content-bytes";
const MAX_RESPONSE_BYTES: &str = "export.max-response-bytes";
pub(crate) const MAX_PLATFORM_DEFINITION_BYTES: &str = "export.max-platform-definition-bytes";
pub(crate) const LIMIT_NAMES: [&str; 13] = [
    export::MAX_ITEMS,
    MAX_FILES,
    MAX_CONTENT_BYTES,
    MAX_RESPONSE_BYTES,
    export::MAX_GRAPH_EDGES,
    export::MAX_SCHEMA_NODES,
    export::MAX_SCHEMA_DEPTH,
    MAX_PLATFORM_DEFINITION_BYTES,
    crate::config_plan::MAX_STEPS,
    crate::config_plan::MAX_FILES,
    crate::config_plan::PUBLIC_DDL_LOCK_TIMEOUT,
    crate::config_plan::ADMIN_DEADLINE,
    crate::config_plan::APPROVAL_TTL,
];

const TENANT: &str = "SELECT t.data_schema, t.status, \
     to_regclass(quote_ident(t.data_schema) || '._kn_export_snapshot_guard')::oid::bigint, \
     to_regclass('public.kn_export_catalog_guard')::oid::bigint FROM tenant t WHERE t.id = $1";
pub(crate) const LIMITS: &str = "SELECT d.key, COALESCE(v.value, d.default_value) FROM setting_definition d \
     LEFT JOIN setting_platform_value v ON v.key = d.key AND v.scope = 'platform' WHERE d.key = ANY($1)";
pub(crate) const DEFINITION_BYTES: &str =
    "SELECT COALESCE(sum(octet_length(key) + octet_length(schema::text)), 0)::bigint FROM setting_definition";
pub(crate) const DEFINITIONS: &str =
    "SELECT key, schema, exposure, protected, guard, local, write_permission FROM setting_definition ORDER BY key";
pub(crate) const PACKAGE_STATE: &str =
    "SELECT package_key, version, package_hash FROM package_state ORDER BY package_key";
const PACKAGE_INSTALL: &str =
    "SELECT package_key, version, package_hash FROM package_install WHERE tenant_id = $1 ORDER BY package_key";
pub(crate) const PLATFORM_ADMIN: &str = "SELECT EXISTS (SELECT 1 FROM platform_admin \
     WHERE grantee_tenant_id = $1 AND grantee_user_id = $2 AND revoked_at IS NULL)";

/// The request's attributes.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attributes {
    environment: Option<String>,
    roots: Option<Vec<ItemRef>>,
    closure: Option<Closure>,
    exclude_types: Option<Vec<String>>,
}

/// A request that passed the checks that need no data.
#[derive(Debug)]
struct Request {
    environment: String,
    roots: Option<Vec<ItemRef>>,
    closure: Closure,
    excludes: BTreeSet<String>,
    /// A sandbox copy's scope (kn-dev spec p6/03 C10): its matches and their dependants leave the
    /// tree. Server-set, never from a request body.
    scope: Option<core_config::scope::Scope>,
}

fn parse(bytes: &[u8]) -> Result<Request, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not JSON"))?;
    if document
        .as_object()
        .is_some_and(|d| d.keys().any(|k| k != "data" && k != "jsonapi"))
    {
        return Err(ApiError::invalid("The document has an unknown member"));
    }
    let mut data = resource_object(bytes, Target::Create(CONFIG_EXPORTS))?;
    if data.keys().any(|k| k != "type" && k != "attributes") {
        return Err(ApiError::invalid("The resource has an unknown member"));
    }
    let attributes = data
        .remove("attributes")
        .ok_or_else(|| ApiError::invalid("The resource has no attributes"))?;
    let attributes: Attributes = serde_json::from_value(attributes)
        .map_err(|_| ApiError::invalid("The attributes are not an export request"))?;
    if attributes.closure.is_some() && attributes.roots.is_none() {
        return Err(ApiError::invalid("A closure needs roots"));
    }
    let environment = attributes.environment.unwrap_or_else(|| DEFAULT_ENVIRONMENT.to_owned());
    core_config_tree::path::environment(&environment)
        .map_err(|_| ApiError::invalid("The environment is not a label"))?;
    if let Some(roots) = &attributes.roots
        && roots.iter().collect::<BTreeSet<_>>().len() != roots.len()
    {
        return Err(ApiError::invalid("A root is repeated"));
    }
    let excludes = attributes.exclude_types.unwrap_or_default();
    let count = excludes.len();
    let excludes: BTreeSet<String> = excludes.into_iter().collect();
    if excludes.len() != count {
        return Err(ApiError::invalid("An excluded type is repeated"));
    }
    Ok(Request {
        environment,
        roots: attributes.roots,
        closure: attributes.closure.unwrap_or_default(),
        excludes,
        scope: None,
    })
}

/// One setting definition, as an export needs it.
#[derive(Debug)]
pub(crate) struct Definition {
    pub(crate) schema: Value,
    pub(crate) exposure: String,
    pub(crate) protected: bool,
    pub(crate) guard: bool,
    /// Spec p3/15 C2: the values stay in their environment, like a platform-managed one.
    pub(crate) local: bool,
    pub(crate) write_permission: String,
}

/// The platform facts of one export, frozen in its snapshot: no live registry is read again.
#[derive(Debug)]
pub(crate) struct Frozen {
    pub(crate) definitions: BTreeMap<String, Definition>,
    pub(crate) limits: BTreeMap<String, usize>,
    pub(crate) packages: Vec<(String, String, String)>,
    pub(crate) platform_admin: bool,
}

impl PlatformRows for Frozen {
    fn row(&self, resource: &str, key: &str) -> Option<Value> {
        if resource != core_settings::definitions::RESOURCE {
            return None;
        }
        self.definitions
            .get(key)
            .map(|d| json!({"key": key, "schema": d.schema}))
    }

    fn platform_managed(&self, kind: &str, record: &Record) -> bool {
        kind == kn_settings::SETTING_VALUES
            && self
                .definition_of(record)
                .is_some_and(|d| d.protected || d.local || d.exposure == PLATFORM_EXPOSURE)
    }

    fn guard_setting(&self, kind: &str, record: &Record) -> bool {
        kind == kn_settings::SETTING_VALUES && self.definition_of(record).is_some_and(|d| d.guard)
    }
}

impl Frozen {
    pub(crate) fn definition_of(&self, record: &Record) -> Option<&Definition> {
        self.definitions.get(record.get("key")?.as_str()?)
    }

    /// The definition of `key` (kn-dev spec p9/12 R3: a template's settings, by key).
    pub(crate) fn definition_named(&self, key: &str) -> Option<&Definition> {
        self.definitions.get(key)
    }

    pub(crate) fn limit(&self, name: &str) -> Result<usize, ApiError> {
        self.limits
            .get(name)
            .copied()
            .ok_or_else(|| ApiError::busy(&format!("{name} is not defined")))
    }

    pub(crate) fn bounds(&self) -> Result<Bounds, ApiError> {
        Ok(Bounds {
            items: self.limit(export::MAX_ITEMS)?,
            graph_edges: self.limit(export::MAX_GRAPH_EDGES)?,
            schema_nodes: self.limit(export::MAX_SCHEMA_NODES)?,
            schema_depth: self.limit(export::MAX_SCHEMA_DEPTH)?,
        })
    }
}

pub(crate) fn limit_error(limit: &str) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        EXPORT_LIMIT_EXCEEDED,
        format!("The export passes {limit}; nothing was exported"),
    )
    .with_meta(meta(&[("limit", json!(limit))]))
}

fn incomplete(detail: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, EXPORT_INCOMPLETE_VISIBILITY, detail)
}

impl From<ExportError> for ApiError {
    fn from(error: ExportError) -> Self {
        match error {
            ExportError::Limit(limit) => limit_error(limit),
            ExportError::Unresolved(detail) => {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, EXPORT_REFERENCE_UNRESOLVED, detail)
            }
            ExportError::NotExportable(root) => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                ROOT_NOT_EXPORTABLE,
                format!("{}/{} is not in the tenant's tree", root.kind, root.key),
            ),
            ExportError::RootNotFound(root) => ApiError::not_found(format!("{}/{} not found", root.kind, root.key)),
            ExportError::Write(error) => error.into(),
        }
    }
}

impl From<TreeError> for ApiError {
    fn from(error: TreeError) -> Self {
        match error {
            TreeError::Limit(limit) => limit_error(limit),
            TreeError::Path(detail) => {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, EXPORT_PATH_UNREPRESENTABLE, detail)
            }
            TreeError::Invalid(detail) => ApiError::internal(&detail),
        }
    }
}

/// Every platform fact on `$prepared`'s privileged connection. A macro: the export's and the
/// apply's preparations are different types whose `conn()` borrows anew per statement.
macro_rules! read_facts {
    ($prepared:expr, $tenant:expr, $user:expr) => {{
        let prepared = &mut *$prepared;
        let (tenant, user) = ($tenant, $user);
        let names: Vec<String> = $crate::config_export::LIMIT_NAMES
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        let values: Vec<(String, Value)> = sqlx::query_as($crate::config_export::LIMITS)
            .bind(&names)
            .fetch_all(prepared.conn())
            .await?;
        let limits = values
            .into_iter()
            .filter_map(|(key, value)| Some((key, usize::try_from(value.as_u64()?).ok()?)))
            .collect::<BTreeMap<_, _>>();
        let allowed = limits
            .get($crate::config_export::MAX_PLATFORM_DEFINITION_BYTES)
            .copied()
            .ok_or_else(|| ApiError::busy(&"the export limits are not defined"))?;
        let bytes: i64 = sqlx::query_scalar($crate::config_export::DEFINITION_BYTES)
            .fetch_one(prepared.conn())
            .await?;
        if usize::try_from(bytes).map_or(true, |bytes| bytes > allowed) {
            return Err($crate::config_export::limit_error(
                $crate::config_export::MAX_PLATFORM_DEFINITION_BYTES,
            ));
        }
        let rows: Vec<(String, Value, String, bool, bool, bool, String)> =
            sqlx::query_as($crate::config_export::DEFINITIONS)
                .fetch_all(prepared.conn())
                .await?;
        let definitions = rows
            .into_iter()
            .map(|(key, schema, exposure, protected, guard, local, write_permission)| {
                (
                    key,
                    $crate::config_export::Definition {
                        schema,
                        exposure,
                        protected,
                        guard,
                        local,
                        write_permission,
                    },
                )
            })
            .collect();
        let packages = sqlx::query_as($crate::config_export::PACKAGE_STATE)
            .fetch_all(prepared.conn())
            .await?;
        let platform_admin = sqlx::query_scalar($crate::config_export::PLATFORM_ADMIN)
            .bind(tenant)
            .bind(user)
            .fetch_one(prepared.conn())
            .await?;
        Ok($crate::config_export::Frozen {
            definitions,
            limits,
            packages,
            platform_admin,
        })
    }};
}
pub(crate) use read_facts;

/// Step 3 of the annex: every platform fact, on the privileged connection, before the narrowing.
async fn platform_facts(
    prepared: &mut ExportPreparingRead<'_>,
    tenant: Uuid,
    schema: &str,
    user: Uuid,
) -> Result<Frozen, ApiError> {
    let row: Option<(String, String, Option<i64>, Option<i64>)> = sqlx::query_as(TENANT)
        .bind(tenant)
        .fetch_optional(prepared.conn())
        .await?;
    let Some((data_schema, status, tenant_guard, catalog_guard)) = row else {
        return Err(ApiError::busy(&"the export's tenant is gone"));
    };
    let (locked_catalog, locked_tenant) = prepared.guard_relations();
    if data_schema != schema
        || status != "ACTIVE"
        || tenant_guard != Some(locked_tenant)
        || catalog_guard != Some(locked_catalog)
    {
        return Err(ApiError::busy(&"the export's tenant does not match its guards"));
    }
    read_facts!(prepared, tenant, user)
}

/// The deployment's packages agree: this binary's, the platform's and the tenant's.
pub(crate) async fn check_packages(state: &AuthzState, tx: &mut TenantTx<'_>, frozen: &Frozen) -> Result<(), ApiError> {
    let package = state.pipeline.registry().package();
    let binary = frozen
        .packages
        .iter()
        .any(|(key, _, hash)| key == package.key() && *hash == package.hash);
    let tenant = tx.tenant().as_uuid();
    let installed: Vec<(String, String, String)> = sqlx::query_as(PACKAGE_INSTALL)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    if !binary || !frozen.packages.iter().all(|package| installed.contains(package)) {
        return Err(ApiError::busy(&"the tenant's packages are being installed"));
    }
    Ok(())
}

/// Whether the caller reads rows of `kind`, and all of `fields` in them.
fn reads_all<'f>(inputs: &Inputs, kind: &str, mut fields: impl Iterator<Item = &'f str>) -> bool {
    inputs
        .collections
        .iter()
        .find(|c| c.name == kind)
        .is_some_and(|c| access::allowed(&inputs.grants, &inputs.catalog, c, Action::Read))
        && fields.all(|field| access::visibility(&inputs.grants, kind, field) != Visibility::Hidden)
}

/// Whether the caller reads every field of every row of `kind`.
pub(crate) fn sees_all(inputs: &Inputs, types: &ConfigTypes, kind: &str) -> bool {
    types
        .collection(kind)
        .is_some_and(|collection| reads_all(inputs, kind, collection.fields.iter().map(|f| f.name())))
}

/// Who an export runs for.
#[derive(Clone, Copy, Debug)]
enum Exporter {
    /// A user, admitted again in the narrowed snapshot (spec p2/20 R8): the request's caller, or
    /// a queued push's requester (spec p3/15 C4).
    User(Uuid, Option<Uuid>),
    /// The drift job's platform writer `jobs.core.config-git.drift` (spec p3/15 C10): every
    /// in-tree item, with no user's admission or read authority.
    Drift,
}

/// The export admission of spec p2/20 R8: active, not a portal user, and `API_ACCESS`,
/// `VIEW_SETUP` and `CUSTOMIZE_APPLICATION`.
fn admits(principal: &Principal) -> bool {
    principal.status == "ACTIVE"
        && principal.user_type != "PORTAL"
        && [API_ACCESS, VIEW_SETUP, CUSTOMIZE_APPLICATION]
            .iter()
            .all(|permission| principal.has(permission))
}

/// The caller of a save to git (spec p3/15 C4), admitted to export as an export's caller is
/// (spec p2/20 R8): `403` for one who may not, on a session or a PAT.
pub async fn export_caller(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    if !admits(&caller.principal) {
        return Err(ApiError::forbidden(EXPORT_REQUIRED));
    }
    // Kn-dev spec p5/01 C12: a queued push runs later as its requester, an authority that
    // outlives a delegated token, so a module never queues one for a caller.
    if caller.principal.delegation.is_some() {
        return Err(ApiError::forbidden(crate::error::DELEGATION_REFUSED));
    }
    Ok(caller)
}

/// Whether `user` may export now, read in `tx` (spec p3/15 C4: a queued push's requester, at
/// each attempt's start and before its first write). A missing user may not.
pub async fn may_export(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    Ok(principal::read(tx, user, false).await?.is_some_and(|p| admits(&p)))
}

/// Steps 5 to 7 of the annex, in the narrowed transaction.
async fn build(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    exporter: Exporter,
    frozen: &Frozen,
    types: &ConfigTypes,
    request: Request,
    deadline: tokio::time::Instant,
) -> Result<Tree, ApiError> {
    let principal = match exporter {
        Exporter::User(user, via) => {
            // Kn-dev spec p5/01 C11: a delegated caller is read two-sided again, never raw.
            let principal = principal::read_caller(tx, user, frozen.platform_admin, via, crate::records::Bound::Root)
                .await?
                .filter(|p| p.status == "ACTIVE")
                .ok_or_else(ApiError::unauthorized)?;
            if !admits(&principal) {
                return Err(ApiError::forbidden(EXPORT_REQUIRED));
            }
            Some(principal)
        }
        Exporter::Drift => None,
    };
    check_packages(state, tx, frozen).await?;
    let unknown = |kind: &str| ApiError::invalid(format!("'{kind}' is not a config type"));
    if let Some(kind) = request.excludes.iter().find(|kind| types.get(kind).is_none()) {
        return Err(unknown(kind));
    }
    // Spec p2/24 D3: a definition removed from the caller's view is a denied item, and an export
    // is whole or refused.
    if let (Some(principal), Some(authorization)) = (&principal, &state.authorization) {
        let view = authorization
            .settled_definition_view(principal, FIELDS, deadline)
            .await
            .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
        if !view.complete && !view.removed_rows.is_empty() {
            return Err(incomplete(format!("The caller cannot read all of {FIELDS}")));
        }
    }
    let inputs = match &principal {
        Some(principal) => Some(access::load(tx, state.pipeline.registry(), principal).await?),
        None => None,
    };
    let hidden = |kind: &str| inputs.as_ref().is_some_and(|inputs| !sees_all(inputs, types, kind));
    for root in request.roots.iter().flatten() {
        if types.get(&root.kind).is_none() {
            return Err(unknown(&root.kind));
        }
        if hidden(&root.kind) {
            return Err(incomplete(format!("The caller cannot read all of {}", root.kind)));
        }
    }
    let bounds = frozen.bounds()?;
    let snapshot = export::load(&mut Tx::Tenant(tx), types, state.pipeline.hooks(), frozen, bounds).await?;
    // The read API hides a platform-exposure value from who is no platform admin: as a root it
    // is simply not there, where an admin learns it is outside the tree.
    if !frozen.platform_admin
        && let Some(root) = request.roots.iter().flatten().find(|root| {
            root.kind == kn_settings::SETTING_VALUES
                && snapshot
                    .items
                    .get(&NodeId::new(&root.kind, &root.key))
                    .and_then(|item| frozen.definition_of(&item.record))
                    .is_some_and(|d| d.exposure == PLATFORM_EXPOSURE)
        })
    {
        return Err(ExportError::RootNotFound(root.clone()).into());
    }
    let mut selected = export::select(&snapshot, request.roots.as_deref(), request.closure, &request.excludes)?;
    if let Some(scope) = &request.scope {
        // Kn-dev spec p6/03 C10: an excluded setting key and every dependant of an excluded item.
        let excluded = scope.excluded(&snapshot);
        selected.retain(|node| !excluded.contains(node));
    }
    let external = export::external_requirements(&snapshot, &selected)?;
    let kinds = selected
        .iter()
        .map(|node| node.kind.as_str())
        .chain(external.iter().map(|item| item.kind.as_str()))
        .filter(|kind| types.get(kind).is_some())
        .collect::<BTreeSet<_>>();
    if let Some(kind) = kinds.into_iter().find(|kind| hidden(kind)) {
        return Err(incomplete(format!("The caller cannot read all of {kind}")));
    }
    let (table, items) = export::inputs(types, frozen, &snapshot, &selected, bounds)?;
    let selection = Selection {
        closure: request.closure,
        environment: request.environment,
        exclude_types: request.excludes.into_iter().collect(),
        roots: request.roots.map(|mut roots| {
            roots.sort();
            roots
        }),
    };
    let limits = Limits {
        files: frozen.limit(MAX_FILES)?,
        content_bytes: frozen.limit(MAX_CONTENT_BYTES)?,
    };
    let tree = core_config_tree::build(selection, table, items, external, limits)?;
    core_config_tree::verify(&tree.files, &tree.digest)?;
    Ok(tree)
}

fn file_resource(file: &TreeFile) -> Value {
    let digest = Sha256::digest(file.content.as_bytes());
    json!({
        "path": file.path,
        "content": file.content,
        "bytes": file.content.len(),
        "sha256": digest.iter().map(|b| format!("{b:02x}")).collect::<String>(),
    })
}

/// A writer that stops at its capacity.
struct Counted {
    written: usize,
    capacity: usize,
}

impl Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.written += bytes.len();
        if self.written > self.capacity {
            return Err(std::io::Error::other("over capacity"));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn respond(tree: &Tree, capacity: usize) -> Result<Response, ApiError> {
    let mut attributes = Map::new();
    attributes.insert("formatVersion".to_owned(), json!(FORMAT_VERSION));
    attributes.insert("digest".to_owned(), json!(tree.digest));
    attributes.insert(
        "files".to_owned(),
        Value::Array(tree.files.iter().map(file_resource).collect()),
    );
    let body = json!({"data": {"type": CONFIG_EXPORTS, "id": tree.digest, "attributes": attributes}});
    let mut counted = Counted { written: 0, capacity };
    if serde_json::to_writer(&mut counted, &body).is_err() {
        return Err(limit_error(MAX_RESPONSE_BYTES));
    }
    let mut response = document(StatusCode::OK, body);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(response)
}

/// One export in its own snapshot (the annex's steps 1 to 8): the tree, and the frozen facts the
/// answer's cap is read from. `user` reads the platform-admin fact (`None`: the drift writer's,
/// which holds none).
async fn snapshot(
    state: &AuthzState,
    scope: &TenantScope,
    exporter: Exporter,
    request: Request,
) -> Result<(Tree, Frozen), ApiError> {
    let (authority, budget) = state
        .export
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"the export snapshot is unavailable"))?;
    let budget: Duration = budget.get();
    let deadline = tokio::time::Instant::now() + budget;
    let types = state.config_types.get(state);
    let mut prepared = authority.begin(scope, deadline).await?;
    let user = match exporter {
        Exporter::User(user, _) => user,
        Exporter::Drift => Uuid::nil(),
    };
    let frozen = platform_facts(&mut prepared, scope.id().as_uuid(), scope.data_schema().as_str(), user).await?;
    prepared.security_metadata_shared().await?;
    let mut tx = prepared
        .narrow(kn_db::NodeBinding::root("core-authz:config_export"))
        .await?;
    let built = build(state, &mut tx, exporter, &frozen, &types, request, deadline).await;
    let tree = match built {
        Ok(tree) => tree,
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    };
    if tokio::time::Instant::now() >= deadline {
        tx.rollback().await?;
        return Err(ApiError::busy(&"the export passed its deadline"));
    }
    tx.commit().await?;
    Ok((tree, frozen))
}

/// The whole tree of `environment`: what a push and a drift run compare (spec p3/15 C5).
fn whole(environment: &str) -> Result<Request, ApiError> {
    core_config_tree::path::environment(environment)
        .map_err(|_| ApiError::invalid("The environment is not a label"))?;
    Ok(Request {
        environment: environment.to_owned(),
        roots: None,
        closure: Closure::default(),
        excludes: BTreeSet::new(),
        scope: None,
    })
}

/// `POST /api/admin/config/exports`.
pub(crate) async fn export(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let request = parse(&bytes)?;
    let scope = caller.tenant.scope();
    let (tree, frozen) = snapshot(
        &state,
        &scope,
        Exporter::User(caller.principal.user_id, caller.principal.via()),
        request,
    )
    .await?;
    respond(&tree, frozen.limit(MAX_RESPONSE_BYTES)?)
}

/// A queued push's export (spec p3/15 C4, C5): the whole tree of `environment`, as `user`, who
/// is admitted again in the snapshot exactly as a request's caller is. A refusal is the
/// export's own error, and nothing else ran.
pub async fn export_as(
    state: &AuthzState,
    scope: &TenantScope,
    user: Uuid,
    environment: &str,
) -> Result<Tree, ApiError> {
    let (tree, _) = snapshot(state, scope, Exporter::User(user, None), whole(environment)?).await?;
    Ok(tree)
}

/// A sandbox copy's export (kn-dev spec p6/03 → Create step 1, Refresh step 1): the parent's whole
/// default tree as `user` (`via` a delegated caller's install, refused before this), without the
/// scope's types, setting keys and their dependants (C10). An excluded type this catalog does not
/// know is ignored: the setting is data, and a stale name must not stop every copy. `user` is
/// admitted again in the snapshot exactly as an export's caller (spec p2/20 R8), so a caller who
/// cannot see the tree whole gets `403 EXPORT_INCOMPLETE_VISIBILITY`.
pub async fn export_scoped(
    state: &AuthzState,
    scope: &TenantScope,
    user: Uuid,
    excluded: &core_config::scope::Scope,
) -> Result<Tree, ApiError> {
    let types = state.config_types.get(state);
    let mut request = whole(DEFAULT_ENVIRONMENT)?;
    request.excludes = excluded
        .excluded_types
        .iter()
        .filter(|kind| types.get(kind).is_some())
        .cloned()
        .collect();
    request.scope = Some(excluded.clone());
    let (tree, _) = snapshot(state, scope, Exporter::User(user, None), request).await?;
    Ok(tree)
}

/// The drift run's export (spec p3/15 C10): the whole tree of `environment` as the platform
/// writer `jobs.core.config-git.drift`. Only `core_config_git::drift` makes a
/// [`DriftExport`], so no other code reaches this entry point:
///
/// ```compile_fail
/// let token = core_config_git::drift::DriftExport { _seal: () };
/// ```
pub async fn export_for_drift(
    state: &AuthzState,
    scope: &TenantScope,
    _token: DriftExport,
    environment: &str,
) -> Result<Tree, ApiError> {
    let (tree, _) = snapshot(state, scope, Exporter::Drift, whole(environment)?).await?;
    Ok(tree)
}

#[cfg(test)]
mod tests;
