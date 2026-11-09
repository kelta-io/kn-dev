//! The git connector's pure core (spec p3/15): everything a save to git and a drift run do
//! between the export and the stored row, with no database and no network of its own.
//!
//! - [`code`]: the closed set of failure codes (C11) and which of them the queue retries (C8).
//! - [`transport`]: the one port every HTTP call goes through; kn-core implements it over
//!   `kn-egress` (R7), tests over [`testing`].
//! - [`client`]: the GitHub client bound to one repository and one token (C12, C13): the only way
//!   a URL is formed, the headers, the limits, rate limits first, every answer checked.
//! - [`compare`]: git's blob ids, the listing walk under the tree's path and the comparison under
//!   `kn config pull`'s managed paths (C5).
//! - [`push`]: one attempt of a push after the export, through the [`push::PushHost`] port for
//!   the rows and the audit (C4, C6, C7, C8).
//! - [`drift`]: one drift run and its stored output, counts only (C9, C10).
//! - [`names`]: the branch and repository grammars the client checks itself.
//!
//! No GitHub answer body or text, and no token, is ever kept, logged or returned: every failure
//! is a [`Code`], and the token lives only in the client's request header, marked sensitive.

pub mod client;
pub mod code;
pub mod compare;
pub mod drift;
pub mod names;
pub mod push;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod transport;

pub use code::Code;

/// A connection's settings (spec p3/15 C1): the six local `config.git.*` values but the
/// credential, which kn-core resolves into the [`client::Client`]'s destination and token. A push
/// runs with the copy taken when it was requested (C4); drift with the current values (C9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    /// `config.git.branch`: the base branch, or empty for the repository's default branch.
    pub branch: String,
    /// `config.git.path`: the tree's directory in the repository, `.` for its root.
    pub path: String,
    /// `config.git.environment`: the overlay label, and the save branch's last part.
    pub environment: String,
    /// `config.git.branch-prefix`: the save branch's prefix, ending in `/`.
    pub branch_prefix: String,
    /// `config.git.allow-public-repository`: whether a push may write a public repository.
    pub allow_public_repository: bool,
}

impl Connection {
    /// The save branch `<branch-prefix><environment>` (C7). The settings' grammars make it a
    /// branch name; one that is not is [`Code::InternalError`].
    pub fn save_branch(&self) -> Result<String, Code> {
        let branch = format!("{}{}", self.branch_prefix, self.environment);
        if self.branch_prefix.ends_with('/') && names::branch_ok(&branch) {
            Ok(branch)
        } else {
            Err(Code::InternalError)
        }
    }

    /// This environment's overlay path `environments/e~<environment>.json`.
    pub fn overlay(&self) -> Result<String, Code> {
        core_config_tree::path::environment(&self.environment).map_err(|_| Code::InternalError)
    }

    /// The base branch: `branch`, or the repository's default branch when it is empty. A default
    /// branch outside the branch grammar is [`Code::UnexpectedAnswer`] here, where it is used.
    pub fn base_branch(&self, repository: &client::Repository) -> Result<String, Code> {
        if self.branch.is_empty() {
            repository.default_branch.clone().ok_or(Code::UnexpectedAnswer)
        } else if names::branch_ok(&self.branch) {
            Ok(self.branch.clone())
        } else {
            Err(Code::InternalError)
        }
    }
}
