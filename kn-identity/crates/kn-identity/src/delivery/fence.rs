//! Final B uses the same ordinary tenant transaction/physical connection throughout. Core
//! observations are acquired before entering here; no RPC, pool checkout or privileged grant
//! query occurs beneath these locks.
use tokio::time::Instant;

use core_identity_data::security::TargetProjection;
use jiff::Timestamp;
use kn_db::TenantTx;
use uuid::Uuid;

use crate::core_client::security::{Coordination, Generation, SubjectObservation};
use crate::store::sql::{self, UserLock};

/// Constant failure classes, never dependency diagnostics or sealed data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A bounded dependency/transaction failed. Roll back the caller's transaction.
    #[error("identity security transaction unavailable")]
    Unavailable,
    /// The external observation no longer matches B. Replan outside locks within the SAME
    /// original logical deadline, or fail unavailable when that budget is exhausted.
    #[error("identity security observation changed")]
    Replan,
}
/// Acquires metadata before user, retaining the original request budget across both waits.
/// Cancellation/failure requires the caller to roll back, never continue on this transaction.
pub async fn lock(tx: &mut TenantTx<'_>, user: Uuid, deadline: Instant) -> Result<UserLock, Error> {
    lock_with(tx, user, deadline, false).await
}

/// [`lock`] for a redemption that may activate its user (kn-dev spec p9/07 R22): a status change
/// moves the tenant's identity coordination, which needs the exclusive metadata guard, taken
/// here before the user lock, since a shared guard is never upgraded.
pub async fn lock_activating(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    deadline: Instant,
    activating: bool,
) -> Result<UserLock, Error> {
    lock_with(tx, user, deadline, activating).await
}

async fn lock_with(tx: &mut TenantTx<'_>, user: Uuid, deadline: Instant, exclusive: bool) -> Result<UserLock, Error> {
    if user.is_nil() {
        return Err(Error::Unavailable);
    }
    tx.bound_security_deadline(deadline).map_err(|_| Error::Unavailable)?;
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error::Unavailable)?;
    let tenant = tx.tenant();
    tokio::time::timeout(remaining, async {
        if exclusive {
            tx.security_metadata_exclusive(tenant).await
        } else {
            tx.security_metadata_shared(tenant).await
        }
        .map_err(|_| Error::Unavailable)?;
        sql::lock_user(tx, user).await.map_err(|_| Error::Unavailable)
    })
    .await
    .map_err(|_| Error::Unavailable)?
}
/// Fresh, same-connection target facts. No Serialize/Debug implementation can leak the
/// recipient; an operation builds its one sealed request directly from this projection.
pub struct Current {
    /// Core-owned current target metadata, including the authoritative stored recipient.
    pub row: TargetProjection,
    /// Complete semantic generation, checked against Core's observation.
    pub generation: Generation,
    /// Effective platform-admin protection, validated by the coordination bridge.
    pub protected: bool,
    /// Actual database clock read after the guard/user/target waits.
    pub now: Timestamp,
    /// Conservative monotonic anchor taken before the fresh DB-clock query.
    pub clock_started: Instant,
    /// Effective subject/original budget for aggregate remote work outside SQL executors.
    pub deadline: Instant,
}
impl Current {
    /// Existing own-password users include PORTAL. This does not authorize delegated
    /// invitation/reset/manual-link issuance, which remains INTERNAL-only.
    pub fn active_password_user(&self) -> bool {
        self.row.tenant_active
            && self.row.status == "ACTIVE"
            && matches!(self.row.user_type.as_str(), "INTERNAL" | "PORTAL")
    }
    /// Exact current issuance eligibility. Profile absence is legitimate and is not converted
    /// into an invented principal or denial; effective protection is the observed fact above.
    pub fn active_internal(&self) -> bool {
        self.row.tenant_active && self.row.status == "ACTIVE" && self.row.user_type == "INTERNAL"
    }
    /// A self-signup user (kn-dev spec p5/11 → The fences): `PORTAL`, `PENDING_ACTIVATION`, its
    /// `signupPendingUntil` set and in the future. Only `PORTAL_SIGNUP` admits one.
    pub fn signup_user(&self) -> bool {
        self.row.tenant_active
            && self.row.status == "PENDING_ACTIVATION"
            && self.row.user_type == "PORTAL"
            && self.row.signup_pending
    }
    /// A user an org node invitation created and nobody activated yet (kn-dev spec p9/07 R22,
    /// decided 2026-12-13): `INTERNAL` or `PORTAL`, `PENDING_ACTIVATION`, not a self-signup user.
    /// Only a link marked `activates_user` may go to one, and redeeming it activates the user.
    pub fn invitee_pending(&self) -> bool {
        self.row.tenant_active
            && self.row.status == "PENDING_ACTIVATION"
            && matches!(self.row.user_type.as_str(), "INTERNAL" | "PORTAL")
            && !self.row.signup_pending
    }
    /// Whether a mail of `purpose` may still go to this target. An invite and an admin reset
    /// are `INTERNAL` only; a portal sign-in link is `PORTAL` only; a signup link only a signup
    /// user's (kn-dev spec p5/11 → The fences); every other purpose any active own-password user.
    pub fn admits(&self, purpose: super::crypto::Purpose) -> bool {
        use super::crypto::Purpose;
        match purpose {
            Purpose::FirstPassword | Purpose::AdminReset => self.active_internal(),
            Purpose::MagicLink | Purpose::PortalInvite => {
                self.row.tenant_active && self.row.status == "ACTIVE" && self.row.user_type == "PORTAL"
            }
            Purpose::PortalSignup => self.signup_user(),
            Purpose::PasswordReset
            | Purpose::EmailVerification
            | Purpose::PasswordChanged
            | Purpose::AccountLocked
            | Purpose::AccountUnlocked
            | Purpose::MfaEnrolled
            | Purpose::MfaReset
            | Purpose::MfaLocked
            | Purpose::AccessGranted
            | Purpose::ImpersonationNotice => self.active_password_user(),
        }
    }
    /// The stored recipient, which is also the login. Only a `SERVICE` row has none (kn-dev spec
    /// p4/02 C14), and neither check above admits one: a caller refuses on `None` as it does on
    /// an ineligible target, never sends to or compares against an empty address.
    pub fn recipient(&self) -> Option<&str> {
        self.row.email.as_deref()
    }
}
/// Reads only through Core's already-guarded projection and compares the complete semantic
/// generation/coordination to the external privileged observation. None is a deleted target;
/// no fabricated generation is attached to its SUPERSEDED result.
pub async fn target(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    observed: &SubjectObservation,
    deadline: Instant,
) -> Result<Option<Current>, Error> {
    lock.check(tx).map_err(|_| Error::Unavailable)?;
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error::Unavailable)?;
    tokio::time::timeout(remaining, async {
        let row = core_identity_data::security::target(tx, lock.user())
            .await
            .map_err(|_| Error::Unavailable)?;
        let clock_started = Instant::now();
        let now = sql::fresh_now(tx).await.map_err(|_| Error::Unavailable)?;
        if Instant::now() >= deadline {
            return Err(Error::Unavailable);
        }
        let Some(row) = row else {
            return Ok(None);
        };
        let coordination = Coordination {
            incarnation: row.coordination.incarnation,
            revision: row.coordination.revision.clone(),
        };
        if !observed.current(
            tx.tenant().as_uuid(),
            lock.user(),
            &coordination,
            &row.subject_generation,
            now,
        ) {
            return Err(Error::Replan);
        }
        let deadline = observed
            .effective_deadline(now, clock_started)
            .map_err(|_| Error::Unavailable)?;
        observed
            .bind_deadline(tx, now, clock_started)
            .map_err(|_| Error::Unavailable)?;
        let generation = Generation::parse(&row.subject_generation, tx.tenant().as_uuid(), lock.user())
            .map_err(|_| Error::Unavailable)?;
        Ok(Some(Current {
            row,
            generation,
            protected: observed.platform_admin(),
            now,
            clock_started,
            deadline,
        }))
    })
    .await
    .map_err(|_| Error::Unavailable)?
}
