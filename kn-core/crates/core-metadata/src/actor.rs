//! Who writes (spec p1/03 → Write-pipeline contract; spec p1/06 review 2026-11-01). Every
//! pipeline write takes an [`Actor`]; there is no write without one.

use crate::error::WriteError;
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantTx};
use uuid::Uuid;

use crate::history::ChangeSource;

/// The `ui.views.*` ceilings a view write's fixed observation read (spec p2/29 annex §3).
pub type ViewCeilings = std::collections::BTreeMap<String, u64>;

/// Immutable evidence bound by the verified HTTP caller to its request's pipeline clone.
/// Not serialized, persisted, parsed from caller JSON or used to choose a trusted actor.
/// Implementations belong to the authentication gate; hooks must verify tenant/user binding.
pub trait UserAuthorization: std::any::Any + std::fmt::Debug + Send + Sync {
    /// The authenticated user's tenant.
    fn tenant(&self) -> TenantId;
    /// The authenticated user.
    fn user(&self) -> Uuid;
    /// The separately verified effective platform-admin fact, read before the TenantTx.
    fn platform_admin(&self) -> bool;
    /// Complete authorization/served-metadata version current when the gate bound this evidence.
    fn authorization_version(&self) -> core_model::AuthorizationVersion;
    /// The ceilings of a view write's preparation; `None` on every other write.
    fn view_ceilings(&self) -> Option<&ViewCeilings> {
        None
    }
    /// A prepared security write may not expand to an undeclared metadata/user footprint.
    fn permits_security_write(&self, _collection: &str, _id: Option<Uuid>) -> bool {
        true
    }
    /// Verify the complete prospective semantic result on the same narrowed connection,
    /// after all effects and before commit. Runtime implementations may not acquire pools.
    fn check_security_commit<'a, 'db>(&'a self, _tx: &'a mut TenantTx<'db>) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }
}

/// The caller of a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    /// A tenant user, through the API.
    User {
        /// The user's tenant.
        tenant_id: TenantId,
        /// The user.
        user_id: Uuid,
    },
    /// A platform administrator acting on a tenant, through the API. Never stamped into the
    /// tenant's audit columns; slice p1/06 records it in its platform audit.
    PlatformAdmin {
        /// The administrator.
        user_id: Uuid,
        /// The administrator's own tenant.
        home_tenant_id: TenantId,
    },
    /// A platform writer: `migrate`, `package-install`, `converter`, `provisioning`,
    /// `login-recording`.
    Platform(&'static str),
}

impl Actor {
    /// The label of `migrate`'s writes.
    pub const MIGRATE: Actor = Actor::Platform("migrate");
    /// The label of a package install outside `migrate` (provisioning, Phase 6 modules).
    pub const PACKAGE_INSTALL: Actor = Actor::Platform("package-install");
    /// The label of the Phase 7 converter's import.
    pub const CONVERTER_LABEL: &'static str = "converter";

    /// The user id stamped into `createdBy`, `updatedBy` and `changed_by`, and set as the
    /// envelope's `userId`: only a [`Actor::User`] of `tenant` itself. Every other actor stamps
    /// `NULL` (C27), so a foreign user id never lands in another tenant's rows.
    pub fn stamp(&self, tenant: TenantId) -> Option<Uuid> {
        match self {
            Actor::User { tenant_id, user_id } if *tenant_id == tenant => Some(*user_id),
            _ => None,
        }
    }

    /// An API caller (spec p1/06 Terms, Q2): read-only collections, server-only and
    /// system-maintained fields and the system-definition guards apply to it (R4–R6, C23). A
    /// trusted writer (`PlatformAdmin` on the platform tenant API, a platform writer) may write
    /// them; every other stage still runs.
    pub fn is_api_caller(&self) -> bool {
        matches!(self, Actor::User { .. })
    }

    /// The history's `change_source`: `API` for a user, `IMPORT` for the converter, `SYSTEM`
    /// for every other actor.
    pub fn change_source(&self) -> ChangeSource {
        match self {
            Actor::User { .. } => ChangeSource::Api,
            Actor::Platform(label) if *label == Self::CONVERTER_LABEL => ChangeSource::Import,
            _ => ChangeSource::System,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_user_of_the_tenant_is_stamped() {
        let tenant = TenantId::generate();
        let other = TenantId::generate();
        let user_id = Uuid::now_v7();
        let user = Actor::User {
            tenant_id: tenant,
            user_id,
        };
        assert_eq!(user.stamp(tenant), Some(user_id));
        assert_eq!(
            user.stamp(other),
            None,
            "a foreign user id never lands in another tenant"
        );
        let admin = Actor::PlatformAdmin {
            user_id,
            home_tenant_id: tenant,
        };
        assert_eq!(admin.stamp(tenant), None);
        assert_eq!(Actor::MIGRATE.stamp(tenant), None);
        assert_eq!(user.change_source(), ChangeSource::Api);
        assert_eq!(admin.change_source(), ChangeSource::System);
        assert_eq!(Actor::MIGRATE.change_source(), ChangeSource::System);
        assert_eq!(
            Actor::Platform(Actor::CONVERTER_LABEL).change_source(),
            ChangeSource::Import
        );
        assert!(user.is_api_caller() && !admin.is_api_caller() && !Actor::MIGRATE.is_api_caller());
    }
}
