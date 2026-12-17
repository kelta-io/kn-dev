//! The org assignment a grant is bound to (kn-dev spec p9/02 R11 to R23, R29, R30, R33, R34).
//!
//! - [`Bound`]: the assignment and its node, as a grant row stores them (C4); [`Pick`] adds the
//!   time it was picked, which a code carries to its redemption (R17).
//! - [`judge`]: whether a credential bound at a time still stands for an assignment as core reads
//!   it (`principal.v1` `assignment`): live (`ACTIVE`, its node not effectively suspended) and
//!   bound after its cutoff, in whole seconds, equal counting as before (R34). Every re-check
//!   (redemption, refresh, switch, device redemption, the user rule) goes through it.
//! - [`default_pick`]: R11 (b) and (c), and for a non-interactive grant R15's last rule.
//! - [`allowed`] (with [`node_allows`], [`verdict`], [`allows_any`]), [`mfa_profile`] and
//!   [`needs_step_up`]: R33 with kn-dev spec p9/09 R26 and R27, the sign-in method's user types,
//!   `profiles`, method node and the node's `allowedMethods` judged on the user's live
//!   assignments, and the MFA rule on the picked one's profile and node, the same on every
//!   authentication path. [`method_allows`] is the profile-only half, for a path with no
//!   assignment yet.
//! - [`record_use`]: R16, core's `lastUsedAt` after the binding's commit; a failure is logged and
//!   decides nothing.
//! - [`picker`]: the picker page and its post (R12).

pub mod picker;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core_client::sign_in::SignInMethod;
use crate::core_client::{AssignmentState, LiveAssignment, Principal};
use crate::store::revoke::Reason;
use crate::web::Identity;

/// The org assignment a grant is bound to, and its node (C4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bound {
    /// `org_assignment`.
    pub assignment: Uuid,
    /// `org_node`.
    pub node: Uuid,
}

/// A binding and when it was made: a code's subject carries it to the redemption (R17).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    /// The assignment.
    pub assignment: Uuid,
    /// Its node.
    pub node: Uuid,
    /// When the assignment was last read live (R34 compares the cutoff with it).
    pub at: Timestamp,
}

impl Pick {
    /// The binding.
    pub fn bound(&self) -> Bound {
        Bound {
            assignment: self.assignment,
            node: self.node,
        }
    }

    /// The pick of `assignment`, read live at `at`.
    pub fn of(assignment: &LiveAssignment, at: Timestamp) -> Self {
        Self {
            assignment: assignment.id,
            node: assignment.org_node_id,
            at,
        }
    }

    /// The pick of the assignment a principal read answered, read live at `at`.
    pub fn of_state(assignment: &AssignmentState, at: Timestamp) -> Self {
        Self {
            assignment: assignment.id,
            node: assignment.org_node_id,
            at,
        }
    }
}

/// The assignment a code will be bound to, with the profile its token names (R11, R18).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chosen {
    /// The binding and when it was read live.
    pub pick: Pick,
    /// The assignment's profile.
    pub profile_id: Uuid,
    /// Its name.
    pub profile_name: String,
}

impl Chosen {
    /// The choice of `assignment`, read live at `at`.
    pub fn of(assignment: &LiveAssignment, at: Timestamp) -> Self {
        Self {
            pick: Pick::of(assignment, at),
            profile_id: assignment.profile_id,
            profile_name: assignment.profile_name.clone(),
        }
    }
}

/// R34: a credential bound at `bound` is dead under `cutoff` when it was bound at or before it,
/// in whole Unix seconds (equal counts as before, so it fails closed).
pub fn dead(bound: Timestamp, cutoff: Option<Timestamp>) -> bool {
    cutoff.is_some_and(|cutoff| bound.as_second() <= cutoff.as_second())
}

/// Whether a credential bound to `bound` at `at` still stands for the assignment core read
/// (`None`: missing, or another user's). The reason a revoke records when it does not: a missing
/// assignment (or one at another node) is `assignment-removed`, a node suspended now is
/// `node-suspended`, anything else (suspended now, or a cutoff the binding is not after) is
/// `assignment-suspended`.
///
/// # Errors
///
/// The [`Reason`] it ended for.
pub fn judge(read: Option<&AssignmentState>, bound: Bound, at: Timestamp) -> Result<(), Reason> {
    let Some(read) = read else {
        return Err(Reason::AssignmentRemoved);
    };
    if read.id != bound.assignment || read.org_node_id != bound.node {
        return Err(Reason::AssignmentRemoved);
    }
    if read.effectively_suspended {
        return Err(Reason::NodeSuspended);
    }
    if read.status != "ACTIVE" || dead(at, read.access_cutoff_at) {
        return Err(Reason::AssignmentSuspended);
    }
    Ok(())
}

/// [`judge`] of a principal read with `orgAssignment`.
///
/// # Errors
///
/// The [`Reason`] it ended for.
pub fn judge_principal(principal: &Principal, bound: Bound, at: Timestamp) -> Result<(), Reason> {
    judge(principal.assignment.as_ref(), bound, at)
}

/// R33 with kn-dev spec p9/09 R26 (a): whether `method`'s user types and `profiles` allow a user
/// of `user_type` holding assignments of these `profiles`, judged on profile names alone (a path
/// that has no assignment yet: the portal signup's profile). It passes when it allows at least one
/// of them; the root profile counts only as the root assignment's. A user with no live assignment
/// is judged by the user type alone (`offers(user_type, None)`: a method that names profiles
/// refuses them), so R13 answers `access_denied` "No active assignment" after authentication
/// rather than a failed sign-in. Every path that knows the live assignments takes [`allowed`],
/// [`allows_any`] or [`verdict`] instead: they add the node checks.
pub fn method_allows<'p>(method: &SignInMethod, user_type: &str, profiles: impl IntoIterator<Item = &'p str>) -> bool {
    let mut profiles = profiles.into_iter().peekable();
    if profiles.peek().is_none() {
        return method.offers(user_type, None);
    }
    profiles.any(|profile| method.offers(user_type, Some(profile)))
}

/// Kn-dev spec p9/09 R26 (b) and (c): the node half of the method check. The method node (`None`
/// for a tenant-wide method: the root, an ancestor of every node) is on the assignment's
/// `orgNodePath` (R18), and the node's `allowedMethods` is null or names the method (R24).
pub fn node_allows(method: &SignInMethod, assignment: &LiveAssignment) -> bool {
    assignment.on_path(method.org_node_id)
        && assignment
            .allowed_methods()
            .is_none_or(|names| names.contains(&method.name))
}

/// R26, the one method check every authentication path takes: whether `method` allows
/// `assignment` for a user of `user_type`. (a) its user types and `profiles` hold the user's type
/// and the assignment's profile; (b), (c) [`node_allows`].
pub fn allowed(method: &SignInMethod, user_type: &str, assignment: &LiveAssignment) -> bool {
    method.offers(user_type, Some(assignment.profile_name.as_str())) && node_allows(method, assignment)
}

/// The method check's answer for authentication (kn-dev spec p9/09 R26).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The method allows at least one live assignment (none live: the user type alone).
    Allowed,
    /// R26 (a) refuses every live assignment: the method is not offered to this user (p5/02
    /// C12: a wrong password, counted).
    NotOffered,
    /// R26 (a) allows one but (b) or (c) refuses every one: the method is not allowed at the
    /// user's nodes (R18 `method-not-allowed`; a wrong password's work, never counted).
    NotAllowed,
}

/// R26: authentication passes the method check when `method` allows at least one of `live`
/// ([`allowed`]). A user with no live assignment is judged by the user type alone, so R13 (p9/02)
/// answers `access_denied` after authentication.
pub fn verdict(method: &SignInMethod, user_type: &str, live: &[LiveAssignment]) -> Verdict {
    if live.is_empty() {
        return if method.offers(user_type, None) {
            Verdict::Allowed
        } else {
            Verdict::NotOffered
        };
    }
    if live.iter().any(|a| allowed(method, user_type, a)) {
        Verdict::Allowed
    } else if live
        .iter()
        .any(|a| method.offers(user_type, Some(a.profile_name.as_str())))
    {
        Verdict::NotAllowed
    } else {
        Verdict::NotOffered
    }
}

/// R26: whether `method` allows at least one of `live` (authentication passes the method check).
pub fn allows_any(method: &SignInMethod, user_type: &str, live: &[LiveAssignment]) -> bool {
    verdict(method, user_type, live) == Verdict::Allowed
}

/// R33 and kn-dev spec p9/09 R27: what a sign-in's MFA rule is judged on: the assignment the
/// grant will be bound to. That is `preselected` (a step-up sign-in for it) when `method` allows
/// it, else R11's default pick among the ones `method` allows (`interactive` as [`default_pick`]
/// takes it), else `root` (the root profile, no node). A path that cannot know the pick yet (the
/// picker comes after the session) judges the default pick, as the password form does
/// (`.claude/docs/oidc.md` → The assignment pick); the picker judges the picked row again.
pub fn mfa_profile<'a>(
    method: &SignInMethod,
    user_type: &str,
    live: &'a [LiveAssignment],
    preselected: Option<Uuid>,
    interactive: bool,
    root: Option<&'a str>,
) -> crate::mfa::rule::Target<'a> {
    let allows = |a: &LiveAssignment| allowed(method, user_type, a);
    let picked = match preselected {
        Some(id) => live.iter().find(|a| a.id == id && allows(a)),
        None => default_pick(live, allows, interactive),
    };
    picked.map_or(crate::mfa::rule::Target::of(root), crate::mfa::rule::Target::assignment)
}

/// The live assignments of `user`, through core's lookup by `email` (`user-lookup.v1`'s
/// `assignments`). Empty when the lookup finds no active user, or another one.
///
/// # Errors
///
/// Core was unavailable.
pub async fn live_of(
    state: &Identity,
    tenant: Uuid,
    user: Uuid,
    email: Option<&str>,
) -> Result<Vec<LiveAssignment>, crate::core_client::CoreError> {
    use crate::core_client::CoreError;
    let Some(email) = email.filter(|e| !e.is_empty()) else {
        return Ok(Vec::new());
    };
    match state.core.lookup(tenant, email).await {
        Ok(found) if found.user_id == user => Ok(found.assignments),
        Ok(_) | Err(CoreError::NotFound) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// [`live_of`] for a user known by id: its email from core's unbound principal read first.
///
/// # Errors
///
/// Core was unavailable.
pub async fn live_of_user(
    state: &Identity,
    tenant: Uuid,
    user: Uuid,
) -> Result<Vec<LiveAssignment>, crate::core_client::CoreError> {
    use crate::core_client::CoreError;
    match state.core.principal(tenant, user).await {
        Ok(principal) => live_of(state, tenant, user, principal.email.as_deref()).await,
        Err(CoreError::NotFound) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// R33 and kn-dev spec p9/09 R27, R28: whether binding a grant to `target` needs a second factor
/// the session's `amr` lacks: the method's MFA rule asks one for its profile, or its node requires
/// one, and the session's `amr` holds no `mfa` (p5/05 C18: every completed factor records it, an
/// IdP `amr` its `acceptAmr` accepted included).
pub fn needs_step_up(method: &SignInMethod, target: crate::mfa::rule::Target<'_>, amr: &[String]) -> bool {
    if amr.iter().any(|v| v == "mfa") {
        return false;
    }
    !matches!(
        crate::mfa::rule::decide(method, target, false, crate::mfa::rule::Idp::default()),
        crate::mfa::rule::Step::Nothing { .. }
    )
}

/// R11 (b), (c), and for a non-interactive grant (R15) the live assignment created first: the
/// assignment to bind without a picker, `None` when the picker decides. `live` is core's order
/// (`lastUsedAt` most recent first); `allows` is R33's method check.
pub fn default_pick(
    live: &[LiveAssignment],
    allows: impl Fn(&LiveAssignment) -> bool,
    interactive: bool,
) -> Option<&LiveAssignment> {
    // (b) the one used last, when the method allows it.
    if let Some(last) = live
        .iter()
        .filter(|a| a.last_used_at.is_some())
        .max_by_key(|a| a.last_used_at)
        && allows(last)
    {
        return Some(last);
    }
    // (c) exactly one the method allows.
    let mut allowed = live.iter().filter(|a| allows(a));
    let first = allowed.next();
    if first.is_some() && allowed.next().is_none() {
        return first;
    }
    if interactive {
        return None;
    }
    // R15: the live assignment created first that the method allows.
    live.iter()
        .filter(|a| allows(a))
        .min_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)))
}

/// Kn-dev spec p9/09 R27: the MFA target of `chosen`, an assignment picked from `live`: its
/// profile and its node's requirement. A choice `live` does not hold fails closed (the node
/// requires a factor).
pub fn target_of<'a>(live: &'a [LiveAssignment], chosen: &'a Chosen) -> crate::mfa::rule::Target<'a> {
    live.iter().find(|a| a.id == chosen.pick.assignment).map_or(
        crate::mfa::rule::Target {
            profile: Some(chosen.profile_name.as_str()),
            node: true,
        },
        crate::mfa::rule::Target::assignment,
    )
}

/// R15: the assignment a non-interactive grant (the headless link code, direct login) binds for
/// the user `found` names, signed in with `method`: [`default_pick`] without a picker. `None` when
/// the method allows none of the live assignments.
pub fn non_interactive(found: &crate::core_client::LoginMatch, method: &SignInMethod, at: Timestamp) -> Option<Chosen> {
    default_pick(&found.assignments, |a| allowed(method, &found.user_type, a), false).map(|a| Chosen::of(a, at))
}

/// R16: records `assignment`'s use with core, after the binding's commit. A failure is logged and
/// decides nothing: `lastUsedAt` only orders the picker and R11 (b).
pub async fn record_use(state: &Identity, tenant: Uuid, assignment: Uuid) {
    if let Err(error) = state.core.record_assignment_use(tenant, assignment).await {
        tracing::warn!(
            tenant_id = %tenant,
            org_assignment_id = %assignment,
            %error,
            "assignment use not recorded"
        );
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn live(n: u128, last: Option<i64>, created: i64, profile: &str) -> LiveAssignment {
        LiveAssignment {
            id: Uuid::from_u128(n),
            org_node_id: Uuid::from_u128(100 + n),
            org_node_name: format!("node {n}"),
            org_node_type_display_name: "Team".to_owned(),
            profile_id: Uuid::from_u128(200 + n),
            profile_name: profile.to_owned(),
            last_used_at: last.map(|s| Timestamp::from_second(s).unwrap()),
            created_at: Timestamp::from_second(created).unwrap(),
            org_node_path: Vec::new(),
            sign_in_policy: None,
        }
    }

    /// `live` at `node` with the path `path` (nearest first) and `allowed` methods there.
    fn at(n: u128, node: Uuid, path: &[Uuid], allowed: Option<&[&str]>) -> LiveAssignment {
        LiveAssignment {
            org_node_id: node,
            org_node_path: path.to_vec(),
            sign_in_policy: Some(crate::core_client::SignInPolicy {
                allowed_methods: allowed.map(|names| names.iter().map(|n| (*n).to_owned()).collect()),
                ..crate::core_client::SignInPolicy::default()
            }),
            ..live(n, None, 1, "Standard User")
        }
    }

    /// Kn-dev spec p9/09 R18, R26 (b): a method allows an assignment only when its node is the
    /// assignment's node or an ancestor; a tenant-wide method allows every node. Refused by (b)
    /// alone is `NotAllowed` (`method-not-allowed`), refused by (a) `NotOffered`.
    #[test]
    fn method_node_must_be_on_the_path() {
        let (root, reseller, customer, sibling) = (
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(4),
        );
        let mut bound = SignInMethod::seeded_password();
        bound.org_node_id = Some(reseller);
        let below = at(1, customer, &[customer, reseller, root], None);
        let beside = at(2, sibling, &[sibling, root], None);
        let at_root = at(3, root, &[root], None);
        let at_reseller = at(4, reseller, &[reseller, root], None);
        assert!(allowed(&bound, "INTERNAL", &below));
        assert!(allowed(&bound, "INTERNAL", &at_reseller));
        assert!(!allowed(&bound, "INTERNAL", &beside));
        assert!(!allowed(&bound, "INTERNAL", &at_root), "never the root");
        let wide = SignInMethod::seeded_password();
        for a in [&below, &beside, &at_root] {
            assert!(allowed(&wide, "INTERNAL", a));
        }
        assert_eq!(
            verdict(&bound, "INTERNAL", &[at_root.clone(), beside.clone()]),
            Verdict::NotAllowed
        );
        assert_eq!(verdict(&bound, "INTERNAL", &[at_root.clone(), below]), Verdict::Allowed);
        let mut portal_only = bound.clone();
        portal_only.user_types = vec!["PORTAL".to_owned()];
        assert_eq!(verdict(&portal_only, "INTERNAL", &[at_root]), Verdict::NotOffered);
    }

    /// Kn-dev spec p9/09 R26 (c): a node's `allowedMethods` (combined along its path by core)
    /// allows only the methods it names; `null` allows every method.
    #[test]
    fn allowed_methods_filter() {
        let (root, node) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let password = SignInMethod::seeded_password();
        let only_sso = at(1, node, &[node, root], Some(&["corp-sso"]));
        let both = at(2, node, &[node, root], Some(&["corp-sso", "password"]));
        let open = at(3, node, &[node, root], None);
        assert!(!allowed(&password, "INTERNAL", &only_sso));
        assert!(allowed(&password, "INTERNAL", &both));
        assert!(allowed(&password, "INTERNAL", &open));
        assert_eq!(
            verdict(&password, "INTERNAL", std::slice::from_ref(&only_sso)),
            Verdict::NotAllowed
        );
        assert_eq!(verdict(&password, "INTERNAL", &[only_sso, open]), Verdict::Allowed);
    }

    /// R13 with R33: no live assignment is judged by the user type, so authentication passes an
    /// unrestricted method and the pick answers `access_denied`; a method naming profiles refuses.
    #[test]
    fn no_live_assignment_is_judged_by_the_user_type() {
        let open = SignInMethod::seeded_password();
        assert!(allows_any(&open, "INTERNAL", &[]));
        let mut restricted = SignInMethod::seeded_password();
        restricted.profiles = Some(vec!["Standard User".to_owned()]);
        assert!(!allows_any(&restricted, "INTERNAL", &[]));
        assert!(allows_any(
            &restricted,
            "INTERNAL",
            &[live(1, None, 1, "Standard User")]
        ));
        assert!(!allows_any(
            &restricted,
            "INTERNAL",
            &[live(1, None, 1, "System Administrator")]
        ));
    }

    #[test]
    fn equal_seconds_count_as_before() {
        let at = Timestamp::from_second(100).unwrap();
        assert!(dead(at, Some(at)));
        assert!(dead(at + jiff::SignedDuration::from_millis(900), Some(at)));
        assert!(!dead(at + jiff::SignedDuration::from_secs(1), Some(at)));
        assert!(!dead(at, None));
    }

    #[test]
    fn the_default_rule() {
        let all = |_: &LiveAssignment| true;
        // (b) the last used.
        let list = [live(1, Some(50), 1, "A"), live(2, None, 0, "B")];
        assert_eq!(default_pick(&list, all, true).unwrap().id, Uuid::from_u128(1));
        // (b) not allowed, (c) one allowed.
        let only_b = |a: &LiveAssignment| a.profile_name == "B";
        assert_eq!(default_pick(&list, only_b, true).unwrap().id, Uuid::from_u128(2));
        // Two, none used: the picker, or (R15) the first created.
        let list = [live(1, None, 5, "A"), live(2, None, 3, "B")];
        assert!(default_pick(&list, all, true).is_none());
        assert_eq!(default_pick(&list, all, false).unwrap().id, Uuid::from_u128(2));
        assert!(default_pick(&[], all, false).is_none());
    }

    #[test]
    fn judge_names_the_reason() {
        let bound = Bound {
            assignment: Uuid::from_u128(1),
            node: Uuid::from_u128(2),
        };
        let at = Timestamp::from_second(100).unwrap();
        let read = AssignmentState {
            id: bound.assignment,
            org_node_id: bound.node,
            status: "ACTIVE".to_owned(),
            effectively_suspended: false,
            access_cutoff_at: None,
        };
        assert_eq!(judge(Some(&read), bound, at), Ok(()));
        assert_eq!(judge(None, bound, at), Err(Reason::AssignmentRemoved));
        let mut other = read.clone();
        other.org_node_id = Uuid::from_u128(3);
        assert_eq!(judge(Some(&other), bound, at), Err(Reason::AssignmentRemoved));
        let mut node = read.clone();
        node.effectively_suspended = true;
        assert_eq!(judge(Some(&node), bound, at), Err(Reason::NodeSuspended));
        let mut cut = read.clone();
        cut.access_cutoff_at = Some(at);
        assert_eq!(judge(Some(&cut), bound, at), Err(Reason::AssignmentSuspended));
        assert_eq!(
            judge(Some(&cut), bound, at + jiff::SignedDuration::from_secs(1)),
            Ok(())
        );
    }
}
