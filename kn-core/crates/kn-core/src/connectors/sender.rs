//! The [`core_connectors::call::Sender`] implementations (kn-dev spec p10/16 R3, R4, R6, R30).
//!
//! - [`ApiSender`]: an api-backed connector's call is the `apis` item's call. It runs through
//!   `api_calls::caller`'s own request builder, so a connector call and a flow's `api.*` call
//!   cannot differ (C5, C7, C10): the URL, the credential injection, the approved-host check, the
//!   redaction and the call budget are one function. A credential of type
//!   `oauth2-client-credentials` gets its bearer token from [`super::oauth2::Minter`].
//! - [`ModuleSender`]: a module-backed connector's call is the port `<module>.connector` operation
//!   `call`, through `core_modules::ports::call` (spec p4/07): core never sees the vendor's
//!   credentials; the module's own egress reaches the vendor.
//!
//! No answer text reaches an error: every [`Failure`] carries a static cause.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use core_connectors::call::{Answer, SendInput, Sender};
use core_connectors::errors::{ALL, ErrorName, Failure};
use core_flow_runs::tools::{ApiAnswer, ApiEntry, ToolCall};
use core_modules::api::ModulesState;
use core_modules::ports::{self, Answer as PortAnswer, PortError, PortRequest, Requester, Sensitive, Unavailable};
use core_tenancy::registry::Tenant;
use kn_db::{Db, NodeBinding, TenantScope};
use serde_json::{Value, json};
use uuid::Uuid;

use super::oauth2::{Minter, Refused};
use crate::api_calls::caller::Caller;
use crate::vault::store;

/// The module id core signs a connector port call as: a `system` caller of the provider.
pub const CORE_CALLER: &str = "kn-core";

/// The api-backed sender of one tenant's call.
pub struct ApiSender {
    db: Db,
    caller: Caller,
    minter: Minter,
    tenant: TenantScope,
    api: String,
}

impl ApiSender {
    /// A sender of `tenant` for the `apis` item `api`.
    pub fn new(db: Db, caller: Caller, minter: Minter, tenant: TenantScope, api: String) -> Self {
        Self {
            db,
            caller,
            minter,
            tenant,
            api,
        }
    }
}

fn internal(error: impl std::fmt::Display) -> Failure {
    tracing::warn!(error = %error, "a connector call could not read its state");
    Failure::new(ErrorName::ServerError, "internal")
}

/// An `api_calls` error name as its connector name (R16). A cause is static text, never the
/// answer's.
fn map_error(name: &str, retry_after: Option<Duration>) -> Failure {
    let failure = match name {
        "Api.ClientError" | "Api.UnexpectedStatus" => Failure::new(ErrorName::Rejected, "vendor-refused"),
        "Api.RateLimited" => Failure::new(ErrorName::RateLimited, "vendor-rate-limited"),
        "Api.ServerError" => Failure::new(ErrorName::ServerError, "vendor-server-error"),
        "Api.Unreachable" => Failure::new(ErrorName::Unreachable, "unreachable"),
        "Api.DestinationBlocked" => Failure::new(ErrorName::DestinationBlocked, "destination-blocked"),
        "Api.CredentialUnavailable" => Failure::new(ErrorName::CredentialUnavailable, "credential-unavailable"),
        "Api.ResponseTooLarge" => Failure::new(ErrorName::ServerError, "response-too-large"),
        "Api.InvalidResponse" => Failure::new(ErrorName::ServerError, "invalid-response"),
        "Api.BudgetExceeded" => Failure::new(ErrorName::RateLimited, "tenant-budget"),
        "States.Timeout" => Failure::new(ErrorName::Timeout, "call-timeout"),
        "States.ParametersInvalid" => Failure::new(ErrorName::InputInvalid, "parameters-invalid"),
        _ => Failure::new(ErrorName::ServerError, "api-call-failed"),
    };
    match retry_after {
        Some(after) => failure.with_retry_after(after.as_secs().max(1)),
        None => failure,
    }
}

fn token_failure(refused: Refused) -> Failure {
    match refused {
        Refused::Credential(_) | Refused::Rejected | Refused::Malformed(_) => {
            Failure::new(ErrorName::CredentialUnavailable, "token-unavailable")
        }
        Refused::Blocked => Failure::new(ErrorName::DestinationBlocked, "token-endpoint-blocked"),
        Refused::Unreachable => Failure::new(ErrorName::Unreachable, "token-endpoint-unreachable"),
        Refused::Timeout => Failure::new(ErrorName::Timeout, "token-endpoint-timeout"),
        Refused::Internal => Failure::new(ErrorName::ServerError, "internal"),
    }
}

impl Sender for ApiSender {
    async fn send(&self, input: &SendInput<'_>) -> Result<Answer, Failure> {
        let entry = ApiEntry {
            key: format!("api.{}.{}", self.api, input.operation.key),
            api: self.api.clone(),
            operation: input.operation.key.clone(),
            timeout_seconds: Some(input.timeout.as_secs().max(1)),
            key_attempt: 1,
            deferrals: 0,
        };
        let mut tx = self
            .db
            .begin_tenant(&self.tenant, NodeBinding::root("kn-core:connectors/sender"))
            .await
            .map_err(internal)?;
        let mut prepared = self
            .caller
            .prepare_entry(&mut tx, &entry)
            .await
            .map_err(|error| map_error(&error.name, error.retry_after))?;
        // An OAuth 2.0 credential: the token is minted (or shared) outside this transaction.
        let oauth2 = match prepared.credential_name() {
            Some(name) => store::api_credential(&mut tx, name)
                .await
                .map_err(internal)?
                .filter(|row| row.credential_type == core_vault::capabilities::OAUTH2_TYPE)
                .map(|row| row.name),
            None => None,
        };
        tx.commit().await.map_err(internal)?;
        if let Some(name) = oauth2 {
            let token = self
                .minter
                .token(&self.tenant, &name, prepared.base_url())
                .await
                .map_err(token_failure)?;
            prepared.bearer = Some(token);
        }
        if prepared.sends_key() {
            prepared.key_override = Some(input.idempotency_key.to_owned());
        }
        let id = Uuid::now_v7();
        let call = ToolCall {
            tenant: &self.tenant,
            run_id: input.request_id,
            step_id: input.request_id,
            call_id: id,
            flow_id: None,
            record: None,
            deadline: tokio::time::Instant::now() + input.timeout,
            root_run_id: input.request_id,
            actor: None,
            actor_via: None,
            parameters: input.input,
            written: None,
            context: None,
        };
        match Box::new(prepared).run(call).await {
            Ok(ApiAnswer::Output(value)) => {
                let status = value
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|s| u16::try_from(s).ok())
                    .unwrap_or(200);
                let body = value.get("body").cloned().unwrap_or(Value::Null);
                Ok(Answer {
                    status,
                    bytes: body.to_string().len(),
                    body,
                    retry_after: None,
                })
            }
            // The tenant's call budget is spent (R32): the caller waits for the next window.
            Ok(ApiAnswer::Deferred(after)) => {
                Err(Failure::new(ErrorName::RateLimited, "tenant-budget").with_retry_after(after.as_secs().max(1)))
            }
            Err(error) => Err(map_error(&error.name, error.retry_after)),
        }
    }
}

/// The module-backed sender of one tenant's call.
pub struct ModuleSender {
    state: ModulesState,
    tenant: Arc<Tenant>,
    port: String,
}

impl ModuleSender {
    /// A sender of `tenant` for the provider's `port` (`<module>.connector`).
    pub fn new(state: ModulesState, tenant: Arc<Tenant>, port: String) -> Self {
        Self { state, tenant, port }
    }
}

fn named(name: &str) -> Option<ErrorName> {
    ALL.into_iter().find(|n| n.as_str() == name)
}

fn port_failure(error: PortError) -> Failure {
    match error {
        PortError::Unavailable(Unavailable::Degraded {
            retry_after: Some(seconds),
        }) => Failure::new(ErrorName::Unavailable, "provider-degraded").with_retry_after(u64::from(seconds)),
        PortError::Unavailable(_) | PortError::Core(_) => Failure::new(ErrorName::Unavailable, "provider-unavailable"),
        PortError::Timeout => Failure::new(ErrorName::Timeout, "call-timeout"),
        PortError::UnknownOperation | PortError::AnswerInvalid(_) => {
            Failure::new(ErrorName::ServerError, "provider-answer-invalid")
        }
    }
}

impl Sender for ModuleSender {
    async fn send(&self, input: &SendInput<'_>) -> Result<Answer, Failure> {
        let timeout_ms = u64::try_from(input.timeout.as_millis()).unwrap_or(u64::MAX);
        let body = json!({
            "operation": input.operation.key,
            "input": input.input,
            "idempotencyKey": input.idempotency_key,
            "requestId": input.request_id,
            "timeoutMs": timeout_ms,
        });
        let request = PortRequest {
            port: self.port.clone(),
            op: "call".to_owned(),
            input: Sensitive::new(Bytes::from(body.to_string())),
            idempotency_key: Some(input.idempotency_key.to_owned()),
            timeout_ms: Some(timeout_ms),
        };
        let requester = Requester::System {
            module_id: CORE_CALLER.to_owned(),
        };
        let outcome = ports::call(&self.state, &self.tenant, &requester, 1, &request, None)
            .await
            .map_err(port_failure)?;
        match outcome.answer {
            PortAnswer::Output(bytes) => {
                let body: Value = serde_json::from_slice(bytes.expose())
                    .map_err(|_| Failure::new(ErrorName::ServerError, "provider-answer-invalid"))?;
                Ok(Answer {
                    status: 200,
                    bytes: bytes.expose().len(),
                    body,
                    retry_after: None,
                })
            }
            PortAnswer::Error { name, .. } => {
                // The module's cause text is the module's: it is never copied (R16).
                let name = named(&name);
                Err(match name {
                    Some(name) => Failure::new(name, "module-error"),
                    None => Failure::new(ErrorName::ServerError, "module-error"),
                })
            }
        }
    }
}

/// Either side, for [`core_connectors::call::Deps`] (the trait's futures are not object safe).
pub enum AnySender {
    /// An api-backed connector.
    Api(Box<ApiSender>),
    /// A module-backed connector.
    Module(Box<ModuleSender>),
}

impl Sender for AnySender {
    async fn send(&self, input: &SendInput<'_>) -> Result<Answer, Failure> {
        match self {
            Self::Api(sender) => sender.send(input).await,
            Self::Module(sender) => sender.send(input).await,
        }
    }
}
