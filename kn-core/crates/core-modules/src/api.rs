//! The `module-versions` routes (spec p4/01 C14–C20, Annex B, Annex C; kn-protocol
//! `openapi/core/module-versions.yaml`):
//!
//! - `/{slug}/api/module-versions` (`GET`, `POST`) and `/{id}` (`GET`, `DELETE`): the tenant's
//!   view. A list merges the tenant's own versions (its `TenantTx`) with the platform registry's
//!   versions that are not withdrawn (the labelled platform read [`store::REGISTRY_READ`]), in
//!   memory (Build note B4). Reads need `VIEW_SETUP`; `POST` and `DELETE` need
//!   [`MANAGE_MODULES`]. A personal access token may fetch: a fetch changes nothing until an
//!   install.
//! - `/{slug}/api/admin/module-versions` (`GET`, `POST`) and `/{id}` (`GET`, `PATCH`, `DELETE`):
//!   the platform registry, in a labelled `PlatformTx`. A platform admin on a session only: the
//!   routes are tagged `session-only` (kn-edge's `pat-no-session-only` refuses a PAT or a missing
//!   `amr`), and core refuses them again here (C18).
//!
//! A fetch (Annex B) admits the request (fields, the tenant's rate, quota and stored bytes, one of
//! the process's slots), fetches every file outside any transaction, then stores the version, its
//! blobs, its audit event and `kn.config.module-versions.changed` in one transaction of the
//! store's kind. Every failure of an admitted tenant fetch writes `module-version.fetch-failed`.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use core_api::records::{Gate, VIEW_SETUP};
use core_authz::error::{ApiError, created, document, enveloped};
use core_authz::{Caller, RecordGate};
use core_events::{ConfigChange, ConfigChanged};
use core_metadata::{Actor, FieldError, WriteError};
use core_settings::api::RequestHead;
use kn_audit::Target;
use kn_audit::details::{
    ModuleVersionDeleted, ModuleVersionFetchFailed, ModuleVersionFetched, PlatformModuleVersionDeleted,
    PlatformModuleVersionRegistered, PlatformModuleVersionUpdated,
};
use kn_db::{PlatformTx, TenantTx};
use kn_jsonapi::{ErrorObject, LinkBuilder, Policy, QueryParams, Source as JsonSource, page_meta};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};
use url::Url;
use uuid::Uuid;

use crate::fetch::{FetchError, Fetched, Fetcher, Reason, parse_url};
use crate::manifest::{Problem, Source, Tier};
use crate::settings::{self, Limits};
use crate::store::{self, ModuleBlobs, NewVersion, Origin, Version, platform, tenant};

/// The resource type.
pub const TYPE: &str = "module-versions";
/// The config collection of `kn.config.module-versions.changed` (C20).
pub const CONFIG_COLLECTION: &str = "module-versions";
/// The system permission of a tenant's fetch and delete (C18).
pub const MANAGE_MODULES: &str = "MANAGE_MODULES";
/// The tenant's routes.
pub const TENANT_PATH: &str = "/{slug}/api/module-versions";
/// See [`TENANT_PATH`].
pub const TENANT_ITEM_PATH: &str = "/{slug}/api/module-versions/{id}";
/// The platform registry's routes.
pub const ADMIN_PATH: &str = "/{slug}/api/admin/module-versions";
/// See [`ADMIN_PATH`].
pub const ADMIN_ITEM_PATH: &str = "/{slug}/api/admin/module-versions/{id}";
/// The detail of a PAT or a missing `amr` on an admin route (C18).
pub const SESSION_REQUIRED: &str = "The module registry needs a signed-in session";

/// The audit target type.
const TARGET: &str = "module-version";
/// The platform transaction's label of the admin routes.
const ADMIN_TX: &str = "modules: platform registry";
/// Lists: filters, a sparse fieldset, `sort` and the page.
const LIST: Policy = Policy::new().filter().fields().sort().page();
/// One version: a sparse fieldset.
const ITEM: Policy = Policy::new().fields();
/// Writes: no parameter.
const NONE: Policy = Policy::NONE;

/// The attributes of a resource, in Annex C's order; `manifest` last.
const ATTRIBUTES: [&str; 18] = [
    "moduleId",
    "version",
    "name",
    "description",
    "author",
    "tier",
    "source",
    "origin",
    "url",
    "baseUrl",
    "manifestSha256",
    "packageSha256",
    "uiSha256",
    "bytes",
    "files",
    "withdrawn",
    "createdAt",
    "manifest",
];
/// The stored package document (kn-dev spec p4/09 C14): never a default attribute. Only a single
/// read whose `fields[module-versions]` names it carries it.
const PACKAGE: &str = "package";

/// The routes' state.
#[derive(Clone)]
pub struct ModulesState {
    pub(crate) records: core_api::RecordsState<RecordGate>,
    pub(crate) authz: core_authz::AuthzState,
    pub(crate) emitter: core_outbox::Emitter,
    fetcher: Arc<Fetcher>,
    pub(crate) blobs: Arc<dyn ModuleBlobs>,
    pub(crate) installs: Option<Arc<crate::installs::api::InstallParts>>,
    pub(crate) invocation: Option<Arc<Invocation>>,
    /// The sandbox's check of a JavaScript bundle (kn-dev spec p4/11); `None` where no sandbox
    /// runs, and a bundle is then refused.
    pub(crate) code: Option<Arc<dyn crate::contributors::wasm::BundleCheck>>,
    /// The `period` quota meter module quotas consume through (kn-dev spec p6/08 C16); `None`
    /// where no consume route is served.
    meter: Option<core_settings::quota::QuotaMeter>,
    /// The ports core provides in process (kn-dev spec p10/19 R16: `kn-core.audit`); `None` where
    /// none is wired, and a call of one is then `503 PORT_PROVIDER_UNAVAILABLE` `not-deployed`.
    core_port: Option<Arc<dyn crate::ports::CorePort>>,
    /// What checks a package's reports (kn-dev spec p11/07 R19); `None` where no report engine
    /// runs, and a package with a report is then refused.
    pub(crate) reports: Option<Arc<dyn crate::package_reports::ReportChecks>>,
}

/// What calling a module needs beside the install parts (kn-dev spec p4/04): the signed call
/// client, the native call client (kn-dev spec p4/07 C15) and the tenant registry, for a
/// tenant's slug.
#[derive(Clone)]
pub struct Invocation {
    /// The process's call client; `None` where module calls cannot be signed.
    pub calls: Option<crate::call::CallClient>,
    /// The process's native call client (`KN_NATIVE_MODULE_URLS`); `None` where no native module
    /// is reached, and every native call is then not deployed (C17).
    pub native: Option<crate::native::NativeClient>,
    /// The tenants this process knows.
    pub tenants: core_tenancy::registry::TenantRegistry,
}

impl std::fmt::Debug for ModulesState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModulesState").finish_non_exhaustive()
    }
}

impl ModulesState {
    /// The state: the record gate (tenant callers), core-authz (platform admins), the emitter (the
    /// outbox and the audit queue), the fetcher and the blob store.
    pub fn new(
        records: core_api::RecordsState<RecordGate>,
        authz: core_authz::AuthzState,
        emitter: core_outbox::Emitter,
        fetcher: Arc<Fetcher>,
        blobs: Arc<dyn ModuleBlobs>,
    ) -> Self {
        Self {
            records,
            authz,
            emitter,
            fetcher,
            blobs,
            installs: None,
            invocation: None,
            code: None,
            meter: None,
            core_port: None,
            reports: None,
        }
    }

    /// The state with the check of a package's reports (kn-dev spec p11/07 R19).
    #[must_use]
    pub fn with_report_checks(mut self, reports: Arc<dyn crate::package_reports::ReportChecks>) -> Self {
        self.reports = Some(reports);
        self
    }

    /// The state with the ports core provides in process (kn-dev spec p10/19 R16).
    #[must_use]
    pub fn with_core_port(mut self, port: Arc<dyn crate::ports::CorePort>) -> Self {
        self.core_port = Some(port);
        self
    }

    pub(crate) fn core_port(&self) -> Option<&Arc<dyn crate::ports::CorePort>> {
        self.core_port.as_ref()
    }

    /// The state with the quota meter module quotas consume through (kn-dev spec p6/08 C16).
    #[must_use]
    pub fn with_quota_meter(mut self, meter: core_settings::quota::QuotaMeter) -> Self {
        self.meter = Some(meter);
        self
    }

    /// The quota meter, when wired.
    pub(crate) fn quota_meter(&self) -> Option<&core_settings::quota::QuotaMeter> {
        self.meter.as_ref()
    }

    /// The state with the sandbox's check of a JavaScript bundle (kn-dev spec p4/11).
    #[must_use]
    pub fn with_bundle_check(mut self, check: Arc<dyn crate::contributors::wasm::BundleCheck>) -> Self {
        self.code = Some(check);
        self
    }

    /// The state with what module calls need (kn-dev spec p4/04).
    #[must_use]
    pub fn with_invocation(mut self, invocation: Invocation) -> Self {
        self.invocation = Some(Arc::new(invocation));
        self
    }

    /// The state with the install routes' parts (kn-dev spec p4/03).
    #[must_use]
    pub fn with_installs(mut self, parts: crate::installs::api::InstallParts) -> Self {
        self.installs = Some(Arc::new(parts));
        self
    }

    pub(crate) fn db(&self) -> &kn_db::Db {
        self.records.db()
    }

    /// The record routes' state: kn-core's record-access check (kn-dev spec p6/04 C6) decides
    /// with it as the forwarded call's principal.
    pub fn records(&self) -> &core_api::RecordsState<RecordGate> {
        &self.records
    }

    pub(crate) fn settings(&self) -> &kn_settings::Settings {
        self.records.settings()
    }

    /// The process's native call client, when it reaches any native module (kn-dev spec p4/07
    /// C15).
    pub fn native(&self) -> Option<&crate::native::NativeClient> {
        self.invocation
            .as_deref()
            .and_then(|invocation| invocation.native.as_ref())
    }

    /// The tenants this process knows, when module calls are wired.
    pub fn tenants(&self) -> Option<&core_tenancy::registry::TenantRegistry> {
        self.invocation.as_deref().map(|invocation| &invocation.tenants)
    }
}

/// Adds the module-versions routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes
        .get_api(TENANT_PATH, &LIST, enveloped(list_tenant))
        .post_api(TENANT_PATH, &NONE, enveloped(fetch_tenant))
        .get_api(TENANT_ITEM_PATH, &ITEM, enveloped(get_tenant))
        .delete_api(TENANT_ITEM_PATH, &NONE, enveloped(delete_tenant))
        .get_api(ADMIN_PATH, &LIST, enveloped(list_admin))
        .post_api(ADMIN_PATH, &NONE, enveloped(register))
        .get_api(ADMIN_ITEM_PATH, &ITEM, enveloped(get_admin))
        .patch_api(ADMIN_ITEM_PATH, &NONE, enveloped(update_admin))
        .delete_api(ADMIN_ITEM_PATH, &NONE, enveloped(delete_admin))
}

// ---------------------------------------------------------------------------------------------
// Callers.

/// A tenant caller who holds `permission`, with the transaction its caller was read in.
struct TenantCaller<'db> {
    tx: TenantTx<'db>,
    scope: kn_db::TenantScope,
    actor: Option<Actor>,
    user: Option<Uuid>,
    client: Option<kn_audit::Client>,
}

async fn tenant_caller<'db>(
    state: &'db ModulesState,
    head: &RequestHead,
    permission: &str,
    write: bool,
) -> Result<TenantCaller<'db>, ApiError> {
    let gate = state.records.gate();
    let identity = gate.identify(head).await?;
    let Some(user) = gate.subject(&identity) else {
        return Err(ApiError::no_credential());
    };
    let scope = gate.scope(&identity);
    let mut tx = if write {
        state
            .db()
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-modules:api"))
            .await?
    } else {
        state
            .db()
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-modules:api"))
            .await?
    };
    if write {
        gate.lock_caller(&identity, &mut tx).await?;
    }
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.permission_result(&caller, permission)? {
        return Err(core_api::ApiError::forbidden(permission, TYPE).into());
    }
    let actor = gate.actor(&caller);
    if write && actor.is_none() {
        return Err(ApiError::unauthorized());
    }
    let ip = gate.client_ip(&identity);
    let agent = head
        .headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    Ok(TenantCaller {
        tx,
        scope,
        actor,
        user: Some(user),
        client,
    })
}

/// A platform admin on a session (C18): `403` for anyone else, a PAT or a missing `amr`.
async fn admin(state: &ModulesState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.authz.platform_admin(head).await?;
    if caller.amr != Some(Amr::Oidc) {
        return Err(ApiError::forbidden(SESSION_REQUIRED));
    }
    Ok(caller)
}

fn admin_actor(caller: &Caller) -> Actor {
    Actor::PlatformAdmin {
        user_id: caller.principal.user_id,
        home_tenant_id: caller.principal.tenant_id,
    }
}

// ---------------------------------------------------------------------------------------------
// Errors.

pub(crate) fn internal(cause: &dyn std::fmt::Display) -> ApiError {
    ApiError::internal(cause)
}

/// `409 MODULE_VERSION_IN_USE` (kn-dev spec p4/03 C26).
fn version_in_use() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MODULE_VERSION_IN_USE",
        "An install uses this version",
    )
}

/// The wire id of the module version `id` (kn-dev spec p10/09 R11).
pub(crate) fn wire(id: Uuid) -> String {
    core_model::prefixes::register_wire(TYPE, id)
}

/// The module version a request's wire id names (kn-dev spec p10/09 R21): a malformed,
/// wrong-prefix or bare id is an unknown version.
pub(crate) fn stored(id: &str) -> Result<Uuid, ApiError> {
    core_model::prefixes::register()
        .stored(TYPE, id)
        .map_err(|_| not_found(id))
}

fn install_meta(state: &ModulesState, install: Uuid) -> Map<String, Value> {
    let mut meta = Map::new();
    let install = state.records.wire_id(crate::installs::TYPE, install);
    meta.insert("tenantModule".to_owned(), json!(install));
    meta
}

/// A `RESTRICT` foreign key refused the delete.
fn is_restricted(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(e) if e.code().as_deref() == Some("23503"))
}

pub(crate) fn not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Module version '{id}' not found"))
}

pub(crate) fn invalid_query(parameter: &str, detail: impl Into<String>) -> ApiError {
    ErrorObject::new(StatusCode::BAD_REQUEST, kn_jsonapi::INVALID_QUERY, detail)
        .with_source(JsonSource::Parameter(parameter.to_owned()))
        .into()
}

fn malformed(pointer: &str) -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "Malformed module-versions document",
        pointer,
    )
}

fn read_only() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MODULE_VERSION_READ_ONLY",
        "This module version cannot be changed here",
    )
}

fn exists(module_id: &str, version: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MODULE_VERSION_EXISTS",
        format!("Module '{module_id}' {version} is already stored with other content"),
    )
}

pub(crate) fn quota(key: &str, limit: u64, used: u64) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "QUOTA_EXCEEDED",
        format!("Quota '{key}' allows {limit}; {used} in use"),
    )
    .with_meta(core_authz::error::meta(&[
        ("quota", json!(key)),
        ("limit", json!(limit)),
        ("used", json!(used)),
    ]))
}

fn storage_full(limit: u64, used: u64) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MODULE_STORAGE_FULL",
        "The tenant's module storage is full",
    )
    .with_meta(core_authz::error::meta(&[
        ("limit", json!(limit)),
        ("used", json!(used)),
    ]))
}

fn too_soon(seconds: u32) -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "MODULE_FETCH_TOO_SOON",
        "Too many module fetches; retry later",
    )
    .with_retry_after(seconds.max(1))
}

fn no_slot() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "Every module fetch slot is busy; retry shortly",
    )
    .with_retry_after(1)
}

/// The answer of a failed fetch (C17): a fetched document's errors point into it with `meta`,
/// never `source`, which points into the request.
pub fn fetch_error(error: &FetchError) -> ApiError {
    let meta = core_authz::error::meta;
    match error {
        FetchError::Blocked => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DESTINATION_BLOCKED",
            "The destination is not allowed",
        ),
        FetchError::Failed { file, reason } => {
            let mut pairs = vec![("file", json!(file)), ("reason", json!(reason.as_str()))];
            if let Reason::Status(status) = reason {
                pairs.push(("status", json!(status)));
            }
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "MODULE_FETCH_FAILED",
                "The module's host did not answer with the file",
            )
            .with_meta(meta(&pairs))
        }
        FetchError::Digest {
            file,
            expected,
            actual,
            pinned,
        } => {
            let detail = "A fetched file differs from its pinned digest";
            let error = if *pinned {
                ApiError::at(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "MODULE_DIGEST_MISMATCH",
                    detail,
                    "/data/attributes/sha256",
                )
            } else {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "MODULE_DIGEST_MISMATCH", detail)
            };
            error.with_meta(meta(&[
                ("file", json!(file)),
                ("expected", json!(expected)),
                ("actual", json!(actual)),
            ]))
        }
        FetchError::Manifest(problems) => {
            let errors = problems
                .iter()
                .map(|problem| {
                    let mut object =
                        ErrorObject::new(StatusCode::UNPROCESSABLE_ENTITY, problem.code(), problem.detail())
                            .with_meta("pointer", json!(problem.pointer()));
                    if let Problem::Invalid { constraint, .. } = problem {
                        object = object.with_meta("constraint", json!(constraint));
                    }
                    core_api::ApiError::of(object)
                })
                .collect();
            core_api::ApiError::all(errors)
                .map_or_else(|| internal(&"a refused manifest has no problem"), ApiError::from)
        }
        FetchError::Package { file, problem } => {
            let mut pairs = vec![("file", json!(file)), ("problem", json!(problem.code()))];
            if let Some(entry) = problem.entry() {
                pairs.push(("entry", json!(entry)));
            }
            if let Some(pointer) = problem.pointer() {
                pairs.push(("pointer", json!(pointer)));
            }
            if let Some(constraint) = problem.constraint() {
                pairs.push(("constraint", json!(constraint)));
            }
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "INVALID_PACKAGE", problem.detail()).with_meta(meta(&pairs))
        }
        FetchError::Wasm { file, problem } => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_WASM_COMPONENT",
            format!("The module's wasm code is not allowed: {}", problem.detail),
        )
        .with_meta(meta(&[
            ("file", json!(file)),
            ("problem", json!(problem.code.as_str())),
        ])),
    }
}

// ---------------------------------------------------------------------------------------------
// Requests.

/// A `POST` body: the manifest's URL and the caller's optional pin (C14, C17).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// The URL as the caller gave it.
    pub raw: String,
    /// The parsed URL.
    pub url: Url,
    /// The caller's `sha256` of the manifest.
    pub sha256: Option<String>,
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn resource_data(bytes: &[u8]) -> Result<Map<String, Value>, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let Value::Object(mut document) = document else {
        return Err(malformed("/data"));
    };
    let Some(Value::Object(data)) = document.remove("data") else {
        return Err(malformed("/data"));
    };
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource type must be module-versions",
            "/data/type",
        ));
    }
    if data.contains_key("relationships") {
        return Err(malformed("/data/relationships"));
    }
    Ok(data)
}

/// Parses a `POST` body.
pub fn asked(bytes: &[u8]) -> Result<Asked, ApiError> {
    let data = resource_data(bytes)?;
    if data.contains_key("id") {
        return Err(malformed("/data/id"));
    }
    let attributes = match data.get("attributes") {
        Some(Value::Object(map)) => map,
        _ => return Err(malformed("/data/attributes")),
    };
    let mut errors = Vec::new();
    for key in attributes.keys() {
        if key != "url" && key != "sha256" {
            errors.push(FieldError::new(key, "unknown", "Unknown attribute"));
        }
    }
    let url = match attributes.get("url") {
        None | Some(Value::Null) => {
            errors.push(FieldError::new("url", "required", "The manifest's URL is required"));
            None
        }
        Some(Value::String(raw)) => match parse_url(raw) {
            Some(url) => Some((raw.clone(), url)),
            None => {
                errors.push(FieldError::new(
                    "url",
                    "format",
                    "The URL must be an absolute https URL without userinfo, query or fragment, at most 2048 characters",
                ));
                None
            }
        },
        Some(_) => {
            errors.push(FieldError::new("url", "format", "The URL must be a string"));
            None
        }
    };
    let sha256 = match attributes.get("sha256") {
        None | Some(Value::Null) => None,
        Some(Value::String(digest)) if is_sha256(digest) => Some(digest.clone()),
        Some(_) => {
            errors.push(FieldError::new(
                "sha256",
                "format",
                "The digest must be 64 lower-case hex characters",
            ));
            None
        }
    };
    match url {
        Some((raw, url)) if errors.is_empty() => Ok(Asked { raw, url, sha256 }),
        _ => Err(WriteError::Validation(errors).into()),
    }
}

/// Parses a `PATCH` body of version `id`: `withdrawn`, the one writable attribute.
pub fn withdrawn_of(bytes: &[u8], id: &str) -> Result<Option<bool>, ApiError> {
    let data = resource_data(bytes)?;
    if data.get("id").and_then(Value::as_str) != Some(id) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "ID_MISMATCH",
            "The resource id does not match the URL",
            "/data/id",
        ));
    }
    let attributes = match data.get("attributes") {
        None => return Ok(None),
        Some(Value::Object(map)) => map,
        Some(_) => return Err(malformed("/data/attributes")),
    };
    let mut errors = Vec::new();
    let mut withdrawn = None;
    for (key, value) in attributes {
        if key == "withdrawn" {
            match value {
                Value::Bool(flag) => withdrawn = Some(*flag),
                _ => errors.push(FieldError::new(key, "type", "withdrawn must be a boolean")),
            }
        } else {
            errors.push(FieldError::new(key, "immutable", "A module version is immutable"));
        }
    }
    if errors.is_empty() {
        Ok(withdrawn)
    } else {
        Err(WriteError::Validation(errors).into())
    }
}

/// Which attributes an answer carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fields {
    /// Every attribute; `manifest` only when `true`.
    All {
        /// Whether `manifest` is in.
        manifest: bool,
    },
    /// The named attributes only.
    Named(BTreeSet<String>),
}

impl Fields {
    /// `fields[module-versions]`, or the default of a list (`list`) or a single read.
    pub fn of(query: &QueryParams, list: bool) -> Result<Self, ApiError> {
        let mut named = None;
        for (kind, names) in query.fields() {
            if kind != TYPE {
                return Err(invalid_query(
                    &format!("fields[{kind}]"),
                    format!("Unknown resource type '{kind}'"),
                ));
            }
            let mut set = BTreeSet::new();
            for name in names {
                if name == PACKAGE {
                    if list {
                        return Err(invalid_query(
                            &format!("fields[{TYPE}]"),
                            format!("'{PACKAGE}' is served by id only"),
                        ));
                    }
                } else if !ATTRIBUTES.contains(&name) {
                    return Err(invalid_query(
                        &format!("fields[{TYPE}]"),
                        format!("Unknown field '{name}'"),
                    ));
                }
                set.insert(name.to_owned());
            }
            named = Some(set);
        }
        Ok(named.map_or(Self::All { manifest: !list }, Self::Named))
    }

    fn manifest(&self) -> bool {
        match self {
            Self::All { manifest } => *manifest,
            Self::Named(names) => names.contains("manifest"),
        }
    }

    /// Whether the answer carries the package document: only when it is named (C14).
    fn package(&self) -> bool {
        match self {
            Self::All { .. } => false,
            Self::Named(names) => names.contains(PACKAGE),
        }
    }

    fn keeps(&self, name: &str) -> bool {
        match self {
            Self::All { manifest } => name != "manifest" || *manifest,
            Self::Named(names) => names.contains(name),
        }
    }
}

/// A list's filters (C16).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// `filter[moduleId]`: one id or a comma-separated list.
    pub module_ids: Option<BTreeSet<String>>,
    /// `filter[source]`: `tenant` or `platform`.
    pub source: Option<store::Partition>,
    /// `filter[tier]`.
    pub tier: Option<Tier>,
    /// `filter[withdrawn]` (admin only).
    pub withdrawn: Option<bool>,
}

impl ListFilter {
    /// The filters of `query`; `admin` admits `filter[withdrawn]`.
    pub fn of(query: &QueryParams, admin: bool) -> Result<Self, ApiError> {
        let mut filter = Self::default();
        for (name, value) in query.filters() {
            let parameter = format!("filter{name}");
            let bad = |what: &str| invalid_query(&parameter, format!("Unknown {what} '{value}'"));
            match name {
                "[moduleId]" | "[moduleId][eq]" | "[moduleId][in]" => {
                    let ids: BTreeSet<String> = value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    filter.module_ids = Some(ids);
                }
                "[source]" | "[source][eq]" => {
                    let source = store::Partition::parse(value).ok_or_else(|| bad("source"))?;
                    if admin && source != store::Partition::Platform {
                        return Err(bad("source"));
                    }
                    filter.source = Some(source);
                }
                "[tier]" | "[tier][eq]" => filter.tier = Some(Tier::parse(value).ok_or_else(|| bad("tier"))?),
                "[withdrawn]" | "[withdrawn][eq]" if admin => {
                    filter.withdrawn = Some(match value {
                        "true" => true,
                        "false" => false,
                        _ => return Err(bad("value")),
                    });
                }
                _ => {
                    let names = if admin {
                        "moduleId, source, tier and withdrawn"
                    } else {
                        "moduleId, source and tier"
                    };
                    return Err(invalid_query(&parameter, format!("Only filter[{names}] are supported")));
                }
            }
        }
        Ok(filter)
    }

    fn keeps(&self, version: &Version) -> bool {
        self.module_ids
            .as_ref()
            .is_none_or(|ids| ids.contains(&version.module_id))
            && self.tier.is_none_or(|tier| tier == version.tier)
            && self.withdrawn.is_none_or(|w| w == version.withdrawn)
    }
}

/// A list's order (C16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// By `moduleId`, then semantic version descending.
    Default,
    /// `sort=createdAt`.
    CreatedAt,
    /// `sort=-createdAt`.
    CreatedAtDesc,
}

impl Order {
    /// `sort`, or the default.
    pub fn of(query: &QueryParams) -> Result<Self, ApiError> {
        match query.sort() {
            None => Ok(Self::Default),
            Some("createdAt") => Ok(Self::CreatedAt),
            Some("-createdAt") => Ok(Self::CreatedAtDesc),
            Some(other) => Err(invalid_query(
                "sort",
                format!("Cannot sort by '{other}': only createdAt and -createdAt"),
            )),
        }
    }
}

/// Semantic version order (SemVer 2.0 precedence), the text when one does not parse.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(a), Ok(b)) => a.cmp_precedence(&b).then_with(|| a.cmp(&b)),
        _ => a.cmp(b),
    }
}

/// Sorts `versions` by `order`; ties by id, so a page is stable.
pub fn sort(versions: &mut [Version], order: Order) {
    versions.sort_by(|a, b| {
        let primary = match order {
            Order::Default => a
                .module_id
                .cmp(&b.module_id)
                .then_with(|| compare_versions(&b.version, &a.version)),
            Order::CreatedAt => a.created_at.cmp(&b.created_at),
            Order::CreatedAtDesc => b.created_at.cmp(&a.created_at),
        };
        primary.then_with(|| a.id.cmp(&b.id))
    });
}

// ---------------------------------------------------------------------------------------------
// Answers.

fn self_link(links: &LinkBuilder, admin: bool, id: &str) -> String {
    if admin {
        links.path(&["admin", TYPE, id])
    } else {
        links.path(&[TYPE, id])
    }
}

/// The resource of one version read by id: [`resource`], and the stored package document as
/// `package` when `fields` names it (kn-dev spec p4/09 C14). `package` is the document the caller
/// read under the version's own admission, `None` when the fieldset does not ask for it.
pub fn resource_by_id(
    version: &Version,
    links: &LinkBuilder,
    admin: bool,
    fields: &Fields,
    package: Option<Value>,
) -> Value {
    let mut resource = resource(version, links, admin, fields);
    if let (true, Some(package)) = (fields.package(), package) {
        resource["attributes"][PACKAGE] = package;
    }
    resource
}

/// The package document of `bytes`, as stored: the fetch checked it, so anything else is a fault.
fn package_document(bytes: &[u8]) -> Result<Value, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| internal(&format!("a stored package is not JSON: {e}")))
}

/// The path of `version`'s package document among its files.
fn package_path(version: &Version) -> Option<&str> {
    version
        .files
        .iter()
        .find(|f| f.kind == crate::fetch::Kind::Package)
        .map(|f| f.path.as_str())
}

/// The Annex C resource of `version`.
pub fn resource(version: &Version, links: &LinkBuilder, admin: bool, fields: &Fields) -> Value {
    let files: Vec<Value> = version
        .files
        .iter()
        .map(|f| json!({ "kind": f.kind.as_str(), "path": f.path, "sha256": f.sha256, "bytes": f.bytes }))
        .collect();
    let values: [(&str, Value); 18] = [
        ("moduleId", json!(version.module_id)),
        ("version", json!(version.version)),
        ("name", json!(version.name)),
        ("description", json!(version.description)),
        ("author", json!(version.author)),
        ("tier", json!(version.tier.as_str())),
        ("source", json!(version.partition.as_str())),
        ("origin", json!(version.origin.as_str())),
        ("url", json!(version.url)),
        ("baseUrl", json!(version.base_url)),
        ("manifestSha256", json!(version.manifest_sha256)),
        ("packageSha256", json!(version.package_sha256)),
        ("uiSha256", json!(version.ui_sha256)),
        ("bytes", json!(version.bytes)),
        ("files", Value::Array(files)),
        ("withdrawn", json!(version.withdrawn)),
        ("createdAt", json!(version.created_at.to_string())),
        ("manifest", version.manifest.clone().unwrap_or(Value::Null)),
    ];
    let mut attributes = Map::new();
    for (name, value) in values {
        if fields.keeps(name) && !(name == "manifest" && version.manifest.is_none()) {
            attributes.insert(name.to_owned(), value);
        }
    }
    let id = wire(version.id);
    json!({
        "type": TYPE,
        "id": id,
        "attributes": attributes,
        "links": { "self": self_link(links, admin, &id) },
    })
}

fn one(version: &Version, links: &LinkBuilder, admin: bool, status: StatusCode) -> Response {
    let body = json!({ "data": resource(version, links, admin, &Fields::All { manifest: true }) });
    if status == StatusCode::CREATED {
        created(body)
    } else {
        document(status, body)
    }
}

fn page(
    state: &ModulesState,
    query: &QueryParams,
    links: &LinkBuilder,
    admin: bool,
    fields: &Fields,
    versions: &[Version],
) -> Response {
    let platform = state.settings().platform();
    let page = core_authz::api::page(
        query,
        platform.u64_or(core_authz::api::PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(core_authz::api::PAGE_SIZE_MAX, 200),
    );
    let total = versions.len() as u64;
    let pages = total.div_ceil(page.size.max(1));
    let offset = usize::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(usize::MAX);
    let size = usize::try_from(page.size).unwrap_or(usize::MAX);
    let data: Vec<Value> = versions
        .iter()
        .skip(offset)
        .take(size)
        .map(|v| resource(v, links, admin, fields))
        .collect();
    let path = if admin {
        links.path(&["admin", TYPE])
    } else {
        links.path(&[TYPE])
    };
    let page_links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": page_links,
        }),
    )
}

// ---------------------------------------------------------------------------------------------
// Audit and events.

fn target(version_id: Uuid, module_id: &str, version: &str) -> Option<Target> {
    Some(Target::new(
        TARGET,
        version_id.to_string(),
        Some(format!("{module_id}@{version}")),
    ))
}

pub(crate) fn audit_queue(state: &ModulesState) -> Result<&kn_audit::AuditQueue, ApiError> {
    state
        .emitter
        .audit()
        .ok_or_else(|| internal(&"the module routes need the audit queue"))
}

pub(crate) async fn tenant_audit<T: serde::Serialize>(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    caller: (&Actor, Option<&kn_audit::Client>),
    request_id: &RequestId,
    name: &str,
    target: Option<Target>,
    details: &T,
) -> Result<PendingReceipt, ApiError> {
    let queue = audit_queue(state)?;
    let event = core_metadata::audit::builder(name, caller.0, Some(request_id.as_str()), caller.1)
        .target(target)
        .details(details)
        .build()
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    core_metadata::audit::record(queue, &mut core_metadata::store::Tx::Tenant(tx), event)
        .await
        .map_err(ApiError::from)
}

async fn platform_audit<T: serde::Serialize>(
    state: &ModulesState,
    tx: &mut PlatformTx<'_>,
    caller: &Caller,
    request_id: &RequestId,
    name: &str,
    target: Option<Target>,
    details: &T,
) -> Result<PendingReceipt, ApiError> {
    let queue = audit_queue(state)?;
    let event = core_metadata::audit::platform_builder(
        name,
        &admin_actor(caller),
        Some(request_id.as_str()),
        caller.client.as_ref(),
    )
    .target(target)
    .details(details)
    .build_platform()
    .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue_platform(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

fn changed(id: Uuid, change: ConfigChange, fields: &[&str]) -> ConfigChanged {
    ConfigChanged {
        collection: CONFIG_COLLECTION.to_owned(),
        record_id: id,
        change,
        version: None,
        changed_fields: fields.iter().map(|f| (*f).to_owned()).collect(),
        parents: std::collections::BTreeMap::new(),
    }
}

pub(crate) fn context(request_id: &RequestId, user: Option<Uuid>) -> EventContext {
    EventContext {
        correlation_id: Some(request_id.as_str().to_owned()),
        user_id: user,
        org_node: None,
    }
}

pub(crate) async fn tenant_changed(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    request_id: &RequestId,
    user: Option<Uuid>,
    event: ConfigChanged,
) -> Result<PendingReceipt, ApiError> {
    core_events::emit_config_changed(&state.emitter, tx, &context(request_id, user), event)
        .await
        .map_err(|e| internal(&e))
}

async fn platform_changed(
    state: &ModulesState,
    tx: &mut PlatformTx<'_>,
    request_id: &RequestId,
    user: Uuid,
    event: ConfigChanged,
) -> Result<PendingReceipt, ApiError> {
    core_events::emit_platform_config_changed(
        &state.emitter,
        tx,
        EventScope::Platform,
        &context(request_id, Some(user)),
        event,
    )
    .await
    .map_err(|e| internal(&e))
}

pub(crate) async fn commit_tenant(
    state: &ModulesState,
    tx: TenantTx<'_>,
    pending: Vec<PendingReceipt>,
) -> Result<(), ApiError> {
    state
        .emitter
        .outbox()
        .commit(tx, pending)
        .await
        .map(|_| ())
        .map_err(|e| internal(&e))
}

async fn commit_platform(
    state: &ModulesState,
    tx: PlatformTx<'_>,
    pending: Vec<PendingReceipt>,
) -> Result<(), ApiError> {
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map(|_| ())
        .map_err(|e| internal(&e))
}

/// The host of `url` for `module-version.fetch-failed` (an IPv6 literal in brackets).
fn host_of(url: &Url) -> String {
    match url.host() {
        Some(url::Host::Ipv6(address)) => format!("[{address}]"),
        Some(host) => host.to_string(),
        None => String::new(),
    }
}

/// Writes `module-version.fetch-failed` for `error` in its own transaction (C20). A failure to
/// write it is logged: the caller still gets the fetch's error.
async fn fetch_failed(
    state: &ModulesState,
    scope: &kn_db::TenantScope,
    caller: (&Actor, Option<&kn_audit::Client>),
    request_id: &RequestId,
    url: &Url,
    error: &ApiError,
) {
    let reason = error
        .errors()
        .first()
        .and_then(|e| e.pointer("/meta/reason"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let details = ModuleVersionFetchFailed {
        code: error.code().to_owned(),
        reason,
        host: host_of(url),
    };
    let written = async {
        let mut tx = state
            .db()
            .begin_tenant(scope, kn_db::NodeBinding::root("core-modules:api"))
            .await?;
        let pending = tenant_audit(
            state,
            &mut tx,
            caller,
            request_id,
            "module-version.fetch-failed",
            None,
            &details,
        )
        .await?;
        commit_tenant(state, tx, vec![pending]).await
    }
    .await;
    if let Err(failure) = written {
        tracing::warn!(
            code = failure.code(),
            "module-version.fetch-failed could not be written"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The tenant's routes.

async fn registry(state: &ModulesState, filter: &store::Filter, manifest: bool) -> Result<Vec<Version>, ApiError> {
    let limit = settings::registry_max_versions(&state.settings().platform());
    let mut tx = state.db().begin_platform_read(store::REGISTRY_READ).await?;
    let versions = platform::list(&mut tx, filter, manifest, limit).await?;
    tx.commit().await?;
    Ok(versions)
}

/// `GET /{slug}/api/module-versions`: the tenant's own versions and the registry's that are not
/// withdrawn, merged in memory (B4).
async fn list_tenant(
    State(state): State<ModulesState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let filter = ListFilter::of(&query, false)?;
    let order = Order::of(&query)?;
    let fields = Fields::of(&query, true)?;
    let manifest = fields.manifest();
    let TenantCaller { mut tx, .. } = tenant_caller(&state, &head, VIEW_SETUP, false).await?;
    let stored = store::Filter {
        module_id: None,
        tier: filter.tier,
        withdrawn: None,
    };
    let mut versions = Vec::new();
    if filter.source != Some(store::Partition::Platform) {
        let view = state.settings().tenant(tx.tenant()).await.map_err(|e| internal(&e))?;
        let limit = settings::quota_versions(&view).unwrap_or(u64::MAX);
        versions.extend(tenant::list(&mut tx, &stored, manifest, limit).await?);
    }
    tx.commit().await?;
    if filter.source != Some(store::Partition::Tenant) {
        let visible = store::Filter {
            withdrawn: Some(false),
            ..stored
        };
        versions.extend(registry(&state, &visible, manifest).await?);
    }
    versions.retain(|v| filter.keeps(v));
    sort(&mut versions, order);
    Ok(page(
        &state,
        &query,
        &LinkBuilder::new(&slug),
        false,
        &fields,
        &versions,
    ))
}

/// The version `id` the tenant can see: its own, else a registry version (withdrawn ones too).
pub(crate) async fn visible(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    manifest: bool,
) -> Result<Option<Version>, ApiError> {
    if let Some(version) = tenant::get(tx, id, manifest).await? {
        return Ok(Some(version));
    }
    let mut ptx = state.db().begin_platform_read(store::REGISTRY_READ).await?;
    let version = platform::get(&mut ptx, id, manifest).await?;
    ptx.commit().await?;
    Ok(version)
}

/// `GET /{slug}/api/module-versions/{id}`.
async fn get_tenant(
    State(state): State<ModulesState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let fields = Fields::of(&query, false)?;
    let TenantCaller { mut tx, scope, .. } = tenant_caller(&state, &head, VIEW_SETUP, false).await?;
    let uuid = stored(&id)?;
    let version = visible(&state, &mut tx, uuid, fields.manifest()).await?;
    tx.commit().await?;
    let version = version.ok_or_else(|| not_found(&id))?;
    // C14: the package document, through the store's one read (spec p4/01 C15), which answers
    // only for a version this tenant can read.
    let package = match package_path(&version).filter(|_| fields.package()) {
        Some(path) => store::file(
            state.db(),
            state.blobs.as_ref(),
            &scope,
            version.id,
            crate::fetch::Kind::Package,
            path,
        )
        .await
        .map_err(|e| internal(&e))?
        .map(|bytes| package_document(&bytes))
        .transpose()?,
        None => None,
    };
    let links = LinkBuilder::new(&slug);
    Ok(document(
        StatusCode::OK,
        json!({ "data": resource_by_id(&version, &links, false, &fields, package) }),
    ))
}

/// `DELETE /{slug}/api/module-versions/{id}`: one of the tenant's own versions, and the blobs no
/// other version of the tenant references.
async fn delete_tenant(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let TenantCaller {
        mut tx,
        actor,
        user,
        client,
        ..
    } = tenant_caller(&state, &head, MANAGE_MODULES, true).await?;
    let actor = actor.ok_or_else(ApiError::unauthorized)?;
    let uuid = stored(&id)?;
    tenant::serialize(&mut tx).await?;
    let Some(version) = tenant::get(&mut tx, uuid, false).await? else {
        let held = visible(&state, &mut tx, uuid, false).await?;
        return Err(if held.is_some() { read_only() } else { not_found(&id) });
    };
    // Kn-dev spec p4/03 C26: an install's version stays; the foreign key decides a race.
    if let Some(install) = crate::installs::store::using_tenant_version(&mut tx, uuid).await? {
        return Err(version_in_use().with_meta(install_meta(&state, install)));
    }
    tenant::delete(&mut tx, state.blobs.as_ref(), &version)
        .await
        .map_err(|error| {
            if is_restricted(&error) {
                version_in_use()
            } else {
                error.into()
            }
        })?;
    let details = ModuleVersionDeleted {
        module_id: version.module_id.clone(),
        version: version.version.clone(),
    };
    let audited = tenant_audit(
        &state,
        &mut tx,
        (&actor, client.as_ref()),
        &request_id,
        "module-version.deleted",
        target(version.id, &version.module_id, &version.version),
        &details,
    )
    .await?;
    let event = tenant_changed(
        &state,
        &mut tx,
        &request_id,
        user,
        changed(version.id, ConfigChange::Deleted, &[]),
    )
    .await?;
    commit_tenant(&state, tx, vec![audited, event]).await?;
    Ok(kn_jsonapi::Rendered::no_content().into_response())
}

/// The registry's module ids, read before a tenant's fetch: a tenant cannot shadow them (C7).
async fn reserved_ids(state: &ModulesState) -> Result<BTreeSet<String>, ApiError> {
    let mut tx = state.db().begin_platform_read(store::REGISTRY_READ).await?;
    let ids = platform::module_ids(&mut tx).await?;
    tx.commit().await?;
    Ok(ids)
}

/// `quota.module-versions`' usage (C19): the tenant's own versions, the count [`room`] checks.
pub struct OwnVersions;

impl OwnVersions {
    /// The resource name of `quota.module-versions`' `collection`.
    pub const RESOURCE: &'static str = "module-versions";
}

impl core_settings::quota::OwnedCount for OwnVersions {
    fn count<'a>(&'a self, tx: &'a mut TenantTx<'_>) -> futures::future::BoxFuture<'a, Result<i64, WriteError>> {
        Box::pin(async move {
            let used = tenant::count(tx)
                .await
                .map_err(|e| WriteError::Internal(format!("module versions: {e}")))?;
            Ok(i64::try_from(used).unwrap_or(i64::MAX))
        })
    }
}

/// The tenant's room for one more version (C12, C19): `quota.module-versions` and
/// `modules.tenant.max-stored-bytes`, with `adding` bytes more.
async fn room(tx: &mut TenantTx<'_>, view: &kn_settings::View, adding: u64) -> Result<(), ApiError> {
    if let Some(limit) = settings::quota_versions(view) {
        let used = tenant::count(tx).await?;
        if used >= limit {
            return Err(quota(settings::QUOTA_VERSIONS, limit, used));
        }
    }
    let limit = settings::tenant_max_stored_bytes(view);
    let used = tenant::stored_bytes(tx).await?;
    if used >= limit || used.saturating_add(adding) > limit {
        return Err(storage_full(limit, used));
    }
    Ok(())
}

/// `POST /{slug}/api/module-versions`: fetches a version into the tenant's own store (Annex B).
async fn fetch_tenant(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let TenantCaller {
        mut tx,
        scope,
        actor,
        user,
        client,
    } = tenant_caller(&state, &head, MANAGE_MODULES, true).await?;
    let actor = actor.ok_or_else(ApiError::unauthorized)?;
    let asked = asked(&bytes)?;
    // 1. Admit: the rate, the quota and the stored bytes, then one of the process's slots. The
    // budget's count commits only when every check passed.
    let view = state.settings().tenant(tx.tenant()).await.map_err(|e| internal(&e))?;
    let platform_view = state.settings().platform();
    if let Err(seconds) = tenant::take_budget(&mut tx, settings::max_per_minute(&view)).await? {
        return Err(too_soon(seconds));
    }
    room(&mut tx, &view, 0).await?;
    let Some(slot) = state.fetcher.slots().take(settings::max_concurrent(&platform_view)) else {
        return Err(no_slot());
    };
    tx.commit().await?;
    let reserved = reserved_ids(&state).await?;
    let limits = Limits::read(&platform_view, &view);
    // 2, 3. Fetch, outside any transaction.
    let fetched = state
        .fetcher
        .fetch(&asked.url, asked.sha256.as_deref(), Source::Fetched, &limits, &reserved)
        .await;
    drop(slot);
    let caller = (&actor, client.as_ref());
    let fetched = match fetched {
        Ok(fetched) => fetched,
        Err(error) => {
            let error = fetch_error(&error);
            fetch_failed(&state, &scope, caller, &request_id, &asked.url, &error).await;
            return Err(error);
        }
    };
    // 4, 5. Decide and store, in one TenantTx.
    match store_tenant(&state, &scope, caller, user, &request_id, &asked, &fetched).await {
        Ok((version, status)) => Ok(one(&version, &LinkBuilder::new(&slug), false, status)),
        Err(error) => {
            if matches!(
                error.code(),
                "MODULE_VERSION_EXISTS" | "MODULE_STORAGE_FULL" | "QUOTA_EXCEEDED"
            ) {
                fetch_failed(&state, &scope, caller, &request_id, &asked.url, &error).await;
            }
            Err(error)
        }
    }
}

async fn store_tenant(
    state: &ModulesState,
    scope: &kn_db::TenantScope,
    caller: (&Actor, Option<&kn_audit::Client>),
    user: Option<Uuid>,
    request_id: &RequestId,
    asked: &Asked,
    fetched: &Fetched,
) -> Result<(Version, StatusCode), ApiError> {
    let manifest = &fetched.manifest;
    let mut tx = state
        .db()
        .begin_tenant(scope, kn_db::NodeBinding::root("core-modules:api"))
        .await?;
    tenant::serialize(&mut tx).await?;
    let details = ModuleVersionFetched {
        module_id: manifest.id.clone(),
        version: manifest.version.clone(),
        tier: manifest.tier.as_str().to_owned(),
        url: asked.raw.clone(),
        manifest_sha256: fetched
            .digest(crate::fetch::Kind::Manifest)
            .unwrap_or_default()
            .to_owned(),
        bytes: fetched.bytes(),
    };
    if let Some(stored) = tenant::find(&mut tx, &manifest.id, &manifest.version, true).await? {
        if !stored.same_files(&fetched.files) {
            return Err(exists(&manifest.id, &manifest.version));
        }
        let audited = tenant_audit(
            state,
            &mut tx,
            caller,
            request_id,
            "module-version.fetched",
            target(stored.id, &stored.module_id, &stored.version),
            &details,
        )
        .await?;
        commit_tenant(state, tx, vec![audited]).await?;
        return Ok((stored, StatusCode::OK));
    }
    let view = state.settings().tenant(tx.tenant()).await.map_err(|e| internal(&e))?;
    let adding = tenant::new_bytes(&mut tx, &fetched.files).await?;
    room(&mut tx, &view, adding).await?;
    let id = Uuid::now_v7();
    let new = NewVersion {
        id,
        origin: Origin::Fetched,
        url: Some(&asked.raw),
        manifest,
        files: &fetched.files,
        by: user,
    };
    tenant::insert(&mut tx, state.blobs.as_ref(), &new).await?;
    let audited = tenant_audit(
        state,
        &mut tx,
        caller,
        request_id,
        "module-version.fetched",
        target(id, &manifest.id, &manifest.version),
        &details,
    )
    .await?;
    let event = tenant_changed(
        state,
        &mut tx,
        request_id,
        user,
        changed(id, ConfigChange::Created, &[]),
    )
    .await?;
    let stored = tenant::get(&mut tx, id, true)
        .await?
        .ok_or_else(|| internal(&"a stored module version is missing"))?;
    commit_tenant(state, tx, vec![audited, event]).await?;
    Ok((stored, StatusCode::CREATED))
}

// ---------------------------------------------------------------------------------------------
// The platform registry's routes.

/// `GET /{slug}/api/admin/module-versions`.
async fn list_admin(
    State(state): State<ModulesState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let filter = ListFilter::of(&query, true)?;
    let order = Order::of(&query)?;
    let fields = Fields::of(&query, true)?;
    admin(&state, &head).await?;
    let stored = store::Filter {
        module_id: None,
        tier: filter.tier,
        withdrawn: filter.withdrawn,
    };
    let limit = settings::registry_max_versions(&state.settings().platform());
    let mut tx = state.db().begin_platform_read(ADMIN_TX).await?;
    let mut versions = platform::list(&mut tx, &stored, fields.manifest(), limit).await?;
    tx.commit().await?;
    versions.retain(|v| filter.keeps(v));
    sort(&mut versions, order);
    Ok(page(&state, &query, &LinkBuilder::new(&slug), true, &fields, &versions))
}

/// `GET /{slug}/api/admin/module-versions/{id}`.
async fn get_admin(
    State(state): State<ModulesState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let fields = Fields::of(&query, false)?;
    admin(&state, &head).await?;
    let uuid = stored(&id)?;
    let mut tx = state.db().begin_platform_read(ADMIN_TX).await?;
    let version = platform::get(&mut tx, uuid, fields.manifest()).await?;
    // C14: the registry's own blob, in the same labelled read.
    let package = match version.as_ref().and_then(package_path).filter(|_| fields.package()) {
        Some(path) => {
            let digest = version
                .as_ref()
                .and_then(|v| v.files.iter().find(|f| f.path == path))
                .map(|f| f.sha256.clone())
                .unwrap_or_default();
            platform::blob(&mut tx, state.blobs.as_ref(), &digest)
                .await?
                .map(|bytes| package_document(&bytes))
                .transpose()?
        }
        None => None,
    };
    tx.commit().await?;
    let version = version.ok_or_else(|| not_found(&id))?;
    Ok(document(
        StatusCode::OK,
        json!({ "data": resource_by_id(&version, &LinkBuilder::new(&slug), true, &fields, package) }),
    ))
}

/// `422 MODULE_ID_RESERVED` for the registration of an id the seed holds or ever held (kn-dev
/// spec p4/13 C8): `meta.pointer` into the manifest and `meta.id`.
pub fn id_reserved(id: &str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "MODULE_ID_RESERVED",
        "This module id is reserved",
    )
    .with_meta(core_authz::error::meta(&[("pointer", json!("/id")), ("id", json!(id))]))
}

/// `POST /{slug}/api/admin/module-versions`: registers a version (Annex B, `registered` source).
async fn register(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let asked = asked(&bytes)?;
    let platform_view = state.settings().platform();
    let limit = settings::registry_max_versions(&platform_view);
    {
        let mut tx = state.db().begin_platform_read(ADMIN_TX).await?;
        let used = platform::count(&mut tx).await?;
        tx.commit().await?;
        if used >= limit {
            return Err(quota(settings::REGISTRY_MAX_VERSIONS, limit, used));
        }
    }
    let Some(slot) = state.fetcher.slots().take(settings::max_concurrent(&platform_view)) else {
        return Err(no_slot());
    };
    let limits = Limits::read(&platform_view, &platform_view);
    let fetched = state
        .fetcher
        .fetch(
            &asked.url,
            asked.sha256.as_deref(),
            Source::Registered,
            &limits,
            &BTreeSet::new(),
        )
        .await;
    drop(slot);
    let fetched = fetched.map_err(|e| fetch_error(&e))?;
    let manifest = &fetched.manifest;
    // Kn-dev spec p6/08 C16: every quota's derived setting definition passes the definition checks.
    let problems = crate::quotas::problems(&manifest.id, &manifest.document);
    if !problems.is_empty() {
        return Err(fetch_error(&FetchError::Manifest(problems)));
    }
    let mut tx = state.db().begin_platform(ADMIN_TX).await?;
    platform::serialize(&mut tx).await?;
    // Kn-dev spec p4/13 C8: an id the seed holds or ever held, withdrawn or not, is the platform's.
    if platform::seeded(&mut tx, &manifest.id).await? {
        tx.rollback().await?;
        return Err(id_reserved(&manifest.id));
    }
    let details = PlatformModuleVersionRegistered {
        module_id: manifest.id.clone(),
        version: manifest.version.clone(),
        tier: manifest.tier.as_str().to_owned(),
        url: asked.raw.clone(),
        manifest_sha256: fetched
            .digest(crate::fetch::Kind::Manifest)
            .unwrap_or_default()
            .to_owned(),
        bytes: fetched.bytes(),
    };
    let links = LinkBuilder::new(&slug);
    if let Some(stored) = platform::find(&mut tx, &manifest.id, &manifest.version, true).await? {
        tx.commit().await?;
        if stored.origin == Origin::Distribution || !stored.same_files(&fetched.files) {
            return Err(exists(&manifest.id, &manifest.version));
        }
        return Ok(one(&stored, &links, true, StatusCode::OK));
    }
    let used = platform::count(&mut tx).await?;
    if used >= limit {
        return Err(quota(settings::REGISTRY_MAX_VERSIONS, limit, used));
    }
    let id = Uuid::now_v7();
    let user = caller.principal.user_id;
    let new = NewVersion {
        id,
        origin: Origin::Registered,
        url: Some(&asked.raw),
        manifest,
        files: &fetched.files,
        by: Some(user),
    };
    platform::insert(&mut tx, state.blobs.as_ref(), &new).await?;
    // Kn-dev spec p6/08 C16: the quotas' platform setting definitions, in the same transaction,
    // each with its `ConfigChanged` through the outbox (rule 3).
    let derived = match crate::quotas::derive(&mut tx, &manifest.id, &manifest.document).await {
        Ok(derived) => derived,
        Err(crate::quotas::DeriveError::Owned(key)) => {
            tx.rollback().await?;
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "CONFLICT",
                "A quota's setting definition exists and another owner holds it",
            )
            .with_meta(core_authz::error::meta(&[("setting", json!(key))])));
        }
        Err(crate::quotas::DeriveError::Db(error)) => return Err(internal(&error)),
    };
    let mut pending = Vec::with_capacity(derived.len() + 2);
    for event in derived {
        pending.push(platform_changed(&state, &mut tx, &request_id, caller.principal.user_id, event).await?);
    }
    let audited = platform_audit(
        &state,
        &mut tx,
        &caller,
        &request_id,
        "platform-module-version.registered",
        target(id, &manifest.id, &manifest.version),
        &details,
    )
    .await?;
    let event = platform_changed(
        &state,
        &mut tx,
        &request_id,
        user,
        changed(id, ConfigChange::Created, &[]),
    )
    .await?;
    let stored = platform::get(&mut tx, id, true)
        .await?
        .ok_or_else(|| internal(&"a registered module version is missing"))?;
    pending.extend([audited, event]);
    commit_platform(&state, tx, pending).await?;
    Ok(registered(&stored, &links))
}

/// The registration's answer (C18): the version.
fn registered(version: &Version, links: &LinkBuilder) -> Response {
    created(json!({ "data": resource(version, links, true, &Fields::All { manifest: true }) }))
}

/// `PATCH /{slug}/api/admin/module-versions/{id}`: `withdrawn` only.
async fn update_admin(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let uuid = stored(&id)?;
    let withdrawn = withdrawn_of(&bytes, &id)?;
    let mut tx = state.db().begin_platform(ADMIN_TX).await?;
    let version = platform::lock(&mut tx, uuid).await?.ok_or_else(|| not_found(&id))?;
    if version.origin == Origin::Distribution {
        return Err(read_only());
    }
    let mut pending = Vec::new();
    if let Some(withdrawn) = withdrawn.filter(|w| *w != version.withdrawn) {
        let user = caller.principal.user_id;
        platform::set_withdrawn(&mut tx, uuid, withdrawn, Some(user)).await?;
        let details = PlatformModuleVersionUpdated {
            module_id: version.module_id.clone(),
            version: version.version.clone(),
            withdrawn,
        };
        pending.push(
            platform_audit(
                &state,
                &mut tx,
                &caller,
                &request_id,
                "platform-module-version.updated",
                target(uuid, &version.module_id, &version.version),
                &details,
            )
            .await?,
        );
        pending.push(
            platform_changed(
                &state,
                &mut tx,
                &request_id,
                user,
                changed(uuid, ConfigChange::Updated, &["withdrawn"]),
            )
            .await?,
        );
    }
    let stored = platform::get(&mut tx, uuid, true)
        .await?
        .ok_or_else(|| not_found(&id))?;
    commit_platform(&state, tx, pending).await?;
    Ok(one(&stored, &LinkBuilder::new(&slug), true, StatusCode::OK))
}

/// `DELETE /{slug}/api/admin/module-versions/{id}`: a registered version and the registry blobs
/// no other version references.
async fn delete_admin(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let uuid = stored(&id)?;
    let mut tx = state.db().begin_platform(ADMIN_TX).await?;
    let version = platform::lock(&mut tx, uuid).await?.ok_or_else(|| not_found(&id))?;
    if version.origin == Origin::Distribution {
        return Err(read_only());
    }
    // Kn-dev spec p4/03 C26: the foreign key decides, so no read crosses tenants (rule 4).
    platform::delete(&mut tx, state.blobs.as_ref(), &version)
        .await
        .map_err(|error| {
            if is_restricted(&error) {
                version_in_use()
            } else {
                error.into()
            }
        })?;
    let user = caller.principal.user_id;
    let details = PlatformModuleVersionDeleted {
        module_id: version.module_id.clone(),
        version: version.version.clone(),
    };
    let audited = platform_audit(
        &state,
        &mut tx,
        &caller,
        &request_id,
        "platform-module-version.deleted",
        target(uuid, &version.module_id, &version.version),
        &details,
    )
    .await?;
    let event = platform_changed(
        &state,
        &mut tx,
        &request_id,
        user,
        changed(uuid, ConfigChange::Deleted, &[]),
    )
    .await?;
    commit_platform(&state, tx, vec![audited, event]).await?;
    Ok(kn_jsonapi::Rendered::no_content().into_response())
}

#[cfg(test)]
mod tests;
