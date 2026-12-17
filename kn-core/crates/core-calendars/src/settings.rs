//! The settings of spec p10/20 R3, R11 and R17, read for a tenant.

use kn_db::TenantId;
use kn_settings::Settings;

use crate::Limits;

/// The depth key (R3).
pub const MAX_DEPTH: &str = "calendar.max-depth";
/// The range key (R11).
pub const MAX_RANGE_DAYS: &str = "calendar.max-range-days";
/// The shift key (R11).
pub const MAX_SHIFT_DAYS: &str = "calendar.max-shift-days";
/// The list key (R11).
pub const MAX_LIST: &str = "calendar.max-list";
/// The default calendar key (R2).
pub const DEFAULT: &str = "calendar.default";

impl Limits {
    /// `tenant`'s limits; the platform's when its settings cannot be read.
    pub async fn of(settings: &Settings, tenant: TenantId) -> Self {
        let view = match settings.tenant(tenant).await {
            Ok(view) => view,
            Err(_) => settings.platform(),
        };
        let d = Self::default();
        let int = |key: &str, default: u32| u32::try_from(view.u64_or(key, u64::from(default))).unwrap_or(default);
        Self {
            max_depth: int(MAX_DEPTH, d.max_depth).max(1),
            max_range_days: int(MAX_RANGE_DAYS, d.max_range_days).max(1),
            max_shift_days: int(MAX_SHIFT_DAYS, d.max_shift_days).max(1),
            max_list: int(MAX_LIST, d.max_list).max(1),
        }
    }
}
