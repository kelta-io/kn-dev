//! The connector's rows (spec p3/15 C3, C7): `config_git_push`, the `config-git-pushes` log, and
//! `config_git_save_branch`, the ownership of each save branch. Written here only, in the push's
//! own `TenantTx`s, as the vault writes `credential_test` rows: the collection is read-only to
//! every other writer.

use core_config_git::Code;
use core_config_git::push::{Outcome, Progress, Pushed, SaveBranch};
use kn_db::TenantTx;
use uuid::Uuid;

use super::connection::Copy;
use core_config_git::Connection;

/// A push to insert.
pub(crate) struct NewPush<'a> {
    /// Its id.
    pub id: Uuid,
    /// The optional title.
    pub title: Option<&'a str>,
    /// The connection's copy.
    pub copy: &'a Copy,
    /// `session` or `pat`.
    pub via: &'static str,
    /// The requester.
    pub requested_by: Uuid,
}

/// The live push of `tx`'s tenant, if any.
pub(crate) async fn live(tx: &mut TenantTx<'_>) -> Result<Option<Uuid>, sqlx::Error> {
    // The live statuses: one push of a tenant at a time (the partial unique index).
    sqlx::query_scalar(
        "SELECT id FROM config_git_push WHERE tenant_id = $1 AND status IN ('QUEUED', 'RUNNING') LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .fetch_optional(tx.conn())
    .await
}

/// Inserts `push` as `QUEUED`. `Ok(false)` when another live push won the index meanwhile.
pub(crate) async fn insert(tx: &mut TenantTx<'_>, push: &NewPush<'_>) -> Result<bool, sqlx::Error> {
    let copy = push.copy;
    let inserted = sqlx::query(
        "INSERT INTO config_git_push (id, tenant_id, title, status, environment, credential_id, credential_name, \
             api_base_url, repository, conn_branch, conn_path, conn_branch_prefix, conn_allow_public, via, attempts, \
             queued_at, requested_by_id, created_by, updated_at, updated_by) \
         VALUES ($1, $2, $3, 'QUEUED', $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 0, clock_timestamp(), $14, $14, \
             clock_timestamp(), $14) \
         ON CONFLICT (tenant_id) WHERE status IN ('QUEUED', 'RUNNING') DO NOTHING",
    )
    .bind(push.id)
    .bind(tx.tenant().as_uuid())
    .bind(push.title)
    .bind(&copy.connection.environment)
    .bind(copy.credential_id)
    .bind(&copy.credential_name)
    .bind(&copy.api_base_url)
    .bind(&copy.repository)
    .bind(&copy.connection.branch)
    .bind(&copy.connection.path)
    .bind(&copy.connection.branch_prefix)
    .bind(copy.connection.allow_public_repository)
    .bind(push.via)
    .bind(push.requested_by)
    .execute(tx.conn())
    .await?;
    Ok(inserted.rows_affected() == 1)
}

/// Keeps the newest `keep` pushes of `tx`'s tenant (C3); a live push is never pruned.
pub(crate) async fn prune(tx: &mut TenantTx<'_>, keep: u64) -> Result<u64, sqlx::Error> {
    let keep = i64::try_from(keep).unwrap_or(i64::MAX);
    let deleted = sqlx::query(
        "DELETE FROM config_git_push WHERE tenant_id = $1 AND status NOT IN ('QUEUED', 'RUNNING') AND id IN \
             (SELECT id FROM config_git_push WHERE tenant_id = $1 ORDER BY queued_at DESC, id DESC OFFSET $2)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(keep)
    .execute(tx.conn())
    .await?;
    Ok(deleted.rows_affected())
}

/// A push as its job reads it.
#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    /// Its status.
    pub status: String,
    /// The optional title.
    pub title: Option<String>,
    /// The connection's copy.
    pub copy: Copy,
    /// `session` or `pat`.
    pub via: String,
    /// The requester.
    pub requested_by: Option<Uuid>,
    /// When it was queued, microseconds since the epoch.
    pub queued_at: i64,
}

type LoadedRow = (
    String,
    Option<String>,
    Uuid,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    bool,
    String,
    Option<Uuid>,
    i64,
);

/// Push `id`, locked for the transaction.
pub(crate) async fn load(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Loaded>, sqlx::Error> {
    let row: Option<LoadedRow> = sqlx::query_as(
        "SELECT status, title, credential_id, credential_name, api_base_url, repository, environment, conn_branch, \
                conn_path, conn_branch_prefix, conn_allow_public, via, requested_by_id, \
                (EXTRACT(EPOCH FROM queued_at) * 1000000)::bigint \
         FROM config_git_push WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(
        |(
            status,
            title,
            credential_id,
            credential_name,
            api_base_url,
            repository,
            environment,
            branch,
            path,
            branch_prefix,
            allow_public_repository,
            via,
            requested_by,
            queued_at,
        )| Loaded {
            status,
            title,
            copy: Copy {
                credential_id,
                credential_name,
                api_base_url,
                repository,
                connection: Connection {
                    branch,
                    path,
                    environment,
                    branch_prefix,
                    allow_public_repository,
                },
            },
            via,
            requested_by,
            queued_at,
        },
    ))
}

/// Whether `status` is final.
pub(crate) fn is_final(status: &str) -> bool {
    matches!(status, "SUCCEEDED" | "FAILED")
}

/// Marks push `id` `RUNNING` for `attempt`.
pub(crate) async fn start(tx: &mut TenantTx<'_>, id: Uuid, attempt: u32) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE config_git_push SET status = 'RUNNING', attempts = $3, started_at = clock_timestamp(), \
                updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(i32::try_from(attempt).unwrap_or(i32::MAX))
    .execute(tx.conn())
    .await?;
    Ok(())
}

fn count(value: Option<usize>) -> Option<i32> {
    value.map(|n| i32::try_from(n).unwrap_or(i32::MAX))
}

/// Records what `progress` knows on push `id`; a known value is never cleared.
pub(crate) async fn progress(tx: &mut TenantTx<'_>, id: Uuid, progress: &Progress) -> Result<(), sqlx::Error> {
    let counts = progress.counts;
    sqlx::query(
        "UPDATE config_git_push SET base_branch = COALESCE($3, base_branch), base_commit = COALESCE($4, base_commit), \
                branch = COALESCE($5, branch), commit_sha = COALESCE($6, commit_sha), \
                written = COALESCE($7, written), removed = COALESCE($8, removed), \
                unchanged = COALESCE($9, unchanged), updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(progress.base_branch.as_deref())
    .bind(progress.base_commit.as_deref())
    .bind(progress.branch.as_deref())
    .bind(progress.commit.as_deref())
    .bind(count(counts.map(|c| c.written)))
    .bind(count(counts.map(|c| c.removed)))
    .bind(count(counts.map(|c| c.unchanged)))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Records `contentSentAt` (C6) on push `id`: the first time only.
pub(crate) async fn content_sent(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE config_git_push SET content_sent_at = COALESCE(content_sent_at, clock_timestamp()), \
                updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Ends push `id` `SUCCEEDED` with `pushed`.
pub(crate) async fn succeed(tx: &mut TenantTx<'_>, id: Uuid, pushed: &Pushed) -> Result<(), sqlx::Error> {
    let (outcome, commit, pull) = match &pushed.outcome {
        Outcome::Committed { commit, pull_request } => ("COMMITTED", Some(commit.as_str()), Some(pull_request)),
        Outcome::NoChanges { closed_pull_request } => ("NO_CHANGES", None, closed_pull_request.as_ref()),
    };
    progress(
        tx,
        id,
        &Progress {
            base_branch: Some(pushed.base_branch.clone()),
            base_commit: Some(pushed.base_commit.clone()),
            branch: Some(pushed.branch.clone()),
            commit: commit.map(str::to_owned),
            counts: Some(pushed.counts),
        },
    )
    .await?;
    sqlx::query(
        "UPDATE config_git_push SET status = 'SUCCEEDED', outcome = $3, error_code = NULL, \
                pull_request_number = $4, pull_request_url = $5, finished_at = clock_timestamp(), \
                updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(outcome)
    .bind(pull.map(|p| i32::try_from(p.number).unwrap_or(i32::MAX)))
    .bind(pull.map(|p| p.url.as_str().to_owned()))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Ends push `id` `FAILED` with `code`, keeping what `known` says.
pub(crate) async fn fail(tx: &mut TenantTx<'_>, id: Uuid, code: Code, known: &Progress) -> Result<(), sqlx::Error> {
    progress(tx, id, known).await?;
    sqlx::query(
        "UPDATE config_git_push SET status = 'FAILED', outcome = NULL, error_code = $3, \
                finished_at = clock_timestamp(), updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2 AND status IN ('QUEUED', 'RUNNING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(code.as_str())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Puts push `id` back to `QUEUED` between attempts, keeping what `known` says.
pub(crate) async fn requeue(tx: &mut TenantTx<'_>, id: Uuid, known: &Progress) -> Result<(), sqlx::Error> {
    progress(tx, id, known).await?;
    sqlx::query(
        "UPDATE config_git_push SET status = 'QUEUED', updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2 AND status = 'RUNNING'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The save branch's row (C7); absent: both `None`.
pub(crate) async fn save_branch(
    tx: &mut TenantTx<'_>,
    api_base_url: &str,
    repository: &str,
    branch: &str,
) -> Result<SaveBranch, sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT commit_sha, pending_sha FROM config_git_save_branch \
         WHERE tenant_id = $1 AND api_base_url = $2 AND repository = $3 AND branch = $4",
    )
    .bind(tx.tenant().as_uuid())
    .bind(api_base_url)
    .bind(repository)
    .bind(branch)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map_or_else(SaveBranch::default, |(commit, pending)| SaveBranch { commit, pending }))
}

/// Records `sha` as the save branch's `pending` (`pending` set, `commit` kept).
pub(crate) async fn record_pending(
    tx: &mut TenantTx<'_>,
    api_base_url: &str,
    repository: &str,
    branch: &str,
    sha: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO config_git_save_branch (id, tenant_id, api_base_url, repository, branch, pending_sha, updated_at) \
         VALUES ($6, $1, $2, $3, $4, $5, clock_timestamp()) \
         ON CONFLICT (tenant_id, api_base_url, repository, branch) \
         DO UPDATE SET pending_sha = EXCLUDED.pending_sha, updated_at = EXCLUDED.updated_at",
    )
    .bind(tx.tenant().as_uuid())
    .bind(api_base_url)
    .bind(repository)
    .bind(branch)
    .bind(sha)
    .bind(Uuid::now_v7())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Records `sha` as the save branch's `commit` and clears `pending`.
pub(crate) async fn record_commit(
    tx: &mut TenantTx<'_>,
    api_base_url: &str,
    repository: &str,
    branch: &str,
    sha: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO config_git_save_branch (id, tenant_id, api_base_url, repository, branch, commit_sha, updated_at) \
         VALUES ($6, $1, $2, $3, $4, $5, clock_timestamp()) \
         ON CONFLICT (tenant_id, api_base_url, repository, branch) \
         DO UPDATE SET commit_sha = EXCLUDED.commit_sha, pending_sha = NULL, updated_at = EXCLUDED.updated_at",
    )
    .bind(tx.tenant().as_uuid())
    .bind(api_base_url)
    .bind(repository)
    .bind(branch)
    .bind(sha)
    .bind(Uuid::now_v7())
    .execute(tx.conn())
    .await?;
    Ok(())
}
