//! The port `kn-notify.send` v1 (kn-protocol `schemas/ports/kn-notify.send.v1.schema.json`, kn-dev
//! spec p4/07 C22), kn-notify's one provided port. A security path (CODEOWNERS): it decides the
//! source a caller sends as, and what a caller that is not a system module may send.
//!
//! Core's broker calls `POST /modules/kn-notify/ports/kn-notify.send/send` as a signed native call
//! (kn-protocol `port-call.v1`), after it checked the caller's consent to the port. The body names
//! the caller (`caller: {module, tier, tenantModule}`) from core's own records; the tenant is the
//! assertion's and the idempotency key is the call's `Idempotency-Key` (its `callId`).
//!
//! - **Source.** A `system` caller's mail has `source` its module id (`kn-identity`); any other
//!   caller's has `source` `module` and `module` its id. `sentBy` is `caller.sub` when it is a user
//!   id (a module's principal), else `null`.
//! - **Two rules for a caller that is not `system`**: a template with a secret variable in any
//!   variant it reads is refused (`Notify.Invalid`, `secretVariable at /templateKey`), and the
//!   tenant's module mail of the last hour counts toward `notify.modules.max-sends-per-hour`, past
//!   which the call is `Notify.LimitExceeded` with `cause` the seconds until the oldest counted
//!   send leaves the hour. A replay is never counted.
//! - **Dedupe** on (tenant, `Idempotency-Key`): a repeat answers the first message with
//!   `replayed: true`, renders nothing and sends nothing.
//! - No `SEND_EMAIL` is read: the admin's consent to the caller's `requires` is the grant.
//! - The input, the variables and the rendered parts are never logged, nor put in an error.
use crate::{admission, api::Api, core_client, metrics, module_calls, store, tools};
use core_api::ApiError;
use kn_config::Secret;
use kn_db::TenantId;
use kn_nats::EventContext;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

/// The port.
pub const PORT: &str = "kn-notify.send";
/// Its one operation.
pub const OP: &str = "send";
/// The version kn-notify provides; it serves every version up to it.
pub const VERSION: u64 = 1;
/// The operation's route below the native address.
pub const PATH: &str = "/modules/kn-notify/ports/kn-notify.send/send";
/// The `source` of the mail of a caller that is not a system module.
pub const SOURCE_MODULE: &str = "module";
/// The longest deadline of a port call (`port-call.v1`).
const MAX_TIMEOUT_MS: u64 = 30_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CallerBody {
    module: String,
    tier: String,
    #[allow(dead_code)]
    tenant_module: Option<Uuid>,
}

/// The body core's broker sends (`port-call.v1`). Members the provider does not read are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    call_id: Uuid,
    port: String,
    version: u64,
    op: String,
    input: Value,
    caller: CallerBody,
    timeout_ms: u64,
}

/// Who asked core for the call.
pub enum Caller {
    /// A system module (`kn-identity`): its mail's `source` is its id; secrets allowed, uncapped.
    System(String),
    /// Any other module: `source` `module`; no secret variables; capped per tenant.
    Module(String),
}

/// One parsed port call. No Debug: the input is the caller's data.
pub struct Call {
    /// The call's id, also its `Idempotency-Key`: the dedupe key.
    pub call_id: Uuid,
    /// The caller.
    pub caller: Caller,
    /// The `send` input.
    pub input: Secret<Value>,
    /// The call's deadline.
    pub deadline: Duration,
}

fn invalid() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "The body is not a port-call.v1 request of kn-notify.send's send",
    )
}

impl Call {
    /// Parses the body of a verified call. A body of another shape, port, op or version, a
    /// `callId` other than the signed `Idempotency-Key`, or a caller whose tier disagrees with the
    /// signed `caller` claim is `400 INVALID_PAYLOAD`, without a value.
    pub fn parse(bytes: &[u8], verified: &module_calls::Call) -> Result<Self, ApiError> {
        let request: Request = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if request.port != PORT
            || request.op != OP
            || !(1..=VERSION).contains(&request.version)
            || !(1..=MAX_TIMEOUT_MS).contains(&request.timeout_ms)
            || verified.idempotency_key.as_deref() != Some(request.call_id.to_string().as_str())
            || !kn_jose::call::is_module_id(&request.caller.module)
        {
            return Err(invalid());
        }
        let claim = verified.caller.as_ref().ok_or_else(invalid)?;
        let system = claim.user_type == kn_jose::call::USER_TYPE_SYSTEM;
        if claim.source.as_deref() != Some(kn_jose::call::SOURCE_PORT) {
            return Err(invalid());
        }
        let caller = match request.caller.tier.as_str() {
            "system" if system && claim.sub == request.caller.module => {
                Caller::System(request.caller.module)
            }
            "platform" | "tenant" if !system => Caller::Module(request.caller.module),
            _ => return Err(invalid()),
        };
        Ok(Self {
            call_id: request.call_id,
            caller,
            input: Secret::new(request.input),
            deadline: Duration::from_millis(request.timeout_ms),
        })
    }
}

/// A named error of the port (`$defs/errorName`): `200 {error}`.
fn error(name: &str, cause: String) -> Value {
    json!({"error": {"name": name, "cause": cause}})
}

fn refused(refusal: tools::ToolError) -> Value {
    match refusal {
        tools::ToolError::UnknownTemplate => error(
            "Notify.UnknownTemplate",
            "No variant of the template key matches the locale".to_owned(),
        ),
        tools::ToolError::Invalid(cause) => error("Notify.Invalid", cause),
        tools::ToolError::LimitExceeded(seconds) => {
            error("Notify.LimitExceeded", seconds.to_string())
        }
    }
}

/// `send`: one templated mail in the call's tenant. `Ok` is the `200` answer (`{output}` or a
/// named `{error}`); `Err` is a dependency failure (`503`).
pub async fn send(
    api: &Api,
    tenant: &core_client::Tenant,
    call: &Call,
    sent_by: Option<Uuid>,
) -> Result<Value, ApiError> {
    let platform = api.settings.platform();
    let input = match admission::port(call.input.expose(), platform.variable_bytes()) {
        Ok(input) => input,
        Err(refusal) => return tools::refusal(refusal).map(refused),
    };
    let typed = TenantId::from_uuid(tenant.id).map_err(|_| crate::api::unavailable())?;
    let values = api
        .settings
        .tenant(typed)
        .await
        .map_err(|_| crate::api::unavailable())?;
    let key = call.call_id.to_string();
    let scope = store::scope(typed);
    let mut tx = api
        .db
        .begin_tenant(&scope)
        .await
        .map_err(|_| crate::api::unavailable())?;
    store::lock(&mut tx)
        .await
        .map_err(|_| crate::api::unavailable())?;
    if let Some(summary) = store::replay_call(&mut tx, &key)
        .await
        .map_err(|_| crate::api::unavailable())?
    {
        tx.commit().await.map_err(|_| crate::api::unavailable())?;
        return Ok(output(&summary));
    }
    let (source, module, system) = match &call.caller {
        Caller::System(id) => (id.as_str(), None, true),
        Caller::Module(id) => (SOURCE_MODULE, Some(id.as_str()), false),
    };
    if !system
        && let Some(delay) =
            store::rate_delay(&mut tx, store::Cap::Module, values.module_hourly_limit())
                .await
                .map_err(|_| crate::api::unavailable())?
    {
        tx.rollback().await.map_err(|_| crate::api::unavailable())?;
        return Ok(refused(tools::ToolError::LimitExceeded(
            delay.as_secs().max(1),
        )));
    }
    let crate::api::Prepared {
        locale,
        version,
        rendered,
        bulk,
    } = match api.render(&input, tenant, &values, !system).await {
        Ok(rendered) => rendered,
        Err(refusal) => {
            tx.rollback().await.map_err(|_| crate::api::unavailable())?;
            return tools::refusal(refusal).map(refused);
        }
    };
    let suppressed = api
        .suppression(tenant.id, &input.recipient, bulk, &values)
        .await?;
    let (summary, pending) = store::enqueue(
        &mut tx,
        &api.outbox,
        store::New {
            id: Uuid::now_v7(),
            recipient: &input.recipient,
            template_key: &input.key,
            locale: &locale,
            version,
            rendered: &rendered,
            source,
            module,
            idempotency_key: Some(&key),
            record: input
                .record
                .as_ref()
                .map(|record| (record.kind.as_str(), record.id)),
            sent_by,
            flow_run: None,
            bulk,
            suppressed,
        },
        &EventContext {
            correlation_id: Some(key.clone()),
            user_id: sent_by,
        },
    )
    .await
    .map_err(|_| crate::api::unavailable())?;
    api.outbox
        .commit(tx, pending.into_iter().collect())
        .await
        .map_err(|_| crate::api::unavailable())?;
    metrics::transition(source, metrics::status(&summary));
    Ok(output(&summary))
}

/// The output (`$defs/output`): the queued message, or on a replay the first one.
pub fn output(summary: &store::Summary) -> Value {
    json!({"output": {"id": summary.id, "status": summary.status, "locale": summary.locale, "replayed": summary.replayed}})
}

#[cfg(test)]
pub(crate) mod it;
