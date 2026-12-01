//! The revoke procedure (spec p1/09b → The revoke procedure): the one way any path ends access.
//!
//! In the caller's `TenantTx`, under the user lock of the one user its selector names:
//!
//! 1. `UPDATE identity.grant SET revoked_at = now(), revoke_reason = $reason WHERE <selector>
//!    AND revoked_at IS NULL RETURNING id, client_id`;
//! 2. read those grants' access tokens that may still pass a check
//!    (`access_expires_at > now() - 120 s`), with the transaction's `now()`;
//! 3. enqueue one `KN_REVOCATIONS` marker per token on kn-identity's own outbox
//!    (`kn_revocation::enqueue_access_revoked`).
//!
//! **The delegated cascade** (kn-dev spec p5/01 C16), in the same transaction:
//!
//! - every revoke also revokes the lock user's delegated grants whose source is an access token of
//!   one of the grants it revoked (`source_type` `access-token`, `source_ref` one of their
//!   `grant_token` rows' `jti`): a sign-out, a refresh reuse or an RFC 7009 revocation ends the
//!   delegated tokens minted from it. A delegated grant's user is its source's user, so the lock is
//!   the right one;
//! - `user-inactive` and `tenant-inactive` by [`Selector::User`] or [`Selector::UserCreatedBefore`]
//!   also revoke the delegated grants in which the lock user is the acting principal
//!   (`actor_user_id`). Their user is the caller, not the lock user: the mint holds both users'
//!   locks, so this lock alone serializes the revoke with every mint the principal is in.
//!
//! The caller commits through [`Revocations::commit`], which commits the transaction through the
//! outbox and then writes one `security` line `grant.revoked` per grant. A rolled-back
//! transaction leaves no marker and revokes nothing.

use kn_config::Secret;
use kn_db::TenantTx;
use kn_outbox::{Outbox, OutboxError, PendingReceipt};
use sqlx::Row as _;
use uuid::Uuid;

use crate::store::sql::UserLock;

/// Which of the locked user's grants to revoke. Every selector names one user: the lock's.
#[derive(Clone, Copy, Debug)]
pub enum Selector<'a> {
    /// One grant.
    Grant(Uuid),
    /// The grant of a redeemed code (its `code_hash`).
    Code(&'a Secret<[u8; 32]>),
    /// The grants bound to a browser session's public `sid`.
    Session(Uuid),
    /// Every grant of the user.
    User,
    /// Every grant of the user except one (the password change's caller grant).
    UserExcept(Uuid),
    /// Every grant of the user created before a status change (spec 09b → Ending access: the
    /// `statusChangedAt` rule).
    UserCreatedBefore(jiff::Timestamp),
    /// Every grant of the user for one client (kn-dev spec p5/09 C12: a withdrawn consent).
    UserClient(&'a str),
}

/// Why a grant was revoked: the `CHECK` list of `identity.grant.revoke_reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// End-session.
    SignOut,
    /// A rotated refresh token presented again.
    RefreshReuse,
    /// A redeemed code presented again.
    CodeReuse,
    /// `/oauth2/revoke`.
    ClientRevoke,
    /// A password change (self-service or forced).
    PasswordChange,
    /// Approved administrative reset: revoke OIDC sessions/grants, preserving PATs.
    AdminReset,
    /// The user left `ACTIVE` (or is gone).
    UserInactive,
    /// The tenant left `ACTIVE`.
    TenantInactive,
    /// The grant's connected app was deleted (kn-dev spec p5/08 C10).
    ClientDeleted,
    /// The grant's connected app was set inactive (C10).
    ClientInactive,
    /// The connected app no longer allows the grant: a narrower scope, or no refresh (C10).
    ClientChanged,
    /// An admin revoked the app grant (C21).
    AdminRevoke,
    /// The app passed its cap of live machine grants; the oldest was revoked (C12).
    GrantLimit,
    /// The federated identity that opened the session was removed (kn-dev spec p5/06 C14).
    IdentityUnlinked,
    /// An administrator or an operator reset the user's second factor (kn-dev spec p5/05 C11).
    MfaReset,
    /// The user withdrew their consent for the grant's app (kn-dev spec p5/09 C12).
    ConsentWithdrawn,
    /// A refresh of an app that requires consent found none for the grant's scopes (C9).
    ConsentMissing,
    /// A bound family's live token was presented with another key's DPoP proof (kn-dev spec
    /// p8/03 R8).
    DpopMismatch,
    /// The user ended one of their device sessions (kn-dev spec p8/03 R22).
    UserRevoke,
    /// "Sign out everywhere" (kn-dev spec p8/03 R23).
    SignedOutEverywhere,
    /// An approved device code redeemed a second time (kn-dev spec p8/03 R18).
    DeviceCodeReuse,
    /// URL clients turned off for the tenant, or the client's host no longer allowed (kn-dev
    /// spec p8/07 C13).
    ClientNotAllowed,
    /// The grant's resource route is gone: uninstalled, disabled or no longer flagged (kn-dev
    /// spec p8/07 C13).
    ResourceGone,
}

impl Reason {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SignOut => "sign-out",
            Self::RefreshReuse => "refresh-reuse",
            Self::CodeReuse => "code-reuse",
            Self::ClientRevoke => "client-revoke",
            Self::PasswordChange => "password-change",
            Self::AdminReset => "admin-reset",
            Self::UserInactive => "user-inactive",
            Self::TenantInactive => "tenant-inactive",
            Self::ClientDeleted => "client-deleted",
            Self::ClientInactive => "client-inactive",
            Self::ClientChanged => "client-changed",
            Self::AdminRevoke => "admin-revoke",
            Self::GrantLimit => "grant-limit",
            Self::IdentityUnlinked => "identity-unlinked",
            Self::MfaReset => "mfa-reset",
            Self::ConsentWithdrawn => "consent-withdrawn",
            Self::ConsentMissing => "consent-missing",
            Self::DpopMismatch => "dpop-mismatch",
            Self::UserRevoke => "user-revoke",
            Self::SignedOutEverywhere => "signed-out-everywhere",
            Self::DeviceCodeReuse => "device-code-reuse",
            Self::ClientNotAllowed => "client-not-allowed",
            Self::ResourceGone => "resource-gone",
        }
    }
}

/// Why the procedure failed. Every case leaves the transaction to roll back.
#[derive(Debug, thiserror::Error)]
pub enum RevokeError {
    /// A database error.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// The outbox refused the marker or the commit.
    #[error(transparent)]
    Outbox(#[from] OutboxError),
    /// The transaction could not begin.
    #[error(transparent)]
    Begin(#[from] kn_db::DbError),
    /// The request has no tenant scope.
    #[error("no tenant scope")]
    NoTenant,
}

/// One revoked grant, for the `security` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokedGrant {
    /// The grant id.
    pub id: Uuid,
    /// Its user.
    pub user_id: Uuid,
    /// Its client.
    pub client_id: String,
    /// Why.
    pub reason: Reason,
    /// The markers written for its access tokens.
    pub markers: usize,
}

/// The revocations of one transaction: the markers waiting for the commit and the grants to log.
#[derive(Debug, Default)]
pub struct Revocations {
    pending: Vec<PendingReceipt>,
    grants: Vec<RevokedGrant>,
}

const UPDATE_GRANT: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND id = $4 AND revoked_at IS NULL RETURNING id, client_id";
/// C16: the lock user's delegated grants minted from an access token of the grants `$4`.
const UPDATE_SOURCED: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND source_type = 'access-token' AND revoked_at IS NULL \
     AND source_ref IN (SELECT access_jti::text FROM identity.grant_token WHERE tenant_id = $1 AND grant_id = ANY($4)) \
     RETURNING id, client_id";
/// C16: the delegated grants in which the lock user acts, of any caller.
const UPDATE_ACTING: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND actor_user_id = $2 AND revoked_at IS NULL RETURNING id, client_id, user_id";
const UPDATE_ACTING_BEFORE: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND actor_user_id = $2 AND created_at < to_timestamp($4::double precision / 1000000) \
     AND revoked_at IS NULL RETURNING id, client_id, user_id";
const UPDATE_CODE: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND code_hash = $4 AND revoked_at IS NULL RETURNING id, client_id";
const UPDATE_SESSION: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND session_sid = $4 AND revoked_at IS NULL RETURNING id, client_id";
const UPDATE_USER: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL RETURNING id, client_id";
const UPDATE_USER_EXCEPT: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND id <> $4 AND revoked_at IS NULL RETURNING id, client_id";
const UPDATE_USER_CLIENT: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND client_id = $4 AND revoked_at IS NULL RETURNING id, client_id";
const UPDATE_USER_BEFORE: &str = "UPDATE identity.grant SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
     WHERE tenant_id = $1 AND user_id = $2 AND created_at < to_timestamp($4::double precision / 1000000) \
     AND revoked_at IS NULL RETURNING id, client_id";
/// The access tokens that may still pass a check: unexpired, or expired less than the marker
/// margin ago (spec 09b step 2). `now_ms` is the transaction's clock.
const LIVE_ACCESS: &str = "SELECT t.grant_id, t.access_jti, \
     (extract(epoch FROM t.access_expires_at) * 1000)::bigint AS exp_ms, \
     (extract(epoch FROM now()) * 1000)::bigint AS now_ms \
     FROM identity.grant_token t \
     WHERE t.tenant_id = $1 AND t.grant_id = ANY($2) AND t.access_expires_at > now() - ($3::double precision * interval '1 second')";

impl Revocations {
    /// No revocation yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The grants revoked so far.
    pub fn grants(&self) -> &[RevokedGrant] {
        &self.grants
    }

    /// Runs the revoke procedure for `selector` in `tx` under `lock`, and keeps the markers for
    /// [`Revocations::commit`]. Answers how many grants it revoked now.
    ///
    /// # Errors
    ///
    /// A database or outbox error; the caller rolls back.
    pub async fn revoke(
        &mut self,
        outbox: &Outbox,
        tx: &mut TenantTx<'_>,
        lock: &UserLock,
        selector: Selector<'_>,
        reason: Reason,
    ) -> Result<usize, RevokeError> {
        lock.check(tx)?;
        let tenant = tx.tenant().as_uuid();
        let user = lock.user();
        let base = |sql: &'static str| sqlx::query(sql).bind(tenant).bind(user).bind(reason.as_str());
        let query = match selector {
            Selector::Grant(id) => base(UPDATE_GRANT).bind(id),
            Selector::Code(hash) => base(UPDATE_CODE).bind(hash.expose().to_vec()),
            Selector::Session(sid) => base(UPDATE_SESSION).bind(sid),
            Selector::User => base(UPDATE_USER),
            Selector::UserExcept(id) => base(UPDATE_USER_EXCEPT).bind(id),
            Selector::UserCreatedBefore(at) => base(UPDATE_USER_BEFORE).bind(crate::store::sql::micros_f64(at)),
            Selector::UserClient(client) => base(UPDATE_USER_CLIENT).bind(client),
        };
        let rows = query.fetch_all(tx.conn()).await?;
        let mut revoked = Vec::with_capacity(rows.len());
        for row in &rows {
            revoked.push(RevokedGrant {
                id: row.try_get("id")?,
                user_id: user,
                client_id: row.try_get("client_id")?,
                reason,
                markers: 0,
            });
        }
        if !revoked.is_empty() {
            let own: Vec<Uuid> = revoked.iter().map(|g| g.id).collect();
            let sourced = base(UPDATE_SOURCED).bind(&own).fetch_all(tx.conn()).await?;
            for row in &sourced {
                revoked.push(RevokedGrant {
                    id: row.try_get("id")?,
                    user_id: user,
                    client_id: row.try_get("client_id")?,
                    reason,
                    markers: 0,
                });
            }
        }
        let acting = match (selector, reason) {
            (Selector::User, Reason::UserInactive | Reason::TenantInactive) => Some(base(UPDATE_ACTING)),
            (Selector::UserCreatedBefore(at), Reason::UserInactive | Reason::TenantInactive) => {
                Some(base(UPDATE_ACTING_BEFORE).bind(crate::store::sql::micros_f64(at)))
            }
            _ => None,
        };
        if let Some(acting) = acting {
            for row in &acting.fetch_all(tx.conn()).await? {
                revoked.push(RevokedGrant {
                    id: row.try_get("id")?,
                    user_id: row.try_get("user_id")?,
                    client_id: row.try_get("client_id")?,
                    reason,
                    markers: 0,
                });
            }
        }
        if revoked.is_empty() {
            return Ok(0);
        }
        let ids: Vec<Uuid> = revoked.iter().map(|g| g.id).collect();
        let tokens = sqlx::query(LIVE_ACCESS)
            .bind(tenant)
            .bind(&ids)
            .bind(kn_nats::buckets::REVOCATION_MARGIN.as_secs_f64())
            .fetch_all(tx.conn())
            .await?;
        for token in &tokens {
            let grant: Uuid = token.try_get("grant_id")?;
            let jti: Uuid = token.try_get("access_jti")?;
            let exp_ms: i64 = token.try_get("exp_ms")?;
            let now_ms: i64 = token.try_get("now_ms")?;
            let pending = kn_revocation::enqueue_access_revoked(outbox, tx, jti, exp_ms, now_ms).await?;
            self.pending.push(pending);
            if let Some(g) = revoked.iter_mut().find(|g| g.id == grant) {
                g.markers += 1;
            }
        }
        let count = revoked.len();
        self.grants.extend(revoked);
        Ok(count)
    }

    /// Commits `tx` through `outbox` with every marker, then writes one `security` line
    /// `grant.revoked` per grant and counts the metrics.
    ///
    /// # Errors
    ///
    /// Commits additional same-transaction ID-only delivery wakes alongside all revocation
    /// markers. SDK receipt ownership rejects receipts from another physical transaction.
    pub async fn commit_with(
        mut self,
        outbox: &Outbox,
        tx: TenantTx<'_>,
        additional: Vec<PendingReceipt>,
    ) -> Result<Vec<RevokedGrant>, RevokeError> {
        self.pending.extend(additional);
        self.commit(outbox, tx).await
    }

    /// The commit failed: nothing was revoked.
    pub async fn commit(self, outbox: &Outbox, tx: TenantTx<'_>) -> Result<Vec<RevokedGrant>, RevokeError> {
        let tenant = tx.tenant().as_uuid();
        outbox.commit(tx, self.pending).await?;
        Ok(Self::log(tenant, self.grants))
    }

    /// [`Revocations::commit_with`] for a transaction that also wrote audit events: one commit
    /// wakes both relays.
    ///
    /// # Errors
    ///
    /// The commit failed: nothing was revoked.
    pub async fn commit_audited(
        mut self,
        outbox: &Outbox,
        tx: TenantTx<'_>,
        additional: Vec<PendingReceipt>,
        audit: crate::audit::Staged,
        queue: &kn_audit::AuditQueue,
    ) -> Result<Vec<RevokedGrant>, RevokeError> {
        let tenant = tx.tenant().as_uuid();
        self.pending.extend(additional);
        audit.commit_with(queue, outbox, self.pending, tx).await?;
        Ok(Self::log(tenant, self.grants))
    }

    fn log(tenant: Uuid, grants: Vec<RevokedGrant>) -> Vec<RevokedGrant> {
        for grant in &grants {
            tracing::info!(
                target: "security",
                action = "grant.revoked",
                tenant_id = %tenant,
                user_id = %grant.user_id,
                client_id = %crate::clients::url::log_id(&grant.client_id),
                grant_id = %grant.id,
                reason = grant.reason.as_str(),
                markers = grant.markers,
                "grant revoked"
            );
            crate::metrics::grant_revoked(grant.reason, grant.markers);
            if crate::connected_apps::is_app_client(&grant.client_id) {
                crate::metrics::connected_app_revocation(grant.reason.as_str());
            }
        }
        grants
    }
}

#[cfg(test)]
mod tests {
    use super::Reason;

    /// The stored values match `grant_revoke_reason_check` (migration `0014`): kn-dev spec p5/09
    /// C16 adds the two consent reasons.
    #[test]
    fn reason_strings() {
        assert_eq!(Reason::ConsentWithdrawn.as_str(), "consent-withdrawn");
        assert_eq!(Reason::ConsentMissing.as_str(), "consent-missing");
        let migration = include_str!("../../migrations/0014_app_consent.sql");
        for reason in [
            Reason::SignOut,
            Reason::RefreshReuse,
            Reason::CodeReuse,
            Reason::ClientRevoke,
            Reason::PasswordChange,
            Reason::AdminReset,
            Reason::UserInactive,
            Reason::TenantInactive,
            Reason::ClientDeleted,
            Reason::ClientInactive,
            Reason::ClientChanged,
            Reason::AdminRevoke,
            Reason::GrantLimit,
            Reason::IdentityUnlinked,
            Reason::MfaReset,
            Reason::ConsentWithdrawn,
            Reason::ConsentMissing,
        ] {
            assert!(migration.contains(&format!("'{}'", reason.as_str())), "{reason:?}");
        }
    }
}
