//! The sign-in reads core answers for kn-identity (spec p1/06 → Internal tenancy API): the login
//! lookup (R19, C14, C20) and the login recording (R20). Both run in the named tenant's
//! `TenantTx`; the caller (the internal route) refuses a tenant that is not routable first.
//! Shapes: kn-protocol `schemas/internal/user-lookup.v1.schema.json`.

use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::me::display_name;

/// The one `ACTIVE`, non-`SERVICE` user whose email equals the normalized login or, failing
/// that, whose username equals it ignoring case (`$2` is the login trimmed and lower-cased).
const LOOKUP: &str = "SELECT u.id, u.email, u.profile_id, p.name, u.user_type, u.first_name, u.last_name, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, \
     (extract(epoch FROM u.updated_at) * 1000000)::bigint, u.email_verified_at IS NOT NULL \
     FROM platform_user u \
     LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.status = 'ACTIVE' AND u.user_type <> 'SERVICE' \
     AND (u.email = $2 OR lower(u.username) = $2) \
     ORDER BY (u.email = $2) DESC, u.id LIMIT 1";

/// One user by id in any status, with the same columns as [`LOOKUP`] and the status (kn-dev spec
/// p5/07: the federated-users route's answer).
const BY_ID: &str = "SELECT u.id, u.email, u.profile_id, p.name, u.user_type, u.first_name, u.last_name, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, \
     (extract(epoch FROM u.updated_at) * 1000000)::bigint, u.email_verified_at IS NOT NULL, u.status \
     FROM platform_user u \
     LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2 AND u.email IS NOT NULL";

/// The one non-`SERVICE` user whose email equals the normalized login, in any status, with the
/// same columns as [`BY_ID`] (kn-dev spec p5/03: the lookup's `anyStatus`, so forgot-password
/// tells an inactive user from an unknown login). A username never matches.
const BY_EMAIL: &str = "SELECT u.id, u.email, u.profile_id, p.name, u.user_type, u.first_name, u.last_name, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, \
     (extract(epoch FROM u.updated_at) * 1000000)::bigint, u.email_verified_at IS NOT NULL, u.status \
     FROM platform_user u \
     LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.email = $2 AND u.user_type <> 'SERVICE'";

/// `last_login_at` and `login_count` of an `ACTIVE` user, and nothing else: no history, no
/// record event, `updated_at` left alone (finding 18). A `SERVICE` row never signs in (kn-dev spec
/// p4/02 C14), so it is never recorded either.
const RECORD_LOGIN: &str = "UPDATE platform_user \
     SET last_login_at = now(), login_count = COALESCE(login_count, 0) + 1 \
     WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE' AND user_type <> 'SERVICE'";

/// `email_verified_at` of an `ACTIVE`, non-`SERVICE` user whose stored email is `$3` (kn-dev spec
/// p5/03 C9): a narrow update of a system-maintained field, as [`RECORD_LOGIN`]. A time already
/// set is kept.
const VERIFY_EMAIL: &str = "UPDATE platform_user \
     SET email_verified_at = COALESCE(email_verified_at, now()) \
     WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE' AND user_type <> 'SERVICE' AND email = $3";

/// Whether the user [`VERIFY_EMAIL`] did not stamp is `ACTIVE` and not `SERVICE`: then its email
/// differs.
const VERIFY_EMAIL_ACTIVE: &str = "SELECT EXISTS (SELECT 1 FROM platform_user \
     WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE' AND user_type <> 'SERVICE')";

/// Kn-dev spec p9/07 R22 (decided 2026-12-13): a `PENDING_ACTIVATION` `INTERNAL` or `PORTAL`
/// user that is not a self-signup user becomes `ACTIVE` when it redeems the link its node
/// invitation minted. A narrow write in the redeeming transaction, under kn-identity's user lock,
/// so the user is active exactly when the credential or session the link gives is: no record
/// history and no record event (kn-identity audits it as `user.status-changed`); `updated_at`
/// moves, so an edit made on the pending row is refused (`412`), and the status trigger stamps
/// `status_changed_at`.
const ACTIVATE_INVITEE: &str = "UPDATE platform_user SET status = 'ACTIVE', updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING_ACTIVATION' \
       AND user_type IN ('INTERNAL', 'PORTAL') AND signup_pending_until IS NULL";

type LookupRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    i64,
    i64,
    bool,
);

/// A user sign-in found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginMatch {
    /// The user.
    pub user_id: Uuid,
    /// The stored email.
    pub email: String,
    /// The profile, if any.
    pub profile_id: Option<Uuid>,
    /// The profile's name, if any.
    pub profile_name: Option<String>,
    /// `INTERNAL` or `PORTAL`.
    pub user_type: String,
    /// First and last name, or the email.
    pub display_name: String,
    /// The first name; `None` when blank (userinfo's `given_name`, spec p1/09a → Claims).
    pub first_name: Option<String>,
    /// The last name; `None` when blank (userinfo's `family_name`).
    pub last_name: Option<String>,
    /// The user's last change (userinfo's `updated_at`).
    pub updated_at: jiff::Timestamp,
    /// When `status` last changed (spec p1/09b X17).
    pub status_changed_at: jiff::Timestamp,
    /// Whether the stored email is verified (`emailVerifiedAt` set; kn-dev spec p5/03).
    pub email_verified: bool,
    /// The user's live assignments (kn-dev spec p9/02 R11, R12).
    pub assignments: Vec<crate::assignments::Listed>,
}

impl LoginMatch {
    /// The answer of `POST /internal/users/lookup`.
    pub fn doc(&self) -> Value {
        json!({
            "userId": self.user_id,
            "email": self.email,
            "profileId": self.profile_id,
            "profileName": self.profile_name,
            "userType": self.user_type,
            "displayName": self.display_name,
            "firstName": self.first_name,
            "lastName": self.last_name,
            "updatedAt": self.updated_at.to_string(),
            "statusChangedAt": self.status_changed_at.to_string(),
            "emailVerified": self.email_verified,
            "assignments": self.assignments.iter().map(crate::assignments::Listed::lookup_doc).collect::<Vec<_>>(),
        })
    }
}

/// The login as stored: trimmed and lower-cased (the email's normal form, R12).
pub fn normalize_login(login: &str) -> String {
    login.trim().to_lowercase()
}

/// Finds the user `login` names in `tx`'s tenant (R19, C14).
pub async fn lookup(tx: &mut TenantTx<'_>, login: &str) -> Result<Option<LoginMatch>, sqlx::Error> {
    let login = normalize_login(login);
    if login.is_empty() {
        return Ok(None);
    }
    let tenant = tx.tenant();
    let row: Option<LookupRow> = sqlx::query_as(LOOKUP)
        .bind(tenant.as_uuid())
        .bind(&login)
        .fetch_optional(tx.conn())
        .await?;
    let row = row.map(
        |(user_id, email, profile_id, profile_name, user_type, first, last, changed, updated, verified)| LoginMatch {
            display_name: display_name(first.as_deref(), last.as_deref(), &email),
            first_name: held(first),
            last_name: held(last),
            user_id,
            email,
            profile_id,
            profile_name,
            user_type,
            updated_at: micros(updated),
            status_changed_at: micros(changed),
            email_verified: verified,
            assignments: Vec::new(),
        },
    );
    with_assignments(tx, row).await
}

/// `found` with its user's live assignments.
async fn with_assignments(tx: &mut TenantTx<'_>, found: Option<LoginMatch>) -> Result<Option<LoginMatch>, sqlx::Error> {
    let Some(mut found) = found else {
        return Ok(None);
    };
    found.assignments = crate::assignments::live_of(tx, found.user_id).await?;
    Ok(Some(found))
}

/// A `BY_ID` row: id, email, profile id and name, user type, first and last name, the status
/// change and update times (microseconds), whether the email is verified, status.
type ByIdRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    i64,
    i64,
    bool,
    String,
);

/// The user `id` of `tx`'s tenant in any status, with its status; `None` for a missing user or one
/// without an email (a `SERVICE` row). The answer of kn-dev spec p5/07's federated-users route.
pub async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<(LoginMatch, String)>, sqlx::Error> {
    let tenant = tx.tenant();
    let row: Option<ByIdRow> = sqlx::query_as(BY_ID)
        .bind(tenant.as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    with_status_and_assignments(tx, row).await
}

/// The user whose email is `login` normalized ([`normalize_login`]) in `tx`'s tenant, in any status,
/// with its status; `None` when no non-`SERVICE` user has it (kn-dev spec p5/03). A username never
/// matches.
pub async fn by_email(tx: &mut TenantTx<'_>, login: &str) -> Result<Option<(LoginMatch, String)>, sqlx::Error> {
    let email = normalize_login(login);
    if email.is_empty() {
        return Ok(None);
    }
    let tenant = tx.tenant();
    let row: Option<ByIdRow> = sqlx::query_as(BY_EMAIL)
        .bind(tenant.as_uuid())
        .bind(&email)
        .fetch_optional(tx.conn())
        .await?;
    with_status_and_assignments(tx, row).await
}

async fn with_status_and_assignments(
    tx: &mut TenantTx<'_>,
    row: Option<ByIdRow>,
) -> Result<Option<(LoginMatch, String)>, sqlx::Error> {
    let Some((found, status)) = row.map(with_status) else {
        return Ok(None);
    };
    Ok(with_assignments(tx, Some(found)).await?.map(|found| (found, status)))
}

fn with_status(
    (user_id, email, profile_id, profile_name, user_type, first, last, changed, updated, verified, status): ByIdRow,
) -> (LoginMatch, String) {
    let found = LoginMatch {
        display_name: display_name(first.as_deref(), last.as_deref(), &email),
        first_name: held(first),
        last_name: held(last),
        user_id,
        email,
        profile_id,
        profile_name,
        user_type,
        updated_at: micros(updated),
        status_changed_at: micros(changed),
        email_verified: verified,
        assignments: Vec::new(),
    };
    (found, status)
}

/// A name part as userinfo serves it: trimmed, `None` when blank.
fn held(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn micros(value: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_microsecond(value).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
}

/// Records a successful sign-in of `user` in `tx`'s tenant (R20): `false` when the user is
/// missing or not `ACTIVE` (`404`).
pub async fn record_login(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant();
    let done = sqlx::query(RECORD_LOGIN)
        .bind(tenant.as_uuid())
        .bind(user)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Activates the invited user `user` in `tx`'s tenant ([`ACTIVATE_INVITEE`]): `false` when it is
/// missing, not `PENDING_ACTIVATION`, a `SERVICE` row or a self-signup user, and then nothing is
/// written. Only kn-identity's redemption of an activating link calls it, under the user lock.
pub async fn activate_invitee(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant();
    let done = sqlx::query(ACTIVATE_INVITEE)
        .bind(tenant.as_uuid())
        .bind(user)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// What [`verify_email`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmailVerification {
    /// The user's `emailVerifiedAt` is set (now, or kept from before): `204`.
    Stamped,
    /// The user is missing, not `ACTIVE` or a `SERVICE` row: `404`.
    NoUser,
    /// The user's stored email is another address: `409`.
    OtherEmail,
}

/// Stamps `emailVerifiedAt` of `user` in `tx`'s tenant when its stored email is `email` (kn-dev
/// spec p5/03 C9): no history, no record event, `updated_at` left alone.
pub async fn verify_email(tx: &mut TenantTx<'_>, user: Uuid, email: &str) -> Result<EmailVerification, sqlx::Error> {
    let tenant = tx.tenant();
    let done = sqlx::query(VERIFY_EMAIL)
        .bind(tenant.as_uuid())
        .bind(user)
        .bind(email)
        .execute(tx.conn())
        .await?;
    if done.rows_affected() == 1 {
        return Ok(EmailVerification::Stamped);
    }
    let active: bool = sqlx::query_scalar(VERIFY_EMAIL_ACTIVE)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_one(tx.conn())
        .await?;
    Ok(if active {
        EmailVerification::OtherEmail
    } else {
        EmailVerification::NoUser
    })
}
