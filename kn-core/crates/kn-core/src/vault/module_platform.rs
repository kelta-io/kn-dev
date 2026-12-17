//! The `module.platform-credential` read capability (kn-dev spec p5/17 C18): a distribution
//! module's read of one platform credential of a type it owns. **Security path** (CODEOWNERS;
//! kn-dev CLAUDE.md rule 10). Generic: no source here names a module, so the next distribution
//! module that keeps its own platform credential needs no change.
//!
//! The request names the module and the credential (`{"module": "<id>", "credential": "<name>"}`,
//! nothing else). In one `PlatformTx`, core opens the platform credential `credential` only when:
//!
//! 1. `module` has a non-withdrawn distribution version in the platform registry (read per call:
//!    a withdrawal holds on the next read on every replica);
//! 2. the credential exists, is active and has a secret;
//! 3. its type is in the platform's catalog, allows the `platform` scope, and its `owner` is
//!    `module:<module>`;
//! 4. its binding normalizes and its envelope opens.
//!
//! Anything else is `404 NOT_FOUND` with one detail, so a caller learns nothing about another
//! module's credentials, a tenant credential or a missing one. The answer is spec p3/05 C14's
//! (`credential`, `credentialType`, `properties`, `secret`), `Cache-Control: no-store`. A read
//! sets `lastUsedAt`, counts `kn_vault_reads_total{capability="module.platform-credential"}` and
//! is audited `platform-credential.read` through the coalescing window per credential,
//! capability and consumer (`module:<module>`), as `notify.smtp` is.

use core_metadata::store::Tx;
use core_protection::vault::VaultScope;
use core_vault::types::Scope;
use core_vault::{CredentialTypes, Slot};
use serde_json::{Value, json};
use uuid::Uuid;

use super::VaultState;
use super::capability::{READ_AUDIT_WINDOW, Refusal};
use super::store::{self, Read};

/// The capability's key.
pub const MODULE_PLATFORM_CREDENTIAL: &str = "module.platform-credential";
/// Its one refusal code: every refusal answers `404`.
pub const NOT_FOUND: &str = "NOT_FOUND";
/// The platform transaction's label.
const READ_TX: &str = "vault: module platform credential read";
/// The longest credential name (kn-protocol `credential.v1` `$defs/name`).
const NAME_MAX: usize = 100;

/// The request body: exactly `{"module", "credential"}`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    module: String,
    credential: String,
}

impl Request {
    /// The body, or `None` for any other shape: an object of two strings, a module id and a
    /// credential name.
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(body).ok()?;
        let request: Self = value
            .is_object()
            .then(|| serde_json::from_value(value).ok())
            .flatten()?;
        // kn-protocol `credential.v1` `$defs/name`: `^[a-z0-9][a-z0-9._-]{0,99}$`.
        let lower = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        let bytes = request.credential.as_bytes();
        let name_ok = (1..=NAME_MAX).contains(&bytes.len())
            && bytes.first().is_some_and(lower)
            && bytes.iter().all(|b| lower(b) || matches!(b, b'_' | b'.' | b'-'));
        (kn_routes::module::is_module_id(&request.module) && name_ok).then_some(request)
    }

    /// The consumer the audit window names: `module:<module>`.
    fn consumer(&self) -> String {
        format!("module:{}", self.module)
    }
}

const fn refused(reason: &'static str) -> Refusal {
    Refusal {
        code: NOT_FOUND,
        reason,
    }
}

/// The platform credential row the capability reads.
pub(crate) struct Row {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) credential_type: String,
    pub(crate) active: bool,
    pub(crate) properties: Value,
}

/// Steps 2 (before the secret) and 3: the row, `active`, and its type's scope and owner.
pub(crate) fn check(types: &CredentialTypes, module: &str, row: Option<&Row>) -> Result<(), Refusal> {
    let Some(row) = row else {
        return Err(refused("the named credential does not exist"));
    };
    if !row.active {
        return Err(refused("the named credential is inactive"));
    }
    let Some(kind) = types.get(&row.credential_type) else {
        return Err(refused("the credential's type is not in the catalog"));
    };
    if !kind.allows(Scope::Platform) {
        return Err(refused("the credential's type has no platform scope"));
    }
    if kind.owner() != format!("module:{module}") {
        return Err(refused("the credential's type is not the module's"));
    }
    Ok(())
}

async fn by_name(tx: &mut kn_db::PlatformTx<'_>, name: &str) -> Result<Option<Row>, sqlx::Error> {
    let row: Option<(Uuid, String, String, bool, Value)> =
        sqlx::query_as("SELECT id, name, credential_type, active, properties FROM platform_credential WHERE name = $1")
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

/// The read of C18 for `request`.
pub(crate) async fn read(
    state: &VaultState,
    request: &Request,
) -> Result<Result<Value, Refusal>, kn_service::BoxError> {
    let window = state
        .settings
        .platform()
        .u64_or(READ_AUDIT_WINDOW, 3600)
        .clamp(60, 86_400);
    let mut tx = state.db.begin_platform(READ_TX).await?;
    // Step 1: a non-withdrawn distribution version of the module, read now.
    let version = core_modules::store::platform::distribution_of(&mut tx, &request.module).await?;
    if version.is_none() {
        return Ok(Err(refused("the module has no distribution version")));
    }
    let row = by_name(&mut tx, &request.credential).await?;
    if let Err(refusal) = check(state.types, &request.module, row.as_ref()) {
        return Ok(Err(refusal));
    }
    let Some(row) = row else {
        return Ok(Err(refused("the named credential does not exist")));
    };
    let Some(binding) = state
        .types
        .get(&row.credential_type)
        .and_then(|kind| kind.binding_digest(&row.properties))
    else {
        return Ok(Err(refused("the credential's binding does not normalize")));
    };
    let mut owner = Tx::Platform(&mut tx);
    let Some(envelope) = store::envelope(&mut owner, row.id).await? else {
        return Ok(Err(refused("the named credential has no secret")));
    };
    let slot = Slot {
        scope: VaultScope::Platform,
        credential: row.id,
        credential_type: &row.credential_type,
        binding,
    };
    let Ok(secret) = core_vault::open(&state.keys, &slot, &envelope).await else {
        return Ok(Err(refused("the credential's envelope does not open")));
    };
    store::mark_used(&mut owner, row.id).await?;
    let consumer = request.consumer();
    let (closed, read) = store::read_window(
        &mut tx,
        row.id,
        &row.name,
        MODULE_PLATFORM_CREDENTIAL,
        &consumer,
        window,
    )
    .await?;
    let mut pending = Vec::new();
    if let Some(closed) = closed {
        pending.push(super::capability::close(&state.emitter, &mut tx, &closed).await?);
    }
    if let Read::Opened(opened) = read {
        pending.push(super::capability::open_event(&state.emitter, &mut tx, &opened).await?);
    }
    state.emitter.outbox().commit_platform(tx, pending).await?;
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

    #[test]
    fn the_body_is_exactly_a_module_and_a_credential() {
        let ok = Request::parse(br#"{"module": "acc-telemetry", "credential": "backend"}"#).unwrap();
        assert_eq!(ok.consumer(), "module:acc-telemetry");
        for body in [
            &br#"{"module": "acc-telemetry"}"#[..],
            br#"{"module": "acc-telemetry", "credential": "backend", "tenantId": "x"}"#,
            br#"{"module": "Acc", "credential": "backend"}"#,
            br#"{"module": "acc-telemetry", "credential": ""}"#,
            br#"{"module": "acc-telemetry", "credential": "a b"}"#,
            br#"{"module": "acc-telemetry", "credential": "Backend"}"#,
            br#"{"module": "acc-telemetry", "credential": ".backend"}"#,
            br#"["acc-telemetry", "backend"]"#,
            b"not json",
        ] {
            assert_eq!(Request::parse(body), None, "{}", String::from_utf8_lossy(body));
        }
    }
}
