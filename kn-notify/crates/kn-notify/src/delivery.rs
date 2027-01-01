//! Lease-aware redelivery and bounded diagnostic policy; transport adapters never pass reply text.
use std::time::Duration;

/// Persisted delivery state, reduced to the timestamps needed to admit a worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Committed work, possibly waiting for backoff.
    Queued {
        /// Earliest next claim in Unix milliseconds.
        due_ms: i64,
    },
    /// A worker owns the current attempt until this lease expires.
    Sending {
        /// Exclusive lease deadline in Unix milliseconds.
        lease_until_ms: i64,
    },
    /// SENT or FAILED; message bodies have been cleared.
    Terminal,
}

/// What a delivery event does before any SMTP operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    /// Missing or terminal rows need no further work.
    Ack,
    /// Preserve the event until the current lease/backoff deadline.
    Defer(Duration),
    /// Atomically claim/fence the next attempt in its tenant transaction.
    Claim {
        /// Attempt used as the write fence.
        attempt: u32,
        /// New lease deadline.
        lease_until_ms: i64,
    },
}

/// Pure admission policy; the store repeats the decision under the row lock.
pub fn admission(state: Option<State>, attempts: u32, now_ms: i64, lease: Duration) -> Admission {
    let deadline = match state {
        None | Some(State::Terminal) => return Admission::Ack,
        Some(State::Queued { due_ms }) => due_ms,
        Some(State::Sending { lease_until_ms }) => lease_until_ms,
    };
    if deadline > now_ms {
        return Admission::Defer(Duration::from_millis(deadline.saturating_sub(now_ms) as u64));
    }
    let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
    Admission::Claim {
        attempt: attempts.saturating_add(1),
        lease_until_ms: now_ms.saturating_add(lease_ms),
    }
}

/// Only categorized failures cross the SMTP adapter boundary; there is no raw-text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Reserved .invalid domain; never contact SMTP.
    ReservedRecipient,
    /// Required relay host or sender is absent/invalid.
    RelayNotConfigured,
    /// The vault refused the relay credential: missing, inactive, no secret, wrong type or
    /// unopenable (kn-dev spec p3/05 C13). Permanent.
    CredentialUnavailable,
    /// A credential is configured but `notify.smtp.tls` is `none`; nothing was sent. Permanent.
    CredentialNeedsTls,
    /// The credential is not bound to `notify.smtp.host`. Permanent.
    CredentialBindingMismatch,
    /// Core's vault capability did not answer (timeout, transport, `5xx`); retried with backoff.
    VaultUnavailable,
    /// A tenant relay's port is outside `notify.relay.allowed-ports`, or kn-egress refused its
    /// address (kn-dev spec p5/12 C5, C6). Permanent: nothing was sent.
    DestinationBlocked,
    /// A tenant relay refused the login (`535`) or offers neither AUTH PLAIN nor LOGIN (kn-dev
    /// spec p5/12 C8). Permanent.
    RelayAuthRejected,
    /// The relay returned a permanent 5xx status.
    RelayRejected(u16),
    /// The relay returned a transient 4xx status.
    RelayTemporary(u16),
    /// A connection could not be established or was lost.
    Connection,
    /// A bounded SMTP operation timed out.
    Timeout,
    /// TLS negotiation failed.
    Tls,
    /// SMTP failed without a classified numeric response.
    Protocol,
    /// The complete MIME message exceeds the configured bound.
    TooLarge,
    /// No retry remains.
    AttemptsExhausted,
    /// Bulk mail needs `platform.public-base-url` for its unsubscribe link (kn-dev spec p5/13
    /// C6). Permanent: nothing was sent.
    UnsubscribeNotConfigured,
    /// Core did not answer the tenant read the unsubscribe link needs; retried with backoff.
    TenantUnavailable,
    /// Core did not answer the read of `notify.from.name` at the message's node (kn-dev spec
    /// p9/08 R20); retried with backoff, as a relay timeout is. Its code is
    /// `TENANT_UNAVAILABLE`: a failed read of the tenant's values.
    SettingsUnavailable,
    /// An attached file is gone, is not its person's any more, or is not what it says it is (kn-dev
    /// spec p11/05 R22, R23). Permanent: a mail never goes without one.
    AttachmentUnavailable,
    /// Core did not answer the read of an attached file; retried with backoff.
    AttachmentUnread,
}

impl Failure {
    /// Classifies only the numeric SMTP status, never the human relay reply.
    pub fn smtp_status(status: u16) -> Self {
        match status {
            400..=499 => Self::RelayTemporary(status),
            500..=599 => Self::RelayRejected(status),
            _ => Self::Protocol,
        }
    }
    /// Whether another attempt may succeed.
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::RelayTemporary(_)
                | Self::Connection
                | Self::Timeout
                | Self::Tls
                | Self::Protocol
                | Self::VaultUnavailable
                | Self::TenantUnavailable
                | Self::SettingsUnavailable
                | Self::AttachmentUnread
        )
    }
    /// Stable log/API diagnostic category, without addresses, variables or reply text.
    pub fn code(self) -> &'static str {
        match self {
            Self::ReservedRecipient => "RESERVED_RECIPIENT",
            Self::RelayNotConfigured => "RELAY_NOT_CONFIGURED",
            Self::CredentialUnavailable | Self::VaultUnavailable => "CREDENTIAL_UNAVAILABLE",
            Self::CredentialNeedsTls => "CREDENTIAL_NEEDS_TLS",
            Self::CredentialBindingMismatch => "CREDENTIAL_BINDING_MISMATCH",
            Self::DestinationBlocked => "DESTINATION_BLOCKED",
            Self::RelayAuthRejected => "RELAY_AUTH_REJECTED",
            Self::RelayRejected(_) => "RELAY_REJECTED",
            Self::RelayTemporary(_) => "RELAY_TEMPORARY",
            Self::Connection => "CONNECTION_FAILED",
            Self::Timeout => "TIMEOUT",
            Self::Tls => "TLS_FAILED",
            Self::Protocol => "RELAY_PROTOCOL",
            Self::TooLarge => "TOO_LARGE",
            Self::AttemptsExhausted => "ATTEMPTS_EXHAUSTED",
            Self::UnsubscribeNotConfigured => "UNSUBSCRIBE_NOT_CONFIGURED",
            Self::TenantUnavailable | Self::SettingsUnavailable => "TENANT_UNAVAILABLE",
            Self::AttachmentUnavailable | Self::AttachmentUnread => "ATTACHMENT_UNAVAILABLE",
        }
    }
    /// Bounded persisted explanation built exclusively from allowlisted text/numeric codes.
    pub fn diagnostic(self) -> String {
        let explanation = match self {
            Self::ReservedRecipient => "Reserved recipient domain; SMTP was not contacted",
            Self::RelayNotConfigured => "A relay host and sender address must be configured",
            Self::CredentialUnavailable => "The vault refused the relay credential",
            Self::CredentialNeedsTls => "The relay credential needs STARTTLS or TLS",
            Self::CredentialBindingMismatch => {
                "The relay credential is bound to another relay host"
            }
            Self::VaultUnavailable => "The vault did not answer; the attempt is retried",
            Self::DestinationBlocked => "The relay's address or port is not allowed",
            Self::RelayAuthRejected => "The relay refused the login",
            Self::RelayRejected(_) => "SMTP relay rejected the message",
            Self::RelayTemporary(_) => "SMTP relay temporarily rejected the message",
            Self::Connection => "SMTP connection failed",
            Self::Timeout => "SMTP operation timed out",
            Self::Tls => "SMTP TLS negotiation failed",
            Self::Protocol => "SMTP operation failed",
            Self::TooLarge => "MIME message exceeds the configured byte limit",
            Self::AttemptsExhausted => "Delivery attempts exhausted",
            Self::UnsubscribeNotConfigured => {
                "Bulk mail needs platform.public-base-url for its unsubscribe link"
            }
            Self::TenantUnavailable => {
                "Core did not answer the tenant read; the attempt is retried"
            }
            Self::SettingsUnavailable => {
                "Core did not answer the sender name read; the attempt is retried"
            }
            Self::AttachmentUnavailable => "An attached file is not available any more",
            Self::AttachmentUnread => {
                "Core did not answer the read of an attached file; the attempt is retried"
            }
        };
        let status = match self {
            Self::RelayRejected(code) if (500..=599).contains(&code) => Some(code),
            Self::RelayTemporary(code) if (400..=499).contains(&code) => Some(code),
            _ => None,
        };
        match status {
            Some(status) => format!("{}: {explanation} ({status})", self.code()),
            None => format!("{}: {explanation}", self.code()),
        }
    }
}

/// The `List-Unsubscribe` URL of a bulk message (kn-dev spec p5/13 C6):
/// `{platform.public-base-url}/{slug}/notify/unsubscribe?t={token}`. A blank base URL fails the
/// attempt permanently, before the relay is contacted.
pub fn unsubscribe_link(base: Option<&str>, slug: &str, token: &str) -> Result<String, Failure> {
    let base = base
        .map(|base| base.trim().trim_end_matches('/'))
        .filter(|base| !base.is_empty())
        .ok_or(Failure::UnsubscribeNotConfigured)?;
    Ok(format!("{base}/{slug}/notify/unsubscribe?t={token}"))
}

/// A failed attempt either remains queued with backoff or becomes terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterFailure {
    /// Persist QUEUED/next_attempt_at, retaining bodies, and NAK with this delay.
    Retry(Duration),
    /// Persist FAILED and clear bodies before ACK.
    Failed(Failure),
}

/// Exponential retry delay, saturating at one hour without shift/multiply overflow.
pub fn backoff(base_seconds: u64, attempt: u32) -> Duration {
    let multiplier = 1_u64
        .checked_shl(attempt.saturating_sub(1))
        .unwrap_or(u64::MAX);
    Duration::from_secs(base_seconds.saturating_mul(multiplier).min(3600))
}

/// Permanent failures stop immediately; the last transient attempt becomes ATTEMPTS_EXHAUSTED.
pub fn after_failure(
    failure: Failure,
    attempt: u32,
    max_attempts: u32,
    base_seconds: u64,
) -> AfterFailure {
    if !failure.retryable() {
        return AfterFailure::Failed(failure);
    }
    if attempt >= max_attempts {
        return AfterFailure::Failed(Failure::AttemptsExhausted);
    }
    AfterFailure::Retry(backoff(base_seconds, attempt))
}

/// RFC 6761 reserved domains never reach the relay, including uppercase/trailing-dot spelling.
/// The caller first validates a single addr-spec; taking the final @ also handles quoted locals.
pub fn reserved_recipient(address: &str) -> bool {
    let Some((_, domain)) = address.rsplit_once('@') else {
        return false;
    };
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    domain == "invalid" || domain.ends_with(".invalid")
}

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    #[test]
    fn bulk_without_public_base_url_fails_unsubscribe_not_configured() {
        for base in [None, Some(""), Some("  "), Some("/")] {
            let Err(failure) = super::unsubscribe_link(base, "acme", "tok") else {
                panic!("{base:?} made a link");
            };
            assert_eq!(failure, super::Failure::UnsubscribeNotConfigured);
            assert!(!failure.retryable());
            assert_eq!(failure.code(), "UNSUBSCRIBE_NOT_CONFIGURED");
        }
        assert_eq!(
            super::unsubscribe_link(Some("https://kelta.example.com/"), "acme", "tok"),
            Ok("https://kelta.example.com/acme/notify/unsubscribe?t=tok".to_owned())
        );
        assert!(super::Failure::TenantUnavailable.retryable());
    }
    use super::*;
    #[test]
    fn active_lease_is_deferred_so_a_crash_still_recovers() {
        let lease = Duration::from_secs(120);
        let claim = admission(Some(State::Queued { due_ms: 0 }), 0, 1000, lease);
        assert_eq!(
            claim,
            Admission::Claim {
                attempt: 1,
                lease_until_ms: 121_000
            }
        );
        assert_eq!(
            admission(
                Some(State::Sending {
                    lease_until_ms: 121_000
                }),
                1,
                2000,
                lease
            ),
            Admission::Defer(Duration::from_secs(119))
        );
        // No ACK was issued while another worker held the row. If it crashes, the same event
        // becomes claimable once the database lease expires, with a different attempt fence.
        assert_eq!(
            admission(
                Some(State::Sending {
                    lease_until_ms: 121_000
                }),
                1,
                121_000,
                lease
            ),
            Admission::Claim {
                attempt: 2,
                lease_until_ms: 241_000
            }
        );
        assert_eq!(
            admission(Some(State::Terminal), 2, 121_000, lease),
            Admission::Ack
        );
        assert_eq!(admission(None, 0, 121_000, lease), Admission::Ack);
    }
    #[test]
    fn backoff_deadline_is_respected_and_exponential_delay_is_bounded() {
        assert_eq!(
            admission(
                Some(State::Queued { due_ms: 5000 }),
                1,
                1000,
                Duration::from_secs(120)
            ),
            Admission::Defer(Duration::from_secs(4))
        );
        assert_eq!(
            [1, 2, 3, 4].map(|attempt| backoff(60, attempt).as_secs()),
            [60, 120, 240, 480]
        );
        assert_eq!(backoff(3600, 20), Duration::from_secs(3600));
        assert_eq!(backoff(u64::MAX, u32::MAX), Duration::from_secs(3600));
    }
    #[test]
    fn permanent_temporary_and_exhausted_failures_have_safe_diagnostics() {
        assert_eq!(
            after_failure(Failure::smtp_status(451), 1, 5, 60),
            AfterFailure::Retry(Duration::from_secs(60))
        );
        assert_eq!(
            after_failure(Failure::smtp_status(550), 1, 5, 60),
            AfterFailure::Failed(Failure::RelayRejected(550))
        );
        assert_eq!(
            after_failure(Failure::Timeout, 5, 5, 60),
            AfterFailure::Failed(Failure::AttemptsExhausted)
        );
        for failure in [
            Failure::ReservedRecipient,
            Failure::RelayNotConfigured,
            Failure::CredentialUnavailable,
            Failure::CredentialNeedsTls,
            Failure::CredentialBindingMismatch,
            Failure::VaultUnavailable,
            Failure::smtp_status(451),
            Failure::smtp_status(550),
            Failure::Connection,
            Failure::Timeout,
            Failure::Tls,
            Failure::Protocol,
            Failure::TooLarge,
            Failure::AttemptsExhausted,
            Failure::AttachmentUnavailable,
            Failure::AttachmentUnread,
        ] {
            let diagnostic = failure.diagnostic();
            assert!(diagnostic.len() < 500);
            assert!(!diagnostic.contains('@'));
            assert!(!diagnostic.contains("secret-link"));
        }
        assert_eq!(Failure::smtp_status(123), Failure::Protocol);
    }
    #[test]
    fn invalid_domains_are_local_permanent_failures() {
        for address in [
            "user@invalid",
            "user@example.invalid",
            "user@EXAMPLE.INVALID.",
            "\"local@part\"@example.invalid",
        ] {
            assert!(reserved_recipient(address));
        }
        for address in [
            "user@example.com",
            "user@invalid.example",
            "user@notinvalid",
            "bad",
        ] {
            assert!(!reserved_recipient(address));
        }
    }
}
