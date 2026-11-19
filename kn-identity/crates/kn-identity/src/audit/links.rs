//! `claim-link.revoked` for every link a transaction revoked. Links are revoked by several SQL
//! helpers, some inside a credential write, so the producer asks the transaction itself instead of
//! threading a queue through each: the rows this transaction revoked carry its own `xmin`.

use kn_audit::{Actor, AuditEventBuilder, AuditQueue, PlatformActor};
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::{Staged, events};

const REVOKED_HERE: &str = "SELECT id, user_id, revoke_reason, purpose, client_id FROM identity.claim_link \
     WHERE tenant_id = $1 AND revoked_at IS NOT NULL AND user_id = $2 \
     AND xmin::text = (pg_current_xact_id()::xid)::text";

/// Who acts on a link.
#[derive(Clone, Debug)]
pub struct Acting {
    actor: Actor,
    platform: Option<PlatformActor>,
}

impl Acting {
    /// A user of the event's tenant.
    pub fn user(user: Uuid) -> Self {
        Self {
            actor: Actor::user(user),
            platform: None,
        }
    }

    /// The system.
    pub fn system() -> Self {
        Self {
            actor: Actor::system(),
            platform: None,
        }
    }

    /// The operator: `kn bootstrap`.
    pub fn operator() -> Self {
        Self {
            actor: Actor::operator(),
            platform: None,
        }
    }

    /// `caller` (home tenant, user) acting in `tenant`: a user of it, or a platform admin signed in
    /// at another tenant, whose ids stay out of the tenant's event (C11).
    pub fn caller(tenant: Uuid, caller: (Uuid, Uuid)) -> Self {
        if caller.0 == tenant {
            return Self::user(caller.1);
        }
        Self {
            actor: Actor::platform_admin(),
            platform: Some(PlatformActor {
                home_tenant: caller.0,
                user: caller.1,
            }),
        }
    }

    /// This actor as `builder`'s.
    pub fn on(&self, builder: AuditEventBuilder) -> AuditEventBuilder {
        let builder = builder.actor(self.actor.clone());
        match self.platform {
            Some(platform) => builder.platform_actor(platform),
            None => builder,
        }
    }
}

/// Stages `claim-link.created` for `link` and `claim-link.revoked` for what its mint superseded.
///
/// # Errors
///
/// A closed lane, the member limit, or a storage failure: the mint rolls back.
#[allow(clippy::too_many_arguments)]
pub async fn stage_minted(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    acting: &Acting,
    user: Uuid,
    link: Uuid,
    expires_at: jiff::Timestamp,
    purpose: crate::delivery::crypto::Purpose,
) -> kn_audit::Result<()> {
    stage_minted_for(queue, tx, staged, acting, user, link, expires_at, purpose, None).await
}

/// [`stage_minted`] of a link-code: `claim-link.created` names the headless request's app
/// (kn-dev spec p5/11 C11).
///
/// # Errors
///
/// A closed lane, the member limit, or a storage failure: the mint rolls back.
#[allow(clippy::too_many_arguments)]
pub async fn stage_minted_for(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    acting: &Acting,
    user: Uuid,
    link: Uuid,
    expires_at: jiff::Timestamp,
    purpose: crate::delivery::crypto::Purpose,
    client_id: Option<&str>,
) -> kn_audit::Result<()> {
    stage_revoked(queue, tx, staged, acting, user).await?;
    let event = acting
        .on(events::claim_link_created_for(
            user,
            link,
            expires_at.to_string(),
            purpose.as_str(),
            client_id,
        ))
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// Stages one `claim-link.revoked` by `actor` for each of `user`'s links revoked in `tx`. Call it
/// once, after the last write that can revoke a link.
///
/// # Errors
///
/// The containment lane is closed, or storage failed: the action rolls back.
pub async fn stage_revoked(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    acting: &Acting,
    user: Uuid,
) -> kn_audit::Result<usize> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(REVOKED_HERE)
        .bind(tenant)
        .bind(user)
        .fetch_all(tx.conn())
        .await?;
    for row in &rows {
        let reason: Option<String> = row.try_get("revoke_reason")?;
        let purpose: String = row.try_get("purpose")?;
        let client_id: Option<String> = row.try_get("client_id")?;
        let event = acting
            .on(events::claim_link_revoked(
                row.try_get("user_id")?,
                row.try_get("id")?,
                reason.as_deref().unwrap_or("revoked"),
                &purpose,
                client_id.as_deref(),
            ))
            .build()?;
        staged.enqueue(queue, tx, event).await?;
    }
    Ok(rows.len())
}
