//! The erasure of an anonymized user's credentials (kn-dev spec p9/12 R50): every per-user row of
//! kn-identity that no retention of its own removes, in the caller's `TenantTx` under the user
//! lock. The user rule calls it beside the revoke (`user-anonymized`), in the same transaction.

use kn_db::TenantTx;

use super::UserLock;

/// What one erasure deleted, per table (logged and counted by the caller).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Erased {
    /// `password_credential` rows (at most one).
    pub credentials: u64,
    /// `password_history` rows.
    pub history: u64,
    /// `mfa_factor` rows (their `mfa_recovery_code` rows go with them, `ON DELETE CASCADE`).
    pub mfa_factors: u64,
    /// `federated_identity` rows.
    pub federated: u64,
    /// `app_consent` rows.
    pub consents: u64,
    /// `claim_link` rows, every purpose and state.
    pub links: u64,
    /// `delivery_intent` rows, every state.
    pub intents: u64,
    /// `delivery_work` rows.
    pub works: u64,
}

/// Deletes every row of the locked user that kn-identity's own retention would not remove, in one
/// transaction. Running it twice deletes nothing the second time.
///
/// Every per-user table of `migrations/`, decided:
///
/// **Deleted here**
/// - `password_credential` (0001): the password hash, the failure count and lockout;
/// - `password_history` (0009): the user's earlier hashes;
/// - `credential_security` (0003): the credential epoch that fences links and intents. Every link
///   and intent it fences is deleted with it, so no old capability can come back at a new epoch;
/// - `mfa_factor` (0013): the sealed TOTP seed; `mfa_recovery_code` (0013) cascades from it;
/// - `federated_identity` (0008): the IdP subject links;
/// - `app_consent` (0014): the third-party app consents;
/// - `claim_link` (0001, 0011, 0012, 0015): every link and link-code of every purpose and state
///   (first password, admin reset, recovery, email verification, magic link, portal invite, the
///   headless link-codes and signups): an open one is a capability, and every one stores the
///   login it was minted for;
/// - `delivery_intent` (0003, 0020, 0021): every intent (its sealed request holds the address,
///   an accepted one its message id), pending ones included, so nothing is mailed afterwards;
/// - `delivery_work` (0003, 0021): the invitation and first-password work of the user. A work and
///   its committed intent name each other, so the two references are deferred to the commit
///   (migration `0040`).
///
/// **Kept, removed by kn-identity's own retention**
/// - `grant` and `grant_token` (0001): revoked by the caller (`user-anonymized`), deleted by the
///   native job `authorization.retention` once expired (`retention`). A device session is a grant,
///   so it ends there too;
/// - `outbox` and `outbox_dead` (0002): the revocation markers, removed by the relay;
/// - `audit_pending`, `audit_window` and `identity_audit_queue.*` (0004): the audit queue,
///   removed once core stored the event (the pending pass, the window closer, the audit relay).
///
/// **Not per user**: `client_secret` (platform), `connected_app_secret` (per app),
/// `outbox_partition` and the `platform_outbox` tables.
///
/// **Not in Postgres**: the browser sessions in `KN_IDENTITY_SESSIONS` are purged by the caller
/// (the user rule lists them for a user who is not `ACTIVE`); pending requests, codes, tickets and
/// device approvals in `KN_IDENTITY_PENDING`, `_CODES`, `_TICKETS` and `_CHALLENGES` expire by
/// their TTL, and every redemption reads the user from core again, which refuses a user who is not
/// `ACTIVE`.
///
/// # Errors
///
/// A database error, or `lock` is not this transaction's.
pub async fn anonymized(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Erased, sqlx::Error> {
    lock.check(tx)?;
    // A work and its committed intent reference each other: both are checked at the commit.
    sqlx::query(DEFER).execute(tx.conn()).await?;
    let mut deleted = [0_u64; DELETES.len()];
    for (count, sql) in deleted.iter_mut().zip(DELETES) {
        *count = sqlx::query(sql)
            .bind(tx.tenant().as_uuid())
            .bind(lock.user())
            .execute(tx.conn())
            .await?
            .rows_affected();
    }
    sqlx::query(UNDEFER).execute(tx.conn()).await?;
    let [
        works,
        intents,
        links,
        credentials,
        history,
        mfa_factors,
        federated,
        consents,
        _epoch,
    ] = deleted;
    Ok(Erased {
        credentials,
        history,
        mfa_factors,
        federated,
        consents,
        links,
        intents,
        works,
    })
}

const DEFER: &str = "SET CONSTRAINTS identity.delivery_intent_work_fkey, identity.delivery_work_intent_fkey DEFERRED";
const UNDEFER: &str =
    "SET CONSTRAINTS identity.delivery_intent_work_fkey, identity.delivery_work_intent_fkey IMMEDIATE";

/// The deletes of [`anonymized`], in order: an intent before the link it names, the credential
/// epoch last.
const DELETES: [&str; 9] = [
    "DELETE FROM identity.delivery_work WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.delivery_intent WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.claim_link WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.password_history WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.federated_identity WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.app_consent WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM identity.credential_security WHERE tenant_id = $1 AND user_id = $2",
];
