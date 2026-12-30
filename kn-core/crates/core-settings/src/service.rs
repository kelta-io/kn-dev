//! The settings write paths (spec p1/04 → Value contract, write check 7; C9):
//!
//! - **Tenant and profile values** go through slice 03's write pipeline on `setting-values` in the
//!   caller's `TenantTx`: the row, its version and its `ConfigChanged` commit together.
//! - **User values** are personal rows (spec p2/22 P1–P8, p2/23 C4): the owner's pipeline, no
//!   version and no event, and nothing caches them.
//! - **Platform and tier values** are `setting_platform_value` rows written in one `PlatformTx`
//!   with one platform `ConfigChanged` on `kn.config.setting-platform-values.changed` and no
//!   version (Q24, Q25).
//!
//! After the commit, each receipt is echoed to this process's config handlers, so the next read
//! here sees the write (R9); other processes get it from `KN_CONFIG`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_events::{ConfigChange, ConfigChanged, ConfigDispatcher, emit_platform_config_changed};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Admissions, FieldError, Pipeline, Request, WriteError};
use kn_db::{Db, ExportGuardMode, TenantScope, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{EventScope, OutboxReceipt, PendingReceipt};
use kn_settings::{Definition, SETTING_PLATFORM_VALUES, SETTING_VALUES, Scope, Settings, Tier, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::hooks::{NODE_FIELD, PROFILE_FIELD};

/// The label of the platform read of the node-admin marks (kn-dev spec p9/07 R28).
const NODE_ADMIN_TX: &str = "settings.node-admin-keys";
use crate::schema::Violation;
use crate::value::{self, Limits};

/// The `profiles` collection.
const PROFILES: &str = "profiles";

/// The label of the platform/tier write transaction.
pub const WRITE_TX: &str = "settings.write";

/// The label of the transaction that reads stored platform and tier values (spec p2/40 →
/// Settings: the `setting-values` resource API).
pub const READ_TX: &str = "settings.read-values";

/// One stored value, as the `setting-values` resource API serves it (spec p2/40 → Settings):
/// a tenant or profile value is a `setting-values` record, a platform or tier value a
/// `setting_platform_value` row; both ids are UUIDv7, so one id names one value.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredValue {
    /// The record or row id.
    pub id: Uuid,
    /// The setting key.
    pub key: String,
    /// `tenant`, `profile`, `tier`, `platform`, or `user` on the caller's own value.
    pub scope: Scope,
    /// The tier's code, exactly when `scope` is `tier`.
    pub tier: Option<String>,
    /// The profile, exactly when `scope` is `profile`.
    pub profile: Option<Uuid>,
    /// The org node, exactly when `scope` is `org-node` (kn-dev spec p9/08 R3).
    pub org_node: Option<Uuid>,
    /// The stored value; JSON `null` is a value.
    pub value: Value,
    /// When it was first stored (RFC 3339).
    pub created_at: Option<String>,
    /// When it last changed (RFC 3339).
    pub updated_at: Option<String>,
}

impl StoredValue {
    /// Where a write of this value goes, for the caller's `tenant`.
    pub fn target(&self, tenant: &TenantScope) -> Target {
        match (self.scope, &self.tier, self.profile, self.org_node) {
            (Scope::Tier, Some(code), ..) => Target::Tier(code.clone()),
            (Scope::Platform, ..) => Target::Platform,
            (Scope::Profile, _, Some(profile), _) => Target::Profile(tenant.clone(), profile),
            (Scope::OrgNode, _, _, Some(node)) => Target::OrgNode(tenant.clone(), node),
            _ => Target::Tenant(tenant.clone()),
        }
    }
}

/// Where a value is written.
#[derive(Clone, Debug)]
pub enum Target {
    /// The tenant of the scope.
    Tenant(TenantScope),
    /// A profile of the tenant of the scope.
    Profile(TenantScope, Uuid),
    /// An org node of the tenant of the scope, never its root (kn-dev spec p9/08 R2, R3).
    OrgNode(TenantScope, Uuid),
    /// The tier with this code (any case; upper-cased before the lookup).
    Tier(String),
    /// The platform.
    Platform,
}

impl Target {
    /// The scope it writes.
    pub fn scope(&self) -> Scope {
        match self {
            Target::Tenant(_) => Scope::Tenant,
            Target::Profile(..) => Scope::Profile,
            Target::OrgNode(..) => Scope::OrgNode,
            Target::Tier(_) => Scope::Tier,
            Target::Platform => Scope::Platform,
        }
    }

    /// The tenant and the holder of a value in the tenant table; `None` for a tier or platform
    /// value.
    pub fn holder(&self) -> Option<(&TenantScope, Holder)> {
        match self {
            Target::Tenant(scope) => Some((scope, Holder::Tenant)),
            Target::Profile(scope, profile) => Some((scope, Holder::Profile(*profile))),
            Target::OrgNode(scope, node) => Some((scope, Holder::OrgNode(*node))),
            Target::Tier(_) | Target::Platform => None,
        }
    }
}

/// Who holds a value of the tenant table `setting_value` (besides a user's own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    /// The tenant (and its root node, kn-dev spec p9/08 R2).
    Tenant,
    /// A profile.
    Profile(Uuid),
    /// An org node below the root (kn-dev spec p9/08).
    OrgNode(Uuid),
}

impl Holder {
    /// Its scope.
    pub fn scope(self) -> Scope {
        match self {
            Holder::Tenant => Scope::Tenant,
            Holder::Profile(_) => Scope::Profile,
            Holder::OrgNode(_) => Scope::OrgNode,
        }
    }

    fn profile(self) -> Option<Uuid> {
        match self {
            Holder::Profile(id) => Some(id),
            _ => None,
        }
    }

    fn org_node(self) -> Option<Uuid> {
        match self {
            Holder::OrgNode(id) => Some(id),
            _ => None,
        }
    }
}

/// Why a write or read was refused.
#[derive(Debug, thiserror::Error)]
pub enum SettingsFailure {
    /// No such key (or one the caller may not see).
    #[error("setting {0} does not exist")]
    NotFound(String),
    /// The definition does not allow the scope.
    #[error("setting {key} cannot hold a value at scope {scope}")]
    ScopeNotAllowed {
        /// The key.
        key: String,
        /// The scope name.
        scope: &'static str,
    },
    /// The tier code names no tier.
    #[error("{code} names no tier")]
    UnknownTier {
        /// The key.
        key: String,
        /// The code as given.
        code: String,
    },
    /// The id names no org node of the tenant (kn-dev spec p9/08 R3, R22).
    #[error("{id} names no org node")]
    UnknownOrgNode {
        /// The key.
        key: String,
        /// The id as given.
        id: Uuid,
    },
    /// The root's values are the tenant values (kn-dev spec p9/08 R2).
    #[error("the root's values are the tenant values")]
    OrgNodeIsRoot {
        /// The key.
        key: String,
    },
    /// The id names no profile of the tenant (write check 5).
    #[error("{id} names no profile")]
    UnknownProfile {
        /// The key.
        key: String,
        /// The id as given.
        id: Uuid,
    },
    /// The caller already holds a value of the key: `PATCH` it.
    #[error("{key} already has a value")]
    Stored {
        /// The key.
        key: String,
        /// The stored value.
        id: Uuid,
    },
    /// The value fails its checks: every failing keyword.
    #[error("the value of {key} is invalid")]
    Invalid {
        /// The key.
        key: String,
        /// The failures.
        violations: Vec<Violation>,
    },
    /// The write pipeline refused it with field errors (a validator hook).
    #[error("the write was refused")]
    Refused(Vec<FieldError>),
    /// The write pipeline's access stage refused the writer (`403`; spec p1/08 C34: the
    /// `setting-values` collection's `writePermission`).
    #[error("{0}")]
    Forbidden(String),
    /// The access stage refused with its own code (`403`; spec p2/31 R49).
    #[error("{detail}")]
    Denied {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
    },
    /// A `409` with its own code (kn-dev spec p9/12 R26: `ORG_NODE_OFFBOARDING`, a value at a
    /// frozen node).
    #[error("{detail}")]
    Conflict {
        /// The error code.
        code: &'static str,
        /// The detail.
        detail: String,
    },
    /// The settings are not loaded, or the database failed.
    #[error("{0}")]
    Unavailable(String),
}

impl From<WriteError> for SettingsFailure {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Validation(errors) => SettingsFailure::Refused(errors),
            WriteError::Forbidden(detail) => SettingsFailure::Forbidden(detail),
            WriteError::NotFound => SettingsFailure::NotFound(String::new()),
            WriteError::Refused { code, detail } => SettingsFailure::Denied { code, detail },
            WriteError::Conflict { code, detail, .. } => SettingsFailure::Conflict { code, detail },
            WriteError::ConflictAt(conflict) => SettingsFailure::Conflict {
                code: conflict.code,
                detail: conflict.detail,
            },
            other => SettingsFailure::Unavailable(other.to_string()),
        }
    }
}

impl From<kn_db::DbError> for SettingsFailure {
    fn from(error: kn_db::DbError) -> Self {
        match error {
            kn_db::DbError::OrgNodeOffboarding { .. } | kn_db::DbError::Database(_) => WriteError::from(error).into(),
            other => SettingsFailure::Unavailable(other.to_string()),
        }
    }
}

impl From<sqlx::Error> for SettingsFailure {
    fn from(error: sqlx::Error) -> Self {
        match WriteError::from(error) {
            WriteError::Database(error) => SettingsFailure::Unavailable(error.to_string()),
            other => other.into(),
        }
    }
}

/// The definition of `key` in `view`, or [`SettingsFailure::NotFound`].
pub fn definition<'v>(view: &'v View, key: &str) -> Result<&'v Definition, SettingsFailure> {
    view.definition(key)
        .ok_or_else(|| SettingsFailure::NotFound(key.to_owned()))
}

/// Write check 3: `scope` is in the definition's `allowedScopes`.
pub fn scope_allowed(definition: &Definition, scope: Scope) -> Result<(), SettingsFailure> {
    if definition.allows(scope) {
        Ok(())
    } else {
        Err(SettingsFailure::ScopeNotAllowed {
            key: definition.key.clone(),
            scope: scope.as_str(),
        })
    }
}

/// Write check 6 for `value` of `definition` at `scope`, read against `view`.
pub fn value_ok(definition: &Definition, value: &Value, scope: Scope, view: &View) -> Result<(), SettingsFailure> {
    let mut violations = value::check(definition, value, scope, view, Limits::of(view));
    violations.extend(crate::hooks::report_time_check(view, &definition.key, value));
    if violations.is_empty() {
        Ok(())
    } else {
        Err(SettingsFailure::Invalid {
            key: definition.key.clone(),
            violations,
        })
    }
}

/// The `credentialTypes` of a definition whose value names a platform credential (spec p3/05
/// C12: `x-kn-ref` of type `platform-credentials`; empty: any type), else `None`.
pub fn platform_credential_types(schema: &Value) -> Option<Vec<String>> {
    let reference = schema.get("x-kn-ref")?;
    if reference.get("type").and_then(Value::as_str) != Some(crate::definitions::PLATFORM_CREDENTIALS) {
        return None;
    }
    Some(
        reference
            .get("credentialTypes")
            .and_then(Value::as_array)
            .map(|types| types.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
    )
}

/// The reference type of a tenant's credentials (spec p3/05; spec p3/15 C1).
pub const TENANT_CREDENTIALS: &str = "credentials";

/// The `credentialTypes` of a definition whose value names one of the tenant's credentials (spec
/// p3/15 C1: `x-kn-ref` of type `credentials`; empty: any type), else `None`.
pub fn tenant_credential_types(schema: &Value) -> Option<Vec<String>> {
    let reference = schema.get("x-kn-ref")?;
    if reference.get("type").and_then(Value::as_str) != Some(TENANT_CREDENTIALS) {
        return None;
    }
    Some(
        reference
            .get("credentialTypes")
            .and_then(Value::as_array)
            .map(|types| types.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
    )
}

/// G1 of a tenant value that names a tenant credential (spec p3/15 C1): the credential exists in
/// the write's tenant and has one of `types`, read `FOR SHARE` in the write's `TenantTx` so a
/// concurrent delete waits for this write (and then sees the value: `409 IN_USE`). The value
/// validator runs it, so every path that writes a tenant value does.
pub(crate) async fn check_tenant_credential(
    tx: &mut TenantTx<'_>,
    name: &str,
    types: &[String],
) -> Result<(), SettingsFailure> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT credential_type FROM credential WHERE tenant_id = $1 AND name = $2 FOR SHARE")
            .bind(tx.tenant().as_uuid())
            .bind(name)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| SettingsFailure::Unavailable(e.to_string()))?;
    reference_verdict(found, types, "credential")
}

/// The `reference` field error of a credential that is missing or of another type.
fn reference_verdict(found: Option<String>, types: &[String], what: &str) -> Result<(), SettingsFailure> {
    let accepted = || {
        if types.is_empty() {
            "any type".to_owned()
        } else {
            types.join(", ")
        }
    };
    match found {
        Some(kind) if types.is_empty() || types.contains(&kind) => Ok(()),
        Some(_) => Err(SettingsFailure::Refused(vec![FieldError::new(
            "value",
            "reference",
            format!("The {what} is of another type; accepted: {}", accepted()),
        )])),
        None => Err(SettingsFailure::Refused(vec![FieldError::new(
            "value",
            "reference",
            format!("No {what} has this name; accepted types: {}", accepted()),
        )])),
    }
}

/// G1 of a platform value that names a platform credential (spec p3/05 C12): the credential
/// exists and has one of `types`, read `FOR SHARE` so a concurrent delete waits for this write
/// (and then sees the value: `409 IN_USE`).
async fn check_platform_credential(
    tx: &mut kn_db::PlatformTx<'_>,
    name: &str,
    types: &[String],
) -> Result<(), SettingsFailure> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT credential_type FROM platform_credential WHERE name = $1 FOR SHARE")
            .bind(name)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| SettingsFailure::Unavailable(e.to_string()))?;
    reference_verdict(found, types, "platform credential")
}

/// The settings service of core: reads through [`Settings`], writes as the module docs say.
#[derive(Clone)]
pub struct SettingsService {
    inner: Arc<Inner>,
}

struct Inner {
    db: Db,
    settings: Settings,
    pipeline: Pipeline,
    dispatcher: ConfigDispatcher,
}

impl std::fmt::Debug for SettingsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsService").finish_non_exhaustive()
    }
}

impl SettingsService {
    /// Writes on `db` through `pipeline` (tenant values), echoing to `dispatcher`.
    pub fn new(db: Db, settings: Settings, pipeline: Pipeline, dispatcher: ConfigDispatcher) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                settings,
                pipeline,
                dispatcher,
            }),
        }
    }

    /// A request-local service/pipeline clone. Global service state never retains a caller's
    /// evidence; nested writes use the same verified immutable identity.
    pub fn with_user_authorization(&self, authorization: Option<Arc<dyn core_metadata::UserAuthorization>>) -> Self {
        Self {
            inner: Arc::new(Inner {
                db: self.inner.db.clone(),
                settings: self.inner.settings.clone(),
                pipeline: self.inner.pipeline.with_user_authorization(authorization),
                dispatcher: self.inner.dispatcher.clone(),
            }),
        }
    }

    /// The settings it reads.
    pub fn settings(&self) -> &Settings {
        &self.inner.settings
    }

    /// The pool it writes on.
    pub fn db(&self) -> &Db {
        &self.inner.db
    }

    /// The write pipeline of tenant values.
    pub fn pipeline(&self) -> &Pipeline {
        &self.inner.pipeline
    }

    /// The config dispatcher its writes echo to.
    pub fn dispatcher(&self) -> &ConfigDispatcher {
        &self.inner.dispatcher
    }

    /// The tier `code` names (write check 5).
    pub fn tier(&self, key: &str, code: &str) -> Result<Tier, SettingsFailure> {
        self.inner
            .settings
            .registry()
            .tier(code)
            .cloned()
            .ok_or_else(|| SettingsFailure::UnknownTier {
                key: key.to_owned(),
                code: code.to_owned(),
            })
    }

    /// Whether `id` names a profile of `tenant` (write check 5).
    pub async fn profile_exists(&self, tenant: &TenantScope, id: Uuid) -> Result<bool, SettingsFailure> {
        let profiles = self.inner.pipeline.registry().get(PROFILES);
        let profiles =
            profiles.ok_or_else(|| SettingsFailure::Unavailable(format!("{PROFILES} is not a collection")))?;
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let found = store::exists(&mut Tx::Tenant(&mut tx), profiles, id).await;
        tx.rollback().await?;
        Ok(found?)
    }

    /// The path of `node` in `tenant` (kn-dev spec p9/08 C4): `None` when it names no node of the
    /// tenant, empty for the root.
    pub async fn node_path(&self, tenant: &TenantScope, node: Uuid) -> Result<Option<Vec<Uuid>>, SettingsFailure> {
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let path = crate::nodes::path_in(&mut tx, node).await;
        tx.rollback().await?;
        Ok(path?)
    }

    /// Kn-dev spec p9/07 R28: the keys whose definitions are `nodeAdminEditable`, each with the
    /// list setting its `nodeAdminChoices` names, read now from `setting_definition` (the loader
    /// writes every package's definitions there; nothing caches the marks).
    pub async fn node_admin_keys(&self) -> Result<BTreeMap<String, Option<String>>, SettingsFailure> {
        let mut tx = self.inner.db.begin_platform(NODE_ADMIN_TX).await?;
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT key, node_admin_choices FROM setting_definition WHERE node_admin_editable ORDER BY key",
        )
        .fetch_all(tx.conn())
        .await?;
        tx.rollback().await?;
        Ok(rows.into_iter().collect())
    }

    /// Kn-dev spec p9/07 R29: the nodes in the reach of `node` in `tenant`, it and every node
    /// below it, read now from `org_node_closure`.
    pub async fn subtree(&self, tenant: &TenantScope, node: Uuid) -> Result<BTreeSet<Uuid>, SettingsFailure> {
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let below = crate::nodes::subtree_in(&mut tx, node).await;
        tx.rollback().await?;
        Ok(below?)
    }

    /// Kn-dev spec p9/07 R30: the display name of each of `names` that names a row of
    /// `collection` in `tenant`, by name; a name that names no row is left out.
    pub async fn display_names(
        &self,
        tenant: &TenantScope,
        collection: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, SettingsFailure> {
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let found = crate::nodes::display_names_in(&mut tx, collection, names).await;
        tx.rollback().await?;
        found
    }

    /// Every value stored for `tenant`, its profiles, its org nodes, its tiers and the platform,
    /// ordered by key, then scope (profile, org-node, tenant, tier, platform), then profile, node
    /// and tier code. No user value.
    pub async fn values(&self, tenant: &TenantScope) -> Result<Vec<StoredValue>, SettingsFailure> {
        let mut values = self.platform_values(None).await?;
        let collection = self.collection()?;
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let records = store::list(&mut Tx::Tenant(&mut tx), collection).await;
        tx.rollback().await?;
        values.extend(records?.iter().filter_map(tenant_value));
        values.sort_by(|a, b| {
            (a.key.as_str(), rank(a.scope), a.profile, a.org_node, a.tier.as_deref()).cmp(&(
                b.key.as_str(),
                rank(b.scope),
                b.profile,
                b.org_node,
                b.tier.as_deref(),
            ))
        });
        Ok(values)
    }

    /// The value `id`: one of `tenant`'s, a tier's or the platform's; `None` when no value has it.
    pub async fn value(&self, tenant: &TenantScope, id: Uuid) -> Result<Option<StoredValue>, SettingsFailure> {
        if let Some(value) = self.platform_values(Some(id)).await?.pop() {
            return Ok(Some(value));
        }
        let collection = self.collection()?;
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let record = store::find(&mut Tx::Tenant(&mut tx), collection, id, false).await;
        tx.rollback().await?;
        Ok(record?.as_ref().and_then(tenant_value))
    }

    /// The `id` of the value of `key` stored at `target`, if any (a `POST` that would replace
    /// one is a conflict).
    pub async fn stored_id(&self, key: &str, target: &Target) -> Result<Option<Uuid>, SettingsFailure> {
        if let Some((scope, holder)) = target.holder() {
            let mut tx = self
                .inner
                .db
                .begin_tenant(scope, kn_db::NodeBinding::root("core-settings:service"))
                .await?;
            let found = self.find_tenant_value(&mut Tx::Tenant(&mut tx), key, holder).await;
            tx.rollback().await?;
            return Ok(found?.as_ref().and_then(record_id));
        }
        match target {
            Target::Tenant(_) | Target::Profile(..) | Target::OrgNode(..) => Ok(None),
            Target::Tier(code) => Ok(self
                .platform_values(None)
                .await?
                .into_iter()
                .find(|v| v.key == key && v.scope == Scope::Tier && v.tier.as_deref() == Some(code.as_str()))
                .map(|v| v.id)),
            Target::Platform => Ok(self
                .platform_values(None)
                .await?
                .into_iter()
                .find(|v| v.key == key && v.scope == Scope::Platform)
                .map(|v| v.id)),
        }
    }

    /// The platform and tier rows, or the one with `id`.
    async fn platform_values(&self, id: Option<Uuid>) -> Result<Vec<StoredValue>, SettingsFailure> {
        let mut tx = self.inner.db.begin_platform(READ_TX).await?;
        type Row = (
            Uuid,
            String,
            Option<Uuid>,
            String,
            String,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, scope, tier_id, key, value::text, \
                    to_json(created_at) #>> '{}', to_json(updated_at) #>> '{}' \
             FROM setting_platform_value WHERE $1::uuid IS NULL OR id = $1",
        )
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        let registry = self.inner.settings.registry();
        Ok(rows
            .into_iter()
            .filter_map(|(id, scope, tier_id, key, value, created_at, updated_at)| {
                let scope = Scope::parse(&scope)?;
                let tier = match tier_id {
                    Some(tier_id) => Some(registry.tiers().iter().find(|t| t.id == tier_id)?.code.clone()),
                    None => None,
                };
                Some(StoredValue {
                    id,
                    key,
                    scope,
                    tier,
                    profile: None,
                    org_node: None,
                    value: serde_json::from_str(&value).ok()?,
                    created_at,
                    updated_at,
                })
            })
            .collect())
    }

    /// Stores `value` of `key` at `target` (checks 5 to 7; the caller ran 1 to 4).
    pub async fn put(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        key: &str,
        target: &Target,
        value: Value,
    ) -> Result<(), SettingsFailure> {
        let view = match target {
            Target::Tenant(scope) | Target::Profile(scope, _) | Target::OrgNode(scope, _) => self
                .inner
                .settings
                .tenant(scope.id())
                .await
                .map_err(|e| SettingsFailure::Unavailable(e.to_string()))?,
            _ => self.inner.settings.platform(),
        };
        let definition = definition(&view, key)?.clone();
        scope_allowed(&definition, target.scope())?;
        let tier = match target {
            Target::Tier(code) => Some(self.tier(key, code)?),
            _ => None,
        };
        value_ok(&definition, &value, target.scope(), &view)?;
        let reference = platform_credential_types(&definition.schema);
        let receipts = match target.holder() {
            Some((scope, holder)) => self.put_tenant(actor, request_id, scope, holder, key, value).await?,
            None => {
                self.put_platform(
                    actor,
                    request_id,
                    target.scope(),
                    tier.map(|t| t.id),
                    key,
                    Some(value),
                    reference.as_deref(),
                )
                .await?
            }
        };
        self.echo(&receipts).await;
        Ok(())
    }

    /// Removes the value of `key` at `target`; nothing stored is not an error (C13).
    pub async fn delete(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        key: &str,
        target: &Target,
    ) -> Result<(), SettingsFailure> {
        let view = self.inner.settings.platform();
        let definition = definition(&view, key)?.clone();
        scope_allowed(&definition, target.scope())?;
        let receipts = match target {
            Target::Tenant(scope) => {
                self.delete_tenant(actor, request_id, scope, Holder::Tenant, key)
                    .await?
            }
            Target::Profile(scope, profile) => {
                self.delete_tenant(actor, request_id, scope, Holder::Profile(*profile), key)
                    .await?
            }
            Target::OrgNode(scope, node) => {
                self.delete_tenant(actor, request_id, scope, Holder::OrgNode(*node), key)
                    .await?
            }
            Target::Tier(code) => {
                let tier = self.tier(key, code)?;
                self.put_platform(actor, request_id, Scope::Tier, Some(tier.id), key, None, None)
                    .await?
            }
            Target::Platform => {
                self.put_platform(actor, request_id, Scope::Platform, None, key, None, None)
                    .await?
            }
        };
        self.echo(&receipts).await;
        Ok(())
    }

    async fn echo(&self, receipts: &[OutboxReceipt]) {
        for receipt in receipts {
            if let Err(error) = self.inner.dispatcher.echo(receipt).await {
                // The NATS delivery of the same event applies it shortly.
                tracing::warn!(%error, "local echo of a settings write failed");
            }
        }
    }

    /// `holder`'s value of `key`.
    async fn find_tenant_value(
        &self,
        tx: &mut Tx<'_, '_>,
        key: &str,
        holder: Holder,
    ) -> Result<Option<Record>, SettingsFailure> {
        let collection = self.collection()?;
        let rows = store::find_by(tx, collection, "key", &json!(key)).await?;
        Ok(rows.into_iter().find(|r| {
            r.get("scope").and_then(Value::as_str) == Some(holder.scope().as_str())
                && profile_of(r) == holder.profile()
                && node_of(r) == holder.org_node()
        }))
    }

    /// `user`'s own values, by key (spec p2/23), read in one `TenantTx`.
    pub async fn own_values(&self, tenant: &TenantScope, user: Uuid) -> Result<Vec<StoredValue>, SettingsFailure> {
        let collection = self.collection()?;
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let records = store::list_owned(&mut Tx::Tenant(&mut tx), collection, user).await;
        tx.rollback().await?;
        let mut values: Vec<StoredValue> = records?.iter().filter_map(own_value).collect();
        values.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(values)
    }

    /// Stores `user`'s first value of `key`; a value already stored is [`SettingsFailure::Stored`].
    /// The caller ran write check 2, and the pipeline's validator runs check 6.
    pub async fn create_own(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        tenant: &TenantScope,
        user: Uuid,
        key: &str,
        value: Value,
    ) -> Result<StoredValue, SettingsFailure> {
        if let Some(stored) = self.own_id(tenant, user, key).await? {
            return Err(SettingsFailure::Stored {
                key: key.to_owned(),
                id: stored,
            });
        }
        let mut body = Map::new();
        body.insert("scope".into(), json!(Scope::User.as_str()));
        body.insert("key".into(), json!(key));
        body.insert("value".into(), value);
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let written = self
            .inner
            .pipeline
            .for_owner(user)
            .create(&mut Tx::Tenant(&mut tx), &request, collection, body)
            .await;
        let written = match written {
            Ok(written) => written,
            Err(error) => {
                tx.rollback().await?;
                // Two first writes of one key: the loser finds the winner's row.
                if let Some(stored) = self.own_id(tenant, user, key).await? {
                    return Err(SettingsFailure::Stored {
                        key: key.to_owned(),
                        id: stored,
                    });
                }
                return Err(error.into());
            }
        };
        let record = written.record;
        self.commit_own(tx, written.pending).await?;
        own_value(&record).ok_or_else(|| SettingsFailure::Unavailable("the value could not be read".into()))
    }

    /// Changes `user`'s value `id`: the last write wins (spec p2/23 R6).
    pub async fn update_own(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        tenant: &TenantScope,
        user: Uuid,
        id: Uuid,
        value: Value,
    ) -> Result<StoredValue, SettingsFailure> {
        let mut body = Map::new();
        body.insert("value".into(), value);
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let written = self
            .inner
            .pipeline
            .for_owner(user)
            .update(&mut Tx::Tenant(&mut tx), &request, collection, id, body)
            .await;
        let written = match written {
            Ok(written) => written,
            Err(error) => {
                tx.rollback().await?;
                return Err(error.into());
            }
        };
        let record = written.record;
        self.commit_own(tx, written.pending).await?;
        own_value(&record).ok_or_else(|| SettingsFailure::Unavailable("the value could not be read".into()))
    }

    /// Removes `user`'s value `id`.
    pub async fn delete_own(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        tenant: &TenantScope,
        user: Uuid,
        id: Uuid,
    ) -> Result<(), SettingsFailure> {
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self
            .inner
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let written = self
            .inner
            .pipeline
            .for_owner(user)
            .delete(&mut Tx::Tenant(&mut tx), &request, collection, id, false)
            .await;
        match written {
            Ok(written) => self.commit_own(tx, written.pending).await,
            Err(error) => {
                tx.rollback().await?;
                Err(error.into())
            }
        }
    }

    /// Commits an own write. It carries no `ConfigChanged` (spec p2/23 C4), so nothing is echoed.
    async fn commit_own(&self, tx: TenantTx<'_>, pending: Vec<PendingReceipt>) -> Result<(), SettingsFailure> {
        self.inner
            .pipeline
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await
            .map(drop)
            .map_err(|e| SettingsFailure::Unavailable(e.to_string()))
    }

    async fn own_id(&self, tenant: &TenantScope, user: Uuid, key: &str) -> Result<Option<Uuid>, SettingsFailure> {
        let values = self.own_values(tenant, user).await?;
        Ok(values.into_iter().find(|v| v.key == key).map(|v| v.id))
    }

    fn collection(&self) -> Result<&core_model::Collection, SettingsFailure> {
        self.inner
            .pipeline
            .registry()
            .get(SETTING_VALUES)
            .ok_or_else(|| SettingsFailure::Unavailable(format!("{SETTING_VALUES} is not a collection")))
    }

    async fn put_tenant(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        scope: &TenantScope,
        holder: Holder,
        key: &str,
        value: Value,
    ) -> Result<Vec<OutboxReceipt>, SettingsFailure> {
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self
            .inner
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let existing = self.find_tenant_value(&mut Tx::Tenant(&mut tx), key, holder).await?;
        let written = match existing.and_then(|r| record_id(&r)) {
            Some(id) => {
                let mut body = Map::new();
                body.insert("value".into(), value);
                self.inner
                    .pipeline
                    .update(&mut Tx::Tenant(&mut tx), &request, collection, id, body)
                    .await
            }
            None => {
                let mut body = Map::new();
                body.insert("scope".into(), json!(holder.scope().as_str()));
                if let Some(profile) = holder.profile() {
                    body.insert(PROFILE_FIELD.into(), json!(profile.to_string()));
                }
                if let Some(node) = holder.org_node() {
                    body.insert(NODE_FIELD.into(), json!(node.to_string()));
                }
                body.insert("key".into(), json!(key));
                body.insert("value".into(), value);
                self.inner
                    .pipeline
                    .create(&mut Tx::Tenant(&mut tx), &request, collection, body)
                    .await
            }
        };
        let written = match written {
            Ok(written) => written,
            Err(error) => {
                tx.rollback().await?;
                return Err(error.into());
            }
        };
        self.inner
            .pipeline
            .emitter()
            .outbox()
            .commit(tx, written.pending)
            .await
            .map_err(|e| SettingsFailure::Unavailable(e.to_string()))
    }

    async fn delete_tenant(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        scope: &TenantScope,
        holder: Holder,
        key: &str,
    ) -> Result<Vec<OutboxReceipt>, SettingsFailure> {
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self
            .inner
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-settings:service"))
            .await?;
        let Some(id) = self
            .find_tenant_value(&mut Tx::Tenant(&mut tx), key, holder)
            .await?
            .and_then(|r| record_id(&r))
        else {
            tx.rollback().await?;
            return Ok(Vec::new());
        };
        let written = match self
            .inner
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collection, id, true)
            .await
        {
            Ok(written) => written,
            Err(error) => {
                tx.rollback().await?;
                return Err(error.into());
            }
        };
        self.inner
            .pipeline
            .emitter()
            .outbox()
            .commit(tx, written.pending)
            .await
            .map_err(|e| SettingsFailure::Unavailable(e.to_string()))
    }

    /// Upserts (`Some`) or deletes (`None`) one `setting_platform_value` row and enqueues its
    /// platform event, in one `PlatformTx`.
    #[allow(clippy::too_many_arguments)]
    async fn put_platform(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        scope: Scope,
        tier_id: Option<Uuid>,
        key: &str,
        value: Option<Value>,
        reference: Option<&[String]>,
    ) -> Result<Vec<OutboxReceipt>, SettingsFailure> {
        let by = match actor {
            Actor::PlatformAdmin { user_id, .. } | Actor::User { user_id, .. } => Some(*user_id),
            Actor::Guest { .. } | Actor::Platform(_) => None,
        };
        let mut tx = self.inner.db.begin_platform(WRITE_TX).await?;
        tx.export_write_guards(Some(ExportGuardMode::RowExclusive), &[]).await?;
        if let (Some(types), Some(Value::String(name))) = (reference, value.as_ref()) {
            check_platform_credential(&mut tx, name, types).await?;
        }
        // These keys are the global UI input G (spec p2/29 annex §3): the trigger moves the head.
        if key.starts_with("ui.views.") {
            tx.ui_input_exclusive().await?;
        }
        let changed: Option<(Uuid, ConfigChange)> = match value {
            Some(value) => {
                let (id, inserted): (Uuid, bool) = sqlx::query_as(
                    "INSERT INTO setting_platform_value \
                         (id, scope, tier_id, key, value, created_by, updated_at, updated_by) \
                     VALUES ($1, $2, $3, $4, $5::jsonb, $6, now(), $6) \
                     ON CONFLICT (scope, tier_id, key) DO UPDATE \
                     SET value = EXCLUDED.value, updated_at = now(), updated_by = EXCLUDED.updated_by \
                     RETURNING id, (xmax = 0)",
                )
                .bind(Uuid::now_v7())
                .bind(scope.as_str())
                .bind(tier_id)
                .bind(key)
                .bind(value.to_string())
                .bind(by)
                .fetch_one(tx.conn())
                .await?;
                Some((
                    id,
                    if inserted {
                        ConfigChange::Created
                    } else {
                        ConfigChange::Updated
                    },
                ))
            }
            None => sqlx::query_scalar::<_, Uuid>(
                "DELETE FROM setting_platform_value \
                 WHERE scope = $1 AND tier_id IS NOT DISTINCT FROM $2 AND key = $3 RETURNING id",
            )
            .bind(scope.as_str())
            .bind(tier_id)
            .bind(key)
            .fetch_optional(tx.conn())
            .await?
            .map(|id| (id, ConfigChange::Deleted)),
        };
        let Some((record_id, change)) = changed else {
            tx.rollback().await?;
            return Ok(Vec::new());
        };
        let context = EventContext {
            correlation_id: request_id.map(str::to_owned),
            user_id: by,
            org_node: None,
        };
        let event = ConfigChanged {
            collection: SETTING_PLATFORM_VALUES.to_owned(),
            record_id,
            change,
            version: None,
            changed_fields: if change == ConfigChange::Updated {
                vec!["value".to_owned()]
            } else {
                Vec::new()
            },
            parents: BTreeMap::new(),
        };
        let emitter = self.inner.pipeline.emitter();
        let pending = match emit_platform_config_changed(emitter, &mut tx, EventScope::Platform, &context, event).await
        {
            Ok(pending) => pending,
            Err(error) => {
                tx.rollback().await?;
                return Err(SettingsFailure::Unavailable(error.to_string()));
            }
        };
        emitter
            .outbox()
            .commit_platform(tx, vec![pending])
            .await
            .map_err(|e| SettingsFailure::Unavailable(e.to_string()))
    }
}

/// A tenant, org-node or profile value; a user value is its owner's alone.
fn tenant_value(record: &Record) -> Option<StoredValue> {
    stored_value(record).filter(|v| matches!(v.scope, Scope::Tenant | Scope::OrgNode | Scope::Profile))
}

fn own_value(record: &Record) -> Option<StoredValue> {
    stored_value(record).filter(|v| v.scope == Scope::User)
}

fn stored_value(record: &Record) -> Option<StoredValue> {
    Some(StoredValue {
        id: record_id(record)?,
        key: record.get("key")?.as_str()?.to_owned(),
        scope: Scope::parse(record.get("scope")?.as_str()?)?,
        tier: None,
        profile: profile_of(record),
        org_node: node_of(record),
        value: record.get("value").cloned().unwrap_or(Value::Null),
        created_at: record.get("createdAt").and_then(Value::as_str).map(str::to_owned),
        updated_at: record.get("updatedAt").and_then(Value::as_str).map(str::to_owned),
    })
}

fn rank(scope: Scope) -> u8 {
    match scope {
        Scope::Profile => 0,
        Scope::OrgNode => 1,
        Scope::Tenant => 2,
        Scope::Tier => 3,
        _ => 4,
    }
}

fn profile_of(record: &Record) -> Option<Uuid> {
    record.get(PROFILE_FIELD)?.as_str()?.parse().ok()
}

fn node_of(record: &Record) -> Option<Uuid> {
    record.get(NODE_FIELD)?.as_str()?.parse().ok()
}

fn record_id(record: &Record) -> Option<Uuid> {
    record.get("id")?.as_str()?.parse().ok()
}
