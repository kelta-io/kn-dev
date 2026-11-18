//! Password expiry (kn-dev spec p5/04 C7, C8). Decided at sign-in, never stored: a credential is
//! expired when `password_set_at + identity.password.max-age-days` has passed, read from
//! kn-identity's settings view at that moment. Raising the maximum, or setting it to 0, ends an
//! expiry at once; lowering it expires passwords at their next sign-in.
//!
//! The check runs after a right password and every other check of the sign-in (user `ACTIVE`,
//! tenant routable, not locked): an expired credential is handled as a flagged one, with the
//! ticket's `expired` set, and is neither a failure nor a reset of the failure count.

use jiff::{SignedDuration, Timestamp};

/// Whether a password set at `set_at` has expired at `now` under `max_age` (`None`: never).
pub fn expired(set_at: Timestamp, max_age: Option<SignedDuration>, now: Timestamp) -> bool {
    max_age
        .and_then(|age| set_at.checked_add(age).ok())
        .is_some_and(|end| now >= end)
}

#[cfg(test)]
mod it;
#[cfg(test)]
mod tests;
