//! Writing events: an outbox row in the business transaction.

use kn_db::queue::{self, NewItem, QueueOrder, QueueTable};
use kn_db::{Db, TenantTx};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::envelope::{
    ChangeType, DEFAULT_SERVER_MAX_PAYLOAD, PAYLOAD_HEADROOM_BYTES, PlatformEvent,
    RecordChangedPayload, record_changed_subject, serialize_record_event,
};
use crate::error::{Error, Result};

/// The `LISTEN/NOTIFY` channel relays wait on.
pub const WAKE_CHANNEL: &str = "kn_outbox";

/// How a writer wakes the relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifyMode {
    /// `pg_notify` inside the business transaction (delivered only on commit).
    InTx,
    /// `pg_notify` in its own statement after the commit returned (lost on a crash between
    /// the two; the relay's poll fallback covers that).
    AfterCommit,
    /// No notification: the relay polls.
    None,
}

impl std::str::FromStr for NotifyMode {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "in-tx" => Ok(Self::InTx),
            "after-commit" => Ok(Self::AfterCommit),
            "none" => Ok(Self::None),
            other => Err(Error::Config(format!("notify mode {other:?}"))),
        }
    }
}

/// One record change to publish.
pub struct RecordChange<'a> {
    pub collection: &'a str,
    pub record_id: &'a str,
    pub change: ChangeType,
    pub data: Option<Map<String, Value>>,
    pub previous: Option<Map<String, Value>>,
    pub changed_fields: Vec<String>,
    pub user_id: Option<&'a str>,
    pub contains_masked_fields: bool,
    pub owner_scoped: bool,
}

/// What [`Outbox::emit_record_changed`] wrote.
#[derive(Clone, Copy, Debug)]
pub struct Emitted {
    pub seq: i64,
    pub event_id: Uuid,
    pub partition: i16,
    pub slim: bool,
}

/// The outbox: a partitioned queue whose items are ready-to-publish JetStream messages.
#[derive(Clone)]
pub struct Outbox {
    table: QueueTable,
    max_event_bytes: usize,
    notify: NotifyMode,
}

impl Outbox {
    pub fn new(table: QueueTable, notify: NotifyMode) -> Result<Self> {
        if !matches!(table.order(), QueueOrder::Partitioned { .. }) {
            return Err(Error::Config("the outbox must be a partitioned queue".into()));
        }
        Ok(Self {
            table,
            max_event_bytes: DEFAULT_SERVER_MAX_PAYLOAD - PAYLOAD_HEADROOM_BYTES,
            notify,
        })
    }

    /// The slim-form threshold (reference `kelta.nats.max-event-payload-bytes`).
    pub fn with_max_event_bytes(mut self, limit: usize) -> Self {
        self.max_event_bytes = limit;
        self
    }

    pub fn table(&self) -> &QueueTable {
        &self.table
    }

    pub fn notify_mode(&self) -> NotifyMode {
        self.notify
    }

    /// Writes the record event into `tx`. The tenant in the envelope, the subject and the
    /// `X-Tenant-Id` header all come from the `TenantTx`, never from the caller, and RLS's
    /// `WITH CHECK` refuses a row for any other tenant.
    pub async fn emit_record_changed(
        &self,
        tx: &mut TenantTx,
        change: RecordChange<'_>,
    ) -> Result<Emitted> {
        let tenant = tx.tenant().to_string();
        let event_id = Uuid::now_v7();
        let event = PlatformEvent {
            event_id: event_id.to_string(),
            event_type: change.change.event_type().to_owned(),
            tenant_id: Some(tenant.clone()),
            correlation_id: None,
            user_id: change.user_id.map(str::to_owned),
            timestamp: jiff::Timestamp::now().to_string(),
            payload: RecordChangedPayload {
                collection_name: change.collection.to_owned(),
                record_id: change.record_id.to_owned(),
                change_type: change.change,
                data: change.data,
                previous_data: change.previous,
                changed_fields: change.changed_fields,
                contains_masked_fields: change.contains_masked_fields,
                owner_scoped: change.owner_scoped,
                payload_omitted: false,
            },
        };
        let body = serialize_record_event(&event, self.max_event_bytes)?;
        let subject = record_changed_subject(&tenant, change.collection);
        let partition = partition_for(
            &[tenant.as_bytes(), change.collection.as_bytes(), change.record_id.as_bytes()],
            self.table.partitions(),
        );
        let item = NewItem {
            id: event_id,
            partition,
            kind: &subject,
            payload: &body.bytes,
            max_attempts: 0,
            delay: None,
        };
        let channel = (self.notify == NotifyMode::InTx).then_some(WAKE_CHANNEL);
        let seq = queue::enqueue(tx, &self.table, &item, channel).await?;
        Ok(Emitted {
            seq,
            event_id,
            partition,
            slim: body.slim,
        })
    }

    /// Call after a successful commit (only does anything in [`NotifyMode::AfterCommit`]).
    pub async fn after_commit(&self, db: &Db) -> Result<()> {
        if self.notify == NotifyMode::AfterCommit {
            db.notify(WAKE_CHANNEL).await?;
        }
        Ok(())
    }
}

/// Stable partition for an aggregate key: FNV-1a 64 over the parts (with a separator), mod
/// `partitions`. Stable across processes, Rust versions and restarts (unlike `DefaultHasher`).
pub fn partition_for(parts: &[&[u8]], partitions: i16) -> i16 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            h ^= 0x1f;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for b in *part {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    let n = u64::try_from(partitions.max(1)).unwrap_or(1);
    i16::try_from(h % n).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_is_stable_and_in_range() {
        let a = partition_for(&[b"t", b"orders", b"r1"], 16);
        assert_eq!(a, partition_for(&[b"t", b"orders", b"r1"], 16));
        assert!((0..16).contains(&a));
        // The separator matters: ("ab","c") and ("a","bc") are different aggregates.
        let mut differ = 0;
        for i in 0..64 {
            let x = format!("a{i}");
            if partition_for(&[x.as_bytes(), b"c"], 1024) != partition_for(&[b"a", format!("{i}c").as_bytes()], 1024) {
                differ += 1;
            }
        }
        assert!(differ > 50);
        // Roughly uniform over 16 partitions.
        let mut counts = [0u32; 16];
        for i in 0..16_000 {
            let id = format!("rec-{i}");
            counts[partition_for(&[b"t", b"orders", id.as_bytes()], 16) as usize] += 1;
        }
        assert!(counts.iter().all(|c| (800..1200).contains(c)), "{counts:?}");
    }
}
