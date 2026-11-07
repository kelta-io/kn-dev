//! The settings write paths (spec p1/04 → Value contract, write check 7; C9):
//!
//! - **Tenant values** go through slice 03's write pipeline on `setting-values` in the caller's
//!   `TenantTx`: the row, its version and its `ConfigChanged` commit together.
//! - **Platform and tier values** are `setting_platform_value` rows written in one `PlatformTx`
//!   with one platform `ConfigChanged` on `kn.config.setting-platform-values.changed` and no
//!   version (Q24, Q25).
//!
//! After the commit, each receipt is echoed to this process's config handlers, so the next read
//! here sees the write (R9); other processes get it from `KN_CONFIG`.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_events::{ConfigChange, ConfigChanged, ConfigDispatcher, emit_platform_config_changed};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Admissions, FieldError, Pipeline, Request, WriteError};
use kn_db::{Db, ExportGuardMode, TenantScope};
use kn_nats::EventContext;
use kn_outbox::{EventScope, OutboxReceipt};
use kn_settings::{Definition, SETTING_PLATFORM_VALUES, SETTING_VALUES, Scope, Settings, Tier, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::schema::Violation;
use crate::value::{self, Limits};

/// The label of the platform/tier write transaction.
pub const WRITE_TX: &str = "settings.write";

/// The label of the transaction that reads stored platform and tier values (spec p2/40 →
/// Settings: the `setting-values` resource API).
pub const READ_TX: &str = "settings.read-values";

/// One stored value, as the `setting-values` resource API serves it (spec p2/40 → Settings):
/// a tenant value is a `setting-values` record, a platform or tier value a
/// `setting_platform_value` row; both ids are UUIDv7, so one id names one value.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredValue {
    /// The record or row id.
    pub id: Uuid,
    /// The setting key.
    pub key: String,
    /// `tenant`, `tier` or `platform`.
    pub scope: Scope,
    /// The tier's code, exactly when `scope` is `tier`.
    pub tier: Option<String>,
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
        match (self.scope, &self.tier) {
            (Scope::Tier, Some(code)) => Target::Tier(code.clone()),
            (Scope::Platform, _) => Target::Platform,
            _ => Target::Tenant(tenant.clone()),
        }
    }
}

/// Where a value is written.
#[derive(Clone, Debug)]
pub enum Target {
    /// The tenant of the scope.
    Tenant(TenantScope),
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
            Target::Tier(_) => Scope::Tier,
            Target::Platform => Scope::Platform,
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
    /// The settings are not loaded, or the database failed.
    #[error("{0}")]
    Unavailable(String),
}

impl From<WriteError> for SettingsFailure {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Validation(errors) => SettingsFailure::Refused(errors),
            WriteError::Forbidden(detail) => SettingsFailure::Forbidden(detail),
            other => SettingsFailure::Unavailable(other.to_string()),
        }
    }
}

impl From<kn_db::DbError> for SettingsFailure {
    fn from(error: kn_db::DbError) -> Self {
        SettingsFailure::Unavailable(error.to_string())
    }
}

impl From<sqlx::Error> for SettingsFailure {
    fn from(error: sqlx::Error) -> Self {
        SettingsFailure::Unavailable(error.to_string())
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
    let violations = value::check(definition, value, scope, view, Limits::of(view));
    if violations.is_empty() {
        Ok(())
    } else {
        Err(SettingsFailure::Invalid {
            key: definition.key.clone(),
            violations,
        })
    }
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

    /// Every value stored for `tenant`, its tiers and the platform, ordered by key, then scope
    /// (tenant, tier, platform), then tier code.
    pub async fn values(&self, tenant: &TenantScope) -> Result<Vec<StoredValue>, SettingsFailure> {
        let mut values = self.platform_values(None).await?;
        let collection = self.collection()?;
        let mut tx = self.inner.db.begin_tenant(tenant).await?;
        let records = store::list(&mut Tx::Tenant(&mut tx), collection).await;
        tx.rollback().await?;
        values.extend(records?.iter().filter_map(tenant_value));
        values.sort_by(|a, b| {
            (a.key.as_str(), rank(a.scope), a.tier.as_deref()).cmp(&(b.key.as_str(), rank(b.scope), b.tier.as_deref()))
        });
        Ok(values)
    }

    /// The value `id`: one of `tenant`'s, a tier's or the platform's; `None` when no value has it.
    pub async fn value(&self, tenant: &TenantScope, id: Uuid) -> Result<Option<StoredValue>, SettingsFailure> {
        if let Some(value) = self.platform_values(Some(id)).await?.pop() {
            return Ok(Some(value));
        }
        let collection = self.collection()?;
        let mut tx = self.inner.db.begin_tenant(tenant).await?;
        let record = store::find(&mut Tx::Tenant(&mut tx), collection, id, false).await;
        tx.rollback().await?;
        Ok(record?.as_ref().and_then(tenant_value))
    }

    /// The `id` of the value of `key` stored at `target`, if any (a `POST` that would replace
    /// one is a conflict).
    pub async fn stored_id(&self, key: &str, target: &Target) -> Result<Option<Uuid>, SettingsFailure> {
        match target {
            Target::Tenant(scope) => {
                let mut tx = self.inner.db.begin_tenant(scope).await?;
                let found = self.find_tenant_value(&mut Tx::Tenant(&mut tx), key).await;
                tx.rollback().await?;
                Ok(found?.as_ref().and_then(record_id))
            }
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
            Target::Tenant(scope) => self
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
        let receipts = match target {
            Target::Tenant(scope) => self.put_tenant(actor, request_id, scope, key, value).await?,
            _ => {
                self.put_platform(actor, request_id, target.scope(), tier.map(|t| t.id), key, Some(value))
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
            Target::Tenant(scope) => self.delete_tenant(actor, request_id, scope, key).await?,
            Target::Tier(code) => {
                let tier = self.tier(key, code)?;
                self.put_platform(actor, request_id, Scope::Tier, Some(tier.id), key, None)
                    .await?
            }
            Target::Platform => {
                self.put_platform(actor, request_id, Scope::Platform, None, key, None)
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

    async fn find_tenant_value(&self, tx: &mut Tx<'_, '_>, key: &str) -> Result<Option<Record>, SettingsFailure> {
        let collection = self.collection()?;
        let rows = store::find_by(tx, collection, "key", &json!(key)).await?;
        Ok(rows
            .into_iter()
            .find(|r| r.get("scope").and_then(Value::as_str) == Some(Scope::Tenant.as_str())))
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
        key: &str,
        value: Value,
    ) -> Result<Vec<OutboxReceipt>, SettingsFailure> {
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self.inner.db.begin_tenant(scope).await?;
        let existing = self.find_tenant_value(&mut Tx::Tenant(&mut tx), key).await?;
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
                body.insert("scope".into(), json!(Scope::Tenant.as_str()));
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
        key: &str,
    ) -> Result<Vec<OutboxReceipt>, SettingsFailure> {
        let collection = self.collection()?;
        let admissions = Admissions::closed_route(collection)?;
        let request = Request::caller(actor, &admissions, request_id, None);
        let mut tx = self.inner.db.begin_tenant(scope).await?;
        let Some(id) = self
            .find_tenant_value(&mut Tx::Tenant(&mut tx), key)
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
    async fn put_platform(
        &self,
        actor: &Actor,
        request_id: Option<&str>,
        scope: Scope,
        tier_id: Option<Uuid>,
        key: &str,
        value: Option<Value>,
    ) -> Result<Vec<OutboxReceipt>, SettingsFailure> {
        let by = match actor {
            Actor::PlatformAdmin { user_id, .. } | Actor::User { user_id, .. } => Some(*user_id),
            Actor::Guest { .. } | Actor::Platform(_) => None,
        };
        let mut tx = self.inner.db.begin_platform(WRITE_TX).await?;
        tx.export_write_guards(Some(ExportGuardMode::RowExclusive), &[]).await?;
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

fn tenant_value(record: &Record) -> Option<StoredValue> {
    if record.get("scope").and_then(Value::as_str) != Some(Scope::Tenant.as_str()) {
        return None;
    }
    Some(StoredValue {
        id: record_id(record)?,
        key: record.get("key")?.as_str()?.to_owned(),
        scope: Scope::Tenant,
        tier: None,
        value: record.get("value").cloned().unwrap_or(Value::Null),
        created_at: record.get("createdAt").and_then(Value::as_str).map(str::to_owned),
        updated_at: record.get("updatedAt").and_then(Value::as_str).map(str::to_owned),
    })
}

fn rank(scope: Scope) -> u8 {
    match scope {
        Scope::Tenant => 0,
        Scope::Tier => 1,
        _ => 2,
    }
}

fn record_id(record: &Record) -> Option<Uuid> {
    record.get("id")?.as_str()?.parse().ok()
}
