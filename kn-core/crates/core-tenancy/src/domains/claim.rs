//! One holder per host (kn-dev spec p9/10 R12, C18): the platform table `custom_host`, written
//! only here, in the labelled `PlatformTx`s [`CLAIM`], [`RELEASE`] and [`MOVE`]. Tenant rows are
//! never read or written here: the caller changes its own row in its own `TenantTx`.

use jiff::{SignedDuration, Timestamp};
use kn_db::{DbError, PlatformTx, TenantId};
use uuid::Uuid;

/// The claim's `PlatformTx` label (R12).
pub const CLAIM: &str = "domain claim";
/// A release's (R6, R14, R37).
pub const RELEASE: &str = "custom-host release";
/// A move's (R5).
pub const MOVE: &str = "custom-host move";
/// The internal registry's reads (R18).
pub const REGISTRY: &str = "custom-host registry";
/// A stored certificate's (R15; the ACME job).
pub const CERTIFICATE: &str = "custom-host certificate";

/// A host's holder.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Holding {
    /// The host.
    pub host: String,
    /// The holder's tenant.
    pub tenant_id: Uuid,
    /// The holder's `org-node-domains` row.
    pub domain_id: Uuid,
    /// The node it routes to.
    pub org_node_id: Uuid,
    /// Changes whenever the holder changes.
    pub generation: i64,
    /// The holder's published proof (R9: public).
    pub record_name: String,
    /// See `record_name`.
    pub record_value: String,
    /// R12's pending takeover.
    pub contender_domain_id: Option<Uuid>,
    /// When the contender was first seen, in Unix microseconds.
    pub contender_seen_us: Option<i64>,
}

impl Holding {
    /// When the contender was first seen.
    pub fn contender_seen_at(&self) -> Option<Timestamp> {
        self.contender_seen_us
            .and_then(|us| Timestamp::from_microsecond(us).ok())
    }
}

/// The columns of [`Holding`], for `concat!` (static SQL only).
macro_rules! columns {
    () => {
        "host, tenant_id, domain_id, org_node_id, generation, record_name, record_value, \
         contender_domain_id, (EXTRACT(EPOCH FROM contender_seen_at) * 1000000)::bigint AS contender_seen_us"
    };
}

/// What a claim asks for: a row whose proof matched.
#[derive(Clone, Debug)]
pub struct Claimant {
    /// The host, as R1 parsed it.
    pub host: String,
    /// The claiming tenant.
    pub tenant: TenantId,
    /// Its row.
    pub domain: Uuid,
    /// Its row's node.
    pub node: Uuid,
    /// Its row's proof.
    pub record_name: String,
    /// See `record_name`.
    pub record_value: String,
}

/// What the claim decided (R12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claimed {
    /// The row holds its host now (or already did). `replaced` is the holder it displaced.
    Verified {
        /// The holding.
        holding: Holding,
        /// The displaced holder, on a takeover (boxed: the variant stays small).
        replaced: Option<Box<Holding>>,
    },
    /// Another holder's proof is present.
    InUse,
    /// Another holder's proof is absent, not yet confirmed.
    TakeoverPending,
}

/// The host's holder, if any.
pub async fn holder(tx: &mut PlatformTx<'_>, host: &str) -> Result<Option<Holding>, DbError> {
    let sql = concat!("SELECT ", columns!(), " FROM custom_host WHERE host = $1");
    Ok(sqlx::query_as(sql).bind(host).fetch_optional(tx.conn()).await?)
}

/// The host a domain holds, if any.
pub async fn held_by(tx: &mut PlatformTx<'_>, tenant: TenantId, domain: Uuid) -> Result<Option<Holding>, DbError> {
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM custom_host WHERE tenant_id = $1 AND domain_id = $2"
    );
    Ok(sqlx::query_as(sql)
        .bind(tenant.as_uuid())
        .bind(domain)
        .fetch_optional(tx.conn())
        .await?)
}

/// Every domain of `tenant` that holds a host.
pub async fn holdings_of(tx: &mut PlatformTx<'_>, tenant: TenantId) -> Result<Vec<Holding>, DbError> {
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM custom_host WHERE tenant_id = $1 ORDER BY host"
    );
    Ok(sqlx::query_as(sql).bind(tenant.as_uuid()).fetch_all(tx.conn()).await?)
}

/// R12's claim, in a `PlatformTx` labelled [`CLAIM`], after R2 again (the caller's). Takes the
/// host's transaction lock first. `holder_present` says whether the current holder's proof is
/// in the answers just read: the caller read the holder's record name (the claimant's own, or
/// the holder's when it differs) before the claim.
pub async fn claim(
    tx: &mut PlatformTx<'_>,
    claimant: &Claimant,
    holder_present: impl Fn(&Holding) -> bool,
    confirm: SignedDuration,
    now: Timestamp,
) -> Result<Claimed, DbError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 1801))")
        .bind(&claimant.host)
        .execute(tx.conn())
        .await?;
    let Some(current) = holder(tx, &claimant.host).await? else {
        let holding = insert(tx, claimant).await?;
        return Ok(Claimed::Verified {
            holding,
            replaced: None,
        });
    };
    if current.tenant_id == claimant.tenant.as_uuid() && current.domain_id == claimant.domain {
        return Ok(Claimed::Verified {
            holding: current,
            replaced: None,
        });
    }
    if holder_present(&current) {
        if current.contender_domain_id.is_some() {
            sqlx::query(
                "UPDATE custom_host SET contender_domain_id = NULL, contender_tenant_id = NULL, \
                 contender_seen_at = NULL, updated_at = now() WHERE host = $1",
            )
            .bind(&claimant.host)
            .execute(tx.conn())
            .await?;
        }
        return Ok(Claimed::InUse);
    }
    let confirmed = current.contender_domain_id == Some(claimant.domain)
        && current
            .contender_seen_at()
            .is_some_and(|seen| now.duration_since(seen) >= confirm);
    if !confirmed {
        if current.contender_domain_id != Some(claimant.domain) {
            sqlx::query(
                "UPDATE custom_host SET contender_domain_id = $2, contender_tenant_id = $3, \
                 contender_seen_at = to_timestamp($4::float8 / 1000000), updated_at = now() WHERE host = $1",
            )
            .bind(&claimant.host)
            .bind(claimant.domain)
            .bind(claimant.tenant.as_uuid())
            .bind(now.as_microsecond() as f64)
            .execute(tx.conn())
            .await?;
        }
        return Ok(Claimed::TakeoverPending);
    }
    // The takeover: the old holder's certificate leaves with it.
    retire_certificate(tx, &current).await?;
    sqlx::query("DELETE FROM custom_host WHERE host = $1")
        .bind(&claimant.host)
        .execute(tx.conn())
        .await?;
    let holding = insert(tx, claimant).await?;
    Ok(Claimed::Verified {
        holding,
        replaced: Some(Box::new(current)),
    })
}

async fn insert(tx: &mut PlatformTx<'_>, claimant: &Claimant) -> Result<Holding, DbError> {
    let sql = concat!(
        "INSERT INTO custom_host (host, tenant_id, domain_id, org_node_id, generation, record_name, record_value) \
         VALUES ($1, $2, $3, $4, nextval('custom_host_generation'), $5, $6) RETURNING ",
        columns!(),
        ""
    );
    Ok(sqlx::query_as(sql)
        .bind(&claimant.host)
        .bind(claimant.tenant.as_uuid())
        .bind(claimant.domain)
        .bind(claimant.node)
        .bind(&claimant.record_name)
        .bind(&claimant.record_value)
        .fetch_one(tx.conn())
        .await?)
}

/// What a release took out of service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Released {
    /// The holding as it was.
    pub holding: Holding,
    /// The certificate key's vault reference, if one was stored: the caller's ACME code deletes
    /// it in the same transaction (R6).
    pub key_ref: Option<Uuid>,
    /// Whether an issued certificate was queued for revocation.
    pub revocation_queued: bool,
}

/// R6's release, in a `PlatformTx` labelled [`RELEASE`]: deletes the domain's `custom_host` row
/// and its certificate, and queues the certificate's revocation (`custom_host_revocation`, in
/// this transaction, so a crash never loses one). `None` when the domain holds nothing.
pub async fn release(tx: &mut PlatformTx<'_>, tenant: TenantId, domain: Uuid) -> Result<Option<Released>, DbError> {
    let Some(holding) = held_by(tx, tenant, domain).await? else {
        return Ok(None);
    };
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 1801))")
        .bind(&holding.host)
        .execute(tx.conn())
        .await?;
    let (key_ref, revocation_queued) = retire_certificate(tx, &holding).await?;
    sqlx::query("DELETE FROM custom_host WHERE host = $1 AND domain_id = $2")
        .bind(&holding.host)
        .bind(domain)
        .execute(tx.conn())
        .await?;
    Ok(Some(Released {
        holding,
        key_ref,
        revocation_queued,
    }))
}

/// A deleted certificate row: its chain, key reference, generation and open authorization.
type Retired = (Option<String>, Option<Uuid>, i64, Option<String>);

/// Deletes the host's certificate row; an issued chain is queued for revocation, and an open
/// order's authorization for deactivation (R15: a release ends the open order, best effort).
/// Every key of the host (`custom_host_key`) goes with the `custom_host` row the caller deletes
/// next. Answers the key reference and whether a revocation was queued.
async fn retire_certificate(tx: &mut PlatformTx<'_>, holding: &Holding) -> Result<(Option<Uuid>, bool), DbError> {
    let row: Option<Retired> = sqlx::query_as(
        "DELETE FROM custom_host_certificate WHERE host = $1 \
         RETURNING chain_pem, key_ref, generation, authorization_url",
    )
    .bind(&holding.host)
    .fetch_optional(tx.conn())
    .await?;
    let Some((chain, key_ref, generation, authorization)) = row else {
        return Ok((None, false));
    };
    let queued = chain.is_some();
    if chain.is_some() || authorization.is_some() {
        sqlx::query(
            "INSERT INTO custom_host_revocation (id, host, tenant_id, generation, chain_pem, authorization_url) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(&holding.host)
        .bind(holding.tenant_id)
        .bind(generation)
        .bind(chain)
        .bind(authorization)
        .execute(tx.conn())
        .await?;
    }
    Ok((key_ref, queued))
}

/// R5's move, in a `PlatformTx` labelled [`MOVE`]: the holding follows its row to another node
/// of the same tenant. The generation stays: the holder is the same. `None` when the domain
/// holds nothing.
pub async fn move_to(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    domain: Uuid,
    node: Uuid,
) -> Result<Option<Holding>, DbError> {
    let sql = concat!(
        "UPDATE custom_host SET org_node_id = $3, updated_at = now() \
         WHERE tenant_id = $1 AND domain_id = $2 RETURNING ",
        columns!(),
        ""
    );
    Ok(sqlx::query_as(sql)
        .bind(tenant.as_uuid())
        .bind(domain)
        .bind(node)
        .fetch_optional(tx.conn())
        .await?)
}

/// One page of the registry (R18), ordered by host, after `after`.
pub async fn page(
    tx: &mut PlatformTx<'_>,
    after: Option<&str>,
    size: i64,
    domain: Option<Uuid>,
) -> Result<Vec<Holding>, DbError> {
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM custom_host WHERE ($1::text IS NULL OR host > $1) \
         AND ($2::uuid IS NULL OR domain_id = $2) ORDER BY host LIMIT $3"
    );
    Ok(sqlx::query_as(sql)
        .bind(after)
        .bind(domain)
        .bind(size)
        .fetch_all(tx.conn())
        .await?)
}
