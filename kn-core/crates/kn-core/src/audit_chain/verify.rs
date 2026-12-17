//! The online verifier (kn-dev spec p10/19 R34, R35): walks a tenant chain block by block through
//! `kn_audit::verify::Walker`, the same code `kn audit verify` runs over an export, reading in its
//! own bounded batches and never writing audit data. A failure is a verdict and a metric, never a
//! request failure (R33). **Security path.**

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kn_audit::leaf::hex;
use kn_audit::verify::{Anchor, BlockRecord, FORMAT, KeyEntry, Manifest, STATEMENT, Verdict, Walker};
use kn_db::{Db, TenantScope};
use sqlx::Row as _;
use uuid::Uuid;

use super::{keys, rows};

pub(super) const BLOCKS: &str = "SELECT block_no, prev_hash, leaf_count, root, \
     to_char(sealed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), signer_kid, block_hash, signature \
     FROM audit_block WHERE tenant_id = $1 AND class = $2 AND block_no >= $3 AND block_no <= $4 ORDER BY block_no";
const ANCHOR: &str = "SELECT through_block_no, through_block_hash, deleted_rows FROM audit_chain_anchor \
     WHERE tenant_id = $1 AND class = $2";
const BOUNDS: &str = "SELECT COALESCE(min(block_no), 0), COALESCE(max(block_no), 0) FROM audit_block \
     WHERE tenant_id = $1 AND class = $2";

/// What a verification asks.
#[derive(Clone, Debug)]
pub struct Request {
    /// The chain's class.
    pub class: String,
    /// The first block (default: the chain's first).
    pub from_block: Option<u64>,
    /// The last block (default: the chain's last).
    pub to_block: Option<u64>,
    /// The most rows whose leaves are recomputed over the whole run (R34 `sampleRows`); `None` is all.
    pub sample_rows: Option<u64>,
}

/// Why a verification could not run (not a failed verdict).
#[derive(Debug, thiserror::Error)]
#[error("verify: {0}")]
pub struct VerifyError(pub String);

fn err(e: impl std::fmt::Display) -> VerifyError {
    VerifyError(e.to_string())
}

/// The public keys as the manifest carries them.
pub async fn key_entries(db: &Db) -> Result<Vec<KeyEntry>, VerifyError> {
    Ok(keys::public_keys(db)
        .await
        .map_err(err)?
        .into_iter()
        .map(|k| KeyEntry {
            kid: k.kid,
            public_jwk: k.public_jwk,
            state: k.state,
            created_at: k.created_at.to_string(),
            retired_at: k.retired_at.map(|t| t.to_string()),
        })
        .collect())
}

pub(super) fn block_of(row: &sqlx::postgres::PgRow, class: &str) -> Result<BlockRecord, sqlx::Error> {
    Ok(BlockRecord {
        class: class.to_owned(),
        block_no: u64::try_from(row.try_get::<i64, _>(0)?).unwrap_or(0),
        prev_hash: hex(&row.try_get::<Vec<u8>, _>(1)?),
        leaf_count: u64::try_from(row.try_get::<i32, _>(2)?).unwrap_or(0),
        root: hex(&row.try_get::<Vec<u8>, _>(3)?),
        sealed_at: row.try_get::<String, _>(4)?,
        signer_kid: row.try_get::<String, _>(5)?,
        block_hash: hex(&row.try_get::<Vec<u8>, _>(6)?),
        signature: URL_SAFE_NO_PAD.encode(row.try_get::<Vec<u8>, _>(7)?),
    })
}

/// Verifies `request`'s range of `tenant`'s chain.
pub async fn verify_tenant(db: &Db, tenant: &TenantScope, request: &Request) -> Result<Verdict, VerifyError> {
    let tenant_id: Uuid = tenant.id().as_uuid();
    let key_entries = key_entries(db).await?;
    let mut tx = db
        .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/verify"))
        .await
        .map_err(err)?;
    let (first, last): (i64, i64) = sqlx::query_as(BOUNDS)
        .bind(tenant_id)
        .bind(&request.class)
        .fetch_one(tx.conn())
        .await
        .map_err(err)?;
    let anchor: Option<(i64, Vec<u8>, i64)> = sqlx::query_as(ANCHOR)
        .bind(tenant_id)
        .bind(&request.class)
        .fetch_optional(tx.conn())
        .await
        .map_err(err)?;
    let from = request
        .from_block
        .map_or(first, |n| i64::try_from(n).unwrap_or(i64::MAX).max(first));
    let to = request
        .to_block
        .map_or(last, |n| i64::try_from(n).unwrap_or(i64::MAX).min(last));
    // The anchor is the start only when the range starts at the chain's first stored block.
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        tenant_id,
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
        .bind(tenant_id)
        .bind(&request.class)
        .bind(from)
        .bind(to)
        .fetch_all(tx.conn())
        .await
        .map_err(err)?;
    for block_row in &blocks {
        let block = block_of(block_row, &request.class).map_err(err)?;
        let stored = sqlx::query(rows::TENANT_BLOCK_SQL)
            .bind(tenant_id)
            .bind(&request.class)
            .bind(i64::try_from(block.block_no).unwrap_or(i64::MAX))
            .fetch_all(tx.conn())
            .await
            .map_err(err)?;
        let values = stored
            .iter()
            .map(|r| rows::tenant_row(r, tenant_id))
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        if let Err(failure) = walker.block(&block, &values) {
            tx.rollback().await.map_err(err)?;
            return Ok(walker.verdict(Some(failure)));
        }
    }
    tx.rollback().await.map_err(err)?;
    Ok(walker.verdict(None))
}
