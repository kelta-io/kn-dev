//! The caller's authority, the one place a route reads it from core (kn-dev spec p5/01 C11,
//! p8/06 R4, R5(b)).
//!
//! A signed-in caller (`amr` `oidc`) is read with `GET /internal/principals/{tenantId}/{userId}`:
//! their own profile. A delegated request (`amr` `delegated`, the assertion's `act`) is read with
//! `?via=<act.sub>`: the two-sided meet of the caller and the install's grant set, its read-only
//! set apart, never a platform admin. A permission check then carries R4's intent: a `GET` or
//! `HEAD` passes on `systemPermissions` or `readOnlySystemPermissions`; any other method on
//! `systemPermissions` only. The source scan `scans::delegated_reads_use_via` keeps every
//! delegated decision here.
//!
//! [`other_user`] is the per-user routes' other-user branch (kn-dev spec p9/07 R25): core's
//! identity-security admission judges the credential's bound assignment, root or not, and the
//! target's ownership (R24). There is no local `MANAGE_USERS` check beside it.

use axum::http::Method;
use kn_service::assertion::{Amr, Assertion};
use uuid::Uuid;

use crate::core_client::security::{self, Action};
use crate::core_client::{CoreApi, CoreError, Principal};

/// R4's intent of a permission check, from the method alone (never from a tag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    /// `GET` or `HEAD`. kn-identity has no compute-only `POST`.
    Read,
    /// Every other method.
    Write,
}

impl Intent {
    /// The intent of a request with `method`.
    pub fn of(method: &Method) -> Self {
        if method == Method::GET || method == Method::HEAD {
            Self::Read
        } else {
            Self::Write
        }
    }
}

/// What a caller may do, read once per request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    /// The user's principal (for a delegated request, the meet: `platformAdmin` false).
    pub principal: Principal,
    /// The read-only meet of a delegated request; empty for any other.
    read_only: Vec<String>,
    /// The install's service principal of a delegated request.
    via: Option<Uuid>,
}

impl Authority {
    /// Whether the caller holds `permission` for a check of `intent`.
    pub fn holds(&self, permission: &str, intent: Intent) -> bool {
        self.principal.system_permissions.iter().any(|p| p == permission)
            || (intent == Intent::Read && self.read_only.iter().any(|p| p == permission))
    }

    /// Whether the caller is a platform admin: never for a delegated request.
    pub fn platform_admin(&self) -> bool {
        self.via.is_none() && self.principal.platform_admin
    }

    /// The install a delegated request acts through.
    pub fn via(&self) -> Option<Uuid> {
        self.via
    }
}

/// Kn-dev spec p9/07 R25: core's admission of `action` on another user `target` of the
/// request's tenant, for the credential the assertion binds (a session or a PAT, at the root or
/// below it). Every caller of the other-user branch asks it; the caller's own branch never does.
///
/// # Errors
///
/// Core's refusal as it answered it: `NotFound` (a target a non-root binding does not own, or
/// none), `Forbidden` (no `MANAGE_USERS` on the bound profile), `Unauthorized`, or `Unavailable`
/// (an outage, or an admission that is not current). The route maps it: a list answers an empty
/// page for a refusal, a get or a command `404` (R25).
pub async fn other_user(
    state: &crate::web::Identity,
    ctx: &crate::web::TenantCtx,
    action: Action,
    target: Uuid,
) -> Result<(), security::Error> {
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    let resource = security::Resource::User { user_id: target };
    let request = security::AdmissionRequest::for_context(ctx, action, ctx.id(), resource)?;
    let admission = state.core.security_admit(request, deadline).await?;
    if admission.current(action, ctx.id(), resource, state.clock.now()) {
        Ok(())
    } else {
        Err(security::Error::Unavailable)
    }
}

/// Whether `assertion` is a delegated request: `amr` `delegated` with its `act`.
pub fn is_delegated(assertion: &Assertion) -> bool {
    assertion.amr == Some(Amr::Delegated)
}

/// The authority of `user` in `tenant` for the request `assertion` verified, read with the
/// assertion's assignment (`aid`, kn-dev spec p9/02 C14): its profile and permissions. A
/// delegated request is read through its `act.sub` and nothing else; one without `act`, or any
/// request without a binding, or whose assignment is not live at its `nid`, is no caller
/// (`NotFound`, which every route answers `403`).
pub async fn read(core: &dyn CoreApi, assertion: &Assertion, tenant: Uuid, user: Uuid) -> Result<Authority, CoreError> {
    let Some(binding) = assertion.binding else {
        return Err(CoreError::NotFound);
    };
    let bound = crate::assignments::Bound {
        assignment: binding.assignment,
        node: binding.node,
    };
    // The edge applied the credential's cutoff (R34); here the assignment is live now.
    let live = |read: Option<&crate::core_client::AssignmentState>| {
        crate::assignments::judge(read, bound, jiff::Timestamp::MAX).is_ok()
    };
    if is_delegated(assertion) {
        let Some(via) = assertion.actor else {
            return Err(CoreError::NotFound);
        };
        let read = core.principal_via(tenant, user, via, binding.assignment).await?;
        if !live(read.principal.assignment.as_ref()) {
            return Err(CoreError::NotFound);
        }
        let mut principal = read.principal;
        principal.platform_admin = false;
        return Ok(Authority {
            principal,
            read_only: read.read_only_system_permissions,
            via: Some(via),
        });
    }
    let principal = self::bound(core, assertion, tenant, user).await?;
    Ok(Authority {
        principal,
        read_only: Vec::new(),
        via: None,
    })
}

/// The principal of `user` read with the assertion's assignment (`aid`, kn-dev spec p9/02 C14):
/// its profile, permissions and platform-admin flag. An assertion without a binding, or whose
/// assignment is not live at its `nid`, is no caller (`NotFound`).
///
/// # Errors
///
/// [`CoreError`].
pub async fn bound(
    core: &dyn CoreApi,
    assertion: &Assertion,
    tenant: Uuid,
    user: Uuid,
) -> Result<Principal, CoreError> {
    let Some(binding) = assertion.binding else {
        return Err(CoreError::NotFound);
    };
    let principal = core
        .principal_at(tenant, user, crate::core_client::At::Assignment(binding.assignment))
        .await?;
    let bound = crate::assignments::Bound {
        assignment: binding.assignment,
        node: binding.node,
    };
    if crate::assignments::judge_principal(&principal, bound, jiff::Timestamp::MAX).is_err() {
        return Err(CoreError::NotFound);
    }
    Ok(principal)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::StubCore;

    fn assertion(tenant: Uuid, user: Uuid, amr: Amr, actor: Option<Uuid>) -> Assertion {
        Assertion {
            tenant,
            subject: Some(user),
            amr: Some(amr),
            actor,
            read_only: false,
            issued_at: 0,
            expires_at: 0,
            credential: None,
            client_ip: None,
            host_node: None,
            web_enrollment: None,
            guest_media_admission: None,
            resource: None,
            app: None,
            binding: Some(kn_service::assertion::testing::default_binding(tenant, user)),
        }
    }

    /// R5(b): a delegated request reads through `via`, its read-only set passes a read only, and it
    /// is never a platform admin; a session reads the raw principal.
    #[tokio::test]
    async fn a_delegated_read_is_two_sided() {
        let core = StubCore::default();
        let tenant = core.add_tenant("acme");
        let user = core.add_user(tenant, "ada@example.test").user_id;
        core.change_principal(tenant, user, |p| {
            p.system_permissions = vec!["MANAGE_USERS".to_owned(), "MANAGE_CONNECTED_APPS".to_owned()];
            p.platform_admin = true;
        });
        let via = Uuid::now_v7();
        core.put_via(tenant, user, via, &["API_ACCESS"], &["MANAGE_CONNECTED_APPS"]);

        let session = read(&core, &assertion(tenant, user, Amr::Oidc, None), tenant, user)
            .await
            .unwrap();
        assert!(session.holds("MANAGE_USERS", Intent::Write));
        assert!(session.platform_admin());
        assert_eq!(session.via(), None);

        let delegated = read(&core, &assertion(tenant, user, Amr::Delegated, Some(via)), tenant, user)
            .await
            .unwrap();
        assert_eq!(delegated.via(), Some(via));
        assert!(!delegated.platform_admin());
        assert!(delegated.holds("MANAGE_CONNECTED_APPS", Intent::Read));
        assert!(!delegated.holds("MANAGE_CONNECTED_APPS", Intent::Write));
        assert!(
            !delegated.holds("MANAGE_USERS", Intent::Read),
            "the user's own grant alone is not the meet"
        );
        assert_eq!(core.via_reads(), [(tenant, user, via)]);

        // A delegated assertion without `act`, or another install, is no caller.
        assert!(matches!(
            read(&core, &assertion(tenant, user, Amr::Delegated, None), tenant, user).await,
            Err(CoreError::NotFound)
        ));
        assert!(matches!(
            read(
                &core,
                &assertion(tenant, user, Amr::Delegated, Some(Uuid::now_v7())),
                tenant,
                user
            )
            .await,
            Err(CoreError::NotFound)
        ));
    }

    #[test]
    fn the_intent_comes_from_the_method() {
        assert_eq!(Intent::of(&Method::GET), Intent::Read);
        assert_eq!(Intent::of(&Method::HEAD), Intent::Read);
        for method in [Method::POST, Method::DELETE, Method::PATCH, Method::PUT] {
            assert_eq!(Intent::of(&method), Intent::Write);
        }
    }
}
