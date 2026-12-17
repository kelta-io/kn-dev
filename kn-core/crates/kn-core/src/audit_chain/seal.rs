//! The sealer, `core.audit.seal` (kn-dev spec p10/19 R26): groups a chain's unsealed rows into a
//! signed Merkle block. Per class it takes the tenant's `audit-chain:<class>` advisory lock, and in
//! one `TenantTx` selects the unsealed rows in `(created_at, id)` order, writes the block, sets
//! `block_no` and `block_pos` on its rows and enqueues `audit.block-sealed` through the outbox: a
//! crash leaves unsealed rows and no half block. An idle tenant seals nothing. **Security path.**

use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_protection::FieldKeys;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_audit::block::Header;
use kn_audit::leaf::hex;
use kn_audit::merkle;
use kn_db::{Db, TenantScope};
use kn_outbox::{OutboxMessage, PartitionKey, Subject};
use kn_settings::Settings;
use serde_json::json;
use uuid::Uuid;

use super::keys::{self, ActiveKey, KeyError};

/// The job type's key.
pub const TYPE: &str = "core.audit.seal";
/// The event type a sealed block announces (R31).
pub const BLOCK_SEALED: &str = "audit.block-sealed";
/// `audit.chain.max-block-rows`.
pub const MAX_BLOCK_ROWS_KEY: &str = "audit.chain.max-block-rows";
/// `audit.chain.seal-seconds`.
pub const SEAL_SECONDS_KEY: &str = "audit.chain.seal-seconds";
/// `audit.chain.max-blocks-per-run`.
pub const MAX_BLOCKS_KEY: &str = "audit.chain.max-blocks-per-run";

const LOCK: &str = "SELECT pg_advisory_xact_lock(hashtextextended('audit-chain:' || $1::text || ':' || $2, 0))";
const CLASSES: &str = "SELECT DISTINCT retention_class FROM audit_event WHERE tenant_id = $1 AND block_no IS NULL";
const UNSEALED: &str = "SELECT id, leaf, created_at <= now() - make_interval(secs => $3) AS old \
     FROM audit_event WHERE tenant_id = $1 AND retention_class = $2 AND block_no IS NULL \
     ORDER BY created_at, id LIMIT $4";
const LAST: &str = "SELECT block_no, block_hash FROM audit_block WHERE tenant_id = $1 AND class = $2 \
     ORDER BY block_no DESC LIMIT 1";
const ANCHOR: &str = "SELECT through_block_no, through_block_hash FROM audit_chain_anchor \
     WHERE tenant_id = $1 AND class = $2";
const INSERT_BLOCK: &str = "INSERT INTO audit_block (id, tenant_id, class, block_no, prev_hash, leaf_count, root, sealed_at, \
     signer_kid, block_hash, signature) VALUES ($11, $1, $2, $3, $4, $5, $6, \
     timestamptz 'epoch' + $7::bigint * interval '1 microsecond', $8, $9, $10)";
const SEAL_ROWS: &str = "UPDATE audit_event e SET block_no = $3, block_pos = u.pos \
     FROM unnest($4::uuid[], $5::int[]) AS u(id, pos) \
     WHERE e.tenant_id = $1 AND e.id = u.id AND e.retention_class = $2 AND e.block_no IS NULL";

/// Why a seal failed.
#[derive(Debug, thiserror::Error)]
pub enum SealError {
    /// The signing key is missing or does not open (R27): sealing stops, never another key.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// The database failed.
    #[error("seal: {0}")]
    Db(String),
}

/// What a run sealed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sealed {
    /// Blocks written.
    pub blocks: u64,
    /// Rows put in them.
    pub rows: u64,
}

/// The sealer.
#[derive(Clone)]
pub struct Sealer {
    db: Db,
    settings: Settings,
    keys: Arc<FieldKeys>,
    queue: kn_audit::AuditQueue,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sealer").finish_non_exhaustive()
    }
}

fn db_err(e: impl std::fmt::Display) -> SealError {
    SealError::Db(e.to_string())
}

impl Sealer {
    /// A sealer over `db`, signing with the ring sealed under `keys`.
    pub fn new(db: Db, settings: Settings, keys: Arc<FieldKeys>, queue: kn_audit::AuditQueue) -> Arc<Self> {
        Arc::new(Self {
            db,
            settings,
            keys,
            queue,
        })
    }

    /// Closes the tenant's record-read touch windows past their deadline (R12): one `closed` event
    /// each, in the tenant's own transaction.
    pub async fn close_touch_windows(&self, tenant: &TenantScope) -> Result<usize, SealError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/seal"))
            .await
            .map_err(db_err)?;
        let pending = core_metadata::touch::close_due(&self.queue, &mut tx, 500)
            .await
            .map_err(db_err)?;
        let closed = pending.len();
        if closed == 0 {
            tx.rollback().await.map_err(db_err)?;
        } else {
            self.queue.outbox().commit(tx, pending).await.map_err(db_err)?;
        }
        Ok(closed)
    }

    /// Seals what is due in `tenant`'s chains.
    pub async fn seal_tenant(&self, tenant: &TenantScope) -> Result<Sealed, SealError> {
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform().clone());
        let max_rows = view.u64_or(MAX_BLOCK_ROWS_KEY, 10_000).clamp(100, 100_000);
        let seal_seconds = view.u64_or(SEAL_SECONDS_KEY, 60).clamp(10, 3_600);
        let max_blocks = view.u64_or(MAX_BLOCKS_KEY, 10).max(1);
        let classes: Vec<String> = {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/seal"))
                .await
                .map_err(db_err)?;
            let classes = sqlx::query_scalar(CLASSES)
                .bind(tenant.id().as_uuid())
                .fetch_all(tx.conn())
                .await
                .map_err(db_err)?;
            tx.rollback().await.map_err(db_err)?;
            classes
        };
        let mut sealed = Sealed::default();
        if classes.is_empty() {
            return Ok(sealed);
        }
        let key = keys::active(&self.db, &self.keys).await.inspect_err(|e| {
            super::metrics::seal_failed(if matches!(e, KeyError::Open(_)) { "key" } else { "db" });
        })?;
        for class in classes {
            for _ in 0..max_blocks {
                let started = std::time::Instant::now();
                match self.seal_block(tenant, &class, &key, max_rows, seal_seconds).await? {
                    Some(rows) => {
                        super::metrics::block_sealed(&class, started.elapsed().as_secs_f64());
                        sealed.blocks += 1;
                        sealed.rows += rows;
                    }
                    None => break,
                }
            }
        }
        Ok(sealed)
    }

    /// One block of `class`, or `None` when nothing is due.
    async fn seal_block(
        &self,
        tenant: &TenantScope,
        class: &str,
        key: &ActiveKey,
        max_rows: u64,
        seal_seconds: u64,
    ) -> Result<Option<u64>, SealError> {
        let tenant_id = tenant.id().as_uuid();
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:audit_chain/seal"))
            .await
            .map_err(db_err)?;
        sqlx::query(LOCK)
            .bind(tenant_id)
            .bind(class)
            .execute(tx.conn())
            .await
            .map_err(db_err)?;
        let rows: Vec<(Uuid, Vec<u8>, bool)> = sqlx::query_as(UNSEALED)
            .bind(tenant_id)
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
            .bind(tenant_id)
            .bind(class)
            .fetch_optional(tx.conn())
            .await
            .map_err(db_err)?;
        let (previous_no, prev_hash) = match last {
            Some(last) => last,
            None => sqlx::query_as(ANCHOR)
                .bind(tenant_id)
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
            tenant_id,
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
            .bind(tenant_id)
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
            .bind(tenant_id)
            .bind(class)
            .bind(previous_no + 1)
            .bind(&ids)
            .bind(&positions)
            .execute(tx.conn())
            .await
            .map_err(db_err)?;
        let payload = json!({
            "class": class, "blockNo": block_no, "blockHash": hex(&block_hash), "root": hex(&root),
            "leafCount": leaves.len(), "sealedAt": sealed_at.to_string(), "signerKid": key.kid,
        });
        let subject = Subject::new(crate::streams::event_subject(tenant_id, BLOCK_SEALED)).map_err(db_err)?;
        let partition = PartitionKey::new([tenant_id.as_bytes().as_slice(), class.as_bytes()]);
        let message = OutboxMessage::new(
            subject,
            bytes::Bytes::from(serde_json::to_vec(&payload).map_err(db_err)?),
            partition,
        )
        .with_org_node(Some(tenant_id));
        let receipt = self.queue.outbox().enqueue(&mut tx, message).await.map_err(db_err)?;
        self.queue.outbox().commit(tx, vec![receipt]).await.map_err(db_err)?;
        Ok(Some(leaves.len() as u64))
    }
}

impl TypeHandler for Sealer {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            // R40: the platform chain seals from the same run, under its own lock.
            let platform = super::platform::seal(&self.db, &self.settings, &self.keys).await;
            let platform = match platform {
                Ok(sealed) => sealed,
                Err(SealError::Key(e)) => return Err(TypeFailure::Failed(e.to_string())),
                Err(e) => return Err(TypeFailure::Transient(e.to_string())),
            };
            // Kn-dev spec p10/19 R12: the record-read windows past their deadline close with the seal.
            if let Err(error) = self.close_touch_windows(run.tenant).await {
                tracing::warn!(error = %error, "closing audit touch windows failed");
            }
            match self.seal_tenant(run.tenant).await {
                Ok(sealed) => Ok(TypeOutput {
                    output: json!({
                        "blocks": sealed.blocks, "rows": sealed.rows,
                        "platformBlocks": platform.blocks, "platformRows": platform.rows,
                    }),
                    dry_run: Some(false),
                }),
                Err(SealError::Key(e)) => Err(TypeFailure::Failed(e.to_string())),
                Err(e) => Err(TypeFailure::Transient(e.to_string())),
            }
        }
        .boxed()
    }
}
