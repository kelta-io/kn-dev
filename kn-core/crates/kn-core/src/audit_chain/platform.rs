//! The platform audit chain (kn-dev spec p10/19 R40): `platform_audit_event` takes the leaf, the
//! blocks, the anchor and the verifier of the tenant chains, one chain per retention class, signed
//! with the same signing keys. The seal runs in a labelled `PlatformTx` under the chain's advisory
//! lock, from every `core.audit.seal` run (the job engine has no platform-only schedule): the lock
//! makes the runs after the first find nothing due. **Security path.**

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use core_protection::FieldKeys;
use jiff::Timestamp;
use kn_audit::block::Header;
use kn_audit::leaf::hex;
use kn_audit::merkle;
use kn_audit::verify::{Anchor, FORMAT, Manifest, STATEMENT, Verdict, Walker};
use kn_db::Db;
use kn_settings::Settings;
use sqlx::Row as _;
use uuid::Uuid;

use super::keys::{self, ActiveKey, KeyError};
use super::seal::{MAX_BLOCK_ROWS_KEY, SEAL_SECONDS_KEY, SealError, Sealed};
use super::{rows, verify};

const LABEL: &str = "audit-seal-platform";
const LOCK: &str = "SELECT pg_advisory_xact_lock(hashtextextended('audit-chain:platform:' || $1, 0))";
const CLASSES: &str = "SELECT DISTINCT retention_class FROM platform_audit_event WHERE block_no IS NULL";
const UNSEALED: &str = "SELECT id, leaf, created_at <= now() - make_interval(secs => $2) AS old \
     FROM platform_audit_event WHERE retention_class = $1 AND block_no IS NULL \
     ORDER BY created_at, id LIMIT $3";
const LAST: &str = "SELECT block_no, block_hash FROM platform_audit_block WHERE class = $1 \
     ORDER BY block_no DESC LIMIT 1";
const ANCHOR: &str = "SELECT through_block_no, through_block_hash FROM platform_audit_chain_anchor WHERE class = $1";
const INSERT_BLOCK: &str = "INSERT INTO platform_audit_block (id, class, block_no, prev_hash, leaf_count, root, sealed_at, \
     signer_kid, block_hash, signature) VALUES ($10, $1, $2, $3, $4, $5, \
     timestamptz 'epoch' + $6::bigint * interval '1 microsecond', $7, $8, $9)";
const SEAL_ROWS: &str = "UPDATE platform_audit_event e SET block_no = $2, block_pos = u.pos \
     FROM unnest($3::uuid[], $4::int[]) AS u(id, pos) \
     WHERE e.retention_class = $1 AND e.id = u.id AND e.block_no IS NULL";

fn db_err(e: impl std::fmt::Display) -> SealError {
    SealError::Db(e.to_string())
}

/// Seals what is due in the platform chains (R26 on `platform_audit_event`).
pub async fn seal(db: &Db, settings: &Settings, field_keys: &FieldKeys) -> Result<Sealed, SealError> {
    let view = settings.platform();
    let max_rows = view.u64_or(MAX_BLOCK_ROWS_KEY, 10_000).clamp(100, 100_000);
    let seal_seconds = view.u64_or(SEAL_SECONDS_KEY, 60).clamp(10, 3_600);
    let max_blocks = view.u64_or(super::seal::MAX_BLOCKS_KEY, 10).max(1);
    let classes: Vec<String> = {
        let mut tx = db.begin_platform(LABEL).await.map_err(db_err)?;
        let found = sqlx::query_scalar(CLASSES).fetch_all(tx.conn()).await.map_err(db_err)?;
        tx.rollback().await.map_err(db_err)?;
        found
    };
    let mut sealed = Sealed::default();
    if classes.is_empty() {
        return Ok(sealed);
    }
    let key = keys::active(db, field_keys).await?;
    for class in classes {
        for _ in 0..max_blocks {
            match seal_block(db, &class, &key, max_rows, seal_seconds).await? {
                Some(rows) => {
                    sealed.blocks += 1;
                    sealed.rows += rows;
                }
                None => break,
            }
        }
    }
    Ok(sealed)
}

async fn seal_block(
    db: &Db,
    class: &str,
    key: &ActiveKey,
    max_rows: u64,
    seal_seconds: u64,
) -> Result<Option<u64>, SealError> {
    let mut tx = db.begin_platform(LABEL).await.map_err(db_err)?;
    sqlx::query(LOCK).bind(class).execute(tx.conn()).await.map_err(db_err)?;
    let rows: Vec<(Uuid, Vec<u8>, bool)> = sqlx::query_as(UNSEALED)
        .bind(class)
        .bind(seal_seconds as f64)
        .bind(i64::try_from(max_rows).unwrap_or(i64::MAX))
        .fetch_all(tx.conn())
        .await
        .map_err(db_err)?;
    let due = rows.first().is_some_and(|(_, _, old)| *old) || rows.len() as u64 >= max_rows;
    if rows.is_empty() || !due {
        tx.rollback().await.map_err(db_err)?;
        return Ok(None);
    }
    let last: Option<(i64, Vec<u8>)> = sqlx::query_as(LAST)
        .bind(class)
        .fetch_optional(tx.conn())
        .await
        .map_err(db_err)?;
    let (previous_no, prev_hash) = match last {
        Some(last) => last,
        None => sqlx::query_as(ANCHOR)
            .bind(class)
            .fetch_optional(tx.conn())
            .await
            .map_err(db_err)?
            .unwrap_or((0, vec![0; 32])),
    };
    let prev_hash: [u8; 32] = prev_hash
        .try_into()
        .map_err(|_| db_err("a stored hash is not 32 bytes"))?;
    let leaves = rows
        .iter()
        .map(|(_, leaf, _)| <[u8; 32]>::try_from(leaf.as_slice()).map_err(|_| db_err("a leaf is not 32 bytes")))
        .collect::<Result<Vec<_>, _>>()?;
    let root = merkle::root(&leaves);
    let block_no = u64::try_from(previous_no + 1).map_err(|_| db_err("block number"))?;
    let sealed_at = Timestamp::now();
    let header = Header {
        tenant_id: Uuid::nil(),
        class,
        block_no,
        prev_hash,
        root,
        leaf_count: leaves.len() as u64,
        sealed_at_micros: sealed_at.as_microsecond(),
        signer_kid: &key.kid,
    };
    let block_hash = header.hash();
    let signature = key
        .key
        .sign_bytes(&block_hash)
        .map_err(|_| KeyError::Open(key.kid.clone()))?;
    sqlx::query(INSERT_BLOCK)
        .bind(class)
        .bind(previous_no + 1)
        .bind(prev_hash.as_slice())
        .bind(i32::try_from(leaves.len()).unwrap_or(i32::MAX))
        .bind(root.as_slice())
        .bind(sealed_at.as_microsecond())
        .bind(&key.kid)
        .bind(block_hash.as_slice())
        .bind(signature.as_slice())
        .bind(Uuid::now_v7())
        .execute(tx.conn())
        .await
        .map_err(db_err)?;
    let ids: Vec<Uuid> = rows.iter().map(|(id, _, _)| *id).collect();
    let positions: Vec<i32> = (0..i32::try_from(ids.len()).unwrap_or(i32::MAX)).collect();
    sqlx::query(SEAL_ROWS)
        .bind(class)
        .bind(previous_no + 1)
        .bind(&ids)
        .bind(&positions)
        .execute(tx.conn())
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Some(leaves.len() as u64))
}

const BLOCKS: &str = "SELECT block_no, prev_hash, leaf_count, root, \
     to_char(sealed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), signer_kid, block_hash, signature \
     FROM platform_audit_block WHERE class = $1 AND block_no >= $2 AND block_no <= $3 ORDER BY block_no";
const PLATFORM_ANCHOR: &str = "SELECT through_block_no, through_block_hash, deleted_rows \
     FROM platform_audit_chain_anchor WHERE class = $1";
const BOUNDS: &str =
    "SELECT COALESCE(min(block_no), 0), COALESCE(max(block_no), 0) FROM platform_audit_block WHERE class = $1";

/// Verifies `request`'s range of the platform chain (R40, R35): the same walk as a tenant chain.
pub async fn verify(db: &Db, request: &verify::Request) -> Result<Verdict, verify::VerifyError> {
    let err = |e: &dyn std::fmt::Display| verify::VerifyError(e.to_string());
    let key_entries = verify::key_entries(db).await?;
    let mut tx = db.begin_platform("audit-verify-platform").await.map_err(|e| err(&e))?;
    let (first, last): (i64, i64) = sqlx::query_as(BOUNDS)
        .bind(&request.class)
        .fetch_one(tx.conn())
        .await
        .map_err(|e| err(&e))?;
    let anchor: Option<(i64, Vec<u8>, i64)> = sqlx::query_as(PLATFORM_ANCHOR)
        .bind(&request.class)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| err(&e))?;
    let from = request
        .from_block
        .map_or(first, |n| i64::try_from(n).unwrap_or(i64::MAX).max(first));
    let to = request
        .to_block
        .map_or(last, |n| i64::try_from(n).unwrap_or(i64::MAX).min(last));
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        tenant_id: Uuid::nil(),
        class: request.class.clone(),
        from_block: u64::try_from(from.max(1)).unwrap_or(1),
        to_block: u64::try_from(to).unwrap_or(0),
        block_count: 0,
        row_count: 0,
        anchor: anchor
            .filter(|(no, _, _)| *no + 1 == from)
            .map(|(no, hash, deleted)| Anchor {
                through_block_no: u64::try_from(no).unwrap_or(0),
                through_block_hash: hex(&hash),
                deleted_rows: u64::try_from(deleted).unwrap_or(0),
            }),
        keys: key_entries,
        parts: Vec::new(),
        statement: STATEMENT.to_owned(),
    };
    let mut walker = Walker::new(&manifest);
    if let Some(rows) = request.sample_rows {
        walker = walker.sample_rows(rows);
    }
    let blocks = sqlx::query(BLOCKS)
        .bind(&request.class)
        .bind(from)
        .bind(to)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| err(&e))?;
    for block_row in &blocks {
        let block = kn_audit::verify::BlockRecord {
            class: request.class.clone(),
            block_no: u64::try_from(block_row.try_get::<i64, _>(0).map_err(|e| err(&e))?).unwrap_or(0),
            prev_hash: hex(&block_row.try_get::<Vec<u8>, _>(1).map_err(|e| err(&e))?),
            leaf_count: u64::try_from(block_row.try_get::<i32, _>(2).map_err(|e| err(&e))?).unwrap_or(0),
            root: hex(&block_row.try_get::<Vec<u8>, _>(3).map_err(|e| err(&e))?),
            sealed_at: block_row.try_get::<String, _>(4).map_err(|e| err(&e))?,
            signer_kid: block_row.try_get::<String, _>(5).map_err(|e| err(&e))?,
            block_hash: hex(&block_row.try_get::<Vec<u8>, _>(6).map_err(|e| err(&e))?),
            signature: URL_SAFE_NO_PAD.encode(block_row.try_get::<Vec<u8>, _>(7).map_err(|e| err(&e))?),
        };
        let stored = sqlx::query(rows::PLATFORM_BLOCK_SQL)
            .bind(&request.class)
            .bind(i64::try_from(block.block_no).unwrap_or(i64::MAX))
            .fetch_all(tx.conn())
            .await
            .map_err(|e| err(&e))?;
        let values = stored
            .iter()
            .map(rows::platform_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err(&e))?;
        if let Err(failure) = walker.block(&block, &values) {
            tx.rollback().await.map_err(|e| err(&e))?;
            return Ok(walker.verdict(Some(failure)));
        }
    }
    tx.rollback().await.map_err(|e| err(&e))?;
    Ok(walker.verdict(None))
}
