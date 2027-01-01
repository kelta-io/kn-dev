//! The other doors of the send (kn-dev spec p10/13 R27): the flow action `kn-notify.notify` and
//! the port `kn-notify.send` operation `notify` (from v4), and the port `kn-notify.deliveries` `report`
//! (R46). Each answers `200` with `output` or a named `error`; a dependency failure is `503`.

use core_api::ApiError;
use kn_config::Secret;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{CoreOnly, Ctx, Failure, Input, Purpose, api::input_from};
use crate::api::{Api, unavailable};
use crate::attachments::{self, Reference};
use crate::{core_client, ports, smtp, tools};

/// The key core calls the action by, in the call's `action`.
pub const ACTION: &str = "notify";
/// The action's route below the native address.
pub const ACTION_PATH: &str = "/modules/kn-notify/actions/notify";

fn error(name: &str, cause: String) -> Value {
    json!({"error": {"name": name, "cause": cause}})
}

fn pointer_cause(error: &ApiError) -> String {
    tools::cause(error)
}

/// A refusal as the named error of the port and the action (R27); `Err` is a dependency failure.
pub fn refused(failure: Failure) -> Result<Value, ApiError> {
    Ok(match failure {
        Failure::Invalid { pointer, code, .. } => error(
            "Notify.Invalid",
            format!(
                "{code} at {}",
                pointer.trim_start_matches("/data/attributes")
            ),
        ),
        Failure::UnknownRecipient => error("Notify.Invalid", "unknown at /recipient".to_owned()),
        Failure::RecipientInactive => error(
            "Notify.RecipientInactive",
            "The recipient is not an active user".to_owned(),
        ),
        Failure::ChannelDisabled => {
            error("Notify.Invalid", "channelDisabled at /channels".to_owned())
        }
        Failure::TargetUnknown => error("Notify.Invalid", "unknown at /target".to_owned()),
        Failure::Render(part) => error(
            "Notify.Invalid",
            format!("templateRenderFailed at /templateKey (part {part})"),
        ),
        Failure::ChannelLimit { retry_after, .. } | Failure::SendLimit(retry_after) => {
            error("Notify.LimitExceeded", retry_after.to_string())
        }
        Failure::Api(api) => tools::refusal(api)?.answer(),
        Failure::Unavailable => return Err(unavailable()),
    })
}

pub(super) fn input_of(
    parameters: &Value,
    variable_bytes: usize,
    idempotency_key: Option<String>,
    core: CoreOnly,
) -> Result<Input, Value> {
    let Some(object) = parameters.as_object() else {
        return Err(error("Notify.Invalid", "type at /".to_owned()));
    };
    let mut attributes: Map<String, Value> = object.clone();
    let recipient = match attributes.remove("recipient") {
        None | Some(Value::Null) => None,
        // A flow's run state holds wire ids (kn-dev specs p10/09 R1, p8/25 R19).
        Some(Value::String(id)) => match crate::email_log::id_filter(&id) {
            Some(id) => Some(id),
            None => return Err(error("Notify.Invalid", "format at /recipient".to_owned())),
        },
        Some(_) => return Err(error("Notify.Invalid", "type at /recipient".to_owned())),
    };
    if let Some(id) = attributes.get_mut("record").and_then(|r| r.get_mut("id"))
        && let Some(uuid) = id.as_str().and_then(crate::email_log::id_filter)
    {
        *id = Value::String(uuid.to_string());
    }
    if idempotency_key.is_some() && !attributes.contains_key("idempotencyKey") {
        attributes.insert("idempotencyKey".to_owned(), idempotency_key.into());
    }
    input_from(attributes, recipient, variable_bytes, core)
        .map_err(|api| error("Notify.Invalid", pointer_cause(&api)))
}

/// `kn-notify.notify`: one notification from a flow's task state, `source` `flow`; the idempotency
/// key `flow:<visitId>` makes a retried visit answer its first answer (R28).
pub async fn action(
    api: &Api,
    tenant: &core_client::Tenant,
    call: &tools::Call,
    actor: Option<Uuid>,
) -> Result<Value, ApiError> {
    let typed = kn_db::TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
    let values = api
        .settings
        .tenant(typed)
        .await
        .map_err(|_| unavailable())?;
    let input = match input_of(
        &call.parameters,
        values.variable_bytes(),
        Some(call.idempotency_key()),
        CoreOnly::default(),
    ) {
        Ok(input) => input,
        Err(answer) => return Ok(answer),
    };
    let ctx = Ctx {
        tenant,
        values: &values,
        source: tools::SOURCE,
        module: None,
        sent_by: actor,
        node: None,
        org_node: None,
        correlation: Some(call.idempotency_key()),
        refuse_secrets: true,
        flow_run: Some(call.run_id),
    };
    match super::send(api, &ctx, input).await {
        Ok(answer) => Ok(json!({"output": answer.to_json()})),
        Err(failure) => refused(failure),
    }
}

/// The members of `notify` that are core's alone, and the version each came with (kn-dev specs
/// p11/05 R20, R23 and p11/06 R14, R19, R20, R25).
const CORE_ONLY: [(&str, u64); 5] = [
    (attachments::MEMBER, attachments::SINCE),
    ("address", 6),
    ("stop", 6),
    ("purpose", 6),
    ("unlisted", 6),
];

/// What a mail's own stop ends.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    kind: StopKind,
    id: Uuid,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum StopKind {
    ReportSchedule,
}

/// The input of `call` without the members that are core's alone, and those members. Any other
/// caller that names one, and every version before it, is refused.
fn core_only(call: &ports::Call) -> Result<(Value, CoreOnly), Value> {
    let mut parameters = call.input.expose().clone();
    let mut core = CoreOnly::default();
    let is_core = matches!(&call.caller, ports::Caller::System(id) if id == attachments::CALLER);
    for (member, since) in CORE_ONLY {
        let Some(named) = parameters
            .as_object_mut()
            .and_then(|object| object.remove(member))
        else {
            continue;
        };
        if !is_core || call.version < since {
            return Err(error("Notify.Invalid", format!("not allowed at /{member}")));
        }
        read_core_only(&mut core, member, named, call.version)
            .map_err(|cause| error("Notify.Invalid", cause))?;
    }
    Ok((parameters, core))
}

fn read_core_only(
    core: &mut CoreOnly,
    member: &str,
    named: Value,
    version: u64,
) -> Result<(), String> {
    let wrong = |code: &str| format!("{code} at /{member}");
    match (member, named) {
        (attachments::MEMBER, files) => core.attachments = attachments::parse(files, version)?,
        ("address", Value::String(address)) => {
            if smtp::address(&address).is_none() {
                return Err(wrong("format"));
            }
            core.address = Some(Secret::new(address));
        }
        ("stop", stop @ Value::Object(_)) => {
            let Stop {
                kind: StopKind::ReportSchedule,
                id,
            } = serde_json::from_value(stop).map_err(|_| wrong("format"))?;
            core.stop = Some(id);
        }
        ("purpose", Value::String(purpose)) => {
            if purpose != Purpose::ReportDelivery.as_str() {
                return Err(wrong("format"));
            }
            core.purpose = Some(Purpose::ReportDelivery);
        }
        ("unlisted", Value::Bool(unlisted)) => core.unlisted = unlisted,
        _ => return Err(wrong("type")),
    }
    Ok(())
}

/// `notify`: the port's operation. The call id is the idempotency key unless the input names one
/// (R28); a module that is not a system module is capped and may not use a secret variable.
pub async fn port_notify(
    api: &Api,
    tenant: &core_client::Tenant,
    call: &ports::Call,
    sent_by: Option<Uuid>,
) -> Result<Value, ApiError> {
    let typed = kn_db::TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
    let values = api
        .settings
        .tenant(typed)
        .await
        .map_err(|_| unavailable())?;
    let (parameters, core) = match core_only(call) {
        Ok(split) => split,
        Err(answer) => return Ok(answer),
    };
    // A file made for a person of the workspace goes to that person, one of a delivery to an address
    // too; no file goes to a chat.
    let files = &core.attachments;
    let recipient = parameters.get("recipient").is_some_and(|id| !id.is_null());
    if files.iter().any(Reference::needs_user) && !recipient
        || !files.is_empty() && !recipient && core.address.is_none()
    {
        return Ok(error("Notify.Invalid", "required at /recipient".to_owned()));
    }
    let input = match input_of(
        &parameters,
        values.variable_bytes(),
        Some(call.call_id.to_string()),
        core,
    ) {
        Ok(input) => input,
        Err(answer) => return Ok(answer),
    };
    let (source, module, system) = match &call.caller {
        ports::Caller::System(id) => (id.as_str(), None, true),
        ports::Caller::Module(id) => (ports::SOURCE_MODULE, Some(id.as_str()), false),
    };
    let ctx = Ctx {
        tenant,
        values: &values,
        source,
        module,
        sent_by,
        node: None,
        org_node: None,
        correlation: Some(call.call_id.to_string()),
        refuse_secrets: !system,
        flow_run: None,
    };
    match super::send(api, &ctx, input).await {
        Ok(answer) => Ok(json!({"output": answer.to_json()})),
        Err(failure) => refused(failure),
    }
}

/// `report` of `kn-notify.deliveries` (R46): `{delivery, status: DELIVERED | BOUNCED, code?}`.
pub async fn report(
    api: &Api,
    tenant: &core_client::Tenant,
    call: &ports::Call,
) -> Result<Value, ApiError> {
    let input = call.input.expose();
    let delivery = input
        .get("delivery")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    let reported = input
        .get("status")
        .and_then(Value::as_str)
        .and_then(super::receipts::Reported::parse);
    let code = input.get("code").and_then(Value::as_str);
    let (Some(delivery), Some(reported)) = (delivery, reported) else {
        return Ok(error(
            "Notify.Invalid",
            "format at /delivery or /status".to_owned(),
        ));
    };
    let typed = kn_db::TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
    let mut tx = api
        .db
        .begin_tenant(
            &crate::store::scope(typed),
            kn_db::NodeBinding::root("kn-notify:receipts"),
        )
        .await
        .map_err(|_| unavailable())?;
    let outcome = super::receipts::apply(&mut tx, delivery, reported, code)
        .await
        .map_err(|_| unavailable())?;
    tx.commit().await.map_err(|_| unavailable())?;
    Ok(match outcome {
        super::receipts::Outcome::Unknown => {
            error("Notify.Invalid", "unknown at /delivery".to_owned())
        }
        other => json!({"output": {"outcome": other.label()}}),
    })
}
