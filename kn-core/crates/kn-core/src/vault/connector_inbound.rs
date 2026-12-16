//! The verify-only capability `connectors.inbound` and its self-test twin (kn-dev spec p10/16
//! R24, R38). The receiver hands over the headers the connector names and the raw body; the vault
//! answers [`Verdict`], never the key. Only a verified delivery writes (`lastUsedAt`, at most once
//! a minute); a refusal writes nothing and counts.

use std::sync::Arc;

use core_metadata::store::Tx;
use core_protection::FieldKeys;
use core_protection::vault::VaultScope;
use core_vault::Slot;
use core_vault::capabilities::{
    self, CONNECTORS_INBOUND, CONNECTORS_INBOUND_SELFTEST, Encoding, Format, HeaderNames, Inbound, Refusal, Scheme,
    SignedPayload, Verification, WEBHOOK_SECRET_TYPE,
};
use kn_db::{Db, TenantScope};
use serde_json::Value;

use super::capability::Metrics;
use super::embedded_types;
use super::store::{self, WebhookCredential};

/// What a verification came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Verified: recorded.
    Verified,
    /// No key matched: nothing written.
    Signature,
    /// The credential cannot verify (not the signature): the reason, for the log.
    Unavailable(&'static str),
}

/// The material the receiver hands over (R21 c).
pub struct Material<'a> {
    /// The connector's `inbound.scheme`.
    pub scheme: Scheme,
    /// The signature header's values.
    pub signature: &'a [&'a [u8]],
    /// The timestamp header's values.
    pub timestamp: &'a [&'a [u8]],
    /// The `webhook-id` header's values (Standard Webhooks).
    pub id: &'a [&'a [u8]],
    /// The accepted clock difference.
    pub tolerance: u64,
    /// The raw body.
    pub body: &'a [u8],
}

/// The capability, one per process.
#[derive(Clone)]
pub struct Capability {
    db: Db,
    keys: Arc<FieldKeys>,
    metrics: Metrics,
}

impl std::fmt::Debug for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capability").finish_non_exhaustive()
    }
}

fn usable<'c>(
    connector: &str,
    credential: Option<&'c WebhookCredential>,
) -> Result<&'c WebhookCredential, &'static str> {
    let credential = credential.ok_or("the connector's secret does not exist")?;
    if credential.credential_type != WEBHOOK_SECRET_TYPE {
        return Err("the connector's secret is not a connector-webhook-secret");
    }
    if !credential.active {
        return Err("the connector's secret is inactive");
    }
    if credential.properties.get("connector").and_then(Value::as_str) != Some(connector) {
        return Err("the connector's secret is bound to another connector");
    }
    if !credential.secret_set {
        return Err("the connector's secret has no secret");
    }
    Ok(credential)
}

fn format_of(properties: &Value) -> (Encoding, SignedPayload) {
    let encoding = match properties.get("encoding").and_then(Value::as_str) {
        Some("base64") => Encoding::Base64,
        _ => Encoding::Hex,
    };
    let signed = match properties.get("signedPayload").and_then(Value::as_str) {
        Some("timestamp.body") => SignedPayload::TimestampBody,
        _ => SignedPayload::Body,
    };
    (encoding, signed)
}

impl Capability {
    /// The capability over the tenant database and the key ring.
    pub fn new(db: Db, keys: Arc<FieldKeys>) -> Self {
        Self {
            db,
            keys,
            metrics: Metrics::global(),
        }
    }

    /// `connectors.inbound` (R24).
    pub async fn verify(
        &self,
        tenant: &TenantScope,
        connector: &str,
        secret: &str,
        material: &Material<'_>,
    ) -> Result<Verdict, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/connector-inbound"))
            .await?;
        let credential = store::webhook_credential(&mut Tx::Tenant(&mut tx), secret).await?;
        let credential = match usable(connector, credential.as_ref()) {
            Ok(credential) => credential.clone(),
            Err(reason) => {
                self.metrics.count(CONNECTORS_INBOUND, "refused");
                return Ok(Verdict::Unavailable(reason));
            }
        };
        let Some(envelope) = store::tenant_envelope(&mut tx, credential.id).await? else {
            self.metrics.count(CONNECTORS_INBOUND, "refused");
            return Ok(Verdict::Unavailable("the connector's secret has no secret"));
        };
        let Some(binding) = embedded_types()
            .get(WEBHOOK_SECRET_TYPE)
            .and_then(|kind| kind.binding_digest(&credential.properties))
        else {
            self.metrics.count(CONNECTORS_INBOUND, "refused");
            return Ok(Verdict::Unavailable("the credential's binding does not normalize"));
        };
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential: credential.id,
            credential_type: WEBHOOK_SECRET_TYPE,
            binding,
        };
        let (encoding, signed) = format_of(&credential.properties);
        let input = Inbound {
            scheme: material.scheme,
            encoding,
            signed,
            signature: material.signature,
            timestamp: material.timestamp,
            id: material.id,
            now: jiff::Timestamp::now().as_second(),
            tolerance: material.tolerance,
            body: material.body,
        };
        match capabilities::connectors_inbound(&self.keys, &slot, &envelope, &input).await {
            Verification::Verified => {}
            Verification::Refused(refusal) => {
                tx.rollback().await?;
                self.metrics.count(CONNECTORS_INBOUND, "refused");
                return Ok(match refusal {
                    Refusal::Signature => Verdict::Signature,
                    Refusal::Unavailable(reason) => Verdict::Unavailable(reason),
                });
            }
        }
        store::mark_used(&mut Tx::Tenant(&mut tx), credential.id).await?;
        tx.commit().await?;
        self.metrics.count(CONNECTORS_INBOUND, "ok");
        Ok(Verdict::Verified)
    }

    /// `connectors.inbound-selftest` (R38): the headers of a signed message for `body`, in the
    /// connector's own scheme. The key stays in the vault.
    pub async fn sign(
        &self,
        tenant: &TenantScope,
        connector: &str,
        secret: &str,
        scheme: Scheme,
        names: HeaderNames<'_>,
        body: &[u8],
    ) -> Result<Vec<(String, String)>, &'static str> {
        const DB: &str = "the database is unavailable";
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/connector-inbound"))
            .await
            .map_err(|_| DB)?;
        let credential = store::webhook_credential(&mut Tx::Tenant(&mut tx), secret)
            .await
            .map_err(|_| DB)?;
        let credential = usable(connector, credential.as_ref())?.clone();
        let envelope = store::tenant_envelope(&mut tx, credential.id)
            .await
            .map_err(|_| DB)?
            .ok_or("the connector's secret has no secret")?;
        tx.rollback().await.map_err(|_| DB)?;
        let binding = embedded_types()
            .get(WEBHOOK_SECRET_TYPE)
            .and_then(|kind| kind.binding_digest(&credential.properties))
            .ok_or("the credential's binding does not normalize")?;
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential: credential.id,
            credential_type: WEBHOOK_SECRET_TYPE,
            binding,
        };
        let (encoding, signed) = format_of(&credential.properties);
        self.metrics.count(CONNECTORS_INBOUND_SELFTEST, "ok");
        capabilities::connectors_inbound_selftest(
            &self.keys,
            &slot,
            &envelope,
            Format {
                scheme,
                encoding,
                signed,
            },
            names,
            jiff::Timestamp::now().as_second(),
            body,
        )
        .await
        .map(|signed| signed.headers)
        .map_err(|refusal| match refusal {
            Refusal::Unavailable(reason) => reason,
            Refusal::Signature => "the secret cannot sign",
        })
    }
}
