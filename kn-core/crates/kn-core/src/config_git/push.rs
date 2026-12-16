//! The queue kind `core.config-git.push` (spec p3/15 C4–C8, C14): one job attempt is one push
//! attempt, which starts over from C4's checks and a fresh export.
//!
//! An attempt, each step in its own `TenantTx` so no transaction is open while GitHub answers:
//!
//! 1. The row, locked: absent or final, the job is done. Else `RUNNING` with the attempt's number.
//! 2. C4's recheck: the requester's export admission (and, for a push a PAT asked for, the
//!    requester's PATs: see [`admitted`]) and the current connection against the copy.
//! 3. The export as the requester (spec p2/20), its files kept as `kn config pull` keeps them;
//!    a refusal is the export's own code, and no credential was opened.
//! 4. The credential the push copied, through `config.git` (C12), bound to the copy's binding.
//! 5. `core_config_git::push::run`, with this module's [`Host`] for the rows and the audit.
//! 6. The end: `SUCCEEDED` (and `config-git.pushed` on a commit), or a retried code before the
//!    last attempt (`QUEUED` again, C8), or `FAILED` with the code.
//!
//! The whole attempt runs under `config.git.deadline-seconds` (`DEADLINE_EXCEEDED`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use core_config_git::client::{Client, Destination};
use core_config_git::push::{
    self, CommitTitle, Outcome as PushOutcome, Prepared, Progress, PushHost, Pushed, SaveBranch,
};
use core_config_git::{Code, compare};
use core_metadata::store::Tx;
use futures::future::BoxFuture;
use kn_audit::Target as AuditTarget;
use kn_audit::details::{ConfigGitContentSent, ConfigGitPushed};
use kn_db::{TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_outbox::PendingReceipt;
use url::Url;
use uuid::Uuid;

use super::connection::{self, Copy};
use super::store::{self, Loaded};
use super::{COMMIT_SUMMARY, COMMIT_TITLE, CONFIG_GIT_PUSHES, ConfigGit, Limits, export_code, message};
use crate::vault::config_git::{Reader, Which};

/// The commit subject when the tenant has no `core.configGit.commitTitle` row.
const DEFAULT_TITLE: &str = "Configuration from {environment}";
/// The summary when the tenant has no `core.configGit.commitSummary` row.
const DEFAULT_SUMMARY: &str = "Saved from Kelta Next: {written} written, {removed} removed.";

type BoxError = kn_service::BoxError;

/// A failed attempt: the code, what the row can show, and whether another attempt may help.
struct Failed {
    code: Code,
    progress: Box<Progress>,
    retry: bool,
}

impl Failed {
    /// A final failure with nothing new to show.
    fn of(code: Code) -> Self {
        Self {
            code,
            progress: Box::default(),
            retry: code.retried(),
        }
    }

    /// An internal fault (the database, the export's snapshot): `INTERNAL_ERROR`, retried.
    fn internal(error: &dyn std::fmt::Display) -> Self {
        tracing::warn!(error = %error, "config.git: a push attempt failed inside core");
        Self {
            code: Code::InternalError,
            progress: Box::default(),
            retry: true,
        }
    }
}

/// The handler of `core.config-git.push`.
pub struct PushHandler {
    git: ConfigGit,
}

impl std::fmt::Debug for PushHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushHandler").finish_non_exhaustive()
    }
}

fn push_id(job: &Job) -> Option<Uuid> {
    job.payload
        .get("pushId")
        .and_then(serde_json::Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// Whether `user`, who asked `via` a session or a PAT at `queued_at` (microseconds), may still
/// have the push run (C4): the export admission now, and for a PAT push, the requester's PATs.
/// The assertion names the user and `amr`, not the token, so a PAT push is refused when any of
/// the requester's PATs was revoked or expired since the request, or none created before it is
/// still valid.
pub(crate) async fn admitted(
    tx: &mut TenantTx<'_>,
    user: Option<Uuid>,
    via: &str,
    queued_at: i64,
) -> Result<bool, sqlx::Error> {
    let Some(user) = user else {
        return Ok(false);
    };
    if !core_authz::config_export::may_export(tx, user).await? {
        return Ok(false);
    }
    if via != "pat" {
        return Ok(true);
    }
    let (ended, valid): (bool, bool) = sqlx::query_as(
        "SELECT \
             EXISTS (SELECT 1 FROM personal_access_token WHERE tenant_id = $1 AND user_id = $2 \
                 AND (revoked_at >= to_timestamp($3::double precision / 1000000) \
                     OR expires_at BETWEEN to_timestamp($3::double precision / 1000000) \
                         AND clock_timestamp())), \
             EXISTS (SELECT 1 FROM personal_access_token WHERE tenant_id = $1 AND user_id = $2 \
                 AND created_at <= to_timestamp($3::double precision / 1000000) \
                 AND revoked_at IS NULL AND expires_at > clock_timestamp())",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .bind(queued_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(!ended && valid)
}

/// C4's check in `tx`: the admission, then the connection against `loaded`'s copy.
async fn recheck_in(tx: &mut TenantTx<'_>, git: &ConfigGit, loaded: &Loaded) -> Result<Result<(), Code>, sqlx::Error> {
    if !admitted(tx, loaded.requested_by, &loaded.via, loaded.queued_at).await? {
        return Ok(Err(Code::NotPermitted));
    }
    if connection::current(tx, &git.settings).await?.as_ref() != Some(&loaded.copy) {
        return Ok(Err(Code::ConfigGitConnectionChanged));
    }
    Ok(Ok(()))
}

impl PushHandler {
    /// The handler of `git`.
    pub fn new(git: ConfigGit) -> Self {
        Self { git }
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let Some(id) = push_id(job) else {
            tracing::warn!(job = %job.id, "config.git: a push job without a push id is dropped");
            return Ok(Outcome::Done);
        };
        let tenant = &job.tenant;
        let mut tx = self
            .git
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
            .await?;
        let loaded = match store::load(&mut tx, id).await? {
            Some(loaded) if !store::is_final(&loaded.status) => loaded,
            _ => {
                job.complete(&mut tx).await?;
                tx.commit().await?;
                return Ok(Outcome::Done);
            }
        };
        let Some(user) = loaded.requested_by else {
            // The requester is gone: no one is admitted to run it.
            store::fail(&mut tx, id, Code::NotPermitted, &Progress::default()).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        store::start(&mut tx, id, job.attempt).await?;
        tx.commit().await?;
        let limits = self.git.limits();
        let deadline = tokio::time::Instant::now() + limits.deadline;
        let host = Host {
            git: self.git.clone(),
            tenant: tenant.clone(),
            id,
            user,
            title: loaded.title.clone(),
            loaded: loaded.clone(),
            transient: Arc::new(AtomicBool::new(false)),
        };
        let result = match tokio::time::timeout_at(deadline, self.run(&host, &limits, deadline)).await {
            Ok(result) => result,
            Err(_) => Err(Failed::of(Code::DeadlineExceeded)),
        };
        let last = job.attempt >= job.policy.max_attempts;
        let mut tx = self
            .git
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
            .await?;
        let mut pending: Vec<PendingReceipt> = Vec::new();
        let outcome = match result {
            Ok(pushed) => {
                store::succeed(&mut tx, id, &pushed).await?;
                if let PushOutcome::Committed { commit, pull_request } = &pushed.outcome {
                    let details = ConfigGitPushed {
                        repository: loaded.copy.repository.clone(),
                        base_branch: pushed.base_branch.clone(),
                        branch: pushed.branch.clone(),
                        commit: commit.clone(),
                        pull_request_number: pull_request.number,
                        written: count(pushed.counts.written),
                        removed: count(pushed.counts.removed),
                    };
                    pending.push(host.audit(&mut tx, "config-git.pushed", &details).await?);
                }
                job.complete(&mut tx).await?;
                Outcome::Done
            }
            Err(failed) if failed.retry && !last => {
                store::requeue(&mut tx, id, &failed.progress).await?;
                Outcome::Retry(failed.code.as_str().to_owned())
            }
            Err(failed) => {
                store::fail(&mut tx, id, failed.code, &failed.progress).await?;
                job.complete(&mut tx).await?;
                Outcome::Done
            }
        };
        self.git.emitter.outbox().commit(tx, pending).await?;
        Ok(outcome)
    }

    /// Steps 2 to 5.
    async fn run(&self, host: &Host, limits: &Limits, deadline: tokio::time::Instant) -> Result<Pushed, Failed> {
        let git = &self.git;
        let loaded = &host.loaded;
        let copy = &loaded.copy;
        let user = host.user;
        host.recheck_now().await?;
        let overlay = copy.connection.overlay().map_err(Failed::of)?;
        let tree = core_authz::config_export::export_as(&git.authz, &host.tenant, user, &copy.connection.environment)
            .await
            .map_err(|error| match export_code(&error) {
                Some(code) => Failed::of(code),
                None => Failed::internal(&error.code()),
            })?;
        let export: BTreeMap<String, String> = tree.files.into_iter().map(|file| (file.path, file.content)).collect();
        let files = compare::files_for(export, &overlay);
        let (title, summary) = self.texts(host).await.map_err(|e| Failed::internal(&e))?;
        let opened = match git
            .capability
            .open(&host.tenant, Which::Copied(copy.credential_id), Reader::User(user))
            .await
        {
            Ok(Ok(opened)) => opened,
            Ok(Err(_)) => return Err(Failed::of(Code::CredentialUnavailable)),
            Err(error) => return Err(Failed::internal(&error)),
        };
        if opened.api_base_url != copy.api_base_url
            || opened.repository != copy.repository
            || opened.name != copy.credential_name
        {
            return Err(Failed::of(Code::ConfigGitConnectionChanged));
        }
        let client = client(git, copy, opened.token, limits, deadline).map_err(Failed::of)?;
        let prepared = Prepared {
            push_id: host.id,
            connection: copy.connection.clone(),
            files,
            title,
            summary,
            max_request_bytes: limits.max_request_bytes,
            max_tree_entries: limits.max_tree_entries,
        };
        push::run(&client, host, &prepared).await.map_err(|failure| {
            let transient = host.transient.load(Ordering::Relaxed) && failure.code == Code::InternalError;
            Failed {
                code: failure.code,
                retry: failure.code.retried() || transient,
                progress: failure.progress,
            }
        })
    }

    /// The commit's subject and summary templates: the push's title, else the tenant's messages in
    /// its default locale.
    async fn texts(&self, host: &Host) -> Result<(CommitTitle, String), BoxError> {
        let locale = self
            .git
            .settings
            .tenant(host.tenant.id())
            .await
            .ok()
            .and_then(|view| view.get::<String>(core_settings::hooks::LOCALE_DEFAULT_KEY).ok());
        let mut tx = self
            .git
            .db
            .begin_tenant(&host.tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
            .await?;
        let title = match &host.title {
            Some(title) => CommitTitle::Given(title.clone()),
            None => CommitTitle::Message(message(&mut tx, locale.as_deref(), COMMIT_TITLE, DEFAULT_TITLE).await?),
        };
        let summary = message(&mut tx, locale.as_deref(), COMMIT_SUMMARY, DEFAULT_SUMMARY).await?;
        tx.commit().await?;
        Ok((title, summary))
    }
}

/// The client of `copy`'s binding with `token`, for calls until `deadline`.
pub(crate) fn client(
    git: &ConfigGit,
    copy: &Copy,
    token: kn_config::Secret<String>,
    limits: &Limits,
    deadline: tokio::time::Instant,
) -> Result<Client, Code> {
    let api_base = Url::parse(&copy.api_base_url).map_err(|_| Code::CredentialUnavailable)?;
    let (owner, name) = copy.repository.split_once('/').ok_or(Code::CredentialUnavailable)?;
    Client::new(
        git.transport.clone(),
        git.clock.clone(),
        Destination {
            api_base,
            owner: owner.to_owned(),
            name: name.to_owned(),
        },
        token,
        limits.client(),
        deadline,
    )
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

impl Handler for PushHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "config.git: a push attempt failed inside core");
                    Outcome::Retry(Code::InternalError.as_str().to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some(id) = push_id(job) else {
                return Ok(());
            };
            let code = match why {
                GiveUp::TimedOut => Code::DeadlineExceeded,
                GiveUp::Exhausted(code) => Code::parse(&code).unwrap_or(Code::InternalError),
                GiveUp::Abandoned => Code::Abandoned,
                GiveUp::ContextEnded(_) => Code::Abandoned,
            };
            store::fail(tx, id, code, &Progress::default()).await?;
            Ok(())
        })
    }
}

/// The host side of one attempt: each step its own `TenantTx`.
struct Host {
    git: ConfigGit,
    tenant: TenantScope,
    id: Uuid,
    /// The requester, as whom the push runs.
    user: Uuid,
    title: Option<String>,
    loaded: Loaded,
    /// Set when a host step failed inside core, so its `INTERNAL_ERROR` is retried.
    transient: Arc<AtomicBool>,
}

impl Host {
    fn internal(&self, error: &dyn std::fmt::Display) -> Code {
        tracing::warn!(error = %error, "config.git: a push step failed inside core");
        self.transient.store(true, Ordering::Relaxed);
        Code::InternalError
    }

    async fn recheck_now(&self) -> Result<(), Failed> {
        let checked = async {
            let mut tx = self
                .git
                .db
                .begin_tenant(&self.tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
                .await?;
            let checked = recheck_in(&mut tx, &self.git, &self.loaded).await?;
            tx.commit().await?;
            Ok::<_, BoxError>(checked)
        }
        .await;
        match checked {
            Ok(Ok(())) => Ok(()),
            Ok(Err(code)) => Err(Failed::of(code)),
            Err(error) => Err(Failed::internal(&error)),
        }
    }

    /// `kind`'s audit event with `details`, as the requester, targeting the push.
    async fn audit<D: serde::Serialize>(
        &self,
        tx: &mut TenantTx<'_>,
        kind: &str,
        details: &D,
    ) -> Result<PendingReceipt, BoxError> {
        let queue = self
            .git
            .emitter
            .audit()
            .ok_or("the git connector needs the audit queue")?;
        let actor = core_metadata::Actor::User {
            tenant_id: self.tenant.id(),
            user_id: self.user,
            via: None,
            credential: Default::default(),
        };
        let event = core_metadata::audit::builder(kind, &actor, None, None)
            .target(Some(AuditTarget::new(
                CONFIG_GIT_PUSHES,
                self.id.to_string(),
                self.title.clone(),
            )))
            .details(details)
            .build()?;
        Ok(core_metadata::audit::record(queue, &mut Tx::Tenant(tx), event).await?)
    }

    async fn save_branch_row(&self, branch: &str) -> Result<SaveBranch, BoxError> {
        let copy = &self.loaded.copy;
        let mut tx = self
            .git
            .db
            .begin_tenant(&self.tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
            .await?;
        let row = store::save_branch(&mut tx, &copy.api_base_url, &copy.repository, branch).await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn record(&self, branch: &str, sha: &str, pending: bool) -> Result<(), BoxError> {
        let copy = &self.loaded.copy;
        let mut tx = self
            .git
            .db
            .begin_tenant(&self.tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
            .await?;
        if pending {
            store::record_pending(&mut tx, &copy.api_base_url, &copy.repository, branch, sha).await?;
        } else {
            store::record_commit(&mut tx, &copy.api_base_url, &copy.repository, branch, sha).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn content_sent_in(&self, progress: &Progress) -> Result<(), BoxError> {
        let mut tx = self
            .git
            .db
            .begin_tenant(&self.tenant, kn_db::NodeBinding::root("kn-core:config_git/push"))
            .await?;
        store::progress(&mut tx, self.id, progress).await?;
        store::content_sent(&mut tx, self.id).await?;
        let counts = progress.counts.unwrap_or_default();
        let details = ConfigGitContentSent {
            repository: self.loaded.copy.repository.clone(),
            branch: progress.branch.clone().unwrap_or_default(),
            written: count(counts.written),
            removed: count(counts.removed),
        };
        let pending = self.audit(&mut tx, "config-git.content-sent", &details).await?;
        self.git.emitter.outbox().commit(tx, vec![pending]).await?;
        Ok(())
    }
}

impl PushHost for Host {
    fn recheck(&self) -> BoxFuture<'_, Result<(), Code>> {
        Box::pin(async move {
            self.recheck_now().await.map_err(|failed| {
                if failed.retry && failed.code == Code::InternalError {
                    self.transient.store(true, Ordering::Relaxed);
                }
                failed.code
            })
        })
    }

    fn save_branch<'a>(&'a self, branch: &'a str) -> BoxFuture<'a, Result<SaveBranch, Code>> {
        Box::pin(async move { self.save_branch_row(branch).await.map_err(|e| self.internal(&e)) })
    }

    fn record_pending<'a>(&'a self, branch: &'a str, sha: &'a str) -> BoxFuture<'a, Result<(), Code>> {
        Box::pin(async move { self.record(branch, sha, true).await.map_err(|e| self.internal(&e)) })
    }

    fn record_commit<'a>(&'a self, branch: &'a str, sha: &'a str) -> BoxFuture<'a, Result<(), Code>> {
        Box::pin(async move { self.record(branch, sha, false).await.map_err(|e| self.internal(&e)) })
    }

    fn content_sent<'a>(&'a self, progress: &'a Progress) -> BoxFuture<'a, Result<(), Code>> {
        Box::pin(async move { self.content_sent_in(progress).await.map_err(|e| self.internal(&e)) })
    }
}
