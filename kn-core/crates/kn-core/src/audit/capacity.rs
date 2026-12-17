//! The settings of core's capacity view and the storage states of a tenant (spec p2/11 → Audit
//! capacity). The view itself is `kn_audit::CapacityView`; the pending pass fills it, so a request
//! reads memory only.

use std::time::Duration;

use kn_audit::{CapacitySettings, StorageState};
use kn_db::TenantTx;
use kn_settings::View;

/// `audit.pending.max-bytes`.
pub const ORDINARY_BYTES: &str = "audit.pending.max-bytes";
/// `audit.pending.containment-bytes`.
pub const CONTAINMENT_BYTES: &str = "audit.pending.containment-bytes";
/// `audit.intake.max-pending-bytes`.
pub const INTAKE_BYTES: &str = "audit.intake.max-pending-bytes";
/// `audit.member.max-per-minute`.
pub const MEMBER_PER_MINUTE: &str = "audit.member.max-per-minute";
/// `audit.event.charge-bytes`.
pub const CHARGE_BYTES: &str = "audit.event.charge-bytes";
/// `audit.pending.republish-seconds`.
pub const REPUBLISH_SECONDS: &str = "audit.pending.republish-seconds";
/// `audit.capacity.refresh-ms`.
pub const REFRESH_MS: &str = "audit.capacity.refresh-ms";
/// `audit.storage.max-bytes`.
pub const STORAGE_BYTES: &str = "audit.storage.max-bytes";
/// `audit.storage.intake-close-percent`.
pub const INTAKE_CLOSE_PERCENT: &str = "audit.storage.intake-close-percent";

const STORAGE_DEFAULT: u64 = 10_737_418_240;
const INTAKE_PERCENT_DEFAULT: u64 = 50;

const USAGE: &str = "SELECT stored_bytes FROM audit_storage_usage WHERE tenant_id = $1";

/// `view`'s capacity settings.
pub fn settings(view: &View) -> CapacitySettings {
    let seeded = CapacitySettings::default();
    CapacitySettings {
        ordinary_bytes: view.u64_or(ORDINARY_BYTES, seeded.ordinary_bytes),
        containment_bytes: view.u64_or(CONTAINMENT_BYTES, seeded.containment_bytes),
        intake_bytes: view.u64_or(INTAKE_BYTES, seeded.intake_bytes),
        member_per_minute: view.u64_or(MEMBER_PER_MINUTE, seeded.member_per_minute),
        charge_bytes: view.u64_or(CHARGE_BYTES, seeded.charge_bytes),
        republish: Duration::from_secs(view.u64_or(REPUBLISH_SECONDS, seeded.republish.as_secs())),
        refresh: Duration::from_millis(view.u64_or(
            REFRESH_MS,
            u64::try_from(seeded.refresh.as_millis()).unwrap_or(u64::MAX),
        )),
    }
}

/// The storage states of `stored` bytes under `view`'s limits: `intake` closes at its percent of
/// the watermark, `ordinary` at the watermark, `containment` past it by its margin.
pub fn storage_state(stored: u64, view: &View) -> StorageState {
    let watermark = view.u64_or(STORAGE_BYTES, STORAGE_DEFAULT);
    let percent = view.u64_or(INTAKE_CLOSE_PERCENT, INTAKE_PERCENT_DEFAULT);
    let margin = view.u64_or(CONTAINMENT_BYTES, CapacitySettings::default().containment_bytes);
    state_of(stored, watermark, percent, margin)
}

fn state_of(stored: u64, watermark: u64, percent: u64, margin: u64) -> StorageState {
    let intake = u128::from(watermark) * u128::from(percent) / 100;
    StorageState {
        at_watermark: stored >= watermark,
        past_margin: stored >= watermark.saturating_add(margin),
        intake_closed: u128::from(stored) >= intake,
    }
}

/// The tenant's stored bytes, from the row the writer and intake keep.
pub(crate) async fn stored_bytes(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let stored: Option<i64> = sqlx::query_scalar(USAGE).bind(tenant).fetch_optional(tx.conn()).await?;
    Ok(stored.and_then(|bytes| u64::try_from(bytes).ok()).unwrap_or(0))
}

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use kn_audit::catalog::Lane;
    use kn_audit::{CapacitySettings, CapacityView, Levels, Metrics};
    use uuid::Uuid;

    use super::state_of;

    fn view(settings: CapacitySettings) -> Arc<CapacityView> {
        let meter = opentelemetry::global::meter("test");
        Arc::new(CapacityView::new(settings, Metrics::new(&meter)))
    }

    fn small() -> CapacitySettings {
        CapacitySettings {
            ordinary_bytes: 100,
            containment_bytes: 50,
            intake_bytes: 10,
            ..CapacitySettings::default()
        }
    }

    /// Spec p2/11 → Audit capacity: lanes are per tenant.
    #[test]
    fn tenants_do_not_share_a_lane() {
        let view = view(small());
        let (full, other) = (Uuid::now_v7(), Uuid::now_v7());
        let levels = Levels {
            ordinary: 100,
            ..Levels::default()
        };
        view.record_levels(full, levels, small());
        assert!(!view.is_open(full, Lane::Ordinary));
        assert!(view.is_open(other, Lane::Ordinary));
    }

    /// A lane's level is what the pass recorded: pending records and, on a source with windows, the
    /// open windows' repeats, which the pass adds before recording.
    #[test]
    fn lane_level_counts_pending_and_open_windows() {
        let view = view(small());
        let tenant = Uuid::now_v7();
        let pending = 60;
        let repeats = 40;
        let levels = Levels {
            ordinary: pending + repeats,
            ..Levels::default()
        };
        view.record_levels(tenant, levels, small());
        assert!(!view.is_open(tenant, Lane::Ordinary));
    }

    #[test]
    fn tenant_with_no_view_is_open() {
        let view = view(small());
        let tenant = Uuid::now_v7();
        for lane in [Lane::Ordinary, Lane::Containment, Lane::Intake] {
            assert!(view.is_open(tenant, lane));
        }
    }

    /// Platform entries have no lane, so nothing can gate them.
    #[test]
    fn platform_events_have_no_lane() {
        for entry in kn_audit::catalog::ENTRIES {
            assert_eq!(
                entry.lane.is_none(),
                entry.scope == kn_audit::Scope::Platform,
                "{}",
                entry.name
            );
        }
    }

    /// The lane holds exactly these entries, and `token.reuse-detected` is the only one with no
    /// user to name: every other needs an account it is about (a module principal's, spec p4/02
    /// C25, for `module-principal.*`).
    #[test]
    fn only_reuse_is_anonymous_in_containment() {
        let containment: Vec<&str> = kn_audit::catalog::ENTRIES
            .iter()
            .filter(|entry| entry.lane == Some(Lane::Containment))
            .map(|entry| entry.name)
            .collect();
        assert_eq!(
            containment,
            [
                "token.reuse-detected",
                "token.dpop-mismatch",
                "password.changed",
                "claim-link.revoked",
                "pat.revoked",
                "user.status-changed",
                "module-principal.suspended",
                "module-principal.retired",
                "tenant-module.disabled",
                "tenant-module.uninstalled",
                "tenant-module.failed",
                "connected-app-principal.suspended",
                "connected-app-principal.retired",
                "connected-app.secret-deleted",
                "connected-app.grant-revoked",
                "connected-app.grants-revoked",
                "consent.withdrawn",
                "federated-identity.unlinked",
                "impersonation.started",
                "impersonation.ended",
                "federation.backchannel-logout",
            ]
        );
    }

    #[test]
    fn storage_states_close_in_order() {
        let open = state_of(49, 100, 50, 10);
        assert!(!open.intake_closed && !open.at_watermark && !open.past_margin);
        let intake = state_of(50, 100, 50, 10);
        assert!(intake.intake_closed && !intake.at_watermark);
        let watermark = state_of(100, 100, 50, 10);
        assert!(watermark.at_watermark && !watermark.past_margin);
        assert!(state_of(110, 100, 50, 10).past_margin);
    }
}
