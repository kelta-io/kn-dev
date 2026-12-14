//! What the routes (C7) and the port (C9) do, once: create, complete, get, list, download link,
//! delete (kn-dev spec p6/04 → Create, Complete, Download, Delete). **Security path** (rule 10).
//!
//! Every operation first asks core whether the call's principal may read (then update) the
//! parent (C6), with the exact assertion core signed for the call; kn-files never filters on its
//! own. An attachment that does not exist, is another tenant's, or whose parent the caller cannot
//! read is [`FilesError::NotFound`]; the row lookup's result is used only after the access check.
use crate::attachments::{self, Attachment, Creator, NewAttachment, Reason, Status};
use crate::audit::{self, Change, Staged};
use crate::core::{Action, Core, CoreError};
use crate::settings::{FilesSettings, Values};
use crate::store::slot::StoreSlot;
use crate::store::{Link, ObjectKey, ObjectStore, StoreError};
use crate::{names, sniff};
use jiff::Timestamp;
use kn_audit::AuditQueue;
use kn_config::Secret;
use kn_db::{Db, SchemaName, TenantId, TenantScope, TenantTx};
use std::sync::Arc;
use uuid::Uuid;

/// The most rows a list answers.
pub const MAX_PAGE: u32 = 100;
/// How many `DELETING` rows a delete finishes right away.
pub const FINISH_NOW: u32 = 8;

/// Why an operation did not happen: each maps to one route answer and one port error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FilesError {
    /// `404 NOT_FOUND`.
    #[error("not found")]
    NotFound,
    /// `403 ATTACHMENT_PARENT_NOT_EDITABLE`.
    #[error("the parent record is not editable")]
    ParentNotEditable,
    /// `400` at `pointer`, with the constraint `code`.
    #[error("{code} at {pointer}")]
    Invalid {
        /// The constraint.
        code: &'static str,
        /// The JSON pointer.
        pointer: &'static str,
    },
    /// `422 ATTACHMENT_TYPE_NOT_ALLOWED`: the declared type at create, or the sniffed one.
    #[error("the type is not allowed")]
    TypeNotAllowed {
        /// The sniffed type, at completion.
        sniffed: Option<&'static str>,
    },
    /// `422 ATTACHMENT_TOO_LARGE`.
    #[error("the file is over the limit")]
    TooLarge {
        /// The effective limit.
        limit: u64,
    },
    /// `422 ATTACHMENT_LIMIT_REACHED`.
    #[error("the record has as many attachments as allowed")]
    LimitReached {
        /// `files.max-attachments-per-record`.
        limit: u64,
    },
    /// `422 FILES_STORAGE_FULL`.
    #[error("the tenant's storage is full")]
    StorageFull {
        /// `files.max-tenant-bytes`.
        limit: u64,
    },
    /// `409 ATTACHMENT_NOT_UPLOADED`.
    #[error("the bytes have not arrived")]
    NotUploaded,
    /// `409 ATTACHMENT_SIZE_MISMATCH`.
    #[error("the stored size is not the signed one")]
    SizeMismatch,
    /// `409 ATTACHMENT_CHECKSUM_MISMATCH`.
    #[error("the stored checksum is not the signed one")]
    ChecksumMismatch,
    /// `409 ATTACHMENT_CHANGED`.
    #[error("the object changed during completion")]
    Changed,
    /// `409 ATTACHMENT_NOT_STORED`.
    #[error("the attachment is not stored")]
    NotStored,
    /// `424 FILES_STORE_UNAVAILABLE`.
    #[error("the store is unavailable")]
    StoreUnavailable,
    /// `424 FILES_ACCESS_UNAVAILABLE`.
    #[error("the access check is unavailable")]
    AccessUnavailable,
    /// The database or the audit queue failed: `503`, retried by the client.
    #[error("kn-files is unavailable")]
    Unavailable,
}

impl From<sqlx::Error> for FilesError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

impl From<kn_db::DbError> for FilesError {
    fn from(_: kn_db::DbError) -> Self {
        Self::Unavailable
    }
}

impl From<kn_audit::AuditError> for FilesError {
    fn from(_: kn_audit::AuditError) -> Self {
        Self::Unavailable
    }
}

impl From<kn_outbox::OutboxError> for FilesError {
    fn from(_: kn_outbox::OutboxError) -> Self {
        Self::Unavailable
    }
}

/// Who acts, from a verified call: never from a path, a query or a body.
pub struct Caller {
    /// The call's tenant.
    pub tenant: TenantId,
    /// The principal.
    pub creator: Creator,
    /// The install a delegated call acted through: the signed `caller.via` (kn-dev spec p8/05
    /// C9). Its audit events name it (`actor.via`, p5/01 C18).
    pub via: Option<Uuid>,
    /// The user's org node and assignment, the signed `caller.nid` and `caller.aid`
    /// of a native route call (kn-dev spec p9/03 R39): its audit events name them (p9/06 R56, R61).
    /// `None` for a port call's principal and a call that carries none: the root.
    pub binding: Option<(Uuid, Uuid)>,
    /// The compact JWS core signed for the call (C6).
    pub assertion: Secret<String>,
}

impl Caller {
    /// The audit actor of this caller's change: the user, through [`Self::via`] when the call was
    /// delegated (kn-dev spec p8/05 C9).
    pub fn actor(&self) -> kn_audit::Actor {
        let actor = match (self.creator, self.via) {
            (Creator::User(user), Some(via)) => kn_audit::Actor::user_via(user, via),
            (creator, _) => audit::actor(Some(creator)),
        };
        match (self.creator, self.binding) {
            (Creator::User(_), Some((node, assignment))) => actor.at(node, Some(assignment)),
            _ => actor,
        }
    }
}

/// A create's input, as the route's attributes and the port's input name it.
#[derive(Clone, Debug, Default)]
pub struct CreateInput {
    /// The parent's collection.
    pub collection: String,
    /// The parent's record id.
    pub record: String,
    /// The file name.
    pub name: String,
    /// The byte count.
    pub size: u64,
    /// The client's claimed type.
    pub declared_type: String,
    /// Hex SHA-256.
    pub sha256: String,
}

/// A created attachment and its upload link.
pub struct Created {
    /// The `PENDING` row.
    pub attachment: Attachment,
    /// The upload link (C8).
    pub upload: Link,
}

/// A download link.
pub struct DownloadLink {
    /// Its id (UUIDv7, not stored).
    pub id: Uuid,
    /// The link.
    pub link: Link,
}

/// A page of a parent's attachments.
pub struct Page {
    /// The rows.
    pub rows: Vec<Attachment>,
    /// The last row's id when another page may follow.
    pub next: Option<Uuid>,
}

/// The shared state. Clone freely.
#[derive(Clone)]
pub struct Files {
    db: Db,
    settings: FilesSettings,
    store: StoreSlot,
    core: Arc<Core>,
    queue: AuditQueue,
}

/// The scope of `tenant` in kn-files' schema.
pub fn scope(tenant: TenantId) -> TenantScope {
    TenantScope::new(
        tenant,
        SchemaName::parse(audit::SCHEMA).unwrap_or_else(|_| unreachable_schema()),
    )
}

#[allow(
    clippy::panic,
    reason = "a constant schema name; audit::tests::queue_builds proves it"
)]
fn unreachable_schema() -> SchemaName {
    panic!("files is not a valid schema name")
}

fn hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Files {
    /// The operations over their parts.
    pub fn new(
        db: Db,
        settings: FilesSettings,
        store: StoreSlot,
        core: Arc<Core>,
        queue: AuditQueue,
    ) -> Self {
        Self {
            db,
            settings,
            store,
            core,
            queue,
        }
    }

    /// The database.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// The settings.
    pub fn settings(&self) -> &FilesSettings {
        &self.settings
    }

    /// The store slot.
    pub fn store_slot(&self) -> &StoreSlot {
        &self.store
    }

    /// The audit queue.
    pub fn queue(&self) -> &AuditQueue {
        &self.queue
    }

    /// The core client.
    pub fn core(&self) -> &Core {
        &self.core
    }

    fn store(&self) -> Result<Arc<dyn ObjectStore>, FilesError> {
        self.store.store().ok_or(FilesError::StoreUnavailable)
    }

    async fn tenant_values(&self, tenant: TenantId) -> Result<Values, FilesError> {
        self.settings
            .tenant(tenant)
            .await
            .map_err(|_| FilesError::Unavailable)
    }

    /// Opens the tenant's transaction.
    ///
    /// # Errors
    /// [`FilesError::Unavailable`].
    pub async fn begin(&self, tenant: TenantId) -> Result<TenantTx<'_>, FilesError> {
        Ok(self
            .db
            .begin_tenant(&scope(tenant), kn_db::NodeBinding::root("kn-files:ops"))
            .await?)
    }

    async fn allowed(
        &self,
        caller: &Caller,
        collection: &str,
        record: &str,
        action: Action,
    ) -> Result<bool, FilesError> {
        let deadline = self.settings.platform().check_timeout();
        match self
            .core
            .record_access(
                &caller.assertion,
                collection,
                &[record.to_owned()],
                action,
                deadline,
            )
            .await
        {
            Ok(answers) => Ok(answers.get(record).copied().unwrap_or(false)),
            // A refused check allows nothing.
            Err(CoreError::Refused(_) | CoreError::NotFound) => Ok(false),
            Err(CoreError::Unavailable | CoreError::Malformed) => {
                Err(FilesError::AccessUnavailable)
            }
        }
    }

    /// Read, then (for an update) update (C6, C7): `404`, then `403`.
    async fn parent(
        &self,
        caller: &Caller,
        collection: &str,
        record: &str,
        update: bool,
    ) -> Result<(), FilesError> {
        if !self
            .allowed(caller, collection, record, Action::Read)
            .await?
        {
            return Err(FilesError::NotFound);
        }
        if update
            && !self
                .allowed(caller, collection, record, Action::Update)
                .await?
        {
            return Err(FilesError::ParentNotEditable);
        }
        Ok(())
    }

    /// The row `id` and the access check on its parent.
    async fn row(&self, caller: &Caller, id: Uuid, update: bool) -> Result<Attachment, FilesError> {
        let mut tx = self.begin(caller.tenant).await?;
        let row = attachments::get(&mut tx, id).await?;
        tx.commit().await?;
        let row = row.ok_or(FilesError::NotFound)?;
        self.parent(caller, &row.collection, &row.record, update)
            .await?;
        Ok(row)
    }

    /// Create (→ Create, checks 1–6).
    ///
    /// # Errors
    /// [`FilesError`], the first check that fails; nothing is written.
    pub async fn create(&self, caller: &Caller, input: CreateInput) -> Result<Created, FilesError> {
        let name = names::clean(&input.name).map_err(|error| FilesError::Invalid {
            code: match error {
                names::NameError::Empty => "minLength",
                names::NameError::TooLong => "maxLength",
            },
            pointer: "/data/attributes/name",
        })?;
        if !hex_sha256(&input.sha256) {
            return Err(FilesError::Invalid {
                code: "pattern",
                pointer: "/data/attributes/sha256",
            });
        }
        if input.size == 0 {
            return Err(FilesError::Invalid {
                code: "minimum",
                pointer: "/data/attributes/size",
            });
        }
        let declared =
            sniff::normalize_declared(&input.declared_type).ok_or(FilesError::Invalid {
                code: "pattern",
                pointer: "/data/attributes/declaredType",
            })?;
        for (value, pointer, max) in [
            (&input.collection, "/data/attributes/collection", 255),
            (&input.record, "/data/attributes/record", 64),
        ] {
            if value.is_empty() || value.chars().count() > max {
                return Err(FilesError::Invalid {
                    code: if value.is_empty() {
                        "minLength"
                    } else {
                        "maxLength"
                    },
                    pointer,
                });
            }
        }
        self.parent(caller, &input.collection, &input.record, true)
            .await?;
        let store = self.store()?;
        let values = self.tenant_values(caller.tenant).await?;
        if !sniff::allowed(&values.allowed_types(), &declared) {
            return Err(FilesError::TypeNotAllowed { sniffed: None });
        }
        let limit = values.effective_limit();
        if input.size > limit {
            return Err(FilesError::TooLarge { limit });
        }
        let checksum =
            crate::store::s3::checksum_b64(&input.sha256).ok_or(FilesError::Invalid {
                code: "pattern",
                pointer: "/data/attributes/sha256",
            })?;
        let mut tx = self.begin(caller.tenant).await?;
        attachments::lock_tenant(&mut tx).await?;
        let per_record = values.max_per_record();
        if attachments::count_parent(&mut tx, &input.collection, &input.record).await? >= per_record
        {
            return Err(FilesError::LimitReached { limit: per_record });
        }
        let budget = values.max_tenant_bytes();
        if attachments::tenant_bytes(&mut tx)
            .await?
            .saturating_add(input.size)
            > budget
        {
            return Err(FilesError::StorageFull { limit: budget });
        }
        let row = attachments::insert(
            &mut tx,
            &NewAttachment {
                id: Uuid::now_v7(),
                collection: &input.collection,
                record: &input.record,
                name: &name,
                size: input.size,
                declared_type: &declared,
                sha256: &input.sha256,
                created_by: caller.creator,
            },
        )
        .await?;
        let mut staged = Staged::new();
        staged
            .enqueue(&self.queue, &mut tx, Change::Created, &row, caller.actor())
            .await?;
        staged.commit(&self.queue, tx).await?;
        let ttl = self.settings.platform().upload_ttl_seconds();
        let key = ObjectKey::attachment(caller.tenant.as_uuid(), row.id);
        let upload = store.presign_put(&key, row.size, &checksum, ttl, row.created_at);
        Ok(Created {
            attachment: row,
            upload,
        })
    }

    /// Moves `row` to `DELETING` with its event, in its own transaction.
    async fn refuse(
        &self,
        tenant: TenantId,
        row: &Attachment,
        reason: Reason,
        actor: Option<Creator>,
    ) -> Result<(), FilesError> {
        let mut tx = self.begin(tenant).await?;
        if let Some(changed) = attachments::mark_deleting(&mut tx, row.id, reason).await? {
            let mut staged = Staged::new();
            staged
                .enqueue(
                    &self.queue,
                    &mut tx,
                    Change::Deleted(reason),
                    &changed,
                    audit::actor(actor),
                )
                .await?;
            staged.commit(&self.queue, tx).await?;
        }
        Ok(())
    }

    /// Complete (→ Complete, steps 1–4). A `STORED` attachment answers again with no store call.
    ///
    /// # Errors
    /// [`FilesError`].
    pub async fn complete(&self, caller: &Caller, id: Uuid) -> Result<Attachment, FilesError> {
        let row = self.row(caller, id, true).await?;
        if row.status == Status::Stored {
            return Ok(row);
        }
        let store = self.store()?;
        let key = ObjectKey::attachment(caller.tenant.as_uuid(), row.id);
        let head = match store.head(&key).await {
            Ok(head) => head,
            Err(StoreError::NotFound) => return Err(FilesError::NotUploaded),
            Err(_) => return Err(FilesError::StoreUnavailable),
        };
        if head.size != row.size {
            self.refuse(caller.tenant, &row, Reason::Mismatch, Some(caller.creator))
                .await?;
            return Err(FilesError::SizeMismatch);
        }
        let expected = crate::store::s3::checksum_b64(&row.sha256);
        if head.checksum_sha256.is_none() || head.checksum_sha256 != expected {
            self.refuse(caller.tenant, &row, Reason::Mismatch, Some(caller.creator))
                .await?;
            return Err(FilesError::ChecksumMismatch);
        }
        let len = row.size.min(sniff::SNIFF_BYTES as u64);
        let bytes = match store.get_range(&key, len, &head.etag).await {
            Ok(bytes) => bytes,
            Err(StoreError::PreconditionFailed) => return Err(FilesError::Changed),
            Err(_) => return Err(FilesError::StoreUnavailable),
        };
        let sniffed = sniff::sniff(&bytes, &row.declared_type);
        let values = self.tenant_values(caller.tenant).await?;
        if !sniff::allowed(&values.allowed_types(), sniffed) {
            self.refuse(
                caller.tenant,
                &row,
                Reason::TypeRefused,
                Some(caller.creator),
            )
            .await?;
            return Err(FilesError::TypeNotAllowed {
                sniffed: Some(sniffed),
            });
        }
        let mut tx = self.begin(caller.tenant).await?;
        let stored = attachments::mark_stored(&mut tx, row.id, sniffed, &head.etag)
            .await?
            .ok_or(FilesError::NotFound)?;
        let mut staged = Staged::new();
        staged
            .enqueue(
                &self.queue,
                &mut tx,
                Change::Stored,
                &stored,
                caller.actor(),
            )
            .await?;
        staged.commit(&self.queue, tx).await?;
        Ok(stored)
    }

    /// One attachment, any status but `DELETING`.
    ///
    /// # Errors
    /// [`FilesError`].
    pub async fn get(&self, caller: &Caller, id: Uuid) -> Result<Attachment, FilesError> {
        self.row(caller, id, false).await
    }

    /// The parent's `STORED` attachments, newest first.
    ///
    /// # Errors
    /// [`FilesError`].
    pub async fn list(
        &self,
        caller: &Caller,
        collection: &str,
        record: &str,
        after: Option<Uuid>,
        size: u32,
    ) -> Result<Page, FilesError> {
        self.parent(caller, collection, record, false).await?;
        let size = size.clamp(1, MAX_PAGE);
        let mut tx = self.begin(caller.tenant).await?;
        let mut rows = attachments::list(&mut tx, collection, record, after, size + 1).await?;
        tx.commit().await?;
        let more = rows.len() > size as usize;
        rows.truncate(size as usize);
        let next = more.then(|| rows.last().map(|row| row.id)).flatten();
        Ok(Page { rows, next })
    }

    /// Whether the caller may edit the parent record, so a create or delete on it would pass the
    /// parent check: core's record-access `update`, the same check (kn-dev spec p4/16 C9). The
    /// route's list answers it as `meta.editable`; the port does not ask.
    ///
    /// # Errors
    /// [`FilesError::AccessUnavailable`].
    pub async fn editable(
        &self,
        caller: &Caller,
        collection: &str,
        record: &str,
    ) -> Result<bool, FilesError> {
        self.allowed(caller, collection, record, Action::Update)
            .await
    }

    /// A download link of a `STORED` attachment (→ Download), its event committed first.
    ///
    /// # Errors
    /// [`FilesError`].
    pub async fn download_link(
        &self,
        caller: &Caller,
        id: Uuid,
    ) -> Result<(Attachment, DownloadLink), FilesError> {
        let row = self.row(caller, id, false).await?;
        if row.status != Status::Stored {
            return Err(FilesError::NotStored);
        }
        let store = self.store()?;
        let mut tx = self.begin(caller.tenant).await?;
        let mut staged = Staged::new();
        staged
            .enqueue(
                &self.queue,
                &mut tx,
                Change::DownloadLinkIssued,
                &row,
                caller.actor(),
            )
            .await?;
        staged.commit(&self.queue, tx).await?;
        let ttl = self.settings.platform().download_ttl_seconds();
        let key = ObjectKey::attachment(caller.tenant.as_uuid(), row.id);
        let content_type = row.content_type.as_deref().unwrap_or(sniff::OCTET_STREAM);
        let link = store.presign_get(
            &key,
            content_type,
            &names::content_disposition(&row.name),
            ttl,
            Timestamp::now(),
        );
        Ok((
            row,
            DownloadLink {
                id: Uuid::now_v7(),
                link,
            },
        ))
    }

    /// The bytes of a `STORED` attachment, streamed from the store (kn-dev spec p4/16 C9): the
    /// same parent read check and audit event as a download link, then the object's stream. The
    /// size the store answers must be the stored size, or the download is refused.
    ///
    /// # Errors
    /// [`FilesError`]; an object the store does not hold, or of another size, is
    /// `FilesError::StoreUnavailable`.
    pub async fn content(
        &self,
        caller: &Caller,
        id: Uuid,
    ) -> Result<(Attachment, crate::store::ObjectStream), FilesError> {
        let row = self.row(caller, id, false).await?;
        if row.status != Status::Stored {
            return Err(FilesError::NotStored);
        }
        let store = self.store()?;
        let mut tx = self.begin(caller.tenant).await?;
        let mut staged = Staged::new();
        staged
            .enqueue(
                &self.queue,
                &mut tx,
                Change::DownloadLinkIssued,
                &row,
                caller.actor(),
            )
            .await?;
        staged.commit(&self.queue, tx).await?;
        let key = ObjectKey::attachment(caller.tenant.as_uuid(), row.id);
        let stream = store
            .get_stream(&key)
            .await
            .map_err(|_| FilesError::StoreUnavailable)?;
        if stream.size != row.size {
            return Err(FilesError::StoreUnavailable);
        }
        Ok((row, stream))
    }

    /// Delete (→ Delete): `DELETING` with its event, then the object and the row once the upload
    /// link has expired; else the sweep does both.
    ///
    /// # Errors
    /// [`FilesError`].
    pub async fn delete(&self, caller: &Caller, id: Uuid) -> Result<(), FilesError> {
        let row = self.row(caller, id, true).await?;
        let mut tx = self.begin(caller.tenant).await?;
        let Some(changed) = attachments::mark_deleting(&mut tx, row.id, Reason::Caller).await?
        else {
            return Err(FilesError::NotFound);
        };
        let mut staged = Staged::new();
        staged
            .enqueue(
                &self.queue,
                &mut tx,
                Change::Deleted(Reason::Caller),
                &changed,
                caller.actor(),
            )
            .await?;
        staged.commit(&self.queue, tx).await?;
        let _ = self
            .finish(caller.tenant, Some(&[row.id]), FINISH_NOW)
            .await;
        Ok(())
    }

    /// Deletes the objects, then the rows, of up to `limit` `DELETING` rows whose upload link has
    /// expired (→ Lifecycle). A store `404` counts as deleted; another failure leaves the row for
    /// the next pass. Returns how many rows went.
    ///
    /// # Errors
    /// The database failed.
    pub async fn finish(
        &self,
        tenant: TenantId,
        only: Option<&[Uuid]>,
        limit: u32,
    ) -> Result<u64, FilesError> {
        let Some(store) = self.store.store() else {
            return Ok(0);
        };
        let ttl = self.settings.platform().upload_ttl_seconds();
        let mut tx = self.begin(tenant).await?;
        let ids = attachments::finishable(&mut tx, ttl, only, limit).await?;
        tx.commit().await?;
        let mut done = 0;
        for id in ids {
            let key = ObjectKey::attachment(tenant.as_uuid(), id);
            match store.delete(&key).await {
                Ok(()) | Err(StoreError::NotFound) => {}
                Err(_) => continue,
            }
            let mut tx = self.begin(tenant).await?;
            if attachments::remove(&mut tx, id).await? {
                done += 1;
            }
            tx.commit().await?;
        }
        Ok(done)
    }

    /// Every row of a parent → `DELETING` with their events, as the platform (C11, C12 step 1).
    ///
    /// # Errors
    /// [`FilesError::Unavailable`]: nothing changed.
    pub async fn parent_gone(
        &self,
        tenant: TenantId,
        collection: &str,
        record: &str,
        reason: Reason,
    ) -> Result<Vec<Uuid>, FilesError> {
        self.parents_gone(tenant, collection, &[record.to_owned()], reason)
            .await
    }

    /// Every row of each parent in `records` → `DELETING` with their events, in one
    /// transaction (kn-dev spec p9/12 R47: a `records.erased` batch, as a `DELETED` event each).
    ///
    /// # Errors
    /// [`FilesError::Unavailable`]: nothing changed.
    pub async fn parents_gone(
        &self,
        tenant: TenantId,
        collection: &str,
        records: &[String],
        reason: Reason,
    ) -> Result<Vec<Uuid>, FilesError> {
        let mut tx = self.begin(tenant).await?;
        let rows = attachments::mark_parents_deleting(&mut tx, collection, records, reason).await?;
        if rows.is_empty() {
            tx.commit().await?;
            return Ok(Vec::new());
        }
        let mut staged = Staged::new();
        for row in &rows {
            staged
                .enqueue(
                    &self.queue,
                    &mut tx,
                    Change::Deleted(reason),
                    row,
                    audit::actor(None),
                )
                .await?;
        }
        staged.commit(&self.queue, tx).await?;
        Ok(rows.into_iter().map(|row| row.id).collect())
    }
}
