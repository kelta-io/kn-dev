//! One notification to one recipient on every channel the person allows (kn-dev spec p10/13
//! R17-R29, R36, R49-R51).
//!
//! [`send`] renders the template once per channel before anything is stored (R25), then, in **one
//! `TenantTx`** with the outbox rows (R26), decides each channel in a fixed order and writes its
//! delivery:
//!
//! 1. the tenant's switch for the channel (R21), then the template's parts (R11, `NO_TEMPLATE_PART`);
//! 2. mail's suppression (R24, before any preference), then the user's preference (R20);
//! 3. a provider (R3, `NO_PROVIDER`) and the user's address on the channel (R17, `NO_DESTINATION`);
//! 4. the user's daily frequency cap (R23), then the tenant's count and cost caps (R49, R50);
//! 5. the write: mail and push through their own tables, the inbox row and its `SENT` delivery, or
//!    a `QUEUED` `channel_message` that quiet hours may hold (R22) and the connector worker sends.
//!
//! A channel that is skipped or refused by a cap is still a row, so "why did I not get it" has an
//! answer (R20, R44). The answer lists one entry per channel considered.

pub mod api;
pub mod deliveries;
pub mod events;
pub mod ops;
pub mod plan;
pub mod receipts;
pub mod retention;
pub mod store;

use std::collections::BTreeMap;

use kn_config::Secret;
use kn_nats::{EventContext, PlatformEvent};
use kn_outbox::{OutboxMessage, PartitionKey, PendingReceipt, Subject};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::Api;
use crate::channels::{self, Config, Skip, Status};
use crate::core_client::Tenant;
use crate::settings::Values;
use crate::{admission, metrics, push, template};

/// The event type, and the subject's prefix (`kn.notify.channel.queued.<tenant>`), of a
/// `channel_message` a worker sends (R26).
pub const QUEUED: &str = "kn.notify.channel.queued";

/// The ID-only queued payload.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Queued {
    /// The `channel_message` to load in the event's tenant.
    pub delivery_id: Uuid,
}

/// The send's input: the attributes of R25 and the port's `notify` input.
pub struct Input {
    /// The template.
    pub template_key: String,
    /// The requested locale.
    pub locale: Option<String>,
    /// The caller's variables.
    pub variables: Secret<Value>,
    /// The channels to consider; `None` is every channel the template has parts for.
    pub channels: Option<Vec<String>>,
    /// The caller's idempotency key (R28).
    pub idempotency_key: Option<String>,
    /// The unverified record linkage.
    pub record: Option<(String, Uuid)>,
    /// The user to notify.
    pub recipient: Option<Uuid>,
    /// A chat target, the key of a provider's `targets` (R15).
    pub target: Option<String>,
    /// R36's collapse key.
    pub collapse_key: Option<String>,
    /// Route parameters the sender names (kn-dev spec p8/27 R29): at most 20 string members,
    /// checked by `api::input_from`. They add to the record page's `{collection, id}`.
    pub params: std::collections::BTreeMap<String, String>,
    /// The number a destination verification's code goes to (R16): set only by kn-notify's own
    /// verification route, never parsed from a request (R54).
    pub to: Option<String>,
    /// What core alone may say: set only by its own port call, never parsed from a request.
    pub core: CoreOnly,
}

/// The members of a `notify` call that only core's own port call has (kn-dev specs p11/05 R20,
/// p11/06 R11, R14, R19, R20, R25). Its default is every other send.
#[derive(Default)]
pub struct CoreOnly {
    /// The files the mail carries. They go with `email` alone.
    pub attachments: Vec<crate::attachments::Reference>,
    /// An address of nobody in the tenant, in place of a recipient or a target. Only `email` goes
    /// there, and it is bulk mail: any suppression of the address stops it.
    pub address: Option<Secret<String>>,
    /// The report schedule the mail's own stop ends, for its recipient alone.
    pub stop: Option<Uuid>,
    /// What the call is for, when that has a budget of its own.
    pub purpose: Option<Purpose>,
    /// Whether neither admin log shows it.
    pub unlisted: bool,
}

/// What a call is for, when that has an hourly budget of its own (kn-dev spec p11/06 R25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A delivery of a report: `notify.reports.max-sends-per-hour`.
    ReportDelivery,
}

impl Purpose {
    /// Its name in the port and the store.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReportDelivery => "report-delivery",
        }
    }
}

/// Who sends, and under which caps.
pub struct Ctx<'a> {
    /// The tenant.
    pub tenant: &'a Tenant,
    /// Its settings.
    pub values: &'a Values,
    /// `api`, `flow`, `module` or a system module's id (R51, `email_message.source`).
    pub source: &'a str,
    /// The calling module of `source` `module`.
    pub module: Option<&'a str>,
    /// The sender.
    pub sent_by: Option<Uuid>,
    /// The caller's node (the events' node).
    pub node: Option<Uuid>,
    /// The notification's node for the brand (spec p9/08 R19).
    pub org_node: Option<Uuid>,
    /// The correlation id of the events.
    pub correlation: Option<String>,
    /// A flow's or a non-system module's send refuses a template with a secret variable.
    pub refuse_secrets: bool,
    /// The flow run of a flow's send.
    pub flow_run: Option<Uuid>,
}

/// Why a send did not happen. Names only: no variable, address or provider text.
#[derive(Debug)]
pub enum Failure {
    /// A bad attribute, at a JSON:API pointer.
    Invalid {
        /// The pointer.
        pointer: &'static str,
        /// The member's code.
        code: &'static str,
        /// The text.
        detail: &'static str,
    },
    /// The recipient does not exist.
    UnknownRecipient,
    /// The recipient is not active (R17, `409 RECIPIENT_INACTIVE`).
    RecipientInactive,
    /// The only channel named is off (R21, `409 CHANNEL_DISABLED`).
    ChannelDisabled,
    /// A chat target no provider has (R15, `422 TARGET_UNKNOWN`).
    TargetUnknown,
    /// A part failed to render (`400 TEMPLATE_RENDER_FAILED`, `meta.part`).
    Render(String),
    /// The only channel named is past a cap (R49, `429 CHANNEL_LIMIT_EXCEEDED`).
    ChannelLimit {
        /// The channel.
        channel: String,
        /// `hour` or `day`.
        window: &'static str,
        /// Seconds.
        retry_after: u64,
    },
    /// The hourly cap of the source (R51, `Notify.LimitExceeded`): seconds.
    SendLimit(u64),
    /// Another refusal (the template render, the variables): the API error.
    Api(core_api::ApiError),
    /// A dependency failed.
    Unavailable,
}

impl From<store::Error> for Failure {
    fn from(_: store::Error) -> Self {
        Self::Unavailable
    }
}

/// One entry of the answer (R25).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// The channel.
    pub channel: String,
    /// The status after the send.
    pub status: Status,
    /// Why it was skipped.
    pub skip_reason: Option<Skip>,
    /// The provider that carries it.
    pub provider: Option<String>,
}

/// The `notifications-send` resource's content.
#[derive(Clone, Debug)]
pub struct Answer {
    /// The notification's id.
    pub id: Uuid,
    /// The one locale every channel says it in (R12).
    pub locale: String,
    /// One entry per channel considered.
    pub deliveries: Vec<Delivery>,
    /// A repeat of an idempotency key (R28).
    pub replayed: bool,
}

impl Answer {
    /// The JSON the idempotency record keeps and the port answers.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "locale": self.locale,
            "deliveries": self.deliveries.iter().map(|d| {
                let mut out = Map::new();
                out.insert("channel".into(), d.channel.clone().into());
                out.insert("status".into(), d.status.as_str().into());
                if let Some(reason) = d.skip_reason {
                    out.insert("skipReason".into(), reason.as_str().into());
                }
                if let Some(provider) = &d.provider {
                    out.insert("provider".into(), provider.clone().into());
                }
                Value::Object(out)
            }).collect::<Vec<_>>(),
            "replayed": self.replayed,
        })
    }

    /// Reads an answer back from [`Answer::to_json`] with `replayed` set.
    pub fn from_json(value: &Value) -> Option<Self> {
        let status = |text: &str| match text {
            "QUEUED" => Some(Status::Queued),
            "SENDING" => Some(Status::Sending),
            "SENT" => Some(Status::Sent),
            "DELIVERED" => Some(Status::Delivered),
            "FAILED" => Some(Status::Failed),
            "BOUNCED" => Some(Status::Bounced),
            "SKIPPED" => Some(Status::Skipped),
            _ => None,
        };
        let skip = |text: &str| {
            [
                Skip::Preference,
                Skip::ChannelDisabled,
                Skip::NoDestination,
                Skip::NoTemplatePart,
                Skip::NoProvider,
                Skip::FrequencyCap,
            ]
            .into_iter()
            .find(|skip| skip.as_str() == text)
        };
        let deliveries = value
            .get("deliveries")?
            .as_array()?
            .iter()
            .map(|d| {
                Some(Delivery {
                    channel: d.get("channel")?.as_str()?.to_owned(),
                    status: status(d.get("status")?.as_str()?)?,
                    skip_reason: d.get("skipReason").and_then(Value::as_str).and_then(skip),
                    provider: d.get("provider").and_then(Value::as_str).map(str::to_owned),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            id: Uuid::parse_str(value.get("id")?.as_str()?).ok()?,
            locale: value.get("locale")?.as_str()?.to_owned(),
            deliveries,
            replayed: true,
        })
    }
}

/// The addressed channel of this send: whom the catalog row says the channel reaches.
fn addressing_of(input: &Input) -> channels::Addressing {
    if input.target.is_some() {
        channels::Addressing::Target
    } else {
        channels::Addressing::User
    }
}

/// The channels this send considers, in catalog order (R25): the named ones, or every channel of
/// the right addressing the template has parts for (and `email` always, for a user). An address has
/// `email` alone.
fn considered<'c>(
    config: &'c Config,
    input: &Input,
    has_parts: &dyn Fn(&channels::Channel) -> bool,
) -> Result<Vec<&'c channels::Channel>, Failure> {
    let addressing = addressing_of(input);
    let mail_only = input.core.address.is_some();
    let reaches = |channel: &channels::Channel| {
        channel.addressing == addressing && (!mail_only || channel.key == channels::EMAIL)
    };
    match &input.channels {
        Some(named) => named
            .iter()
            .map(|key| {
                config
                    .channel(key)
                    .filter(|channel| reaches(channel))
                    .ok_or(Failure::Invalid {
                        pointer: "/data/attributes/channels",
                        code: "unknownChannel",
                        detail: "A channel is unknown or does not reach this recipient",
                    })
            })
            .collect(),
        None => Ok(config
            .channels
            .iter()
            .filter(|channel| {
                reaches(channel) && (channel.key == channels::EMAIL || has_parts(channel))
            })
            .collect()),
    }
}

fn event(context: &EventContext, tenant: Uuid, id: Uuid) -> Result<OutboxMessage, store::Error> {
    let event = PlatformEvent::new(QUEUED, Some(tenant), context, Queued { delivery_id: id });
    let subject = Subject::new(format!("{QUEUED}.{tenant}")).map_err(|_| store::Error::Queue)?;
    let payload = event.to_bytes().map_err(|_| store::Error::Queue)?;
    Ok(OutboxMessage::new(
        subject,
        payload,
        PartitionKey::new([tenant.as_bytes().as_slice(), id.as_bytes().as_slice()]),
    )
    .with_id(event.event_id)
    .with_org_node(event.org_node_id))
}

/// What a channel decided: its entry in the answer.
/// The record page, the one route a template names that the notification's record fills.
const RECORD_ROUTE: &str = "core.app.record";

/// The route parameters of an inbox row or a push: the record page's `{collection, id}` when the
/// template routes there and the notification is about a record (kn-dev spec p8/25 R19).
/// The sender's `params` (kn-dev spec p8/27 R29) are added first; the record's own parameters
/// win on a clash.
fn route_params(
    route: &str,
    record: Option<(&str, Uuid)>,
    sent: &std::collections::BTreeMap<String, String>,
) -> Value {
    let mut params: Map<String, Value> = sent.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    if let Some((collection, id)) = record
        && route == RECORD_ROUTE
    {
        params.insert("collection".into(), json!(collection));
        params.insert("id".into(), json!(id));
    }
    Value::Object(params)
}

fn entry(channel: &str, status: Status, skip: Option<Skip>, provider: Option<&str>) -> Delivery {
    Delivery {
        channel: channel.to_owned(),
        status,
        skip_reason: skip,
        provider: provider.map(str::to_owned),
    }
}

/// Sends one notification (R25-R28). `Ok` is the answer; every refusal is a [`Failure`] and nothing
/// is stored.
pub async fn send(api: &Api, ctx: &Ctx<'_>, input: Input) -> Result<Answer, Failure> {
    let tenant_id = kn_db::TenantId::from_uuid(ctx.tenant.id).map_err(|_| Failure::Unavailable)?;
    let values = ctx.values;
    let mut tx = api
        .db
        .begin_tenant(
            &crate::store::scope(tenant_id),
            kn_db::NodeBinding::root("kn-notify:notifications"),
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
    crate::store::lock(&mut tx).await?;
    // R28: a repeat within the window answers the first answer and creates nothing.
    if let Some(key) = input.idempotency_key.as_deref()
        && let Some(first) =
            store::replay(&mut tx, ctx.source, key, values.idempotency_ttl_hours()).await?
    {
        tx.commit().await.map_err(|_| Failure::Unavailable)?;
        return Answer::from_json(&first).ok_or(Failure::Unavailable);
    }
    // R51: the hourly caps count one per call, before any channel's. A purpose has its own (kn-dev
    // spec p11/06 R25).
    let source = store::Counted::Source(ctx.source);
    let limit = match (input.core.purpose, ctx.source) {
        (Some(purpose), _) => Some((
            store::Counted::Purpose(purpose.as_str()),
            match purpose {
                Purpose::ReportDelivery => values.reports_hourly_limit(),
            },
        )),
        (None, "api") => Some((source, values.hourly_limit())),
        (None, "flow") => Some((source, values.flow_hourly_limit())),
        (None, "module") => Some((source, values.module_hourly_limit())),
        (None, _) => None,
    };
    if let Some((counted, limit)) = limit
        && let Some(delay) = store::rate_delay(&mut tx, counted, limit).await?
    {
        tx.rollback().await.map_err(|_| Failure::Unavailable)?;
        return Err(Failure::SendLimit(delay.as_secs().max(1)));
    }
    let config = Config::load(&mut tx).await?;
    // The recipient (R17) or the target (R15, R54).
    let user = match input.recipient {
        Some(id) => {
            let found = store::user(&mut tx, id)
                .await?
                .ok_or(Failure::UnknownRecipient)?;
            if found.status != "ACTIVE" {
                return Err(Failure::RecipientInactive);
            }
            Some((id, found))
        }
        None => None,
    };
    if let Some(target) = input.target.as_deref()
        && !config
            .providers
            .iter()
            .any(|provider| provider.enabled && provider.targets.contains_key(target))
    {
        return Err(Failure::TargetUnknown);
    }
    // R12: the send's locale, else the recipient's, else a device's, else the tenant default.
    let locale = match (&input.locale, &user) {
        (Some(locale), _) => Some(locale.clone()),
        (None, Some((id, found))) => match found.locale.clone() {
            Some(locale) => Some(locale),
            None => push::store::device_locale(&mut tx, *id).await?,
        },
        (None, None) => None,
    };
    let email_address = match (&input.core.address, &user) {
        (Some(address), _) => address.expose().clone(),
        (None, Some((_, found))) => found.email.clone(),
        (None, None) => String::new(),
    };
    let stop_marker = input.core.stop.map(crate::worker::stop_marker);
    let prepared = api
        .render_stoppable(
            &admission::Send {
                recipient: Secret::new(email_address.clone()),
                key: input.template_key.clone(),
                locale,
                variables: Secret::new(input.variables.expose().clone()),
                record: None,
                org_node: ctx.org_node.filter(|node| *node != ctx.tenant.id),
            },
            ctx.tenant,
            values,
            ctx.refuse_secrets,
            stop_marker.as_deref(),
        )
        .await
        .map_err(Failure::Api)?;
    // Mail to an address of nobody here is bulk mail, whatever its template says (kn-dev spec
    // p11/06 R20): who unsubscribed, complained or bounced gets none.
    let bulk = prepared.bulk || input.core.address.is_some();
    let category_key =
        channels::category_of(prepared.category.as_deref(), !prepared.bulk).to_owned();
    let category = config.category(&category_key).cloned();
    let mandatory = category.as_ref().is_some_and(|c| c.mandatory);
    let urgent = category.as_ref().is_some_and(|c| c.urgent);
    // Render every channel's parts before anything is stored (R25).
    let part_context = template::PartContext {
        tenant_name: &ctx.tenant.name,
        tenant_slug: &ctx.tenant.slug,
        tenant_brand: &prepared.brand,
        tenant_app_url: &values.tenant_app_url(&ctx.tenant.slug),
        variables: input.variables.expose(),
    };
    let limits = kn_template::Limits {
        fuel: values.fuel(),
        max_bytes: values.part_bytes(),
    };
    let own = |channel: &channels::Channel| {
        prepared
            .channels
            .as_ref()
            .and_then(|all| all.get(&channel.key))
            .is_some()
    };
    let wanted = considered(&config, &input, &|channel| {
        own(channel) || channel.key == channels::PUSH
    })?;
    if wanted.is_empty() {
        return Err(Failure::Invalid {
            pointer: "/data/attributes/channels",
            code: "unknownChannel",
            detail: "The recipient has no channel to be reached on",
        });
    }
    let lone = input
        .channels
        .as_ref()
        .is_some_and(|named| named.len() == 1);
    let mut rendered: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for channel in &wanted {
        if channel.key == channels::EMAIL {
            continue;
        }
        let parts = if channel.key == channels::PUSH && !own(channel) {
            // R11: no `channels.push` sends the subject and the text part, already rendered.
            prepared.rendered.text.as_ref().map(|text| {
                BTreeMap::from([
                    (
                        "title".to_owned(),
                        prepared.rendered.subject.expose().clone(),
                    ),
                    ("body".to_owned(), text.expose().clone()),
                ])
            })
        } else {
            match channels::render::sources_of(channel, prepared.channels.as_ref(), "", None) {
                Some(sources) => Some(
                    channels::render::render(
                        &channel.key,
                        &sources,
                        &part_context,
                        limits,
                        values.sms_max_chars(),
                    )
                    .map_err(|error| match error {
                        channels::render::Error::Part { part, .. }
                        | channels::render::Error::Refused { part, .. } => Failure::Render(part),
                    })?,
                ),
                None => None,
            }
        };
        if let Some(parts) = parts {
            rendered.insert(channel.key.clone(), parts);
        }
    }
    let now = jiff::Timestamp::now();
    let preferences = match &user {
        Some((id, _)) => store::preferences(&mut tx, *id).await?,
        None => plan::Preferences::default(),
    };
    let notification = Uuid::now_v7();
    store::record(
        &mut tx,
        &store::Sent {
            id: notification,
            source: ctx.source,
            module: ctx.module,
            key: input.idempotency_key.as_deref(),
            purpose: input.core.purpose.map(Purpose::as_str),
        },
    )
    .await?;
    let context = EventContext {
        correlation_id: ctx.correlation.clone(),
        user_id: ctx.sent_by,
        org_node: ctx.node,
    };
    let record = input.record.as_ref().map(|(kind, id)| (kind.as_str(), *id));
    let mut receipts: Vec<PendingReceipt> = Vec::new();
    let mut deliveries: Vec<Delivery> = Vec::new();
    let mut inbox_id: Option<Uuid> = None;
    // The inbox first: a push names its row (R35), and the row exists even if nothing else works.
    let mut order: Vec<&channels::Channel> = wanted.clone();
    order.sort_by_key(|channel| channel.key != channels::IN_APP);
    let mut results: BTreeMap<String, Delivery> = BTreeMap::new();
    for channel in order {
        let key = channel.key.as_str();
        let id = Uuid::now_v7();
        let caps = values.channel_limits(key);
        let base = store::Row {
            id,
            notification,
            channel: key,
            recipient: user.as_ref().map(|(id, _)| *id),
            target: input.target.as_deref(),
            category: &category_key,
            template_key: &input.template_key,
            locale: &prepared.locale,
            version: prepared.version,
            status: Status::Skipped,
            skip_reason: None,
            last_error: None,
            provider: None,
            units: 1,
            mask: None,
            payload: None,
            not_before: None,
            sent_by: ctx.sent_by,
            record,
            org_node: ctx.org_node,
            unlisted: input.core.unlisted,
        };
        let skip = |reason: Skip| (reason, key);
        // 1. The tenant's switch (R21).
        let decision: Result<(), (Skip, &str)> = 'decide: {
            if !values.channel_enabled(key) {
                if lone {
                    return Err(Failure::ChannelDisabled);
                }
                break 'decide Err(skip(Skip::ChannelDisabled));
            }
            if key != channels::EMAIL && !rendered.contains_key(key) {
                break 'decide Err(skip(Skip::NoTemplatePart));
            }
            Ok(())
        };
        if let Err((reason, _)) = decision {
            store::insert(
                &mut tx,
                &store::Row {
                    skip_reason: Some(reason),
                    ..base
                },
            )
            .await?;
            results.insert(
                key.to_owned(),
                entry(key, Status::Skipped, Some(reason), None),
            );
            continue;
        }
        // 2. Mail's suppression, then the preference (R24, R20).
        let mut suppressed = None;
        if key == channels::EMAIL {
            // A report someone called spam is not sent them again, though it is no news mail; that
            // they left the news does not stop it (kn-dev spec p11/06 R19).
            let recurring = input.core.stop.is_some();
            suppressed = api
                .suppression_that(
                    ctx.tenant.id,
                    &Secret::new(email_address.clone()),
                    values,
                    |reason| {
                        reason.stops(bulk)
                            || (recurring && reason == crate::core_client::Reason::Complaint)
                    },
                )
                .await
                .map_err(Failure::Api)?;
        }
        if suppressed.is_none()
            && user.is_some()
            && !plan::enabled(
                &preferences.rows,
                channel,
                &category_key,
                category.as_ref(),
                &input.template_key,
            )
        {
            store::insert(
                &mut tx,
                &store::Row {
                    skip_reason: Some(Skip::Preference),
                    ..base
                },
            )
            .await?;
            results.insert(
                key.to_owned(),
                entry(key, Status::Skipped, Some(Skip::Preference), None),
            );
            continue;
        }
        // 3. A provider and an address (R3, R17).
        let providers = config.providers_of(key);
        let Some(provider) = providers.first() else {
            store::insert(
                &mut tx,
                &store::Row {
                    skip_reason: Some(Skip::NoProvider),
                    ..base
                },
            )
            .await?;
            results.insert(
                key.to_owned(),
                entry(key, Status::Skipped, Some(Skip::NoProvider), None),
            );
            continue;
        };
        let user_id = user.as_ref().map(|(id, _)| *id);
        let mut address: Option<String> = None;
        let reachable = match key {
            channels::EMAIL | channels::IN_APP => true,
            channels::SMS => match user_id {
                Some(id) => {
                    address = match &input.to {
                        Some(to) => Some(to.clone()),
                        None => {
                            let verified = crate::destinations::verified(&mut tx, id).await?;
                            crate::destinations::pick(&verified).map(str::to_owned)
                        }
                    };
                    address.is_some()
                }
                None => false,
            },
            channels::PUSH => match user_id {
                Some(id) => {
                    // Kn-dev spec p6/14 R10: a browser counts while Web Push is usable.
                    push::store::reachable(
                        &mut tx,
                        id,
                        values.push_enabled() && api.web_push.usable(),
                    )
                    .await?
                }
                None => false,
            },
            _ => match (&input.target, channel.addressing) {
                (Some(target), channels::Addressing::Target) => {
                    address = providers
                        .iter()
                        .find_map(|p| p.targets.get(target))
                        .cloned();
                    address.is_some()
                }
                _ => false,
            },
        };
        if suppressed.is_none() && !reachable {
            store::insert(
                &mut tx,
                &store::Row {
                    skip_reason: Some(Skip::NoDestination),
                    ..base
                },
            )
            .await?;
            results.insert(
                key.to_owned(),
                entry(key, Status::Skipped, Some(Skip::NoDestination), None),
            );
            continue;
        }
        // 4. The user's daily cap, then the tenant's (R23, R49, R50).
        if suppressed.is_none() {
            if let Some(user_id) = user_id
                && !mandatory
                && caps.per_user_per_day > 0
                && u64::try_from(store::day_count(&mut tx, user_id, key).await?).unwrap_or(0)
                    >= caps.per_user_per_day
            {
                store::insert(
                    &mut tx,
                    &store::Row {
                        skip_reason: Some(Skip::FrequencyCap),
                        ..base
                    },
                )
                .await?;
                results.insert(
                    key.to_owned(),
                    entry(key, Status::Skipped, Some(Skip::FrequencyCap), None),
                );
                continue;
            }
            let units = if key == channels::SMS {
                rendered
                    .get(key)
                    .and_then(|parts| parts.get("text"))
                    .map_or(1, |text| plan::sms_units(text, values.sms_segment_chars()))
            } else {
                1
            };
            let cost = plan::cost(provider.unit_cost, units);
            if let Some(over) = store::take(&mut tx, key, &caps, cost).await? {
                if lone {
                    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                    return Err(Failure::ChannelLimit {
                        channel: key.to_owned(),
                        window: over.window(),
                        retry_after: 3600,
                    });
                }
                store::insert(
                    &mut tx,
                    &store::Row {
                        status: Status::Failed,
                        last_error: Some("LIMIT_EXCEEDED"),
                        provider: Some(&provider.name),
                        ..base
                    },
                )
                .await?;
                metrics::channel_delivery(key, Status::Failed.as_str());
                results.insert(
                    key.to_owned(),
                    entry(key, Status::Failed, None, Some(&provider.name)),
                );
                continue;
            }
        }
        // 5. The write.
        let parts = rendered.get(key);
        let part = |name: &str| parts.and_then(|p| p.get(name)).cloned().unwrap_or_default();
        let units = if key == channels::SMS {
            plan::sms_units(&part("text"), values.sms_segment_chars())
        } else {
            1
        };
        let delivery = match key {
            channels::EMAIL => {
                let mail = crate::store::enqueue(
                    &mut tx,
                    &api.outbox,
                    crate::store::New {
                        id,
                        recipient: &Secret::new(email_address.clone()),
                        template_key: &input.template_key,
                        locale: &prepared.locale,
                        version: prepared.version,
                        rendered: &prepared.rendered,
                        source: ctx.source,
                        module: ctx.module,
                        idempotency_key: None,
                        record,
                        sent_by: ctx.sent_by,
                        flow_run: ctx.flow_run,
                        bulk,
                        suppressed,
                        headers: None,
                        message_id: None,
                        org_node: ctx.org_node.filter(|node| *node != ctx.tenant.id),
                    },
                    &context,
                )
                .await?;
                receipts.extend(mail.1);
                // A suppressed mail is over, so it carries nothing.
                let files = &input.core.attachments;
                let attachments = (!files.is_empty() && mail.0.status != "SUPPRESSED")
                    .then_some(sqlx::types::Json(files));
                sqlx::query("UPDATE notify.email_message SET user_id=$3, notification_id=$4, category=$5, attachments=$6, stop_schedule_id=$7, unlisted=$8 WHERE tenant_id=$1 AND id=$2")
                    .bind(ctx.tenant.id)
                    .bind(id)
                    .bind(user_id)
                    .bind(notification)
                    .bind(&category_key)
                    .bind(attachments)
                    .bind(input.core.stop)
                    .bind(input.core.unlisted)
                    .execute(tx.conn())
                    .await
                    .map_err(|_| Failure::Unavailable)?;
                let status = if mail.0.status == "SUPPRESSED" {
                    Status::Skipped
                } else {
                    Status::Queued
                };
                // The log keeps mail's own vocabulary: `SUPPRESSED` is not `SKIPPED` (R44).
                Delivery {
                    channel: key.to_owned(),
                    status: if mail.0.status == "SUPPRESSED" {
                        Status::Skipped
                    } else {
                        status
                    },
                    skip_reason: None,
                    provider: Some(provider.name.clone()),
                }
            }
            channels::IN_APP => {
                let new_row = Uuid::now_v7();
                let row_id = store::inbox_write(
                    &mut tx,
                    &store::Inbox {
                        id: new_row,
                        recipient: user_id.ok_or(Failure::Unavailable)?,
                        title: &part("title"),
                        body: &part("body"),
                        route: Some(part("route"))
                            .filter(|route| !route.is_empty())
                            .as_deref(),
                        params: &route_params(&part("route"), record, &input.params),
                        category: &category_key,
                        template_key: &input.template_key,
                        collapse_key: input.collapse_key.as_deref(),
                        delivery: id,
                        sent_by: ctx.sent_by,
                    },
                )
                .await?;
                inbox_id = Some(row_id);
                // Kn-dev spec p8/27 R13: the row's record event, in this transaction.
                let change = if row_id == new_row {
                    events::Change::Created
                } else {
                    events::Change::Collapsed
                };
                receipts.push(events::emit(&mut tx, &api.outbox, &context, row_id, change).await?);
                store::insert(
                    &mut tx,
                    &store::Row {
                        status: Status::Sent,
                        provider: Some(&provider.name),
                        ..base
                    },
                )
                .await?;
                entry(key, Status::Sent, None, Some(&provider.name))
            }
            channels::PUSH => {
                let title = Secret::new(part("title"));
                let body = Secret::new(part("body"));
                let route_part = parts.and_then(|p| p.get("route")).cloned();
                let route = match (&inbox_id, &route_part) {
                    (_, Some(route)) if push::is_route(route) => route.clone(),
                    _ => channels::INBOX_ROUTE.to_owned(),
                };
                let pending = push::store::enqueue(
                    &mut tx,
                    &api.outbox,
                    push::store::New {
                        id,
                        recipient: user_id.ok_or(Failure::Unavailable)?,
                        sent_by: ctx.sent_by.or(user_id).unwrap_or(id),
                        template_key: &input.template_key,
                        locale: &prepared.locale,
                        version: prepared.version,
                        title: &title,
                        body: &body,
                        route: &route,
                        params: &route_params(&route, record, &input.params),
                        web_path: &parts
                            .map_or_else(|| "/".to_owned(), channels::render::web_path_of),
                    },
                    &context,
                )
                .await?;
                receipts.push(pending);
                let hold = plan::defer_until(
                    preferences.quiet.as_ref(),
                    channel,
                    urgent,
                    now,
                    values.quiet_max_defer_hours(),
                );
                sqlx::query("UPDATE notify.push_message SET notification_id=$3, category=$4, inbox_id=$5, collapse_key=$6, next_attempt_at=COALESCE(to_timestamp($7::bigint), next_attempt_at), unlisted=$8 WHERE tenant_id=$1 AND id=$2")
                    .bind(ctx.tenant.id)
                    .bind(id)
                    .bind(notification)
                    .bind(&category_key)
                    .bind(inbox_id)
                    .bind(input.collapse_key.as_deref())
                    .bind(hold.map(|at| at.as_second()))
                    .bind(input.core.unlisted)
                    .execute(tx.conn())
                    .await
                    .map_err(|_| Failure::Unavailable)?;
                entry(key, Status::Queued, None, Some(&provider.name))
            }
            _ => {
                // A connector provider: the worker calls it (R6, R55).
                let payload = json!({
                    "parts": parts,
                    "to": address,
                    "target": input.target,
                });
                let hold = plan::defer_until(
                    preferences.quiet.as_ref(),
                    channel,
                    urgent,
                    now,
                    values.quiet_max_defer_hours(),
                );
                store::insert(
                    &mut tx,
                    &store::Row {
                        status: Status::Queued,
                        provider: Some(&provider.name),
                        units,
                        mask: address
                            .as_deref()
                            .filter(|_| key == channels::SMS)
                            .map(plan::mask)
                            .as_deref(),
                        payload: Some(&payload),
                        not_before: hold.map(|at| at.as_second()),
                        ..base
                    },
                )
                .await?;
                receipts.push(
                    api.outbox
                        .enqueue(&mut tx, event(&context, ctx.tenant.id, id)?)
                        .await
                        .map_err(|_| Failure::Unavailable)?,
                );
                entry(key, Status::Queued, None, Some(&provider.name))
            }
        };
        metrics::channel_delivery(key, delivery.status.as_str());
        results.insert(key.to_owned(), delivery);
    }
    // The answer lists the channels in the order they were considered.
    for channel in &wanted {
        if let Some(found) = results.remove(&channel.key) {
            deliveries.push(found);
        }
    }
    let answer = Answer {
        id: notification,
        locale: prepared.locale.clone(),
        deliveries,
        replayed: false,
    };
    store::finish(&mut tx, notification, &answer.to_json()).await?;
    api.outbox
        .commit(tx, receipts)
        .await
        .map_err(|_| Failure::Unavailable)?;
    Ok(answer)
}

#[cfg(test)]
mod tests;
