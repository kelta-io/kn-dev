//! A package installed as a tree through spec p2/31's engine (kn-dev spec p4/03 C6, C14, C29): a
//! module install, upgrade or uninstall.
//!
//! Core-modules builds the tree from a module version's package and decides what a module may
//! write; this module runs it under p2/31's programs, with p2/31's admission, locks, evidence,
//! convergence and security commit check, so a module's rows get the validators, quotas, history
//! and events every config write gets. A plan reads under the export snapshot program and writes
//! nothing ([`PlanSession`]). An apply is the config apply transaction ([`ApplySession`]): one
//! connection, one deadline, the universal lock order, the caller admitted under those locks.
//!
//! The tree's items are written as their type's writer (C7): a `moduleWrite: user` type's rows as
//! the consenting admin, with the admin's request evidence, and a `moduleWrite: host` type's rows
//! as [`PlatformWriter::MODULE_HOST`]. Both carry the apply, so history reads `APPLY` with the
//! apply's id (C15).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use core_config::bundle::{Bundle, Installed, Manifest, ProvenanceRow, Requires, SeedPlan};
use core_config::plan::{Inputs, Plan, PlanError, compute};
use core_config::run::{self, RunError};
use core_config::tree::{self, Desired, Mode};
use core_config_tree::{TreeFile, path};
use core_identity_data::me::Principal;
use core_metadata::apply::ApplyContext;
use core_metadata::config::{ConfigTypes, Ownership, Snapshot};
use core_metadata::graph::NodeId;
use core_metadata::pipeline::{Pipeline, Request};
use core_metadata::store::{self, Tx};
use core_metadata::{Actor, PlatformWriter, export, fields};
use kn_db::{DbError, ExportGuardMode, TenantTx};
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access;
use crate::api::AuthzState;
use crate::caller::Caller;
use crate::config_export::{Frozen, check_packages};
use crate::config_plan::{
    self, Admission, BUNDLE_PROVENANCE, Embedded, INSTALLS, MAX_STEPS, PUBLIC_DDL_LOCK_TIMEOUT, SEED_TYPE_PREFIX,
};
use crate::error::ApiError;

/// A package's rows, installed as a tree under one provenance key (C6, C16).
#[derive(Clone, Debug, PartialEq)]
pub struct PackageTree {
    /// The provenance key: `module:<id>`.
    pub key: String,
    /// The package's name: the module id.
    pub name: String,
    /// What the version is called, for the install record.
    pub title: String,
    /// The version the provenance rows and `package_install` get; for an uninstall, the
    /// installed one.
    pub version: String,
    /// The version's package digest (`package_install.package_hash`).
    pub hash: String,
    /// The package's items by node, each in item form. Empty for an uninstall.
    pub items: BTreeMap<NodeId, Map<String, Value>>,
    /// The `moduleWrite: host` types: their rows are written as the module host (C7).
    pub host_types: BTreeSet<String>,
    /// Rows the version lacks that stay, orphaned (C27: `has-data`, `in-use`).
    pub keep: BTreeSet<NodeId>,
    /// An uninstall: `package_install` and every provenance row left are deleted (C29).
    pub uninstall: bool,
    /// The version's direct actions, by tool key (kn-dev spec p6/06 C15): a view of the package
    /// may invoke them in the apply that installs them. Empty for an uninstall.
    pub direct_actions: BTreeSet<String>,
    /// The version's routes a view may read (kn-dev spec p4/16 G1): each readable route's key and
    /// the `*` segments of its path. A view of the package may read them in the apply that
    /// installs them. Empty for an uninstall.
    pub readable_routes: BTreeMap<String, usize>,
}

/// A computed package plan and what it was computed from. The snapshot, the provenance and the
/// caller's access inputs are read even when the engine refuses the tree, so the module's own
/// checks (C8–C12) report beside the engine's refusal.
#[derive(Debug)]
pub struct PackagePlan {
    /// The engine's plan, or its refusal (an unresolved reference, an invalid item).
    pub plan: Result<Plan, PlanError>,
    /// The tenant's configuration the plan compared.
    pub snapshot: Snapshot,
    /// The package's provenance as the plan read it.
    pub installed: Installed,
    /// The caller's access model inputs, read in the plan's transaction (C9's bound).
    pub access: access::Inputs,
}

/// The signed-in caller of `head` (a session or a PAT; a principal token is bound like a PAT).
///
/// # Errors
/// `401` without a credential.
pub async fn signed_in(state: &AuthzState, head: &core_settings::api::RequestHead) -> Result<Caller, ApiError> {
    Ok(state.auth.signed_in(head).await?)
}

/// The transaction a plan runs in, admitted for `VIEW_SETUP` (C2: spec p2/31 R10, R11).
pub struct PlanSession<'db> {
    state: &'db AuthzState,
    tx: TenantTx<'db>,
    frozen: Frozen,
    principal: Principal,
    types: Arc<ConfigTypes>,
}

impl<'db> PlanSession<'db> {
    /// Opens the export snapshot program for `caller`'s tenant and admits the caller: an active,
    /// non-portal user with `VIEW_SETUP`.
    ///
    /// # Errors
    /// `503 SCHEMA_BUSY` past the lock budget, `401`/`403` for the caller.
    pub async fn begin(state: &'db AuthzState, caller: &Caller, refusal: &'static str) -> Result<Self, ApiError> {
        let (authority, _) = state
            .export
            .as_ref()
            .ok_or_else(|| ApiError::busy(&"the export snapshot is unavailable"))?;
        let (lock_budget, budget) = config_plan::bounds(state)?;
        let deadline = tokio::time::Instant::now() + budget;
        let scope = caller.tenant.scope();
        let mut prepared = authority
            .begin_budgeted(&scope, lock_budget, deadline)
            .await
            .map_err(config_plan::lock_error)?;
        let frozen = config_plan::plan_facts(&mut prepared, scope.id().as_uuid(), caller.principal.user_id).await?;
        prepared
            .security_metadata_shared()
            .await
            .map_err(config_plan::lock_error)?;
        let mut tx = prepared
            .narrow(kn_db::NodeBinding::root("core-authz:package_apply"))
            .await?;
        let principal = config_plan::active_principal(&mut tx, caller, frozen.platform_admin).await?;
        if principal.user_type == "PORTAL" || !principal.has(core_settings::authz::VIEW_SETUP) {
            tx.rollback().await?;
            return Err(ApiError::forbidden(refusal));
        }
        Ok(Self {
            state,
            tx,
            frozen,
            principal,
            types: state.config_types.get(state),
        })
    }

    /// The plan's transaction: every read of the plan runs in it.
    pub fn tx(&mut self) -> &mut TenantTx<'db> {
        &mut self.tx
    }

    /// The caller, read in this transaction.
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// The config types.
    pub fn types(&self) -> &ConfigTypes {
        &self.types
    }

    /// The registry of system collections.
    pub fn registry(&self) -> &core_model::SystemCollectionRegistry {
        self.state.pipeline.registry()
    }

    /// The plan of `tree`. [`PackagePlan::plan`] holds the engine's refusal (an unresolved
    /// reference, an invalid item), which the caller reports as it sees fit.
    ///
    /// # Errors
    /// The transaction's or the caller's (`403` when the caller cannot read every type the plan
    /// compares, spec p2/31 R11).
    pub async fn compute(&mut self, tree: &PackageTree) -> Result<PackagePlan, ApiError> {
        compute_in(
            self.state,
            &mut self.tx,
            &self.frozen,
            &self.types,
            &self.principal,
            tree,
        )
        .await
    }

    /// The record counts of the plan's drops, for display only (C28).
    ///
    /// # Errors
    /// The transaction's.
    pub async fn annotate_counts(&mut self, plan: &mut Plan) -> Result<(), ApiError> {
        config_plan::annotate_counts(&mut self.tx, plan).await
    }

    /// Ends the plan: it wrote nothing.
    ///
    /// # Errors
    /// The commit's.
    pub async fn finish(self) -> Result<(), ApiError> {
        self.tx.commit().await?;
        Ok(())
    }

    /// Ends the plan after a refusal.
    ///
    /// # Errors
    /// The rollback's.
    pub async fn abort(self) -> Result<(), ApiError> {
        self.tx.rollback().await?;
        Ok(())
    }
}

/// The apply transaction of a package (C14): the config apply program, its admission and its
/// writes.
pub struct ApplySession<'db> {
    state: &'db AuthzState,
    caller: Caller,
    tx: TenantTx<'db>,
    admission: AdmittedParts,
    types: Arc<ConfigTypes>,
    request_id: Option<String>,
    deadline: tokio::time::Instant,
    pipeline: Option<Pipeline>,
    apply: Option<Arc<ApplyContext>>,
    /// A step wrote `auth-methods`: [`ApplySession::finish`] runs the lockout guard (kn-dev spec p5/02 C3).
    written_guarded: std::collections::BTreeSet<String>,
}

struct AdmittedParts {
    frozen: Arc<Frozen>,
    definitions: Arc<config_plan::FrozenApply>,
    principal: Principal,
    evidence: Arc<dyn core_metadata::UserAuthorization>,
    admissions: core_metadata::Admissions,
}

/// Kn-dev spec p4/03 C23: the tenant guard of a module enable or disable, `ROW EXCLUSIVE` as every
/// config write's (spec p2/20), so it serializes with every apply and every export snapshot and two
/// toggles of one tenant run side by side. It waits at most `config.apply.lock-timeout-ms`, as an
/// apply's locks do (spec p2/31 R41). A no-op when `tx` holds the guard.
///
/// # Errors
/// `503 SCHEMA_BUSY` with `Retry-After` past the wait, after which `tx` only rolls back.
pub async fn tenant_guard(state: &AuthzState, tx: &mut TenantTx<'_>) -> Result<(), ApiError> {
    if tx.has_export_write_guard() {
        return Ok(());
    }
    let (lock_budget, _) = config_plan::bounds(state)?;
    tx.export_write_guard_within(ExportGuardMode::RowExclusive, lock_budget)
        .await
        .map_err(config_plan::lock_error)
}

impl<'db> ApplySession<'db> {
    /// Opens the config apply transaction for `caller`'s tenant (catalog guard, tenant guard, UI
    /// fence, metadata fence exclusive, then the administrator lock when `touches`), reads the
    /// caller again under those locks and admits them with `admitted`.
    ///
    /// # Errors
    /// `503 SCHEMA_BUSY` past `config.apply.lock-timeout-ms`, `401` for a caller no longer
    /// active, `403 FORBIDDEN` (`refusal`) when `admitted` refuses.
    pub async fn begin(
        state: &'db AuthzState,
        caller: &Caller,
        request_id: Option<String>,
        touches: bool,
        admitted: impl Fn(&Principal) -> bool,
        refusal: &'static str,
    ) -> Result<Self, ApiError> {
        let (lock_budget, budget) = config_plan::bounds(state)?;
        let deadline = tokio::time::Instant::now() + budget;
        let types = state.config_types.get(state);
        let Admission {
            tx,
            frozen,
            platform_admins: _,
            definitions,
            principal,
            evidence,
            admissions,
        } = config_plan::admit_converged(
            state,
            caller,
            &types,
            types.names().map(str::to_owned),
            (lock_budget, deadline),
            touches,
            admitted,
            refusal,
        )
        .await?;
        Ok(Self {
            state,
            caller: caller.clone(),
            tx,
            admission: AdmittedParts {
                frozen,
                definitions,
                principal,
                evidence,
                admissions,
            },
            types,
            request_id,
            deadline,
            pipeline: None,
            apply: None,
            written_guarded: std::collections::BTreeSet::new(),
        })
    }

    /// The apply's transaction.
    pub fn tx(&mut self) -> &mut TenantTx<'db> {
        &mut self.tx
    }

    /// The caller, read under the apply's locks.
    pub fn principal(&self) -> &Principal {
        &self.admission.principal
    }

    /// The config types.
    pub fn types(&self) -> &ConfigTypes {
        &self.types
    }

    /// The apply's deadline (`config.apply.deadline-seconds`).
    pub fn deadline(&self) -> tokio::time::Instant {
        self.deadline
    }

    /// The request id the writes carry.
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// The registry of system collections.
    pub fn registry(&self) -> &core_model::SystemCollectionRegistry {
        self.state.pipeline.registry()
    }

    /// The tenant write pipeline.
    pub fn pipeline(&self) -> &Pipeline {
        &self.state.pipeline
    }

    /// The caller as the request identified them.
    pub fn caller(&self) -> &Caller {
        &self.caller
    }

    /// The recomputed plan of `tree`, under the apply's locks (C14 (4)).
    ///
    /// # Errors
    /// As [`PlanSession::compute`].
    pub async fn compute(&mut self, tree: &PackageTree) -> Result<PackagePlan, ApiError> {
        compute_in(
            self.state,
            &mut self.tx,
            &self.admission.frozen,
            &self.types,
            &self.admission.principal,
            tree,
        )
        .await
    }

    /// Runs `planned`'s steps (C14 (6)), each as its type's writer and all carrying apply
    /// `apply_id`, then the convergence pass (spec p2/31 R37) and the package's provenance: the
    /// rows written or adopted stamped with their hash as they now stand, the rows the version
    /// lacks orphaned or forgotten, every row moved to the version, and `package_install`
    /// recorded (or, for an uninstall, deleted with every row left).
    ///
    /// # Errors
    /// The pipeline's refusals, `500 APPLY_NOT_CONVERGED`.
    pub async fn write(
        &mut self,
        planned: &PackagePlan,
        tree: &PackageTree,
        apply_id: Uuid,
    ) -> Result<Vec<PendingReceipt>, ApiError> {
        let PackagePlan {
            plan,
            snapshot,
            installed,
            ..
        } = planned;
        let plan = plan
            .as_ref()
            .map_err(|_| ApiError::internal(&"a refused plan reached the apply's writes"))?;
        let ids = snapshot.items.values().map(|item| (item.node.clone(), item.id));
        let apply = Arc::new(
            ApplyContext::new(
                apply_id,
                ids.collect::<std::collections::HashMap<_, _>>(),
                plan.cascades.clone(),
                plan.public.clone(),
            )
            .with_definitions(self.admission.definitions.clone())
            // Kn-dev spec p4/08 C13: the writes carry the package key, so a module's own apply
            // may create names in its namespace.
            .with_package(installed.key.clone())
            // Kn-dev spec p6/06 C15: the version's direct actions, which a package view may
            // invoke before the install row that records them is written.
            .with_direct_actions(tree.direct_actions.clone())
            .with_readable_routes(tree.readable_routes.clone()),
        );
        let actor = Actor::User {
            tenant_id: self.caller.tenant.id,
            user_id: self.caller.principal.user_id,
            via: None,
            credential: Default::default(),
        };
        let pipeline = self
            .state
            .pipeline
            .with_user_authorization(Some(self.admission.evidence.clone()))
            .with_apply(apply.clone());
        let user = Request::caller(
            &actor,
            &self.admission.admissions,
            self.request_id.as_deref(),
            self.caller.client.as_ref(),
        );
        let host = Request::platform(
            PlatformWriter::MODULE_HOST,
            self.request_id.as_deref(),
            self.caller.client.as_ref(),
        );
        let pending = run::writes_by(
            &pipeline,
            &mut Tx::Tenant(&mut self.tx),
            &user,
            Some((&host, &tree.host_types)),
            &self.types,
            plan,
            &apply,
        )
        .await
        .map_err(config_plan::write_error)?;
        let frozen = &self.admission.frozen;
        let catalog = fields::tenant_catalog(self.state.pipeline.registry(), &mut Tx::Tenant(&mut self.tx)).await?;
        run::converge(
            &mut Tx::Tenant(&mut self.tx),
            &self.types,
            &pipeline,
            frozen.as_ref(),
            &catalog,
            &plan.expected,
        )
        .await
        .map_err(|error| match error {
            RunError::Write(error) => config_plan::write_error(error),
            RunError::NotConverged(node) => not_converged(&node),
        })?;
        package_writes(self.state, &mut self.tx, &self.types, frozen, plan, installed, tree).await?;
        // Kn-dev spec p5/02 C3, p5/06: every written type the lockout guard reads.
        for step in &plan.steps {
            for kind in std::iter::once(&step.node.kind).chain(step.cascade.iter().map(|m| &m.kind)) {
                if core_metadata::auth_methods::guarded(kind) {
                    self.written_guarded.insert(kind.clone());
                }
            }
        }
        self.pipeline = Some(pipeline);
        self.apply = Some(apply);
        Ok(pending)
    }

    /// C14 (7): the security commit check (spec p2/31's last administrator) and the shared-table
    /// DDL the writes queued. Runs after every other write of the apply.
    ///
    /// # Errors
    /// The check's refusal, `503 SCHEMA_BUSY` on the shared-table lock.
    pub async fn finish(&mut self) -> Result<(), ApiError> {
        let pipeline = self.pipeline.clone().unwrap_or_else(|| {
            self.state
                .pipeline
                .with_user_authorization(Some(self.admission.evidence.clone()))
        });
        core_metadata::auth_methods::guard_in(&mut self.tx, self.written_guarded.iter().map(String::as_str))
            .await
            .map_err(config_plan::write_error)?;
        pipeline
            .check_security_commit(&mut self.tx)
            .await
            .map_err(config_plan::write_error)?;
        if let Some(apply) = &self.apply {
            let public = apply.take_public();
            let limit = self.admission.frozen.limit(PUBLIC_DDL_LOCK_TIMEOUT)?;
            let timeout = Duration::from_millis(u64::try_from(limit).unwrap_or(u64::MAX));
            core_storage::engine::apply_public(&mut self.tx, timeout, &public)
                .await
                .map_err(|error| match error {
                    core_storage::StorageError::Db(DbError::LockTimeout) => config_plan::schema_busy(),
                    other => ApiError::internal(&other),
                })?;
        }
        Ok(())
    }

    /// Commits the apply with its events through the outbox, and echoes them on this pod.
    ///
    /// # Errors
    /// The commit's; past the deadline, the deadline's.
    pub async fn commit(self, pending: Vec<PendingReceipt>) -> Result<(), ApiError> {
        let receipts = self
            .state
            .pipeline
            .emitter()
            .outbox()
            .commit(self.tx, pending)
            .await
            .map_err(|e| past_deadline(ApiError::internal(&e), self.deadline))?;
        self.state.echo(&receipts).await;
        Ok(())
    }

    /// Rolls the apply back: the tenant is as it was, DDL included.
    ///
    /// # Errors
    /// The rollback's.
    pub async fn rollback(self) -> Result<(), ApiError> {
        self.tx.rollback().await?;
        Ok(())
    }
}

/// Past its deadline a transaction refuses every statement (spec p2/31 R30): the answer is the
/// deadline's.
pub fn past_deadline(error: ApiError, deadline: tokio::time::Instant) -> ApiError {
    if tokio::time::Instant::now() >= deadline {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "APPLY_DEADLINE_EXCEEDED",
            "The apply ran past config.apply.deadline-seconds; nothing was changed",
        )
    } else {
        error
    }
}

fn not_converged(node: &NodeId) -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "APPLY_NOT_CONVERGED",
        format!("{node} did not converge; nothing was changed"),
    )
}

/// The engine's plan of `tree` in `tx` (C6): the package's items as a `merge` tree, decided by
/// the package key's provenance.
async fn compute_in(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    frozen: &Frozen,
    types: &ConfigTypes,
    principal: &Principal,
    tree: &PackageTree,
) -> Result<PackagePlan, ApiError> {
    check_packages(state, tx, frozen).await?;
    let snapshot = export::load(
        &mut Tx::Tenant(tx),
        types,
        state.pipeline.hooks(),
        frozen,
        frozen.bounds()?,
    )
    .await?;
    let access = access::load(tx, state.pipeline.registry(), principal).await?;
    let catalog = fields::tenant_catalog(state.pipeline.registry(), &mut Tx::Tenant(tx)).await?;
    let tenant = tx.tenant().as_uuid();
    let installs: Vec<(String, String, String)> = sqlx::query_as(INSTALLS).bind(tenant).fetch_all(tx.conn()).await?;
    let installed = installed(tx, types, tree, &installs).await?;
    let installs: Vec<Value> = installs
        .into_iter()
        .map(|(key, version, hash)| json!({"key": key, "version": version, "hash": hash}))
        .collect();
    let plan = match desired(tree, types, frozen, &snapshot) {
        Ok(desired) => {
            config_plan::check_visibility(&access, types, &snapshot, &desired, None)?;
            compute(&Inputs {
                tenant,
                types,
                catalog: &catalog,
                platform: frozen,
                snapshot: &snapshot,
                desired: &desired,
                packages: &Embedded(state.pipeline.registry()),
                installs,
                max_steps: frozen.limit(MAX_STEPS)?,
                bundle: Some(&installed),
                scope: None,
            })
        }
        Err(error) => Err(error),
    };
    Ok(PackagePlan {
        plan,
        snapshot,
        installed,
        access,
    })
}

/// The tree's items, hydrated and checked against their type schemas as an authored `merge`
/// tree (spec p2/31 R4, R5).
fn desired(
    tree: &PackageTree,
    types: &ConfigTypes,
    frozen: &Frozen,
    snapshot: &Snapshot,
) -> Result<Desired, PlanError> {
    let mut files = Vec::with_capacity(tree.items.len());
    for (node, item) in &tree.items {
        let path = path::item(&node.kind, &node.key).map_err(|e| PlanError::Payload(e.to_string()))?;
        let content = serde_json::to_string(item).map_err(|e| PlanError::Payload(e.to_string()))?;
        files.push(TreeFile { path, content });
    }
    let received = tree::receive(files)?;
    let mut desired = tree::hydrate(&received, "default", Some(Mode::Merge), types, frozen, snapshot)?;
    desired.mode = Mode::Merge;
    Ok(desired)
}

/// The package key's provenance and install (spec p2/36 R8), as a bundle's is read.
async fn installed(
    tx: &mut TenantTx<'_>,
    types: &ConfigTypes,
    tree: &PackageTree,
    installs: &[(String, String, String)],
) -> Result<Installed, ApiError> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(String, String, Uuid, String, Option<String>)> = sqlx::query_as(BUNDLE_PROVENANCE)
        .bind(tenant)
        .bind(&tree.key)
        .fetch_all(tx.conn())
        .await?;
    let mut provenance = BTreeMap::new();
    for (kind, natural, _, ownership, hash) in rows {
        if kind.starts_with(SEED_TYPE_PREFIX) {
            continue;
        }
        if types.collection(&kind).is_some()
            && let Some(ownership) = Ownership::parse(&ownership)
        {
            provenance.insert(NodeId::new(&kind, &natural), ProvenanceRow { ownership, hash });
        }
    }
    let install = installs
        .iter()
        .find(|(key, _, _)| *key == tree.key)
        .map(|(_, version, hash)| (version.clone(), hash.clone()));
    let manifest_json = json!({"formatVersion": 1, "name": tree.name, "version": tree.version, "title": tree.title});
    Ok(Installed {
        key: tree.key.clone(),
        bundle: Bundle {
            manifest_json,
            manifest: Manifest {
                format_version: 1,
                name: tree.name.clone(),
                version: tree.version.clone(),
                title: tree.title.clone(),
                description: None,
                requires: Requires::default(),
            },
            seed: Vec::new(),
            digest: tree.hash.clone(),
        },
        install,
        provenance,
        seed: SeedPlan::default(),
        keep: tree.keep.clone(),
        host_types: tree.host_types.clone(),
        grants_follow: true,
    })
}

/// The package's provenance after its steps (spec p2/36 R7, R8, R9; C16, C24, C29).
async fn package_writes(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    types: &ConfigTypes,
    frozen: &Frozen,
    plan: &Plan,
    installed: &Installed,
    tree: &PackageTree,
) -> Result<(), ApiError> {
    let Some(writes) = &plan.bundle else {
        return Ok(());
    };
    let key = installed.key.as_str();
    let mut ctx = Tx::Tenant(tx);
    if !writes.stamps.is_empty() {
        let now = export::load(&mut ctx, types, state.pipeline.hooks(), frozen, frozen.bounds()?).await?;
        for (node, ownership) in &writes.stamps {
            let (Some(item), Some(collection)) = (now.items.get(node), types.collection(&node.kind)) else {
                return Err(not_converged(node));
            };
            let hash = core_metadata::provenance::content_hash(collection, &item.record);
            core_metadata::provenance::stamp(
                &mut ctx,
                key,
                &tree.version,
                &node.kind,
                &node.key,
                item.id,
                *ownership,
                Some(&hash),
            )
            .await
            .map_err(config_plan::write_error)?;
        }
    }
    for node in writes.orphans.iter().chain(&writes.stale) {
        core_metadata::provenance::drop_package_row(&mut ctx, key, &node.kind, &node.key)
            .await
            .map_err(config_plan::write_error)?;
    }
    if tree.uninstall {
        core_metadata::provenance::drop_install(&mut ctx, key)
            .await
            .map_err(config_plan::write_error)?;
        return Ok(());
    }
    core_metadata::provenance::move_version(&mut ctx, key, &tree.version)
        .await
        .map_err(config_plan::write_error)?;
    if writes.install {
        core_metadata::provenance::record_install(&mut ctx, key, &tree.version, &tree.hash)
            .await
            .map_err(config_plan::write_error)?;
    }
    Ok(())
}

/// Whether a tree's items touch the administrator footprint (spec p2/31 R30), so the apply takes
/// the administrator lock.
pub fn touches_administrators(items: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    items
        .into_iter()
        .any(|kind| store::administrator_footprint(kind.as_ref()))
}
