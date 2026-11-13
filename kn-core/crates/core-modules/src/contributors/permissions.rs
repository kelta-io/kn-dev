//! The one-writer rule for `user-entitlements` (kn-dev spec p4/13 C3).
//!
//! An install's consent may hold `create`, `edit` or `delete` on `user-entitlements` only when no
//! other install of the tenant's consent holds one. Every install counts, enabled or disabled: a
//! disabled writer's rows still grant. The check is a pure function over the declared grants and
//! the other installs' stored grants; the install API reads those inside the plan's or the apply's
//! transaction, under the tenant guard every apply takes (spec p4/03 C14, C30), so two applies
//! cannot both pass.

use crate::installs::Finding;
use crate::installs::grants;
use crate::principals::{Grants, RecordAction};

/// The collection only one module writes (spec p4/13 C1).
pub const ENTITLEMENTS: &str = "user-entitlements";
/// The blocker's code.
pub const WRITER_CONFLICT: &str = "ENTITLEMENTS_WRITER_CONFLICT";

/// Another install of the tenant: its module id and its consented grants (`enabled` or not).
#[derive(Clone, Debug)]
pub struct Install {
    /// The module id.
    pub module_id: String,
    /// What its consent grants.
    pub grants: Grants,
    /// Whether it is enabled. Informational: a disabled install counts all the same.
    pub enabled: bool,
}

impl Install {
    /// An install from its stored row.
    pub fn of(module_id: &str, stored: &serde_json::Value, enabled: bool) -> Self {
        Self {
            module_id: module_id.to_owned(),
            grants: grants::of_stored(stored),
            enabled,
        }
    }
}

/// Whether `grants` holds a write on `user-entitlements`.
pub fn writes(grants: &Grants) -> bool {
    grants
        .objects
        .iter()
        .any(|o| o.collection == ENTITLEMENTS && o.actions.iter().any(|a| *a != RecordAction::Read))
}

/// The blockers for `module_id`'s declared `grants` among the tenant's `others` (every install but
/// this module's own): one `ENTITLEMENTS_WRITER_CONFLICT` at each object grant that writes
/// `user-entitlements`, naming the first other writer by module id in `meta.writer`.
pub fn one_writer(module_id: &str, declared: &Grants, others: &[Install]) -> Vec<Finding> {
    let Some(writer) = others
        .iter()
        .filter(|other| other.module_id != module_id && writes(&other.grants))
        .map(|other| other.module_id.as_str())
        .min()
    else {
        return Vec::new();
    };
    declared
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.collection == ENTITLEMENTS && o.actions.iter().any(|a| *a != RecordAction::Read))
        .map(|(i, _)| {
            Finding::at(
                WRITER_CONFLICT,
                format!("Another module already writes {ENTITLEMENTS}: {writer}"),
                &format!("/permissions/objects/{i}"),
            )
            .with_meta(serde_json::json!({ "writer": writer }))
        })
        .collect()
}

#[cfg(test)]
mod tests;
