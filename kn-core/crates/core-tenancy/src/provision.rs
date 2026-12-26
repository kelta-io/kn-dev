//! Provisioning (spec p1/06 → Tenant lifecycle contract, Create): one `PlatformTx` labelled
//! `tenant-provision` writes the tenant row, installs the core package and creates the first
//! admin user; the caller commits it with the returned events. Any error leaves nothing: there is
//! no `PROVISIONING` tenant to repair (C1).
//!
//! The platform tenant API (`POST /api/admin/tenants`) and slice p1/09a's bootstrap both call
//! [`Provisioner::provision`]; the bootstrap passes its values from its own config (rule 0).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_metadata::audit;
use core_metadata::hooks::{EffectHook, HookContext};
use core_metadata::loader::Loader;
use core_metadata::messages::render;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, Pipeline, Request, WriteError};
use core_model::kernel::{PROFILES, USERS};
use futures::future::BoxFuture;
use kn_db::{DbError, PlatformTx, TenantId};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::TENANTS;

/// The label of the provisioning transaction.
pub const PROVISION_TX: &str = "tenant-provision";

/// The error code of a create on a pod whose core package is not the installed one (C21).
pub const PACKAGE_NOT_CURRENT: &str = "PACKAGE_NOT_CURRENT";

/// The setting that names the first admin's profile (C8).
pub const ADMIN_PROFILE_KEY: &str = "tenancy.admin-profile";

/// The setting that adds reserved slugs (C6).
pub const RESERVED_SLUGS_KEY: &str = "tenancy.reserved-slugs";

/// The field error code of a reserved slug.
pub const RESERVED: &str = "reserved";

/// The slug separator only a sandbox's slug holds (kn-dev spec p6/03 C20).
pub const SANDBOX_SEPARATOR: &str = "--";

/// The constraint that keeps slugs unique (`0001_tenant.sql`).
const SLUG_UNIQUE: &str = "tenant_slug_key";

/// Every top-level path segment the edge serves (C6, Q7). Slice p1/10 implements it from its
/// router and route registry; until then core's own routes give it. Never a hand-kept list.
pub trait ReservedSegments: Send + Sync + 'static {
    /// The segments, lower-cased.
    fn segments(&self) -> BTreeSet<String>;
}

/// A tenant to create: the request's allow-list (finding 16). Everything else is set here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTenant {
    /// The slug as sent; trimmed and lower-cased here (R1).
    pub slug: String,
    /// The display name.
    pub name: String,
    /// The tier code; `tenancy.default-tier` when absent (spec p1/04 Q28).
    pub edition: Option<String>,
    /// The first admin's email (R12, R13).
    pub admin_email: String,
    /// The first admin's given name.
    pub admin_first_name: Option<String>,
    /// The first admin's family name.
    pub admin_last_name: Option<String>,
}

/// A created tenant, not committed yet.
#[derive(Debug)]
pub struct ProvisionedTenant {
    /// The tenant record as stored.
    pub tenant: Record,
    /// The first admin user.
    pub admin_user_id: Uuid,
    /// The events to commit with the transaction (`Outbox::commit_platform`).
    pub pending: Vec<PendingReceipt>,
}

/// The converter's isolated target tenant, without an invented first admin.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug)]
pub struct ProvisionedImportTenant {
    /// The new tenant record. Its status is always PROVISIONING.
    pub tenant: Record,
    /// The events to commit with the journal reservation and provisioning transaction.
    pub pending: Vec<PendingReceipt>,
}

struct CreatedTenant {
    tenant: Record,
    admin_user_id: Option<Uuid>,
    pending: Vec<PendingReceipt>,
}

impl CreatedTenant {
    fn with_admin(self) -> Result<ProvisionedTenant, ProvisionError> {
        let admin_user_id = self
            .admin_user_id
            .ok_or_else(|| WriteError::Internal("provisioned tenant has no first admin".into()))?;
        Ok(ProvisionedTenant {
            tenant: self.tenant,
            admin_user_id,
            pending: self.pending,
        })
    }
}

/// Why a tenant was not created. The transaction must be rolled back.
#[derive(Debug, thiserror::Error)]
pub enum ProvisionError {
    /// `503` [`PACKAGE_NOT_CURRENT`] (retryable): this pod's embedded core package is not the
    /// installed one (C21).
    #[error("This server's core package is not current; retry the request")]
    PackageNotCurrent,
    /// The setting `tenancy.admin-profile` names a profile the new tenant does not have: a
    /// configuration error, `500` (Q8).
    #[error("{ADMIN_PROFILE_KEY} names {0}, which the core package did not install")]
    AdminProfileMissing(String),
    /// A write failed: its own status (`400` for a refused value).
    #[error(transparent)]
    Write(#[from] WriteError),
    /// The database failed: `500`.
    #[error("database: {0}")]
    Db(#[from] DbError),
}

impl From<sqlx::Error> for ProvisionError {
    fn from(error: sqlx::Error) -> Self {
        Self::Write(WriteError::Database(error))
    }
}

impl ProvisionError {
    /// The HTTP status.
    pub fn status(&self) -> u16 {
        match self {
            Self::PackageNotCurrent => 503,
            Self::Write(e) => e.status(),
            Self::AdminProfileMissing(_) | Self::Db(_) => 500,
        }
    }
}

/// The slug as stored: trimmed and lower-cased (R1).
pub fn normalize_slug(slug: &str) -> String {
    slug.trim().to_lowercase()
}

/// Creates tenants.
#[derive(Clone)]
pub struct Provisioner {
    pipeline: Pipeline,
    loader: Loader,
    settings: Settings,
    reserved: Arc<dyn ReservedSegments>,
}

impl std::fmt::Debug for Provisioner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provisioner").finish_non_exhaustive()
    }
}

impl Provisioner {
    /// A provisioner writing through `pipeline` (with core's hooks), installing with `loader`,
    /// reading `settings` and refusing `reserved` segments.
    pub fn new(pipeline: Pipeline, loader: Loader, settings: Settings, reserved: Arc<dyn ReservedSegments>) -> Self {
        Self {
            pipeline,
            loader,
            settings,
            reserved,
        }
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn migration_settings(&self) -> &Settings {
        &self.settings
    }

    /// Every slug no new tenant may take: the edge's segments, then `tenancy.reserved-slugs`,
    /// which only adds (C6).
    pub fn reserved_slugs(&self) -> BTreeSet<String> {
        let mut reserved = self.reserved.segments();
        let added: Vec<String> = self.settings.platform().get(RESERVED_SLUGS_KEY).unwrap_or_default();
        reserved.extend(added.iter().map(|s| normalize_slug(s)));
        reserved
    }

    /// Steps 1 to 5 of the create, in `tx` (a `PlatformTx` labelled [`PROVISION_TX`]): the
    /// package check, the tenant row, the core package, the first admin and their events. The
    /// caller commits `tx` with [`ProvisionedTenant::pending`]; on an error it rolls back.
    pub async fn provision(
        &self,
        tx: &mut PlatformTx<'_>,
        actor: &Actor,
        correlation_id: Option<&str>,
        new: NewTenant,
    ) -> Result<ProvisionedTenant, ProvisionError> {
        self.provision_from(tx, actor, correlation_id, None, new).await
    }

    /// [`Provisioner::provision`] for a request: `client` joins the `tenant.created` audit event.
    /// A slug holding `--` is a sandbox's (kn-dev spec p6/03 C20): `400 reserved`.
    pub async fn provision_from(
        &self,
        tx: &mut PlatformTx<'_>,
        actor: &Actor,
        correlation_id: Option<&str>,
        client: Option<&kn_audit::Client>,
        new: NewTenant,
    ) -> Result<ProvisionedTenant, ProvisionError> {
        if normalize_slug(&new.slug).contains(SANDBOX_SEPARATOR) {
            return Err(WriteError::field(FieldError::new(
                "slug",
                RESERVED,
                format!("A slug holding {SANDBOX_SEPARATOR} is a sandbox's"),
            ))
            .into());
        }
        let request = Request::platform_admin(actor, correlation_id, client);
        let spec = Spec {
            id: TenantId::generate(),
            slug: new.slug,
            name: new.name,
            edition: new.edition,
            parent: None,
            status: kn_service::TenantStatus::Active,
            admin: Some(AdminSpec {
                email: new.admin_email,
                first_name: new.admin_first_name,
                last_name: new.admin_last_name,
            }),
            inherited: Vec::new(),
        };
        self.create(tx, &request, actor, correlation_id, client, spec)
            .await?
            .with_admin()
    }

    /// The Phase 7 synthetic rehearsal's provisioning path. It reuses the normal package,
    /// tenant-row and root-node pipeline, but never creates an ACTIVE tenant or invents an admin.
    /// The mapped tenant id is supplied by the run's immutable identity map. This method is
    /// unavailable in ordinary production service builds until the import contract is complete.
    #[cfg(any(test, feature = "testing"))]
    pub async fn provision_import(
        &self,
        tx: &mut PlatformTx<'_>,
        id: TenantId,
        slug: String,
        name: String,
        edition: Option<String>,
    ) -> Result<ProvisionedImportTenant, ProvisionError> {
        if id.as_uuid().get_version_num() != 7 || normalize_slug(&slug).contains(SANDBOX_SEPARATOR) {
            return Err(WriteError::Internal("invalid migration identity or tenant slug".into()).into());
        }
        let actor = Actor::Platform(core_metadata::PlatformWriter::CONVERTER);
        let request = Request::platform(core_metadata::PlatformWriter::CONVERTER, None, None);
        let spec = Spec {
            id,
            slug,
            name,
            edition,
            parent: None,
            status: kn_service::TenantStatus::Provisioning,
            admin: None,
            inherited: Vec::new(),
        };
        let created = self.create(tx, &request, &actor, None, None, spec).await?;
        Ok(ProvisionedImportTenant {
            tenant: created.tenant,
            pending: created.pending,
        })
    }

    /// A sandbox's provisioning (kn-dev spec p6/03 → Create, step 2), in `tx` (a `PlatformTx`
    /// labelled [`crate::sandboxes::SANDBOX_PROVISION_TX`]): spec p1/06's steps 1–5 with the
    /// request's values, as `Actor::Platform(SANDBOX_PROVISION)`, plus the inherited values as
    /// the sandbox's tenant-scope values (C4). `None` when the sandbox tenant exists already with
    /// this parent: a resumed run's step is done. Only a [`crate::sandboxes::SandboxRequest`],
    /// read from a committed `PROVISIONING` row holding the run's token, reaches it.
    pub async fn provision_sandbox(
        &self,
        tx: &mut PlatformTx<'_>,
        request: &crate::sandboxes::SandboxRequest,
    ) -> Result<Option<ProvisionedTenant>, ProvisionError> {
        let existing: Option<Option<Uuid>> = sqlx::query_scalar("SELECT parent_tenant_id FROM tenant WHERE id = $1")
            .bind(request.sandbox().as_uuid())
            .fetch_optional(tx.conn())
            .await?;
        match existing {
            Some(parent) if parent == Some(request.parent().as_uuid()) => return Ok(None),
            // An id is UUIDv7 made at the create: another tenant holding it is a broken row.
            Some(_) => return Err(WriteError::Internal("the sandbox id names another tenant".into()).into()),
            None => {}
        }
        let actor = Actor::Platform(core_metadata::actor::PlatformWriter::SANDBOX_PROVISION);
        let write = Request::platform(core_metadata::actor::PlatformWriter::SANDBOX_PROVISION, None, None);
        let spec = Spec {
            id: request.sandbox(),
            slug: request.slug().to_owned(),
            name: request.name().to_owned(),
            edition: Some(request.edition().to_owned()),
            parent: Some(request.parent()),
            status: kn_service::TenantStatus::Active,
            admin: Some(AdminSpec {
                email: request.admin_email().to_owned(),
                first_name: request.admin_first_name().map(str::to_owned),
                last_name: request.admin_last_name().map(str::to_owned),
            }),
            inherited: request.inherited().to_vec(),
        };
        self.create(tx, &write, &actor, None, None, spec)
            .await?
            .with_admin()
            .map(Some)
    }

    /// Steps 1 to 5 of a create of `spec`, written with `request`.
    async fn create(
        &self,
        tx: &mut PlatformTx<'_>,
        request: &Request<'_>,
        actor: &Actor,
        correlation_id: Option<&str>,
        client: Option<&kn_audit::Client>,
        spec: Spec,
    ) -> Result<CreatedTenant, ProvisionError> {
        let new = spec;
        // A new tenant's package writes UI inputs: this fence precedes the metadata guard the
        // tenant write takes. No export sees the tenant until this commits, so no export guard.
        tx.ui_input_shared().await.map_err(WriteError::from)?;
        let registry = self.pipeline.registry();
        let package = registry.package();
        // 1. (C21)
        let installed: Option<String> =
            sqlx::query_scalar("SELECT package_hash FROM package_state WHERE package_key = $1")
                .bind(package.key())
                .fetch_optional(tx.conn())
                .await?;
        if installed.as_deref() != Some(package.hash.as_str()) {
            return Err(ProvisionError::PackageNotCurrent);
        }
        // 2. (R1, R2, C6, C7)
        let slug = normalize_slug(&new.slug);
        if self.reserved_slugs().contains(&slug) {
            return Err(WriteError::field(FieldError::new(
                "slug",
                RESERVED,
                format!("The slug {slug} is reserved"),
            ))
            .into());
        }
        let id = new.id;
        let collection = |name: &str| {
            registry
                .get(name)
                .ok_or_else(|| WriteError::Internal(format!("the kernel has no {name}")))
        };
        let mut tenant = Record::new();
        tenant.insert("slug".into(), json!(slug));
        tenant.insert("name".into(), json!(new.name));
        if let Some(edition) = &new.edition {
            tenant.insert("edition".into(), json!(edition));
        }
        tenant.insert("status".into(), json!(new.status.as_str()));
        // 3. The package installs as an effect of the tenant's own create, so its definitions
        // exist when the tenant row's first version is written.
        let install = InstallPackage { loader: &self.loader };
        let written = self
            .pipeline
            .create_with(
                &mut Tx::PlatformFor(tx, id),
                request,
                collection(TENANTS)?,
                tenant,
                Default::default(),
                &[&install],
            )
            .await
            .map_err(|e| match e.unique_violation() {
                // A concurrent create took the slug after the check (finding 16).
                Some(SLUG_UNIQUE) => WriteError::field(FieldError::new("slug", "unique", render("unique", &[]))),
                _ => e,
            })?;
        // A sandbox's parent (kn-dev spec p6/03 R2): `tenants` is self-scoped, so the record
        // pipeline cannot see another tenant's row from this tenant's write; the parent's
        // existence was checked when its row was read, and only this writer sets the column.
        if let Some(parent) = new.parent {
            sqlx::query("UPDATE tenant SET parent_tenant_id = $2 WHERE id = $1")
                .bind(id.as_uuid())
                .bind(parent.as_uuid())
                .execute(tx.conn())
                .await
                .map_err(|e| WriteError::Internal(format!("the sandbox's parent: {e}")))?;
        }
        let mut pending = written.pending;
        // Kn-dev spec p9/01 R7: the tenant's root org node, once the package brought the `root`
        // type. A sandbox gets its own root; nodes are data, so no copy brings the parent's.
        let queue = self
            .pipeline
            .emitter()
            .audit()
            .ok_or_else(|| WriteError::Internal("provisioning needs the audit queue".into()))?;
        let root_audit = core_org_tree::RootAudit {
            queue,
            actor,
            correlation_id,
            client,
        };
        pending.push(core_org_tree::create_root(tx, id, &new.name, root_audit).await?);
        // 4. Normal provisioning creates a first admin. An import instead supplies its users
        // from the approved identity map and remains PROVISIONING and unroutable.
        let admin_user_id = if let Some(admin_spec) = new.admin {
            let profile_name: String = self
                .settings
                .platform()
                .get(ADMIN_PROFILE_KEY)
                .map_err(|e| WriteError::Internal(format!("{ADMIN_PROFILE_KEY}: {e}")))?;
            let profiles = store::find_by(
                &mut Tx::PlatformFor(tx, id),
                collection(PROFILES)?,
                "name",
                &json!(profile_name),
            )
            .await?;
            let Some(profile_id) = profiles.first().and_then(|p| p.get("id")).cloned() else {
                tracing::error!(setting = ADMIN_PROFILE_KEY, profile = %profile_name, "no such profile after the install");
                return Err(ProvisionError::AdminProfileMissing(profile_name));
            };
            let mut admin = Record::new();
            admin.insert("email".into(), json!(admin_spec.email));
            admin.insert(
                "firstName".into(),
                admin_spec.first_name.map_or(Value::Null, Value::String),
            );
            admin.insert(
                "lastName".into(),
                admin_spec.last_name.map_or(Value::Null, Value::String),
            );
            admin.insert("profileId".into(), profile_id);
            admin.insert("userType".into(), json!("INTERNAL"));
            admin.insert("status".into(), json!("ACTIVE"));
            let user = self
                .pipeline
                .create(&mut Tx::PlatformFor(tx, id), request, collection(USERS)?, admin)
                .await?;
            let admin_user_id = user
                .record
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| WriteError::Internal("a created user without an id".into()))?;
            pending.extend(user.pending);
            Some(admin_user_id)
        } else {
            None
        };
        // Kn-dev spec p6/03 C4: a sandbox's inherited limits, as its own tenant-scope values.
        for (key, value) in &new.inherited {
            let mut row = Record::new();
            row.insert("scope".into(), json!("tenant"));
            row.insert("key".into(), json!(key));
            row.insert("value".into(), value.clone());
            let written = self
                .pipeline
                .create(&mut Tx::PlatformFor(tx, id), request, collection(SETTING_VALUES)?, row)
                .await?;
            pending.extend(written.pending);
        }
        // Spec p2/11: the platform log's event, in this transaction, so a refused enqueue fails
        // the provisioning.
        let queue = self
            .pipeline
            .emitter()
            .audit()
            .ok_or_else(|| WriteError::Internal("provisioning needs the audit queue".into()))?;
        let event = audit::platform_builder("tenant.created", actor, correlation_id, client)
            .target(Some(kn_audit::Target::new(
                "tenant",
                id.as_uuid().to_string(),
                Some(slug.clone()),
            )))
            .details(&kn_audit::details::TenantCreated {
                parent_tenant_id: new.parent.map(|parent| parent.as_uuid()),
            })
            .build_platform()
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        pending.push(
            kn_audit::enqueue_platform(queue, tx, event)
                .await
                .map_err(audit::refused)?,
        );
        // C26: one security line per platform action, with the actor.
        tracing::info!(
            target: "security",
            action = "tenant.create",
            tenant_id = %id,
            slug = %slug,
            actor = ?actor,
            admin_user_id = ?admin_user_id,
            "tenant provisioned"
        );
        Ok(CreatedTenant {
            tenant: written.record,
            admin_user_id,
            pending,
        })
    }
}

/// What a create writes: a platform admin's request, or a sandbox's.
struct Spec {
    id: TenantId,
    slug: String,
    name: String,
    edition: Option<String>,
    parent: Option<TenantId>,
    status: kn_service::TenantStatus,
    admin: Option<AdminSpec>,
    inherited: Vec<(String, Value)>,
}

struct AdminSpec {
    email: String,
    first_name: Option<String>,
    last_name: Option<String>,
}

/// The setting values collection.
const SETTING_VALUES: &str = "setting-values";

/// Step 3 of the create: installs the core package into the tenant being created.
struct InstallPackage<'l> {
    loader: &'l Loader,
}

impl EffectHook for InstallPackage<'_> {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _previous: Option<&'a Record>,
        _stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let Tx::PlatformFor(tx, tenant) = tx else {
                return Err(WriteError::Internal("provisioning needs a platform transaction".into()));
            };
            let tenant = *tenant;
            self.loader.install(tx, tenant, &mut Vec::new()).await
        })
    }
}
