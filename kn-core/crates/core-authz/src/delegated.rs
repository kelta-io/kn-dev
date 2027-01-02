//! The two-sided decision of a delegated request (kn-dev spec p5/01 C11; a security path, rule
//! 10): a module acting for its caller passes only where the caller passes as themself **and**
//! the install's delegation profile, a grant set only, grants it.
//!
//! One choke point: admission builds the request's principal once ([`crate::principal::delegate`],
//! called by [`crate::caller::Authenticator::signed_in`], the record gate's caller read and every
//! hook's re-read through the gate's evidence). That principal carries
//!
//! - `system_permissions`: only what both sides hold, `API_ACCESS` always holding on the delegation
//!   side, so `has()`, `granted()`, the pinned permissions and the route and setting checks see the
//!   intersection;
//! - `platform_admin = false`, whatever the caller holds (as a run identity, spec p3/06 C2);
//! - [`core_identity_data::me::Principal::delegation`], the delegation profile every object
//!   decision ([`crate::compiler::Compiled::decide`]) and field decision ([`fields`]) also asks.
//!
//! What comes from the caller alone: the rows (owner scope, sharing, row predicates), the
//! owner-exempt and create-scope facts, and the profile's settings. What comes from the
//! delegation side: whether the action is granted at all, and each field's visibility, which is
//! the stricter of the two. A guest is never delegated: a delegated assertion always names a user.
//! The bundle compiles the delegation profile as any profile, so a change of either profile
//! recompiles as any profile change does (spec p2/14).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use core_identity_data::me::{MANAGE_TENANTS, Principal};
use core_metadata::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead};
use core_metadata::store::Record;
use core_metadata::{Actor, WriteError};
use core_model::Collection;
use serde_json::Value;

use crate::access::CatalogEntry;
use crate::compiler::{Decision, Input};
use crate::field_access::{FieldTable, ProfileFields};

/// The `POST` routes that compute and change nothing (kn-dev spec p8/06 R4), by path after the
/// tenant slug: a delegated request to one of them has read intent, so a read-only grant passes
/// its permission check. A code constant, as `REFUSED_TYPES` is: adding a route here is a
/// security review, never data.
pub const COMPUTE_ONLY: &[&str] = &[
    "/api/tenant-module-plans",
    "/api/admin/config/plans",
    "/api/admin/config/exports",
    "/api/formula-checks",
    "/api/document-previews",
    "/api/form-template-inspections",
    "/api/form-template-previews",
    // Kn-dev spec p8/45 R36: a mail drawn with sample values, neither sent nor kept.
    "/api/message-template-previews",
    "/api/tenant-module-health-checks",
    // Kn-dev spec p11/01 R46: a report is checked and run, and nothing is kept.
    "/api/report-checks",
    "/api/report-previews",
    // Kn-dev spec p11/02 R44: a live run's log row is the caller's own and changes no data; a
    // background run is refused to a delegated caller.
    "/api/report-runs",
    "/api/report-drills",
    // Kn-dev spec p11/03 R38: what one figure's change is made of, worked out and not kept.
    "/api/report-drivers",
];

/// Whether a request is a read (kn-dev spec p8/06 R4): `GET` or `HEAD`, or a `POST` to a
/// [`COMPUTE_ONLY`] path. `path` is the request path after the tenant slug.
pub fn read_intent(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method;
    *method == Method::GET
        || *method == Method::HEAD
        || (*method == Method::POST && COMPUTE_ONLY.contains(&path.trim_end_matches('/')))
}

/// The system permission the delegation side always holds (C11).
pub const API_ACCESS: &str = "API_ACCESS";

/// Types a delegated caller never writes, on any path (kn-dev spec p5/15 C7 (a), (c)): the
/// settings writer's proofs read the caller's own profile, and an `apis` item names where a
/// tenant's data goes out (kn-dev spec p6/10 C15: who may send data out is a person's decision,
/// as `MANAGE_EGRESS` is never delegation-grantable). The record gate refuses them, a config plan
/// reports their steps `unwritable` with reason `delegated`, and the types list serves them
/// `writable: false`.
pub const REFUSED_TYPES: &[&str] = &[kn_settings::SETTING_VALUES, core_metadata::apis::COLLECTION];

/// Types whose record-route writer proves on the caller's own profile, so the record gate refuses
/// a delegated write of them (C11; kn-dev spec p5/15 C7 (b)). A config apply decides their checks
/// on the meet pinned at admission instead, so they stay writable there.
pub const PROFILE_PROOF_TYPES: &[&str] = &[crate::views::UI_VIEWS, crate::slots::UI_SLOT_ASSIGNMENTS];

/// The types a delegated save writes inactive (C12, kn-dev spec p5/15 C9): the `delegated-draft`
/// hook's bound list, the plan's `activation-needs-session` rule and its deactivation rule.
pub const DRAFT_TYPES: &[&str] = &["flows", "scheduled-jobs", "form-templates"];

/// Whether a delegated write of `collection` is refused on the record routes.
pub fn record_route_refuses(collection: &str) -> bool {
    REFUSED_TYPES.contains(&collection) || PROFILE_PROOF_TYPES.contains(&collection)
}

/// The delegation side of `principal`, as the bundle decides it: the caller's user id and type
/// with the delegation profile, never a platform admin. `None` on a request that is not delegated.
/// Only its `allows()` is read: its owner condition is never a scope (rows are the caller's).
pub fn side(principal: &Principal) -> Option<Principal> {
    let delegation = principal.delegation?;
    let mut side = principal.clone();
    side.profile_id = Some(delegation.profile_id);
    side.platform_admin = false;
    side.delegation = None;
    side.read_only_system.clear();
    Some(side)
}

/// The caller's decision, kept only where the delegation side grants the action: rows, owner
/// scope and sharing stay the caller's (C11).
pub fn conjoin(caller: Decision, granted: bool) -> Decision {
    if granted { caller } else { Decision::Deny }
}

/// The system permissions `principal` holds by the bundle's `input`: its profile's, and for a
/// delegated request only those the delegation profile holds too (`API_ACCESS` always does).
/// Never `MANAGE_TENANTS`. What every reader of a bundle profile's permission names calls,
/// instead of reading `input.profiles` by the caller's raw profile id.
pub fn held(input: &Input, principal: &Principal) -> BTreeSet<String> {
    let of = |id| {
        input
            .profiles
            .get(&id)
            .map(|profile| profile.permissions.clone())
            .unwrap_or_default()
    };
    let mut caller: BTreeSet<String> = principal.profile_id.map(of).unwrap_or_default();
    caller.remove(MANAGE_TENANTS);
    match principal.delegation {
        None => caller,
        Some(delegation) => {
            let delegated = of(delegation.profile_id);
            caller
                .into_iter()
                .filter(|name| name == API_ACCESS || delegated.contains(name))
                .collect()
        }
    }
}

/// Whether `principal` holds `permission` by the bundle's `input` ([`held`]); `MANAGE_TENANTS` is
/// the platform-admin flag, which a delegated principal never has.
pub fn holds(input: &Input, principal: &Principal, permission: &str) -> bool {
    if permission == MANAGE_TENANTS {
        return principal.platform_admin && principal.delegation.is_none();
    }
    held(input, principal).contains(permission)
}

/// Whether `principal` holds `permission` for a read by the bundle's `input` (kn-dev spec p8/06
/// R4): [`holds`], or, on a delegated request, the caller's own profile holds it and the
/// delegation profile reads it (`readOnlySystem`). The one bundle reader of
/// [`crate::compiler::ProfileInput::read_only`] outside the compiler; a write check calls
/// [`holds`].
pub fn holds_for_read(input: &Input, principal: &Principal, permission: &str) -> bool {
    if holds(input, principal, permission) {
        return true;
    }
    let (Some(delegation), Some(own)) = (principal.delegation, principal.profile_id) else {
        return false;
    };
    permission != MANAGE_TENANTS
        && input
            .profiles
            .get(&own)
            .is_some_and(|profile| profile.permissions.contains(permission))
        && input
            .profiles
            .get(&delegation.profile_id)
            .is_some_and(|profile| profile.read_only.contains(permission))
}

/// Kn-dev spec p5/16 C6: whether `principal` may call a direct module action that needs
/// `permission` (always the action's module's own, spec p5/16 C1). The one decision
/// `GET /api/module-actions` and `POST /api/module-action-calls` ask.
///
/// The caller's own profile must hold `permission`, read without the intersection (on a delegated
/// request [`held`] keeps only what both sides hold, and `delegatedDirectActions` is not a
/// permission of the delegation profile). On a delegated request the delegation side must also
/// pass: its profile holds `permission`, or it has `delegatedDirectActions` and `permission` is
/// delegation-grantable ([`crate::compiler::ProfileInput::direct_actions`]). Never
/// `MANAGE_TENANTS`, which no profile holds. This is the one raw read of a caller's profile for a
/// delegated request outside [`held`] (spec p5/01 C11's scan names it).
pub fn may_call_direct(input: &Input, principal: &Principal, permission: &str) -> bool {
    if permission == MANAGE_TENANTS {
        return false;
    }
    let caller = principal
        .profile_id
        .and_then(|id| input.profiles.get(&id))
        .is_some_and(|profile| profile.permissions.contains(permission));
    if !caller {
        return false;
    }
    let Some(delegation) = principal.delegation else {
        return true;
    };
    input
        .profiles
        .get(&delegation.profile_id)
        .is_some_and(|side| side.permissions.contains(permission) || side.direct_actions.contains(permission))
}

/// Kn-dev spec p5/16 C6: what a delegation profile with `delegatedDirectActions` passes for a
/// direct action: every name of `catalog` that is not in `not_delegable` (`delegationGrantable:
/// false` or `platformOnly`), and never `MANAGE_TENANTS`.
pub fn direct_action_grants(catalog: &[CatalogEntry], not_delegable: &BTreeSet<String>) -> BTreeSet<String> {
    catalog
        .iter()
        .filter(|entry| entry.name != MANAGE_TENANTS && !entry.platform_only && !not_delegable.contains(&entry.name))
        .map(|entry| entry.name.clone())
        .collect()
}

/// `principal`'s field decisions in `table`: its profile's, and for a delegated request the
/// stricter of both profiles per field (`HIDDEN` over `READ_ONLY` over `VISIBLE`), a write
/// closed when either side closes it, a collection read only when both read it. `None` when the
/// caller has no profile in the table. A delegation profile the table does not hold reads as no
/// grant at all: nothing readable, no governance (the object decision denies it too).
pub fn fields<'a>(table: &'a FieldTable, principal: &Principal) -> Option<Cow<'a, ProfileFields>> {
    let caller = table.profile(principal.profile_id?)?;
    match principal.delegation {
        None => Some(Cow::Borrowed(caller)),
        Some(delegation) => {
            let empty = ProfileFields::default();
            let side = table.profile(delegation.profile_id).unwrap_or(&empty);
            Some(Cow::Owned(caller.meet(side)))
        }
    }
}

/// Whether the write of `context` comes from a delegated request (C12): the gate's evidence of a
/// user acting through a module, by `amr` or by a run's `actorVia` (C21).
pub fn is_delegated_write(context: &HookContext<'_>) -> bool {
    let Actor::User { via, .. } = context.actor else {
        return false;
    };
    via.is_some()
        || context
            .user_authorization
            .is_some_and(|evidence| evidence.amr() == core_metadata::Amr::Delegated)
        || context
            .user_authorization
            .and_then(crate::records::trusted_evidence)
            .is_some_and(|evidence| evidence.via().is_some())
}

/// `flows` and `scheduled-jobs` (C12, Q3): a flow, schedule or trigger a delegated request saves or
/// edits is saved inactive, so an agent drafts and a person switches it on. `active` is written
/// `false` on every such create and update, so the request cannot activate one either.
#[derive(Debug)]
pub struct DelegatedDraft;

impl DelegatedDraft {
    /// Binds the hook on each of `collections`.
    pub fn bind(builder: HooksBuilder, collections: &[&str]) -> HooksBuilder {
        let hook = Arc::new(Self);
        collections.iter().fold(builder, |builder, collection| {
            builder.normalize(collection, "delegated-draft", hook.clone())
        })
    }
}

impl NormalizeHook for DelegatedDraft {
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if is_delegated_write(&context) {
            body.insert(ACTIVE.to_owned(), Value::Bool(false));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Decides on the write's evidence, never on a stored value.
        Vec::new()
    }
}

/// The switch a delegated save turns off.
pub const ACTIVE: &str = "active";

#[cfg(test)]
mod tests;
