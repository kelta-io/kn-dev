//! The settings of kn-identity's capacity view (spec p2/11 → Audit capacity). The view itself is
//! `kn_audit::CapacityView`, one per process in [`crate::web::Identity`]'s audit queue; the pending
//! pass fills it, so a request reads memory only.

use std::time::Duration;

use kn_audit::CapacitySettings;

use crate::settings::Values;

/// `audit.pending.max-bytes`.
pub const ORDINARY_BYTES: &str = "audit.pending.max-bytes";
/// `audit.pending.containment-bytes`.
pub const CONTAINMENT_BYTES: &str = "audit.pending.containment-bytes";
/// `audit.member.max-per-minute`.
pub const MEMBER_PER_MINUTE: &str = "audit.member.max-per-minute";
/// `audit.event.charge-bytes`.
pub const CHARGE_BYTES: &str = "audit.event.charge-bytes";
/// `audit.pending.republish-seconds`.
pub const REPUBLISH_SECONDS: &str = "audit.pending.republish-seconds";
/// `audit.capacity.refresh-ms`.
pub const REFRESH_MS: &str = "audit.capacity.refresh-ms";

/// `values`' capacity settings. These keys are core's: each falls back to its seeded value until
/// core's layers name it.
pub fn settings(values: &Values) -> CapacitySettings {
    let seeded = CapacitySettings::default();
    CapacitySettings {
        ordinary_bytes: values.core_u64(ORDINARY_BYTES).unwrap_or(seeded.ordinary_bytes),
        containment_bytes: values.core_u64(CONTAINMENT_BYTES).unwrap_or(seeded.containment_bytes),
        intake_bytes: seeded.intake_bytes,
        member_per_minute: values.core_u64(MEMBER_PER_MINUTE).unwrap_or(seeded.member_per_minute),
        charge_bytes: values.core_u64(CHARGE_BYTES).unwrap_or(seeded.charge_bytes),
        republish: values
            .core_u64(REPUBLISH_SECONDS)
            .map_or(seeded.republish, Duration::from_secs),
        refresh: values
            .core_u64(REFRESH_MS)
            .map_or(seeded.refresh, Duration::from_millis),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use kn_audit::catalog::Lane;
    use kn_audit::{AuditEvent, CapacityView, Levels, Metrics};
    use uuid::Uuid;

    use super::*;

    fn view() -> Arc<CapacityView> {
        Arc::new(CapacityView::new(
            CapacitySettings::default(),
            Metrics::new(&opentelemetry::global::meter("test")),
        ))
    }

    fn limited() -> CapacitySettings {
        CapacitySettings {
            ordinary_bytes: 100,
            containment_bytes: 50,
            ..CapacitySettings::default()
        }
    }

    /// C15: a lane is one tenant's on this source.
    #[test]
    fn tenants_do_not_share_a_lane() {
        let view = view();
        let (full, other) = (Uuid::now_v7(), Uuid::now_v7());
        let levels = Levels {
            ordinary: 100,
            ..Levels::default()
        };
        view.record_levels(full, levels, limited());
        assert!(!view.is_open(full, Lane::Ordinary));
        assert!(view.is_open(other, Lane::Ordinary));
    }

    /// C15: a lane's level is its records' charges plus open windows' repeats, which the pass adds
    /// to `ordinary` (`audit::pending::it` reads them from the database).
    #[test]
    fn lane_level_counts_pending_and_open_windows() {
        let view = view();
        let tenant = Uuid::now_v7();
        let (records, repeats) = (60, 40);
        let levels = Levels {
            ordinary: records,
            ..Levels::default()
        };
        view.record_levels(tenant, levels, limited());
        assert!(view.is_open(tenant, Lane::Ordinary));
        let levels = Levels {
            ordinary: records + repeats,
            ..Levels::default()
        };
        view.record_levels(tenant, levels, limited());
        assert!(!view.is_open(tenant, Lane::Ordinary));
    }

    /// C15: a tenant the pass has not visited is open.
    #[test]
    fn tenant_with_no_view_is_open() {
        let view = view();
        assert!(view.is_open(Uuid::now_v7(), Lane::Ordinary));
        assert!(view.is_open(Uuid::now_v7(), Lane::Containment));
    }

    /// C15: kn-identity's every entry is a tenant entry, and platform entries have no lane to draw
    /// on (they are core's).
    #[test]
    fn platform_events_have_no_lane() {
        let entry = kn_audit::catalog::entry("tenant.created").unwrap();
        assert_eq!(entry.lane, None);
        assert!(AuditEvent::builder("tenant.created").build().is_err());
    }

    /// C15 (containment): the lane's anonymous entries are reuse and the DPoP mismatch; every other containment entry
    /// of this source is `password.changed` or `claim-link.revoked`, whose self-acted events draw
    /// on `ordinary`, or an admin's or the reconcile's end of a connected app's access (kn-dev spec
    /// p5/08 C22: `connected-app.secret-deleted`, `.grant-revoked`, `.grants-revoked`), or a user's
    /// withdrawal of an app's consent (kn-dev spec p5/09 C13: `consent.withdrawn`), or the end of
    /// a bound family whose token left its device (kn-dev spec p8/03 R8: `token.dpop-mismatch`,
    /// anonymous like reuse: the token endpoint has no signed-in actor).
    #[test]
    fn only_reuse_is_anonymous_in_containment() {
        let containment: Vec<&str> = kn_audit::catalog::ENTRIES
            .iter()
            .filter(|e| e.lane == Some(Lane::Containment) && e.produced_by(crate::audit::PRODUCER))
            .map(|e| e.name)
            .collect();
        assert_eq!(
            containment.iter().copied().collect::<std::collections::BTreeSet<_>>(),
            [
                "claim-link.revoked",
                "connected-app.grant-revoked",
                "connected-app.grants-revoked",
                "connected-app.secret-deleted",
                "consent.withdrawn",
                "federated-identity.unlinked",
                // Kn-dev spec p10/14 R24: the back-channel logout has no signed-in actor.
                "federation.backchannel-logout",
                // Kn-dev spec p10/14 R49: a staff user's opened and ended impersonation.
                "impersonation.ended",
                "impersonation.started",
                "password.changed",
                "token.dpop-mismatch",
                "token.reuse-detected",
                // Kn-dev spec p9/07 R22: an invitee's activation by its invitation link.
                "user.status-changed"
            ]
            .into_iter()
            .collect()
        );
    }
}

#[cfg(test)]
mod it {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::audit::it::fast;
    use crate::audit::pending::it::pass;
    use crate::it::{Check, stack_with};

    /// C15: the pass reads each tenant in its own transaction, so the view fills per tenant.
    #[sqlx::test(migrations = false)]
    async fn pass_runs_in_one_tenant_tx_each(pool: PgPoolOptions, connect: PgConnectOptions) {
        let values = [fast(), vec![(super::ORDINARY_BYTES, json!(1))]].concat();
        let s = stack_with(pool, connect, values, false).await;
        assert!(matches!(s.check("nobody@example.test", "wrong").await, Check::Failed));
        pass(&s).await;
        assert!(
            s.h.state
                .audit
                .capacity()
                .is_open(uuid::Uuid::now_v7(), kn_audit::Lane::Ordinary)
        );
    }
}
