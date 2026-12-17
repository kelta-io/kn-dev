//! The audit export, `core.audit.export` (kn-dev spec p10/19 R36): builds the bundle `kn audit
//! verify` takes as parts in `audit_export_part`: `manifest.json` (part 1), `blocks-1.ndjson.gz`,
//! `events-<k>.ndjson.gz` and `README.txt`. The range is expanded to whole blocks; the manifest
//! names every public key of every signer in it and the anchor when the range starts at the
//! chain's first stored block. A part is a queue job's single transaction: all of the bundle or
//! none. **Security path.**

use std::io::Write as _;

use core_api::RecordsState;
use core_authz::RecordGate;
use flate2::Compression;
use flate2::write::GzEncoder;
use futures::future::BoxFuture;
use kn_audit::details::AuditExportErased;
use kn_audit::leaf::hex;
use kn_audit::verify::{Anchor, Manifest, PartEntry, STATEMENT};
use kn_audit::{AuditQueue, Target as AuditTarget};
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_outbox::PendingReceipt;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::{rows, verify};

/// The queue kind (R36).
pub const KIND: &str = "core.audit.export";
/// The bundle's format.
pub const FORMAT: &str = kn_audit::verify::FORMAT;
/// The error code of a bundle past `audit.export.max-bytes`.
pub const TOO_LARGE: &str = "EXPORT_TOO_LARGE";
/// The error code of any other failure.
pub const ERROR: &str = "EXPORT_ERROR";
/// Uncompressed bytes at which an events part closes (a compressed part stays under 8 MiB).
const PART_BYTES: usize = 24 * 1024 * 1024;
const ERASED: &str = "audit-export.erased";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The first and last block with a row in `from..to` and the rows of the blocks between (R36's
/// whole-block expansion): `(0, 0, 0)` when none.
pub async fn range(
    tx: &mut TenantTx<'_>,
    class: &str,
    from: Option<jiff::Timestamp>,
    to: Option<jiff::Timestamp>,
) -> Result<(i64, i64, i64), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (first, last): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(min(block_no), 0), COALESCE(max(block_no), 0) FROM audit_event \
         WHERE tenant_id = $1 AND retention_class = $2 AND block_no IS NOT NULL \
         AND ($3::text IS NULL OR occurred_at >= $3::text::timestamptz) \
         AND ($4::text IS NULL OR occurred_at < $4::text::timestamptz)",
    )
    .bind(tenant)
    .bind(class)
    .bind(from.map(|t| t.to_string()))
    .bind(to.map(|t| t.to_string()))
    .fetch_one(tx.conn())
    .await?;
    if first == 0 {
        return Ok((0, 0, 0));
    }
    let rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(leaf_count), 0)::bigint FROM audit_block \
         WHERE tenant_id = $1 AND class = $2 AND block_no BETWEEN $3 AND $4",
    )
    .bind(tenant)
    .bind(class)
    .bind(first)
    .bind(last)
    .fetch_one(tx.conn())
    .await?;
    Ok((first, last, rows))
}

/// [`range`] over the platform chain (R40): read in a labelled platform read.
pub async fn platform_range(
    db: &kn_db::Db,
    class: &str,
    from: Option<jiff::Timestamp>,
    to: Option<jiff::Timestamp>,
) -> Result<(i64, i64, i64), BoxError> {
    let mut tx = db.begin_platform_read("audit-export-platform").await?;
    let (first, last): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(min(block_no), 0), COALESCE(max(block_no), 0) FROM platform_audit_event \
         WHERE retention_class = $1 AND block_no IS NOT NULL \
         AND ($2::text IS NULL OR occurred_at >= $2::text::timestamptz) \
         AND ($3::text IS NULL OR occurred_at < $3::text::timestamptz)",
    )
    .bind(class)
    .bind(from.map(|t| t.to_string()))
    .bind(to.map(|t| t.to_string()))
    .fetch_one(tx.conn())
    .await?;
    if first == 0 {
        tx.rollback().await?;
        return Ok((0, 0, 0));
    }
    let rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(leaf_count), 0)::bigint FROM platform_audit_block \
         WHERE class = $1 AND block_no BETWEEN $2 AND $3",
    )
    .bind(class)
    .bind(first)
    .bind(last)
    .fetch_one(tx.conn())
    .await?;
    tx.rollback().await?;
    Ok((first, last, rows))
}

/// What the platform chain holds of a range, read in one platform read (R40).
struct PlatformRead {
    anchor: Option<(i64, Vec<u8>, i64)>,
    first_stored: i64,
    blocks: Vec<sqlx::postgres::PgRow>,
    events: std::collections::BTreeMap<i64, Vec<Value>>,
}

async fn platform_read(db: &kn_db::Db, class: &str, first: i64, last: i64) -> Result<PlatformRead, BoxError> {
    let mut tx = db.begin_platform_read("audit-export-platform").await?;
    let anchor = sqlx::query_as(
        "SELECT through_block_no, through_block_hash, deleted_rows FROM platform_audit_chain_anchor WHERE class = $1",
    )
    .bind(class)
    .fetch_optional(tx.conn())
    .await?;
    let first_stored: i64 =
        sqlx::query_scalar("SELECT COALESCE(min(block_no), 0) FROM platform_audit_block WHERE class = $1")
            .bind(class)
            .fetch_one(tx.conn())
            .await?;
    let blocks = if first == 0 {
        Vec::new()
    } else {
        sqlx::query(
            "SELECT block_no, prev_hash, leaf_count, root, \
             to_char(sealed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), signer_kid, block_hash, signature \
             FROM platform_audit_block WHERE class = $1 AND block_no >= $2 AND block_no <= $3 ORDER BY block_no",
        )
        .bind(class)
        .bind(first)
        .bind(last)
        .fetch_all(tx.conn())
        .await?
    };
    let mut events = std::collections::BTreeMap::new();
    for block in &blocks {
        let no: i64 = sqlx::Row::try_get(block, 0)?;
        let stored = sqlx::query(rows::PLATFORM_BLOCK_SQL)
            .bind(class)
            .bind(no)
            .fetch_all(tx.conn())
            .await?;
        events.insert(
            no,
            stored.iter().map(rows::platform_row).collect::<Result<Vec<_>, _>>()?,
        );
    }
    tx.rollback().await?;
    Ok(PlatformRead {
        anchor,
        first_stored,
        blocks,
        events,
    })
}

/// Erases export `id` in `tx` (R36): its parts deleted, the row `ERASED`, audited `reason` (the
/// requester's actor when there is one, else the system).
pub async fn erase_in(
    audit: &AuditQueue,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    reason: &str,
    by: Option<(&core_metadata::Actor, &str)>,
) -> Result<Vec<PendingReceipt>, BoxError> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("DELETE FROM audit_export_part WHERE tenant_id = $1 AND export_id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    sqlx::query("UPDATE audit_export SET status = 'ERASED', expires_at = NULL WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    let details = AuditExportErased {
        export_id: id,
        reason: reason.to_owned(),
    };
    let target = Some(AuditTarget::new("audit-exports", id.to_string(), None));
    let event = match by {
        Some((actor, correlation)) => core_metadata::audit::builder(ERASED, actor, Some(correlation), None)
            .target(target)
            .details(&details)
            .build()?,
        None => kn_audit::AuditEvent::builder(ERASED)
            .actor(kn_audit::Actor::system())
            .target(target)
            .details(&details)
            .build()?,
    };
    Ok(vec![
        core_metadata::audit::record(audit, &mut core_metadata::store::Tx::Tenant(tx), event).await?,
    ])
}

/// Erases every export past its keep days (R36), one transaction each; the number erased.
pub async fn expire(db: &kn_db::Db, tenant: &kn_db::TenantScope, audit: &AuditQueue) -> Result<u64, BoxError> {
    let mut tx = db
        .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/export-expiry"))
        .await?;
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM audit_export WHERE tenant_id = $1 AND status IN ('COMPLETE', 'FAILED') AND expires_at < now() LIMIT 100",
    )
    .bind(tenant.id().as_uuid())
    .fetch_all(tx.conn())
    .await?;
    let mut pending = Vec::new();
    for id in &due {
        pending.extend(erase_in(audit, &mut tx, *id, "expired", None).await?);
    }
    audit.outbox().commit(tx, pending).await?;
    Ok(due.len() as u64)
}

fn gzip(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()
}

/// One part's insert.
struct Writer<'a, 'tx> {
    tx: &'a mut TenantTx<'tx>,
    export: Uuid,
    next: i32,
    total: u64,
    budget: u64,
}

impl Writer<'_, '_> {
    async fn push(
        &mut self,
        name: &str,
        media_type: &str,
        bytes: Vec<u8>,
        rows: u64,
    ) -> Result<(i32, String), BoxError> {
        self.total += bytes.len() as u64;
        if self.total > self.budget {
            return Err(TOO_LARGE.into());
        }
        let n = self.next;
        self.next += 1;
        let digest = hex(&Sha256::digest(&bytes));
        sqlx::query(
            "INSERT INTO audit_export_part (id, tenant_id, export_id, n, name, media_type, bytes, sha256, rows) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::now_v7())
        .bind(self.tx.tenant().as_uuid())
        .bind(self.export)
        .bind(n)
        .bind(name)
        .bind(media_type)
        .bind(&bytes)
        .bind(&digest)
        .bind(i64::try_from(rows).unwrap_or(i64::MAX))
        .execute(self.tx.conn())
        .await?;
        Ok((n, digest))
    }
}

/// Writes export `id`'s parts in `tx` (R36): the whole bundle of `class` over `from..to`, bounded
/// by `max_bytes` for the tenant's held parts (`Err(TOO_LARGE)` past it). The blocks and rows
/// written.
#[allow(clippy::too_many_arguments)]
pub async fn write_bundle(
    db: &kn_db::Db,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    class: &str,
    from: Option<jiff::Timestamp>,
    to: Option<jiff::Timestamp>,
    max_bytes: u64,
    platform: bool,
) -> Result<(u64, u64), BoxError> {
    let tenant = tx.tenant().as_uuid();
    let (first, last, _) = if platform {
        platform_range(db, class, from, to).await?
    } else {
        range(tx, class, from, to).await?
    };
    let (read, mut events) = match platform {
        true => {
            let read = platform_read(db, class, first, last).await?;
            let events = read.events;
            (Some((read.anchor, read.first_stored, read.blocks)), Some(events))
        }
        false => (None, None),
    };
    let held: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(octet_length(bytes)), 0)::bigint FROM audit_export_part WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(tx.conn())
    .await?;
    let (anchor, first_stored, block_rows) = match read {
        Some(read) => read,
        None => {
            let anchor: Option<(i64, Vec<u8>, i64)> = sqlx::query_as(
                "SELECT through_block_no, through_block_hash, deleted_rows FROM audit_chain_anchor \
                 WHERE tenant_id = $1 AND class = $2",
            )
            .bind(tenant)
            .bind(class)
            .fetch_optional(tx.conn())
            .await?;
            let first_stored: i64 = sqlx::query_scalar(
                "SELECT COALESCE(min(block_no), 0) FROM audit_block WHERE tenant_id = $1 AND class = $2",
            )
            .bind(tenant)
            .bind(class)
            .fetch_one(tx.conn())
            .await?;
            let block_rows = if first == 0 {
                Vec::new()
            } else {
                sqlx::query(verify::BLOCKS)
                    .bind(tenant)
                    .bind(class)
                    .bind(first)
                    .bind(last)
                    .fetch_all(tx.conn())
                    .await?
            };
            (anchor, first_stored, block_rows)
        }
    };
    let blocks = block_rows
        .iter()
        .map(|r| verify::block_of(r, class))
        .collect::<Result<Vec<_>, _>>()?;
    let signers: std::collections::BTreeSet<&str> = blocks.iter().map(|b| b.signer_kid.as_str()).collect();
    let keys: Vec<_> = verify::key_entries(db)
        .await?
        .into_iter()
        .filter(|k| signers.contains(k.kid.as_str()))
        .collect();
    let mut writer = Writer {
        tx,
        export: id,
        next: 2,
        total: u64::try_from(held).unwrap_or(0),
        budget: max_bytes,
    };
    // The manifest is part 1 and written last, once the digests are known: reserve its number.
    let mut entries = Vec::new();
    let mut block_lines = Vec::new();
    for block in &blocks {
        block_lines.extend(serde_json::to_vec(block)?);
        block_lines.push(b'\n');
    }
    if !blocks.is_empty() {
        let (n, sha256) = writer
            .push(
                "blocks-1.ndjson.gz",
                "application/gzip",
                gzip(&block_lines)?,
                blocks.len() as u64,
            )
            .await?;
        entries.push(PartEntry {
            n: u32::try_from(n).unwrap_or(0),
            name: "blocks-1.ndjson.gz".to_owned(),
            media_type: "application/gzip".to_owned(),
            sha256,
            rows: blocks.len() as u64,
        });
    }
    let (mut buffer, mut in_part, mut part_no, mut row_count) = (Vec::new(), 0_u64, 1_u32, 0_u64);
    for block in &blocks {
        let no = i64::try_from(block.block_no).unwrap_or(i64::MAX);
        let lines: Vec<Value> = match &mut events {
            Some(events) => events.remove(&no).unwrap_or_default(),
            None => {
                let stored = sqlx::query(rows::TENANT_BLOCK_SQL)
                    .bind(tenant)
                    .bind(class)
                    .bind(no)
                    .fetch_all(writer.tx.conn())
                    .await?;
                stored
                    .iter()
                    .map(|r| rows::tenant_row(r, tenant))
                    .collect::<Result<Vec<_>, _>>()?
            }
        };
        for line in &lines {
            buffer.extend(serde_json::to_vec(line)?);
            buffer.push(b'\n');
            in_part += 1;
            row_count += 1;
        }
        if buffer.len() >= PART_BYTES {
            let name = format!("events-{part_no}.ndjson.gz");
            let (n, sha256) = writer.push(&name, "application/gzip", gzip(&buffer)?, in_part).await?;
            entries.push(PartEntry {
                n: u32::try_from(n).unwrap_or(0),
                name,
                media_type: "application/gzip".to_owned(),
                sha256,
                rows: in_part,
            });
            (buffer, in_part, part_no) = (Vec::new(), 0, part_no + 1);
        }
    }
    if !buffer.is_empty() {
        let name = format!("events-{part_no}.ndjson.gz");
        let (n, sha256) = writer.push(&name, "application/gzip", gzip(&buffer)?, in_part).await?;
        entries.push(PartEntry {
            n: u32::try_from(n).unwrap_or(0),
            name,
            media_type: "application/gzip".to_owned(),
            sha256,
            rows: in_part,
        });
    }
    let use_anchor = anchor.filter(|(through, _, _)| first != 0 && *through + 1 == first && first == first_stored);
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        tenant_id: if platform { Uuid::nil() } else { tenant },
        class: class.to_owned(),
        from_block: u64::try_from(first.max(1)).unwrap_or(1),
        to_block: u64::try_from(last).unwrap_or(0),
        block_count: blocks.len() as u64,
        row_count,
        anchor: use_anchor.map(|(no, hash, deleted)| Anchor {
            through_block_no: u64::try_from(no).unwrap_or(0),
            through_block_hash: hex(&hash),
            deleted_rows: u64::try_from(deleted).unwrap_or(0),
        }),
        keys,
        parts: entries,
        statement: STATEMENT.to_owned(),
    };
    // Part 1: the manifest, inserted at its reserved number.
    writer.next = 1;
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    writer
        .push("manifest.json", "application/json", manifest_bytes, 1)
        .await?;
    writer.next = 2 + i32::try_from(manifest.parts.len()).unwrap_or(0);
    let readme = format!(
        "A Kelta Next audit export ({FORMAT}).\n\nVerify it with no network and no database:\n\n    kn audit verify <this directory>\n\nExit 0: verified. Exit 1: the first failure is named. Exit 78: unreadable.\n\n{STATEMENT}\n"
    );
    writer
        .push("README.txt", "text/plain; charset=utf-8", readme.into_bytes(), 1)
        .await?;
    Ok((blocks.len() as u64, row_count))
}

/// The export job.
#[derive(Clone)]
pub struct Export {
    records: RecordsState<RecordGate>,
}

impl std::fmt::Debug for Export {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Export").finish_non_exhaustive()
    }
}

fn id_of(job: &Job) -> Option<Uuid> {
    job.payload
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

type Pending = (String, Option<String>, Option<String>, Option<String>, String);

impl Export {
    /// The handler over `records`.
    pub fn new(records: RecordsState<RecordGate>) -> Self {
        Self { records }
    }

    async fn build(&self, job: &Job, id: Uuid) -> Result<(), BoxError> {
        let db = self.records.db();
        let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
        let tenant = tx.tenant().as_uuid();
        let row: Option<Pending> = sqlx::query_as(
            "SELECT status, class, \
             to_char(range_from AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
             to_char(range_to AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), scope FROM audit_export \
             WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
        let Some((status, class, from, to, scope)) = row else {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        };
        if status != "PENDING" {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        }
        let class = class.unwrap_or_else(|| "default".to_owned());
        let parse =
            |s: Option<String>| -> Option<jiff::Timestamp> { s.and_then(|s| s.parse::<jiff::Timestamp>().ok()) };
        let view = self
            .records
            .settings()
            .tenant(tx.tenant())
            .await
            .unwrap_or_else(|_| self.records.settings().platform().clone());
        let max_bytes = view.u64_or("audit.export.max-bytes", 2_147_483_648);
        let (block_count, row_count) = write_bundle(
            db,
            &mut tx,
            id,
            &class,
            parse(from),
            parse(to),
            max_bytes,
            scope == "platform",
        )
        .await?;
        sqlx::query(
            "UPDATE audit_export SET status = 'COMPLETE', block_count = $3, row_count = $4, completed_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant)
        .bind(id)
        .bind(i64::try_from(block_count).unwrap_or(0))
        .bind(i64::try_from(row_count).unwrap_or(0))
        .execute(tx.conn())
        .await?;
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, Vec::new())
            .await?;
        Ok(())
    }

    async fn fail(&self, job: &Job, id: Uuid, code: &str) -> Result<(), BoxError> {
        let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        sqlx::query("DELETE FROM audit_export_part WHERE tenant_id = $1 AND export_id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .execute(tx.conn())
            .await?;
        sqlx::query(
            "UPDATE audit_export SET status = 'FAILED', error_code = $3, completed_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(code)
        .execute(tx.conn())
        .await?;
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, Vec::new())
            .await?;
        Ok(())
    }
}

impl Handler for Export {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let Some(id) = id_of(job) else {
                return match self.records.db().begin_tenant(&job.tenant, job.binding()).await {
                    Ok(mut tx) => match job.complete(&mut tx).await {
                        Ok(()) => tx
                            .commit()
                            .await
                            .map_or(Outcome::Retry("INTERNAL_ERROR".into()), |()| Outcome::Done),
                        Err(_) => Outcome::Retry("INTERNAL_ERROR".into()),
                    },
                    Err(_) => Outcome::Retry("INTERNAL_ERROR".into()),
                };
            };
            match self.build(job, id).await {
                Ok(()) => Outcome::Done,
                Err(error) if error.to_string() == TOO_LARGE => match self.fail(job, id, TOO_LARGE).await {
                    Ok(()) => Outcome::Done,
                    Err(_) => Outcome::Retry("INTERNAL_ERROR".into()),
                },
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "audit export: a build failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        _why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            if let Some(id) = id_of(job) {
                let _ = sqlx::query(
                    "UPDATE audit_export SET status = 'FAILED', error_code = $3, completed_at = now() \
                     WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING'",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .bind(ERROR)
                .execute(tx.conn())
                .await;
            }
            Ok(())
        })
    }
}
