//! The `identity.oidc-client` read capability (kn-dev spec p5/06 C3): the client secret of a
//! tenant's OpenID Provider, for kn-identity's token request. A security path
//! (`.github/security-paths.yaml`). p3/05 C13's shape for a tenant credential: the request names
//! the tenant and an `oidc-providers` row (`{"tenantId": "<uuid>", "provider": "<name>"}`), never a
//! credential. In one `TenantTx` of that tenant, core:
//!
//! 1. refuses a tenant that is unknown or not `ACTIVE`;
//! 2. reads the provider row by `name` and refuses when it is missing or not ready (no
//!    `discoveredAt`);
//! 3. refuses unless some enabled `oidc` method names it (a provider no method offers is never
//!    opened);
//! 4. opens the credential the row's `credential` names, only if it is active, of type
//!    `oidc-client` and has a secret whose envelope opens;
//! 5. checks the credential's normalized `issuer` and `clientId` equal the row's.
//!
//! Steps 1–4 refuse `CREDENTIAL_UNAVAILABLE`, step 5 `CREDENTIAL_BINDING_MISMATCH`. The answer is
//! p3/05 C14's (`credential`, `credentialType`, `properties`, `secret`), `no-store`, logged by no
//! layer. A read sets `lastUsedAt` (at most once a minute), counts
//! `kn_vault_reads_total{capability="identity.oidc-client",outcome}` and is audited
//! `vault-credential.read` in the tenant through the read window per credential, capability,
//! consumer (`kn-identity`) and principal (`system`) of p3/05 C19, closed with the tenant's other
//! windows.

use core_metadata::store::Tx;
use core_protection::vault::VaultScope;
use core_vault::{CredentialTypes, Slot};
use kn_db::{TenantId, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

use super::VaultState;
use super::capability::{BINDING_MISMATCH, READ_AUDIT_WINDOW, Refusal, UNAVAILABLE};
use super::config_git::{close, open_event};
use super::store::{self, Read};

/// The capability's key.
pub const OIDC_CLIENT: &str = "identity.oidc-client";
/// The credential type the provider's credential must have.
pub const CREDENTIAL_TYPE: &str = core_metadata::oidc_providers::CREDENTIAL_TYPE;
/// The consumer the read window names.
pub const IDENTITY: &str = "kn-identity";
/// The window's principal: kn-identity reads for no user.
const PRINCIPAL: &str = "system";

/// The request body: exactly `{"tenantId": "<uuid>", "provider": "<name>"}`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Request {
    tenant_id: Uuid,
    provider: String,
}

impl Request {
    /// The body, or `None` for any other shape (a provider name off the natural key's pattern
    /// included).
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        // An object only: serde would also take a two-element array for the struct.
        let value: Value = serde_json::from_slice(body).ok()?;
        let request: Self = value
            .is_object()
            .then(|| serde_json::from_value(value).ok())
            .flatten()?;
        name_ok(&request.provider).then_some(request)
    }
}

/// `^[a-z][a-z0-9-]*$`, 1–63 characters: `oidc-providers.name`.
fn name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 63
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

const fn refused(code: &'static str, reason: &'static str) -> Refusal {
    Refusal { code, reason }
}

/// The provider row the capability reads.
pub(crate) struct Provider {
    issuer: String,
    client_id: String,
    credential: String,
    ready: bool,
    offered: bool,
}

/// The tenant credential row the capability reads.
pub(crate) struct Row {
    id: Uuid,
    name: String,
    credential_type: String,
    active: bool,
    properties: Value,
}

async fn provider(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Provider>, sqlx::Error> {
    let row: Option<(String, String, String, bool, bool)> = sqlx::query_as(
        "SELECT p.issuer, p.client_id, p.credential, p.discovered_at IS NOT NULL, \
         EXISTS (SELECT 1 FROM auth_method m WHERE m.tenant_id = p.tenant_id AND m.kind = 'oidc' \
                 AND m.provider = p.name AND m.enabled) \
         FROM oidc_provider p WHERE p.tenant_id = $1 AND p.name = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(issuer, client_id, credential, ready, offered)| Provider {
        issuer,
        client_id,
        credential,
        ready,
        offered,
    }))
}

async fn credential(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Row>, sqlx::Error> {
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

/// Steps 2 and 3: the provider is there, ready and offered by an enabled `oidc` method.
pub(crate) fn admit(provider: Option<&Provider>) -> Result<&Provider, Refusal> {
    let Some(provider) = provider else {
        return Err(refused(UNAVAILABLE, "the provider does not exist"));
    };
    if !provider.ready {
        return Err(refused(UNAVAILABLE, "the provider is not ready"));
    }
    if !provider.offered {
        return Err(refused(UNAVAILABLE, "no enabled oidc method names the provider"));
    }
    Ok(provider)
}

/// Steps 4 (before the secret) and 5: the row, its type, `active` and the binding to the
/// provider's `issuer` and `clientId`.
pub(crate) fn check(
    types: &CredentialTypes,
    provider: &Provider,
    row: Option<&Row>,
) -> Result<core_vault::BindingDigest, Refusal> {
    let Some(row) = row else {
        return Err(refused(UNAVAILABLE, "the named credential does not exist"));
    };
    if row.credential_type != CREDENTIAL_TYPE {
        return Err(refused(UNAVAILABLE, "the named credential is not oidc-client"));
    }
    if !row.active {
        return Err(refused(UNAVAILABLE, "the named credential is inactive"));
    }
    let Some(kind) = types.get(CREDENTIAL_TYPE) else {
        return Err(refused(UNAVAILABLE, "the oidc-client type is not in the catalog"));
    };
    let Some(bound) = kind.binding_digest(&row.properties) else {
        return Err(refused(UNAVAILABLE, "the credential's binding does not normalize"));
    };
    match kind.binding_digest(&json!({ "issuer": provider.issuer, "clientId": provider.client_id })) {
        Some(wanted) if wanted == bound => Ok(bound),
        _ => Err(refused(
            BINDING_MISMATCH,
            "the credential's issuer or clientId is not the provider's",
        )),
    }
}

/// The read of C3 for `request`.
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
    let seconds = state
        .settings
        .platform()
        .u64_or(READ_AUDIT_WINDOW, 3600)
        .clamp(60, 86_400);
    let scope = tenant.scope();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/oidc_client"))
        .await?;
    let found = provider(&mut tx, &request.provider).await?;
    let provider = match admit(found.as_ref()) {
        Ok(provider) => provider,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let row = credential(&mut tx, &provider.credential).await?;
    let binding = match check(state.types, provider, row.as_ref()) {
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
        credential_type: CREDENTIAL_TYPE,
        binding,
    };
    let Ok(secret) = core_vault::open(&state.keys, &slot, &envelope).await else {
        return Ok(Err(refused(UNAVAILABLE, "the credential's envelope does not open")));
    };
    store::mark_used(&mut owner, row.id).await?;
    let (closed, read) =
        store::tenant_read_window(&mut tx, row.id, &row.name, OIDC_CLIENT, IDENTITY, PRINCIPAL, seconds).await?;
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
        let set = core_modules::seed::modules().unwrap().to_vec();
        super::super::types_of(&set).unwrap()
    }

    fn provider(ready: bool, offered: bool) -> Provider {
        Provider {
            issuer: "https://idp.example.com/realms/acme".into(),
            client_id: "kelta".into(),
            credential: "acme-client".into(),
            ready,
            offered,
        }
    }

    fn row(kind: &str, active: bool, issuer: &str, client_id: &str) -> Row {
        Row {
            id: Uuid::nil(),
            name: "acme-client".into(),
            credential_type: kind.into(),
            active,
            properties: json!({"issuer": issuer, "clientId": client_id}),
        }
    }

    #[test]
    fn the_checks_refuse_in_order() {
        let types = types();
        let issuer = "https://idp.example.com/realms/acme";
        assert_eq!(admit(None).err().unwrap().code, UNAVAILABLE);
        assert_eq!(admit(Some(&provider(false, true))).err().unwrap().code, UNAVAILABLE);
        assert_eq!(admit(Some(&provider(true, false))).err().unwrap().code, UNAVAILABLE);
        let ready = provider(true, true);
        assert!(admit(Some(&ready)).is_ok());
        assert!(check(&types, &ready, Some(&row(CREDENTIAL_TYPE, true, issuer, "kelta"))).is_ok());
        let code = |row: Option<&Row>| check(&types, &ready, row).unwrap_err().code;
        assert_eq!(code(None), UNAVAILABLE);
        assert_eq!(code(Some(&row("github-token", true, issuer, "kelta"))), UNAVAILABLE);
        assert_eq!(code(Some(&row(CREDENTIAL_TYPE, false, issuer, "kelta"))), UNAVAILABLE);
        assert_eq!(
            code(Some(&row(
                CREDENTIAL_TYPE,
                true,
                "https://idp.example.com/realms/other",
                "kelta"
            ))),
            BINDING_MISMATCH
        );
        assert_eq!(
            code(Some(&row(CREDENTIAL_TYPE, true, issuer, "other"))),
            BINDING_MISMATCH
        );
    }

    #[test]
    fn the_request_names_the_tenant_and_provider_only() {
        let id = Uuid::now_v7();
        let parsed = Request::parse(json!({"tenantId": id, "provider": "acme"}).to_string().as_bytes()).unwrap();
        assert_eq!((parsed.tenant_id, parsed.provider.as_str()), (id, "acme"));
        for bad in [
            json!({}),
            json!({"tenantId": id}),
            json!({"provider": "acme"}),
            json!({"tenantId": "not-a-uuid", "provider": "acme"}),
            json!({"tenantId": id, "provider": "Acme"}),
            json!({"tenantId": id, "provider": ""}),
            json!({"tenantId": id, "provider": "acme", "credential": "other"}),
            json!([id, "acme"]),
        ] {
            assert!(Request::parse(bad.to_string().as_bytes()).is_none(), "{bad}");
        }
    }
}
