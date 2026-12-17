//! Error names (spec p10/16 R16): catchable by a flow, each with a static `cause`. A vendor's error
//! body is never copied into a cause; only the operation's allowlisted code is, after a shape check.

use std::borrow::Cow;

/// An R16 error name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorName {
    /// The connector is disabled.
    Disabled,
    /// The input fails the operation's schema.
    InputInvalid,
    /// Our limit or a vendor `429`.
    RateLimited,
    /// A definite `4xx` refusal.
    Rejected,
    /// A `5xx`.
    ServerError,
    /// Could not connect.
    Unreachable,
    /// The call's time ran out: the request is `UNKNOWN`.
    Timeout,
    /// A module-backed provider is down.
    Unavailable,
    /// The credential cannot be used.
    CredentialUnavailable,
    /// The destination is not approved or resolves to a blocked address.
    DestinationBlocked,
    /// A used key with another input.
    IdempotencyConflict,
    /// The caller may not call (R29, R42).
    Forbidden,
}

/// Every name, R16's order then R42's.
pub const ALL: [ErrorName; 12] = [
    ErrorName::Disabled,
    ErrorName::InputInvalid,
    ErrorName::RateLimited,
    ErrorName::Rejected,
    ErrorName::ServerError,
    ErrorName::Unreachable,
    ErrorName::Timeout,
    ErrorName::Unavailable,
    ErrorName::CredentialUnavailable,
    ErrorName::DestinationBlocked,
    ErrorName::IdempotencyConflict,
    ErrorName::Forbidden,
];

/// The most characters of a `cause`.
pub const MAX_CAUSE: usize = 1000;

impl ErrorName {
    /// The name a flow catches.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "Connector.Disabled",
            Self::InputInvalid => "Connector.InputInvalid",
            Self::RateLimited => "Connector.RateLimited",
            Self::Rejected => "Connector.Rejected",
            Self::ServerError => "Connector.ServerError",
            Self::Unreachable => "Connector.Unreachable",
            Self::Timeout => "Connector.Timeout",
            Self::Unavailable => "Connector.Unavailable",
            Self::CredentialUnavailable => "Connector.CredentialUnavailable",
            Self::DestinationBlocked => "Connector.DestinationBlocked",
            Self::IdempotencyConflict => "Connector.IdempotencyConflict",
            Self::Forbidden => "Connector.Forbidden",
        }
    }

    /// Whether a repeat can succeed (R14: a `4xx` other than `429` is never retried).
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::ServerError | Self::Unreachable | Self::Timeout | Self::Unavailable
        )
    }

    /// Whether the vendor may have acted: the request is `UNKNOWN`, not `FAILED` (R13).
    pub fn leaves_unknown(self) -> bool {
        self == Self::Timeout
    }
}

/// A failure: a name, a static cause, an optional vendor code and a retry hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The name.
    pub name: ErrorName,
    cause: Cow<'static, str>,
    /// The operation's allowlisted vendor code, when `errorCodePath` found a safe one.
    pub vendor_code: Option<String>,
    /// How long to wait before a repeat, seconds.
    pub retry_after_seconds: Option<u64>,
}

impl Failure {
    /// A failure with a static cause (cut at [`MAX_CAUSE`]).
    pub fn new(name: ErrorName, cause: &'static str) -> Self {
        Self {
            name,
            cause: Cow::Borrowed(cause.get(..cause.len().min(MAX_CAUSE)).unwrap_or("")),
            vendor_code: None,
            retry_after_seconds: None,
        }
    }

    /// The same, with the first bad input pointer as the cause (R11 step 4: a pointer, never a value).
    pub fn input_invalid(pointer: &str) -> Self {
        let mut cause = String::from("input-invalid:");
        cause.extend(pointer.chars().take(200).filter(|c| !c.is_control()));
        Self {
            name: ErrorName::InputInvalid,
            cause: Cow::Owned(cause),
            vendor_code: None,
            retry_after_seconds: None,
        }
    }

    /// Adds the vendor's own code when it has the shape of a code (`^[A-Za-z0-9_.-]{1,64}$`).
    #[must_use]
    pub fn with_vendor_code(mut self, code: &str) -> Self {
        if code_ok(code) {
            self.vendor_code = Some(code.to_owned());
        }
        self
    }

    /// Adds the retry hint.
    #[must_use]
    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after_seconds = Some(seconds);
        self
    }

    /// The cause text.
    pub fn cause(&self) -> &str {
        &self.cause
    }
}

/// Whether `code` is safe to keep as a vendor code.
pub fn code_ok(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec p10/16 R16: a cause is static text or a pointer; a vendor body never reaches it.
    #[test]
    fn cause_is_static() {
        let failure = Failure::new(ErrorName::Rejected, "vendor-refused").with_vendor_code("E_BAD_DOB");
        assert_eq!(failure.cause(), "vendor-refused");
        assert_eq!(failure.vendor_code.as_deref(), Some("E_BAD_DOB"));
        // A body-like value is not a code.
        let failure =
            Failure::new(ErrorName::Rejected, "vendor-refused").with_vendor_code("{\"error\":\"secret=abc\"}");
        assert_eq!(failure.vendor_code, None);
        assert_eq!(Failure::new(ErrorName::Timeout, "x").retry_after_seconds, None);
        let pointer = Failure::input_invalid("/subject/name\n");
        assert_eq!(pointer.cause(), "input-invalid:/subject/name");
        assert!(pointer.cause().len() <= MAX_CAUSE);
        for name in ALL {
            assert!(name.as_str().starts_with("Connector."));
        }
        assert!(ErrorName::Timeout.leaves_unknown() && !ErrorName::Rejected.retryable());
    }
}
