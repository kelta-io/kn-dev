//! Tenant-scoped Web Push credential capability (kn-dev p6/14 R1/R7).
//! Current-key reads serve only public metadata. A versioned delivery read serves the exact
//! matching current or retiring key through the existing internal, audited vault channel.
use core_metadata::store::Tx;
use core_protection::vault::VaultScope;
use core_vault::{
    Slot,
    web_push::{self, KeyState, Properties},
};
use kn_db::{TenantId, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    VaultState,
    capability::{NOTIFY, READ_AUDIT_WINDOW, Refusal, UNAVAILABLE},
    config_git::{close, open_event},
    store::{self, Read},
};

/// The exact internal capability, scoped by tenant and connected-app client id.
pub const NOTIFY_WEB_PUSH: &str = "notify.web-push";
const PRINCIPAL: &str = "system";

/// A current-key read (no version) or a delivery read for an exact enrolled version.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    tenant_id: Uuid,
    app_id: String,
    key_version: Option<String>,
}
impl Request {
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(body).ok()?;
        if !value.is_object() || value.get("keyVersion").is_some_and(Value::is_null) {
            return None;
        }
        let request: Self = serde_json::from_value(value).ok()?;
        (web_push::app_id(&request.app_id) && request.key_version.as_deref().is_none_or(web_push::version))
            .then_some(request)
    }
}
const fn refused(reason: &'static str) -> Refusal {
    Refusal {
        code: UNAVAILABLE,
        reason,
    }
}

/// Check an active public authorization-code connected app of this tenant. An HTTPS redirect
/// must register the exact origin selected by the credential's administrator.
const APP_SQL: &str = "SELECT redirect_uris FROM connected_app WHERE tenant_id=$1 AND client_id=$2 AND active AND client_type='public' AND grant_types ? 'authorization_code' FOR SHARE";
const APP_WRITE_SQL: &str = "SELECT redirect_uris FROM connected_app WHERE tenant_id=$1 AND client_id=$2 AND active AND client_type='public' AND grant_types ? 'authorization_code' FOR UPDATE";

/// Key lifecycle creates/updates/deletes share the connected-app row as the app-level fence.
/// Even an inactive app may have a key retired or deleted. The lock precedes the credential row.
pub(crate) async fn lock_app_for_key_write(tx: &mut Tx<'_, '_>, app_id: &str) -> Result<(), sqlx::Error> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| sqlx::Error::Protocol("web push key write needs tenant scope".into()))?;
    let query = sqlx::query("SELECT id FROM connected_app WHERE tenant_id=$1 AND client_id=$2 FOR UPDATE")
        .bind(tenant.as_uuid())
        .bind(app_id);
    match tx {
        Tx::Tenant(tx) => {
            query.fetch_optional(tx.conn()).await?;
        }
        Tx::PlatformFor(tx, _) => {
            query.fetch_optional(tx.conn()).await?;
        }
        Tx::Platform(_) => return Err(sqlx::Error::Protocol("web push key write needs tenant scope".into())),
    }
    Ok(())
}

async fn redirect_uris(tx: &mut TenantTx<'_>, app_id: &str) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query_scalar(APP_SQL)
        .bind(tx.tenant().as_uuid())
        .bind(app_id)
        .fetch_optional(tx.conn())
        .await
}

fn matches_origin(redirects: &Value, origin: &str) -> bool {
    redirects.as_array().is_some_and(|items| {
        items
            .iter()
            .any(|v| v.as_str().is_some_and(|uri| web_push::redirect_matches(uri, origin)))
    })
}

/// A credential's first binding or replacement secret must name an app registered to this tenant.
/// Deactivating or clearing a credential remains possible after the app is disabled.
pub(crate) async fn app_registered(tx: &mut Tx<'_, '_>, properties: &Properties) -> Result<bool, sqlx::Error> {
    let Some(tenant) = tx.tenant() else {
        return Ok(false);
    };
    let query = sqlx::query_scalar::<_, Value>(APP_WRITE_SQL)
        .bind(tenant.as_uuid())
        .bind(&properties.app_id);
    let redirects = match tx {
        Tx::Tenant(tx) => query.fetch_optional(tx.conn()).await?,
        Tx::PlatformFor(tx, _) => query.fetch_optional(tx.conn()).await?,
        Tx::Platform(_) => return Ok(false),
    };
    Ok(redirects
        .as_ref()
        .is_some_and(|value| matches_origin(value, &properties.origin)))
}

pub(super) struct Row {
    pub(super) id: Uuid,
    pub(super) name: String,
    pub(super) properties: Value,
}
fn choose<'a>(
    rows: &'a [Row],
    app_id: &str,
    version: Option<&str>,
    redirects: &Value,
) -> Result<(&'a Row, Properties), Refusal> {
    let mut eligible = Vec::new();
    for row in rows {
        let Some(properties) = Properties::parse(&row.properties) else {
            return Err(refused("the app has an invalid VAPID binding"));
        };
        if properties.app_id != app_id {
            return Err(refused("the credential is bound to another app"));
        }
        if version.is_some_and(|v| v == properties.key_version)
            || (version.is_none() && properties.state == KeyState::Current)
        {
            eligible.push((row, properties));
        }
    }
    if eligible.len() != 1 {
        return Err(refused("the requested VAPID key is absent or ambiguous"));
    }
    let (row, properties) = eligible.pop().ok_or_else(|| refused("the VAPID key is absent"))?;
    if !matches_origin(redirects, &properties.origin) {
        return Err(refused("the app does not register the VAPID key origin"));
    }
    // A duplicate active version is ambiguous even if one copy is marked retiring.
    if rows
        .iter()
        .filter(|r| r.properties["keyVersion"].as_str() == Some(properties.key_version.as_str()))
        .count()
        != 1
    {
        return Err(refused("the VAPID version is ambiguous"));
    }
    Ok((row, properties))
}

/// Validate a current or versioned VAPID binding under the caller's tenant transaction and
/// hold the app/credential locks through the registration or audited capability read.
pub(super) async fn checked_key(
    tx: &mut TenantTx<'_>,
    keys: &core_protection::FieldKeys,
    app_id: &str,
    version: Option<&str>,
    cached: bool,
) -> Result<Result<(Row, Properties, core_vault::SecretValue), Refusal>, kn_service::BoxError> {
    let tenant = tx.tenant().as_uuid();
    let Some(redirects) = redirect_uris(tx, app_id).await? else {
        return Ok(Err(refused("the app is not an active public web app")));
    };
    let raw:Vec<(Uuid,String,Value)>=sqlx::query_as("SELECT id,name,properties FROM credential WHERE tenant_id=$1 AND credential_type=$2 AND active AND properties->>'appId'=$3 ORDER BY name FOR SHARE")
        .bind(tenant).bind(web_push::TYPE).bind(app_id).fetch_all(tx.conn()).await?;
    let rows: Vec<Row> = raw
        .into_iter()
        .map(|(id, name, properties)| Row { id, name, properties })
        .collect();
    let (row, properties) = match choose(&rows, app_id, version, &redirects) {
        Ok(pair) => pair,
        Err(reason) => return Ok(Err(reason)),
    };
    let Some(binding) = super::embedded_types()
        .get(web_push::TYPE)
        .and_then(|kind| kind.binding_digest(&row.properties))
    else {
        return Ok(Err(refused("the credential binding is invalid")));
    };
    let mut owner = Tx::Tenant(tx);
    let Some(envelope) = store::envelope(&mut owner, row.id).await? else {
        return Ok(Err(refused("the VAPID key is unset")));
    };
    let slot = Slot {
        scope: VaultScope::Tenant(tenant),
        credential: row.id,
        credential_type: web_push::TYPE,
        binding,
    };
    let opened = if cached {
        core_vault::open_cached(keys, &slot, &envelope)
    } else {
        core_vault::open(keys, &slot, &envelope).await
    };
    let Ok(secret) = opened else {
        return Ok(Err(refused("the credential envelope does not open")));
    };
    if !properties.matches_key(secret.expose()) {
        return Ok(Err(refused("the VAPID pair does not match")));
    }
    Ok(Ok((
        Row {
            id: row.id,
            name: row.name.clone(),
            properties: row.properties.clone(),
        },
        properties,
        secret,
    )))
}

/// New enrollment can only select the one validated current key of this exact app.
pub(super) async fn current_key(
    tx: &mut TenantTx<'_>,
    keys: &core_protection::FieldKeys,
    app_id: &str,
    cached: bool,
) -> Result<(Uuid, Properties), super::web_push_store::Error> {
    let (row, properties, _) = checked_key(tx, keys, app_id, None, cached)
        .await
        .map_err(|_| super::web_push_store::Error::Unavailable)?
        .map_err(|_| super::web_push_store::Error::Refused)?;
    Ok((row.id, properties))
}

/// Observe candidate key envelopes without locks or trust for the cache warm-up. The final
/// guarded current-key read checks all rows again, and cache misses under locks refuse enrollment.
pub(super) async fn candidate_deks(
    tx: &mut TenantTx<'_>,
    app_id: &str,
) -> Result<Vec<core_protection::DekId>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM credential WHERE tenant_id=$1 AND credential_type=$2 AND active AND properties->>'appId'=$3 ORDER BY name LIMIT 32")
        .bind(tenant).bind(web_push::TYPE).bind(app_id).fetch_all(tx.conn()).await?;
    let mut owner = Tx::Tenant(tx);
    let mut result = Vec::new();
    for id in ids {
        if let Some(envelope) = store::envelope(&mut owner, id).await?
            && let Some(dek) = core_vault::claimed_dek(&envelope)
            && !result.contains(&dek)
        {
            result.push(dek);
        }
    }
    Ok(result)
}

/// The internal capability checks the tenant, app, configured origin, key id/version, secret
/// envelope binding and actual EC pair before returning any key metadata or secret.
pub(crate) async fn read(
    state: &VaultState,
    request: &Request,
) -> Result<Result<Value, Refusal>, kn_service::BoxError> {
    let Some(tenant) = TenantId::from_uuid(request.tenant_id)
        .ok()
        .and_then(|id| state.tenants.get(id))
    else {
        return Ok(Err(refused("the tenant is unknown")));
    };
    if !tenant.is_routable() {
        return Ok(Err(refused("the tenant is not active")));
    }
    kn_telemetry::tenant::record(&tracing::Span::current(), tenant.id.as_uuid());
    let view = state.settings.tenant(tenant.id).await?;
    if view.get::<bool>("notify.push.enabled").ok() != Some(true) {
        return Ok(Err(refused("push is disabled for the tenant")));
    }
    let scope = tenant.scope();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/web-push"))
        .await?;
    let (row, _, secret) = match checked_key(
        &mut tx,
        &state.keys,
        &request.app_id,
        request.key_version.as_deref(),
        false,
    )
    .await?
    {
        Ok(key) => key,
        Err(reason) => return Ok(Err(reason)),
    };
    record_use(state, tx, &row, NOTIFY_WEB_PUSH).await?;
    // The existing vault capability answer has a secret object. A current-key read intentionally
    // has an empty object; only an exact versioned delivery read contains the private scalar.
    Ok(Ok(
        json!({"credential":row.name,"credentialType":web_push::TYPE,"properties":row.properties,"secret":if request.key_version.is_some(){secret.expose().clone()}else{json!({})}}),
    ))
}

/// Counts one read of `row` by kn-notify through `capability` and commits `tx`: `lastUsedAt` and
/// the coalescing audit window (spec p3/05 C19).
pub(super) async fn record_use(
    state: &VaultState,
    mut tx: TenantTx<'_>,
    row: &Row,
    capability: &str,
) -> Result<(), kn_service::BoxError> {
    let mut owner = Tx::Tenant(&mut tx);
    store::mark_used(&mut owner, row.id).await?;
    let seconds = state
        .settings
        .platform()
        .u64_or(READ_AUDIT_WINDOW, 3600)
        .clamp(60, 86400);
    let (closed, read) =
        store::tenant_read_window(&mut tx, row.id, &row.name, capability, NOTIFY, PRINCIPAL, seconds).await?;
    let mut pending = Vec::new();
    if let Some(closed) = closed {
        pending.push(close(&state.emitter, &mut tx, &closed, PRINCIPAL).await?);
    }
    if let Read::Opened(opened) = read {
        pending.push(open_event(&state.emitter, &mut tx, &opened, PRINCIPAL).await?);
    }
    state.emitter.outbox().commit(tx, pending).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    const APP: &str = "kca_00000000000000000000000001";
    // SEC1 encoded P-256 generator point; a public test vector, no generated private key.
    const POINT: &str = "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
    fn row(version: &str, state: &str, origin: &str) -> Row {
        Row {
            id: Uuid::nil(),
            name: version.into(),
            properties: json!({"appId":APP,"origin":origin,"keyVersion":version,"publicKey":POINT,"contact":"mailto:push@example.test","state":state}),
        }
    }
    #[test]
    fn current_and_retiring_reads_require_exact_registered_app_and_version() {
        let redirects = json!(["https://app.example.test/auth/callback"]);
        let rows = [
            row("v1", "retiring", "https://app.example.test"),
            row("v2", "current", "https://app.example.test"),
        ];
        assert_eq!(choose(&rows, APP, None, &redirects).unwrap().1.key_version, "v2");
        assert_eq!(choose(&rows, APP, Some("v1"), &redirects).unwrap().1.key_version, "v1");
        assert!(choose(&rows, APP, Some("v3"), &redirects).is_err());
        assert!(choose(&rows, APP, None, &json!(["https://other.example.test/callback"])).is_err());
        assert!(choose(&rows, "kca_00000000000000000000000002", None, &redirects).is_err());
    }
    #[test]
    fn duplicate_active_current_or_version_refused() {
        let redirects = json!(["https://app.example.test/callback"]);
        let duplicate = [
            row("v1", "current", "https://app.example.test"),
            row("v2", "current", "https://app.example.test"),
        ];
        assert!(choose(&duplicate, APP, None, &redirects).is_err());
        let duplicate_version = [
            row("v1", "current", "https://app.example.test"),
            row("v1", "retiring", "https://app.example.test"),
        ];
        assert!(choose(&duplicate_version, APP, None, &redirects).is_err());
        assert!(choose(&duplicate_version, APP, Some("v1"), &redirects).is_err());
    }
    #[test]
    fn request_cannot_choose_a_credential_or_use_null_version() {
        let valid = json!({"tenantId":Uuid::nil(),"appId":APP});
        assert!(Request::parse(valid.to_string().as_bytes()).is_some());
        for (key, value) in [
            ("keyVersion", Value::Null),
            ("credential", json!("another")),
            ("appId", json!("invalid")),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = value;
            assert!(Request::parse(invalid.to_string().as_bytes()).is_none(), "{key}");
        }
    }
}
