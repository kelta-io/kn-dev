//! The durable rate admission ledger (kn-dev spec p2/18): the authority behind every finite
//! budget. Nothing here runs on an unlimited path, and `kn migrate` and `serve` need no clock
//! provider; `kn rate-admission install` is what makes a finite path answer.

pub mod clock;
pub mod ledger;
pub mod operator;
pub mod recovery;
pub mod routes;

#[cfg(test)]
mod it;

/// Why a call is not answered with a decision. The private `503` body names it, so the edge
/// reacts to a lost context; no public response carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unavailable {
    /// `kn rate-admission install` has not run.
    #[error("no-authority")]
    NoAuthority,
    /// The clock is unknown: admission stays closed until the drain proves it safe.
    #[error("recovering")]
    Recovering,
    /// The context is gone, expired or of an older epoch.
    #[error("context")]
    Context,
    /// The incarnation's context was fenced: only a new incarnation can create one.
    #[error("fenced")]
    Fenced,
    /// The call came through a retired internal credential: it may create no context again, so the
    /// tombstones of its contexts can be reclaimed (spec p2/18 → Ledger capacity).
    #[error("credential")]
    Credential,
    /// The caller's revision is not the current policy's, or the policy is unreadable.
    #[error("stale")]
    Stale,
    /// The provider's sample cannot be used.
    #[error("clock")]
    Clock,
    /// The sequence is past the realm's open window.
    #[error("window")]
    Window,
    /// A state bound is full: live contexts, tombstones, ledger heads or receipt slots. Nothing is
    /// evicted.
    #[error("capacity")]
    Capacity,
    /// The arithmetic left its range: never saturated into capacity.
    #[error("overflow")]
    Overflow,
    /// The call's deadline passed, or the database did not answer.
    #[error("storage")]
    Storage,
}

/// A refused call.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    /// `400`: the body breaks a rule of the contract.
    #[error("{0}")]
    Invalid(&'static str),
    /// `503`.
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        tracing::warn!(%error, "rate admission storage");
        Self::Unavailable(Unavailable::Storage)
    }
}

impl From<kn_db::DbError> for Refusal {
    fn from(error: kn_db::DbError) -> Self {
        tracing::warn!(%error, "rate admission storage");
        Self::Unavailable(Unavailable::Storage)
    }
}
