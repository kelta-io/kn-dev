//! The tenant lifecycle (spec p1/06 C4): `ACTIVE ↔ SUSPENDED`, `ACTIVE` or `SUSPENDED →
//! DECOMMISSIONED`. `DECOMMISSIONED` is terminal and keeps its slug taken (R10).
//! `PROVISIONING → ACTIVE` is the converter's alone (Phase 7), so no API transition leaves
//! `PROVISIONING`.

use kn_service::TenantStatus;

/// The error code of a refused transition.
pub const INVALID_STATUS_TRANSITION: &str = "INVALID_STATUS_TRANSITION";

/// A transition the lifecycle does not allow: `409` [`INVALID_STATUS_TRANSITION`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Tenant status cannot change from '{from}' to '{to}'")]
pub struct InvalidTransition {
    /// The current status.
    pub from: TenantStatus,
    /// The status asked for.
    pub to: TenantStatus,
}

/// Whether a platform admin may move a tenant from `from` to `to`. Writing the current status
/// again is not a transition and is allowed, except on a `DECOMMISSIONED` tenant, which no
/// write may change.
pub fn check_transition(from: TenantStatus, to: TenantStatus) -> Result<(), InvalidTransition> {
    use TenantStatus::{Active, Decommissioned, Suspended};
    let allowed = match (from, to) {
        (Decommissioned, _) => false,
        (from, to) if from == to => true,
        (Active, Suspended) | (Suspended, Active) | (Active | Suspended, Decommissioned) => true,
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(InvalidTransition { from, to })
    }
}

/// Whether any write may change a tenant with `status` (a `DECOMMISSIONED` tenant takes none).
pub fn is_writable(status: TenantStatus) -> bool {
    status != TenantStatus::Decommissioned
}

#[cfg(test)]
mod tests {
    use kn_service::TenantStatus::{self, Active, Decommissioned, Provisioning, Suspended};

    use super::*;

    /// C4: every pair of statuses against the table.
    #[test]
    fn transition_table() {
        let allowed: &[(TenantStatus, TenantStatus)] = &[
            (Provisioning, Provisioning),
            (Active, Active),
            (Active, Suspended),
            (Active, Decommissioned),
            (Suspended, Suspended),
            (Suspended, Active),
            (Suspended, Decommissioned),
        ];
        for from in TenantStatus::ALL {
            for to in TenantStatus::ALL {
                let want = allowed.contains(&(from, to));
                assert_eq!(check_transition(from, to).is_ok(), want, "{from} -> {to}");
            }
        }
        assert!(!is_writable(Decommissioned));
        assert!(
            TenantStatus::ALL
                .into_iter()
                .filter(|s| !is_writable(*s))
                .eq([Decommissioned])
        );
    }
}
