//! A calculation's pure module action (kn-dev spec p10/06 R2): `POST {baseUrl}/actions/{key}` of an
//! action the manifest declares `pure: true`, called outside any flow run.
//!
//! The call is the action call of spec p4/04 without a run, a flow, a step or a task: the
//! parameters are `{input}`, the subject's input document, and the module answers `200` with an
//! `output` that is the result document, or an `error` whose name is a refusal code. A pure action
//! holds no permission, answers the same document for the same input and has no effect; core
//! checks that by calling a sample of subjects twice (R31). The call is admitted, signed, counted
//! for the breaker and bounded like an action's.

use std::time::{Duration, Instant};

use http::Method;
use kn_db::TenantScope;
use kn_egress::EgressError;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::actions::max_response_bytes;
use crate::admission;
use crate::api::ModulesState;
use crate::call::{self, Body, CallError, CallKind, ModuleRequest};
use crate::contributors::actions as declared;
use crate::health::{self, Breaker, Monitor, Subject};

/// Why a pure action gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The action cannot be called now: not installed, not pure, degraded, no address.
    Unavailable(String),
    /// The module refused the subject: its error's name and cause.
    Refused {
        /// The error's name.
        code: String,
        /// Its cause.
        cause: String,
    },
    /// The call failed: a status, a timeout, an answer that is not the contract's.
    Failed(String),
}

/// Calls action `action_key` of the tenant's install of `module_id` with the subject's `input`
/// document; the result document.
///
/// # Errors
/// [`Failure`].
pub async fn call(
    state: &ModulesState,
    tenant: &TenantScope,
    module_id: &str,
    action_key: &str,
    call_id: Uuid,
    input: &str,
    timeout: Duration,
) -> Result<Value, Failure> {
    let unavailable = |cause: &str| Failure::Unavailable(cause.to_owned());
    let mut tx = state
        .db()
        .begin_tenant(tenant, kn_db::NodeBinding::root("core-modules:pure-action"))
        .await
        .map_err(|_| unavailable("the install could not be read"))?;
    let loaded = admission::load(state, &mut tx, module_id)
        .await
        .map_err(|_| unavailable("the install could not be read"))?;
    tx.commit()
        .await
        .map_err(|_| unavailable("the install could not be read"))?;
    let Some(loaded) = loaded else {
        return Err(unavailable("not installed"));
    };
    let action = declared::find(loaded.manifest(), action_key)
        .filter(|action| action.runtime == "http" && action.pure_call && action.permission.is_none())
        .ok_or_else(|| unavailable("no such pure action"))?;
    admission::admit(&loaded).map_err(|refusal| Failure::Unavailable(refusal.cause().to_string()))?;
    let (Some(invocation), Some(base_url)) = (state.invocation.as_deref(), loaded.install.base_url.as_deref()) else {
        return Err(unavailable(CallError::Signing.code()));
    };
    let Some(calls) = invocation.calls.as_ref() else {
        return Err(unavailable(CallError::Signing.code()));
    };
    let Some(known) = invocation.tenants.get(tenant.id()) else {
        return Err(unavailable("the tenant is not known to this process"));
    };
    let input: Value = serde_json::from_str(input).map_err(|_| Failure::Failed("the input is not JSON".to_owned()))?;
    let timeout = timeout
        .min(Duration::from_millis(action.timeout_ms))
        .max(Duration::from_millis(1));
    let body = json!({
        "callId": call_id,
        "visitId": call_id,
        "action": action.key,
        "direct": false,
        "runId": Uuid::nil(),
        "flowId": Uuid::nil(),
        "step": "calculation",
        "attempt": 1,
        "record": null,
        "parameters": {"input": input},
        "settings": loaded.settings,
        "timeoutMs": u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX).max(1),
    });
    let bytes =
        serde_json::to_vec(&body).map_err(|_| Failure::Failed("the call's body could not be written".to_owned()))?;
    let platform = state.settings().platform();
    let policy = Breaker::read(&platform);
    let key = call_id.to_string();
    let path = format!("/actions/{}", action.key);
    let target = call::Install {
        id: loaded.install.id,
        principal: loaded.install.principal_id,
        tenant_id: tenant.id().as_uuid(),
        tenant_slug: &known.slug,
        base_url,
    };
    let request = ModuleRequest {
        kind: CallKind::Action,
        method: Method::POST,
        path: &path,
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: bytes.into(),
        }),
        idempotency_key: Some(&key),
        caller: None,
        traceparent: None,
    };
    let limits = kn_egress::Limits {
        connect: policy.connect.min(timeout),
        total: timeout,
        max_body: max_response_bytes(&platform),
    };
    let started = Instant::now();
    let sent = tokio::time::timeout(timeout + Duration::from_secs(1), calls.send(&target, request, limits))
        .await
        .unwrap_or(Err(CallError::Egress(EgressError::Timeout)));
    let monitor = Monitor::new(state.clone());
    if let Err(error) = monitor
        .record(
            tenant,
            Subject::of(&loaded.install),
            loaded.had_failures(),
            health::count(&sent),
        )
        .await
    {
        tracing::warn!(install = %loaded.install.id, error = %error, "a pure action's outcome was not recorded");
    }
    crate::metrics::call("action", if sent.is_ok() { "ok" } else { "error" }, started.elapsed());
    answer(&sent)
}

/// The module's answer as a result or a failure.
fn answer(sent: &Result<kn_egress::Response, CallError>) -> Result<Value, Failure> {
    let response = match sent {
        Ok(response) => response,
        Err(CallError::Egress(EgressError::Timeout)) => {
            return Err(Failure::Failed("the module did not answer in time".to_owned()));
        }
        Err(CallError::Egress(EgressError::TooLarge)) => {
            return Err(Failure::Failed("the module's answer is too large".to_owned()));
        }
        Err(CallError::Egress(EgressError::Protocol | EgressError::Request) | CallError::Invalid) => {
            return Err(Failure::Failed("the module's answer could not be read".to_owned()));
        }
        Err(error) => return Err(Failure::Unavailable(error.code().to_owned())),
    };
    let status = response.status.as_u16();
    match status {
        200 => {}
        502..=504 => return Err(Failure::Unavailable(format!("HTTP {status}"))),
        _ => return Err(Failure::Failed(format!("HTTP {status}"))),
    }
    let malformed = || Failure::Failed("the module's answer is neither an output nor an error".to_owned());
    let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(&response.body) else {
        return Err(malformed());
    };
    match (body.remove("output"), body.remove("error")) {
        (Some(output @ Value::Object(_)), None) if body.is_empty() => Ok(output),
        (None, Some(Value::Object(error))) if body.is_empty() => {
            let code = error.get("name").and_then(Value::as_str).ok_or_else(malformed)?;
            let cause = error.get("cause").and_then(Value::as_str).unwrap_or_default();
            Err(Failure::Refused {
                code: code.to_owned(),
                cause: cause.to_owned(),
            })
        }
        _ => Err(malformed()),
    }
}

/// What a calculation records of a pure action (R14): the install's module version and the digest
/// of the action's manifest entry, so a change of the action is another engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// The installed module version.
    pub module_version: String,
    /// The lowercase SHA-256 of the manifest entry.
    pub digest: String,
}

/// The pure action `action_key` of the tenant's active install of `module_id`, `None` when there
/// is none or it is not callable now.
pub async fn describe(
    state: &ModulesState,
    tenant: &TenantScope,
    module_id: &str,
    action_key: &str,
) -> Option<Described> {
    let mut tx = state
        .db()
        .begin_tenant(tenant, kn_db::NodeBinding::root("core-modules:pure-action"))
        .await
        .ok()?;
    let loaded = admission::load(state, &mut tx, module_id).await.ok()??;
    tx.commit().await.ok()?;
    admission::admit(&loaded).ok()?;
    declared::find(loaded.manifest(), action_key)
        .filter(|a| a.runtime == "http" && a.pure_call && a.permission.is_none())?;
    let entry = loaded
        .manifest()
        .get("actions")?
        .as_array()?
        .iter()
        .find(|entry| entry.get("key").and_then(Value::as_str) == Some(action_key))?;
    Some(Described {
        module_version: loaded.version.version.clone(),
        digest: crate::sha256_hex(entry.to_string().as_bytes()),
    })
}
