//! The port `kn-notify.send` v1 (kn-protocol `schemas/ports/kn-notify.send.v1.schema.json`, kn-dev
//! spec p4/07 C22) and v2 (`.v2.schema.json`, kn-dev spec p6/06 C13), kn-notify's one provided
//! port. A security path (CODEOWNERS): it decides the source a caller sends as, what a caller that
//! is not a system module may send, and which headers a caller may set.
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
//! - **Version 2** (spec p6/06 C13) adds six optional header members (`admission::Headers`),
//!   checked against their grammar before anything is stored; `fromAddress` only through the
//!   tenant's own relay and in its From domain ([`from_address`]). The Message-ID is fixed when the
//!   message is queued ([`message_id`]), stored, and answered as `messageId`. A version 1 call is
//!   served as before: the six members are unknown to it and its output has no `messageId`.
//! - **Version 3** (kn-dev spec p6/08 C14, `.v3.schema.json`) adds the operation `statuses`
//!   ([`statuses`], `POST /modules/kn-notify/ports/kn-notify.send/statuses`): the delivery state
//!   of messages the calling module sent. Only the call's tenant's messages with `source` `module`
//!   and `module` the caller's id are answered; any other id is absent. One read by primary key;
//!   no cap, no dedupe. `send` is version 2's.
//! - **The message's node** (kn-dev spec p9/08 R19): kn-identity's system call may name `orgNode`
//!   (v1 and v2), stored as given (the tenant's own id is the root, stored as `NULL`); the brand is
//!   read at it (R18) and each attempt's From name too (R20). Any other caller naming it is
//!   `Notify.Invalid`, `unknown at /orgNode`.
//! - **Version 4** (kn-dev spec p10/13 R27, `.v4.schema.json`) adds the operation `notify`
//!   ([`crate::notifications::ops`]) and the port `kn-notify.deliveries` v1 its `report` (R46).
//! - **Version 5** (kn-dev spec p11/05 R20) adds `notify`'s `attachments`, and **version 6** (kn-dev
//!   spec p11/06) its `address`, `stop`, `purpose` and `unlisted`: core's own calls alone may name
//!   them. Version 6's `statuses` also takes `notifications`, ids from the caller's own `notify`
//!   answers, a system caller's included, and answers each channel's status and code.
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
/// The operation that sends.
pub const OP: &str = "send";
/// The operation that reads delivery states (kn-dev spec p6/08 C14).
pub const OP_STATUSES: &str = "statuses";
/// The version kn-notify provides; it serves every version up to it (kn-dev spec p4/07 C1):
/// version 2 (spec p6/06 C13) adds the header members and the output's `messageId`; version 3
/// (spec p6/08 C14) adds `statuses`.
pub const VERSION: u64 = 6;
/// The first version whose `statuses` takes `notifications` (kn-dev spec p11/06 R11).
pub const NOTIFICATION_STATUSES_VERSION: u64 = 6;
/// The first version with `statuses`.
pub const STATUSES_VERSION: u64 = 3;
/// The operation that notifies on every channel (kn-dev spec p10/13 R27).
pub const OP_NOTIFY: &str = "notify";
/// The first version with `notify`.
pub const NOTIFY_VERSION: u64 = 4;
/// `notify`'s route below the native address.
pub const NOTIFY_PATH: &str = "/modules/kn-notify/ports/kn-notify.send/notify";
/// The port a module reports a delivery's later outcome through (R46).
pub const DELIVERIES_PORT: &str = "kn-notify.deliveries";
/// The operation that reports.
pub const OP_REPORT: &str = "report";
/// `report`'s route below the native address.
pub const REPORT_PATH: &str = "/modules/kn-notify/ports/kn-notify.deliveries/report";
/// `send`'s route below the native address.
pub const PATH: &str = "/modules/kn-notify/ports/kn-notify.send/send";
/// `statuses`' route below the native address.
pub const STATUSES_PATH: &str = "/modules/kn-notify/ports/kn-notify.send/statuses";
/// The most ids one `statuses` call names.
pub const MAX_STATUS_IDS: usize = 200;
/// The `source` of the mail of a caller that is not a system module.
pub const SOURCE_MODULE: &str = "module";
/// The one system module whose calls may name the message's org node (`orgNode`, kn-dev spec
/// p9/08 R19): kn-identity passes the recipient's default node.
pub const IDENTITY: &str = "kn-identity";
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
    /// The version the caller requires (1 to 3): it decides `send`'s input members and output.
    pub version: u64,
    /// The `send` input.
    pub input: Secret<Value>,
    /// The call's deadline.
    pub deadline: Duration,
}

fn invalid() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "The body is not a port-call.v1 request of this kn-notify.send operation",
    )
}

impl Call {
    /// Parses the body of a verified call. A body of another shape, port, op or version, a
    /// `callId` other than the signed `Idempotency-Key`, or a caller whose tier disagrees with the
    /// signed `caller` claim is `400 INVALID_PAYLOAD`, without a value.
    pub fn parse(bytes: &[u8], verified: &module_calls::Call) -> Result<Self, ApiError> {
        Self::parse_op(bytes, verified, OP, 1)
    }

    /// Parses a `notify` call (version 4, kn-dev spec p10/13 R27) as [`Call::parse`] parses a `send`.
    pub fn parse_notify(bytes: &[u8], verified: &module_calls::Call) -> Result<Self, ApiError> {
        Self::parse_op(bytes, verified, OP_NOTIFY, NOTIFY_VERSION)
    }

    /// Parses a `report` call of the port `kn-notify.deliveries` (version 1, R46): the same
    /// verification, the other port's name.
    pub fn parse_report(bytes: &[u8], verified: &module_calls::Call) -> Result<Self, ApiError> {
        Self::parse_as(bytes, verified, DELIVERIES_PORT, OP_REPORT, 1, 1)
    }

    /// Parses a `statuses` call (version 3 or later) as [`Call::parse`] parses a `send`.
    pub fn parse_statuses(bytes: &[u8], verified: &module_calls::Call) -> Result<Self, ApiError> {
        Self::parse_op(bytes, verified, OP_STATUSES, STATUSES_VERSION)
    }

    fn parse_op(
        bytes: &[u8],
        verified: &module_calls::Call,
        op: &str,
        since: u64,
    ) -> Result<Self, ApiError> {
        Self::parse_as(bytes, verified, PORT, op, since, VERSION)
    }

    fn parse_as(
        bytes: &[u8],
        verified: &module_calls::Call,
        port: &str,
        op: &str,
        since: u64,
        until: u64,
    ) -> Result<Self, ApiError> {
        let request: Request = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if request.port != port
            || request.op != op
            || !(since..=until).contains(&request.version)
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
            version: request.version,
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
    // Kn-dev spec p9/08 R19: only kn-identity's system call names the message's node.
    let names_node = matches!(&call.caller, Caller::System(id) if id == IDENTITY);
    let (mut input, headers) = match admission::port_from(
        call.input.expose(),
        platform.variable_bytes(),
        call.version,
        names_node,
    ) {
        Ok(input) => input,
        Err(refusal) => return tools::refusal(refusal).map(refused),
    };
    // The root's id is the tenant's (spec p9/01 C2): a message there is the root's, as before.
    input.org_node = input.org_node.filter(|node| *node != tenant.id);
    let typed = TenantId::from_uuid(tenant.id).map_err(|_| crate::api::unavailable())?;
    let values = api
        .settings
        .tenant(typed)
        .await
        .map_err(|_| crate::api::unavailable())?;
    let relay = values.relay();
    if let Some(from) = headers.from_address.as_deref()
        && !from_address(&relay, from)
    {
        return Ok(error("Notify.Invalid", FROM_ADDRESS_REFUSED.to_owned()));
    }
    let id = Uuid::now_v7();
    let message_id = message_id(id, headers.from_address.as_deref(), &relay);
    let key = call.call_id.to_string();
    let scope = store::scope(typed);
    let mut tx = api
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:ports"))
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
        return Ok(output(&summary, call.version));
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
        ..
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
            id,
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
            headers: Some(&headers),
            message_id: message_id.as_deref(),
            org_node: input.org_node,
        },
        &EventContext {
            correlation_id: Some(key.clone()),
            user_id: sent_by,
            org_node: None,
        },
    )
    .await
    .map_err(|_| crate::api::unavailable())?;
    api.outbox
        .commit(tx, pending.into_iter().collect())
        .await
        .map_err(|_| crate::api::unavailable())?;
    metrics::transition(source, metrics::status(&summary));
    Ok(output(&summary, call.version))
}

/// `statuses` (kn-dev spec p6/08 C14): the delivery state of the ids among the calling module's
/// own messages in the call's tenant. `Ok` is the `200` answer (`{output: {messages}}` or a
/// `Notify.Invalid` `{error}`); `Err` is a dependency failure (`503`). A system caller sends no
/// module mail, so it is answered none.
pub async fn statuses(
    api: &Api,
    tenant: &core_client::Tenant,
    call: &Call,
) -> Result<Value, ApiError> {
    let input = call.input.expose();
    if call.version >= NOTIFICATION_STATUSES_VERSION && input.get(NOTIFICATIONS).is_some() {
        return notification_statuses(api, tenant, call).await;
    }
    let ids = match status_ids(input) {
        Ok(ids) => ids,
        Err(cause) => return Ok(error("Notify.Invalid", cause)),
    };
    let Caller::Module(module) = &call.caller else {
        return Ok(json!({"output": {"messages": []}}));
    };
    let typed = TenantId::from_uuid(tenant.id).map_err(|_| crate::api::unavailable())?;
    let mut tx = api
        .db
        .begin_tenant(
            &store::scope(typed),
            kn_db::NodeBinding::root("kn-notify:ports"),
        )
        .await
        .map_err(|_| crate::api::unavailable())?;
    let found = store::module_statuses(&mut tx, module, &ids)
        .await
        .map_err(|_| crate::api::unavailable())?;
    tx.commit().await.map_err(|_| crate::api::unavailable())?;
    let messages: Vec<Value> = found
        .into_iter()
        .map(|message| {
            json!({
                "id": message.id,
                "status": message.status,
                "error": message.last_error.as_deref().and_then(error_code),
            })
        })
        .collect();
    Ok(json!({"output": {"messages": messages}}))
}

/// `statuses` of `notifications`: each channel of the calls the caller itself made.
async fn notification_statuses(
    api: &Api,
    tenant: &core_client::Tenant,
    call: &Call,
) -> Result<Value, ApiError> {
    let ids = match ids_at(call.input.expose(), NOTIFICATIONS) {
        Ok(ids) => ids,
        Err(cause) => return Ok(error("Notify.Invalid", cause)),
    };
    let (source, module) = match &call.caller {
        Caller::System(id) => (id.as_str(), None),
        Caller::Module(id) => (SOURCE_MODULE, Some(id.as_str())),
    };
    let typed = TenantId::from_uuid(tenant.id).map_err(|_| crate::api::unavailable())?;
    let mut tx = api
        .db
        .begin_tenant(
            &store::scope(typed),
            kn_db::NodeBinding::root("kn-notify:ports"),
        )
        .await
        .map_err(|_| crate::api::unavailable())?;
    let found = crate::notifications::store::states(&mut tx, source, module, &ids)
        .await
        .map_err(|_| crate::api::unavailable())?;
    tx.commit().await.map_err(|_| crate::api::unavailable())?;
    let mut notifications: std::collections::BTreeMap<Uuid, Vec<Value>> = Default::default();
    for state in found {
        // The mail log's own word; here it is one of a channel's (`notify`'s answer says the same).
        let (status, error) = match (state.status.as_str(), state.skip_reason) {
            (SUPPRESSED, _) => ("SKIPPED", Some(SUPPRESSED.to_owned())),
            (status, Some(reason)) => (status, Some(reason)),
            (status, None) => (status, state.last_error.as_deref().and_then(error_code)),
        };
        notifications
            .entry(state.notification)
            .or_default()
            .push(json!({"channel": state.channel, "status": status, "error": error}));
    }
    let notifications: Vec<Value> = notifications
        .into_iter()
        .map(|(id, channels)| json!({"id": id, "channels": channels}))
        .collect();
    Ok(json!({"output": {"notifications": notifications}}))
}

/// The member of version 6's `statuses`.
const NOTIFICATIONS: &str = "notifications";
/// The status and the code of mail a suppression stopped.
const SUPPRESSED: &str = "SUPPRESSED";

/// The `statuses` input (`$defs/statusesInput`): 1 to [`MAX_STATUS_IDS`] distinct UUIDs, or the
/// `Notify.Invalid` cause at its pointer.
pub fn status_ids(input: &Value) -> Result<Vec<Uuid>, String> {
    ids_at(input, "ids")
}

fn ids_at(input: &Value, at: &str) -> Result<Vec<Uuid>, String> {
    let Some(object) = input.as_object() else {
        return Err("type at /".to_owned());
    };
    if let Some(member) = object.keys().find(|key| *key != at) {
        return Err(format!("unknown at /{member}"));
    }
    let Some(ids) = object.get(at) else {
        return Err(format!("required at /{at}"));
    };
    let Some(ids) = ids.as_array() else {
        return Err(format!("type at /{at}"));
    };
    if ids.is_empty() || ids.len() > MAX_STATUS_IDS {
        return Err(format!("size at /{at}"));
    }
    let mut parsed = Vec::with_capacity(ids.len());
    for (n, id) in ids.iter().enumerate() {
        let id = id
            .as_str()
            .filter(|text| text.len() == 36)
            .and_then(|text| Uuid::try_parse(text).ok())
            .ok_or_else(|| format!("format at /{at}/{n}"))?;
        if parsed.contains(&id) {
            return Err(format!("unique at /{at}"));
        }
        parsed.push(id);
    }
    Ok(parsed)
}

/// The code of a stored `last_error` (`RELAY_REJECTED (535)`, `CREDENTIAL_UNAVAILABLE: …`): its
/// leading run of `[A-Z0-9_]`, starting with a letter, at most 64 characters; never the text.
pub fn error_code(last_error: &str) -> Option<String> {
    let code: String = last_error
        .chars()
        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
        .collect();
    (code.len() <= 64 && code.starts_with(|c: char| c.is_ascii_uppercase())).then_some(code)
}

/// The cause of a `fromAddress` the tenant may not send from (kn-dev spec p6/06 C13).
pub const FROM_ADDRESS_REFUSED: &str = "tenantRelay at /fromAddress";

/// Whether `from` may be a message's From (kn-dev spec p6/06 C13): only through the tenant's own
/// relay (`notify.relay.host` set, spec p5/12), and only in the domain of
/// `notify.relay.from-address`, ignoring case. The platform relay's domain is never a tenant's to
/// vary. Checked when the message is queued and again on every attempt.
pub fn from_address(relay: &crate::settings::Relay, from: &str) -> bool {
    let (Some(from), Some(own)) = (
        crate::smtp::address(from),
        relay.settings().from_address.and_then(crate::smtp::address),
    ) else {
        return false;
    };
    relay.tenant().is_some() && from.domain().eq_ignore_ascii_case(own.domain())
}

/// The Message-ID of message `id`, fixed when it is queued (kn-dev spec p6/06 C13):
/// `<{id}@{From domain}>`, the From being the caller's `fromAddress` or else the relay's From
/// address now in effect. `None` without a From address (the attempt then fails
/// `RELAY_NOT_CONFIGURED`, or derives it if one is set by then).
pub fn message_id(
    id: Uuid,
    from_address: Option<&str>,
    relay: &crate::settings::Relay,
) -> Option<String> {
    let from = crate::smtp::address(from_address.or(relay.settings().from_address)?)?;
    let message_id = format!("<{id}@{}>", from.domain());
    admission::msg_id(&message_id).then_some(message_id)
}

/// The output (`$defs/output`): the queued message, or on a replay the first one. Version 2
/// adds `messageId` (kn-dev spec p6/06 C13), `null` when none was fixed; version 1's is closed.
pub fn output(summary: &store::Summary, version: u64) -> Value {
    let mut output = json!({"id": summary.id, "status": summary.status, "locale": summary.locale, "replayed": summary.replayed});
    if version >= 2 {
        output["messageId"] = json!(summary.message_id);
    }
    json!({"output": output})
}

#[cfg(test)]
pub(crate) mod it;

#[cfg(test)]
mod tests;
