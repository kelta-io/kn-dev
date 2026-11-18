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
     (extract(epoch FROM u.updated_at) * 1000000)::bigint \
     FROM platform_user u \
     LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.status = 'ACTIVE' AND u.user_type <> 'SERVICE' \
     AND (u.email = $2 OR lower(u.username) = $2) \
     ORDER BY (u.email = $2) DESC, u.id LIMIT 1";

/// One user by id in any status, with the same columns as [`LOOKUP`] and the status (kn-dev spec
/// p5/07: the federated-users route's answer).
const BY_ID: &str = "SELECT u.id, u.email, u.profile_id, p.name, u.user_type, u.first_name, u.last_name, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, \
     (extract(epoch FROM u.updated_at) * 1000000)::bigint, u.status \
     FROM platform_user u \
     LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2 AND u.email IS NOT NULL";

/// `last_login_at` and `login_count` of an `ACTIVE` user, and nothing else: no history, no
/// record event, `updated_at` left alone (finding 18). A `SERVICE` row never signs in (kn-dev spec
/// p4/02 C14), so it is never recorded either.
const RECORD_LOGIN: &str = "UPDATE platform_user \
     SET last_login_at = now(), login_count = COALESCE(login_count, 0) + 1 \
     WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE' AND user_type <> 'SERVICE'";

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
    Ok(row.map(
        |(user_id, email, profile_id, profile_name, user_type, first, last, changed, updated)| LoginMatch {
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
        },
    ))
}

/// A `BY_ID` row: id, email, profile id and name, user type, first and last name, the status
/// change and update times (microseconds), status.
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
    Ok(row.map(
        |(user_id, email, profile_id, profile_name, user_type, first, last, changed, updated, status)| {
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
            };
            (found, status)
        },
    ))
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
