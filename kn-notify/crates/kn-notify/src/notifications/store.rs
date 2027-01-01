//! Storage of one notification send (kn-dev spec p10/13 R17-R23, R26, R28, R36, R43-R45, R49-R50).
//!
//! Everything runs in the caller's root-bound `TenantTx` (spec p10/13 D4): the core tables
//! (`platform_user`, `notification_preference`, `notification`) are read and written here, the
//! `notify.*` tables are kn-notify's own. The statements are static, every value is bound.

use kn_db::TenantTx;
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

use super::plan::{Preference, Preferences, Window};
use crate::settings::ChannelLimits;

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

/// What a send needs of its recipient.
pub struct User {
    /// The account address (`email` channel).
    pub email: String,
    /// `ACTIVE` is the only status that is sent to (R17).
    pub status: String,
    /// The user's own locale (R12), if set.
    pub locale: Option<String>,
}

/// The recipient's row.
pub async fn user(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<User>, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT email, status, locale FROM public.platform_user WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|row| {
        Ok(User {
            email: row.try_get("email")?,
            status: row.try_get("status")?,
            locale: row.try_get("locale")?,
        })
    })
    .transpose()
}

/// The user's preference rows and quiet-hours window (R19, R22).
pub async fn preferences(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Preferences, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT event, channel, enabled, \"window\" FROM public.notification_preference WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant)
    .bind(user)
    .fetch_all(tx.conn())
    .await?;
    let mut found = Preferences::default();
    for row in &rows {
        let event: String = row.try_get("event")?;
        if event == "quiet-hours" {
            let window: Option<Value> = row.try_get("window")?;
            let text = |name: &str| {
                window
                    .as_ref()
                    .and_then(|w| w.get(name))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            if row.try_get::<bool, _>("enabled")?
                && let (Some(start), Some(end), Some(timezone)) =
                    (text("start"), text("end"), text("timezone"))
            {
                found.quiet = Some(Window {
                    start,
                    end,
                    timezone,
                });
            }
        } else {
            found.rows.push(Preference {
                event,
                channel: row.try_get("channel")?,
                enabled: row.try_get("enabled")?,
            });
        }
    }
    Ok(found)
}

/// Deliveries to `user` on `channel` in the rolling day, skipped ones excluded (R23).
pub async fn day_count(tx: &mut TenantTx<'_>, user: Uuid, channel: &str) -> Result<i64, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT count(*)::bigint AS n FROM notify.delivery_v WHERE tenant_id=$1 AND recipient=$2 AND channel=$3 AND status <> 'SKIPPED' AND created_at > clock_timestamp() - interval '1 day'",
    )
    .bind(tenant)
    .bind(user)
    .bind(channel)
    .fetch_one(tx.conn())
    .await?;
    Ok(row.try_get("n")?)
}

/// A fixed window of `notify.channel_usage` (R49).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    /// The current clock hour.
    Hour,
    /// The current UTC day.
    Day,
}

impl Span {
    /// The stored and served spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }
}

/// The counts of one window, after resetting a window that has ended.
pub async fn usage(
    tx: &mut TenantTx<'_>,
    channel: &str,
    span: Span,
) -> Result<(i64, Decimal), Error> {
    let tenant = tx.tenant().as_uuid();
    // The upsert resets an ended window and takes the row's lock, so every pod shares one count.
    let row = sqlx::query(
        "INSERT INTO notify.channel_usage(tenant_id,channel,span,window_start) \
         VALUES($1,$2,$3,CASE WHEN $3='hour' THEN date_trunc('hour', clock_timestamp()) ELSE date_trunc('day', clock_timestamp() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC' END) \
         ON CONFLICT (tenant_id,channel,span) DO UPDATE SET \
           count = CASE WHEN notify.channel_usage.window_start < EXCLUDED.window_start THEN 0 ELSE notify.channel_usage.count END, \
           cost = CASE WHEN notify.channel_usage.window_start < EXCLUDED.window_start THEN 0 ELSE notify.channel_usage.cost END, \
           window_start = GREATEST(notify.channel_usage.window_start, EXCLUDED.window_start) \
         RETURNING count, cost::text AS cost",
    )
    .bind(tenant)
    .bind(channel)
    .bind(span.as_str())
    .fetch_one(tx.conn())
    .await?;
    let cost: String = row.try_get("cost")?;
    Ok((row.try_get("count")?, cost.parse().unwrap_or(Decimal::ZERO)))
}

/// Which cap refused a delivery (R49, R50): the answer's `meta.window`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// `max-per-hour`.
    Hour,
    /// `max-per-day`.
    Day,
    /// `max-cost-per-day`.
    Cost,
}

impl Over {
    /// The window as served in `meta.window`.
    pub fn window(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day | Self::Cost => "day",
        }
    }
}

/// Checks a delivery of `cost` against the channel's caps and, if it fits, counts it (R49, R50).
/// `None` is "counted"; `Some` names the cap that refused it and nothing is counted.
pub async fn take(
    tx: &mut TenantTx<'_>,
    channel: &str,
    limits: &ChannelLimits,
    cost: Decimal,
) -> Result<Option<Over>, Error> {
    let (hour_count, _) = usage(tx, channel, Span::Hour).await?;
    let (day_count, day_cost) = usage(tx, channel, Span::Day).await?;
    let past = |count: i64, limit: Option<u64>| {
        limit.is_some_and(|limit| u64::try_from(count).unwrap_or(0) >= limit)
    };
    if past(hour_count, limits.per_hour) {
        return Ok(Some(Over::Hour));
    }
    if past(day_count, limits.per_day) {
        return Ok(Some(Over::Day));
    }
    if limits
        .cost_per_day
        .is_some_and(|limit| day_cost + cost > limit)
    {
        return Ok(Some(Over::Cost));
    }
    let tenant = tx.tenant().as_uuid();
    for span in [Span::Hour, Span::Day] {
        sqlx::query(
            "UPDATE notify.channel_usage SET count = count + 1, cost = cost + $4::numeric WHERE tenant_id=$1 AND channel=$2 AND span=$3",
        )
        .bind(tenant)
        .bind(channel)
        .bind(span.as_str())
        .bind(cost.to_string())
        .execute(tx.conn())
        .await?;
    }
    Ok(None)
}

/// How one `channel_message` row is stored.
pub struct Row<'a> {
    /// The delivery's id.
    pub id: Uuid,
    /// The notification's id (the send).
    pub notification: Uuid,
    /// The channel key.
    pub channel: &'a str,
    /// The user (a user-addressed channel), else `None`.
    pub recipient: Option<Uuid>,
    /// The chat target (R15), else `None`.
    pub target: Option<&'a str>,
    /// The category.
    pub category: &'a str,
    /// The template.
    pub template_key: &'a str,
    /// The chosen locale.
    pub locale: &'a str,
    /// The chosen version.
    pub version: i64,
    /// The status of the row.
    pub status: crate::channels::Status,
    /// Why it was skipped.
    pub skip_reason: Option<crate::channels::Skip>,
    /// The code of a `FAILED` row (`LIMIT_EXCEEDED`).
    pub last_error: Option<&'a str>,
    /// The provider that carried (or will carry) it.
    pub provider: Option<&'a str>,
    /// The cost units (R50).
    pub units: i32,
    /// The destination's mask (R45).
    pub mask: Option<&'a str>,
    /// The rendered parts and the route, for a `QUEUED` row only.
    pub payload: Option<&'a Value>,
    /// When a queued row may go (quiet hours, R22), epoch seconds.
    pub not_before: Option<i64>,
    /// The sender.
    pub sent_by: Option<Uuid>,
    /// The record linkage.
    pub record: Option<(&'a str, Uuid)>,
    /// The notification's node.
    pub org_node: Option<Uuid>,
    /// Whether neither log shows it (kn-dev spec p11/06 R14).
    pub unlisted: bool,
}

/// Inserts one delivery row (R43, R45).
pub async fn insert(tx: &mut TenantTx<'_>, row: &Row<'_>) -> Result<(), Error> {
    let tenant = tx.tenant().as_uuid();
    let sent = matches!(
        row.status,
        crate::channels::Status::Sent | crate::channels::Status::Delivered
    );
    sqlx::query(
        "INSERT INTO notify.channel_message(id,tenant_id,notification_id,channel,recipient,target,category,template_key,locale,template_version,status,skip_reason,provider,units,destination_mask,payload,next_attempt_at,sent_by,record_type,record_id,org_node_id,last_error,sent_at,unlisted) \
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,COALESCE(to_timestamp($17::bigint), clock_timestamp()),$18,$19,$20,$21,$22,CASE WHEN $23 THEN clock_timestamp() END,$24)",
    )
    .bind(row.id)
    .bind(tenant)
    .bind(row.notification)
    .bind(row.channel)
    .bind(row.recipient)
    .bind(row.target)
    .bind(row.category)
    .bind(row.template_key)
    .bind(row.locale)
    .bind(row.version)
    .bind(row.status.as_str())
    .bind(row.skip_reason.map(crate::channels::Skip::as_str))
    .bind(row.provider)
    .bind(row.units)
    .bind(row.mask)
    .bind(row.payload)
    .bind(row.not_before)
    .bind(row.sent_by)
    .bind(row.record.map(|(kind, _)| kind))
    .bind(row.record.map(|(_, id)| id))
    .bind(row.org_node)
    .bind(row.last_error)
    .bind(sent)
    .bind(row.unlisted)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// One inbox row to write (R31, R36).
pub struct Inbox<'a> {
    /// The row's id when it is new.
    pub id: Uuid,
    /// The recipient.
    pub recipient: Uuid,
    /// The rendered title.
    pub title: &'a str,
    /// The rendered body.
    pub body: &'a str,
    /// The route a tap opens.
    pub route: Option<&'a str>,
    /// Its params.
    pub params: &'a Value,
    /// The category.
    pub category: &'a str,
    /// The template.
    pub template_key: &'a str,
    /// The collapse key, if the send named one.
    pub collapse_key: Option<&'a str>,
    /// The delivery that wrote it.
    pub delivery: Uuid,
    /// The sender.
    pub sent_by: Option<Uuid>,
}

/// Writes the inbox row and answers its id. With a collapse key the write replaces the recipient's
/// unread row of that key instead of adding one, in one conditional statement; a read row is
/// never replaced (R36: the partial unique index only covers unread rows).
pub async fn inbox_write(tx: &mut TenantTx<'_>, row: &Inbox<'_>) -> Result<Uuid, Error> {
    let tenant = tx.tenant().as_uuid();
    let record = sqlx::query(
        "INSERT INTO public.notification(id,tenant_id,recipient_id,title,body,route,params,category,template_key,collapse_key,delivery_id,created_by,updated_at,updated_by) \
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,now(),$12) \
         ON CONFLICT (tenant_id,recipient_id,collapse_key) WHERE collapse_key IS NOT NULL AND read_at IS NULL DO UPDATE SET \
           title=EXCLUDED.title, body=EXCLUDED.body, route=EXCLUDED.route, params=EXCLUDED.params, category=EXCLUDED.category, \
           template_key=EXCLUDED.template_key, delivery_id=EXCLUDED.delivery_id, created_at=now(), updated_at=now() \
         RETURNING id",
    )
    .bind(row.id)
    .bind(tenant)
    .bind(row.recipient)
    .bind(row.title)
    .bind(row.body)
    .bind(row.route)
    .bind(row.params)
    .bind(row.category)
    .bind(row.template_key)
    .bind(row.collapse_key)
    .bind(row.delivery.to_string())
    .bind(row.sent_by)
    .fetch_one(tx.conn())
    .await?;
    Ok(record.try_get("id")?)
}

/// The answer a repeated idempotency key returns (R28), if the key was used within the window.
/// Rows older than `ttl_hours` are dropped first. The tenant lock (`store::lock`) must be held.
pub async fn replay(
    tx: &mut TenantTx<'_>,
    source: &str,
    key: &str,
    ttl_hours: i64,
) -> Result<Option<Value>, Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "DELETE FROM notify.notification_send WHERE tenant_id=$1 AND source=$2 AND idempotency_key=$3 AND created_at <= clock_timestamp() - $4::bigint * interval '1 hour'",
    )
    .bind(tenant)
    .bind(source)
    .bind(key)
    .bind(ttl_hours)
    .execute(tx.conn())
    .await?;
    let found = sqlx::query(
        "SELECT answer FROM notify.notification_send WHERE tenant_id=$1 AND source=$2 AND idempotency_key=$3",
    )
    .bind(tenant)
    .bind(source)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    found
        .map(|row| {
            row.try_get::<Option<Value>, _>("answer")?
                .ok_or(Error::Integrity)
        })
        .transpose()
}

/// Who made a `notify` call, as its record keeps it.
pub struct Sent<'a> {
    /// The notification.
    pub id: Uuid,
    /// The source.
    pub source: &'a str,
    /// The module of source `module`: who may ask how it went (kn-dev spec p11/06 R11).
    pub module: Option<&'a str>,
    /// Its idempotency key.
    pub key: Option<&'a str>,
    /// The budget that counts it in place of its source's (R25).
    pub purpose: Option<&'a str>,
}

/// Records a send (its idempotency key, and the count R51 reads).
pub async fn record(tx: &mut TenantTx<'_>, sent: &Sent<'_>) -> Result<(), Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO notify.notification_send(id,tenant_id,source,idempotency_key,module,purpose) VALUES($1,$2,$3,$4,$5,$6)",
    )
    .bind(sent.id)
    .bind(tenant)
    .bind(sent.source)
    .bind(sent.key)
    .bind(sent.module)
    .bind(sent.purpose)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Stores the answer a repeat of the key returns.
pub async fn finish(tx: &mut TenantTx<'_>, id: Uuid, answer: &Value) -> Result<(), Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("UPDATE notify.notification_send SET answer=$3 WHERE tenant_id=$1 AND id=$2")
        .bind(tenant)
        .bind(id)
        .bind(answer)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// What an hourly cap of `notify` calls counts.
#[derive(Clone, Copy, Debug)]
pub enum Counted<'a> {
    /// The calls of one source (R51).
    Source(&'a str),
    /// The calls of one purpose, whatever their source (kn-dev spec p11/06 R25).
    Purpose(&'a str),
}

/// The seconds until the oldest counted `notify` call leaves the hour when the rolling hour is
/// full (R51: one per call, whatever its channels); `limit` 0 refuses every call.
pub async fn rate_delay(
    tx: &mut TenantTx<'_>,
    counted: Counted<'_>,
    limit: u64,
) -> Result<Option<std::time::Duration>, Error> {
    if limit == 0 {
        return Ok(Some(std::time::Duration::from_secs(3600)));
    }
    let tenant = tx.tenant().as_uuid();
    // One static statement each, so each matches its index.
    let (sql, key) = match counted {
        Counted::Source(source) => (
            "SELECT count(*)::bigint AS count, COALESCE(ceil(extract(epoch FROM(min(created_at)+interval '1 hour'-clock_timestamp()))),0)::bigint AS wait FROM notify.notification_send WHERE tenant_id=$1 AND source=$2 AND created_at > clock_timestamp()-interval '1 hour'",
            source,
        ),
        Counted::Purpose(purpose) => (
            "SELECT count(*)::bigint AS count, COALESCE(ceil(extract(epoch FROM(min(created_at)+interval '1 hour'-clock_timestamp()))),0)::bigint AS wait FROM notify.notification_send WHERE tenant_id=$1 AND purpose=$2 AND created_at > clock_timestamp()-interval '1 hour'",
            purpose,
        ),
    };
    let row = sqlx::query(sql)
        .bind(tenant)
        .bind(key)
        .fetch_one(tx.conn())
        .await?;
    let count: i64 = row.try_get("count")?;
    let wait: i64 = row.try_get("wait")?;
    Ok((u64::try_from(count).unwrap_or(u64::MAX) >= limit)
        .then(|| std::time::Duration::from_secs(u64::try_from(wait.max(1)).unwrap_or(3600))))
}

/// How one channel of a notification went, as `statuses` reads it (kn-dev spec p11/06 R11).
pub struct ChannelState {
    /// The notification.
    pub notification: Uuid,
    /// The channel.
    pub channel: String,
    /// The stored status.
    pub status: String,
    /// Why it was skipped.
    pub skip_reason: Option<String>,
    /// The stored last error: a code and static text.
    pub last_error: Option<String>,
}

/// The channels of each of `ids` that `source` (and, for source `module`, `module`) sent in the
/// tenant; any other id is left out. Never an address.
pub async fn states(
    tx: &mut TenantTx<'_>,
    source: &str,
    module: Option<&str>,
    ids: &[Uuid],
) -> Result<Vec<ChannelState>, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT d.notification_id, d.channel, d.status, d.skip_reason, d.last_error \
         FROM notify.notification_send s \
         JOIN notify.delivery_v d ON d.tenant_id=s.tenant_id AND d.notification_id=s.id \
         WHERE s.tenant_id=$1 AND s.id=ANY($2) AND s.source=$3 AND s.module IS NOT DISTINCT FROM $4 \
         ORDER BY d.notification_id, d.channel",
    )
    .bind(tenant)
    .bind(ids)
    .bind(source)
    .bind(module)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ChannelState {
                notification: row.try_get("notification_id")?,
                channel: row.try_get("channel")?,
                status: row.try_get("status")?,
                skip_reason: row.try_get("skip_reason")?,
                last_error: row.try_get("last_error")?,
            })
        })
        .collect()
}
