//! An install's `status` (kn-dev spec p4/03 C21), derived from stored facts by one expression:
//! `tenant_module.status`, a stored generated column of migration `0070_tenant_modules.sql`.
//! [`derive`] is the same expression in Rust, for a decision taken before a row is written (the
//! notice an enable sends, the bindings an install writes); `derivation_table` pins the two
//! together.

/// The derived status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The module acknowledged a version, or it has no server: everything runs.
    Active,
    /// A first install waits for the module's acknowledgement.
    Pending,
    /// A notice was refused or never delivered: nothing runs.
    Failed,
    /// Disabled by an admin: nothing runs.
    Disabled,
}

impl Status {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Pending => "pending",
            Self::Failed => "failed",
            Self::Disabled => "disabled",
        }
    }

    /// `active` or `pending`: the wasm bindings run and the principal is active (C18, C21).
    pub fn runs_bindings(self) -> bool {
        matches!(self, Self::Active | Self::Pending)
    }
}

/// C21: `disabled` when not enabled; else `failed` with a `lastError`; else `active` without a
/// base URL or with an acknowledged version; else `pending`.
pub fn derive(enabled: bool, last_error: bool, base_url: bool, acknowledged: bool) -> Status {
    if !enabled {
        Status::Disabled
    } else if last_error {
        Status::Failed
    } else if !base_url || acknowledged {
        Status::Active
    } else {
        Status::Pending
    }
}

/// The generated column's expression, as migration 0070 writes it.
pub const EXPRESSION: &str = "CASE
            WHEN NOT enabled THEN 'disabled'
            WHEN last_error IS NOT NULL THEN 'failed'
            WHEN base_url IS NULL OR acknowledged_version IS NOT NULL THEN 'active'
            ELSE 'pending'
        END";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derivation_table() {
        for enabled in [false, true] {
            for last_error in [false, true] {
                for base_url in [false, true] {
                    for acknowledged in [false, true] {
                        let expected = match (enabled, last_error, base_url, acknowledged) {
                            (false, ..) => "disabled",
                            (true, true, ..) => "failed",
                            (true, false, false, _) | (true, false, true, true) => "active",
                            (true, false, true, false) => "pending",
                        };
                        assert_eq!(
                            derive(enabled, last_error, base_url, acknowledged).as_str(),
                            expected,
                            "enabled {enabled}, lastError {last_error}, baseUrl {base_url}, acknowledged {acknowledged}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_column_is_this_expression() {
        let migration = include_str!("../../kn-core/migrations/0070_tenant_modules.sql");
        assert!(
            migration.contains(EXPRESSION),
            "migration 0070's status column is C21's expression"
        );
    }

    #[test]
    fn bindings_run_for_active_and_pending_only() {
        assert!(Status::Active.runs_bindings());
        assert!(Status::Pending.runs_bindings());
        assert!(!Status::Failed.runs_bindings());
        assert!(!Status::Disabled.runs_bindings());
    }
}
