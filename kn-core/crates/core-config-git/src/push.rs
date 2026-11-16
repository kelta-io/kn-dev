//! One push attempt (spec p3/15 C5–C8), after the host has run C4's checks, exported the tree as
//! the requester, kept the checkout's files ([`crate::compare::files_for`]) and opened the
//! credential into a [`Client`]. The rows, the audit and the admission are the host's
//! ([`PushHost`]); this module decides the order and every GitHub call.
//!
//! The order: the save branch against a configured base (`GIT_BRANCH_CONFLICT` before any call);
//! the repository (public refused unless allowed, `permissions.push`); the base branch (conflict
//! again) and its head; the listing and the comparison; the save branch's head and its ownership
//! (absent, the row's `commit`, or its `pending`, which is first recorded as `commit`); then either
//! nothing to change (close our open pull request, after the recheck) or the recheck, the
//! content-sent record, the chained tree calls, the commit, `pending`, the ref, `commit`, and the
//! open pull request kept or created. Every step is safe to repeat (C8): a rerun after a crash
//! anywhere makes no second branch or pull request.

use std::collections::BTreeMap;
use std::fmt;

use futures::future::BoxFuture;
use url::Url;
use uuid::Uuid;

use crate::client::{Client, PullCreated, TreeChange, Visibility};
use crate::compare::{self, Changes, Counts};
use crate::{Code, Connection};

/// The trailer naming the push in each commit message.
pub const TRAILER: &str = "Kelta-Push";

/// The commit's subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitTitle {
    /// The push's own `title`, used as it is.
    Given(String),
    /// The `config-git.commit.title` message in the tenant's default locale; `{environment}` is
    /// filled in.
    Message(String),
}

/// What one attempt needs besides the client.
#[derive(Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The push's id, in the trailer and the pull request's body.
    pub push_id: Uuid,
    /// The connection copied onto the push (C4).
    pub connection: Connection,
    /// The export's files after [`compare::files_for`], by path relative to the tree's path.
    pub files: BTreeMap<String, String>,
    /// The commit's subject.
    pub title: CommitTitle,
    /// The `config-git.commit.summary` message; `{environment}`, `{written}` and `{removed}` are
    /// filled in.
    pub summary: String,
    /// `config.git.max-request-bytes`: the most one tree call carries.
    pub max_request_bytes: usize,
    /// `config.git.max-tree-entries`.
    pub max_tree_entries: usize,
}

impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prepared")
            .field("push_id", &self.push_id)
            .field("connection", &self.connection)
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

/// kn-core's `config_git_save_branches` row of the save branch (C7).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveBranch {
    /// The head the connector last set.
    pub commit: Option<String>,
    /// A commit the connector made and is about to set.
    pub pending: Option<String>,
}

/// What the push knows so far, for the row (C3) and the content-sent audit (C14).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The base branch, once known.
    pub base_branch: Option<String>,
    /// The base branch's head, once read.
    pub base_commit: Option<String>,
    /// The save branch.
    pub branch: Option<String>,
    /// The commit the save branch was moved to.
    pub commit: Option<String>,
    /// The comparison's counts, once compared.
    pub counts: Option<Counts>,
}

/// The host side of a push: kn-core's rows, admission and audit, each in its own `TenantTx`.
pub trait PushHost: Send + Sync {
    /// C4's check right before the first write: the requester's admission (`NOT_PERMITTED`) and
    /// the current connection against the copy (`CONFIG_GIT_CONNECTION_CHANGED`).
    fn recheck(&self) -> BoxFuture<'_, Result<(), Code>>;

    /// The save branch's row (absent: both `None`).
    fn save_branch<'a>(&'a self, branch: &'a str) -> BoxFuture<'a, Result<SaveBranch, Code>>;

    /// Records `sha` as the row's `pending`.
    fn record_pending<'a>(&'a self, branch: &'a str, sha: &'a str) -> BoxFuture<'a, Result<(), Code>>;

    /// Records `sha` as the row's `commit` and clears `pending`.
    fn record_commit<'a>(&'a self, branch: &'a str, sha: &'a str) -> BoxFuture<'a, Result<(), Code>>;

    /// Records `contentSentAt` and the audit event `config-git.content-sent` (C6, C14), before the
    /// first call that carries file content.
    fn content_sent<'a>(&'a self, progress: &'a Progress) -> BoxFuture<'a, Result<(), Code>>;
}

/// A pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    /// Its number.
    pub number: u64,
    /// Its derived link (C13).
    pub url: Url,
}

/// How a push succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `COMMITTED`: one commit on the save branch and an open pull request.
    Committed {
        /// The commit.
        commit: String,
        /// The pull request kept or created.
        pull_request: PullRequest,
    },
    /// `NO_CHANGES`: nothing written; our open pull request, if any, closed.
    NoChanges {
        /// The pull request closed.
        closed_pull_request: Option<PullRequest>,
    },
}

/// A successful attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pushed {
    /// The base branch.
    pub base_branch: String,
    /// Its head.
    pub base_commit: String,
    /// The save branch.
    pub branch: String,
    /// The comparison's counts.
    pub counts: Counts,
    /// What it did.
    pub outcome: Outcome,
}

/// A failed attempt: the code and what was known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Why.
    pub code: Code,
    /// What the row can show.
    pub progress: Box<Progress>,
}

/// `template` with `{environment}`, `{written}` and `{removed}` filled in.
fn fill(template: &str, environment: &str, counts: Counts) -> String {
    template
        .replace("{environment}", environment)
        .replace("{written}", &counts.written.to_string())
        .replace("{removed}", &counts.removed.to_string())
}

/// The commit's subject and the summary line.
fn texts(prepared: &Prepared, counts: Counts) -> (String, String) {
    let environment = &prepared.connection.environment;
    let subject = match &prepared.title {
        CommitTitle::Given(title) => title.clone(),
        CommitTitle::Message(template) => fill(template, environment, counts),
    };
    (subject, fill(&prepared.summary, environment, counts))
}

/// The commit message (C6): the subject, a blank line, the summary, a blank line, the trailer.
pub fn commit_message(subject: &str, summary: &str, push_id: Uuid) -> String {
    format!("{subject}\n\n{summary}\n\n{TRAILER}: {push_id}")
}

/// The pull request's body (C7): the summary line, a blank line and `Kelta push <id>`.
pub fn pull_request_body(summary: &str, push_id: Uuid) -> String {
    format!("{summary}\n\nKelta push {push_id}")
}

/// `changes` as tree calls of at most `max_request_bytes` each; a single entry larger than that
/// is sent alone. Paths are `<tree path>/<relative>`, or `<relative>` for `.`.
pub fn batches(changes: &Changes, tree_path: &str, max_request_bytes: usize) -> Vec<Vec<TreeChange>> {
    // `{"base_tree":"<40 hex>","tree":[]}`.
    const ENVELOPE: usize = 56;
    let full = |relative: &str| {
        if tree_path == "." {
            relative.to_owned()
        } else {
            format!("{tree_path}/{relative}")
        }
    };
    let mut entries: Vec<(String, TreeChange)> = changes
        .written
        .iter()
        .map(|(relative, content)| {
            let path = full(relative);
            (
                path.clone(),
                TreeChange::Write {
                    path,
                    content: content.clone(),
                },
            )
        })
        .chain(changes.removed.iter().map(|relative| {
            let path = full(relative);
            (path.clone(), TreeChange::Remove { path })
        }))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut batches: Vec<Vec<TreeChange>> = Vec::new();
    let mut size = ENVELOPE;
    for (_, entry) in entries {
        let bytes = entry.request_bytes();
        match batches.last_mut() {
            Some(batch) if size.saturating_add(bytes) <= max_request_bytes => {
                batch.push(entry);
                size = size.saturating_add(bytes);
            }
            _ => {
                batches.push(vec![entry]);
                size = ENVELOPE.saturating_add(bytes);
            }
        }
    }
    batches
}

/// Runs one attempt. Every failure is a [`Code`] with the progress known; nothing returned holds
/// a GitHub answer's text or the token.
pub async fn run(client: &Client, host: &dyn PushHost, prepared: &Prepared) -> Result<Pushed, Failure> {
    let mut progress = Progress::default();
    match attempt(client, host, prepared, &mut progress).await {
        Ok(pushed) => Ok(pushed),
        Err(code) => Err(Failure {
            code,
            progress: Box::new(progress),
        }),
    }
}

/// Whether the save branch at `head` is ours (C7), recording a `pending` head as `commit`.
async fn owned(host: &dyn PushHost, branch: &str, head: &str) -> Result<(), Code> {
    let row = host.save_branch(branch).await?;
    if row.commit.as_deref() == Some(head) {
        return Ok(());
    }
    if row.pending.as_deref() == Some(head) {
        return host.record_commit(branch, head).await;
    }
    Err(Code::GitBranchMoved)
}

async fn attempt(
    client: &Client,
    host: &dyn PushHost,
    prepared: &Prepared,
    progress: &mut Progress,
) -> Result<Pushed, Code> {
    let connection = &prepared.connection;
    let save = connection.save_branch()?;
    let overlay = connection.overlay()?;
    progress.branch = Some(save.clone());
    if !connection.branch.is_empty() && connection.branch == save {
        return Err(Code::GitBranchConflict);
    }

    let repository = client.repository().await?;
    let base = connection.base_branch(&repository)?;
    progress.base_branch = Some(base.clone());
    if base == save {
        return Err(Code::GitBranchConflict);
    }
    if repository.visibility == Visibility::Public && !connection.allow_public_repository {
        return Err(Code::GitRepositoryPublic);
    }
    if !repository.push {
        return Err(Code::InsufficientAccess);
    }

    let base_commit = client.branch_head(&base).await?.ok_or(Code::GitBranchNotFound)?;
    progress.base_commit = Some(base_commit.clone());
    let root_tree = client.commit_tree(&base_commit).await?;
    let head = compare::listing(client, &root_tree, &connection.path, prepared.max_tree_entries).await?;
    let changes = compare::compare(&prepared.files, &head, &overlay);
    let counts = changes.counts();
    progress.counts = Some(counts);

    let save_head = client.branch_head(&save).await?;
    if let Some(head) = &save_head {
        owned(host, &save, head).await?;
    }
    let pushed = |outcome| Pushed {
        base_branch: base.clone(),
        base_commit: base_commit.clone(),
        branch: save.clone(),
        counts,
        outcome,
    };

    if changes.is_empty() {
        let mut closed_pull_request = None;
        if save_head.is_some()
            && let Some(number) = client.find_open_pull(&save, &base).await?
        {
            host.recheck().await?;
            client.close_pull(number).await?;
            closed_pull_request = Some(PullRequest {
                number,
                url: client.pull_request_url(number)?,
            });
        }
        return Ok(pushed(Outcome::NoChanges { closed_pull_request }));
    }

    host.recheck().await?;
    host.content_sent(progress).await?;
    let mut tree = root_tree;
    for batch in batches(&changes, &connection.path, prepared.max_request_bytes) {
        tree = client.create_tree(&tree, &batch).await?;
    }
    let (subject, summary) = texts(prepared, counts);
    let parents = match &save_head {
        Some(head) if *head != base_commit => vec![head.clone(), base_commit.clone()],
        _ => vec![base_commit.clone()],
    };
    let message = commit_message(&subject, &summary, prepared.push_id);
    let commit = client.create_commit(&message, &tree, &parents).await?;

    host.record_pending(&save, &commit).await?;
    match save_head {
        None => client.create_ref(&save, &commit).await?,
        Some(_) => client.update_ref(&save, &commit).await?,
    }
    progress.commit = Some(commit.clone());
    host.record_commit(&save, &commit).await?;

    let number = match client.find_open_pull(&save, &base).await? {
        Some(number) => number,
        None => {
            let body = pull_request_body(&summary, prepared.push_id);
            match client.create_pull(&subject, &save, &base, &body).await? {
                PullCreated::Created(number) => number,
                PullCreated::Exists => client
                    .find_open_pull(&save, &base)
                    .await?
                    .ok_or(Code::UnexpectedAnswer)?,
            }
        }
    };
    let pull_request = PullRequest {
        number,
        url: client.pull_request_url(number)?,
    };
    Ok(pushed(Outcome::Committed { commit, pull_request }))
}

#[cfg(test)]
mod tests;
