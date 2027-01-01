//! Tenant-scoped mail persistence. Bodies only leave this module through secret wrappers.
use crate::{
    delivery::{Admission, AfterFailure, Failure, State, admission, after_failure},
    template::Rendered,
};
use kn_config::Secret;
use kn_db::TenantTx;
use kn_nats::{EventContext, PlatformEvent};
use kn_outbox::{Outbox, OutboxMessage, PartitionKey, PendingReceipt, Subject};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;
use std::time::Duration;
use uuid::Uuid;

/// The scope of private notification transactions; no tenant data-schema lookup is needed.
pub fn scope(tenant: kn_db::TenantId) -> kn_db::TenantScope {
    let schema = kn_db::SchemaName::parse("notify")
        .unwrap_or_else(|_| unreachable!("valid constant schema"));
    kn_db::TenantScope::new(tenant, schema)
}
/// Own outbox schema; the platform queue is unused but present for shared relay tooling.
pub fn outbox_schema() -> kn_outbox::QueueSchema {
    kn_outbox::QueueSchema::named(
        &kn_db::SchemaName::parse("notify")
            .unwrap_or_else(|_| unreachable!("valid constant schema")),
    )
}
/// A module-owned outbox whose partitions are loaded by the startup check.
pub fn outbox() -> Outbox {
    Outbox::in_schema(outbox_schema())
}
/// The private schema's migration history is separate from Core's.
pub fn migrations() -> kn_db::migrate::Migrations {
    kn_db::migrate::Migrations::new("notify", sqlx::migrate!("./migrations"))
}
/// Static persistence errors. Database diagnostics may contain data and are deliberately dropped.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Persistence unavailable.
    #[error("Notification persistence unavailable")]
    Database,
    /// The durable row failed its internal invariants.
    #[error("Notification storage integrity failure")]
    Integrity,
    /// The outbox could not atomically accept or commit work.
    #[error("Notification queue unavailable")]
    Queue,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}

/// The sole queued payload. No recipient, source, rendered part or variable is serializable here.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Queued {
    /// Durable row to load in the event tenant.
    pub message_id: Uuid,
}
/// API-safe enqueue/replay summary.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Message identity.
    pub id: Uuid,
    /// Current durable status.
    pub status: String,
    /// Authored locale selected on the first enqueue.
    pub locale: String,
    /// Whether the existing durable message was returned.
    pub replayed: bool,
    /// The Message-ID fixed when it was queued (kn-dev spec p6/06 C13); `None` for mail queued
    /// without one (the public send, flow mail, or no From address), whose attempt derives it.
    #[serde(skip)]
    pub message_id: Option<String>,
}
/// Validated enqueue input. No Debug implementation retains mail content.
pub struct New<'a> {
    /// UUIDv7 assigned once per logical enqueue.
    pub id: Uuid,
    /// Validated single addr-spec.
    pub recipient: &'a Secret<String>,
    /// Template's stable key.
    pub template_key: &'a str,
    /// Chosen authored locale.
    pub locale: &'a str,
    /// Chosen history version.
    pub version: i64,
    /// Rendered content under the shared byte ceiling.
    pub rendered: &'a Rendered,
    /// `api`, `flow`, `module` or the signed system module that sent it.
    pub source: &'a str,
    /// The calling module of `source` `module` (kn-dev spec p4/07 C22), else `None`.
    pub module: Option<&'a str>,
    /// Stable service producer intent identity, if provided.
    pub idempotency_key: Option<&'a str>,
    /// Optional opaque related collection and record identity.
    pub record: Option<(&'a str, Uuid)>,
    /// User of an API send, or the actor of the flow run that sent it; absent for internal
    /// producers.
    pub sent_by: Option<Uuid>,
    /// The flow run whose email step queued it (`source` `flow` only, kn-dev spec p3/10 C12).
    pub flow_run: Option<Uuid>,
    /// The variant is `transactional: false` (kn-dev spec p5/13 C2): delivery adds the
    /// unsubscribe headers (C6).
    pub bulk: bool,
    /// The suppression that stops it (C3): stored `SUPPRESSED`, with no body and no work.
    pub suppressed: Option<crate::core_client::Reason>,
    /// The caller's checked headers (`kn-notify.send` version 2, kn-dev spec p6/06 C13); `None`
    /// stores the defaults (`Auto-Submitted: auto-generated`, nothing else).
    pub headers: Option<&'a crate::admission::Headers>,
    /// The Message-ID fixed now (C13), `<{id}@{From domain}>`; `None` lets each attempt derive
    /// it from the From address then in effect.
    pub message_id: Option<&'a str>,
    /// The message's org node (kn-dev spec p9/08 R19), stored as given; `None` is the root.
    pub org_node: Option<Uuid>,
}
/// A rolling-hour send cap and the mail it counts (kn-dev spec p3/10 C13): each counts its own
/// source only, so API sends and flow mail never use each other's budget; system mail is uncapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    /// `notify.api.max-sends-per-hour`: public API sends.
    Api,
    /// `notify.flows.max-sends-per-hour`: flow mail.
    Flow,
    /// `notify.modules.max-sends-per-hour`: module mail through the port, every module that is
    /// not a system module together (kn-dev spec p4/07 C22).
    Module,
}
/// Serializes tenant enqueue/rate/idempotency decisions until transaction commit. Every caller
/// takes this lock before checking replay/rate and retains it through its bounded fresh reads.
pub async fn lock(tx: &mut TenantTx<'_>) -> Result<(), Error> {
    let tenant = tx.tenant().to_string();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,7307))")
        .bind(tenant)
        .execute(tx.conn())
        .await?;
    Ok(())
}
/// Checks a stable internal producer key before template lookup or rendering.
pub async fn replay(
    tx: &mut TenantTx<'_>,
    source: &str,
    key: &str,
) -> Result<Option<Summary>, Error> {
    let tenant = tx.tenant().as_uuid();
    let row=sqlx::query("SELECT id,status,locale,message_id FROM notify.email_message WHERE tenant_id=$1 AND source=$2 AND idempotency_key=$3")
        .bind(tenant).bind(source).bind(key).fetch_optional(tx.conn()).await?;
    row.map(|row| {
        Ok(Summary {
            id: row.try_get("id")?,
            status: row.try_get("status")?,
            locale: row.try_get("locale")?,
            replayed: true,
            message_id: row.try_get("message_id")?,
        })
    })
    .transpose()
}
/// The port's dedupe (kn-dev spec p4/07 C22): the message an earlier call with this
/// `Idempotency-Key` queued in the tenant, whatever its source. Core scopes the key by caller.
pub async fn replay_call(tx: &mut TenantTx<'_>, key: &str) -> Result<Option<Summary>, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query("SELECT id,status,locale,message_id FROM notify.email_message WHERE tenant_id=$1 AND idempotency_key=$2 AND source NOT IN ('api','flow') ORDER BY created_at LIMIT 1")
        .bind(tenant).bind(key).fetch_optional(tx.conn()).await?;
    row.map(|row| {
        Ok(Summary {
            id: row.try_get("id")?,
            status: row.try_get("status")?,
            locale: row.try_get("locale")?,
            replayed: true,
            message_id: row.try_get("message_id")?,
        })
    })
    .transpose()
}
/// A message's delivery state, as `statuses` answers it (kn-dev spec p6/08 C14).
pub struct MessageStatus {
    /// The message.
    pub id: Uuid,
    /// Its status.
    pub status: String,
    /// Its stored last error (a code and static text), if any.
    pub last_error: Option<String>,
}
/// The states of `ids` among the transaction's tenant's mail that `module` sent (`source`
/// `module`); any other id is left out. One read by primary key.
pub async fn module_statuses(
    tx: &mut TenantTx<'_>,
    module: &str,
    ids: &[Uuid],
) -> Result<Vec<MessageStatus>, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query("SELECT id,status,last_error FROM notify.email_message WHERE tenant_id=$1 AND id=ANY($2) AND source='module' AND module=$3")
        .bind(tenant).bind(ids).bind(module).fetch_all(tx.conn()).await?;
    rows.into_iter()
        .map(|row| {
            Ok(MessageStatus {
                id: row.try_get("id")?,
                status: row.try_get("status")?,
                last_error: row.try_get("last_error")?,
            })
        })
        .collect()
}
/// Returns a Retry-After duration when the rolling hour of `cap`'s mail is full: the seconds
/// until the oldest counted send leaves the hour. Internal producer messages never consume a cap.
/// `lock` must already be held by the transaction.
pub async fn rate_delay(
    tx: &mut TenantTx<'_>,
    cap: Cap,
    limit: u64,
) -> Result<Option<Duration>, Error> {
    if limit == 0 {
        return Ok(Some(Duration::from_secs(3600)));
    }
    let tenant = tx.tenant().as_uuid();
    // One static statement per cap, so each matches its partial index.
    let sql = match cap {
        Cap::Api => {
            "SELECT count(*)::bigint AS count, COALESCE(ceil(extract(epoch FROM(min(created_at)+interval '1 hour'-clock_timestamp()))),0)::bigint AS wait FROM notify.email_message WHERE tenant_id=$1 AND source='api' AND created_at > clock_timestamp()-interval '1 hour'"
        }
        Cap::Flow => {
            "SELECT count(*)::bigint AS count, COALESCE(ceil(extract(epoch FROM(min(created_at)+interval '1 hour'-clock_timestamp()))),0)::bigint AS wait FROM notify.email_message WHERE tenant_id=$1 AND source='flow' AND created_at > clock_timestamp()-interval '1 hour'"
        }
        Cap::Module => {
            "SELECT count(*)::bigint AS count, COALESCE(ceil(extract(epoch FROM(min(created_at)+interval '1 hour'-clock_timestamp()))),0)::bigint AS wait FROM notify.email_message WHERE tenant_id=$1 AND source='module' AND created_at > clock_timestamp()-interval '1 hour'"
        }
    };
    let row = sqlx::query(sql).bind(tenant).fetch_one(tx.conn()).await?;
    let count: i64 = row.try_get("count")?;
    let wait: i64 = row.try_get("wait")?;
    Ok((u64::try_from(count).unwrap_or(u64::MAX) >= limit)
        .then(|| Duration::from_secs(u64::try_from(wait.max(1)).unwrap_or(3600))))
}
/// Inserts mail and ID-only work in the same caller transaction. Commit the returned receipt
/// through Outbox::commit; rollback leaves neither durable mail nor work. A suppressed message
/// (kn-dev spec p5/13 C3) is stored `SUPPRESSED` with no body and no receipt.
pub async fn enqueue(
    tx: &mut TenantTx<'_>,
    outbox: &Outbox,
    input: New<'_>,
    context: &EventContext,
) -> Result<(Summary, Option<PendingReceipt>), Error> {
    let tenant = tx.tenant().as_uuid();
    let suppressed = input.suppressed.map(crate::core_client::Reason::as_str);
    let (html, text) = if suppressed.is_some() {
        (None, None)
    } else {
        (
            Some(input.rendered.html.expose().as_bytes()),
            input
                .rendered
                .text
                .as_ref()
                .map(|part| part.expose().as_bytes()),
        )
    };
    let headers = input.headers;
    let auto_submitted = headers.map_or(crate::admission::AutoSubmitted::Generated, |headers| {
        headers.auto_submitted
    });
    sqlx::query("INSERT INTO notify.email_message(id,tenant_id,recipient,template_key,locale,template_version,subject,body_html,body_text,source,idempotency_key,record_type,record_id,sent_by,flow_run_id,module,bulk,status,suppression_reason,reply_to,from_name,from_address,in_reply_to,reference_ids,auto_submitted,message_id,org_node_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,COALESCE($18,'QUEUED'),$19,$20,$21,$22,$23,$24,$25,$26,$27)")
        .bind(input.id).bind(tenant).bind(input.recipient.expose()).bind(input.template_key).bind(input.locale).bind(input.version)
        .bind(input.rendered.subject.expose()).bind(html).bind(text)
        .bind(input.source).bind(input.idempotency_key).bind(input.record.map(|record|record.0)).bind(input.record.map(|record|record.1)).bind(input.sent_by).bind(input.flow_run).bind(input.module)
        .bind(input.bulk).bind(suppressed.map(|_| "SUPPRESSED")).bind(suppressed)
        .bind(headers.and_then(|h| h.reply_to.as_deref())).bind(headers.and_then(|h| h.from_name.as_deref())).bind(headers.and_then(|h| h.from_address.as_deref()))
        .bind(headers.and_then(|h| h.in_reply_to.as_deref())).bind(headers.and_then(|h| h.references.as_deref())).bind(auto_submitted.as_str()).bind(input.message_id)
        .bind(input.org_node)
        .execute(tx.conn()).await?;
    if suppressed.is_some() {
        return Ok((
            Summary {
                id: input.id,
                status: "SUPPRESSED".to_owned(),
                locale: input.locale.to_owned(),
                replayed: false,
                message_id: input.message_id.map(str::to_owned),
            },
            None,
        ));
    }
    let event = PlatformEvent::new(
        "kn.notify.email.queued",
        Some(tenant),
        context,
        Queued {
            message_id: input.id,
        },
    );
    let subject =
        Subject::new(format!("kn.notify.email.queued.{tenant}")).map_err(|_| Error::Queue)?;
    let payload = event.to_bytes().map_err(|_| Error::Queue)?;
    let message = OutboxMessage::new(
        subject,
        payload,
        PartitionKey::new([tenant.as_bytes().as_slice(), input.id.as_bytes().as_slice()]),
    )
    .with_id(event.event_id)
    // Kn-dev spec p9/06 R37: the row names the envelope's node.
    .with_org_node(event.org_node_id);
    let pending = outbox
        .enqueue(tx, message)
        .await
        .map_err(|_| Error::Queue)?;
    Ok((
        Summary {
            id: input.id,
            status: "QUEUED".to_owned(),
            locale: input.locale.to_owned(),
            replayed: false,
            message_id: input.message_id.map(str::to_owned),
        },
        Some(pending),
    ))
}

/// Exclusive attempt material, loaded under a row lock and then committed before SMTP.
pub struct Attempt {
    /// Durable identity.
    pub id: Uuid,
    /// Monotonic attempt fence, checked by every renewal/outcome update.
    pub fence: i32,
    /// Authenticated source retained for operational transition metrics.
    pub source: String,
    /// Bulk mail (kn-dev spec p5/13 C2): carries the unsubscribe headers (C6).
    pub bulk: bool,
    /// Validated recipient.
    pub recipient: Secret<String>,
    /// The committed rendered parts.
    pub rendered: Rendered,
    /// The stored caller headers (kn-dev spec p6/06 C13), the defaults for mail without them.
    pub headers: crate::admission::Headers,
    /// The Message-ID fixed when it was queued (C13), else `None`.
    pub message_id: Option<String>,
    /// The message's org node (kn-dev spec p9/08 R19), `None` for the root: each attempt reads
    /// `notify.from.name` there (R20).
    pub org_node: Option<Uuid>,
    /// Whose mail it is, for one that carries files.
    pub user: Option<Uuid>,
    /// The report schedule this mail's own stop ends, for its recipient alone (kn-dev spec p11/06
    /// R19): every mail with one has the link.
    pub stop: Option<Uuid>,
    /// The files to read and attach (kn-dev spec p11/05 R22).
    pub attachments: Vec<crate::attachments::Reference>,
}
/// Broker disposition after inspecting durable state.
pub enum Claim {
    /// Missing/terminal or exhausted rows may be acknowledged.
    Ack,
    /// A final expired attempt was marked FAILED and its parts cleared in this transaction.
    Exhausted {
        /// Authenticated source for the committed terminal transition metric.
        source: String,
    },
    /// Active lease/backoff retains broker work until this delay.
    Defer(Duration),
    /// Commit the claim transaction, then start the SMTP attempt.
    Send(Box<Attempt>),
}
/// Atomically claims due work. Redelivery during a live SENDING lease never acknowledges it.
pub async fn claim(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    lease: Duration,
    max_attempts: u32,
) -> Result<Claim, Error> {
    let tenant = tx.tenant().as_uuid();
    let row=sqlx::query("SELECT status,attempts,source,bulk,recipient,user_id,stop_schedule_id,attachments,subject,body_html,body_text,reply_to,from_name,from_address,in_reply_to,reference_ids,auto_submitted,message_id,org_node_id,(extract(epoch FROM clock_timestamp())*1000)::bigint AS now_ms,(extract(epoch FROM next_attempt_at)*1000)::bigint AS due_ms,(extract(epoch FROM lease_until)*1000)::bigint AS lease_ms FROM notify.email_message WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
        .bind(tenant).bind(id).fetch_optional(tx.conn()).await?;
    let Some(row) = row else {
        return Ok(Claim::Ack);
    };
    let attempts: i32 = row.try_get("attempts")?;
    let status: &str = row.try_get("status")?;
    let now: i64 = row.try_get("now_ms")?;
    let state = match status {
        "QUEUED" => State::Queued {
            due_ms: row.try_get("due_ms")?,
        },
        "SENDING" => State::Sending {
            lease_until_ms: row.try_get("lease_ms")?,
        },
        "SENT" | "FAILED" | "SUPPRESSED" => State::Terminal,
        _ => return Err(Error::Integrity),
    };
    match admission(
        Some(state),
        u32::try_from(attempts).map_err(|_| Error::Integrity)?,
        now,
        lease,
    ) {
        Admission::Ack => Ok(Claim::Ack),
        Admission::Defer(delay) => Ok(Claim::Defer(delay)),
        Admission::Claim { attempt, .. } => {
            if u32::try_from(attempts).map_err(|_| Error::Integrity)? >= max_attempts {
                sqlx::query("UPDATE notify.email_message SET status='FAILED',lease_until=NULL,body_html=NULL,body_text=NULL,attachments=NULL,last_error=$3 WHERE tenant_id=$1 AND id=$2")
                    .bind(tenant).bind(id).bind(Failure::AttemptsExhausted.diagnostic()).execute(tx.conn()).await?;
                return Ok(Claim::Exhausted {
                    source: row.try_get("source")?,
                });
            }
            let fence = i32::try_from(attempt).map_err(|_| Error::Integrity)?;
            let lease_ms = i64::try_from(lease.as_millis()).map_err(|_| Error::Integrity)?;
            if lease_ms <= 0 {
                return Err(Error::Integrity);
            }
            sqlx::query("UPDATE notify.email_message SET status='SENDING',attempts=$3,lease_until=clock_timestamp()+$4::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2")
                .bind(tenant).bind(id).bind(fence).bind(lease_ms).execute(tx.conn()).await?;
            let html: Option<Vec<u8>> = row.try_get("body_html")?;
            let text: Option<Vec<u8>> = row.try_get("body_text")?;
            let decode = |bytes: Vec<u8>| {
                String::from_utf8(bytes)
                    .map(Secret::new)
                    .map_err(|_| Error::Integrity)
            };
            Ok(Claim::Send(Box::new(Attempt {
                id,
                fence,
                source: row.try_get("source")?,
                bulk: row.try_get("bulk")?,
                recipient: Secret::new(row.try_get("recipient")?),
                rendered: Rendered {
                    subject: Secret::new(row.try_get("subject")?),
                    html: decode(html.ok_or(Error::Integrity)?)?,
                    text: text.map(decode).transpose()?,
                },
                headers: crate::admission::Headers {
                    reply_to: row.try_get("reply_to")?,
                    from_name: row.try_get("from_name")?,
                    from_address: row.try_get("from_address")?,
                    in_reply_to: row.try_get("in_reply_to")?,
                    references: row.try_get("reference_ids")?,
                    auto_submitted: crate::admission::AutoSubmitted::parse(
                        row.try_get("auto_submitted")?,
                    )
                    .ok_or(Error::Integrity)?,
                },
                message_id: row.try_get("message_id")?,
                org_node: row.try_get("org_node_id")?,
                user: row.try_get("user_id")?,
                stop: row.try_get("stop_schedule_id")?,
                attachments: row
                    .try_get::<Option<sqlx::types::Json<Vec<_>>>, _>("attachments")?
                    .map(|files| files.0)
                    .unwrap_or_default(),
            })))
        }
    }
}
/// Extends only the currently owned attempt. False means ownership was lost; that worker
/// must not acknowledge the broker message or finalize another worker's attempt.
pub async fn renew(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    lease: Duration,
) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    let lease_ms = i64::try_from(lease.as_millis()).map_err(|_| Error::Integrity)?;
    if lease_ms <= 0 {
        return Err(Error::Integrity);
    }
    Ok(sqlx::query("UPDATE notify.email_message SET lease_until=clock_timestamp()+$4::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3 AND lease_until>clock_timestamp()")
        .bind(tenant).bind(id).bind(fence).bind(lease_ms).execute(tx.conn()).await?.rows_affected()==1)
}
/// Commits accepted delivery and clears both parts under the attempt fence; `relay` is the
/// relay that carried it (kn-dev spec p5/12 C9). False is a lost
/// fence, not permission to acknowledge work another worker may still own.
pub async fn sent(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    message_id: &str,
    relay: &str,
) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query("UPDATE notify.email_message SET status='SENT',sent_at=clock_timestamp(),relay_message_id=$4,relay=$5,lease_until=NULL,last_error=NULL,body_html=NULL,body_text=NULL,attachments=NULL WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
        .bind(tenant).bind(id).bind(fence).bind(message_id).bind(relay).execute(tx.conn()).await?.rows_affected()==1)
}
/// Records only allowlisted failure diagnostics, retains bodies for retry, and atomically clears
/// them for terminal failure. Returns None if the attempt fence was lost (do not ack).
pub async fn failed(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    failure: Failure,
    max_attempts: u32,
    backoff: Duration,
    relay: &str,
) -> Result<Option<AfterFailure>, Error> {
    let tenant = tx.tenant().as_uuid();
    let now: i64 =
        sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp())*1000)::bigint")
            .fetch_one(tx.conn())
            .await?;
    let outcome = after_failure(
        failure,
        u32::try_from(fence).map_err(|_| Error::Integrity)?,
        max_attempts,
        backoff.as_secs(),
    );
    let (status, due, diagnostic) = match outcome {
        AfterFailure::Failed(reason) => ("FAILED", now, reason.diagnostic()),
        AfterFailure::Retry(delay) => (
            "QUEUED",
            now.saturating_add(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX)),
            failure.diagnostic(),
        ),
    };
    let changed=sqlx::query("UPDATE notify.email_message SET status=$4,next_attempt_at=to_timestamp($5::bigint::double precision/1000),lease_until=NULL,last_error=$6,relay=$7,body_html=CASE WHEN $4='FAILED' THEN NULL ELSE body_html END,body_text=CASE WHEN $4='FAILED' THEN NULL ELSE body_text END,attachments=CASE WHEN $4='FAILED' THEN NULL ELSE attachments END WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
        .bind(tenant).bind(id).bind(fence).bind(status).bind(due).bind(diagnostic).bind(relay).execute(tx.conn()).await?.rows_affected()==1;
    Ok(changed.then_some(outcome))
}

#[cfg(test)]
pub(crate) mod tests;
