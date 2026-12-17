//! The `notify.relay` read capability (kn-dev spec p5/12 C7): kn-notify's login to a tenant's own
//! SMTP relay. p3/05 C13's shape for a tenant credential: the request names the tenant only
//! (`{"tenantId": "<uuid>"}`), never a credential. In one `TenantTx` of that tenant, core:
//!
//! 1. refuses a tenant that is unknown or not `ACTIVE`;
//! 2. reads the tenant's effective `notify.relay.host` and `notify.relay.credential`, and refuses
//!    when either is unset;
//! 3. opens the tenant credential that setting names, only if it exists, is active, is of type
//!    `smtp-login` and has a secret whose envelope opens;
//! 4. checks the credential's normalized `host` is the normalized `notify.relay.host`.
//!
//! Steps 1–3 refuse `CREDENTIAL_UNAVAILABLE`, step 4 `CREDENTIAL_BINDING_MISMATCH`. The answer is
//! p3/05 C14's (`credential`, `credentialType`, `properties`, `secret`). A read sets `lastUsedAt`
//! (at most once a minute), counts `kn_vault_reads_total{capability="notify.relay",outcome}` and
//! is audited `vault-credential.read` in the tenant through the coalescing window per credential,
//! capability, consumer (`kn-notify`) and principal (`system`) of p3/05 C19, closed by
//! [`super::config_git::close_windows`] with the tenant's other windows.

use core_metadata::store::Tx;
use core_protection::vault::VaultScope;
use core_vault::{CredentialTypes, Slot};
use kn_db::{TenantId, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

use super::VaultState;
use super::capability::{BINDING_MISMATCH, NOTIFY, READ_AUDIT_WINDOW, Refusal, SMTP_LOGIN, UNAVAILABLE};
use super::config_git::{close, open_event};
use super::store::{self, Read};

/// The capability's key.
pub const NOTIFY_RELAY: &str = "notify.relay";
/// The tenant setting naming its credential.
pub const RELAY_CREDENTIAL: &str = "notify.relay.credential";
/// The relay host the credential must be bound to.
pub const RELAY_HOST: &str = "notify.relay.host";
/// The window's principal: kn-notify reads for no user.
const PRINCIPAL: &str = "system";

/// The request body: exactly `{"tenantId": "<uuid>"}`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Request {
    tenant_id: Uuid,
}

impl Request {
    /// The body, or `None` for any other shape.
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        // An object only: serde would also take a one-element array for the struct.
        let value: Value = serde_json::from_slice(body).ok()?;
        value.is_object().then(|| serde_json::from_value(value).ok()).flatten()
    }
}

const fn refused(code: &'static str, reason: &'static str) -> Refusal {
    Refusal { code, reason }
}

/// The tenant credential row the capability reads.
pub(crate) struct Row {
    id: Uuid,
    name: String,
    credential_type: String,
    active: bool,
    properties: Value,
}

async fn by_name(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Row>, sqlx::Error> {
    let row: Option<(Uuid, String, String, bool, Value)> = sqlx::query_as(
        "SELECT id, name, credential_type, active, properties FROM credential WHERE tenant_id = $1 AND name = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(id, name, credential_type, active, properties)| Row {
        id,
        name,
        credential_type,
        active,
        properties,
    }))
}

/// Steps 3 (before the secret) and 4: the row, its type, `active` and the binding to `host`.
pub(crate) fn check(
    types: &CredentialTypes,
    host: &str,
    row: Option<&Row>,
) -> Result<core_vault::BindingDigest, Refusal> {
    let Some(row) = row else {
        return Err(refused(UNAVAILABLE, "the named credential does not exist"));
    };
    if row.credential_type != SMTP_LOGIN {
        return Err(refused(UNAVAILABLE, "the named credential is not smtp-login"));
    }
    if !row.active {
        return Err(refused(UNAVAILABLE, "the named credential is inactive"));
    }
    let Some(kind) = types.get(SMTP_LOGIN) else {
        return Err(refused(UNAVAILABLE, "the smtp-login type is not in the catalog"));
    };
    let Some(bound) = kind.binding_digest(&row.properties) else {
        return Err(refused(UNAVAILABLE, "the credential's binding does not normalize"));
    };
    match kind.binding_digest(&json!({ "host": host })) {
        Some(wanted) if wanted == bound => Ok(bound),
        _ => Err(refused(
            BINDING_MISMATCH,
            "the credential's host is not notify.relay.host",
        )),
    }
}

/// The read of C7 for `request`.
pub(crate) async fn read(
    state: &VaultState,
    request: &Request,
) -> Result<Result<Value, Refusal>, kn_service::BoxError> {
    let Some(tenant) = TenantId::from_uuid(request.tenant_id)
        .ok()
        .and_then(|id| state.tenants.get(id))
    else {
        return Ok(Err(refused(UNAVAILABLE, "the tenant is unknown")));
    };
    if !tenant.is_routable() {
        return Ok(Err(refused(UNAVAILABLE, "the tenant is not active")));
    }
    // Checked: the token, the body and an ACTIVE tenant (kn-dev spec p5/17 C5).
    kn_telemetry::tenant::record(&tracing::Span::current(), tenant.id.as_uuid());
    let view = state.settings.tenant(tenant.id).await?;
    let text = |key: &str| view.get::<Option<String>>(key).ok().flatten().filter(|v| !v.is_empty());
    let (Some(host), Some(name)) = (text(RELAY_HOST), text(RELAY_CREDENTIAL)) else {
        return Ok(Err(refused(
            UNAVAILABLE,
            "notify.relay.host or notify.relay.credential is unset",
        )));
    };
    let seconds = state
        .settings
        .platform()
        .u64_or(READ_AUDIT_WINDOW, 3600)
        .clamp(60, 86_400);
    let scope = tenant.scope();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/relay"))
        .await?;
    let row = by_name(&mut tx, &name).await?;
    let binding = match check(state.types, &host, row.as_ref()) {
        Ok(binding) => binding,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let Some(row) = row else {
        return Ok(Err(refused(UNAVAILABLE, "the named credential does not exist")));
    };
    let mut owner = Tx::Tenant(&mut tx);
    let Some(envelope) = store::envelope(&mut owner, row.id).await? else {
        return Ok(Err(refused(UNAVAILABLE, "the named credential has no secret")));
    };
    let slot = Slot {
        scope: VaultScope::Tenant(tenant.id.as_uuid()),
        credential: row.id,
        credential_type: SMTP_LOGIN,
        binding,
    };
    let Ok(secret) = core_vault::open(&state.keys, &slot, &envelope).await else {
        return Ok(Err(refused(UNAVAILABLE, "the credential's envelope does not open")));
    };
    store::mark_used(&mut owner, row.id).await?;
    let (closed, read) =
        store::tenant_read_window(&mut tx, row.id, &row.name, NOTIFY_RELAY, NOTIFY, PRINCIPAL, seconds).await?;
    let mut pending = Vec::new();
    if let Some(closed) = closed {
        pending.push(close(&state.emitter, &mut tx, &closed, PRINCIPAL).await?);
    }
    if let Read::Opened(opened) = read {
        pending.push(open_event(&state.emitter, &mut tx, &opened, PRINCIPAL).await?);
    }
    state.emitter.outbox().commit(tx, pending).await?;
    let answer = json!({
        "credential": row.name,
        "credentialType": row.credential_type,
        "properties": row.properties,
        "secret": secret.expose(),
    });
    drop(secret);
    Ok(Ok(answer))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn types() -> CredentialTypes {
        let mut set = core_modules::seed::modules().unwrap().to_vec();
        set.push(crate::testing::kn_notify());
        super::super::types_of(&set).unwrap()
    }

    fn row(kind: &str, active: bool, host: &str) -> Row {
        Row {
            id: Uuid::nil(),
            name: "relay".into(),
            credential_type: kind.into(),
            active,
            properties: json!({"host": host, "username": "mailer"}),
        }
    }

    #[test]
    fn the_checks_refuse_in_order() {
        let types = types();
        assert!(
            check(
                &types,
                "Smtp.Example.COM.",
                Some(&row(SMTP_LOGIN, true, "smtp.example.com"))
            )
            .is_ok()
        );
        let code = |row: Option<&Row>| check(&types, "smtp.example.com", row).unwrap_err().code;
        assert_eq!(code(None), UNAVAILABLE);
        assert_eq!(code(Some(&row("github-token", true, "smtp.example.com"))), UNAVAILABLE);
        assert_eq!(code(Some(&row(SMTP_LOGIN, false, "smtp.example.com"))), UNAVAILABLE);
        assert_eq!(
            code(Some(&row(SMTP_LOGIN, true, "other.example.com"))),
            BINDING_MISMATCH
        );
    }

    #[test]
    fn the_request_names_the_tenant_only() {
        let id = Uuid::now_v7();
        assert_eq!(
            Request::parse(json!({"tenantId": id}).to_string().as_bytes())
                .unwrap()
                .tenant_id,
            id
        );
        for bad in [
            json!({}),
            json!({"tenantId": "not-a-uuid"}),
            json!({"tenantId": id, "credential": "other"}),
            json!([id]),
        ] {
            assert!(Request::parse(bad.to_string().as_bytes()).is_none(), "{bad}");
        }
    }
}
