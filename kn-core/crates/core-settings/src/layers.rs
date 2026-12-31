//! Core's layer source (spec p1/04 → Cache and invalidation contract): the registry from the
//! platform tables in one `PlatformTx("settings.registry")`, a tenant's layer (its tenant and
//! profile values; never a user value) from `setting_value` and its `tenant` row in that tenant's
//! own `TenantTx`. Nothing else reads the
//! settings tables.

use std::sync::Arc;

use futures::future::BoxFuture;
use kn_db::{Db, PlatformTx, SchemaName, TableTenancy, TenantId, TenantScope, TenantTx};
use kn_service::TenantStatus;
use kn_settings::{
    Definition, LayerSource, Layers, PlatformValue, Scope, SettingsError, TenantLayer, TenantValue, Tier,
};
use serde_json::Value;
use uuid::Uuid;

/// The label of the registry's platform transaction.
pub const REGISTRY_TX: &str = "settings.registry";

/// The label of the platform transaction that finds a tenant's scope.
pub const TENANT_SCOPE_TX: &str = "settings.tenant-scope";

/// How a tenant id becomes the [`TenantScope`] its transaction binds. Slice p1/06's tenant
/// registry implements it; until then [`TenantTable`] reads the `tenant` row.
pub trait TenantScopes: Send + Sync + 'static {
    /// The scope of `tenant`; `None` when no such tenant exists.
    fn scope(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<TenantScope>, SettingsError>>;

    /// The scope and lifecycle status of `tenant`; `None` when no such tenant exists (spec
    /// p2/06: a platform admin's routes on another tenant).
    fn status(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<(TenantScope, TenantStatus)>, SettingsError>>;
}

/// [`TenantScopes`] from the `tenant` table, one platform read per call (no cache: the
/// settings snapshot cache sits in front of it). Slice p1/06 replaces it with its tenant
/// registry.
#[derive(Clone, Debug)]
pub struct TenantTable {
    db: Db,
}

impl TenantTable {
    /// Reads `tenant` on `db`.
    pub fn new(db: Db) -> Self {
        Self { db }
    }
}

impl TenantScopes for TenantTable {
    fn status(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<(TenantScope, TenantStatus)>, SettingsError>> {
        Box::pin(async move {
            let Some(scope) = self.scope(tenant).await? else {
                return Ok(None);
            };
            let mut tx = self
                .db
                .begin_platform(TENANT_SCOPE_TX)
                .await
                .map_err(SettingsError::source)?;
            let status: Option<String> = sqlx::query_scalar("SELECT status FROM tenant WHERE id = $1")
                .bind(tenant.as_uuid())
                .fetch_optional(tx.conn())
                .await
                .map_err(SettingsError::source)?;
            tx.commit().await.map_err(SettingsError::source)?;
            Ok(status.and_then(|s| s.parse().ok()).map(|status| (scope, status)))
        })
    }

    fn scope(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<TenantScope>, SettingsError>> {
        Box::pin(async move {
            let mut tx = self
                .db
                .begin_platform(TENANT_SCOPE_TX)
                .await
                .map_err(SettingsError::source)?;
            let row: Option<String> = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
                .bind(tenant.as_uuid())
                .fetch_optional(tx.conn())
                .await
                .map_err(SettingsError::source)?;
            tx.commit().await.map_err(SettingsError::source)?;
            row.map(|schema| {
                SchemaName::parse(&schema)
                    .map(|schema| TenantScope::new(tenant, schema))
                    .map_err(SettingsError::source)
            })
            .transpose()
        })
    }
}

/// [`LayerSource`] over core's own tables.
#[derive(Clone)]
pub struct DbLayers {
    db: Db,
    scopes: Arc<dyn TenantScopes>,
}

impl std::fmt::Debug for DbLayers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbLayers").finish_non_exhaustive()
    }
}

impl DbLayers {
    /// Loads on `db`, binding tenants through `scopes`.
    pub fn new(db: Db, scopes: Arc<dyn TenantScopes>) -> Self {
        Self { db, scopes }
    }

    /// The tenant's layer and the path of `node`, both in one `TenantTx` (kn-dev spec p9/08 R21):
    /// `None` when the tenant does not exist. A node that names no node of the tenant is the root:
    /// the path is empty and the answer's node `None`.
    pub async fn tenant_at(
        &self,
        tenant: TenantId,
        node: Option<Uuid>,
    ) -> Result<Option<(TenantLayer, Option<Uuid>, Vec<Uuid>)>, SettingsError> {
        let Some(scope) = self.scopes.scope(tenant).await? else {
            return Ok(None);
        };
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-settings:layers"))
            .await
            .map_err(SettingsError::source)?;
        let path = match node.filter(|n| *n != tenant.as_uuid()) {
            Some(node) => crate::nodes::path_in(&mut tx, node)
                .await
                .map_err(SettingsError::source)?
                .map(|path| (node, path)),
            None => None,
        };
        let layer = read_tenant(tx).await?;
        Ok(Some(match path {
            Some((node, path)) => (layer, Some(node), path),
            None => (layer, None, Vec::new()),
        }))
    }
}

fn json(text: &str) -> Result<Value, SettingsError> {
    serde_json::from_str(text).map_err(SettingsError::source)
}

/// The platform layers in one `PlatformTx`: every definition, tier and platform-level value.
pub async fn load_platform(db: &Db) -> Result<Layers, SettingsError> {
    let mut tx = db.begin_platform(REGISTRY_TX).await.map_err(SettingsError::source)?;
    let layers = read_platform(&mut tx).await?;
    tx.commit().await.map_err(SettingsError::source)?;
    Ok(layers)
}

/// The platform layers on `tx`: an apply reads them there, frozen under its guards (spec p2/31
/// R30), since it may take no second connection.
pub async fn read_platform(tx: &mut PlatformTx<'_>) -> Result<Layers, SettingsError> {
    read_platform_filtered(tx, None).await
}

/// Read a fresh, bounded exact-key subset of platform and tier settings, before the caller
/// opens its tenant transaction. The registry resolution rules are the same as the full read.
pub async fn read_platform_keys(tx: &mut PlatformTx<'_>, keys: &[&str]) -> Result<Layers, SettingsError> {
    read_platform_filtered(tx, Some(keys)).await
}

async fn read_platform_filtered(tx: &mut PlatformTx<'_>, keys: Option<&[&str]>) -> Result<Layers, SettingsError> {
    let definitions: Vec<String> = sqlx::query_scalar(
        "SELECT jsonb_build_object('key', key, 'label', label, 'description', description, \
                'category', category, 'schema', schema, 'default', default_value, \
                'allowedScopes', allowed_scopes, 'exposure', exposure, \
                'writePermission', write_permission, 'userEditable', user_editable, \
                'protected', protected, 'guard', guard, 'local', local, 'combine', combine, \
                'owner', owner)::text \
         FROM setting_definition WHERE ($1::text[] IS NULL OR key = ANY($1)) ORDER BY key",
    )
    .bind(keys)
    .fetch_all(tx.conn())
    .await
    .map_err(SettingsError::source)?;
    let tiers: Vec<(Uuid, String, String)> = sqlx::query_as("SELECT id, code, label FROM tier ORDER BY code")
        .fetch_all(tx.conn())
        .await
        .map_err(SettingsError::source)?;
    let values: Vec<(String, Option<Uuid>, String, String)> =
        sqlx::query_as("SELECT scope, tier_id, key, value::text FROM setting_platform_value WHERE ($1::text[] IS NULL OR key = ANY($1)) ORDER BY key, tier_id")
            .bind(keys)
            .fetch_all(tx.conn())
            .await
            .map_err(SettingsError::source)?;

    let mut layers = Layers::default();
    for text in definitions {
        // A row the current binary cannot read (a newer field shape) is skipped, not fatal:
        // the rest of the registry still loads.
        match serde_json::from_str::<Definition>(&text) {
            Ok(definition) => layers.definitions.push(definition),
            Err(error) => tracing::warn!(%error, "skip an unreadable setting definition"),
        }
    }
    layers.tiers = tiers
        .into_iter()
        .map(|(id, code, label)| Tier { id, code, label })
        .collect();
    for (scope, tier_id, key, value) in values {
        let Some(scope) = Scope::parse(&scope) else {
            continue;
        };
        layers.values.push(PlatformValue {
            scope,
            tier_id,
            key,
            value: json(&value)?,
        });
    }
    Ok(layers)
}

/// One tenant's layer in its own `TenantTx`: its `edition` and its `setting_value` rows. A
/// tenant with no row answers no edition and no values (R5).
pub async fn load_tenant(db: &Db, scope: &TenantScope) -> Result<TenantLayer, SettingsError> {
    let tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("core-settings:layers"))
        .await
        .map_err(SettingsError::source)?;
    read_tenant(tx).await
}

/// [`load_tenant`] in `tx`, which it commits. Every statement carries the explicit tenant
/// predicate as well as RLS (spec p1/02 R9).
pub async fn read_tenant(mut tx: TenantTx<'_>) -> Result<TenantLayer, SettingsError> {
    let tenant = tx.tenant();
    let edition: Option<Option<String>> = sqlx::query_scalar("SELECT edition FROM tenant WHERE id = $1")
        .bind(tx.tenant_predicate(TableTenancy::SelfScoped).value())
        .fetch_optional(tx.conn())
        .await
        .map_err(SettingsError::source)?;
    // No ORDER BY: the snapshot is a map, and sorting 1,000 keys by the database collation costs
    // most of the cold-load budget (spec p1/04 → Latency budget).
    // scope, profile, org node, key, value.
    type Row = (String, Option<Uuid>, Option<Uuid>, String, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT scope, profile_id, org_node_id, key, value::text FROM setting_value \
         WHERE tenant_id = $1 AND user_id IS NULL",
    )
    .bind(tx.tenant_predicate(TableTenancy::Tenant).value())
    .fetch_all(tx.conn())
    .await
    .map_err(SettingsError::source)?;
    tx.commit().await.map_err(SettingsError::source)?;
    let mut values = Vec::with_capacity(rows.len());
    for (scope, profile_id, org_node_id, key, value) in rows {
        let Some(scope) = Scope::parse(&scope) else {
            continue;
        };
        values.push(TenantValue {
            scope,
            profile_id,
            org_node_id,
            key,
            value: json(&value)?,
        });
    }
    Ok(TenantLayer {
        tenant_id: tenant.as_uuid(),
        edition: edition.flatten(),
        values,
    })
}

impl LayerSource for DbLayers {
    fn platform(&self) -> BoxFuture<'_, Result<Layers, SettingsError>> {
        Box::pin(load_platform(&self.db))
    }

    fn tenant(&self, tenant: TenantId) -> BoxFuture<'_, Result<TenantLayer, SettingsError>> {
        Box::pin(async move {
            match self.scopes.scope(tenant).await? {
                Some(scope) => load_tenant(&self.db, &scope).await,
                None => Ok(TenantLayer {
                    tenant_id: tenant.as_uuid(),
                    edition: None,
                    values: Vec::new(),
                }),
            }
        })
    }
}

/// The platform registry for a job that runs before or without the service (`migrate`,
/// `streams sync`): the stored layers when the settings tables exist, plus every embedded
/// definition the database does not hold yet (a first `migrate` provisions streams before it
/// applies the definitions). Without the tables, the embedded defaults.
pub async fn job_registry(db: &Db) -> kn_settings::Registry {
    let mut layers = match tables_exist(db).await {
        Ok(true) => match load_platform(db).await {
            Ok(layers) => layers,
            Err(error) => {
                tracing::warn!(%error, "read the settings; using the defaults");
                Layers::default()
            }
        },
        Ok(false) => Layers::default(),
        Err(error) => {
            tracing::warn!(%error, "look for the settings tables; using the defaults");
            Layers::default()
        }
    };
    for definition in crate::definitions::embedded() {
        if !layers.definitions.iter().any(|d| d.key == definition.key) {
            layers.definitions.push(definition);
        }
    }
    kn_settings::Registry::from_layers(layers)
}

async fn tables_exist(db: &Db) -> Result<bool, SettingsError> {
    let mut tx = db.begin_platform(REGISTRY_TX).await.map_err(SettingsError::source)?;
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('setting_platform_value') IS NOT NULL")
        .fetch_one(tx.conn())
        .await
        .map_err(SettingsError::source)?;
    tx.commit().await.map_err(SettingsError::source)?;
    Ok(exists)
}
