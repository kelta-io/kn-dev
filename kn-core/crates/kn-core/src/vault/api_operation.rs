//! The read capability `flows.api-operation` (kn-dev spec p6/10 C6): the flow engine's api tool
//! opens the credential its `apis` item names, once per call, never one a step parameter or the
//! run state names.
//!
//! The checks are core-vault's [`capabilities::flows_api_operation`]: one of the three types
//! (`api-key`, `basic-auth`, `bearer-token`), active, bound to the API's normalized `baseUrl`,
//! with a secret. The opened secret is held in a [`Secret`] inside [`Material`] (no `Serialize`,
//! a `Debug` that names only the type) until the caller adds it to the `kn-egress` request. A
//! read sets `lastUsedAt` and is audited through the tenant read window (spec p3/05 C19:
//! one `vault-credential.read` entry per credential per `vault.read-audit-window-seconds`, principal
//! `system`), so many calls a minute are not many audit rows. A refusal writes nothing.

use std::fmt;
use std::sync::Arc;

use core_metadata::store::Tx;
use core_outbox::Emitter;
use core_protection::FieldKeys;
use core_protection::vault::VaultScope;
use core_vault::Slot;
use core_vault::capabilities::{
    self, ApiCredential, FLOWS_API_OPERATION, FLOWS_API_OPERATION_CONSUMER, FLOWS_LLM, Refusal,
};
use kn_config::Secret;
use kn_db::{Db, TenantScope, TenantTx};
use kn_settings::Settings;
use serde_json::Value;

use super::capability::{Metrics, READ_AUDIT_WINDOW};
use super::config_git::{close, open_event};
use super::embedded_types;
use super::store::{self, ApiCredentialRow, Read};

/// The read window's principal: the engine reads for the flow, not for a user.
const PRINCIPAL: &str = "system";

/// An opened credential, ready to be added to one request. Its `Debug` names only its type.
pub enum Material {
    /// `api-key`: the key in the header or query parameter `name`, after `prefix`.
    ApiKey {
        /// `in: header` (else `query`).
        header: bool,
        /// The header or query parameter name.
        name: String,
        /// The text before the key.
        prefix: Option<String>,
        /// The key.
        value: Secret<String>,
    },
    /// `bearer-token`: `Authorization: Bearer <token>`.
    Bearer(Secret<String>),
    /// `basic-auth`: `Authorization: Basic <base64(username:password)>`.
    Basic {
        /// The user name.
        username: Secret<String>,
        /// The password.
        password: Secret<String>,
    },
}

impl fmt::Debug for Material {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ApiKey { .. } => "Material::ApiKey",
            Self::Bearer(_) => "Material::Bearer",
            Self::Basic { .. } => "Material::Basic",
        })
    }
}

/// The names an `api-key` credential fills: a step may not set them (C5).
pub fn filled_names(properties: &Value) -> (Option<String>, Option<String>) {
    let name = properties.get("name").and_then(Value::as_str).map(str::to_owned);
    match properties.get("in").and_then(Value::as_str) {
        Some("query") => (None, name),
        Some("header") | None => (name, None),
        Some(_) => (None, None),
    }
}

/// [`check`] for `capability`: `flows.llm` accepts two of the three types (kn-dev spec p10/12 R12).
fn check_for(capability: &str, row: Option<&ApiCredentialRow>, base_url: &str) -> Result<(), Refusal> {
    let credential = row.map(|row| ApiCredential {
        credential_type: &row.credential_type,
        active: row.active,
        secret_set: row.secret_set,
        base_url: row.properties.get("baseUrl").and_then(Value::as_str),
    });
    if capability == FLOWS_LLM {
        capabilities::flows_llm(credential.as_ref(), base_url)
    } else {
        capabilities::flows_api_operation(credential.as_ref(), base_url)
    }
}

fn text(secret: &Value, name: &str) -> Option<Secret<String>> {
    secret
        .get(name)
        .and_then(Value::as_str)
        .map(|s| Secret::new(s.to_owned()))
}

/// The opened secret of a `kind` credential with `properties` as [`Material`].
fn material(kind: &str, properties: &Value, secret: &Value) -> Option<Material> {
    match kind {
        "api-key" => {
            let (header, query) = filled_names(properties);
            Some(Material::ApiKey {
                header: header.is_some(),
                name: header.or(query)?,
                prefix: properties
                    .get("prefix")
                    .and_then(Value::as_str)
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned),
                value: text(secret, "value")?,
            })
        }
        "bearer-token" => Some(Material::Bearer(text(secret, "token")?)),
        "basic-auth" => Some(Material::Basic {
            username: text(secret, "username")?,
            password: text(secret, "password")?,
        }),
        _ => None,
    }
}

/// `flows.api-operation`'s reader: one per process.
#[derive(Clone)]
pub struct Reader {
    db: Db,
    settings: Settings,
    emitter: Emitter,
    keys: Arc<FieldKeys>,
    metrics: Metrics,
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

/// What a read answers.
#[derive(Debug)]
pub enum Opened {
    /// The credential and the names it fills, as read in the opening transaction.
    Material {
        /// The secret.
        material: Material,
        /// Its properties.
        properties: Value,
    },
    /// Refused: the reason, the error's `cause` (`missing`, `inactive`, `no-secret`,
    /// `wrong-type`, `binding-mismatch`, `cannot-open`).
    Refused(&'static str),
}

/// An opened `oauth2-client-credentials` credential (spec p10/16 R6): its properties and the client
/// secret, held in a [`Secret`] (no `Serialize`, no `Debug` value).
pub struct OAuth2Opened {
    /// The credential's id.
    pub credential: uuid::Uuid,
    /// Its properties (`tokenUrl`, `clientId`, `scope`, `audience`, `authMethod`, `apiBaseUrl`).
    pub properties: Value,
    /// The client secret.
    pub client_secret: Secret<String>,
}

impl fmt::Debug for OAuth2Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OAuth2Opened")
    }
}

impl Reader {
    /// The reader over the tenant database.
    pub fn new(db: Db, settings: Settings, emitter: Emitter, keys: Arc<FieldKeys>) -> Self {
        Self {
            db,
            settings,
            emitter,
            keys,
            metrics: Metrics::global(),
        }
    }

    /// Opens the credential `name` of `tenant` for an API whose normalized base URL is
    /// `base_url`, in its own short transaction.
    pub async fn open(&self, tenant: &TenantScope, name: &str, base_url: &str) -> Result<Opened, kn_service::BoxError> {
        self.open_as(FLOWS_API_OPERATION, tenant, name, base_url).await
    }

    /// Opens the credential `name` through `flows.llm` (kn-dev spec p10/12 R12): the model's own
    /// credential, `api-key` or `bearer-token`, bound to the model's base URL, audited as
    /// `vault-credential.read`.
    pub async fn open_llm(
        &self,
        tenant: &TenantScope,
        name: &str,
        base_url: &str,
    ) -> Result<Opened, kn_service::BoxError> {
        self.open_as(FLOWS_LLM, tenant, name, base_url).await
    }

    async fn open_as(
        &self,
        capability: &'static str,
        tenant: &TenantScope,
        name: &str,
        base_url: &str,
    ) -> Result<Opened, kn_service::BoxError> {
        let seconds = match self.settings.tenant(tenant.id()).await {
            Ok(view) => view.u64_or(READ_AUDIT_WINDOW, 3600),
            Err(_) => self.settings.platform().u64_or(READ_AUDIT_WINDOW, 3600),
        }
        .clamp(60, 86_400);
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/api_operation"))
            .await?;
        let row = store::api_credential(&mut tx, name).await?;
        if check_for(capability, row.as_ref(), base_url).is_err() {
            return self
                .refused(tx, refusal_reason(capability, row.as_ref(), base_url), capability)
                .await;
        }
        let Some(row) = row else {
            return self.refused(tx, "missing", capability).await;
        };
        let Some(envelope) = store::tenant_envelope(&mut tx, row.id).await? else {
            return self.refused(tx, "no-secret", capability).await;
        };
        let Some(kind) = embedded_types().get(&row.credential_type) else {
            return self.refused(tx, "wrong-type", capability).await;
        };
        let Some(binding) = kind.binding_digest(&row.properties) else {
            return self.refused(tx, "binding-mismatch", capability).await;
        };
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential: row.id,
            credential_type: &row.credential_type,
            binding,
        };
        let Ok(secret) = core_vault::open(&self.keys, &slot, &envelope).await else {
            return self.refused(tx, "cannot-open", capability).await;
        };
        let Some(material) = material(&row.credential_type, &row.properties, secret.expose()) else {
            return self.refused(tx, "cannot-open", capability).await;
        };
        drop(secret);
        self.record(tx, &row, seconds, capability).await?;
        self.metrics.count(capability, "ok");
        Ok(Opened::Material {
            material,
            properties: row.properties,
        })
    }

    /// The destination check of `connectors.oauth2` (kn-dev spec p10/16 R6) without opening the
    /// secret: the credential's id and properties, or the refusal's reason.
    pub async fn check_oauth2(
        &self,
        tenant: &TenantScope,
        name: &str,
        base_url: &str,
    ) -> Result<Result<(uuid::Uuid, Value), &'static str>, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/oauth2"))
            .await?;
        let row = store::api_credential(&mut tx, name).await?;
        tx.rollback().await?;
        let facts = row.as_ref().map(|row| core_vault::oauth2::OAuth2Credential {
            credential_type: &row.credential_type,
            active: row.active,
            secret_set: row.secret_set,
            api_base_url: row.properties.get("apiBaseUrl").and_then(Value::as_str),
        });
        if let Err(reason) = core_vault::oauth2::check_destination(facts.as_ref(), base_url) {
            self.metrics.count(capabilities::CONNECTORS_OAUTH2, "refused");
            return Ok(Err(reason));
        }
        Ok(row.map(|row| (row.id, row.properties)).ok_or("missing"))
    }

    /// `connectors.oauth2` (kn-dev spec p10/16 R6): opens the `oauth2-client-credentials` credential
    /// `name` for an API whose normalized base URL is `base_url`: the type, `active`, a secret and
    /// `apiBaseUrl` equal to it are checked first. Audited through the tenant read window like
    /// [`Self::open`]; a refusal writes nothing.
    pub async fn open_oauth2(
        &self,
        tenant: &TenantScope,
        name: &str,
        base_url: &str,
    ) -> Result<Result<OAuth2Opened, &'static str>, kn_service::BoxError> {
        let seconds = match self.settings.tenant(tenant.id()).await {
            Ok(view) => view.u64_or(READ_AUDIT_WINDOW, 3600),
            Err(_) => self.settings.platform().u64_or(READ_AUDIT_WINDOW, 3600),
        }
        .clamp(60, 86_400);
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/oauth2"))
            .await?;
        let row = store::api_credential(&mut tx, name).await?;
        let facts = row.as_ref().map(|row| core_vault::oauth2::OAuth2Credential {
            credential_type: &row.credential_type,
            active: row.active,
            secret_set: row.secret_set,
            api_base_url: row.properties.get("apiBaseUrl").and_then(Value::as_str),
        });
        if let Err(reason) = core_vault::oauth2::check_destination(facts.as_ref(), base_url) {
            self.metrics.count(capabilities::CONNECTORS_OAUTH2, "refused");
            tx.rollback().await?;
            return Ok(Err(reason));
        }
        let Some(row) = row else {
            tx.rollback().await?;
            return Ok(Err("missing"));
        };
        let refuse = |reason| async move { Ok(Err(reason)) };
        let Some(envelope) = store::tenant_envelope(&mut tx, row.id).await? else {
            tx.rollback().await?;
            return refuse("no-secret").await;
        };
        let Some(binding) = embedded_types()
            .get(&row.credential_type)
            .and_then(|kind| kind.binding_digest(&row.properties))
        else {
            tx.rollback().await?;
            return refuse("binding-mismatch").await;
        };
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential: row.id,
            credential_type: &row.credential_type,
            binding,
        };
        let Ok(secret) = core_vault::open(&self.keys, &slot, &envelope).await else {
            tx.rollback().await?;
            return refuse("cannot-open").await;
        };
        let Some(client_secret) = text(secret.expose(), "clientSecret") else {
            tx.rollback().await?;
            return refuse("cannot-open").await;
        };
        drop(secret);
        self.record(tx, &row, seconds, FLOWS_API_OPERATION).await?;
        self.metrics.count(capabilities::CONNECTORS_OAUTH2, "ok");
        Ok(Ok(OAuth2Opened {
            credential: row.id,
            properties: row.properties,
            client_secret,
        }))
    }

    async fn refused(
        &self,
        tx: TenantTx<'_>,
        reason: &'static str,
        capability: &'static str,
    ) -> Result<Opened, kn_service::BoxError> {
        tx.rollback().await?;
        self.metrics.count(capability, "refused");
        Ok(Opened::Refused(reason))
    }

    /// An opened read (spec p3/05 C13, C19): `lastUsedAt` at most once a minute, the read window
    /// and its audit entries, committed through the outbox.
    async fn record(
        &self,
        mut tx: TenantTx<'_>,
        row: &ApiCredentialRow,
        seconds: u64,
        capability: &'static str,
    ) -> Result<(), kn_service::BoxError> {
        store::mark_used(&mut Tx::Tenant(&mut tx), row.id).await?;
        let (closed, read) = store::tenant_read_window(
            &mut tx,
            row.id,
            &row.name,
            capability,
            FLOWS_API_OPERATION_CONSUMER,
            PRINCIPAL,
            seconds,
        )
        .await?;
        let mut pending = Vec::new();
        if let Some(closed) = closed {
            pending.push(close(&self.emitter, &mut tx, &closed, PRINCIPAL).await?);
        }
        if let Read::Opened(opened) = read {
            pending.push(open_event(&self.emitter, &mut tx, &opened, PRINCIPAL).await?);
        }
        self.emitter.outbox().commit(tx, pending).await?;
        Ok(())
    }
}

/// The reason [`check`] refuses `row` for, `cannot-open` when it does not.
fn refusal_reason(capability: &str, row: Option<&ApiCredentialRow>, base_url: &str) -> &'static str {
    match check_for(capability, row, base_url) {
        Err(Refusal::Unavailable(reason)) => reason,
        _ => "cannot-open",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn material_follows_the_type_and_shows_nothing() {
        let key = material(
            "api-key",
            &json!({"in": "query", "name": "key", "prefix": "Token "}),
            &json!({"value": "s3cret-value"}),
        )
        .unwrap_or_else(|| unreachable!());
        let Material::ApiKey {
            header, name, prefix, ..
        } = &key
        else {
            unreachable!()
        };
        assert!(!header);
        assert_eq!(name, "key");
        assert_eq!(prefix.as_deref(), Some("Token "));
        assert_eq!(format!("{key:?}"), "Material::ApiKey");
        let basic = material(
            "basic-auth",
            &json!({}),
            &json!({"username": "svc", "password": "pw-long-enough"}),
        );
        assert!(matches!(basic, Some(Material::Basic { .. })));
        assert!(!format!("{basic:?}").contains("pw-long-enough"));
        assert!(material("webhook-secret", &json!({}), &json!({"key": "x"})).is_none());
        assert!(material("bearer-token", &json!({}), &json!({})).is_none());
    }

    #[test]
    fn filled_names_follow_in() {
        assert_eq!(
            filled_names(&json!({"in": "header", "name": "X-Key"})),
            (Some("X-Key".into()), None)
        );
        assert_eq!(
            filled_names(&json!({"in": "query", "name": "key"})),
            (None, Some("key".into()))
        );
        assert_eq!(filled_names(&json!({})), (None, None));
    }
}
