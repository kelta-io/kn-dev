//! Who may draft a plan (R9): a caller whose meet holds the operation's `gate`. For this check
//! only, a delegated caller's read-only grants count with its full ones: drafting performs
//! nothing, and the person's own authority decides the request that carries the plan out (R15).
//! This is R4's one sanctioned union of the two sets
//! (`core_authz::delegated::tests::no_reader_merges_the_sets` names this file).

use core_identity_data::me::Principal;

/// Whether `principal` holds `permission` for drafting: a full grant or a read-only one.
pub(crate) fn holds_for_drafting(principal: &Principal, permission: &str) -> bool {
    principal.has_write(permission) || principal.read_only_system.contains(permission)
}

/// Whether `principal` may draft an operation gated by any one of `permissions` (empty: no gate).
pub(crate) fn may_draft(principal: &Principal, permissions: &[String]) -> bool {
    permissions.is_empty() || permissions.iter().any(|p| holds_for_drafting(principal, p))
}
