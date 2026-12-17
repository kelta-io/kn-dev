//! Staff impersonation (kn-dev spec p10/14 G7, R38 to R58): a support person opens a short,
//! audited session as another user of the tenant, without that user's credentials.
//! **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! - [`api`]: `POST`, `GET` and `DELETE I/impersonations`. `POST` is core's decision
//!   (`impersonation-checks`, [`crate::core_client::impersonation`]) followed by the mint under both
//!   users' locks (the lower id first, as [`crate::delegation`]'s): the staff user's own grant is
//!   re-read live, the `identity.impersonation.max-auth-age-seconds` step-up is checked on it, the
//!   oldest live impersonation beyond `max-concurrent-per-actor` is ended (`superseded`), and one
//!   `identity.grant` of the reserved client `kn-impersonation` is written with its one
//!   `grant_token`. The token ([`crate::oidc::claims::issue_impersonation`]) has `sub` the target,
//!   `act` `{sub: staff}`, `auth_method` `impersonation`, the claim `mode`, no refresh token, and
//!   an `exp` no later than the staff user's own grant's end. The target's `lastSignInAt` and
//!   device sessions are untouched (R51: no refresh family, so the grant lists nowhere).
//! - [`sweep`]: every `identity.impersonation.sweep-seconds`, per tenant: re-checks each live
//!   impersonation against core (setting off: `disabled`; the permission or the target gone:
//!   `permission-lost`), then writes `impersonation.ended` for every impersonation that ended
//!   without one (`expired`, or the reason the revoke cascade left, [`ended_reason`]). The token is
//!   dead at `exp` and at a revoke's marker whether or not the entry exists.
//!
//! - [`notice`]: with `identity.impersonation.notify-user`, one linkless mail to the target after the
//!   impersonation committed (R52); its failure is audited and never blocks.
//!
//! The cascade itself is the revoke procedure's ([`crate::store::revoke`]): a staff user's
//! sign-out, revoke or inactivity ends the impersonations their grant opened, and a target's
//! revoke ends the ones made as them, each with a `j.<jti>` marker.

pub mod api;
pub mod notice;
pub mod sweep;

use crate::store::sql::impersonation::Impersonation;

/// The resource type.
pub const TYPE: &str = "impersonations";

/// `mode`: reads only.
pub const READ_ONLY: &str = "read-only";
/// `mode`: reads and writes.
pub const READ_WRITE: &str = "read-write";

/// The most impersonations one list answers (R56).
pub const MAX_LIST: i64 = 100;

/// The shortest lifetime a request may ask for, in seconds (R39).
pub const MIN_TTL_SECONDS: u64 = 60;

/// The metric `outcome`s of a refusal code (R58): a closed set, never a user or a reason text.
pub fn refusal_outcome(code: &str) -> &'static str {
    match code {
        "REAUTHENTICATION_REQUIRED" => "reauthentication-required",
        "IMPERSONATION_DISABLED" => "disabled",
        "IMPERSONATION_NOT_PERMITTED" => "not-permitted",
        "IMPERSONATION_MODE_NOT_ALLOWED" => "mode-not-allowed",
        "IMPERSONATION_TARGET_INVALID" => "target-invalid",
        "PROFILE_NOT_ASSIGNABLE" => "profile-not-assignable",
        "NOT_FOUND" => "not-found",
        _ => "other",
    }
}

/// What the ending's reason needs beyond the grant row (R49).
#[derive(Clone, Copy, Debug)]
pub struct EndContext {
    /// The staff user is still `ACTIVE` (read from core only when the reason needs it).
    pub actor_active: bool,
}

/// The `impersonation.ended` reason of an impersonation that has ended (R44, R49, R53): `expired`
/// when nothing revoked it, else the revoke's reason as the catalog names it. A `user-inactive` or
/// `tenant-inactive` revoke is the staff user's (`actor-inactive`) or the target's
/// (`target-inactive`); any other reason ends it when the staff user's own grant has ended
/// (`actor-session-ended`), else it is the target's assignment or node (`target-inactive`).
pub fn ended_reason(row: &Impersonation, context: EndContext) -> &'static str {
    let Some(reason) = row.revoke_reason.as_deref() else {
        return "expired";
    };
    match reason {
        "impersonation-ended" => "ended",
        "impersonation-superseded" => "superseded",
        "impersonation-disabled" => "disabled",
        "impersonation-permission-lost" => "permission-lost",
        "user-anonymized" => "user-anonymized",
        "user-inactive" | "tenant-inactive" if !context.actor_active => "actor-inactive",
        "user-inactive" | "tenant-inactive" => "target-inactive",
        _ if !row.source_live => "actor-session-ended",
        _ => "target-inactive",
    }
}

#[cfg(test)]
mod tests;
