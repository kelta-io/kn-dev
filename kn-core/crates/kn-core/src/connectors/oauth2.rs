//! The OAuth 2.0 client-credentials token (kn-dev spec p10/16 R6, R9): minted by core, stored
//! sealed in `connector_token` (never cached per pod), refreshed under one per-credential
//! advisory lock so every pod shares one refresh.
//!
//! The order is the spec's: read the stored token; when it is absent or expires within
//! `connectors.oauth2.skew-seconds`, take the lock, **re-read** (another pod may have refreshed),
//! and only then call `tokenUrl` through `kn-egress`. The lock is a transaction-scoped advisory
//! lock held across that one bounded call (the connect and total limits of `apis.call.*`), the
//! single-flight R6 asks for; the token is held as a `Secret` and appears in no log, span, error
//! or record.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use core_protection::FieldKeys;
use core_protection::vault::VaultScope;
use core_vault::oauth2::{self as pure, DEFAULT_MAX_TTL_SECONDS, DEFAULT_SKEW_SECONDS, RESPONSE_CAP};
use core_vault::{Slot, capabilities};
use http::{HeaderName, HeaderValue, Method};
use kn_config::Secret;
use kn_db::{Db, NodeBinding, TenantScope};
use kn_egress::{Egress, EgressError, Limits, Request};
use kn_settings::Settings;
use serde_json::{Value, json};

use crate::api_calls::caller::{CONNECT_TIMEOUT, policy};
use crate::vault::api_operation::Reader;
use crate::vault::embedded_types;

/// `connectors.oauth2.skew-seconds`.
pub const SKEW: &str = "connectors.oauth2.skew-seconds";
/// `connectors.oauth2.max-ttl-seconds`.
pub const MAX_TTL: &str = "connectors.oauth2.max-ttl-seconds";
/// `apis.call.default-timeout-seconds`, the token call's total limit.
const TOTAL: &str = "apis.call.default-timeout-seconds";

/// Why a token could not be had: the `cause` of `Connector.CredentialUnavailable` or the
/// transport's own name. Static text only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The credential cannot be used: the reason (`missing`, `inactive`, `no-secret`, ...).
    Credential(&'static str),
    /// The token endpoint answered `400`/`401`: the client is not accepted (R9 `REJECTED`).
    Rejected,
    /// The endpoint is blocked by the egress policy.
    Blocked,
    /// No connection, or a TLS failure.
    Unreachable,
    /// The endpoint did not answer in time.
    Timeout,
    /// The answer is not a bearer token.
    Malformed(&'static str),
    /// The database or the key ring failed.
    Internal,
}

/// The minter: one per process.
#[derive(Clone)]
pub struct Minter {
    db: Db,
    settings: Settings,
    egress: Arc<Egress>,
    reader: Reader,
    keys: Arc<FieldKeys>,
    metrics: Metrics,
}

#[derive(Clone)]
struct Metrics(opentelemetry::metrics::Counter<u64>);

impl Metrics {
    fn global() -> Self {
        Self(
            opentelemetry::global::meter("kn-core")
                .u64_counter("kn.connector.token.refreshes")
                .with_description("OAuth 2.0 token refreshes by outcome (kn-dev spec p10/16 R41).")
                .build(),
        )
    }

    fn count(&self, outcome: &'static str) {
        self.0.add(1, &[opentelemetry::KeyValue::new("outcome", outcome)]);
    }
}

impl std::fmt::Debug for Minter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Minter").finish_non_exhaustive()
    }
}

fn internal(error: impl std::fmt::Display) -> Refused {
    tracing::warn!(error = %error, "an OAuth 2.0 token could not be stored or read");
    Refused::Internal
}

fn egress_refused(error: EgressError) -> Refused {
    match error {
        EgressError::Blocked(_) => Refused::Blocked,
        EgressError::Timeout => Refused::Timeout,
        EgressError::TooLarge => Refused::Malformed("token-response-too-large"),
        _ => Refused::Unreachable,
    }
}

/// The stored token of `credential`, as `(envelope, seconds until expiry)`.
async fn stored(tx: &mut kn_db::TenantTx<'_>, credential: uuid::Uuid) -> Result<Option<(Vec<u8>, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT envelope, EXTRACT(EPOCH FROM expires_at)::bigint FROM connector_token \
         WHERE tenant_id = $1 AND credential_id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(credential)
    .fetch_optional(tx.conn())
    .await
}

impl Minter {
    /// The minter over the process's guarded client and the credential reader.
    pub fn new(db: Db, settings: Settings, egress: Arc<Egress>, reader: Reader, keys: Arc<FieldKeys>) -> Self {
        Self {
            db,
            settings,
            egress,
            reader,
            keys,
            metrics: Metrics::global(),
        }
    }

    /// The access token for the credential `name`, valid for an API at `base_url`: the stored one,
    /// or one minted under the lock (R6).
    pub async fn token(&self, tenant: &TenantScope, name: &str, base_url: &str) -> Result<Secret<String>, Refused> {
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform());
        let skew = view.u64_or(SKEW, DEFAULT_SKEW_SECONDS);
        let max_ttl = view.u64_or(MAX_TTL, DEFAULT_MAX_TTL_SECONDS);
        let now = jiff::Timestamp::now().as_second();
        // The destination check and the credential's identity come first: a stored token of a
        // credential that no longer matches its API is never handed out.
        let (credential, properties) = self
            .reader
            .check_oauth2(tenant, name, base_url)
            .await
            .map_err(internal)?
            .map_err(Refused::Credential)?;
        let kind = embedded_types()
            .get(capabilities::OAUTH2_TYPE)
            .ok_or(Refused::Internal)?;
        let binding = kind.binding_digest(&properties).ok_or(Refused::Internal)?;
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential,
            credential_type: capabilities::OAUTH2_TYPE,
            binding,
        };
        // (1) the cheap path: a stored token that is not about to expire.
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/oauth2"))
            .await
            .map_err(internal)?;
        if let Some(token) = self.fresh(&mut tx, &slot, now, skew).await? {
            tx.commit().await.map_err(internal)?;
            self.metrics.count("stored");
            return Ok(token);
        }
        tx.rollback().await.map_err(internal)?;
        // (2) the lock, a re-read, and only then the call.
        let mut tx = self
            .db
            .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/oauth2"))
            .await
            .map_err(internal)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("connector-token:{}:{credential}", tenant.id()))
            .execute(tx.conn())
            .await
            .map_err(internal)?;
        if let Some(token) = self.fresh(&mut tx, &slot, now, skew).await? {
            tx.commit().await.map_err(internal)?;
            self.metrics.count("shared");
            return Ok(token);
        }
        // The secret is opened only now, under the lock: a token that is still good opens none.
        let opened = match self.reader.open_oauth2(tenant, name, base_url).await {
            Ok(Ok(opened)) => opened,
            Ok(Err(reason)) => {
                tx.rollback().await.map_err(internal)?;
                return Err(Refused::Credential(reason));
            }
            Err(error) => {
                tx.rollback().await.map_err(internal)?;
                return Err(internal(error));
            }
        };
        let minted = match self.mint(&view, &opened.properties, &opened.client_secret).await {
            Ok(minted) => minted,
            Err(refused) => {
                tx.rollback().await.map_err(internal)?;
                self.metrics.count("failed");
                return Err(refused);
            }
        };
        let expires_at = pure::expires_at(now, minted.expires_in, max_ttl);
        let sealed = core_vault::seal(
            &self.keys,
            &slot,
            &Secret::new(json!({"accessToken": minted.access_token.expose()})),
            65_536,
        )
        .await
        .map_err(internal)?;
        sqlx::query(
            "INSERT INTO connector_token (tenant_id, credential_id, envelope, kid, expires_at) \
             VALUES ($1, $2, $3, $4, to_timestamp($5)) \
             ON CONFLICT (tenant_id, credential_id) DO UPDATE \
             SET envelope = EXCLUDED.envelope, kid = EXCLUDED.kid, expires_at = EXCLUDED.expires_at, created_at = now()",
        )
        .bind(tenant.id().as_uuid())
        .bind(credential)
        .bind(sealed.envelope.as_slice())
        .bind(sealed.dek.bytes().as_slice())
        .bind(expires_at)
        .execute(tx.conn())
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        self.metrics.count("minted");
        Ok(minted.access_token)
    }

    /// The stored token when it is not about to expire.
    async fn fresh(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        slot: &Slot<'_>,
        now: i64,
        skew: u64,
    ) -> Result<Option<Secret<String>>, Refused> {
        let Some((envelope, expires_at)) = stored(tx, slot.credential).await.map_err(internal)? else {
            return Ok(None);
        };
        if pure::needs_refresh(Some(expires_at), now, skew) {
            return Ok(None);
        }
        // An envelope that does not open (a rotated key, a changed binding) is a missing token.
        let Ok(value) = core_vault::open(&self.keys, slot, &envelope).await else {
            return Ok(None);
        };
        Ok(value
            .expose()
            .get("accessToken")
            .and_then(Value::as_str)
            .map(|token| Secret::new(token.to_owned())))
    }

    /// `POST tokenUrl` with `grant_type=client_credentials` (R6).
    async fn mint(
        &self,
        view: &kn_settings::View,
        properties: &Value,
        client_secret: &Secret<String>,
    ) -> Result<pure::Token, Refused> {
        let text = |name: &str| properties.get(name).and_then(Value::as_str);
        let url = text("tokenUrl")
            .and_then(|u| url::Url::parse(u).ok())
            .ok_or(Refused::Credential("binding-mismatch"))?;
        let client_id = text("clientId").ok_or(Refused::Credential("binding-mismatch"))?;
        let post = text("authMethod") == Some("client_secret_post");
        let form = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "client_credentials");
            if let Some(scope) = text("scope").filter(|s| !s.is_empty()) {
                form.append_pair("scope", scope);
            }
            if let Some(audience) = text("audience").filter(|s| !s.is_empty()) {
                form.append_pair("audience", audience);
            }
            if post {
                form.append_pair("client_id", client_id);
                form.append_pair("client_secret", client_secret.expose());
            }
            form.finish()
        };
        let mut request = Request::new(Method::POST, url)
            .header(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-www-form-urlencoded"),
            )
            .header(http::header::ACCEPT, HeaderValue::from_static("application/json"))
            .body(form.into_bytes());
        if !post {
            let pair = base64::engine::general_purpose::STANDARD.encode(format!(
                "{}:{}",
                url::form_urlencoded::byte_serialize(client_id.as_bytes()).collect::<String>(),
                url::form_urlencoded::byte_serialize(client_secret.expose().as_bytes()).collect::<String>()
            ));
            request = request
                .secret_header(
                    HeaderName::from_static("authorization"),
                    &Secret::new(format!("Basic {pair}")),
                )
                .map_err(egress_refused)?;
        }
        let platform = self.settings.platform();
        let policy = policy(&platform).ok_or(Refused::Blocked)?;
        let limits = Limits {
            connect: Duration::from_millis(view.u64_or(CONNECT_TIMEOUT, 5000).clamp(100, 30_000)),
            total: Duration::from_secs(view.u64_or(TOTAL, 30).clamp(1, 120)),
            max_body: RESPONSE_CAP,
        };
        let answer = self
            .egress
            .send(&policy, request, limits)
            .await
            .map_err(egress_refused)?;
        match answer.status.as_u16() {
            200 => pure::parse_token(&answer.body).map_err(|error| Refused::Malformed(error.cause())),
            400 | 401 => Err(Refused::Rejected),
            _ => Err(Refused::Unreachable),
        }
    }

    /// R9: the credential test. A token is requested and discarded; `Ok` is `PASSED`.
    pub async fn test(&self, tenant: &TenantScope, name: &str, base_url: &str) -> Result<(), Refused> {
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform());
        let opened = self
            .reader
            .open_oauth2(tenant, name, base_url)
            .await
            .map_err(internal)?
            .map_err(Refused::Credential)?;
        self.mint(&view, &opened.properties, &opened.client_secret)
            .await
            .map(|_| ())
    }
}
