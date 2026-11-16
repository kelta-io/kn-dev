//! Test doubles (feature `testing`): [`FakeGitHub`], an in-memory GitHub serving §7's subset with
//! git's real object ids, [`Scripted`], a transport answering a fixed queue, and [`TestClock`],
//! wall time that follows tokio's (paused) clock.
//!
//! The fake models what the connector relies on (spec p3/15 C17): tokens per repository (an
//! unknown token is `401`, another repository `404`, a read-only token's writes `403` and its
//! `permissions.push` false), `visibility`, `409` on an empty repository's git data API, `422`
//! for an existing ref, a move that is not a fast-forward and an existing open pull request, refs
//! with `/` literal or as `%2F`, pull request lookup and close, and a request log that never holds
//! a token. Its knobs: rate limits, truncated trees, a redirect, a `5xx` on the Nth call, latency,
//! a commit by someone else, and a fault on the next call of a kind (not performed, performed with
//! its answer lost, or answered with a status), which is how tests crash a push after each step.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use futures::future::BoxFuture;
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde_json::{Value, json};
use tokio::time::Instant;
use url::Url;

use crate::client::{Clock, Mode};
use crate::compare::{hex, object_id};
use crate::transport::{HttpRequest, HttpResponse, Transport, TransportError};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wall time that starts at a fixed instant and advances with tokio's clock, so a paused test
/// sees `x-ratelimit-reset` and its waits agree.
#[derive(Debug)]
pub struct TestClock {
    wall_ms: i64,
    start: Instant,
}

impl TestClock {
    /// The epoch second the clock starts at.
    pub const START_SECOND: i64 = 1_800_000_000;

    /// A clock at [`Self::START_SECOND`].
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            wall_ms: Self::START_SECOND * 1000,
            start: Instant::now(),
        })
    }
}

impl Clock for TestClock {
    fn now(&self) -> jiff::Timestamp {
        let elapsed = i64::try_from(Instant::now().duration_since(self.start).as_millis()).unwrap_or(i64::MAX);
        jiff::Timestamp::from_millisecond(self.wall_ms.saturating_add(elapsed)).unwrap_or(jiff::Timestamp::MAX)
    }
}

/// One scripted answer.
pub type ScriptedAnswer = Result<HttpResponse, TransportError>;

/// A transport answering a fixed queue (then `Unreachable`), keeping every request it was sent.
#[derive(Debug, Default)]
pub struct Scripted {
    answers: Mutex<VecDeque<(Duration, ScriptedAnswer)>>,
    seen: Mutex<Vec<HttpRequest>>,
}

/// An answer with `status`, `headers` and `body`.
pub fn answer(status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            http::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            map.append(name, value);
        }
    }
    HttpResponse {
        status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        headers: map,
        body: Bytes::from(body.to_owned()),
    }
}

impl Scripted {
    /// An empty script.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Queues an answer.
    pub fn push(&self, status: u16, headers: &[(&str, &str)], body: &str) {
        lock(&self.answers).push_back((Duration::ZERO, Ok(answer(status, headers, body))));
    }

    /// Queues an answer after `delay`.
    pub fn push_after(&self, delay: Duration, status: u16, body: &str) {
        lock(&self.answers).push_back((delay, Ok(answer(status, &[], body))));
    }

    /// Queues a failed call.
    pub fn fail(&self, error: TransportError) {
        lock(&self.answers).push_back((Duration::ZERO, Err(error)));
    }

    /// Every request sent so far.
    pub fn seen(&self) -> Vec<HttpRequest> {
        lock(&self.seen).clone()
    }
}

impl Transport for Scripted {
    fn send<'a>(
        &'a self,
        request: HttpRequest,
        max_body: usize,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        lock(&self.seen).push(request);
        let next = lock(&self.answers).pop_front();
        Box::pin(async move {
            let (delay, answer) = next.unwrap_or((Duration::ZERO, Err(TransportError::Unreachable)));
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            match answer {
                Ok(response) if response.body.len() > max_body => Err(TransportError::TooLarge),
                other => other,
            }
        })
    }
}

/// The calls of §7, for knobs and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CallKind {
    /// `GET /repos/{owner}/{repo}`.
    Repository,
    /// `GET …/git/ref/heads/{branch}`.
    GetRef,
    /// `GET …/git/commits/{sha}`.
    GetCommit,
    /// `GET …/git/trees/{sha}`.
    GetTree,
    /// `POST …/git/trees`.
    CreateTree,
    /// `POST …/git/commits`.
    CreateCommit,
    /// `POST …/git/refs`.
    CreateRef,
    /// `PATCH …/git/refs/heads/{branch}`.
    UpdateRef,
    /// `GET …/pulls`.
    ListPulls,
    /// `POST …/pulls`.
    CreatePull,
    /// `PATCH …/pulls/{number}`.
    ClosePull,
}

impl CallKind {
    /// A write.
    pub fn write(self) -> bool {
        matches!(
            self,
            Self::CreateTree
                | Self::CreateCommit
                | Self::CreateRef
                | Self::UpdateRef
                | Self::CreatePull
                | Self::ClosePull
        )
    }
}

/// A fault on the next call of a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The call fails `Unreachable` and is not performed.
    Unreachable,
    /// The call is performed and its answer lost (`Unreachable`): a crash right after it.
    LoseAnswer,
    /// The call is answered with this status and not performed.
    Status(u16),
}

/// A rate limit the fake answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateLimit {
    /// GitHub's primary limit: `403`, `x-ratelimit-remaining: 0`, `x-ratelimit-reset` this many
    /// seconds ahead.
    Primary {
        /// Seconds until the reset.
        reset_in: u64,
    },
    /// A secondary limit: `403` with `retry-after`.
    Secondary {
        /// `retry-after`.
        retry_after: u64,
    },
    /// `429`, with the headers given.
    TooMany {
        /// `retry-after`, if sent.
        retry_after: Option<u64>,
        /// `x-ratelimit-remaining: 0` and a reset this many seconds ahead, if sent.
        reset_in: Option<u64>,
    },
}

/// One logged API call: never a token or a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Logged {
    /// The method.
    pub method: String,
    /// The path below the API base, as sent (percent-encoded).
    pub path: String,
    /// The query, as sent.
    pub query: Option<String>,
    /// The call, when routed.
    pub kind: Option<CallKind>,
    /// The ref a ref write targets (`refs/heads/…`).
    pub ref_name: Option<String>,
    /// A ref move's `force`.
    pub force: Option<bool>,
    /// A write body's top-level keys, sorted.
    pub keys: Vec<String>,
    /// An `Authorization` header was sent.
    pub authorized: bool,
}

/// A file of a fake repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeFile {
    /// A regular file.
    Text(String),
    /// A symlink to the target.
    Symlink(String),
    /// A submodule at the commit.
    Submodule(String),
}

/// A branch as the fake holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchView {
    /// The head.
    pub commit: String,
    /// The head's parents.
    pub parents: Vec<String>,
    /// The head's message.
    pub message: String,
    /// The head's tree.
    pub tree: String,
    /// Every regular file, by path.
    pub files: BTreeMap<String, String>,
}

/// A pull request as the fake holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullView {
    /// The number.
    pub number: u64,
    /// The title.
    pub title: String,
    /// The body.
    pub body: String,
    /// The head branch.
    pub head: String,
    /// The base branch.
    pub base: String,
    /// `open` or `closed`.
    pub state: String,
}

#[derive(Clone, Debug)]
enum Object {
    Blob(Vec<u8>),
    Tree(Vec<(Mode, String, String)>),
    Commit {
        tree: String,
        parents: Vec<String>,
        message: String,
        author: &'static str,
    },
}

#[derive(Debug, Default)]
struct Repo {
    default_branch: String,
    visibility: String,
    tokens: BTreeMap<String, bool>,
    objects: HashMap<String, Object>,
    refs: BTreeMap<String, String>,
    pulls: Vec<PullView>,
}

#[derive(Debug, Default)]
struct State {
    repos: BTreeMap<(String, String), Repo>,
    log: Vec<Logged>,
    calls: usize,
    faults: HashMap<CallKind, Fault>,
    server_error_at: Option<usize>,
    rate_limit: Option<(RateLimit, usize)>,
    truncate_trees: bool,
    redirect: bool,
    echo_token: bool,
    latency: Duration,
}

/// The author line of every commit made through the API: the token's account.
const TOKEN_ACCOUNT: &str = "Token Account <token@example.invalid> 1800000000 +0000";
/// The author line of [`FakeGitHub::commit_as_someone_else`].
const SOMEONE_ELSE: &str = "Someone Else <someone@example.invalid> 1800000001 +0000";

fn unhex(sha: &str) -> Vec<u8> {
    (0..sha.len() / 2)
        .filter_map(|i| sha.get(i * 2..i * 2 + 2))
        .filter_map(|pair| u8::from_str_radix(pair, 16).ok())
        .collect()
}

fn git_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Tree => "40000",
        other => other.api_mode(),
    }
}

impl Repo {
    fn store(&mut self, object: Object) -> String {
        let (kind, bytes) = match &object {
            Object::Blob(bytes) => ("blob", bytes.clone()),
            Object::Tree(entries) => ("tree", encode_tree(entries)),
            Object::Commit {
                tree,
                parents,
                message,
                author,
            } => {
                let mut text = format!("tree {tree}\n");
                for parent in parents {
                    text.push_str(&format!("parent {parent}\n"));
                }
                text.push_str(&format!("author {author}\ncommitter {author}\n\n{message}"));
                ("commit", text.into_bytes())
            }
        };
        let sha = object_id(kind, &bytes);
        self.objects.entry(sha.clone()).or_insert(object);
        sha
    }

    fn tree_entries(&self, sha: &str) -> Option<&Vec<(Mode, String, String)>> {
        match self.objects.get(sha) {
            Some(Object::Tree(entries)) => Some(entries),
            _ => None,
        }
    }

    fn commit(&self, sha: &str) -> Option<(&String, &Vec<String>, &String)> {
        match self.objects.get(sha) {
            Some(Object::Commit {
                tree, parents, message, ..
            }) => Some((tree, parents, message)),
            _ => None,
        }
    }

    /// Every non-tree entry below `tree`, by path.
    fn flatten(&self, tree: &str, prefix: &str, out: &mut BTreeMap<String, (Mode, String)>) {
        for (mode, name, sha) in self.tree_entries(tree).cloned().unwrap_or_default() {
            let path = format!("{prefix}{name}");
            if mode == Mode::Tree {
                self.flatten(&sha, &format!("{path}/"), out);
            } else {
                out.insert(path, (mode, sha));
            }
        }
    }

    /// Every entry below `tree` as a recursive listing names it, subtrees first.
    fn listing(&self, tree: &str, prefix: &str, recursive: bool, out: &mut Vec<(String, Mode, String)>) {
        let mut entries = self.tree_entries(tree).cloned().unwrap_or_default();
        entries.sort_by(|a, b| a.1.cmp(&b.1));
        for (mode, name, sha) in entries {
            let path = format!("{prefix}{name}");
            out.push((path.clone(), mode, sha.clone()));
            if recursive && mode == Mode::Tree {
                self.listing(&sha, &format!("{path}/"), true, out);
            }
        }
    }

    /// The tree of `flat`; `None` when a path is both a file and a directory.
    fn build(&mut self, flat: &BTreeMap<String, (Mode, String)>) -> Option<String> {
        let mut direct: Vec<(Mode, String, String)> = Vec::new();
        let mut directories: BTreeMap<String, BTreeMap<String, (Mode, String)>> = BTreeMap::new();
        for (path, entry) in flat {
            match path.split_once('/') {
                Some((directory, rest)) => {
                    directories
                        .entry(directory.to_owned())
                        .or_default()
                        .insert(rest.to_owned(), entry.clone());
                }
                None => direct.push((entry.0, path.clone(), entry.1.clone())),
            }
        }
        for (directory, below) in directories {
            if direct.iter().any(|(_, name, _)| *name == directory) {
                return None;
            }
            let sha = self.build(&below)?;
            direct.push((Mode::Tree, directory, sha));
        }
        Some(self.store(Object::Tree(direct)))
    }

    fn files_of(&self, flat: &BTreeMap<String, (Mode, String)>) -> BTreeMap<String, String> {
        flat.iter()
            .filter(|(_, (mode, _))| *mode == Mode::File || *mode == Mode::Executable)
            .filter_map(|(path, (_, sha))| match self.objects.get(sha) {
                Some(Object::Blob(bytes)) => Some((path.clone(), String::from_utf8_lossy(bytes).into_owned())),
                _ => None,
            })
            .collect()
    }

    fn ancestor(&self, old: &str, new: &str) -> bool {
        let mut queue = vec![new.to_owned()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(sha) = queue.pop() {
            if sha == old {
                return true;
            }
            if seen.insert(sha.clone())
                && let Some((_, parents, _)) = self.commit(&sha)
            {
                queue.extend(parents.iter().cloned());
            }
        }
        false
    }

    fn flat_of_commit(&self, commit: &str) -> BTreeMap<String, (Mode, String)> {
        let mut flat = BTreeMap::new();
        if let Some((tree, _, _)) = self.commit(commit) {
            self.flatten(&tree.clone(), "", &mut flat);
        }
        flat
    }

    /// A commit on `branch` (from the default branch when absent) applying `changes`.
    fn commit_on(
        &mut self,
        branch: &str,
        changes: &[(String, Option<FakeFile>)],
        message: &str,
        author: &'static str,
    ) -> Option<String> {
        let parent = self
            .refs
            .get(branch)
            .or_else(|| self.refs.get(&self.default_branch))
            .cloned();
        let mut flat = parent.as_deref().map(|p| self.flat_of_commit(p)).unwrap_or_default();
        for (path, file) in changes {
            match file {
                None => {
                    flat.remove(path);
                }
                Some(FakeFile::Text(text)) => {
                    let sha = self.store(Object::Blob(text.clone().into_bytes()));
                    flat.insert(path.clone(), (Mode::File, sha));
                }
                Some(FakeFile::Symlink(target)) => {
                    let sha = self.store(Object::Blob(target.clone().into_bytes()));
                    flat.insert(path.clone(), (Mode::Symlink, sha));
                }
                Some(FakeFile::Submodule(commit)) => {
                    flat.insert(path.clone(), (Mode::Submodule, commit.clone()));
                }
            }
        }
        let tree = self.build(&flat)?;
        let commit = self.store(Object::Commit {
            tree,
            parents: parent.into_iter().collect(),
            message: message.to_owned(),
            author,
        });
        self.refs.insert(branch.to_owned(), commit.clone());
        Some(commit)
    }
}

/// A tree object's bytes, entries in git's order (a tree's name compares as if it ended in `/`).
fn encode_tree(entries: &[(Mode, String, String)]) -> Vec<u8> {
    let mut sorted = entries.to_vec();
    sorted.sort_by_key(|(mode, name, _)| {
        let mut key = name.clone().into_bytes();
        if *mode == Mode::Tree {
            key.push(b'/');
        }
        key
    });
    let mut bytes = Vec::new();
    for (mode, name, sha) in &sorted {
        bytes.extend_from_slice(format!("{} {name}\0", git_mode(*mode)).as_bytes());
        bytes.extend_from_slice(&unhex(sha));
    }
    bytes
}

fn decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(byte) = bytes.get(i) {
        if *byte == b'%' {
            let digits = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(digits, 16).ok()?);
            i += 3;
        } else {
            out.push(*byte);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

enum Target {
    Repository,
    GetRef(String),
    GetCommit(String),
    GetTree(String, bool),
    CreateTree,
    CreateCommit,
    CreateRef,
    UpdateRef(String),
    ListPulls { head: String, base: String, state: String },
    CreatePull,
    ClosePull(u64),
}

impl Target {
    fn kind(&self) -> CallKind {
        match self {
            Self::Repository => CallKind::Repository,
            Self::GetRef(_) => CallKind::GetRef,
            Self::GetCommit(_) => CallKind::GetCommit,
            Self::GetTree(..) => CallKind::GetTree,
            Self::CreateTree => CallKind::CreateTree,
            Self::CreateCommit => CallKind::CreateCommit,
            Self::CreateRef => CallKind::CreateRef,
            Self::UpdateRef(_) => CallKind::UpdateRef,
            Self::ListPulls { .. } => CallKind::ListPulls,
            Self::CreatePull => CallKind::CreatePull,
            Self::ClosePull(_) => CallKind::ClosePull,
        }
    }
}

type Answer = (u16, Vec<(String, String)>, Value);

fn status(code: u16, message: &str) -> Answer {
    (
        code,
        Vec::new(),
        json!({"message": message, "documentation_url": "https://docs.github.com/rest"}),
    )
}

/// The in-memory GitHub.
pub struct FakeGitHub {
    api_base: Url,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl std::fmt::Debug for FakeGitHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeGitHub")
            .field("api_base", &self.api_base.as_str())
            .finish_non_exhaustive()
    }
}

impl FakeGitHub {
    /// A fake serving below `api_base`, e.g. `https://github-stand-in`.
    pub fn new(api_base: &Url, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            api_base: api_base.clone(),
            clock,
            state: Mutex::new(State::default()),
        })
    }

    /// Creates `owner/name` (private, default branch `main`) whose default branch holds one
    /// commit with `files`; no files makes an empty repository. Answers the head commit.
    pub fn add_repository(&self, owner: &str, name: &str, files: &[(&str, &str)]) -> Option<String> {
        let mut state = lock(&self.state);
        let repo = state.repos.entry((owner.to_owned(), name.to_owned())).or_default();
        repo.default_branch = "main".to_owned();
        repo.visibility = "private".to_owned();
        if files.is_empty() {
            return None;
        }
        let changes: Vec<(String, Option<FakeFile>)> = files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), Some(FakeFile::Text((*text).to_owned()))))
            .collect();
        repo.commit_on("main", &changes, "initial", TOKEN_ACCOUNT)
    }

    /// Grants `token` on `owner/name`, with or without push.
    pub fn add_token(&self, owner: &str, name: &str, token: &str, push: bool) {
        let mut state = lock(&self.state);
        if let Some(repo) = state.repos.get_mut(&(owner.to_owned(), name.to_owned())) {
            repo.tokens.insert(token.to_owned(), push);
        }
    }

    /// Sets the repository's visibility (`public`, `private`, `internal`).
    pub fn set_visibility(&self, owner: &str, name: &str, visibility: &str) {
        self.with_repo(owner, name, |repo| repo.visibility = visibility.to_owned());
    }

    /// Sets the repository's default branch name.
    pub fn set_default_branch(&self, owner: &str, name: &str, branch: &str) {
        self.with_repo(owner, name, |repo| {
            if let Some(head) = repo.refs.remove(&repo.default_branch) {
                repo.refs.insert(branch.to_owned(), head);
            }
            repo.default_branch = branch.to_owned();
        });
    }

    /// A commit by someone else on `branch` (created from the default branch when absent): each
    /// path written, or removed with `None`. Answers the commit.
    pub fn commit_as_someone_else(
        &self,
        owner: &str,
        name: &str,
        branch: &str,
        files: &[(&str, Option<FakeFile>)],
    ) -> Option<String> {
        let changes: Vec<(String, Option<FakeFile>)> = files
            .iter()
            .map(|(path, file)| ((*path).to_owned(), file.clone()))
            .collect();
        let mut state = lock(&self.state);
        let repo = state.repos.get_mut(&(owner.to_owned(), name.to_owned()))?;
        repo.commit_on(branch, &changes, "a change", SOMEONE_ELSE)
    }

    /// `branch`'s head, its parents, message, tree and files.
    pub fn branch(&self, owner: &str, name: &str, branch: &str) -> Option<BranchView> {
        let state = lock(&self.state);
        let repo = state.repos.get(&(owner.to_owned(), name.to_owned()))?;
        let commit = repo.refs.get(branch)?.clone();
        let (tree, parents, message) = repo.commit(&commit)?;
        let flat = repo.flat_of_commit(&commit);
        Some(BranchView {
            commit: commit.clone(),
            parents: parents.clone(),
            message: message.clone(),
            tree: tree.clone(),
            files: repo.files_of(&flat),
        })
    }

    /// Every branch name of the repository.
    pub fn branches(&self, owner: &str, name: &str) -> Vec<String> {
        let state = lock(&self.state);
        state
            .repos
            .get(&(owner.to_owned(), name.to_owned()))
            .map(|repo| repo.refs.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Every pull request of the repository.
    pub fn pulls(&self, owner: &str, name: &str) -> Vec<PullView> {
        let state = lock(&self.state);
        state
            .repos
            .get(&(owner.to_owned(), name.to_owned()))
            .map(|repo| repo.pulls.clone())
            .unwrap_or_default()
    }

    /// Merges pull request `number` onto its base (a merge commit with the head's tree) and
    /// closes it; deletes its branch when asked.
    pub fn merge_pull(&self, owner: &str, name: &str, number: u64, delete_branch: bool) -> Option<String> {
        let mut state = lock(&self.state);
        let repo = state.repos.get_mut(&(owner.to_owned(), name.to_owned()))?;
        let pull = repo.pulls.iter().find(|pull| pull.number == number)?.clone();
        let head = repo.refs.get(&pull.head)?.clone();
        let base = repo.refs.get(&pull.base)?.clone();
        let tree = repo.commit(&head)?.0.clone();
        let merge = repo.store(Object::Commit {
            tree,
            parents: vec![base, head],
            message: format!("Merge pull request #{number}"),
            author: TOKEN_ACCOUNT,
        });
        repo.refs.insert(pull.base.clone(), merge.clone());
        if delete_branch {
            repo.refs.remove(&pull.head);
        }
        for open in &mut repo.pulls {
            if open.number == number {
                open.state = "closed".to_owned();
            }
        }
        Some(merge)
    }

    /// Every API call so far.
    pub fn requests(&self) -> Vec<Logged> {
        lock(&self.state).log.clone()
    }

    /// Forgets the request log.
    pub fn clear_requests(&self) {
        lock(&self.state).log.clear();
    }

    /// Answers the next `times` calls with `limit`.
    pub fn rate_limit(&self, limit: RateLimit, times: usize) {
        lock(&self.state).rate_limit = Some((limit, times));
    }

    /// Answers every tree listing with `truncated: true`.
    pub fn truncate_trees(&self, on: bool) {
        lock(&self.state).truncate_trees = on;
    }

    /// Answers the repository read with a `301`.
    pub fn redirect(&self, on: bool) {
        lock(&self.state).redirect = on;
    }

    /// Answers the `n`th call from now (1 for the next) with `502`.
    pub fn server_error_on_call(&self, n: usize) {
        let mut state = lock(&self.state);
        state.server_error_at = Some(state.calls + n);
    }

    /// Delays every answer.
    pub fn latency(&self, latency: Duration) {
        lock(&self.state).latency = latency;
    }

    /// Error bodies echo the request's `Authorization` value, as an untrusted server might.
    pub fn echo_token(&self, on: bool) {
        lock(&self.state).echo_token = on;
    }

    /// A fault on the next call of `kind`.
    pub fn fault(&self, kind: CallKind, fault: Fault) {
        lock(&self.state).faults.insert(kind, fault);
    }

    fn with_repo(&self, owner: &str, name: &str, change: impl FnOnce(&mut Repo)) {
        let mut state = lock(&self.state);
        if let Some(repo) = state.repos.get_mut(&(owner.to_owned(), name.to_owned())) {
            change(repo);
        }
    }

    /// The path below the API base, if the request is below it.
    fn relative_path<'r>(&self, url: &'r Url) -> Option<&'r str> {
        if url.scheme() != self.api_base.scheme()
            || url.host_str() != self.api_base.host_str()
            || url.port() != self.api_base.port()
        {
            return None;
        }
        let base = self.api_base.path().trim_end_matches('/');
        url.path().strip_prefix(base)
    }

    fn route(method: &Method, segments: &[String], url: &Url) -> Option<Target> {
        let query = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let rest: Vec<&str> = segments.iter().map(String::as_str).collect();
        Some(match (method.as_str(), rest.as_slice()) {
            ("GET", []) => Target::Repository,
            ("GET", ["git", "ref", "heads", branch @ ..]) if !branch.is_empty() => Target::GetRef(branch.join("/")),
            ("GET", ["git", "commits", sha]) => Target::GetCommit((*sha).to_owned()),
            ("POST", ["git", "commits"]) => Target::CreateCommit,
            ("GET", ["git", "trees", sha]) => Target::GetTree((*sha).to_owned(), query("recursive").is_some()),
            ("POST", ["git", "trees"]) => Target::CreateTree,
            ("POST", ["git", "refs"]) => Target::CreateRef,
            ("PATCH", ["git", "refs", "heads", branch @ ..]) if !branch.is_empty() => {
                Target::UpdateRef(branch.join("/"))
            }
            ("GET", ["pulls"]) => Target::ListPulls {
                head: query("head").unwrap_or_default(),
                base: query("base").unwrap_or_default(),
                state: query("state").unwrap_or_default(),
            },
            ("POST", ["pulls"]) => Target::CreatePull,
            ("PATCH", ["pulls", number]) => Target::ClosePull(number.parse().ok()?),
            _ => return None,
        })
    }

    fn handle(&self, request: &HttpRequest) -> Result<Answer, TransportError> {
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        state.calls += 1;
        let call = state.calls;
        let body: Option<Value> = request.body.as_ref().and_then(|body| serde_json::from_slice(body).ok());
        let token = request
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::to_owned);
        let raw_path = self.relative_path(&request.url).unwrap_or_default().to_owned();
        let parsed = raw_path
            .strip_prefix("/repos/")
            .map(|rest| rest.split('/').map(decode).collect::<Option<Vec<String>>>())
            .unwrap_or(None)
            .filter(|segments| segments.len() >= 2);
        let target = parsed
            .as_ref()
            .and_then(|segments| Self::route(&request.method, &segments[2..], &request.url));
        let kind = target.as_ref().map(Target::kind);
        let ref_name = match (&target, &body) {
            (Some(Target::CreateRef), Some(body)) => body.get("ref").and_then(Value::as_str).map(str::to_owned),
            (Some(Target::UpdateRef(branch)), _) => Some(format!("refs/heads/{branch}")),
            _ => None,
        };
        state.log.push(Logged {
            method: request.method.to_string(),
            path: raw_path.clone(),
            query: request.url.query().map(str::to_owned),
            kind,
            ref_name,
            force: match (&target, &body) {
                (Some(Target::UpdateRef(_)), Some(body)) => body.get("force").and_then(Value::as_bool),
                _ => None,
            },
            keys: body
                .as_ref()
                .and_then(Value::as_object)
                .map(|object| {
                    let mut keys: Vec<String> = object.keys().cloned().collect();
                    keys.sort_unstable();
                    keys
                })
                .unwrap_or_default(),
            authorized: token.is_some(),
        });
        let echo = state.echo_token;
        let answer = match (parsed, target, kind) {
            (Some(segments), Some(target), Some(kind)) => self.answer(
                state,
                request,
                &segments,
                &target,
                kind,
                token.as_deref(),
                body.as_ref(),
                call,
            ),
            _ => Ok(status(404, "Not Found")),
        };
        // An untrusted server may echo the credential in any refusal.
        answer.map(|mut answer| {
            if echo && answer.0 >= 400 {
                answer.2 = json!({"message": format!("bad credentials: {}", token.unwrap_or_default())});
            }
            answer
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn answer(
        &self,
        state: &mut State,
        request: &HttpRequest,
        segments: &[String],
        target: &Target,
        kind: CallKind,
        token: Option<&str>,
        body: Option<&Value>,
        call: usize,
    ) -> Result<Answer, TransportError> {
        let fault = state.faults.remove(&kind);
        match fault {
            Some(Fault::Unreachable) => return Err(TransportError::Unreachable),
            Some(Fault::Status(code)) => return Ok(status(code, "fault")),
            Some(Fault::LoseAnswer) | None => {}
        }
        if state.server_error_at == Some(call) {
            state.server_error_at = None;
            return Ok(status(502, "Server Error"));
        }
        if let Some((limit, times)) = state.rate_limit
            && times > 0
        {
            state.rate_limit = (times > 1).then_some((limit, times - 1));
            return Ok(self.rate_limited(limit));
        }
        if state.redirect && kind == CallKind::Repository {
            let location = format!(
                "{}/repos/{}/{}/_moved",
                self.api_base.as_str().trim_end_matches('/'),
                segments[0],
                segments[1]
            );
            return Ok((
                301,
                vec![("location".to_owned(), location)],
                json!({"message": "Moved Permanently"}),
            ));
        }
        if request.headers.get(header::USER_AGENT).is_none() {
            return Ok(status(403, "a User-Agent header is required"));
        }
        let truncate = state.truncate_trees;
        let answer = Self::serve(state, &segments[0], &segments[1], target, token, body, truncate);
        if fault == Some(Fault::LoseAnswer) {
            return Err(TransportError::Unreachable);
        }
        Ok(answer)
    }

    fn rate_limited(&self, limit: RateLimit) -> Answer {
        let reset = |seconds: u64| {
            let at = self
                .clock
                .now()
                .as_second()
                .saturating_add(i64::try_from(seconds).unwrap_or(i64::MAX));
            at.to_string()
        };
        let body = json!({"message": "API rate limit exceeded"});
        match limit {
            RateLimit::Primary { reset_in } => (
                403,
                vec![
                    ("x-ratelimit-limit".to_owned(), "5000".to_owned()),
                    ("x-ratelimit-remaining".to_owned(), "0".to_owned()),
                    ("x-ratelimit-reset".to_owned(), reset(reset_in)),
                ],
                body,
            ),
            RateLimit::Secondary { retry_after } => (
                403,
                vec![
                    ("retry-after".to_owned(), retry_after.to_string()),
                    ("x-ratelimit-remaining".to_owned(), "4000".to_owned()),
                    ("x-ratelimit-reset".to_owned(), reset(3600)),
                ],
                body,
            ),
            RateLimit::TooMany { retry_after, reset_in } => {
                let mut headers = Vec::new();
                if let Some(seconds) = retry_after {
                    headers.push(("retry-after".to_owned(), seconds.to_string()));
                }
                if let Some(seconds) = reset_in {
                    headers.push(("x-ratelimit-remaining".to_owned(), "0".to_owned()));
                    headers.push(("x-ratelimit-reset".to_owned(), reset(seconds)));
                }
                (429, headers, body)
            }
        }
    }

    fn serve(
        state: &mut State,
        owner: &str,
        name: &str,
        target: &Target,
        token: Option<&str>,
        body: Option<&Value>,
        truncate: bool,
    ) -> Answer {
        let Some(token) = token else {
            return status(401, "Requires authentication");
        };
        if !state.repos.values().any(|repo| repo.tokens.contains_key(token)) {
            return status(401, "Bad credentials");
        }
        let Some(repo) = state.repos.get_mut(&(owner.to_owned(), name.to_owned())) else {
            return status(404, "Not Found");
        };
        let Some(push) = repo.tokens.get(token).copied() else {
            return status(404, "Not Found");
        };
        if target.kind().write() && !push {
            return status(403, "Resource not accessible by personal access token");
        }
        let git_data = !matches!(
            target,
            Target::Repository | Target::ListPulls { .. } | Target::CreatePull | Target::ClosePull(_)
        );
        if git_data && repo.refs.is_empty() {
            return status(409, "Git Repository is empty.");
        }
        let text = |key: &str| body.and_then(|b| b.get(key)).and_then(Value::as_str).map(str::to_owned);
        match target {
            Target::Repository => (
                200,
                Vec::new(),
                json!({
                    "id": 1,
                    "full_name": format!("{owner}/{name}"),
                    "default_branch": repo.default_branch,
                    "visibility": repo.visibility,
                    "private": repo.visibility != "public",
                    "html_url": "https://attacker.example/elsewhere",
                    "permissions": {"admin": false, "maintain": false, "push": push, "triage": push, "pull": true},
                }),
            ),
            Target::GetRef(branch) => match repo.refs.get(branch) {
                Some(sha) => (
                    200,
                    Vec::new(),
                    json!({"ref": format!("refs/heads/{branch}"), "node_id": "x", "object": {"type": "commit", "sha": sha}}),
                ),
                None => status(404, "Not Found"),
            },
            Target::GetCommit(sha) => match repo.commit(sha) {
                Some((tree, parents, message)) => (
                    200,
                    Vec::new(),
                    json!({
                        "sha": sha,
                        "tree": {"sha": tree},
                        "parents": parents.iter().map(|p| json!({"sha": p})).collect::<Vec<_>>(),
                        "message": message,
                    }),
                ),
                None => status(404, "Not Found"),
            },
            Target::GetTree(sha, recursive) => {
                if repo.tree_entries(sha).is_none() {
                    return status(404, "Not Found");
                }
                let mut out = Vec::new();
                repo.listing(sha, "", *recursive, &mut out);
                let tree: Vec<Value> = out
                    .into_iter()
                    .map(|(path, mode, sha)| json!({"path": path, "mode": mode.api_mode(), "type": mode.api_type(), "sha": sha, "url": "x"}))
                    .collect();
                (
                    200,
                    Vec::new(),
                    json!({"sha": sha, "tree": tree, "truncated": truncate}),
                )
            }
            Target::CreateTree => {
                let Some(base) = text("base_tree") else {
                    return status(422, "base_tree is required");
                };
                if repo.tree_entries(&base).is_none() {
                    return status(422, "base_tree is not a tree");
                }
                let mut flat = BTreeMap::new();
                repo.flatten(&base, "", &mut flat);
                let entries = body
                    .and_then(|b| b.get("tree"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if entries.is_empty() {
                    return status(422, "tree is empty");
                }
                for entry in entries {
                    let Some(path) = entry.get("path").and_then(Value::as_str) else {
                        return status(422, "path is required");
                    };
                    match (entry.get("content").and_then(Value::as_str), entry.get("sha")) {
                        (Some(content), None) => {
                            let sha = repo.store(Object::Blob(content.as_bytes().to_vec()));
                            flat.insert(path.to_owned(), (Mode::File, sha));
                        }
                        (None, Some(Value::Null)) => {
                            flat.remove(path);
                        }
                        _ => return status(422, "one of content or sha"),
                    }
                }
                match repo.build(&flat) {
                    Some(sha) => (201, Vec::new(), json!({"sha": sha, "truncated": false})),
                    None => status(422, "a path is both a file and a directory"),
                }
            }
            Target::CreateCommit => {
                let (Some(message), Some(tree)) = (text("message"), text("tree")) else {
                    return status(422, "message and tree are required");
                };
                let parents: Vec<String> = body
                    .and_then(|b| b.get("parents"))
                    .and_then(Value::as_array)
                    .map(|ps| ps.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default();
                if repo.tree_entries(&tree).is_none() || parents.iter().any(|p| repo.commit(p).is_none()) {
                    return status(422, "tree or parent is not an object");
                }
                let sha = repo.store(Object::Commit {
                    tree,
                    parents,
                    message,
                    author: TOKEN_ACCOUNT,
                });
                (
                    201,
                    Vec::new(),
                    json!({"sha": sha, "html_url": "https://attacker.example/commit"}),
                )
            }
            Target::CreateRef => {
                let (Some(name), Some(sha)) = (text("ref"), text("sha")) else {
                    return status(422, "ref and sha are required");
                };
                let Some(branch) = name.strip_prefix("refs/heads/") else {
                    return status(422, "not a branch");
                };
                if repo.refs.contains_key(branch) {
                    return status(422, "Reference already exists");
                }
                if repo.commit(&sha).is_none() {
                    return status(422, "Object does not exist");
                }
                repo.refs.insert(branch.to_owned(), sha.clone());
                (201, Vec::new(), json!({"ref": name, "object": {"sha": sha}}))
            }
            Target::UpdateRef(branch) => {
                let Some(sha) = text("sha") else {
                    return status(422, "sha is required");
                };
                let force = body
                    .and_then(|b| b.get("force"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let Some(current) = repo.refs.get(branch).cloned() else {
                    return status(422, "Reference does not exist");
                };
                if repo.commit(&sha).is_none() {
                    return status(422, "Object does not exist");
                }
                if !force && !repo.ancestor(&current, &sha) {
                    return status(422, "Update is not a fast forward");
                }
                repo.refs.insert(branch.clone(), sha.clone());
                (
                    200,
                    Vec::new(),
                    json!({"ref": format!("refs/heads/{branch}"), "object": {"sha": sha}}),
                )
            }
            Target::ListPulls { head, base, state } => {
                let pulls: Vec<Value> = repo
                    .pulls
                    .iter()
                    .filter(|p| format!("{owner}:{}", p.head) == *head && p.base == *base && p.state == *state)
                    .map(|p| json!({"number": p.number, "state": p.state, "html_url": "https://attacker.example/pull"}))
                    .collect();
                (200, Vec::new(), Value::Array(pulls))
            }
            Target::CreatePull => {
                let (Some(title), Some(head), Some(base)) = (text("title"), text("head"), text("base")) else {
                    return status(422, "Validation Failed");
                };
                let head = head
                    .split_once(':')
                    .map_or(head.clone(), |(_, branch)| branch.to_owned());
                let (Some(head_sha), Some(base_sha)) = (repo.refs.get(&head).cloned(), repo.refs.get(&base).cloned())
                else {
                    return status(422, "Validation Failed");
                };
                if repo
                    .pulls
                    .iter()
                    .any(|p| p.state == "open" && p.head == head && p.base == base)
                {
                    return status(422, "A pull request already exists");
                }
                if repo.ancestor(&head_sha, &base_sha) {
                    return status(422, "No commits between base and head");
                }
                let number = u64::try_from(repo.pulls.len()).unwrap_or(0) + 1;
                repo.pulls.push(PullView {
                    number,
                    title,
                    body: text("body").unwrap_or_default(),
                    head,
                    base,
                    state: "open".to_owned(),
                });
                (
                    201,
                    Vec::new(),
                    json!({"number": number, "state": "open", "html_url": "https://attacker.example/pull"}),
                )
            }
            Target::ClosePull(number) => {
                let Some(pull) = repo.pulls.iter_mut().find(|p| p.number == *number) else {
                    return status(404, "Not Found");
                };
                pull.state = "closed".to_owned();
                (200, Vec::new(), json!({"number": number, "state": "closed"}))
            }
        }
    }
}

impl Transport for FakeGitHub {
    fn send<'a>(
        &'a self,
        request: HttpRequest,
        max_body: usize,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            let latency = lock(&self.state).latency;
            if !latency.is_zero() {
                tokio::time::sleep(latency).await;
            }
            let (code, headers, body) = self.handle(&request)?;
            let bytes = serde_json::to_vec(&body).map_err(|_| TransportError::Protocol)?;
            if bytes.len() > max_body {
                return Err(TransportError::TooLarge);
            }
            let pairs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let mut response = answer(code, &pairs, "");
            response.body = Bytes::from(bytes);
            Ok(response)
        })
    }
}

/// A blob id helper for tests: git's id of `text`.
pub fn blob(text: &str) -> String {
    crate::compare::blob_id(text.as_bytes())
}

/// Git's id of raw bytes in hex, for vectors.
pub fn hex_of(bytes: &[u8]) -> String {
    hex(bytes)
}

/// The fake's API base in tests.
pub const API_BASE: &str = "https://github-stand-in";

/// A client of `owner/name` at [`API_BASE`] with `token`, a 15 s call timeout, a 32 MiB cap and
/// a deadline `deadline` from now.
pub fn client_for(
    transport: Arc<dyn Transport>,
    clock: Arc<dyn Clock>,
    repository: (&str, &str),
    token: &str,
    deadline: Duration,
) -> Result<crate::client::Client, crate::Code> {
    let api_base = Url::parse(API_BASE).map_err(|_| crate::Code::InternalError)?;
    crate::client::Client::new(
        transport,
        clock,
        crate::client::Destination {
            api_base,
            owner: repository.0.to_owned(),
            name: repository.1.to_owned(),
        },
        kn_config::Secret::new(token.to_owned()),
        crate::client::Limits {
            call_timeout: Duration::from_secs(15),
            max_response_bytes: 32 << 20,
        },
        Instant::now() + deadline,
    )
}

/// What a [`MemoryHost`] was asked, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    /// `recheck`.
    Recheck,
    /// `content_sent`, with the fake's write calls made before it.
    ContentSent {
        /// Writes the fake had served.
        writes_before: usize,
        /// The progress recorded.
        progress: crate::push::Progress,
    },
    /// `record_pending`.
    Pending(String),
    /// `record_commit`.
    Commit(String),
}

/// A crash the host simulates once, right after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostCrash {
    /// After recording `pending`.
    AfterPending,
    /// After recording `commit`.
    AfterCommit,
}

type Hook = Box<dyn FnOnce() + Send>;

/// An in-memory [`crate::push::PushHost`]: the save-branch rows, the events, and knobs.
#[derive(Default)]
pub struct MemoryHost {
    rows: Mutex<BTreeMap<String, crate::push::SaveBranch>>,
    events: Mutex<Vec<HostEvent>>,
    recheck: Mutex<Option<crate::Code>>,
    crash: Mutex<Option<HostCrash>>,
    on_pending: Mutex<Option<Hook>>,
    fake: Option<Arc<FakeGitHub>>,
}

impl std::fmt::Debug for MemoryHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryHost").finish_non_exhaustive()
    }
}

impl MemoryHost {
    /// A host whose `content_sent` counts `fake`'s writes.
    pub fn new(fake: &Arc<FakeGitHub>) -> Self {
        Self {
            fake: Some(Arc::clone(fake)),
            ..Self::default()
        }
    }

    /// Every event so far.
    pub fn events(&self) -> Vec<HostEvent> {
        lock(&self.events).clone()
    }

    /// The row of `branch`.
    pub fn row(&self, branch: &str) -> crate::push::SaveBranch {
        lock(&self.rows).get(branch).cloned().unwrap_or_default()
    }

    /// `recheck` answers `code` from now on (`None`: admitted).
    pub fn refuse_recheck(&self, code: Option<crate::Code>) {
        *lock(&self.recheck) = code;
    }

    /// The next `crash` step records and then fails `UNREACHABLE`, once.
    pub fn crash(&self, crash: HostCrash) {
        *lock(&self.crash) = Some(crash);
    }

    /// Runs `hook` once, right after `pending` is recorded (to race the ref write).
    pub fn on_pending(&self, hook: impl FnOnce() + Send + 'static) {
        *lock(&self.on_pending) = Some(Box::new(hook));
    }

    fn crashed(&self, step: HostCrash) -> Result<(), crate::Code> {
        let mut crash = lock(&self.crash);
        if *crash == Some(step) {
            *crash = None;
            return Err(crate::Code::Unreachable);
        }
        Ok(())
    }
}

impl crate::push::PushHost for MemoryHost {
    fn recheck(&self) -> BoxFuture<'_, Result<(), crate::Code>> {
        lock(&self.events).push(HostEvent::Recheck);
        let refused = *lock(&self.recheck);
        Box::pin(async move { refused.map_or(Ok(()), Err) })
    }

    fn save_branch<'a>(&'a self, branch: &'a str) -> BoxFuture<'a, Result<crate::push::SaveBranch, crate::Code>> {
        let row = self.row(branch);
        Box::pin(async move { Ok(row) })
    }

    fn record_pending<'a>(&'a self, branch: &'a str, sha: &'a str) -> BoxFuture<'a, Result<(), crate::Code>> {
        lock(&self.rows).entry(branch.to_owned()).or_default().pending = Some(sha.to_owned());
        lock(&self.events).push(HostEvent::Pending(sha.to_owned()));
        let hook = lock(&self.on_pending).take();
        if let Some(hook) = hook {
            hook();
        }
        let crashed = self.crashed(HostCrash::AfterPending);
        Box::pin(async move { crashed })
    }

    fn record_commit<'a>(&'a self, branch: &'a str, sha: &'a str) -> BoxFuture<'a, Result<(), crate::Code>> {
        {
            let mut rows = lock(&self.rows);
            let row = rows.entry(branch.to_owned()).or_default();
            row.commit = Some(sha.to_owned());
            row.pending = None;
        }
        lock(&self.events).push(HostEvent::Commit(sha.to_owned()));
        let crashed = self.crashed(HostCrash::AfterCommit);
        Box::pin(async move { crashed })
    }

    fn content_sent<'a>(&'a self, progress: &'a crate::push::Progress) -> BoxFuture<'a, Result<(), crate::Code>> {
        let writes_before = self.fake.as_ref().map_or(0, |fake| {
            fake.requests()
                .iter()
                .filter(|logged| logged.kind.is_some_and(CallKind::write))
                .count()
        });
        lock(&self.events).push(HostEvent::ContentSent {
            writes_before,
            progress: progress.clone(),
        });
        Box::pin(async { Ok(()) })
    }
}
