//! The work of `notify.channel_message` rows a worker sends through a connector (kn-dev spec
//! p10/13 R26, R45, R55): claim under the row lock with mail's lease and fence rules, then settle
//! the claimed attempt. A terminal row keeps no content: `payload` is cleared in the same
//! statement that ends it (the table's CHECK).

use std::time::Duration;

use kn_db::TenantTx;
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

use crate::delivery::{Admission, State, admission, backoff};

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

/// A claimed attempt.
pub struct Attempt {
    /// The delivery.
    pub id: Uuid,
    /// The attempt fence.
    pub fence: i32,
    /// The channel key.
    pub channel: String,
    /// The rendered parts, the address and the target, until the row is terminal.
    pub payload: Value,
}

/// What the broker does with the event after reading the row.
pub enum Claim {
    /// Missing or terminal.
    Ack,
    /// A live lease or a hold (quiet hours, backoff): keep the work until then.
    Defer(Duration),
    /// The attempts are used up: the row was ended in this transaction.
    Exhausted,
    /// Commit, then call the provider.
    Send(Box<Attempt>),
}

/// Claims due work under the row lock.
pub async fn claim(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    lease: Duration,
    max_attempts: u32,
) -> Result<Claim, Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query("SELECT status,attempts,channel,payload,(extract(epoch FROM clock_timestamp())*1000)::bigint AS now_ms,(extract(epoch FROM next_attempt_at)*1000)::bigint AS due_ms,(extract(epoch FROM lease_until)*1000)::bigint AS lease_ms FROM notify.channel_message WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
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
        _ => State::Terminal,
    };
    match admission(Some(state), attempts, row.try_get("now_ms")?, lease) {
        Admission::Ack => Ok(Claim::Ack),
        Admission::Defer(delay) => Ok(Claim::Defer(delay)),
        Admission::Claim { attempt, .. } => {
            if attempts >= max_attempts {
                end(tx, id, None, "FAILED", Some("ATTEMPTS_EXHAUSTED")).await?;
                return Ok(Claim::Exhausted);
            }
            let fence = i32::try_from(attempt).map_err(|_| Error::Integrity)?;
            let lease_ms = i64::try_from(lease.as_millis()).map_err(|_| Error::Integrity)?;
            sqlx::query("UPDATE notify.channel_message SET status='SENDING',attempts=$3,lease_until=clock_timestamp()+$4::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2")
                .bind(tenant)
                .bind(id)
                .bind(fence)
                .bind(lease_ms.max(1))
                .execute(tx.conn())
                .await?;
            Ok(Claim::Send(Box::new(Attempt {
                id,
                fence,
                channel: row.try_get("channel")?,
                payload: row
                    .try_get::<Option<Value>, _>("payload")?
                    .ok_or(Error::Integrity)?,
            })))
        }
    }
}

/// Ends a row: terminal status, no content, a code (R44, R45). `fence` `None` ends it regardless
/// (the claim's own exhaustion); else only the claimed attempt may.
pub async fn end(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: Option<i32>,
    status: &'static str,
    code: Option<&str>,
) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query("UPDATE notify.channel_message SET status=$4,lease_until=NULL,payload=NULL,last_error=$5,sent_at=CASE WHEN $4='SENT' THEN clock_timestamp() ELSE sent_at END WHERE tenant_id=$1 AND id=$2 AND ($3::integer IS NULL OR (status='SENDING' AND attempts=$3))")
        .bind(tenant)
        .bind(id)
        .bind(fence)
        .bind(status)
        .bind(code)
        .execute(tx.conn())
        .await?
        .rows_affected()
        == 1)
}

/// The provider that accepted the attempt: `SENT`.
pub async fn sent(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    provider: &str,
) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("UPDATE notify.channel_message SET provider=$3 WHERE tenant_id=$1 AND id=$2")
        .bind(tenant)
        .bind(id)
        .bind(provider)
        .execute(tx.conn())
        .await?;
    end(tx, id, Some(fence), "SENT", None).await
}

/// What a failed attempt leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// Terminal with this code.
    Failed(&'static str),
    /// Retried after this delay.
    Retry(Duration),
}

/// Records a failed attempt (R5, R55): a recipient's refusal is terminal; a provider failure
/// retries with backoff until the attempts are used up. `None` when the fence was lost.
pub async fn failed(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    terminal: Option<&'static str>,
    max_attempts: u32,
    base: Duration,
) -> Result<Option<After>, Error> {
    let tenant = tx.tenant().as_uuid();
    let attempt = u32::try_from(fence).map_err(|_| Error::Integrity)?;
    let after = match terminal {
        Some(code) => After::Failed(code),
        None if attempt >= max_attempts => After::Failed("ATTEMPTS_EXHAUSTED"),
        None => After::Retry(backoff(base.as_secs(), attempt)),
    };
    let changed = match after {
        After::Failed(code) => end(tx, id, Some(fence), "FAILED", Some(code)).await?,
        After::Retry(delay) => {
            sqlx::query("UPDATE notify.channel_message SET status='QUEUED',lease_until=NULL,last_error='PROVIDER_UNAVAILABLE',next_attempt_at=clock_timestamp()+$4::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
                .bind(tenant)
                .bind(id)
                .bind(fence)
                .bind(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX))
                .execute(tx.conn())
                .await?
                .rows_affected()
                == 1
        }
    };
    Ok(changed.then_some(after))
}

/// Releases a claimed attempt without spending it (R8: over the provider's pace; R7: every
/// breaker open): back to `QUEUED` after `delay`, the attempt count as before the claim.
pub async fn release(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    fence: i32,
    delay: Duration,
) -> Result<bool, Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query("UPDATE notify.channel_message SET status='QUEUED',lease_until=NULL,attempts=attempts-1,next_attempt_at=clock_timestamp()+$4::bigint*interval '1 millisecond' WHERE tenant_id=$1 AND id=$2 AND status='SENDING' AND attempts=$3")
        .bind(tenant)
        .bind(id)
        .bind(fence)
        .bind(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX).max(1))
        .execute(tx.conn())
        .await?
        .rows_affected()
        == 1)
}
