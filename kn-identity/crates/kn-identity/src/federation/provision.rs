//! Just-in-time provisioning in the callback (kn-dev spec p5/07 → The callback): the create
//! branch where p5/06 would refuse `no-account`, the reapply on a linked sign-in, the refusal
//! mapping of core's answers, and the `jit` link written under the user's lock.
//!
//! Core evaluates the rules from its own provider row; kn-identity sends only the verified
//! identity (the SHA-256 of `sub`, never `sub`) and the claims the row names. No transaction or
//! lock is held across the core call (rule 8).

use kn_config::Secret;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::link::Stop;
use super::reasons;
use crate::audit::attempt::Attempt;
use crate::audit::coalesce::Extra;
use crate::audit::{Staged, events};
use crate::core_client::provisioning::{
    self, Mode, Outcome, ProvisionError, Provisioned, Provisioning, Request, subject_sha256,
};
use crate::store::sql;
use crate::store::sql::federation::{self as links, VIA_JIT};
use crate::web::{Identity, TenantCtx};

/// The `PENDING_ACTIVATION` status.
pub const PENDING: &str = "PENDING_ACTIVATION";
/// `sign-in.succeeded`'s `provisioned` for a created user's first sign-in.
pub const CREATED: &str = "created";
/// `sign-in.succeeded`'s `provisioned` for a reapply that wrote.
pub const UPDATED: &str = "updated";
/// `sign-in.succeeded`'s `provisioned` for a `PENDING_ACTIVATION` user the sign-in activated
/// (kn-dev spec p10/14 R3).
pub const ACTIVATED: &str = "activated";

/// A refusal with its audit details (`code`, `claim`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The stop.
    pub stop: Stop,
    /// Core's error code, when the reason carries it.
    pub code: Option<String>,
    /// `PROVISIONING_CONDITION`'s claim pointer.
    pub claim: Option<String>,
}

impl From<Stop> for Refused {
    fn from(stop: Stop) -> Self {
        Self {
            stop,
            code: None,
            claim: None,
        }
    }
}

impl Refused {
    /// `base` with this refusal's details.
    pub fn extra(&self, base: Extra) -> Extra {
        Extra {
            code: self.code.clone(),
            claim: self.claim.clone(),
            ..base
        }
    }
}

/// The codes `sign-in.failed` may carry (the catalog's closed enum).
const DETAIL_CODES: [&str; 7] = [
    "PROVISIONING_OFF",
    "PROVISIONING_CEILING",
    "PROVISIONING_DOMAIN",
    "PROVISIONING_CONDITION",
    "QUOTA_EXCEEDED",
    "AUTH_METHODS_LOCKOUT",
    "PROVISIONING_INVALID",
];

/// Core's answer as a sign-in refusal (spec → Refusals). `user` is the identified user, if any.
pub fn refusal(error: &ProvisionError, mode: Mode, user: Option<Uuid>) -> Refused {
    let ProvisionError::Refused { code, claim, .. } = error else {
        return Stop::Unavailable.into();
    };
    let with_code = |reason: &'static str| Refused {
        stop: Stop::Refused(reason, user),
        code: DETAIL_CODES.contains(&code.as_str()).then(|| code.clone()),
        claim: None,
    };
    match code.as_str() {
        "TENANT_NOT_FOUND" | "PROVIDER_NOT_FOUND" => Stop::Refused(reasons::PROVIDER_UNAVAILABLE, user).into(),
        "PROVISIONING_OFF" if mode == Mode::Create => with_code(reasons::NO_ACCOUNT),
        "PROVISIONING_DOMAIN" => with_code(reasons::PROVISIONING_NOT_ALLOWED),
        "PROVISIONING_CONDITION" => Refused {
            claim: claim.clone(),
            ..with_code(reasons::PROVISIONING_NOT_ALLOWED)
        },
        "PROVISIONING_EMAIL_TAKEN" => Stop::Refused(reasons::PROVISIONING_CONFLICT, user).into(),
        "PROVISIONING_UNMAPPED" => Stop::Refused(reasons::PROFILE_UNMAPPED, user).into(),
        "PROVISIONING_USER" => Stop::Refused(reasons::USER_NOT_ACTIVE, user).into(),
        // Kn-dev spec p9/09 R15, R16: core's own domain check on a node-bound create.
        "PROVISIONING_DOMAIN_NOT_VERIFIED" => Stop::Refused(reasons::EMAIL_DOMAIN_NOT_VERIFIED, user).into(),
        // PROVISIONING_CEILING (kn-dev spec p9/09 R16, R17: the profile over the node's ceiling;
        // `meta.reason` is not kept), PROVISIONING_OFF on a reapply, QUOTA_EXCEEDED, AUTH_METHODS_LOCKOUT,
        // PROVISIONING_INVALID, and any code this release does not know.
        _ => with_code(reasons::PROVISIONING_REFUSED),
    }
}

/// The verified identity a provisioning call names.
pub struct Identified<'a> {
    /// The `oidc-providers` row's name.
    pub provider: &'a str,
    /// The state's issuer.
    pub issuer: &'a str,
    /// `sub`.
    pub subject: &'a Secret<String>,
    /// The verified ID token's payload.
    pub claims: &'a Map<String, Value>,
}

/// Calls core's route in `mode` (`email` on a create, `user` on a reapply).
///
/// # Errors
///
/// The mapped refusal, or unavailable.
pub async fn call(
    state: &Identity,
    ctx: &TenantCtx,
    provisioning: &Provisioning,
    who: &Identified<'_>,
    mode: Mode,
    email: Option<&str>,
    user: Option<Uuid>,
) -> Result<Provisioned, Refused> {
    let request = Request {
        mode,
        provider: who.provider.to_owned(),
        issuer: who.issuer.to_owned(),
        subject_sha256: subject_sha256(who.subject.expose()),
        email: email.map(str::to_owned),
        user_id: user,
        email_verified: (mode == Mode::Create && who.claims.get("email_verified") == Some(&Value::Bool(true)))
            .then_some(true),
        claims: provisioning.claims(who.claims),
    };
    let answer = state.core.provision_federated_user(ctx.id(), &request).await;
    let answer = answer.map_err(|error| refusal(&error, mode, user))?;
    let expected = match mode {
        Mode::Create => matches!(answer.outcome, Outcome::Created | Outcome::Existing),
        Mode::Reapply => matches!(answer.outcome, Outcome::Updated | Outcome::Unchanged),
        Mode::Activate => answer.outcome == Outcome::Updated,
    };
    if !expected || answer.user.user_type != crate::core_client::sign_in::INTERNAL {
        return Err(Stop::Unavailable.into());
    }
    Ok(answer)
}

/// The `jit` link of the user core answered (step 2): one `TenantTx` under the user's lock that
/// re-reads the link of (`issuer`, `sub`) and inserts it when none exists, staging
/// `federated-identity.linked` (`via: jit`). Written whatever the user's status. The link's id.
///
/// # Errors
///
/// `already-linked` (another user's link of this identity, or another link of this issuer for
/// the user), or unavailable.
pub async fn link(
    state: &Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    who: &Identified<'_>,
    user: &provisioning::User,
    org_node: Option<Uuid>,
) -> Result<Uuid, Stop> {
    let scope = ctx.scope().ok_or(Stop::Unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/provision"))
        .await
        .map_err(|_| Stop::Unavailable)?;
    let lock = sql::lock_user(&mut tx, user.user_id)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let current = links::by_subject(&mut tx, who.issuer, who.subject.expose())
        .await
        .map_err(|_| Stop::Unavailable)?;
    if let Some(found) = current {
        if found.user_id != user.user_id {
            return Err(Stop::Refused(reasons::ALREADY_LINKED, Some(user.user_id)));
        }
        // Kn-dev spec p9/09 R35.
        if found.org_node_id != org_node {
            return Err(Stop::Refused(reasons::LINK_NODE_MISMATCH, Some(user.user_id)));
        }
        tx.commit().await.map_err(|_| Stop::Unavailable)?;
        return Ok(found.id);
    }
    if links::of_user_and_issuer(&mut tx, &lock, who.issuer)
        .await
        .map_err(|_| Stop::Unavailable)?
        .is_some()
    {
        return Err(Stop::Refused(reasons::ALREADY_LINKED, Some(user.user_id)));
    }
    let id = Uuid::now_v7();
    if !links::insert(
        &mut tx,
        &lock,
        id,
        who.provider,
        who.issuer,
        who.subject.expose(),
        VIA_JIT,
        &user.email,
        org_node,
    )
    .await
    .map_err(|_| Stop::Unavailable)?
    {
        return Err(Stop::Refused(reasons::ALREADY_LINKED, Some(user.user_id)));
    }
    let event = attempt
        .stamp(events::federated_identity_linked(
            user.user_id,
            id,
            who.provider,
            VIA_JIT,
        ))
        .build()
        .map_err(|_| Stop::Unavailable)?;
    let mut staged = Staged::new();
    staged
        .enqueue(&state.audit, &mut tx, event)
        .await
        .map_err(|_| Stop::Unavailable)?;
    staged.commit(&state.audit, tx).await.map_err(|_| Stop::Unavailable)?;
    crate::metrics::federated_identity_linked(VIA_JIT);
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: &str, claim: Option<&str>) -> ProvisionError {
        ProvisionError::Refused {
            status: 409,
            code: code.to_owned(),
            claim: claim.map(str::to_owned),
        }
    }

    /// Spec → Refusals: each core answer's reason and details.
    #[test]
    fn refusals_map_to_their_reasons() {
        let user = Some(Uuid::nil());
        let cases = [
            ("PROVIDER_NOT_FOUND", Mode::Create, reasons::PROVIDER_UNAVAILABLE, None),
            ("TENANT_NOT_FOUND", Mode::Reapply, reasons::PROVIDER_UNAVAILABLE, None),
            (
                "PROVISIONING_OFF",
                Mode::Create,
                reasons::NO_ACCOUNT,
                Some("PROVISIONING_OFF"),
            ),
            (
                "PROVISIONING_OFF",
                Mode::Reapply,
                reasons::PROVISIONING_REFUSED,
                Some("PROVISIONING_OFF"),
            ),
            (
                "PROVISIONING_DOMAIN",
                Mode::Create,
                reasons::PROVISIONING_NOT_ALLOWED,
                Some("PROVISIONING_DOMAIN"),
            ),
            (
                "PROVISIONING_EMAIL_TAKEN",
                Mode::Create,
                reasons::PROVISIONING_CONFLICT,
                None,
            ),
            ("PROVISIONING_UNMAPPED", Mode::Reapply, reasons::PROFILE_UNMAPPED, None),
            ("PROVISIONING_USER", Mode::Reapply, reasons::USER_NOT_ACTIVE, None),
            (
                "PROVISIONING_DOMAIN_NOT_VERIFIED",
                Mode::Create,
                reasons::EMAIL_DOMAIN_NOT_VERIFIED,
                None,
            ),
            (
                "PROVISIONING_CEILING",
                Mode::Reapply,
                reasons::PROVISIONING_REFUSED,
                Some("PROVISIONING_CEILING"),
            ),
            (
                "QUOTA_EXCEEDED",
                Mode::Create,
                reasons::PROVISIONING_REFUSED,
                Some("QUOTA_EXCEEDED"),
            ),
            (
                "AUTH_METHODS_LOCKOUT",
                Mode::Reapply,
                reasons::PROVISIONING_REFUSED,
                Some("AUTH_METHODS_LOCKOUT"),
            ),
            (
                "PROVISIONING_INVALID",
                Mode::Create,
                reasons::PROVISIONING_REFUSED,
                Some("PROVISIONING_INVALID"),
            ),
            ("SOMETHING_NEW", Mode::Create, reasons::PROVISIONING_REFUSED, None),
        ];
        for (code, mode, reason, detail) in cases {
            let found = refusal(&refused(code, None), mode, user);
            assert_eq!(found.stop, Stop::Refused(reason, user), "{code}");
            assert_eq!(found.code.as_deref(), detail, "{code}");
            assert_eq!(found.claim, None, "{code}");
        }
        let condition = refusal(&refused("PROVISIONING_CONDITION", Some("/groups")), Mode::Create, None);
        assert_eq!(condition.stop, Stop::Refused(reasons::PROVISIONING_NOT_ALLOWED, None));
        assert_eq!(condition.code.as_deref(), Some("PROVISIONING_CONDITION"));
        assert_eq!(condition.claim.as_deref(), Some("/groups"));
        let down = refusal(&ProvisionError::Unavailable("x".to_owned()), Mode::Create, None);
        assert_eq!(down.stop, Stop::Unavailable);
    }
}
