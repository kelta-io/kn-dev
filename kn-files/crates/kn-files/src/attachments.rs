//! The only SQL of `files.attachment` (kn-dev spec p6/04 C2, C5, → Lifecycle). Every statement
//! runs in a `TenantTx` (rule 4) and carries `tenant_id = $1` besides RLS.
use jiff::Timestamp;
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

/// The advisory lock class of a tenant's attachment writes (`knfi`, Create step 6): distinct
/// from kn-db's classes.
pub const LOCK_CLASS: i32 = 0x6b6e_6669;

/// An attachment's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Created; the bytes may not have arrived.
    Pending,
    /// Completed: checked and sniffed.
    Stored,
    /// On its way out: never served (→ Lifecycle).
    Deleting,
}

impl Status {
    /// The stored and served value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Stored => "STORED",
            Self::Deleting => "DELETING",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "STORED" => Self::Stored,
            "DELETING" => Self::Deleting,
            _ => Self::Pending,
        }
    }
}

/// Why a row moved to `DELETING` (`files.attachment.deleted`'s `reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// `DELETE /attachments/{id}` or the port's `delete`.
    Caller,
    /// The parent's delete event (C11).
    ParentDeleted,
    /// The sweep found no parent (C12 step 1).
    ParentGone,
    /// Never completed (C12 step 2).
    Expired,
    /// The sniffed type is not allowed (Complete step 3).
    TypeRefused,
    /// The stored bytes are not the ones signed for (Complete step 2, C12 step 4).
    Mismatch,
}

impl Reason {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::ParentDeleted => "parent-deleted",
            Self::ParentGone => "parent-gone",
            Self::Expired => "expired",
            Self::TypeRefused => "type-refused",
            Self::Mismatch => "mismatch",
        }
    }
}

/// Who created a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Creator {
    /// A user, by a route call.
    User(Uuid),
    /// A tenant module install's service principal, by a port call.
    Module(Uuid),
    /// An admitted anonymous public-media upload, with no fictitious user identity.
    Guest,
}

impl Creator {
    fn parts(self) -> (&'static str, Option<Uuid>) {
        match self {
            Self::User(id) => ("user", Some(id)),
            Self::Module(id) => ("module", Some(id)),
            Self::Guest => ("guest", None),
        }
    }
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// The id.
    pub id: Uuid,
    /// The tenant.
    pub tenant: Uuid,
    /// The parent's collection.
    pub collection: String,
    /// The parent's record id.
    pub record: String,
    /// The cleaned name.
    pub name: String,
    /// The signed size.
    pub size: u64,
    /// The client's claim.
    pub declared_type: String,
    /// Hex SHA-256.
    pub sha256: String,
    /// The sniffed type, once stored.
    pub content_type: Option<String>,
    /// The status.
    pub status: Status,
    /// Who created it.
    pub created_by: Creator,
    /// When.
    pub created_at: Timestamp,
    /// When it was completed.
    pub stored_at: Option<Timestamp>,
    /// The stored object's `ETag`.
    pub etag: Option<String>,
}

/// What a create inserts.
pub struct NewAttachment<'a> {
    /// The id (UUIDv7).
    pub id: Uuid,
    /// The parent's collection.
    pub collection: &'a str,
    /// The parent's record.
    pub record: &'a str,
    /// The cleaned name.
    pub name: &'a str,
    /// The size.
    pub size: u64,
    /// The normalized declared type.
    pub declared_type: &'a str,
    /// Hex SHA-256.
    pub sha256: &'a str,
    /// The caller.
    pub created_by: Creator,
}

/// The served columns, as a macro so each statement is one `&'static str` (`concat!`): no SQL
/// text is built at run time.
macro_rules! columns {
    () => {
        "id, tenant_id, collection, record, name, size, declared_type, sha256, content_type, status, \
    created_by_type, created_by_id, floor(extract(epoch FROM created_at) * 1000000)::bigint AS created_us, \
    floor(extract(epoch FROM stored_at) * 1000000)::bigint AS stored_us, etag"
    };
}

fn micros(value: Option<i64>) -> Option<Timestamp> {
    value.and_then(|us| Timestamp::from_microsecond(us).ok())
}

fn row(row: &sqlx::postgres::PgRow) -> Result<Attachment, sqlx::Error> {
    let creator_type: String = row.try_get("created_by_type")?;
    let creator: Option<Uuid> = row.try_get("created_by_id")?;
    let size: i64 = row.try_get("size")?;
    let status: String = row.try_get("status")?;
    Ok(Attachment {
        id: row.try_get("id")?,
        tenant: row.try_get("tenant_id")?,
        collection: row.try_get("collection")?,
        record: row.try_get("record")?,
        name: row.try_get("name")?,
        size: u64::try_from(size).unwrap_or(0),
        declared_type: row.try_get("declared_type")?,
        sha256: row.try_get("sha256")?,
        content_type: row.try_get("content_type")?,
        status: Status::parse(&status),
        created_by: match (creator_type.as_str(), creator) {
            ("module", Some(id)) => Creator::Module(id),
            ("user", Some(id)) => Creator::User(id),
            ("guest", None) => Creator::Guest,
            _ => return Err(sqlx::Error::Protocol("invalid attachment creator".into())),
        },
        created_at: micros(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        stored_at: micros(row.try_get("stored_us")?),
        etag: row.try_get("etag")?,
    })
}

fn tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant().as_uuid()
}

fn bigint(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Takes the tenant's attachment lock until the transaction ends (Create step 6).
///
/// # Errors
/// A database error.
pub async fn lock_tenant(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    let id = tenant(tx);
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(LOCK_CLASS)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The parent's rows in every status.
///
/// # Errors
/// A database error.
pub async fn count_parent(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: &str,
) -> Result<u64, sqlx::Error> {
    let id = tenant(tx);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM files.attachment WHERE tenant_id = $1 AND collection = $2 AND record = $3",
    )
    .bind(id)
    .bind(collection)
    .bind(record)
    .fetch_one(tx.conn())
    .await?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// The tenant's bytes in every status.
///
/// # Errors
/// A database error.
pub async fn tenant_bytes(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
    let id = tenant(tx);
    let bytes: i64 = sqlx::query_scalar(
        "SELECT (COALESCE((SELECT sum(size) FROM files.attachment WHERE tenant_id = $1), 0) + COALESCE((SELECT sum(reserved_original_bytes + derivative_size) FROM files.public_media_intent WHERE tenant_id = $1), 0))::bigint",
    )
    .bind(id)
    .fetch_one(tx.conn())
    .await?;
    Ok(u64::try_from(bytes).unwrap_or(0))
}

/// Inserts a `PENDING` row.
///
/// # Errors
/// A database error.
pub async fn insert(
    tx: &mut TenantTx<'_>,
    new: &NewAttachment<'_>,
) -> Result<Attachment, sqlx::Error> {
    let id = tenant(tx);
    let (kind, creator) = new.created_by.parts();
    let inserted = sqlx::query(concat!(
        "INSERT INTO files.attachment (id, tenant_id, collection, record, name, size, declared_type, sha256, \
         created_by_type, created_by_id) VALUES ($2, $1, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(new.id)
    .bind(new.collection)
    .bind(new.record)
    .bind(new.name)
    .bind(bigint(new.size))
    .bind(new.declared_type)
    .bind(new.sha256)
    .bind(kind)
    .bind(creator)
    .fetch_one(tx.conn())
    .await?;
    row(&inserted)
}

/// One row that reads may serve: `PENDING` or `STORED`, never `DELETING`.
///
/// # Errors
/// A database error.
pub async fn get(
    tx: &mut TenantTx<'_>,
    attachment: Uuid,
) -> Result<Option<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let found = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM files.attachment WHERE tenant_id = $1 AND id = $2 AND status <> 'DELETING'"
    ))
    .bind(id)
    .bind(attachment)
    .fetch_optional(tx.conn())
    .await?;
    found.as_ref().map(row).transpose()
}

/// The same row locked for an update, in any status but `DELETING`.
///
/// # Errors
/// A database error.
pub async fn get_for_update(
    tx: &mut TenantTx<'_>,
    attachment: Uuid,
) -> Result<Option<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let found = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM files.attachment WHERE tenant_id = $1 AND id = $2 AND status <> 'DELETING' FOR UPDATE"
    ))
    .bind(id)
    .bind(attachment)
    .fetch_optional(tx.conn())
    .await?;
    found.as_ref().map(row).transpose()
}

/// The parent's `STORED` rows, newest first, after `after` (a row id of the previous page).
///
/// # Errors
/// A database error.
pub async fn list(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: &str,
    after: Option<Uuid>,
    limit: u32,
) -> Result<Vec<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let rows = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM files.attachment a WHERE tenant_id = $1 AND collection = $2 AND record = $3 \
         AND status = 'STORED' AND ($4::uuid IS NULL OR (a.created_at, a.id) < \
         (SELECT b.created_at, b.id FROM files.attachment b WHERE b.tenant_id = $1 AND b.id = $4)) \
         ORDER BY created_at DESC, id DESC LIMIT $5"
    ))
    .bind(id)
    .bind(collection)
    .bind(record)
    .bind(after)
    .bind(i64::from(limit))
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row).collect()
}

/// `PENDING` → `STORED`, only while still `PENDING` (a concurrent delete wins).
///
/// # Errors
/// A database error.
pub async fn mark_stored(
    tx: &mut TenantTx<'_>,
    attachment: Uuid,
    content_type: &str,
    etag: &str,
) -> Result<Option<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let updated = sqlx::query(concat!(
        "UPDATE files.attachment SET status = 'STORED', content_type = $3, etag = $4, stored_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING' RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(attachment)
    .bind(content_type)
    .bind(etag)
    .fetch_optional(tx.conn())
    .await?;
    updated.as_ref().map(row).transpose()
}

/// One row → `DELETING`, unless it is already.
///
/// # Errors
/// A database error.
pub async fn mark_deleting(
    tx: &mut TenantTx<'_>,
    attachment: Uuid,
    reason: Reason,
) -> Result<Option<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let updated = sqlx::query(concat!(
        "UPDATE files.attachment SET status = 'DELETING', deleting_at = now(), delete_reason = $3 \
         WHERE tenant_id = $1 AND id = $2 AND status <> 'DELETING' RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(attachment)
    .bind(reason.as_str())
    .fetch_optional(tx.conn())
    .await?;
    updated.as_ref().map(row).transpose()
}

/// Every row of each parent in `records` of `collection` → `DELETING` (C11, C12 step 1,
/// p9/12 R47); a repeat changes nothing.
///
/// # Errors
/// A database error.
pub async fn mark_parents_deleting(
    tx: &mut TenantTx<'_>,
    collection: &str,
    records: &[String],
    reason: Reason,
) -> Result<Vec<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let rows = sqlx::query(concat!(
        "UPDATE files.attachment SET status = 'DELETING', deleting_at = now(), delete_reason = $4 \
         WHERE tenant_id = $1 AND collection = $2 AND record = ANY($3) AND status <> 'DELETING' RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(collection)
    .bind(records)
    .bind(reason.as_str())
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row).collect()
}

/// `DELETING` rows whose upload link has expired (`created_at + ttl` passed), oldest first:
/// their objects may go (→ Lifecycle). `only` limits them to the given ids.
///
/// # Errors
/// A database error.
pub async fn finishable(
    tx: &mut TenantTx<'_>,
    upload_ttl_seconds: u32,
    only: Option<&[Uuid]>,
    limit: u32,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let id = tenant(tx);
    sqlx::query_scalar(
        "SELECT id FROM files.attachment WHERE tenant_id = $1 AND status = 'DELETING' \
         AND created_at + make_interval(secs => $2) < now() AND NOT EXISTS (SELECT 1 FROM files.public_media_intent i WHERE i.tenant_id=$1 AND i.attachment_id=files.attachment.id AND i.origin='guest' AND i.upload_expires_at>now()) AND ($3::uuid[] IS NULL OR id = ANY($3)) \
         ORDER BY created_at, id LIMIT $4",
    )
    .bind(id)
    .bind(f64::from(upload_ttl_seconds))
    .bind(only.map(<[Uuid]>::to_vec))
    .bind(i64::from(limit))
    .fetch_all(tx.conn())
    .await
}

/// Removes a `DELETING` row whose object is gone.
///
/// # Errors
/// A database error.
pub async fn remove(tx: &mut TenantTx<'_>, attachment: Uuid) -> Result<bool, sqlx::Error> {
    let id = tenant(tx);
    let done = sqlx::query(
        "DELETE FROM files.attachment WHERE tenant_id = $1 AND id = $2 AND status = 'DELETING'",
    )
    .bind(id)
    .bind(attachment)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The parents of `STORED` rows checked longest ago (C12 step 1), at most `limit`.
///
/// # Errors
/// A database error.
pub async fn parents_to_check(
    tx: &mut TenantTx<'_>,
    limit: u32,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    let id = tenant(tx);
    let rows = sqlx::query(
        "SELECT a.collection, a.record FROM files.attachment a WHERE a.tenant_id = $1 AND a.status = 'STORED' \
         AND NOT EXISTS (SELECT 1 FROM files.public_media_intent i WHERE i.tenant_id=a.tenant_id AND i.attachment_id=a.id AND i.origin='guest' AND i.state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING')) \
         GROUP BY a.collection, a.record ORDER BY min(a.checked_at) NULLS FIRST, a.collection, a.record LIMIT $2",
    )
    .bind(id)
    .bind(i64::from(limit))
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("collection")?, r.try_get("record")?)))
        .collect()
}

/// Stamps a parent's `STORED` rows as checked now.
///
/// # Errors
/// A database error.
pub async fn touch_checked(
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: &str,
) -> Result<(), sqlx::Error> {
    let id = tenant(tx);
    sqlx::query(
        "UPDATE files.attachment SET checked_at = now() WHERE tenant_id = $1 AND collection = $2 AND record = $3 \
         AND status = 'STORED'",
    )
    .bind(id)
    .bind(collection)
    .bind(record)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// `PENDING` rows created before `ttl + 15 min` ago (C12 step 2) → `DELETING`, at most `limit`.
///
/// # Errors
/// A database error.
pub async fn expire_pending(
    tx: &mut TenantTx<'_>,
    upload_ttl_seconds: u32,
    limit: u32,
) -> Result<Vec<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let rows = sqlx::query(concat!(
        "UPDATE files.attachment SET status = 'DELETING', deleting_at = now(), delete_reason = 'expired' \
         WHERE tenant_id = $1 AND id IN (SELECT id FROM files.attachment WHERE tenant_id = $1 AND status = 'PENDING' \
         AND NOT EXISTS (SELECT 1 FROM files.public_media_intent i WHERE i.tenant_id = $1 AND i.attachment_id=files.attachment.id AND i.origin='guest' AND i.state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING')) \
         AND created_at + make_interval(secs => $2) + interval '15 minutes' < now() ORDER BY created_at LIMIT $3 \
         FOR UPDATE SKIP LOCKED) RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(f64::from(upload_ttl_seconds))
    .bind(i64::from(limit))
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row).collect()
}

/// `STORED` rows compared longest ago (C12 step 4), at most `limit`.
///
/// # Errors
/// A database error.
pub async fn to_compare(tx: &mut TenantTx<'_>, limit: u32) -> Result<Vec<Attachment>, sqlx::Error> {
    let id = tenant(tx);
    let rows = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM files.attachment WHERE tenant_id = $1 AND status = 'STORED' \
         ORDER BY compared_at NULLS FIRST, id LIMIT $2"
    ))
    .bind(id)
    .bind(i64::from(limit))
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row).collect()
}

/// Stamps a row as compared now.
///
/// # Errors
/// A database error.
pub async fn touch_compared(tx: &mut TenantTx<'_>, attachment: Uuid) -> Result<(), sqlx::Error> {
    let id = tenant(tx);
    sqlx::query("UPDATE files.attachment SET compared_at = now() WHERE tenant_id = $1 AND id = $2")
        .bind(id)
        .bind(attachment)
        .execute(tx.conn())
        .await?;
    Ok(())
}
