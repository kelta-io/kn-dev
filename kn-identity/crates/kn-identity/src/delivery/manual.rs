//! Existing explicit claim-link handoff with the same current A/B fencing as mailed commands.
//! It returns the secret exactly once and deliberately creates no mail intent/runtime work.
use super::{
    commands::{Failure, Target},
    crypto::Purpose,
    fence, store,
};
use crate::audit::Staged;
use crate::audit::links::{self, Acting};
use crate::{
    claim::{Minted, Minter},
    core_client::security::{self, Action, AdmissionRequest, Resource},
    store::sql,
};
use tokio::time::Instant;
use uuid::Uuid;

/// Returns one explicit secret handoff plus its target issuer, after a committed fenced mint.
pub async fn mint(
    state: &crate::web::Identity,
    ctx: &crate::web::TenantCtx,
    target: Target,
) -> Result<(Minted, String), Failure> {
    let controls = state.settings.platform().delivery();
    let deadline = Instant::now() + controls.decision_deadline;
    tokio::time::timeout_at(deadline, run(state, ctx, target, deadline))
        .await
        .map_err(|_| Failure::Unavailable)?
}
async fn run(
    state: &crate::web::Identity,
    ctx: &crate::web::TenantCtx,
    target: Target,
    deadline: Instant,
) -> Result<(Minted, String), Failure> {
    let tenant = target.tenant.unwrap_or(ctx.id());
    let resource = Resource::User { user_id: target.user };
    let admission = state
        .core
        .security_admit(
            AdmissionRequest::for_context(ctx, Action::ClaimFirstPassword, tenant, resource)?,
            deadline,
        )
        .await?;
    let meta = state.tenants.by_id(tenant).ok_or(Failure::Unavailable)?;
    let issuer = state.issuer.tenant_issuer(&meta.slug);
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|_| Failure::Unavailable)?;
    let ttl = state
        .settings
        .tenant(tenant_id)
        .await
        .map_err(|_| Failure::Unavailable)?
        .claim_link_ttl();
    let scope = crate::store::scope(tenant_id);
    loop {
        let observed = match state.core.security_subject(tenant, target.user, deadline).await {
            Ok(value) => Some(value),
            Err(security::Error::NotFound) => None,
            Err(error) => return Err(error.into()),
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/manual"))
            .await
            .map_err(|_| Failure::Unavailable)?;
        let lock = fence::lock(&mut tx, target.user, deadline)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let current = if let Some(observed) = observed {
            match fence::target(&mut tx, &lock, &observed, deadline).await {
                Ok(value) => value,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                    continue;
                }
                Err(_) => return Err(Failure::Unavailable),
            }
        } else {
            if core_identity_data::security::target(&mut tx, target.user)
                .await
                .map_err(|_| Failure::Unavailable)?
                .is_some()
            {
                tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                continue;
            }
            None
        };
        let anchor = Instant::now();
        let now = sql::fresh_now(&mut tx).await.map_err(|_| Failure::Unavailable)?;
        if !admission.current(Action::ClaimFirstPassword, tenant, resource, now) {
            return Err(Failure::Unavailable);
        }
        admission
            .bind_deadline(&mut tx, now, anchor)
            .map_err(|_| Failure::Unavailable)?;
        let Some(current) = current else {
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            return Err(Failure::NotFound);
        };
        if !admission.permits_protection(current.protected) {
            return Err(Failure::Forbidden);
        }
        if !current.active_internal() {
            return Err(Failure::Ineligible);
        }
        let Some(recipient) = current.recipient() else {
            return Err(Failure::Ineligible);
        };
        if sql::has_credential(&mut tx, target.user)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            return Err(Failure::CredentialExists);
        }
        let epoch = store::credential_epoch(&mut tx, &lock)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let token = crate::claim::new_token();
        let id = Uuid::now_v7();
        let expires_at = now + ttl;
        let actor = admission.actor();
        let minter = Minter {
            caller: Some(actor),
            platform_admin: admission.platform_admin(),
        };
        let revoked = store::insert_link(
            &mut tx,
            &lock,
            store::NewLink {
                id,
                row: sql::NewLink {
                    user_id: target.user,
                    token_hash: &token.hash,
                    login: recipient,
                    expires_at,
                    created_by_tenant_id: Some(actor.0),
                    created_by_user_id: Some(actor.1),
                    minted_by_platform_admin: minter.platform_admin,
                },
                purpose: Purpose::FirstPassword,
                generation: &current.generation,
                credential_epoch: epoch,
                resume: None,
                headless: None,
                activates: false,
            },
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        let mut audit = Staged::new();
        let acting = Acting::caller(tenant, actor);
        links::stage_minted(
            &state.audit,
            &mut tx,
            &mut audit,
            &acting,
            target.user,
            id,
            expires_at,
            Purpose::FirstPassword,
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        audit.commit(&state.audit, tx).await.map_err(|_| Failure::Unavailable)?;
        for old in revoked {
            crate::claim::audit(
                "claim_link.revoked",
                old,
                tenant,
                target.user,
                Some(actor),
                Some("superseded"),
            );
        }
        crate::claim::audit("claim_link.minted", id, tenant, target.user, minter.caller, None);
        return Ok((
            Minted {
                id,
                token: token.token,
                expires_at,
            },
            issuer,
        ));
    }
}
