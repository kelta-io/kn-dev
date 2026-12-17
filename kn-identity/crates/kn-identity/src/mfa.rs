//! Multi-factor authentication (kn-dev spec p5/05): the TOTP factor, recovery codes, the rule that
//! asks for them after a sign-in method succeeded, the MFA step of an interactive sign-in (the
//! ticket and the routes `I/mfa/*`), and the admin resource `I/mfa-factors`.
//!
//! **The invariant** (C6): no session or token reaches a user whose step is not *nothing*, except
//! through the step's completion. [`crate::oidc::signin::start_session`] and
//! [`crate::oidc::signin::start_session_with`] take a [`SecondFactorDone`], which only
//! [`decide`] (step nothing) and the completion in [`flow`] construct, so a new sign-in path cannot
//! compile around the step.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core_client::sign_in::SignInMethod;
use crate::store::sql::UserLock;

pub mod api;
pub mod flow;
pub mod ops;
pub mod qr;
pub mod recovery;
pub mod rule;
pub mod seal;
pub mod store;
pub mod ticket;
pub mod totp;

#[cfg(test)]
pub(crate) mod it;

/// The kind of the one factor this slice serves.
pub const TOTP: &str = "totp";

/// The second factor a sign-in completed with (C6, C15): the session records it, the audit entry
/// carries it, the ID token's `amr` shows it (C18).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecondFactor {
    /// A TOTP code.
    Totp,
    /// A recovery code.
    RecoveryCode,
    /// The enrolment, which proved a TOTP code.
    Enrolled,
    /// The identity provider's `amr`, accepted by the rule's `acceptAmr` (C3).
    Idp,
}

impl SecondFactor {
    /// The audit value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Totp => "totp",
            Self::RecoveryCode => "recovery-code",
            Self::Enrolled => "enrolled",
            Self::Idp => "idp",
        }
    }
}

/// The proof that the MFA step of a sign-in is behind it (C6 → The invariant). Constructed only in
/// this module: by [`decide`] when the step is nothing, and by the completion of a step. It carries
/// what the session records: the ID token's `amr` (C18) and the second factor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondFactorDone {
    amr: Vec<String>,
    second_factor: Option<SecondFactor>,
    recovery_codes_left: Option<u32>,
    method: Option<crate::session::MethodId>,
    idp_acr_matched: bool,
}

impl SecondFactorDone {
    fn new(method_kind: &str, second_factor: Option<SecondFactor>, idp: &[String], left: Option<u32>) -> Self {
        Self {
            amr: crate::oidc::claims::session_amr(method_kind, second_factor, idp),
            second_factor,
            recovery_codes_left: left,
            method: None,
            idp_acr_matched: false,
        }
    }

    /// The forced change's ticket carries the value of the sign-in it continues (C6 → Order): the
    /// ticket is written only by [`crate::password::forced::start`], which takes a
    /// [`SecondFactorDone`] and stores these parts.
    pub(crate) fn carried(
        amr: Vec<String>,
        second_factor: Option<SecondFactor>,
        method: Option<crate::session::MethodId>,
    ) -> Self {
        Self {
            amr,
            second_factor,
            recovery_codes_left: None,
            method,
            idp_acr_matched: false,
        }
    }

    /// (kn-dev spec p9/09 R34) The method the sign-in proved, which the session records.
    pub fn method(&self) -> Option<crate::session::MethodId> {
        self.method
    }

    /// Sets the method the sign-in proved: the MFA step's completion, whose method is re-read
    /// under the lock (C6).
    pub(crate) fn set_method(&mut self, method: crate::session::MethodId) {
        self.method = Some(method);
    }

    /// (kn-dev spec p10/14 R17) Whether the provider's `acr` equalled an `acceptAcr` value.
    pub fn idp_acr_matched(&self) -> bool {
        self.idp_acr_matched
    }

    /// The session's `amr`.
    pub fn amr(&self) -> &[String] {
        &self.amr
    }

    /// The second factor, `None` when the rule asked for none.
    pub fn second_factor(&self) -> Option<SecondFactor> {
        self.second_factor
    }

    /// With a recovery code: the codes left.
    pub fn recovery_codes_left(&self) -> Option<u32> {
        self.recovery_codes_left
    }
}

/// C4's answer for a sign-in under the user lock.
#[derive(Debug)]
pub enum Decision {
    /// The step is nothing: the sign-in goes on.
    Done(SecondFactorDone),
    /// A challenge (the factor's id) or an enrolment (`None`).
    Step(Option<Uuid>),
}

/// C4 for the locked user after `method` succeeded, judged on `target` (the bound assignment's
/// profile and node, kn-dev spec p9/09 R27): reads the user's factor in `tx`.
///
/// # Errors
///
/// The database.
pub async fn decide(
    tx: &mut kn_db::TenantTx<'_>,
    lock: &UserLock,
    method: &SignInMethod,
    target: rule::Target<'_>,
    idp: rule::Idp<'_>,
) -> Result<Decision, sqlx::Error> {
    lock.check(tx)?;
    let factor = store::factor_of(tx, lock.user()).await?;
    Ok(match rule::decide(method, target, factor.is_some(), idp) {
        rule::Step::Challenge => Decision::Step(factor.map(|f| f.id)),
        rule::Step::Enrol => Decision::Step(None),
        rule::Step::Nothing { idp, acr_matched } => {
            let factor = (!idp.is_empty() || acr_matched).then_some(SecondFactor::Idp);
            let mut done = SecondFactorDone::new(&method.kind, factor, &idp, None);
            done.idp_acr_matched = acr_matched;
            done.set_method(crate::session::MethodId::of(method));
            Decision::Done(done)
        }
    })
}
