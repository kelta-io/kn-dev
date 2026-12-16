//! The request's status (spec p10/16 R18): states and the moves between them.

/// A `connector-requests` status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    /// Asynchronous, not yet attempted (or waiting for its next attempt).
    Queued,
    /// Leased by a worker, or a synchronous call in flight.
    Sending,
    /// The vendor accepted; a result is expected by callback or poll.
    Pending,
    /// Done: the vendor answered.
    Succeeded,
    /// A definite refusal, or retries exhausted.
    Failed,
    /// Sent, no definite answer: timeout, connection lost.
    Unknown,
    /// `PENDING` past `callbackTimeoutSeconds`.
    Expired,
    /// The caller's flow or an admin ended it.
    Cancelled,
}

/// Every status, in the order of R18.
pub const ALL: [Status; 8] = [
    Status::Queued,
    Status::Sending,
    Status::Pending,
    Status::Succeeded,
    Status::Failed,
    Status::Unknown,
    Status::Expired,
    Status::Cancelled,
];

impl Status {
    /// The stored text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "QUEUED",
            Self::Sending => "SENDING",
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::Unknown => "UNKNOWN",
            Self::Expired => "EXPIRED",
            Self::Cancelled => "CANCELLED",
        }
    }

    /// The status of its stored text.
    pub fn parse(text: &str) -> Option<Self> {
        ALL.into_iter().find(|status| status.as_str() == text)
    }

    /// A terminal row never changes (R18).
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Expired | Self::Cancelled)
    }

    /// Whether the row counts against the concurrency limit (R31).
    pub fn in_flight(self) -> bool {
        self == Self::Sending
    }

    /// R18's moves. `SENDING → QUEUED` is the retry job re-queueing itself at the backoff (R15),
    /// and `QUEUED → FAILED | CANCELLED` ends a call that never left (a limit, an admin).
    pub fn can_move_to(self, next: Self) -> bool {
        use Status::{Cancelled, Expired, Failed, Pending, Queued, Sending, Succeeded, Unknown};
        match self {
            Queued => matches!(next, Sending | Failed | Cancelled),
            Sending => matches!(next, Pending | Succeeded | Failed | Unknown | Queued),
            Unknown => matches!(next, Sending | Pending | Succeeded | Failed | Expired),
            Pending => matches!(next, Succeeded | Failed | Expired | Cancelled),
            Succeeded | Failed | Expired | Cancelled => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec p10/16 R18: moves go forward; a terminal row never changes.
    #[test]
    fn transitions_only_forward() {
        for from in ALL {
            for to in ALL {
                if from.is_terminal() {
                    assert!(!from.can_move_to(to), "{from:?} is terminal");
                }
                if to == Status::Queued && from != Status::Sending {
                    assert!(!from.can_move_to(to));
                }
            }
        }
        assert!(Status::Queued.can_move_to(Status::Sending));
        assert!(Status::Sending.can_move_to(Status::Unknown));
        assert!(Status::Unknown.can_move_to(Status::Sending));
        assert!(Status::Pending.can_move_to(Status::Cancelled));
        assert!(!Status::Pending.can_move_to(Status::Sending));
        assert!(!Status::Succeeded.can_move_to(Status::Failed));
        for status in ALL {
            assert_eq!(Status::parse(status.as_str()), Some(status));
        }
    }
}
