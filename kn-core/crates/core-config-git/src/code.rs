//! Failure codes (spec p3/15 C11; kn-protocol `config-git-push.v1` `$defs/errorCode`). A push's
//! `errorCode` and a drift run's `errorDetail` are one of these, never a message: a GitHub answer's
//! text is untrusted and may echo the token.

use std::fmt;

use serde::Serialize;

/// Why a push attempt or a drift run failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    /// No credential, inactive, another type, no secret, or it does not open (p3/05 C13).
    CredentialUnavailable,
    /// The outbound guard refused the API base URL.
    DestinationBlocked,
    /// No address, or no connection. Retried.
    Unreachable,
    /// One call passed `config.git.call-timeout-ms`. Retried.
    Timeout,
    /// The TLS handshake or the certificate failed: a configuration fault, final.
    TlsFailed,
    /// A rate limit whose wait would pass the attempt's deadline.
    GitRateLimited,
    /// `401`, or `403` on the repository read.
    Rejected,
    /// `permissions.push` false, or a write answered `403` or `404`.
    InsufficientAccess,
    /// `404` on the repository read.
    GitRepositoryNotFound,
    /// `409` on the git data API: the repository has no commit.
    GitRepositoryEmpty,
    /// A public repository while `config.git.allow-public-repository` is false.
    GitRepositoryPublic,
    /// The base branch does not exist.
    GitBranchNotFound,
    /// The save branch is the base branch.
    GitBranchConflict,
    /// The save branch's head is not the connector's, or a fast-forward was refused.
    GitBranchMoved,
    /// A path part that is a file, or a symlink or submodule under the path.
    GitTreeUnsupported,
    /// A truncated or oversized listing, or one with too many entries.
    GitTreeTooLarge,
    /// A `5xx`. Retried.
    GitServerError,
    /// A redirect (never followed), an answer over the cap, or one outside the checked shapes.
    UnexpectedAnswer,
    /// The requester may no longer export.
    NotPermitted,
    /// The connection differs from the push's copy.
    ConfigGitConnectionChanged,
    /// The export's own refusal (spec p2/20).
    ExportLimitExceeded,
    /// The export's own refusal (spec p2/20).
    ExportReferenceUnresolved,
    /// The export's own refusal (spec p2/20).
    ExportPathUnrepresentable,
    /// The export's own refusal (spec p2/20).
    ExportIncompleteVisibility,
    /// Past `config.git.deadline-seconds`.
    DeadlineExceeded,
    /// The last attempt lost its lease.
    Abandoned,
    /// A fault of Kelta Next itself.
    InternalError,
}

impl Code {
    /// Every code, in the schema's order.
    pub const ALL: [Self; 27] = [
        Self::CredentialUnavailable,
        Self::DestinationBlocked,
        Self::Unreachable,
        Self::Timeout,
        Self::TlsFailed,
        Self::GitRateLimited,
        Self::Rejected,
        Self::InsufficientAccess,
        Self::GitRepositoryNotFound,
        Self::GitRepositoryEmpty,
        Self::GitRepositoryPublic,
        Self::GitBranchNotFound,
        Self::GitBranchConflict,
        Self::GitBranchMoved,
        Self::GitTreeUnsupported,
        Self::GitTreeTooLarge,
        Self::GitServerError,
        Self::UnexpectedAnswer,
        Self::NotPermitted,
        Self::ConfigGitConnectionChanged,
        Self::ExportLimitExceeded,
        Self::ExportReferenceUnresolved,
        Self::ExportPathUnrepresentable,
        Self::ExportIncompleteVisibility,
        Self::DeadlineExceeded,
        Self::Abandoned,
        Self::InternalError,
    ];

    /// The code as the schema spells it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CredentialUnavailable => "CREDENTIAL_UNAVAILABLE",
            Self::DestinationBlocked => "DESTINATION_BLOCKED",
            Self::Unreachable => "UNREACHABLE",
            Self::Timeout => "TIMEOUT",
            Self::TlsFailed => "TLS_FAILED",
            Self::GitRateLimited => "GIT_RATE_LIMITED",
            Self::Rejected => "REJECTED",
            Self::InsufficientAccess => "INSUFFICIENT_ACCESS",
            Self::GitRepositoryNotFound => "GIT_REPOSITORY_NOT_FOUND",
            Self::GitRepositoryEmpty => "GIT_REPOSITORY_EMPTY",
            Self::GitRepositoryPublic => "GIT_REPOSITORY_PUBLIC",
            Self::GitBranchNotFound => "GIT_BRANCH_NOT_FOUND",
            Self::GitBranchConflict => "GIT_BRANCH_CONFLICT",
            Self::GitBranchMoved => "GIT_BRANCH_MOVED",
            Self::GitTreeUnsupported => "GIT_TREE_UNSUPPORTED",
            Self::GitTreeTooLarge => "GIT_TREE_TOO_LARGE",
            Self::GitServerError => "GIT_SERVER_ERROR",
            Self::UnexpectedAnswer => "UNEXPECTED_ANSWER",
            Self::NotPermitted => "NOT_PERMITTED",
            Self::ConfigGitConnectionChanged => "CONFIG_GIT_CONNECTION_CHANGED",
            Self::ExportLimitExceeded => "EXPORT_LIMIT_EXCEEDED",
            Self::ExportReferenceUnresolved => "EXPORT_REFERENCE_UNRESOLVED",
            Self::ExportPathUnrepresentable => "EXPORT_PATH_UNREPRESENTABLE",
            Self::ExportIncompleteVisibility => "EXPORT_INCOMPLETE_VISIBILITY",
            Self::DeadlineExceeded => "DEADLINE_EXCEEDED",
            Self::Abandoned => "ABANDONED",
            Self::InternalError => "INTERNAL_ERROR",
        }
    }

    /// The code spelled `text`, if any.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|code| code.as_str() == text)
    }

    /// Whether the queue retries an attempt that failed with this code (C8): only
    /// `UNREACHABLE`, `TIMEOUT` and `GIT_SERVER_ERROR`; every other code is final.
    pub const fn retried(self) -> bool {
        matches!(self, Self::Unreachable | Self::Timeout | Self::GitServerError)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for Code {}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// The schema's enum, in its order (kn-protocol `config-git-push.v1` `$defs/errorCode`).
    const SCHEMA: [&str; 27] = [
        "CREDENTIAL_UNAVAILABLE",
        "DESTINATION_BLOCKED",
        "UNREACHABLE",
        "TIMEOUT",
        "TLS_FAILED",
        "GIT_RATE_LIMITED",
        "REJECTED",
        "INSUFFICIENT_ACCESS",
        "GIT_REPOSITORY_NOT_FOUND",
        "GIT_REPOSITORY_EMPTY",
        "GIT_REPOSITORY_PUBLIC",
        "GIT_BRANCH_NOT_FOUND",
        "GIT_BRANCH_CONFLICT",
        "GIT_BRANCH_MOVED",
        "GIT_TREE_UNSUPPORTED",
        "GIT_TREE_TOO_LARGE",
        "GIT_SERVER_ERROR",
        "UNEXPECTED_ANSWER",
        "NOT_PERMITTED",
        "CONFIG_GIT_CONNECTION_CHANGED",
        "EXPORT_LIMIT_EXCEEDED",
        "EXPORT_REFERENCE_UNRESOLVED",
        "EXPORT_PATH_UNREPRESENTABLE",
        "EXPORT_INCOMPLETE_VISIBILITY",
        "DEADLINE_EXCEEDED",
        "ABANDONED",
        "INTERNAL_ERROR",
    ];

    #[test]
    fn codes_are_the_schemas() {
        let spelled: Vec<&str> = Code::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(spelled, SCHEMA);
        for code in Code::ALL {
            assert_eq!(Code::parse(code.as_str()), Some(code));
            assert_eq!(serde_json::to_value(code).unwrap(), code.as_str());
            assert_eq!(code.to_string(), code.as_str());
        }
        assert_eq!(Code::parse("NOPE"), None);
    }

    #[test]
    fn only_transient_codes_are_retried() {
        let retried: Vec<Code> = Code::ALL.into_iter().filter(|code| code.retried()).collect();
        assert_eq!(retried, [Code::Unreachable, Code::Timeout, Code::GitServerError]);
    }
}
