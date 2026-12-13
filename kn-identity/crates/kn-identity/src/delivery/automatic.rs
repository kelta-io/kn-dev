//! Automatic creation decisions consume an authenticated immutable Core receipt. Recognition
//! commits before policy P; no RPC is made with a tenant transaction or security lock held.
use super::{
    crypto::{FrozenRequest, Identity as IntentIdentity, Purpose},
    fence, store,
    trigger::Trigger,
};
use crate::audit::Staged;
use crate::audit::links::{self, Acting};
use crate::core_client::LiveAssignment;
use crate::core_client::sign_in::{PORTAL, SignInData};
use crate::{
    core_client::security::{self, AutomaticPolicy},
    store::sql,
};
use kn_db::TenantId;
use std::collections::BTreeMap;
use tokio::time::Instant;
use uuid::Uuid;

/// Constant retryable outcome; callers retain the source message without successful settlement.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("automatic identity decision unavailable")]
pub struct Unavailable;
impl From<store::Error> for Unavailable {
    fn from(_: store::Error) -> Self {
        Self
    }
}

/// Makes one canonical decision under the caller's ORIGINAL logical deadline. The caller
/// obtained and verified `trigger` outside B; a retry must acquire fresh proof within that same
/// deadline. Success means an actual durable terminal decision, never merely broker progress.
pub async fn decide(
    state: &crate::web::Identity,
    trigger: &Trigger,
    deadline: Instant,
    context: &kn_nats::EventContext,
) -> Result<store::Decision, Unavailable> {
    tokio::time::timeout_at(deadline, run(state, trigger, deadline, context))
        .await
        .map_err(|_| Unavailable)?
}
async fn run(
    state: &crate::web::Identity,
    trigger: &Trigger,
    deadline: Instant,
    context: &kn_nats::EventContext,
) -> Result<store::Decision, Unavailable> {
    let tenant = TenantId::from_uuid(trigger.tenant()).map_err(|_| Unavailable)?;
    let scope = crate::store::scope(tenant);
    let controls = state.settings.platform().delivery();
    let mut issuance = None;
    let mut policy: Option<AutomaticPolicy> = None;
    loop {
        let observation = match state
            .core
            .security_subject(trigger.tenant(), trigger.user(), deadline)
            .await
        {
            Ok(value) => Some(value),
            Err(security::Error::NotFound) => None,
            Err(_) => return Err(Unavailable),
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/automatic"))
            .await
            .map_err(|_| Unavailable)?;
        let lock = fence::lock(&mut tx, trigger.user(), deadline)
            .await
            .map_err(|_| Unavailable)?;
        let current = if let Some(observation) = observation {
            match fence::target(&mut tx, &lock, &observation, deadline).await {
                Ok(value) => value,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Unavailable)?;
                    continue;
                }
                Err(_) => return Err(Unavailable),
            }
        } else {
            // A missing facts response is not a generation. Prove absence on the actual
            // guarded connection; a newly materialized target requires observation outside B.
            if core_identity_data::security::target(&mut tx, trigger.user())
                .await
                .map_err(|_| Unavailable)?
                .is_some()
            {
                tx.rollback().await.map_err(|_| Unavailable)?;
                continue;
            }
            None
        };
        // An absent target conservatively retains protection; no absence-as-privilege fallback.
        let work = store::recognize(&mut tx, &lock, trigger, current.as_ref().is_none_or(|v| v.protected)).await?;
        if work.decision != store::Decision::Pending {
            tx.commit().await.map_err(|_| Unavailable)?;
            return Ok(work.decision);
        }
        let terminal = match current.as_ref() {
            None => Some((store::Decision::Superseded, store::Reason::GenerationChanged)),
            Some(_) if trigger.pat_origin() => Some((store::Decision::SuppressedIneligible, store::Reason::PatOrigin)),
            Some(value) if value.generation != *trigger.generation() => {
                Some((store::Decision::Superseded, store::Reason::GenerationChanged))
            }
            // Kn-dev spec p5/10 → Portal invites: a portal user gets a portal invite when eligible;
            // a grant holder never signs in by email link (C11).
            Some(value) if value.row.user_type == PORTAL => (!value.row.tenant_active
                || value.row.status != "ACTIVE"
                || value.recipient().is_none()
                || value.protected)
                .then_some((store::Decision::SuppressedIneligible, store::Reason::TargetIneligible)),
            Some(value) if !value.active_internal() => {
                Some((store::Decision::SuppressedIneligible, store::Reason::TargetIneligible))
            }
            _ => None,
        };
        if let Some((decision, reason)) = terminal {
            store::decide(
                &mut tx,
                &lock,
                trigger,
                store::FinalDecision {
                    decision,
                    reason: Some(reason),
                    generation: current.as_ref().map(|v| &v.generation),
                    policy: None,
                    intent: None,
                },
            )
            .await?;
            tx.commit().await.map_err(|_| Unavailable)?;
            return Ok(decision);
        }
        let Some(policy) = policy.as_ref() else {
            // PENDING is real before the network observation. A Core outage now leaves durable
            // work plus the unacknowledged source event, never a fabricated suppressed result.
            tx.commit().await.map_err(|_| Unavailable)?;
            let admitted = state
                .core
                .automatic_policy(trigger.tenant(), trigger.origin(), deadline)
                .await
                .map_err(|_| Unavailable)?;
            if admitted.value() {
                let meta = state.tenants.by_id(trigger.tenant()).ok_or(Unavailable)?;
                let issuer = state.issuer.tenant_issuer(&meta.slug);
                let values = state.settings.tenant(tenant).await.map_err(|_| Unavailable)?;
                // A portal target needs the tenant's methods for the offer check (kn-dev spec
                // p5/10), read here with no transaction open.
                let portal = current.as_ref().is_some_and(|value| value.row.user_type == PORTAL);
                // Kn-dev spec p9/02 R33: and the user's live assignments, which the method must allow.
                let methods = if portal {
                    let data = state
                        .core
                        .sign_in_data(trigger.tenant(), None, &[])
                        .await
                        .map_err(|_| Unavailable)?;
                    let email = current.as_ref().and_then(|value| value.recipient());
                    let live = crate::assignments::live_of(state, trigger.tenant(), trigger.user(), email)
                        .await
                        .map_err(|_| Unavailable)?;
                    Some((data, live))
                } else {
                    None
                };
                let ttl = if portal {
                    values.portal_invite_ttl()
                } else {
                    values.claim_link_ttl()
                };
                issuance = Some((issuer, ttl, methods));
            }
            policy = Some(admitted);
            continue;
        };
        let current = current.ok_or(Unavailable)?;
        if !policy.current(trigger.tenant(), trigger.origin(), current.now) {
            return Err(Unavailable);
        }
        policy
            .bind_deadline(&mut tx, current.now, current.clock_started)
            .map_err(|_| Unavailable)?;
        let portal = current.row.user_type == PORTAL;
        // A portal invite sets no password, so a credential does not matter (kn-dev spec p5/10).
        let has_credential = !portal
            && sql::has_credential(&mut tx, trigger.user())
                .await
                .map_err(|_| Unavailable)?;
        // Never revoke/supersede a newer explicit link, including a still-open expired link.
        let has_link: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM identity.claim_link WHERE tenant_id=$1 AND user_id=$2 AND revoked_at IS NULL AND redeemed_at IS NULL)")
            .bind(trigger.tenant()).bind(trigger.user()).fetch_one(tx.conn()).await.map_err(|_| Unavailable)?;
        let suppressed = if has_credential || has_link {
            Some((store::Decision::Superseded, store::Reason::AlreadyClaimed))
        } else if !policy.value() {
            Some((store::Decision::SuppressedAutoDisabled, store::Reason::AutoDisabled))
        } else if portal && !portal_offered(&mut tx, trigger.user(), issuance.as_ref()).await? {
            Some((store::Decision::SuppressedIneligible, store::Reason::TargetIneligible))
        } else {
            None
        };
        if let Some((decision, reason)) = suppressed {
            store::decide(
                &mut tx,
                &lock,
                trigger,
                store::FinalDecision {
                    decision,
                    reason: Some(reason),
                    generation: Some(&current.generation),
                    policy: Some(policy),
                    intent: None,
                },
            )
            .await?;
            tx.commit().await.map_err(|_| Unavailable)?;
            return Ok(decision);
        }
        // Until Core supplies immutable causal authority for a target already protected at
        // source finalization, neither an OIDC initiator ID nor an absent actor grants it.
        // Retain PENDING/source retry; do not fabricate a successful suppression.
        if current.protected || work.protected {
            return Err(Unavailable);
        }
        let (issuer, ttl, _) = issuance.as_ref().ok_or(Unavailable)?;
        let purpose = if portal {
            Purpose::PortalInvite
        } else {
            Purpose::FirstPassword
        };
        let epoch = store::credential_epoch(&mut tx, &lock).await?;
        let token = crate::claim::new_token();
        let link = Uuid::now_v7();
        let intent = Uuid::now_v7();
        let expires_at = current.now + *ttl;
        let identity = IntentIdentity::new(trigger.tenant(), intent, trigger.user(), Some(link), purpose)
            .map_err(|_| Unavailable)?;
        // Kn-dev spec p9/08 R17: the recipient's node, on the mail and on its link.
        let node = super::node::of_recipient(&mut tx, &lock).await?;
        let action = if portal {
            crate::magic_link::url(issuer, &token.token)
        } else {
            crate::claim::url(issuer, &token.token)
        };
        let action = super::node::link(action, node);
        let expires = expires_at.to_string();
        let mut variables = BTreeMap::from([("actionUrl", action.expose().as_str()), ("expiresAt", expires.as_str())]);
        if let Some(name) = current.row.first_name.as_deref().filter(|name| !name.trim().is_empty()) {
            variables.insert("firstName", name);
        }
        let Some(recipient) = current.recipient() else {
            return Err(Unavailable);
        };
        let request = FrozenRequest::freeze(identity, recipient, variables, node, controls.max_request_bytes)
            .map_err(|_| Unavailable)?;
        let envelope = state.delivery_key.seal(identity, &request).map_err(|_| Unavailable)?;
        let actor = trigger.actor();
        let revoked = store::insert_link(
            &mut tx,
            &lock,
            store::NewLink {
                id: link,
                row: sql::NewLink {
                    user_id: trigger.user(),
                    token_hash: &token.hash,
                    login: recipient,
                    expires_at,
                    created_by_tenant_id: actor.map(|v| v.0),
                    created_by_user_id: actor.map(|v| v.1),
                    // This bit is only a conservative legacy invalidation floor, never caller
                    // authority inferred from an actor ID or an absent actor.
                    minted_by_platform_admin: current.protected || work.protected,
                },
                purpose,
                generation: &current.generation,
                credential_epoch: epoch,
                resume: None,
                headless: None,
            },
        )
        .await?;
        store::insert_intent(
            &mut tx,
            &lock,
            store::NewIntent {
                identity,
                work: Some(work.id),
                generation: &current.generation,
                credential_epoch: epoch,
                protected: current.protected || work.protected,
                envelope: &envelope,
                expires_at: Some(expires_at),
                org_node: node,
            },
        )
        .await?;
        let wake = super::queue::wake(&state.outbox, &mut tx, &lock, intent, context).await?;
        store::decide(
            &mut tx,
            &lock,
            trigger,
            store::FinalDecision {
                decision: store::Decision::IntentCommitted,
                reason: None,
                generation: Some(&current.generation),
                policy: Some(policy),
                intent: Some(intent),
            },
        )
        .await?;
        let mut staged = Staged::new();
        let acting = actor.map_or_else(Acting::system, |actor| Acting::caller(trigger.tenant(), actor));
        links::stage_minted(
            &state.audit,
            &mut tx,
            &mut staged,
            &acting,
            trigger.user(),
            link,
            expires_at,
            purpose,
        )
        .await
        .map_err(|_| Unavailable)?;
        staged
            .commit_with(&state.audit, &state.outbox, vec![wake], tx)
            .await
            .map_err(|_| Unavailable)?;
        for old in revoked {
            crate::claim::audit(
                "claim_link.revoked",
                old,
                trigger.tenant(),
                trigger.user(),
                actor,
                Some("superseded"),
            );
        }
        crate::claim::audit("claim_link.minted", link, trigger.tenant(), trigger.user(), actor, None);
        return Ok(store::Decision::IntentCommitted);
    }
}

/// A portal target's offer inputs: the tenant's sign-in data and the user's live assignments.
type PortalOffer = (SignInData, Vec<LiveAssignment>);

/// Whether a `magic-link` method of the tenant's sign-in data is offered to the portal user `user`,
/// whose type is read in `tx` (kn-dev spec p5/10 → Terms, offered): it allows one of the live
/// assignments read with the data (spec p9/02 R33).
async fn portal_offered(
    tx: &mut kn_db::TenantTx<'_>,
    user: Uuid,
    issuance: Option<&(String, std::time::Duration, Option<PortalOffer>)>,
) -> Result<bool, Unavailable> {
    let Some((data, live)) = issuance.and_then(|issuance| issuance.2.as_ref()) else {
        return Err(Unavailable);
    };
    let Some((found, _)) = core_identity_data::signin::by_id(tx, user)
        .await
        .map_err(|_| Unavailable)?
    else {
        return Ok(false);
    };
    Ok(data
        .magic_link_allowing(&found.user_type, live.iter().map(|a| a.profile_name.as_str()))
        .is_some())
}
