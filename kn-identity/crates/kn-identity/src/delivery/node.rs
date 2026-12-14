//! The node an identity mail carries (kn-dev spec p9/08 R17, C8).
//!
//! When kn-identity queues a mail to a user it records the node of the user's default assignment,
//! by 02 R15's default rule ([`crate::assignments::default_pick`] without a picker): the live
//! assignment used last, else the only live one, else the live one created first; the root for a
//! user with none. The assignments are the rows core's user lookup answers (`user-lookup.v1`
//! `assignments`, `core_identity_data::assignments::live_of`), read in the queueing transaction
//! under the user lock, so no remote call runs beneath it (`fence`) and the node is the one of the
//! same snapshot as the recipient.
//!
//! The node is frozen with the intent (`identity.delivery_intent.org_node_id`, and the sealed
//! port-call input `orgNode`), so a retry never changes it, and every mailed link that opens an
//! identity page carries it as `kn_org_node` ([`link`]). The root is never sent. A page's branding
//! node never decides it: the mail follows the recipient, not the page that asked for it (C8).

use kn_config::Secret;
use kn_db::TenantTx;
use uuid::Uuid;

use super::store;
use crate::core_client::LiveAssignment;
use crate::store::sql::UserLock;

/// The locked user's default node in `tx`'s tenant, `None` for the root (R17).
///
/// # Errors
///
/// The lock is not `tx`'s, or the read failed.
pub async fn of_recipient(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Option<Uuid>, store::Error> {
    lock.check(tx).map_err(|_| store::Error::Invalid)?;
    let tenant = tx.tenant().as_uuid();
    let rows = core_identity_data::assignments::live_of(tx, lock.user()).await?;
    let live: Vec<LiveAssignment> = rows.into_iter().map(live_assignment).collect();
    Ok(default_node(tenant, &live))
}

/// The assignments an invited `PENDING_ACTIVATION` user will hold once its link activates it,
/// read in `tx` under its lock (kn-dev spec p9/07 R22): what its portal invite is offered by.
///
/// # Errors
///
/// The lock is not `tx`'s, or the read failed.
pub async fn invitee_live(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Vec<LiveAssignment>, store::Error> {
    lock.check(tx).map_err(|_| store::Error::Invalid)?;
    let rows = core_identity_data::assignments::invitee_live_of(tx, lock.user()).await?;
    let mut live = Vec::with_capacity(rows.len());
    for row in rows {
        // Kn-dev spec p9/09 R18: a node-bound method is judged on the path. Core's lookup, which
        // also carries the node's sign-in policy, does not answer a pending user; the policy's
        // `allowedMethods` is judged again when the activated user's code is issued (the
        // assignment pick, R26).
        let path = core_identity_data::assignments::path_of(tx, row.org_node_id).await?;
        let mut assignment = live_assignment(row);
        assignment.org_node_path = path;
        live.push(assignment);
    }
    Ok(live)
}

/// Core's listed assignment as the lookup's member.
fn live_assignment(row: core_identity_data::assignments::Listed) -> LiveAssignment {
    LiveAssignment {
        id: row.id,
        org_node_id: row.org_node_id,
        org_node_name: row.org_node_name,
        org_node_type_display_name: row.org_node_type_display_name,
        profile_id: row.profile_id,
        profile_name: row.profile_name,
        last_used_at: row.last_used_at,
        created_at: row.created_at,
        // The path and policy are core's lookup's; `invitee_live` adds the path.
        org_node_path: Vec::new(),
        sign_in_policy: None,
    }
}

/// 02 R15's default rule over `live` (core's order): its node, `None` for the root or for none.
pub fn default_node(tenant: Uuid, live: &[LiveAssignment]) -> Option<Uuid> {
    crate::assignments::default_pick(live, |_| true, false)
        .map(|assignment| assignment.org_node_id)
        .filter(|node| *node != tenant)
}

/// A mailed link `url` (the token in its fragment) with `kn_org_node=<node>` in its query, unless
/// the node is the root (R17, 08 R15 (c)).
pub fn link(url: Secret<String>, node: Option<Uuid>) -> Secret<String> {
    match node {
        Some(_) => Secret::new(crate::pages::branding::with_node(url.expose(), node)),
        None => url,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use jiff::Timestamp;

    use super::*;

    fn live(n: u128, node: Uuid, last: Option<i64>, created: i64) -> LiveAssignment {
        LiveAssignment {
            id: Uuid::from_u128(n),
            org_node_id: node,
            org_node_name: format!("node {n}"),
            org_node_type_display_name: "Customer".to_owned(),
            profile_id: Uuid::from_u128(200 + n),
            profile_name: "Standard User".to_owned(),
            last_used_at: last.map(|s| Timestamp::from_second(s).unwrap()),
            created_at: Timestamp::from_second(created).unwrap(),
            org_node_path: Vec::new(),
            sign_in_policy: None,
        }
    }

    /// 02 R15: used last, else the only one, else created first; the root is `None`.
    #[test]
    fn the_default_rule_picks_the_node() {
        let tenant = Uuid::from_u128(1);
        let (a, b) = (Uuid::from_u128(10), Uuid::from_u128(11));
        assert_eq!(default_node(tenant, &[]), None);
        assert_eq!(default_node(tenant, &[live(1, tenant, None, 1)]), None);
        assert_eq!(default_node(tenant, &[live(1, a, None, 1)]), Some(a));
        let used = [live(1, b, Some(50), 9), live(2, a, None, 1)];
        assert_eq!(default_node(tenant, &used), Some(b));
        let none_used = [live(1, b, None, 9), live(2, a, None, 1)];
        assert_eq!(default_node(tenant, &none_used), Some(a));
        let root_first = [live(1, a, None, 9), live(2, tenant, None, 1)];
        assert_eq!(default_node(tenant, &root_first), None);
    }

    #[test]
    fn the_link_keeps_the_token_in_the_fragment() {
        let node = Uuid::from_u128(7);
        let url = || Secret::new("https://id.example/acme/claim#tok".to_owned());
        assert_eq!(link(url(), None).expose(), "https://id.example/acme/claim#tok");
        assert_eq!(
            link(url(), Some(node)).expose(),
            &format!("https://id.example/acme/claim?kn_org_node={node}#tok")
        );
    }
}
