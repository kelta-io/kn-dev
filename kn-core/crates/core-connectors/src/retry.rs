//! Retry and backoff (spec p10/16 R14): connector data, applied by the `connector.attempt` job.

use std::collections::BTreeSet;

use serde::Deserialize;

use crate::errors::ErrorName;

/// An error class a policy may retry. A `4xx` other than `429` is in none (R14).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    /// `Connector.Unreachable`.
    Unreachable,
    /// `Connector.Timeout`.
    Timeout,
    /// `Connector.RateLimited`.
    RateLimited,
    /// `Connector.ServerError` and an unavailable module.
    ServerError,
}

impl Class {
    /// The class of an error name, if it has one.
    pub fn of(name: ErrorName) -> Option<Self> {
        match name {
            ErrorName::Unreachable => Some(Self::Unreachable),
            ErrorName::Timeout => Some(Self::Timeout),
            ErrorName::RateLimited => Some(Self::RateLimited),
            ErrorName::ServerError | ErrorName::Unavailable => Some(Self::ServerError),
            _ => None,
        }
    }
}

/// The connector's `retry` member.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Policy {
    /// 1 to 10; above 1 makes a call asynchronous.
    pub max_attempts: u32,
    /// The first delay, 1 to 3600 seconds.
    pub initial_seconds: u64,
    /// The growth factor, 1 to 10.
    pub factor: f64,
    /// The longest delay, 1 to 86400 seconds.
    pub max_seconds: u64,
    /// The share of a delay that may be cut at random, 0 to 1.
    pub jitter: f64,
    /// The classes that retry.
    pub on: BTreeSet<Class>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            initial_seconds: 5,
            factor: 2.0,
            max_seconds: 300,
            jitter: 0.2,
            on: BTreeSet::from([
                Class::Unreachable,
                Class::Timeout,
                Class::RateLimited,
                Class::ServerError,
            ]),
        }
    }
}

/// `400 retryNeedsIdempotency`.
pub const RETRY_NEEDS_IDEMPOTENCY: &str = "retryNeedsIdempotency";

impl Policy {
    /// The save check: ranges as `maximum`/`minimum` pointers, and R14's rule that a repeating
    /// connector's operations are idempotent or carry a key header. `repeat_safe` is that fact for
    /// the item's operations.
    pub fn check(&self, repeat_safe: bool) -> Result<(), (&'static str, &'static str)> {
        if !(1..=10).contains(&self.max_attempts) {
            return Err(("/retry/maxAttempts", "maximum"));
        }
        if !(1..=3600).contains(&self.initial_seconds) {
            return Err(("/retry/initialSeconds", "maximum"));
        }
        if !(1.0..=10.0).contains(&self.factor) {
            return Err(("/retry/factor", "maximum"));
        }
        if !(1..=86_400).contains(&self.max_seconds) {
            return Err(("/retry/maxSeconds", "maximum"));
        }
        if !(0.0..=1.0).contains(&self.jitter) {
            return Err(("/retry/jitter", "maximum"));
        }
        if self.max_attempts > 1 && !repeat_safe {
            return Err(("/retry/maxAttempts", RETRY_NEEDS_IDEMPOTENCY));
        }
        Ok(())
    }

    /// Whether a call is asynchronous by policy (R14).
    pub fn is_async(&self) -> bool {
        self.max_attempts > 1
    }

    /// Whether attempt number `attempt` (1-based, the one that just failed) is followed by another.
    pub fn retries_after(&self, attempt: u32, name: ErrorName) -> bool {
        attempt < self.max_attempts && Class::of(name).is_some_and(|class| self.on.contains(&class))
    }

    /// The seconds to wait after failed attempt `attempt` (1-based). `unit` is a random number in
    /// `[0, 1)`: the delay is `min(initial * factor^(attempt-1), max)` cut by up to `jitter` of
    /// itself, so it never passes `max`. A `Retry-After` replaces it, up to `max_seconds`.
    pub fn delay_seconds(&self, attempt: u32, unit: f64, retry_after: Option<u64>) -> u64 {
        if let Some(seconds) = retry_after {
            return seconds.min(self.max_seconds);
        }
        let exponent = i32::try_from(attempt.saturating_sub(1)).unwrap_or(i32::MAX);
        let base = (self.initial_seconds as f64 * self.factor.powi(exponent)).min(self.max_seconds as f64);
        let cut = base * self.jitter * unit.clamp(0.0, 1.0);
        ((base - cut).round() as u64).clamp(1, self.max_seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            max_attempts: 5,
            initial_seconds: 10,
            factor: 2.0,
            max_seconds: 60,
            jitter: 0.5,
            ..Policy::default()
        }
    }

    /// Spec p10/16 R14: exponential, capped, cut by the jitter, never above the cap.
    #[test]
    fn backoff_with_jitter() {
        let policy = policy();
        assert_eq!(policy.delay_seconds(1, 0.0, None), 10);
        assert_eq!(policy.delay_seconds(2, 0.0, None), 20);
        assert_eq!(policy.delay_seconds(3, 0.0, None), 40);
        assert_eq!(policy.delay_seconds(4, 0.0, None), 60);
        assert_eq!(policy.delay_seconds(9, 0.0, None), 60);
        assert_eq!(policy.delay_seconds(2, 0.999, None), 10);
        for attempt in 1..20 {
            for unit in [0.0, 0.3, 0.99] {
                let seconds = policy.delay_seconds(attempt, unit, None);
                assert!((1..=60).contains(&seconds));
            }
        }
    }

    /// R14: a vendor's `Retry-After` overrides the computed delay, up to `maxSeconds`.
    #[test]
    fn retry_after_overrides() {
        let policy = policy();
        assert_eq!(policy.delay_seconds(1, 0.5, Some(45)), 45);
        assert_eq!(policy.delay_seconds(1, 0.5, Some(9999)), 60);
    }

    /// R14: attempts and classes; a `4xx` is never retried.
    #[test]
    fn classes_and_attempts() {
        let policy = policy();
        assert!(policy.retries_after(1, ErrorName::Timeout));
        assert!(policy.retries_after(4, ErrorName::ServerError));
        assert!(!policy.retries_after(5, ErrorName::ServerError));
        assert!(!policy.retries_after(1, ErrorName::Rejected));
        assert!(!policy.retries_after(1, ErrorName::CredentialUnavailable));
        let only_timeout = Policy {
            on: BTreeSet::from([Class::Timeout]),
            ..policy
        };
        assert!(!only_timeout.retries_after(1, ErrorName::Unreachable));
    }

    /// R14: ranges, and a non-idempotent operation cannot retry.
    #[test]
    fn a_non_idempotent_operation_cannot_retry() {
        assert_eq!(policy().check(true), Ok(()));
        assert_eq!(
            policy().check(false),
            Err(("/retry/maxAttempts", RETRY_NEEDS_IDEMPOTENCY))
        );
        assert_eq!(Policy::default().check(false), Ok(()));
        assert_eq!(
            Policy {
                max_attempts: 11,
                ..policy()
            }
            .check(true)
            .unwrap_err()
            .0,
            "/retry/maxAttempts"
        );
        assert_eq!(
            Policy {
                jitter: 1.5,
                ..policy()
            }
            .check(true)
            .unwrap_err()
            .0,
            "/retry/jitter"
        );
        assert!(policy().is_async() && !Policy::default().is_async());
    }
}
