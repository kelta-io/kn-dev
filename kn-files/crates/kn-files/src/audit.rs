//! kn-files' audit events (kn-dev spec p6/04 → Events): `files.attachment.created`, `.stored`,
//! `.deleted` and `.download-link-issued`, enqueued on kn-files' audit queue (schema `files`) in
//! the transaction of the change and committed before the answer. No event carries a link, a
//! name, an object key or a digest: the details are `{collection, record, size, contentType}`
//! (and `reason`), the target `{attachment, id}`.
use crate::attachments::{Attachment, Creator, Reason};
use kn_audit::details::{
    FilesAttachmentCreated, FilesAttachmentDeleted, FilesAttachmentDownloadLinkIssued,
    FilesAttachmentStored,
};
use kn_audit::{Actor, AuditEvent, AuditQueue, SecurityLine, Target};
use kn_db::{SchemaName, TenantTx};
use kn_outbox::OutboxError;
use kn_outbox::PendingReceipt;

/// The producer name the catalog's entries list.
pub const PRODUCER: &str = "kn-files";
/// kn-files' schema, which holds its audit queue and pending records.
pub const SCHEMA: &str = "files";
/// The audit target type.
pub const TARGET_TYPE: &str = "attachment";

/// What an event is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// A create.
    Created,
    /// A completion.
    Stored,
    /// A move to `DELETING`.
    Deleted(Reason),
    /// A download link.
    DownloadLinkIssued,
}

/// The process's capacity view.
pub fn capacity_view() -> std::sync::Arc<kn_audit::CapacityView> {
    let meter = opentelemetry::global::meter("kn-files");
    std::sync::Arc::new(kn_audit::CapacityView::new(
        kn_audit::CapacitySettings::default(),
        kn_audit::Metrics::new(&meter),
    ))
}

/// kn-files' audit queue over `capacity`, its partitions not loaded yet.
///
/// # Panics
/// Never: `files` is a valid schema name (a test proves it).
pub fn queue(capacity: std::sync::Arc<kn_audit::CapacityView>) -> AuditQueue {
    #[allow(
        clippy::expect_used,
        reason = "a constant schema name; `queue_builds` proves it"
    )]
    let schema = SchemaName::parse(SCHEMA).expect("files is a valid schema name");
    AuditQueue::new(
        kn_outbox::Outbox::in_schema(kn_outbox::QueueSchema::named(&schema)),
        kn_audit::PendingStore::named(&schema),
        PRODUCER,
        capacity,
    )
}

/// The actor of a change: the caller, or `None` for the platform (the consumer, the sweep).
pub fn actor(caller: Option<Creator>) -> Actor {
    match caller {
        Some(Creator::User(id) | Creator::Module(id)) => Actor::user(id),
        Some(Creator::Guest) => Actor::anonymous(),
        None => Actor::system(),
    }
}

/// The event of `change` to `row`, acted by `actor`.
///
/// # Errors
/// The event does not pass the catalog (a programming error).
pub fn event(change: Change, row: &Attachment, actor: Actor) -> kn_audit::Result<AuditEvent> {
    let (collection, record, size, content_type) = (
        row.collection.clone(),
        row.record.clone(),
        row.size,
        row.content_type.clone(),
    );
    let builder = match change {
        Change::Created => {
            AuditEvent::builder("files.attachment.created").details(&FilesAttachmentCreated {
                collection,
                record,
                size,
                content_type,
            })
        }
        Change::Stored => {
            AuditEvent::builder("files.attachment.stored").details(&FilesAttachmentStored {
                collection,
                record,
                size,
                content_type,
            })
        }
        Change::Deleted(reason) => {
            AuditEvent::builder("files.attachment.deleted").details(&FilesAttachmentDeleted {
                collection,
                record,
                size,
                content_type,
                reason: reason.as_str().to_owned(),
            })
        }
        Change::DownloadLinkIssued => AuditEvent::builder("files.attachment.download-link-issued")
            .details(&FilesAttachmentDownloadLinkIssued {
                collection,
                record,
                size,
                content_type,
            }),
    };
    builder
        .actor(actor)
        .target(Some(Target::new(TARGET_TYPE, row.id.to_string(), None)))
        .build()
}

/// The events one transaction wrote: their receipts for the commit, their `security` lines for
/// after it.
#[derive(Debug, Default)]
pub struct Staged {
    pending: Vec<PendingReceipt>,
    lines: Vec<SecurityLine>,
}

impl Staged {
    /// Nothing staged.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues the event of `change` to `row` in `tx`. An error must roll the change back.
    ///
    /// # Errors
    /// A closed lane, the member limit, or a storage failure.
    pub async fn enqueue(
        &mut self,
        queue: &AuditQueue,
        tx: &mut TenantTx<'_>,
        change: Change,
        row: &Attachment,
        actor: Actor,
    ) -> kn_audit::Result<()> {
        self.enqueue_event(queue, tx, event(change, row, actor)?)
            .await
    }

    /// Stage a catalog-validated event in the same transaction as its decision.
    pub(crate) async fn enqueue_event(
        &mut self,
        queue: &AuditQueue,
        tx: &mut TenantTx<'_>,
        event: AuditEvent,
    ) -> kn_audit::Result<()> {
        let line = event.security_line();
        self.pending
            .push(kn_audit::enqueue(queue, tx, event).await?);
        self.lines.push(line);
        Ok(())
    }

    /// Commits `tx`, wakes the audit relay, then writes the `security` lines.
    ///
    /// # Errors
    /// The commit failed: nothing happened.
    pub async fn commit(self, queue: &AuditQueue, tx: TenantTx<'_>) -> Result<(), OutboxError> {
        queue.outbox().commit(tx, self.pending).await?;
        for line in &self.lines {
            line.write();
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn queue_builds() {
        let _ = queue(capacity_view());
    }

    /// No event carries a name, a digest, a link or a key.
    #[test]
    fn events_carry_no_name_digest_or_key() {
        let row = Attachment {
            id: Uuid::now_v7(),
            tenant: Uuid::now_v7(),
            collection: "cases".into(),
            record: "r1".into(),
            name: "secret-name.pdf".into(),
            size: 10,
            declared_type: "application/pdf".into(),
            sha256: "a".repeat(64),
            content_type: Some("application/pdf".into()),
            status: crate::attachments::Status::Stored,
            created_by: Creator::User(Uuid::now_v7()),
            created_at: jiff::Timestamp::now(),
            stored_at: None,
            etag: None,
        };
        for change in [
            Change::Created,
            Change::Stored,
            Change::Deleted(Reason::Caller),
            Change::DownloadLinkIssued,
        ] {
            let event = event(change, &row, Actor::system()).unwrap();
            let text = format!("{event:?}");
            assert!(!text.contains("secret-name"), "{text}");
            assert!(!text.contains(&row.sha256), "{text}");
            assert!(!text.contains("t/"), "{text}");
        }
    }
}
