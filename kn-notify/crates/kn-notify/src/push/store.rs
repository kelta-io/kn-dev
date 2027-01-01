//! The push tables (migration `0009_push.sql`), every statement in the caller's `TenantTx` with
//! its tenant predicate. Titles and bodies leave this module only as [`Secret`]s.
use crate::delivery::{Admission, State, admission, backoff};
use crate::store::Error;
use kn_config::Secret;
use kn_db::TenantTx;
use kn_nats::{EventContext, PlatformEvent};
use kn_outbox::{Outbox, OutboxMessage, PartitionKey, PendingReceipt, Subject};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row as _;
use std::time::Duration;
use uuid::Uuid;

/// The event type, and the subject's prefix (`kn.notify.push.queued.<tenant>`).
pub const QUEUED: &str = "kn.notify.push.queued";

/// A registered device, as the API serves it: never the token.
pub struct Device {
    /// The device's id.
    pub id: Uuid,
    /// `apple`.
    pub platform: String,
    /// `production` or `sandbox`.
    pub environment: String,
    /// `<TEAMID>.<bundle id>`.
    pub app_id: String,
    /// The app's locale.
    pub locale: String,
    /// Microseconds since the epoch.
    pub created_us: i64,
    /// Microseconds since the epoch.
    pub updated_us: i64,
}

/// A registration's input, checked by the API.
pub struct Registration<'a> {
    /// The caller.
    pub user: Uuid,
    /// `apple`.
    pub platform: &'a str,
    /// The APNs token.
    pub token: &'a Secret<String>,
    /// `production` or `sandbox`.
    pub environment: &'a str,
    /// The app id.
    pub app_id: &'a str,
    /// The app's locale.
    pub locale: &'a str,
}

/// The served columns of a device (a macro, so each statement is one literal).
macro_rules! device_columns {
    () => {
        "id,platform,environment,app_id,locale,(extract(epoch FROM created_at)*1000000)::bigint AS created_us,(extract(epoch FROM updated_at)*1000000)::bigint AS updated_us"
    };
}

fn device(row: &sqlx::postgres::PgRow) -> Result<Device, Error> {
    Ok(Device {
        id: row.try_get("id")?,
        platform: row.try_get("platform")?,
        environment: row.try_get("environment")?,
        app_id: row.try_get("app_id")?,
        locale: row.try_get("locale")?,
        created_us: row.try_get("created_us")?,
        updated_us: row.try_get("updated_us")?,
    })
}

/// What a registration did.
pub enum Registered {
    /// A new device (`201`), or the token already known and now the caller's (`200`).
    Device {
        /// The row.
        device: Device,
        /// `true` for a new row.
        created: bool,
    },
    /// The caller already has [`super::MAX_DEVICES_PER_USER`] other devices.
    TooMany,
}

/// Registers a device: a token known for the app moves to the caller, with its environment and
/// locale updated. The caller's row lock (an advisory lock on the user) bounds the count.
pub async fn register(tx: &mut TenantTx<'_>, input: Registration<'_>) -> Result<Registered, Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,7311))")
        .bind(format!("{tenant}/{}", input.user))
        .execute(tx.conn())
        .await?;
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND NOT (app_id=$3 AND token IS NOT DISTINCT FROM $4)",
    )
    .bind(tenant)
    .bind(input.user)
    .bind(input.app_id)
    .bind(input.token.expose())
    .fetch_one(tx.conn())
    .await?;
    if others >= super::MAX_DEVICES_PER_USER {
        return Ok(Registered::TooMany);
    }
    let row = sqlx::query(concat!(
        "INSERT INTO notify.push_device(id,tenant_id,user_id,platform,token,environment,app_id,locale) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ",
        "ON CONFLICT (tenant_id,app_id,token) DO UPDATE SET user_id=EXCLUDED.user_id,platform=EXCLUDED.platform,environment=EXCLUDED.environment,locale=EXCLUDED.locale,updated_at=clock_timestamp() ",
        "RETURNING ",
        device_columns!(),
        ",(xmax = 0) AS created"
    ))
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(input.user)
        .bind(input.platform)
        .bind(input.token.expose())
        .bind(input.environment)
        .bind(input.app_id)
        .bind(input.locale)
        .fetch_one(tx.conn())
        .await?;
    Ok(Registered::Device {
        device: device(&row)?,
        created: row.try_get("created")?,
    })
}

/// The caller's devices, oldest first.
pub async fn devices(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<Device>, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(concat!(
        "SELECT ",
        device_columns!(),
        " FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND platform<>'web' ORDER BY created_at,id"
    ))
    .bind(tenant)
    .bind(user)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(device).collect()
}

/// Deletes the caller's device `id`; `false` when it is not the caller's (or unknown).
pub async fn unregister(tx: &mut TenantTx<'_>, user: Uuid, id: Uuid) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(
        sqlx::query("DELETE FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND platform<>'web'")
            .bind(tenant)
            .bind(user)
            .bind(id)
            .execute(tx.conn())
            .await?
            .rows_affected()
            == 1,
    )
}

/// Browser-safe metadata. No subscription material, endpoint digest, revision or key point is
/// selected by the notification API.
#[derive(sqlx::FromRow)]
pub struct WebDevice {
    /// Stable device id.
    pub id: Uuid,
    /// VAPID key version used by this device.
    pub key_version: String,
    /// Stored app locale.
    pub locale: String,
    /// Microseconds since the epoch.
    pub created_us: i64,
    /// Microseconds since the epoch.
    pub updated_us: i64,
}

/// A browser app token must name an active human member, even if a stale upstream principal
/// response says that a service user is active. No user identity is taken from the request body.
pub async fn web_member(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.platform_user WHERE tenant_id=$1 AND id=$2 AND status='ACTIVE' AND user_type IN ('INTERNAL','PORTAL'))")
        .bind(tx.tenant().as_uuid()).bind(user).fetch_one(tx.conn()).await?)
}

/// List only the signed member and exact connected app's browser devices. Device revocation and
/// metadata remain available even while the provider is disabled.
pub async fn web_devices(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    app_id: &str,
) -> Result<Vec<WebDevice>, Error> {
    Ok(sqlx::query_as("SELECT id,web_key_version AS key_version,locale,(extract(epoch FROM created_at)*1000000)::bigint AS created_us,(extract(epoch FROM updated_at)*1000000)::bigint AS updated_us FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND app_id=$3 AND platform='web' AND EXISTS(SELECT 1 FROM public.platform_user WHERE tenant_id=$1 AND id=$2 AND status='ACTIVE' AND user_type IN ('INTERNAL','PORTAL')) ORDER BY created_at,id")
        .bind(tx.tenant().as_uuid()).bind(user).bind(app_id).fetch_all(tx.conn()).await?)
}

/// Explicit consent withdrawal removes exactly the signed member/app's current device. Native
/// deletion and another browser app cannot delete a protected browser row.
pub async fn unregister_web(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    app_id: &str,
    id: Uuid,
) -> Result<bool, Error> {
    Ok(sqlx::query("DELETE FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND app_id=$3 AND id=$4 AND platform='web' AND EXISTS(SELECT 1 FROM public.platform_user WHERE tenant_id=$1 AND id=$2 AND status='ACTIVE' AND user_type IN ('INTERNAL','PORTAL'))")
        .bind(tx.tenant().as_uuid()).bind(user).bind(app_id).bind(id).execute(tx.conn()).await?.rows_affected() == 1)
}

/// Whether `user` has a device a push can reach (kn-dev spec p10/13 R17). Browsers count while Web
/// Push is usable, `browsers` (kn-dev spec p6/14 R10).
pub async fn reachable(tx: &mut TenantTx<'_>, user: Uuid, browsers: bool) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND ($3 OR platform<>'web'))",
    )
    .bind(tenant)
    .bind(user)
    .bind(browsers)
    .fetch_one(tx.conn())
    .await?)
}

/// The locale of the recipient's newest device, a browser included, if any.
pub async fn device_locale(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<String>, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query_scalar(
        "SELECT locale FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 ORDER BY updated_at DESC,id DESC LIMIT 1",
    )
    .bind(tenant)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?)
}

/// One device a send reaches.
pub struct Target {
    /// The device's row.
    pub id: Uuid,
    /// The APNs token.
    pub token: Secret<String>,
    /// `production` or `sandbox`.
    pub environment: String,
    /// The app id.
    pub app_id: String,
    /// `apple` or `android` (spec p10/13 R39).
    pub platform: String,
}

/// One browser a send reaches (kn-dev spec p6/14 R11): the identity core opens it by, never its
/// subscription.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct WebTarget {
    /// The device's row.
    pub id: Uuid,
    /// The connected app it enrolled through.
    pub app_id: String,
    /// The enrollment this attempt sends to.
    pub web_revision: Uuid,
}

/// The recipient's browsers, for delivery.
pub async fn web_targets(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<WebTarget>, Error> {
    Ok(sqlx::query_as("SELECT id,app_id,web_revision FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND platform='web' ORDER BY created_at,id")
        .bind(tx.tenant().as_uuid()).bind(user).fetch_all(tx.conn()).await?)
}

/// Deletes a browser its push service called gone, only while it still holds the enrollment that
/// was sent to: a browser enrolled again since, or now another member's, stays.
pub async fn prune_web(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    target: &WebTarget,
) -> Result<bool, Error> {
    Ok(sqlx::query("DELETE FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND app_id=$3 AND id=$4 AND web_revision=$5 AND platform='web'")
        .bind(tx.tenant().as_uuid()).bind(user).bind(&target.app_id).bind(target.id).bind(target.web_revision)
        .execute(tx.conn()).await?.rows_affected() == 1)
}

/// The recipient's native devices, for delivery.
pub async fn targets(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<Target>, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT id,token,environment,app_id,platform FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND platform<>'web' ORDER BY created_at,id",
    )
    .bind(tenant)
    .bind(user)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok(Target {
                id: row.try_get("id")?,
                token: Secret::new(row.try_get("token")?),
                environment: row.try_get("environment")?,
                app_id: row.try_get("app_id")?,
                platform: row.try_get("platform")?,
            })
        })
        .collect()
}

/// Deletes a device APNs called gone, if it still holds that token.
pub async fn prune(tx: &mut TenantTx<'_>, id: Uuid, token: &Secret<String>) -> Result<(), Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("DELETE FROM notify.push_device WHERE tenant_id=$1 AND id=$2 AND token=$3 AND platform<>'web'")
        .bind(tenant)
        .bind(id)
        .bind(token.expose())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The ID-only queued payload.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Queued {
    /// The push message to load in the event's tenant.
    pub push_id: Uuid,
}

/// A send's input.
pub struct New<'a> {
    /// UUIDv7.
    pub id: Uuid,
    /// The recipient user.
    pub recipient: Uuid,
    /// The sender.
    pub sent_by: Uuid,
    /// The template's key.
    pub template_key: &'a str,
    /// The chosen locale.
    pub locale: &'a str,
    /// The chosen version.
    pub version: i64,
    /// The rendered subject.
    pub title: &'a Secret<String>,
    /// The rendered text part.
    pub body: &'a Secret<String>,
    /// The route a tap opens in a native app.
    pub route: &'a str,
    /// Its params.
    pub params: &'a Value,
    /// The path a tap opens in the tenant's own web app (kn-dev spec p6/14 R14).
    pub web_path: &'a str,
}

/// Inserts the message and its ID-only work in the caller's transaction.
pub async fn enqueue(
    tx: &mut TenantTx<'_>,
    outbox: &Outbox,
    input: New<'_>,
    context: &EventContext,
) -> Result<PendingReceipt, Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("INSERT INTO notify.push_message(id,tenant_id,recipient,sent_by,template_key,locale,template_version,title,body,route,params,web_path) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)")
        .bind(input.id).bind(tenant).bind(input.recipient).bind(input.sent_by).bind(input.template_key)
        .bind(input.locale).bind(input.version).bind(input.title.expose()).bind(input.body.expose())
        .bind(input.route).bind(input.params).bind(input.web_path)
        .execute(tx.conn()).await?;
    let event = PlatformEvent::new(QUEUED, Some(tenant), context, Queued { push_id: input.id });
    let subject = Subject::new(format!("{QUEUED}.{tenant}")).map_err(|_| Error::Queue)?;
    let payload = event.to_bytes().map_err(|_| Error::Queue)?;
    let message = OutboxMessage::new(
        subject,
        payload,
        PartitionKey::new([tenant.as_bytes().as_slice(), input.id.as_bytes().as_slice()]),
    )
    .with_id(event.event_id)
    // Kn-dev spec p9/06 R37: the row names the envelope's node.
    .with_org_node(event.org_node_id);
    outbox.enqueue(tx, message).await.map_err(|_| Error::Queue)
}

/// A push message as the API serves it.
pub struct Message {
    /// Its id.
    pub id: Uuid,
    /// The recipient.
    pub recipient: Uuid,
    /// The sender.
    pub sent_by: Option<Uuid>,
    /// The template key.
    pub template_key: String,
    /// The locale.
    pub locale: String,
    /// The route.
    pub route: String,
    /// Its params.
    pub params: Value,
    /// The status.
    pub status: String,
    /// Attempts made.
    pub attempts: i32,
    /// Devices APNs accepted it for.
    pub delivered: i32,
    /// The last error's code and static text.
    pub last_error: Option<String>,
    /// Microseconds since the epoch.
    pub created_us: i64,
    /// Microseconds since the epoch, once sent.
    pub sent_us: Option<i64>,
}

/// One message of the transaction's tenant, an unlisted one left out (kn-dev spec p11/06 R14).
pub async fn message(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Message>, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query("SELECT id,recipient,sent_by,template_key,locale,route,params,status,attempts,delivered,last_error,(extract(epoch FROM created_at)*1000000)::bigint AS created_us,(extract(epoch FROM sent_at)*1000000)::bigint AS sent_us FROM notify.push_message WHERE tenant_id=$1 AND id=$2 AND NOT unlisted")
        .bind(tenant).bind(id).fetch_optional(tx.conn()).await?;
    row.map(|row| {
        Ok(Message {
            id: row.try_get("id")?,
            recipient: row.try_get("recipient")?,
            sent_by: row.try_get("sent_by")?,
            template_key: row.try_get("template_key")?,
            locale: row.try_get("locale")?,
            route: row.try_get("route")?,
            params: row.try_get("params")?,
            status: row.try_get("status")?,
            attempts: row.try_get("attempts")?,
            delivered: row.try_get("delivered")?,
            last_error: row.try_get("last_error")?,
            created_us: row.try_get("created_us")?,
            sent_us: row.try_get("sent_us")?,
        })
    })
    .transpose()
}

/// A claimed attempt: what delivery needs, committed before any APNs call.
pub struct Attempt {
    /// The message.
    pub id: Uuid,
    /// The attempt fence.
    pub fence: i32,
    /// The recipient.
    pub recipient: Uuid,
    /// The template key.
    pub template_key: String,
    /// The rendered subject.
    pub title: Secret<String>,
    /// The rendered text part.
    pub body: Secret<String>,
    /// The route.
    pub route: String,
    /// Its params.
    pub params: Value,
    /// The path a tap opens in a browser (kn-dev spec p6/14 R14).
    pub web_path: String,
    /// The inbox row a tap marks read (spec p10/13 R35), when the send wrote one.
    pub inbox_id: Option<Uuid>,
    /// The collapse key (R36, R42).
    pub collapse_key: Option<String>,
}

/// The broker disposition after reading the row.
pub enum Claim {
    /// Missing or terminal: acknowledge.
    Ack,
    /// A live lease or a backoff: keep the work until then.
    Defer(Duration),
    /// The attempts are used up: the row was marked `FAILED` in this transaction.
    Exhausted,
    /// Commit, then send.
    Send(Box<Attempt>),
}

/// Claims due work under the row lock, as mail's `store::claim` does.
pub async fn claim(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    lease: Duration,
    max_attempts: u32,
) -> Result<Claim, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query("SELECT status,attempts,recipient,template_key,title,body,route,params,web_path,inbox_id,collapse_key,(extract(epoch FROM clock_timestamp())*1000)::bigint AS now_ms,(extract(epoch FROM next_attempt_at)*1000)::bigint AS due_ms,(extract(epoch FROM lease_until)*1000)::bigint AS lease_ms FROM notify.push_message WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
        .bind(tenant).bind(id).fetch_optional(tx.conn()).await?;
    let Some(row) = row else {
        return Ok(Claim::Ack);
    };
    let attempts =
        u32::try_from(row.try_get::<i32, _>("attempts")?).map_err(|_| Error::Integrity)?;
    let state = match row.try_get::<&str, _>("status")? {
        "QUEUED" => State::Queued {
            due_ms: row.try_get("due_ms")?,
        },
        "SENDING" => State::Sending {
            lease_until_ms: row.try_get("lease_ms")?,
        },
        "SENT" | "FAILED" => State::Terminal,
        _ => return Err(Error::Integrity),
    };
    match admission(Some(state), attempts, row.try_get("now_ms")?, lease) {
        Admission::Ack => Ok(Claim::Ack),
        Admission::Defer(delay) => Ok(Claim::Defer(delay)),
        Admission::Claim { attempt, .. } => {
            if attempts >= max_attempts {
                sqlx::query("UPDATE notify.push_message SET status='FAILED',lease_until=NULL,title=NULL,body=NULL,last_error=$3 WHERE tenant_id=$1 AND id=$2")
                    .bind(tenant).bind(id).bind(Failure::AttemptsExhausted.diagnostic()).execute(tx.conn()).await?;
                return Ok(Claim::Exhausted);
            }
            let fence = i32::try_from(attempt).map_err(|_| Error::Integrity)?;
            let lease_ms = i64::try_from(lease.as_millis()).map_err(|_| Error::Integrity)?;
            sqlx::query("UPDATE notify.push_message SET status='SENDING',attempts=$3,lease_until=clock_timestamp()+$4::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2")
                .bind(tenant).bind(id).bind(fence).bind(lease_ms.max(1)).execute(tx.conn()).await?;
            Ok(Claim::Send(Box::new(Attempt {
                id,
                fence,
                recipient: row.try_get("recipient")?,
                template_key: row.try_get("template_key")?,
                title: Secret::new(
                    row.try_get::<Option<String>, _>("title")?
                        .ok_or(Error::Integrity)?,
                ),
                body: Secret::new(
                    row.try_get::<Option<String>, _>("body")?
                        .ok_or(Error::Integrity)?,
                ),
                route: row.try_get("route")?,
                params: row.try_get("params")?,
                web_path: row.try_get("web_path")?,
                inbox_id: row.try_get("inbox_id")?,
                collapse_key: row.try_get("collapse_key")?,
            })))
        }
    }
}

/// Why an attempt did not send. The diagnostic is a code and a static text only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The vault refused the app's key (permanent).
    CredentialRefused,
    /// The vault did not answer (retried).
    CredentialUnavailable,
    /// APNs refused the push for every device (permanent).
    Rejected,
    /// APNs or the network failed (retried).
    Temporary,
    /// The title and body are empty or do not fit a browser push (permanent; kn-dev spec p6/14 R15).
    WebPayload,
    /// Every browser's push service refused the push (permanent).
    WebRejected,
    /// A browser's push service or the network failed (retried).
    WebTemporary,
    /// The tenant's app URL is not configured (permanent).
    NoWorkspace,
    /// The last attempt failed.
    AttemptsExhausted,
}

impl Failure {
    /// Retried with the backoff.
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::CredentialUnavailable | Self::Temporary | Self::WebTemporary
        )
    }
    /// The stored `lastError`.
    pub fn diagnostic(self) -> &'static str {
        match self {
            Self::CredentialRefused => {
                "CREDENTIAL_UNAVAILABLE: No active credential serves the device's app"
            }
            Self::CredentialUnavailable => {
                "CREDENTIAL_UNAVAILABLE: The vault did not answer; the attempt is retried"
            }
            Self::Rejected => "APNS_REJECTED: APNs refused the notification",
            Self::Temporary => "APNS_TEMPORARY: APNs or the network failed; the attempt is retried",
            Self::WebPayload => {
                "WEB_PUSH_PAYLOAD: The title and body are empty or do not fit a browser push"
            }
            Self::WebRejected => "WEB_PUSH_REJECTED: The push service refused the notification",
            Self::WebTemporary => {
                "WEB_PUSH_TEMPORARY: The push service or the network failed; the attempt is retried"
            }
            Self::NoWorkspace => "WORKSPACE_NOT_CONFIGURED: The tenant's app URL is not configured",
            Self::AttemptsExhausted => "ATTEMPTS_EXHAUSTED: Every attempt failed",
        }
    }
    /// The metric label.
    pub fn code(self) -> &'static str {
        self.diagnostic().split(':').next().unwrap_or("UNKNOWN")
    }
}

/// Marks the attempt `SENT` with the devices it reached; `false` when the fence was lost.
pub async fn sent(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    delivered: i32,
) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query("UPDATE notify.push_message SET status='SENT',sent_at=clock_timestamp(),delivered=$4,lease_until=NULL,last_error=NULL,title=NULL,body=NULL WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
        .bind(tenant).bind(id).bind(fence).bind(delivered).execute(tx.conn()).await?.rows_affected() == 1)
}

/// What a failure leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// Terminal.
    Failed(Failure),
    /// Retried after this delay.
    Retry(Duration),
}

/// Records a failed attempt: a permanent one, or the last, is `FAILED` with its parts cleared;
/// else `QUEUED` after the greater of the configured backoff and the provider delay. `None` when the fence was lost.
pub async fn failed(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    failure: Failure,
    max_attempts: u32,
    base: Duration,
    retry_after: Duration,
) -> Result<Option<After>, Error> {
    let tenant = tx.tenant().as_uuid();
    let attempt = u32::try_from(fence).map_err(|_| Error::Integrity)?;
    let after = if !failure.retryable() {
        After::Failed(failure)
    } else if attempt >= max_attempts {
        After::Failed(Failure::AttemptsExhausted)
    } else {
        After::Retry(backoff(base.as_secs(), attempt).max(retry_after))
    };
    let changed = match after {
        After::Failed(reason) => sqlx::query("UPDATE notify.push_message SET status='FAILED',lease_until=NULL,last_error=$4,title=NULL,body=NULL WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
            .bind(tenant).bind(id).bind(fence).bind(reason.diagnostic()).execute(tx.conn()).await?,
        After::Retry(delay) => sqlx::query("UPDATE notify.push_message SET status='QUEUED',lease_until=NULL,last_error=$4,next_attempt_at=clock_timestamp()+$5::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
            .bind(tenant).bind(id).bind(fence).bind(failure.diagnostic())
            .bind(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX)).execute(tx.conn()).await?,
    }
    .rows_affected()
        == 1;
    Ok(changed.then_some(after))
}

#[cfg(test)]
pub(crate) mod tests;
