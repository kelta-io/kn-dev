//! The notification routes (kn-dev spec p10/13 R16, R25, R32, R43, R52; kn-protocol
//! `openapi/notify/{notifications,deliveries,inbox}.yaml`) and the parsing the port `notify`
//! operation and the flow action share.

use std::sync::Arc;

use axum::{
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use core_api::{
    ApiError,
    body::{self, Target},
};
use core_metadata::{FieldError, WriteError};
use kn_config::Secret;
use kn_jsonapi::Source;
use kn_nats::EventContext;
use serde_json::{Map, Value, json};
use sqlx::Row as _;
use uuid::Uuid;

use super::{CoreOnly, Ctx, Failure, Input, deliveries};
use crate::api::{Api, Caller, bytes, context, error, unavailable};
use crate::channels::{self, SEND_NOTIFICATIONS, VIEW_NOTIFICATION_LOG};
use crate::{destinations, store};
use core_api::Context;

/// `POST` of a send.
pub const NOTIFICATIONS: &str = "/{slug}/api/notify/notifications";
/// The cross-channel log.
pub const DELIVERIES: &str = "/{slug}/api/notify/deliveries";
/// One delivery.
pub const DELIVERY: &str = "/{slug}/api/notify/deliveries/{id}";
/// The bulk read of the caller's inbox (R32).
pub const INBOX_READS: &str = "/{slug}/api/notify/inbox-reads";
/// The channel usage (R52).
pub const CHANNEL_USAGE: &str = "/{slug}/api/notify/channel-usage";
/// A destination verification (R16).
pub const VERIFICATIONS: &str = "/{slug}/api/notify/destination-verifications";
/// One verification.
pub const VERIFICATION: &str = "/{slug}/api/notify/destination-verifications/{id}";

fn invalid_at(pointer: &str, code: &str, text: &str) -> ApiError {
    WriteError::Validation(vec![FieldError::new("_record", code, text)])
        .into_api()
        .with_source(Source::Pointer(pointer.to_owned()))
}

trait IntoApi {
    fn into_api(self) -> ApiError;
}
impl IntoApi for WriteError {
    fn into_api(self) -> ApiError {
        self.into()
    }
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found")
}

/// A refusal of the send as the JSON:API error of its name (R15, R17, R21, R49, R51).
pub fn failure_error(failure: Failure) -> ApiError {
    match failure {
        Failure::Invalid {
            pointer,
            code,
            detail,
        } => invalid_at(pointer, code, detail),
        Failure::UnknownRecipient => invalid_at(
            "/data/relationships/recipient",
            "unknown",
            "The recipient must be a user of the tenant",
        ),
        Failure::RecipientInactive => ApiError::new(
            StatusCode::CONFLICT,
            "RECIPIENT_INACTIVE",
            "The recipient is not an active user",
        ),
        Failure::ChannelDisabled => ApiError::new(
            StatusCode::CONFLICT,
            "CHANNEL_DISABLED",
            "The channel is switched off for this workspace",
        ),
        Failure::TargetUnknown => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TARGET_UNKNOWN",
            "No provider has this target",
        )
        .with_source(Source::Pointer("/data/attributes/target".to_owned())),
        Failure::Render(part) => ApiError::new(
            StatusCode::BAD_REQUEST,
            "TEMPLATE_RENDER_FAILED",
            "Template rendering failed",
        )
        .with_source(Source::Pointer("/data/attributes/templateKey".to_owned()))
        .with_meta(Map::from_iter([("part".to_owned(), part.into())])),
        Failure::ChannelLimit {
            channel,
            window,
            retry_after,
        } => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "CHANNEL_LIMIT_EXCEEDED",
            "The channel's limit is spent",
        )
        .with_meta(Map::from_iter([
            ("channel".to_owned(), channel.into()),
            ("window".to_owned(), window.into()),
        ]))
        .with_retry_after(u32::try_from(retry_after).unwrap_or(3600)),
        Failure::SendLimit(seconds) => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "SEND_LIMIT_EXCEEDED",
            "The notification send limit is spent",
        )
        .with_retry_after(u32::try_from(seconds).unwrap_or(3600)),
        Failure::Api(error) => error,
        Failure::Unavailable => unavailable(),
    }
}

fn channel_keys(value: Value) -> Result<Vec<String>, ApiError> {
    let at = "/data/attributes/channels";
    let Value::Array(items) = value else {
        return Err(invalid_at(
            at,
            "type",
            "Channels must be a list of channel keys",
        ));
    };
    let mut keys: Vec<String> = Vec::new();
    for item in items {
        match item {
            Value::String(key) if channels::is_channel_key(&key) && !keys.contains(&key) => {
                keys.push(key);
            }
            _ => {
                return Err(invalid_at(
                    at,
                    "format",
                    "A channel key is a unique `^[a-z][a-z0-9-]{0,30}$`",
                ));
            }
        }
    }
    if keys.is_empty() || keys.len() > 16 {
        return Err(invalid_at(at, "size", "Name one to sixteen channels"));
    }
    Ok(keys)
}

/// Reads the attributes of R25 (the request's `attributes` and the port's `notify` input share
/// them) with `recipient` already resolved from the relationship or the port's id.
pub fn input_from(
    mut attributes: Map<String, Value>,
    recipient: Option<Uuid>,
    variable_bytes: usize,
    core: CoreOnly,
) -> Result<Input, ApiError> {
    let text = |attributes: &mut Map<String, Value>, name: &str| match attributes.remove(name) {
        Some(Value::String(value)) => Ok(Some(value)),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(invalid_at(
            &format!("/data/attributes/{name}"),
            "type",
            "The attribute must be a string",
        )),
    };
    let template_key = text(&mut attributes, "templateKey")?.ok_or_else(|| {
        invalid_at(
            "/data/attributes/templateKey",
            "required",
            "The template key is required",
        )
    })?;
    let locale = text(&mut attributes, "locale")?;
    let variables = match attributes.remove("variables") {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(Value::Object(variables)) => Value::Object(variables),
        Some(_) => {
            return Err(invalid_at(
                "/data/attributes/variables",
                "type",
                "Variables must be an object",
            ));
        }
    };
    if serde_json::to_vec(&variables).map_or(usize::MAX, |bytes| bytes.len()) > variable_bytes {
        return Err(invalid_at(
            "/data/attributes/variables",
            "size",
            "Variables are too large",
        ));
    }
    let channels = attributes
        .remove("channels")
        .map(channel_keys)
        .transpose()?;
    let idempotency_key = text(&mut attributes, "idempotencyKey")?;
    if idempotency_key
        .as_ref()
        .is_some_and(|key| key.is_empty() || key.len() > 200)
    {
        return Err(invalid_at(
            "/data/attributes/idempotencyKey",
            "size",
            "One to 200 characters",
        ));
    }
    let target = text(&mut attributes, "target")?;
    if target.as_ref().is_some_and(|target| {
        target.is_empty()
            || target.len() > 63
            || !target
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }) {
        return Err(invalid_at(
            "/data/attributes/target",
            "format",
            "A target key is lower-case letters, digits and '-'",
        ));
    }
    let collapse_key = text(&mut attributes, "collapseKey")?;
    if collapse_key.as_ref().is_some_and(|key| {
        key.is_empty()
            || key.len() > 100
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
    }) {
        return Err(invalid_at(
            "/data/attributes/collapseKey",
            "format",
            "A collapse key is `^[A-Za-z0-9_.:-]{1,100}$`",
        ));
    }
    let params = match attributes.remove("params") {
        None | Some(Value::Null) => std::collections::BTreeMap::new(),
        Some(Value::Object(params)) => params_from(params)?,
        Some(_) => {
            return Err(invalid_at(
                "/data/attributes/params",
                "type",
                "Params must be an object",
            ));
        }
    };
    let record = match attributes.remove("record") {
        None | Some(Value::Null) => None,
        Some(Value::Object(record)) => {
            let kind = record.get("type").and_then(Value::as_str);
            let id = record
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok());
            match (kind, id) {
                (Some(kind), Some(id))
                    if !kind.is_empty() && kind.len() <= 63 && record.len() == 2 =>
                {
                    Some((kind.to_owned(), id))
                }
                _ => {
                    return Err(invalid_at(
                        "/data/attributes/record",
                        "format",
                        "A record is {type, id}",
                    ));
                }
            }
        }
        Some(_) => {
            return Err(invalid_at(
                "/data/attributes/record",
                "type",
                "The record must be an object",
            ));
        }
    };
    if let Some(name) = attributes.keys().next() {
        return Err(invalid_at(
            &format!("/data/attributes/{name}"),
            "unknown",
            "Unsupported attribute",
        ));
    }
    // R15, R25: exactly one of a recipient and a target; there is no address member (R54). Core's own
    // port call names an address beside these attributes, so it has neither.
    if usize::from(recipient.is_some())
        + usize::from(target.is_some())
        + usize::from(core.address.is_some())
        != 1
    {
        return Err(invalid_at(
            "/data/relationships/recipient",
            "required",
            "Name exactly one of a recipient and a target",
        ));
    }
    Ok(Input {
        template_key,
        locale,
        variables: Secret::new(variables),
        channels,
        idempotency_key,
        record,
        recipient,
        target,
        collapse_key,
        params,
        to: None,
        core,
    })
}

/// R29: at most 20 members, keys `^[a-zA-Z][a-zA-Z0-9_]{0,63}$`, values strings of at most 200
/// characters; the pointer names the member.
fn params_from(
    params: Map<String, Value>,
) -> Result<std::collections::BTreeMap<String, String>, ApiError> {
    if params.len() > 20 {
        return Err(invalid_at(
            "/data/attributes/params",
            "size",
            "At most 20 params",
        ));
    }
    let mut out = std::collections::BTreeMap::new();
    for (key, value) in params {
        let at = format!("/data/attributes/params/{key}");
        let bytes = key.as_bytes();
        let key_ok = !bytes.is_empty()
            && bytes.len() <= 64
            && bytes[0].is_ascii_alphabetic()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_');
        if !key_ok {
            return Err(invalid_at(
                "/data/attributes/params",
                "format",
                "A param key is `^[a-zA-Z][a-zA-Z0-9_]{0,63}$`",
            ));
        }
        match value {
            Value::String(text) if text.chars().count() <= 200 => {
                out.insert(key, text);
            }
            Value::String(_) => {
                return Err(invalid_at(
                    &at,
                    "size",
                    "A param value is at most 200 characters",
                ));
            }
            _ => return Err(invalid_at(&at, "type", "A param value is a string")),
        }
    }
    Ok(out)
}

fn recipient_of(relationships: Option<&Value>) -> Result<Option<Uuid>, ApiError> {
    let at = "/data/relationships/recipient";
    let Some(relationships) = relationships else {
        return Ok(None);
    };
    if let Some(name) = relationships
        .as_object()
        .and_then(|object| object.keys().find(|name| name.as_str() != "recipient"))
    {
        return Err(invalid_at(
            &format!("/data/relationships/{name}"),
            "unknown",
            "Unsupported relationship",
        ));
    }
    let Some(data) = relationships.get("recipient").and_then(|r| r.get("data")) else {
        return Ok(None);
    };
    if data.is_null() {
        return Ok(None);
    }
    if data.get("type").and_then(Value::as_str) != Some("users") {
        return Err(invalid_at(
            at,
            "type",
            "The recipient must be a users identifier",
        ));
    }
    data.get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .map(Some)
        .ok_or_else(|| invalid_at(at, "format", "The recipient id must be a UUID"))
}

/// The `notifications-send` resource.
pub fn resource(answer: &super::Answer, recipient: Option<Uuid>, slug: &str) -> Value {
    let mut data = json!({
        "type": "notifications-send",
        "id": answer.id,
        "attributes": {
            "locale": answer.locale,
            "replayed": answer.replayed,
            "deliveries": answer.to_json()["deliveries"],
        },
        "links": {"self": format!("/{slug}/api/notify/notifications/{}", answer.id)},
    });
    if let Some(recipient) = recipient {
        data["relationships"] = json!({"recipient": {"data": {"type": "users", "id": recipient}}});
    }
    data
}

fn ctx_of<'a>(api: &'a Api, caller: &'a Caller, context: &Context) -> Ctx<'a> {
    let _ = api;
    Ctx {
        tenant: &caller.tenant,
        values: &caller.values,
        source: "api",
        module: None,
        sent_by: Some(caller.user),
        node: Some(caller.node),
        org_node: caller.org_node,
        correlation: Some(context.request_id.as_str().to_owned()),
        refuse_secrets: false,
        flow_run: None,
    }
}

/// `POST /{slug}/api/notify/notifications` (`SEND_NOTIFICATIONS`).
pub async fn send(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api
            .caller_with(&parts, &slug, Some(SEND_NOTIFICATIONS))
            .await?;
        let mut data = body::resource_object(
            &bytes(body, caller.values.body_bytes()).await?,
            Target::Create("notifications-send"),
        )?;
        let relationships = data.remove("relationships");
        let attributes = match data.remove("attributes") {
            Some(Value::Object(attributes)) => attributes,
            None => Map::new(),
            Some(_) => {
                return Err(invalid_at(
                    "/data/attributes",
                    "type",
                    "Attributes must be an object",
                ));
            }
        };
        if let Some(name) = data.keys().find(|name| name.as_str() != "type") {
            return Err(invalid_at(
                &format!("/data/{name}"),
                "unknown",
                "Unsupported member",
            ));
        }
        let recipient = recipient_of(relationships.as_ref())?;
        let input = input_from(
            attributes,
            recipient,
            caller.values.variable_bytes(),
            CoreOnly::default(),
        )?;
        let answer = super::send(&api, &ctx_of(&api, &caller, &context), input)
            .await
            .map_err(failure_error)?;
        let mut response = context.document(
            StatusCode::CREATED,
            &json!({"data": resource(&answer, recipient, &slug)}),
        );
        let location = context
            .links
            .path(&["notify", "notifications", &answer.id.to_string()]);
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&location).map_err(|_| unavailable())?,
        );
        Ok::<_, ApiError>(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => error(&context, failure),
    }
}

async fn tenant_tx<'a>(
    api: &'a Api,
    caller: &Caller,
    site: &'static str,
) -> Result<kn_db::TenantTx<'a>, ApiError> {
    let binding = match site {
        "kn-notify:deliveries" => kn_db::NodeBinding::root("kn-notify:deliveries"),
        "kn-notify:channel-usage" => kn_db::NodeBinding::root("kn-notify:channel-usage"),
        "kn-notify:inbox" => kn_db::NodeBinding::root("kn-notify:inbox"),
        _ => kn_db::NodeBinding::root("kn-notify:destinations"),
    };
    api.db
        .begin_tenant(&store::scope(caller.tenant_id), binding)
        .await
        .map_err(|_| unavailable())
}

/// Whether the caller reads the whole log (`VIEW_NOTIFICATION_LOG`); a member reads their own.
async fn log_reader(
    api: &Api,
    parts: &axum::http::request::Parts,
    slug: &str,
) -> Result<(Caller, bool), ApiError> {
    match api
        .caller_with(parts, slug, Some(VIEW_NOTIFICATION_LOG))
        .await
    {
        Ok(caller) => Ok((caller, true)),
        Err(_) => Ok((api.caller_with(parts, slug, None).await?, false)),
    }
}

/// `GET /{slug}/api/notify/deliveries` (R43).
pub async fn list_deliveries(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let (caller, reader) = log_reader(&api, &parts, &slug).await?;
        let query =
            deliveries::Query::parse(parts.uri.query().unwrap_or_default(), caller.user, reader)
                .map_err(|(pointer, detail)| invalid_at(&pointer, "invalid", detail))?;
        let mut tx = tenant_tx(&api, &caller, "kn-notify:deliveries").await?;
        let page = deliveries::list(&mut tx, &query)
            .await
            .map_err(|_| unavailable())?;
        tx.commit().await.map_err(|_| unavailable())?;
        let (data, next) = deliveries::resources(&page, &slug, query.size);
        let mut links = json!({"self": format!("/{slug}/api/notify/deliveries")});
        if let Some(next) = next {
            links["next"] = json!(format!(
                "/{slug}/api/notify/deliveries?page[after]={next}&page[size]={}",
                query.size
            ));
        }
        Ok::<_, ApiError>(json!({"data": data, "links": links}))
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}

/// `GET /{slug}/api/notify/deliveries/{id}` (R43).
pub async fn get_delivery(
    State(api): State<Arc<Api>>,
    Path((slug, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let (caller, reader) = log_reader(&api, &parts, &slug).await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let mut tx = tenant_tx(&api, &caller, "kn-notify:deliveries").await?;
        let row = deliveries::one(&mut tx, id, (!reader).then_some(caller.user))
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(not_found)?;
        tx.commit().await.map_err(|_| unavailable())?;
        Ok::<_, ApiError>(json!({"data": deliveries::resource(&row, &slug)}))
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}

/// `GET /{slug}/api/notify/channel-usage` (`VIEW_NOTIFICATION_LOG`, R52).
pub async fn channel_usage(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api
            .caller_with(&parts, &slug, Some(VIEW_NOTIFICATION_LOG))
            .await?;
        let mut tx = tenant_tx(&api, &caller, "kn-notify:channel-usage").await?;
        let config = channels::Config::load(&mut tx).await.map_err(|_| unavailable())?;
        let mut data = Vec::new();
        for channel in &config.channels {
            let key = channel.key.as_str();
            let limits = caller.values.channel_limits(key);
            let (hour_count, hour_cost) = reading(&mut tx, key, super::store::Span::Hour).await?;
            let (day_count, day_cost) = reading(&mut tx, key, super::store::Span::Day).await?;
            data.push(json!({
                "type": "channel-usage",
                "id": key,
                "attributes": {
                    "channel": key,
                    "hour": {"count": hour_count, "cost": hour_cost.to_string(), "maxCount": limits.per_hour, "maxCost": Value::Null},
                    "day": {"count": day_count, "cost": day_cost.to_string(), "maxCount": limits.per_day, "maxCost": limits.cost_per_day.map(|c| c.to_string())},
                },
                "links": {"self": format!("/{slug}/api/notify/channel-usage/{key}")},
            }));
        }
        tx.commit().await.map_err(|_| unavailable())?;
        Ok::<_, ApiError>(json!({"data": data, "links": {"self": format!("/{slug}/api/notify/channel-usage")}}))
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}

/// A window's count and cost without locking or resetting it: an ended window reads zero.
async fn reading(
    tx: &mut kn_db::TenantTx<'_>,
    channel: &str,
    span: super::store::Span,
) -> Result<(i64, rust_decimal::Decimal), ApiError> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT count, cost::text AS cost FROM notify.channel_usage WHERE tenant_id=$1 AND channel=$2 AND span=$3 AND window_start >= CASE WHEN $3='hour' THEN date_trunc('hour', clock_timestamp()) ELSE date_trunc('day', clock_timestamp() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC' END",
    )
    .bind(tenant)
    .bind(channel)
    .bind(span.as_str())
    .fetch_optional(tx.conn())
    .await
    .map_err(|_| unavailable())?;
    Ok(match row {
        Some(row) => (
            row.try_get("count").map_err(|_| unavailable())?,
            row.try_get::<String, _>("cost")
                .map_err(|_| unavailable())?
                .parse()
                .unwrap_or_default(),
        ),
        None => (0, rust_decimal::Decimal::ZERO),
    })
}

/// `POST /{slug}/api/notify/inbox-reads` (R32): marks the caller's unread rows at or before
/// `before` read and answers the count.
pub async fn inbox_reads(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        let mut data = body::resource_object(
            &bytes(body, caller.values.body_bytes()).await?,
            Target::Create("inbox-reads"),
        )?;
        let mut attributes = match data.remove("attributes") {
            Some(Value::Object(attributes)) => attributes,
            None => Map::new(),
            Some(_) => return Err(invalid_at("/data/attributes", "type", "Attributes must be an object")),
        };
        let before = match attributes.remove("before") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(
                text.parse::<jiff::Timestamp>()
                    .map_err(|_| invalid_at("/data/attributes/before", "format", "A date-time"))?,
            ),
            Some(_) => return Err(invalid_at("/data/attributes/before", "type", "A date-time")),
        };
        if let Some(name) = attributes.keys().next() {
            return Err(invalid_at(&format!("/data/attributes/{name}"), "unknown", "Unsupported attribute"));
        }
        let mut tx = tenant_tx(&api, &caller, "kn-notify:inbox").await?;
        let tenant = tx.tenant().as_uuid();
        let changed: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE public.notification SET read_at=now(), updated_at=now(), updated_by=$2 WHERE tenant_id=$1 AND recipient_id=$2 AND read_at IS NULL AND created_at <= COALESCE(to_timestamp($3::double precision), now()) RETURNING id",
        )
        .bind(tenant)
        .bind(caller.user)
        .bind(before.map(|at| at.as_microsecond() as f64 / 1e6))
        .fetch_all(tx.conn())
        .await
        .map_err(|_| unavailable())?;
        let updated = changed.len();
        // Kn-dev spec p8/27 R13: one record event per row it changed, in this transaction.
        let event_context = kn_nats::EventContext {
            correlation_id: None,
            user_id: Some(caller.user),
            org_node: None,
        };
        let mut receipts = Vec::with_capacity(changed.len());
        for id in changed {
            receipts.push(
                super::events::emit(&mut tx, &api.outbox, &event_context, id, super::events::Change::Read)
                    .await
                    .map_err(|_| unavailable())?,
            );
        }
        api.outbox.commit(tx, receipts).await.map_err(|_| unavailable())?;
        crate::metrics::inbox_read();
        let id = Uuid::now_v7();
        let mut response = context.document(
            StatusCode::CREATED,
            &json!({
                "data": {
                    "type": "inbox-reads",
                    "id": id,
                    "attributes": {"before": before.map(|at| at.to_string())},
                    "links": {"self": format!("/{slug}/api/notify/inbox-reads/{id}")},
                },
                "meta": {"updated": updated},
            }),
        );
        let location = context.links.path(&["notify", "inbox-reads", &id.to_string()]);
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&location).map_err(|_| unavailable())?,
        );
        Ok::<_, ApiError>(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => error(&context, failure),
    }
}

fn verification_resource(
    id: Uuid,
    address: &str,
    status: &str,
    expires: jiff::Timestamp,
    attempts_left: i32,
    slug: &str,
) -> Value {
    json!({
        "type": "destination-verifications",
        "id": id,
        "attributes": {
            "channel": "sms",
            "address": destinations::mask(address),
            "status": status,
            "expiresAt": expires.to_string(),
            "attemptsLeft": attempts_left,
        },
        "links": {"self": format!("/{slug}/api/notify/destination-verifications/{id}")},
    })
}

/// `POST /{slug}/api/notify/destination-verifications` (R16): sends a code to the caller's own
/// number. The code reaches the number through the ordinary send over the `sms` channel.
pub async fn start_verification(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        let mut data = body::resource_object(
            &bytes(body, caller.values.body_bytes()).await?,
            Target::Create("destination-verifications"),
        )?;
        let mut attributes = match data.remove("attributes") {
            Some(Value::Object(attributes)) => attributes,
            _ => {
                return Err(invalid_at(
                    "/data/attributes",
                    "required",
                    "Attributes are required",
                ));
            }
        };
        let address = match attributes.remove("address") {
            Some(Value::String(address)) if is_e164(&address) => address,
            _ => {
                return Err(invalid_at(
                    "/data/attributes/address",
                    "pattern",
                    "An E.164 number such as +15551234567",
                ));
            }
        };
        if attributes.remove("channel") != Some(Value::String("sms".to_owned())) {
            return Err(invalid_at(
                "/data/attributes/channel",
                "enum",
                "The channel is sms",
            ));
        }
        if let Some(name) = attributes.keys().next() {
            return Err(invalid_at(
                &format!("/data/attributes/{name}"),
                "unknown",
                "Unsupported attribute",
            ));
        }
        let (ttl, per_hour) = caller.values.verification();
        let mut tx = tenant_tx(&api, &caller, "kn-notify:destinations").await?;
        crate::store::lock(&mut tx)
            .await
            .map_err(|_| unavailable())?;
        let started = destinations::started_last_hour(&mut tx, caller.user)
            .await
            .map_err(|_| unavailable())?;
        if u64::try_from(started).unwrap_or(u64::MAX) >= per_hour {
            tx.rollback().await.map_err(|_| unavailable())?;
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "VERIFICATION_LIMIT_EXCEEDED",
                "Too many verifications started this hour",
            )
            .with_retry_after(3600));
        }
        let started = destinations::start(
            &mut tx,
            caller.user,
            &address,
            i64::try_from(ttl).unwrap_or(600),
        )
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(unavailable)?;
        tx.commit().await.map_err(|_| unavailable())?;
        // The code goes out through the ordinary send; it is the only place it is rendered.
        let mut variables = Map::new();
        variables.insert(
            "code".to_owned(),
            Value::String(started.code.expose().clone()),
        );
        let sent = super::send(
            &api,
            &Ctx {
                source: "kn-notify",
                ..ctx_of(&api, &caller, &context)
            },
            Input {
                template_key: "notify.destination_code".to_owned(),
                locale: None,
                variables: Secret::new(Value::Object(variables)),
                channels: Some(vec![channels::SMS.to_owned()]),
                idempotency_key: None,
                record: None,
                recipient: Some(caller.user),
                target: None,
                collapse_key: None,
                params: std::collections::BTreeMap::new(),
                to: Some(address.clone()),
                core: CoreOnly::default(),
            },
        )
        .await
        .map_err(failure_error)?;
        drop(sent);
        let resource = verification_resource(
            started.id,
            &address,
            "PENDING",
            started.expires_at,
            destinations::MAX_ATTEMPTS,
            &slug,
        );
        let mut response = context.document(StatusCode::CREATED, &json!({"data": resource}));
        let location = context.links.path(&[
            "notify",
            "destination-verifications",
            &started.id.to_string(),
        ]);
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&location).map_err(|_| unavailable())?,
        );
        Ok::<_, ApiError>(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => error(&context, failure),
    }
}

/// `PATCH /{slug}/api/notify/destination-verifications/{id}` (R16): confirms with the code.
pub async fn confirm_verification(
    State(api): State<Arc<Api>>,
    Path((slug, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let mut data = body::resource_object(
            &bytes(body, caller.values.body_bytes()).await?,
            Target::Update("destination-verifications", &id.to_string()),
        )?;
        let mut attributes = match data.remove("attributes") {
            Some(Value::Object(attributes)) => attributes,
            _ => return Err(invalid_at("/data/attributes", "required", "Attributes are required")),
        };
        let code = match attributes.remove("code") {
            Some(Value::String(code)) if code.len() == destinations::CODE_DIGITS && code.bytes().all(|b| b.is_ascii_digit()) => {
                Secret::new(code)
            }
            _ => return Err(invalid_at("/data/attributes/code", "pattern", "A six-digit code")),
        };
        let mut tx = tenant_tx(&api, &caller, "kn-notify:destinations").await?;
        let (pending, destination) = destinations::load(&mut tx, caller.user, id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(not_found)?;
        let verdict = destinations::check(&pending, code.expose(), jiff::Timestamp::now());
        destinations::apply(&mut tx, &pending, destination, verdict)
            .await
            .map_err(|_| unavailable())?;
        let address: String = sqlx::query("SELECT address FROM public.notification_destination WHERE tenant_id=$1 AND id=$2")
            .bind(tx.tenant().as_uuid())
            .bind(destination)
            .fetch_one(tx.conn())
            .await
            .and_then(|row| row.try_get("address"))
            .map_err(|_| unavailable())?;
        // A wrong code's attempt is stored even though the answer is an error.
        tx.commit().await.map_err(|_| unavailable())?;
        match verdict {
            destinations::Verdict::Verified => Ok(json!({"data": verification_resource(id, &address, "VERIFIED", pending.expires_at, destinations::MAX_ATTEMPTS - pending.attempts, &slug)})),
            destinations::Verdict::Wrong(left) => Err(invalid_at("/data/attributes/code", "mismatch", "The code is wrong").with_meta(Map::from_iter([("attemptsLeft".to_owned(), left.into())]))),
            destinations::Verdict::Exhausted => Err(ApiError::new(StatusCode::CONFLICT, "CODE_ATTEMPTS_EXHAUSTED", "Five wrong codes ended the verification")),
            destinations::Verdict::Expired => Err(ApiError::new(StatusCode::CONFLICT, "CODE_EXPIRED", "The code has expired")),
            destinations::Verdict::Closed => Err(ApiError::new(StatusCode::CONFLICT, "CODE_ATTEMPTS_EXHAUSTED", "The verification is closed")),
        }
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}

/// `^\+[1-9][0-9]{6,14}$`.
pub fn is_e164(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('+') else {
        return false;
    };
    (7..=15).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !digits.starts_with('0')
}

#[allow(dead_code)]
fn _context(_: &EventContext) {}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn attrs(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    /// R25, R54: exactly one of a recipient and a target; no address member exists.
    #[test]
    fn one_recipient_or_one_target_and_no_address() {
        let user = Some(Uuid::now_v7());
        let base = || attrs(json!({"templateKey": "a.b"}));
        assert!(input_from(base(), user, 1000, CoreOnly::default()).is_ok());
        assert!(
            input_from(
                attrs(json!({"templateKey": "a.b", "target": "ops"})),
                None,
                1000,
                CoreOnly::default()
            )
            .is_ok()
        );
        assert!(input_from(base(), None, 1000, CoreOnly::default()).is_err());
        assert!(
            input_from(
                attrs(json!({"templateKey": "a.b", "target": "ops"})),
                user,
                1000,
                CoreOnly::default()
            )
            .is_err()
        );
        for member in ["to", "phone", "address", "token", "url"] {
            let mut body = base();
            body.insert(member.to_owned(), json!("+15551234567"));
            assert!(
                input_from(body, user, 1000, CoreOnly::default()).is_err(),
                "{member}"
            );
        }
    }

    /// R25: channels are unique channel keys; R36: the collapse key grammar.
    #[test]
    fn channels_and_collapse_key_are_checked() {
        let user = Some(Uuid::now_v7());
        let with = |extra: Value| {
            let mut body = attrs(json!({"templateKey": "a.b"}));
            body.extend(attrs(extra));
            input_from(body, user, 1000, CoreOnly::default())
        };
        assert!(with(json!({"channels": ["sms", "in-app"]})).is_ok());
        assert!(with(json!({"channels": ["sms", "sms"]})).is_err());
        assert!(with(json!({"channels": []})).is_err());
        assert!(with(json!({"channels": ["SMS"]})).is_err());
        assert!(with(json!({"collapseKey": "case:1"})).is_ok());
        assert!(with(json!({"collapseKey": "a b"})).is_err());
        assert!(with(json!({"idempotencyKey": ""})).is_err());
        assert!(with(json!({"variables": {"x": "y".repeat(2000)}})).is_err());
    }

    /// Kn-dev spec p8/27 R29: `params` is at most 20 members, a key grammar, string values of at
    /// most 200 characters; the error names the pointer.
    #[test]
    fn params_are_bounded() {
        let user = Some(Uuid::now_v7());
        let with = |params: Value| {
            let mut body = attrs(json!({"templateKey": "a.b"}));
            body.insert("params".into(), params);
            input_from(body, user, 1000, CoreOnly::default())
        };
        let ok = with(json!({"tab": "notes", "a_1": "x"})).unwrap();
        assert_eq!(ok.params.get("tab").map(String::as_str), Some("notes"));
        assert!(with(json!({"1a": "x"})).is_err());
        assert!(with(json!({"a-b": "x"})).is_err());
        assert!(with(json!({"a": 1})).is_err());
        assert!(with(json!({"a": "y".repeat(201)})).is_err());
        assert!(with(json!({"a": "y".repeat(200)})).is_ok());
        let many: Map<String, Value> = (0..21).map(|i| (format!("k{i}"), json!("v"))).collect();
        assert!(with(Value::Object(many)).is_err());
        assert!(with(json!("x")).is_err());
    }

    /// R16: E.164.
    #[test]
    fn numbers_are_e164() {
        assert!(is_e164("+15551234567"));
        for bad in [
            "15551234567",
            "+0551234567",
            "+123",
            "+1555123456789012",
            "+1555abc4567",
        ] {
            assert!(!is_e164(bad), "{bad}");
        }
    }

    /// R17, R21, R49: each refusal is the status and code the spec names.
    #[test]
    fn refusals_have_their_names() {
        let code = |failure: Failure| {
            let error = failure_error(failure);
            error
                .errors()
                .into_iter()
                .next()
                .map(|e| (e["status"].clone(), e["code"].clone()))
        };
        assert_eq!(
            code(Failure::RecipientInactive),
            Some((json!("409"), json!("RECIPIENT_INACTIVE")))
        );
        assert_eq!(
            code(Failure::ChannelDisabled),
            Some((json!("409"), json!("CHANNEL_DISABLED")))
        );
        assert_eq!(
            code(Failure::TargetUnknown),
            Some((json!("422"), json!("TARGET_UNKNOWN")))
        );
        assert_eq!(
            code(Failure::ChannelLimit {
                channel: "sms".into(),
                window: "hour",
                retry_after: 60
            }),
            Some((json!("429"), json!("CHANNEL_LIMIT_EXCEEDED")))
        );
    }
}
