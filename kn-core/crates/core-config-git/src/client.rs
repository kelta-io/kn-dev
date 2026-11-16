//! The GitHub client (spec p3/15 C12, C13; kn-protocol `openapi/external/github.yaml`).
//!
//! A [`Client`] is bound to one destination (the credential's normalized `apiBaseUrl` and
//! `repository`) and one token, and is the only way a URL is formed: every call is
//! `<apiBaseUrl>/repos/<owner>/<name>/<one of §7's paths>`, each segment percent-encoded, a branch
//! one segment with its `/` sent as `%2F`. Every segment is checked first (a branch by its grammar,
//! an object id as 40 lower-case hex digits), so no value can address another repository or path.
//!
//! Each call runs within `min(call timeout, deadline - now)` and the response cap. Rate limits
//! come first: a `429`, or a `403` with `retry-after` or `x-ratelimit-remaining: 0`, waits and
//! repeats while the wait ends before the attempt's deadline, else fails `GIT_RATE_LIMITED` at
//! once. Then the status maps to a [`Code`] by the call (read or write), and an answer is read
//! only for §7's fields, each checked. No answer body or text leaves this module.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use kn_config::Secret;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::Instant;
use url::Url;

use crate::Code;
use crate::names;
use crate::transport::{HttpRequest, HttpResponse, Transport, TransportError};

/// The `User-Agent` GitHub requires.
pub const USER_AGENT: &str = "kelta-next-config-git";
/// The `Accept` GitHub recommends.
pub const ACCEPT: &str = "application/vnd.github+json";
/// The REST API version the client is written for.
pub const API_VERSION: &str = "2022-11-28";
/// The API version header.
pub const API_VERSION_HEADER: &str = "x-github-api-version";

/// A rate limit's wait when it names none.
pub const DEFAULT_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
/// The shortest rate-limit wait, so a reset already past never spins.
pub const MIN_RATE_LIMIT_WAIT: Duration = Duration::from_secs(1);

const RETRY_AFTER: &str = "retry-after";
const RATELIMIT_REMAINING: &str = "x-ratelimit-remaining";
const RATELIMIT_RESET: &str = "x-ratelimit-reset";

/// Wall time, for `x-ratelimit-reset` (epoch seconds). Waits themselves use tokio's clock.
pub trait Clock: Send + Sync {
    /// Now.
    fn now(&self) -> jiff::Timestamp;
}

/// The system's wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> jiff::Timestamp {
        jiff::Timestamp::now()
    }
}

/// The repository a client addresses: the credential's binding after p3/05 C7's normalization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    /// `apiBaseUrl`: `https://api.github.com`, or a GitHub Enterprise `…/api/v3`.
    pub api_base: Url,
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub name: String,
}

impl Destination {
    /// `owner/name`.
    pub fn repository(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

/// The per-call limits (C13, C16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `config.git.call-timeout-ms`.
    pub call_timeout: Duration,
    /// `config.git.max-response-bytes`.
    pub max_response_bytes: usize,
}

/// A repository's `visibility`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    /// Anyone can read it.
    Public,
    /// Only granted accounts.
    Private,
    /// An enterprise's members.
    Internal,
}

/// The repository read's fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// `default_branch`, or `None` when GitHub's name is outside the branch grammar: it is then
    /// `UNEXPECTED_ANSWER` where it is used, never where `config.git.branch` names the base.
    pub default_branch: Option<String>,
    /// `visibility`.
    pub visibility: Visibility,
    /// `permissions.push`.
    pub push: bool,
}

/// A tree entry's kind, from its `mode` and `type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    /// `100644`, a blob.
    File,
    /// `100755`, a blob.
    Executable,
    /// `040000`, a tree.
    Tree,
    /// `120000`, a blob.
    Symlink,
    /// `160000`, a commit.
    Submodule,
}

impl Mode {
    /// The mode and type as GitHub's API answers them; `None` for any other pair.
    pub fn from_api(mode: &str, kind: &str) -> Option<Self> {
        match (mode, kind) {
            ("100644", "blob") => Some(Self::File),
            ("100755", "blob") => Some(Self::Executable),
            ("040000", "tree") => Some(Self::Tree),
            ("120000", "blob") => Some(Self::Symlink),
            ("160000", "commit") => Some(Self::Submodule),
            _ => None,
        }
    }

    /// The API's `mode`.
    pub const fn api_mode(self) -> &'static str {
        match self {
            Self::File => "100644",
            Self::Executable => "100755",
            Self::Tree => "040000",
            Self::Symlink => "120000",
            Self::Submodule => "160000",
        }
    }

    /// The API's `type`.
    pub const fn api_type(self) -> &'static str {
        match self {
            Self::File | Self::Executable | Self::Symlink => "blob",
            Self::Tree => "tree",
            Self::Submodule => "commit",
        }
    }
}

/// One entry of a tree listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    /// The path, relative to the listed tree.
    pub path: String,
    /// The kind.
    pub mode: Mode,
    /// The object id.
    pub sha: String,
}

/// A tree listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// GitHub cut the listing short.
    pub truncated: bool,
    /// The entries, as listed.
    pub entries: Vec<TreeEntry>,
}

/// One change of a tree call (C6).
#[derive(Clone, PartialEq, Eq)]
pub enum TreeChange {
    /// A file written with its exact text, `mode 100644`.
    Write {
        /// The repository path.
        path: String,
        /// The text.
        content: String,
    },
    /// A file removed (`sha: null`).
    Remove {
        /// The repository path.
        path: String,
    },
}

impl fmt::Debug for TreeChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Write { path, content } => f
                .debug_struct("Write")
                .field("path", path)
                .field("content_bytes", &content.len())
                .finish(),
            Self::Remove { path } => f.debug_struct("Remove").field("path", path).finish(),
        }
    }
}

impl TreeChange {
    /// The entry as the tree call sends it.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Write { path, content } => {
                json!({"path": path, "mode": "100644", "type": "blob", "content": content})
            }
            Self::Remove { path } => json!({"path": path, "mode": "100644", "type": "blob", "sha": null}),
        }
    }

    /// The bytes the entry adds to a tree call's body, its separator included.
    pub fn request_bytes(&self) -> usize {
        serde_json::to_vec(&self.to_json()).map_or(usize::MAX, |bytes| bytes.len() + 1)
    }
}

/// What creating a pull request did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullCreated {
    /// A new pull request, by number.
    Created(u64),
    /// GitHub refused it (`422`): one is open already.
    Exists,
}

/// The §7 calls, for their status mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Repository,
    Ref,
    Commit,
    Tree,
    CreateTree,
    CreateCommit,
    CreateRef,
    UpdateRef,
    FindPull,
    CreatePull,
    ClosePull,
}

impl Call {
    fn success(self) -> StatusCode {
        match self {
            Self::CreateTree | Self::CreateCommit | Self::CreateRef | Self::CreatePull => StatusCode::CREATED,
            _ => StatusCode::OK,
        }
    }

    fn git_data(self) -> bool {
        matches!(
            self,
            Self::Ref
                | Self::Commit
                | Self::Tree
                | Self::CreateTree
                | Self::CreateCommit
                | Self::CreateRef
                | Self::UpdateRef
        )
    }

    /// The code of an answer that is not the call's success (rate limits already handled).
    fn refusal(self, status: StatusCode) -> Code {
        match status.as_u16() {
            401 => Code::Rejected,
            403 if self == Self::Repository => Code::Rejected,
            404 if self == Self::Repository => Code::GitRepositoryNotFound,
            // The repository read passed: the token reaches it but not this resource.
            403 | 404 => Code::InsufficientAccess,
            409 if self.git_data() => Code::GitRepositoryEmpty,
            422 if matches!(self, Self::CreateRef | Self::UpdateRef) => Code::GitBranchMoved,
            500..=599 => Code::GitServerError,
            _ => Code::UnexpectedAnswer,
        }
    }

    fn too_large(self) -> Code {
        if self == Self::Tree {
            Code::GitTreeTooLarge
        } else {
            Code::UnexpectedAnswer
        }
    }
}

/// The `Authorization` value, marked sensitive; its `Debug` shows nothing.
struct Authorization(HeaderValue);

impl fmt::Debug for Authorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The GitHub client of one push attempt or drift run.
pub struct Client {
    transport: Arc<dyn Transport>,
    clock: Arc<dyn Clock>,
    destination: Destination,
    repository_url: Url,
    authorization: Authorization,
    limits: Limits,
    deadline: Instant,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("destination", &self.destination)
            .field("authorization", &self.authorization)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct RepositoryAnswer {
    default_branch: String,
    visibility: String,
    permissions: Permissions,
}

#[derive(Deserialize)]
struct Permissions {
    push: bool,
}

#[derive(Deserialize)]
struct Sha {
    sha: String,
}

#[derive(Deserialize)]
struct RefAnswer {
    object: Sha,
}

#[derive(Deserialize)]
struct CommitAnswer {
    tree: Sha,
}

#[derive(Deserialize)]
struct TreeAnswer {
    tree: Vec<TreeEntryAnswer>,
    truncated: bool,
}

#[derive(Deserialize)]
struct TreeEntryAnswer {
    path: String,
    mode: String,
    #[serde(rename = "type")]
    kind: String,
    sha: String,
}

#[derive(Deserialize)]
struct Numbered {
    number: Value,
}

fn parse<T: DeserializeOwned>(body: &Bytes) -> Result<T, Code> {
    // The parser's error can quote the body: only the code leaves.
    serde_json::from_slice(body).map_err(|_| Code::UnexpectedAnswer)
}

fn checked_sha(sha: String) -> Result<String, Code> {
    if names::sha_ok(&sha) {
        Ok(sha)
    } else {
        Err(Code::UnexpectedAnswer)
    }
}

fn checked_number(number: &Value) -> Result<u64, Code> {
    number.as_u64().filter(|n| *n >= 1).ok_or(Code::UnexpectedAnswer)
}

fn header_text<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers.get(name).and_then(|value| value.to_str().ok()).map(str::trim)
}

/// A rate limit (C13): `429`, or `403` with `retry-after` or `x-ratelimit-remaining: 0`.
fn rate_limited(response: &HttpResponse) -> bool {
    response.status == StatusCode::TOO_MANY_REQUESTS
        || (response.status == StatusCode::FORBIDDEN
            && (response.headers.contains_key(RETRY_AFTER)
                || header_text(&response.headers, RATELIMIT_REMAINING) == Some("0")))
}

/// A rate limit's wait: the longer of `retry-after` and, when `x-ratelimit-remaining` is `0`, the
/// time until `x-ratelimit-reset`; [`DEFAULT_RATE_LIMIT_WAIT`] with neither; at least
/// [`MIN_RATE_LIMIT_WAIT`].
fn rate_limit_wait(headers: &HeaderMap, now: jiff::Timestamp) -> Duration {
    let retry_after = header_text(headers, RETRY_AFTER)
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs);
    let reset = (header_text(headers, RATELIMIT_REMAINING) == Some("0"))
        .then(|| header_text(headers, RATELIMIT_RESET).and_then(|value| value.parse::<i64>().ok()))
        .flatten()
        .map(|reset| {
            let seconds = reset.saturating_sub(now.as_second()).max(0);
            Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
        });
    let wait = match (retry_after, reset) {
        (None, None) => DEFAULT_RATE_LIMIT_WAIT,
        (first, second) => first.unwrap_or_default().max(second.unwrap_or_default()),
    };
    wait.max(MIN_RATE_LIMIT_WAIT)
}

/// Whether `segment` may be one path segment: non-empty, neither `.` nor `..`, which a URL
/// would resolve away.
fn segment_ok(segment: &str) -> bool {
    !segment.is_empty() && segment != "." && segment != ".."
}

impl Client {
    /// The client of `destination` with `token`, for calls until `deadline`. A destination
    /// outside the `github-token` binding's grammar (an `https` base with no query, fragment or
    /// user; `owner/name` as the type's `repository` pattern), or a token that is no header value,
    /// is [`Code::CredentialUnavailable`]: nothing is sent.
    pub fn new(
        transport: Arc<dyn Transport>,
        clock: Arc<dyn Clock>,
        destination: Destination,
        token: Secret<String>,
        limits: Limits,
        deadline: Instant,
    ) -> Result<Self, Code> {
        let base = &destination.api_base;
        let base_ok = base.scheme() == "https"
            && base.host_str().is_some()
            && base.username().is_empty()
            && base.password().is_none()
            && base.query().is_none()
            && base.fragment().is_none();
        if !base_ok || !names::owner_ok(&destination.owner) || !names::repository_name_ok(&destination.name) {
            return Err(Code::CredentialUnavailable);
        }
        let mut repository_url = base.clone();
        repository_url
            .path_segments_mut()
            .map_err(|()| Code::CredentialUnavailable)?
            .pop_if_empty()
            .extend(["repos", destination.owner.as_str(), destination.name.as_str()]);
        let mut authorization =
            HeaderValue::from_str(&format!("Bearer {}", token.expose())).map_err(|_| Code::CredentialUnavailable)?;
        authorization.set_sensitive(true);
        Ok(Self {
            transport,
            clock,
            destination,
            repository_url,
            authorization: Authorization(authorization),
            limits,
            deadline,
        })
    }

    /// The destination.
    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    /// The attempt's deadline.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The pull request's link (C13): `<web origin>/<owner>/<name>/pull/<number>`, the web origin
    /// being `https://github.com` for `https://api.github.com`, else `apiBaseUrl` without a
    /// trailing `/api/v3`. Never GitHub's `html_url`.
    pub fn pull_request_url(&self, number: u64) -> Result<Url, Code> {
        let base = &self.destination.api_base;
        let github = base.host_str() == Some("api.github.com") && base.port().is_none() && base.path() == "/";
        let mut web = if github {
            Url::parse("https://github.com").map_err(|_| Code::InternalError)?
        } else {
            let mut web = base.clone();
            let path = base.path().trim_end_matches('/');
            let path = path.strip_suffix("/api/v3").unwrap_or(path).to_owned();
            web.set_path(&path);
            web
        };
        web.path_segments_mut()
            .map_err(|()| Code::InternalError)?
            .pop_if_empty()
            .extend([
                self.destination.owner.as_str(),
                self.destination.name.as_str(),
                "pull",
                &number.to_string(),
            ]);
        Ok(web)
    }

    /// `<repository URL>/<segments>`, each segment checked and percent-encoded (`/` as `%2F`).
    fn url(&self, segments: &[&str]) -> Result<Url, Code> {
        if !segments.iter().all(|segment| segment_ok(segment)) {
            return Err(Code::InternalError);
        }
        let mut url = self.repository_url.clone();
        url.path_segments_mut()
            .map_err(|()| Code::InternalError)?
            .extend(segments);
        Ok(url)
    }

    fn branch(name: &str) -> Result<&str, Code> {
        if names::branch_ok(name) {
            Ok(name)
        } else {
            Err(Code::InternalError)
        }
    }

    fn sha(sha: &str) -> Result<&str, Code> {
        if names::sha_ok(sha) {
            Ok(sha)
        } else {
            Err(Code::InternalError)
        }
    }

    fn request(&self, method: Method, url: Url, body: Option<&Value>) -> Result<HttpRequest, Code> {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, self.authorization.0.clone());
        headers.insert(header::ACCEPT, HeaderValue::from_static(ACCEPT));
        headers.insert(
            HeaderName::from_static(API_VERSION_HEADER),
            HeaderValue::from_static(API_VERSION),
        );
        headers.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
        let body = match body {
            Some(body) => {
                headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                Some(Bytes::from(serde_json::to_vec(body).map_err(|_| Code::InternalError)?))
            }
            None => None,
        };
        Ok(HttpRequest {
            method,
            url,
            headers,
            body,
        })
    }

    /// Sends `request` within the limits, waiting out rate limits that end before the deadline.
    async fn send(&self, call: Call, request: HttpRequest) -> Result<HttpResponse, Code> {
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Code::DeadlineExceeded);
            }
            let timeout = self.limits.call_timeout.min(remaining);
            let timed_out = if timeout < self.limits.call_timeout {
                Code::DeadlineExceeded
            } else {
                Code::Timeout
            };
            let max = self.limits.max_response_bytes;
            let sent = self.transport.send(request.clone(), max, timeout);
            let response = match tokio::time::timeout(timeout, sent).await {
                Err(_) | Ok(Err(TransportError::Timeout)) => return Err(timed_out),
                Ok(Err(TransportError::TooLarge)) => return Err(call.too_large()),
                Ok(Err(other)) => return Err(other.code()),
                Ok(Ok(response)) => response,
            };
            if response.body.len() > max {
                return Err(call.too_large());
            }
            if !rate_limited(&response) {
                return Ok(response);
            }
            let wait = rate_limit_wait(&response.headers, self.clock.now());
            // A wait too long for an `Instant` (a hostile `retry-after`) is past any deadline.
            if Instant::now()
                .checked_add(wait)
                .is_none_or(|until| until >= self.deadline)
            {
                return Err(Code::GitRateLimited);
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Sends and requires the call's success status.
    async fn expect(&self, call: Call, request: HttpRequest) -> Result<HttpResponse, Code> {
        let response = self.send(call, request).await?;
        if response.status == call.success() {
            Ok(response)
        } else {
            Err(call.refusal(response.status))
        }
    }

    /// `GET /repos/{owner}/{repo}`: `default_branch`, `visibility`, `permissions.push`.
    pub async fn repository(&self) -> Result<Repository, Code> {
        let request = self.request(Method::GET, self.url(&[])?, None)?;
        let response = self.expect(Call::Repository, request).await?;
        let answer: RepositoryAnswer = parse(&response.body)?;
        let visibility = match answer.visibility.as_str() {
            "public" => Visibility::Public,
            "private" => Visibility::Private,
            "internal" => Visibility::Internal,
            _ => return Err(Code::UnexpectedAnswer),
        };
        Ok(Repository {
            default_branch: names::branch_ok(&answer.default_branch).then_some(answer.default_branch),
            visibility,
            push: answer.permissions.push,
        })
    }

    /// `GET …/git/ref/heads/{branch}`: the branch's head, or `None` when it is absent (`404`).
    pub async fn branch_head(&self, branch: &str) -> Result<Option<String>, Code> {
        let url = self.url(&["git", "ref", "heads", Self::branch(branch)?])?;
        let response = self.send(Call::Ref, self.request(Method::GET, url, None)?).await?;
        if response.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if response.status != StatusCode::OK {
            return Err(Call::Ref.refusal(response.status));
        }
        let answer: RefAnswer = parse(&response.body)?;
        checked_sha(answer.object.sha).map(Some)
    }

    /// `GET …/git/commits/{sha}`: the commit's root tree.
    pub async fn commit_tree(&self, commit: &str) -> Result<String, Code> {
        let url = self.url(&["git", "commits", Self::sha(commit)?])?;
        let response = self.expect(Call::Commit, self.request(Method::GET, url, None)?).await?;
        let answer: CommitAnswer = parse(&response.body)?;
        checked_sha(answer.tree.sha)
    }

    /// `GET …/git/trees/{sha}`, with `?recursive=1` every entry below it. An answer over the
    /// response cap is `GIT_TREE_TOO_LARGE`; `truncated` is returned for the caller to refuse.
    pub async fn tree(&self, tree: &str, recursive: bool) -> Result<Listing, Code> {
        let mut url = self.url(&["git", "trees", Self::sha(tree)?])?;
        if recursive {
            url.query_pairs_mut().append_pair("recursive", "1");
        }
        let response = self.expect(Call::Tree, self.request(Method::GET, url, None)?).await?;
        let answer: TreeAnswer = parse(&response.body)?;
        let entries = answer
            .tree
            .into_iter()
            .map(|entry| {
                let mode = Mode::from_api(&entry.mode, &entry.kind).ok_or(Code::UnexpectedAnswer)?;
                Ok(TreeEntry {
                    path: entry.path,
                    mode,
                    sha: checked_sha(entry.sha)?,
                })
            })
            .collect::<Result<Vec<_>, Code>>()?;
        Ok(Listing {
            truncated: answer.truncated,
            entries,
        })
    }

    /// `POST …/git/trees` on `base_tree` with `changes`: the new tree.
    pub async fn create_tree(&self, base_tree: &str, changes: &[TreeChange]) -> Result<String, Code> {
        let body = json!({
            "base_tree": Self::sha(base_tree)?,
            "tree": changes.iter().map(TreeChange::to_json).collect::<Vec<_>>(),
        });
        let url = self.url(&["git", "trees"])?;
        let response = self
            .expect(Call::CreateTree, self.request(Method::POST, url, Some(&body))?)
            .await?;
        checked_sha(parse::<Sha>(&response.body)?.sha)
    }

    /// `POST …/git/commits`: a commit of `tree` with `parents`; the author and committer are the
    /// token's account (no name or email is sent).
    pub async fn create_commit(&self, message: &str, tree: &str, parents: &[String]) -> Result<String, Code> {
        let parents = parents
            .iter()
            .map(|parent| Self::sha(parent))
            .collect::<Result<Vec<_>, _>>()?;
        let body = json!({"message": message, "tree": Self::sha(tree)?, "parents": parents});
        let url = self.url(&["git", "commits"])?;
        let response = self
            .expect(Call::CreateCommit, self.request(Method::POST, url, Some(&body))?)
            .await?;
        checked_sha(parse::<Sha>(&response.body)?.sha)
    }

    /// `POST …/git/refs`: creates `branch` at `sha`; an existing ref (`422`) is `GIT_BRANCH_MOVED`.
    pub async fn create_ref(&self, branch: &str, sha: &str) -> Result<(), Code> {
        let body = json!({"ref": format!("refs/heads/{}", Self::branch(branch)?), "sha": Self::sha(sha)?});
        let url = self.url(&["git", "refs"])?;
        self.expect(Call::CreateRef, self.request(Method::POST, url, Some(&body))?)
            .await
            .map(drop)
    }

    /// `PATCH …/git/refs/heads/{branch}` with `force: false`; a move that is not a fast-forward
    /// (`422`) is `GIT_BRANCH_MOVED`.
    pub async fn update_ref(&self, branch: &str, sha: &str) -> Result<(), Code> {
        let body = json!({"sha": Self::sha(sha)?, "force": false});
        let url = self.url(&["git", "refs", "heads", Self::branch(branch)?])?;
        self.expect(Call::UpdateRef, self.request(Method::PATCH, url, Some(&body))?)
            .await
            .map(drop)
    }

    /// `GET …/pulls?head=<owner>:<branch>&base=<base>&state=open`: the open pull request's number.
    pub async fn find_open_pull(&self, branch: &str, base: &str) -> Result<Option<u64>, Code> {
        let mut url = self.url(&["pulls"])?;
        url.query_pairs_mut()
            .append_pair("head", &format!("{}:{}", self.destination.owner, Self::branch(branch)?))
            .append_pair("base", Self::branch(base)?)
            .append_pair("state", "open");
        let response = self
            .expect(Call::FindPull, self.request(Method::GET, url, None)?)
            .await?;
        let pulls: Vec<Numbered> = parse(&response.body)?;
        pulls.first().map(|pull| checked_number(&pull.number)).transpose()
    }

    /// `POST …/pulls` from `branch` into `base`; `422` is [`PullCreated::Exists`].
    pub async fn create_pull(&self, title: &str, branch: &str, base: &str, body: &str) -> Result<PullCreated, Code> {
        let payload = json!({"title": title, "head": Self::branch(branch)?, "base": Self::branch(base)?, "body": body});
        let url = self.url(&["pulls"])?;
        let response = self
            .send(Call::CreatePull, self.request(Method::POST, url, Some(&payload))?)
            .await?;
        if response.status == StatusCode::UNPROCESSABLE_ENTITY {
            return Ok(PullCreated::Exists);
        }
        if response.status != Call::CreatePull.success() {
            return Err(Call::CreatePull.refusal(response.status));
        }
        let created: Numbered = parse(&response.body)?;
        checked_number(&created.number).map(PullCreated::Created)
    }

    /// `PATCH …/pulls/{number}` with `state: closed`.
    pub async fn close_pull(&self, number: u64) -> Result<(), Code> {
        if number == 0 {
            return Err(Code::InternalError);
        }
        let url = self.url(&["pulls", &number.to_string()])?;
        let body = json!({"state": "closed"});
        let response = self
            .expect(Call::ClosePull, self.request(Method::PATCH, url, Some(&body))?)
            .await?;
        checked_number(&parse::<Numbered>(&response.body)?.number).map(drop)
    }
}

#[cfg(test)]
mod tests;
