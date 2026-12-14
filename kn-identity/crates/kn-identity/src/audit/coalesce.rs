//! Coalescing windows in SQL (spec p2/11 → Coalescing): a window is a row of `identity.audit_window`.
//! The outcome write upserts it; the first attempt also writes the first event, and a repeat only
//! increments `observed`. The `audit window closer` commits each closed event with the row's
//! deletion, so a rollback removes a count and a restart loses nothing.
//!
//! `service-token.issued` (kn-dev spec p4/02 C25) is coalesced the same way, one window per
//! principal over `identity.service-tokens.audit-window-seconds` ([`observe_service_token`]): the
//! mint writes it in its own transaction, and the row's `details` keep the last token's `jti` and
//! `expiresAt` for the closed event. Those windows never count toward the failure windows' cap.
//!
//! `delegated-token.issued` (kn-dev spec p5/01 C18) is coalesced the same way, one window per
//! caller, principal and source type over `identity.delegated-tokens.audit-window-seconds`
//! ([`observe_delegated_token`]); the row's `details` keep the last token's `jti`, `exp`, the
//! install, the source type and the principal for the closed event.
//!
//! `acting-principal-token.issued` (kn-dev spec p5/01 C28) is coalesced the same way, one window
//! per caller, principal and route over `identity.delegated-tokens.audit-window-seconds`
//! ([`observe_acting_principal_token`]).

use std::net::IpAddr;
use std::time::Duration;

use jiff::Timestamp;
use kn_audit::details::{
    BotChallengeFailed, ClaimLinkRedeemFailed, Coalescing, PasswordResetRefused, PortalSignupRefused, SignInFailed,
};
use kn_audit::{Actor, AuditEvent, AuditEventBuilder, AuditQueue, Client, LaneDecided, Target};
use kn_db::TenantTx;
use sqlx::Row;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::Staged;
use super::attempt::{Attempt, Decided};
use crate::settings::Values;
use crate::web::{AppState, Identity};

/// `sign-in.failed`.
pub const SIGN_IN_FAILED: &str = "sign-in.failed";
/// `claim-link.redeem-failed`.
pub const REDEEM_FAILED: &str = "claim-link.redeem-failed";
/// `password-reset.refused` (kn-dev spec p5/03 C3).
pub const RESET_REFUSED: &str = "password-reset.refused";
/// `portal-signup.refused` (kn-dev spec p5/11 C11).
pub const SIGNUP_REFUSED: &str = "portal-signup.refused";
/// `bot-challenge.failed` (kn-dev spec p5/11 → Bot challenge).
pub const CHALLENGE_FAILED: &str = "bot-challenge.failed";
/// `service-token.issued` (kn-dev spec p4/02 C25).
pub const SERVICE_TOKEN_ISSUED: &str = "service-token.issued";
/// `delegated-token.issued` (kn-dev spec p5/01 C18).
pub const DELEGATED_TOKEN_ISSUED: &str = "delegated-token.issued";
/// `acting-principal-token.issued` (kn-dev spec p5/01 C28).
pub const ACTING_PRINCIPAL_TOKEN_ISSUED: &str = "acting-principal-token.issued";

/// The most windows the closer takes in one tenant's transaction.
const CLOSE_BATCH: i64 = 500;

/// A login as core's lookup normalizes it.
pub fn normalize_login(login: &str) -> String {
    login.trim().to_lowercase()
}

/// The federation details of a `sign-in.failed` window (kn-dev spec p5/06 C17): kept in the
/// window's `details` column, so the closed event repeats them, and part of its key. Never a
/// token, a code, `state`, `nonce`, `sub` or `error_description`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extra {
    /// The `oidc-providers` row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The `auth-methods` row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    /// `idp-error`'s RFC 6749 code, or `other`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idp_error: Option<String>,
    /// `id-token-invalid`'s first failed check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// A provisioning refusal's core error code (kn-dev spec p5/07 → Refusals).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// `PROVISIONING_CONDITION`'s failed claim pointer, never its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    /// `claim-link.redeem-failed`: the known link's purpose (kn-dev spec p5/10 C17).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// The portal app of a headless request (kn-dev spec p5/11 C11): `portal-signup.refused`,
    /// `bot-challenge.failed`, a link-code's `claim-link.redeem-failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// `bot-challenge.failed`: the headless route, `sign-in-links` or `portal-signups`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

impl Extra {
    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn json(&self) -> Option<serde_json::Value> {
        (!self.is_empty()).then(|| serde_json::to_value(self).ok()).flatten()
    }

    fn of(details: Option<serde_json::Value>) -> Self {
        details.and_then(|d| serde_json::from_value(d).ok()).unwrap_or_default()
    }
}

/// One failed attempt to count.
#[derive(Clone, Debug)]
pub struct Observation {
    /// [`SIGN_IN_FAILED`], [`REDEEM_FAILED`], [`RESET_REFUSED`], [`SIGNUP_REFUSED`] or
    /// [`CHALLENGE_FAILED`].
    pub event_type: &'static str,
    /// The reason.
    pub reason: &'static str,
    /// The typed login.
    pub login: Option<String>,
    /// The account or the link's user.
    pub user: Option<Uuid>,
    /// The client or the link.
    pub target: Option<Target>,
    /// The signed address.
    pub ip: Option<IpAddr>,
    /// The federation details (empty for a password attempt).
    pub extra: Extra,
}

fn field(key: &mut Vec<u8>, value: &[u8]) {
    key.extend_from_slice(&(value.len() as u64).to_be_bytes());
    key.extend_from_slice(value);
}

impl Observation {
    /// Every attribution dimension the closed event repeats; `User-Agent` never, or a caller could
    /// open a window per request.
    fn key(&self, tenant: Uuid, login: Option<&str>) -> Vec<u8> {
        let mut key = Vec::new();
        field(&mut key, b"identified");
        field(&mut key, tenant.as_bytes());
        field(&mut key, self.event_type.as_bytes());
        field(&mut key, self.reason.as_bytes());
        field(
            &mut key,
            self.user.map(|u| u.to_string()).unwrap_or_default().as_bytes(),
        );
        let target = self.target.as_ref().map(|t| t.id.as_str()).unwrap_or_default();
        field(&mut key, target.as_bytes());
        field(&mut key, login.unwrap_or_default().as_bytes());
        let ip = self.ip.map(|ip| ip.to_canonical().to_string()).unwrap_or_default();
        field(&mut key, ip.as_bytes());
        if let Some(extra) = self.extra.json() {
            field(&mut key, extra.to_string().as_bytes());
        }
        crate::util::sha256(&key).to_vec()
    }

    fn aggregate_key(&self, tenant: Uuid) -> Vec<u8> {
        let mut key = Vec::new();
        field(&mut key, b"aggregate");
        field(&mut key, tenant.as_bytes());
        field(&mut key, self.event_type.as_bytes());
        field(&mut key, self.reason.as_bytes());
        crate::util::sha256(&key).to_vec()
    }
}

const REPEAT: &str = "UPDATE identity.audit_window SET observed = observed + 1 \
     WHERE tenant_id = $1 AND key_hash = $2";

const OPEN_WINDOWS: &str = "SELECT count(*) FROM identity.audit_window \
     WHERE tenant_id = $1 AND NOT aggregate \
     AND event_type NOT IN ('service-token.issued', 'delegated-token.issued', 'acting-principal-token.issued') \
     AND event_type NOT LIKE 'connected-app.%'";

const OPEN: &str = "INSERT INTO identity.audit_window \
     (window_id, tenant_id, key_hash, event_type, reason, aggregate, login, user_id, target, client_ip, \
      first_event_id, closed_event_id, observed, ends_at, details) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 1, \
             clock_timestamp() + make_interval(secs => $13::double precision), $14) \
     ON CONFLICT (tenant_id, key_hash) DO UPDATE SET observed = identity.audit_window.observed + 1 \
     RETURNING (xmax = 0) AS inserted, (extract(epoch FROM ends_at) * 1000000)::bigint AS ends_at";

pub(crate) fn timestamp(micros: i64) -> kn_audit::Result<Timestamp> {
    Timestamp::from_microsecond(micros).map_err(|_| kn_audit::AuditError::Invalid("a window's deadline"))
}

/// Writes one failed attempt in `tx`: a repeat of an open window, a new window and its first event,
/// or, past the cap, the tenant's aggregate window for this type and reason. Losing the insert race
/// makes the attempt a repeat. The caller commits `staged`.
///
/// # Errors
///
/// A storage failure: the attempt stays uncounted.
pub async fn observe(
    attempt: &Attempt,
    decided: &Decided,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    observation: &Observation,
    values: &Values,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let login = observation.login.as_deref().map(normalize_login);
    let key = observation.key(tenant, login.as_deref());
    let repeated = sqlx::query(REPEAT).bind(tenant).bind(&key).execute(tx.conn()).await?;
    if repeated.rows_affected() > 0 {
        return Ok(());
    }
    let open: i64 = sqlx::query_scalar(OPEN_WINDOWS)
        .bind(tenant)
        .fetch_one(tx.conn())
        .await?;
    let aggregate = open >= values.audit_max_windows();
    let (key, login, user, target, ip) = if aggregate {
        (observation.aggregate_key(tenant), None, None, None, None)
    } else {
        let target = observation.target.clone();
        (key, login, observation.user, target, observation.ip)
    };
    let (window, first, closed) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let target_json = target
        .as_ref()
        .map(|t| serde_json::to_value(t).map_err(|_| kn_audit::AuditError::Invalid("a window's target")))
        .transpose()?;
    let row = sqlx::query(OPEN)
        .bind(window)
        .bind(tenant)
        .bind(&key)
        .bind(observation.event_type)
        .bind(observation.reason)
        .bind(aggregate)
        .bind(login.as_deref())
        .bind(user)
        .bind(target_json)
        .bind(ip.map(|ip| ip.to_canonical().to_string()))
        .bind(first)
        .bind(closed)
        .bind(values.audit_coalesce().as_secs_f64())
        .bind(observation.extra.json())
        .fetch_one(tx.conn())
        .await?;
    if !row.try_get::<bool, _>("inserted")? {
        return Ok(());
    }
    let ends = timestamp(row.try_get("ends_at")?)?.to_string();
    let coalescing = Coalescing::first(window, ends, aggregate);
    let typed = if aggregate { None } else { observation.login.as_deref() };
    let builder = phase(
        observation.event_type,
        observation.reason,
        coalescing,
        None,
        typed,
        &observation.extra,
    )?
    .id(first)
    .user(user)
    .target(target);
    let builder = if aggregate {
        builder.correlation(Some(first.to_string()))
    } else {
        attempt.stamp(builder)
    };
    let event = builder.observations(1).build()?;
    staged
        .enqueue_decided(&attempt.state().audit, tx, event, decided.token(attempt))
        .await
}

/// One issued service token to audit (kn-dev spec p4/02 C25).
#[derive(Clone, Debug)]
pub struct ServiceTokenIssue {
    /// The service principal.
    pub principal: Uuid,
    /// Its display name, for the target.
    pub name: Option<String>,
    /// The token's `jti`.
    pub jti: Uuid,
    /// The token's `exp`.
    pub expires_at: Timestamp,
}

impl ServiceTokenIssue {
    /// One window per principal: a repeat is the next token of the same principal.
    fn key(&self, tenant: Uuid) -> Vec<u8> {
        let mut key = Vec::new();
        field(&mut key, b"service-token");
        field(&mut key, tenant.as_bytes());
        field(&mut key, SERVICE_TOKEN_ISSUED.as_bytes());
        field(&mut key, self.principal.as_bytes());
        crate::util::sha256(&key).to_vec()
    }
}

pub(crate) const OPEN_SERVICE_TOKEN: &str = "INSERT INTO identity.audit_window \
     (window_id, tenant_id, key_hash, event_type, reason, aggregate, login, user_id, target, client_ip, \
      first_event_id, closed_event_id, observed, ends_at, details) \
     VALUES ($1, $2, $3, $4, NULL, false, NULL, $5, $6, NULL, $7, $8, 1, \
             clock_timestamp() + make_interval(secs => $9::double precision), $10) \
     ON CONFLICT (tenant_id, key_hash) DO UPDATE SET observed = identity.audit_window.observed + 1, \
         details = EXCLUDED.details \
     RETURNING (xmax = 0) AS inserted, (extract(epoch FROM ends_at) * 1000000)::bigint AS ends_at";

/// Writes one issued service token in the mint's `tx` (kn-dev spec p4/02 C25): a repeat of the
/// principal's open window, which keeps this token's `jti` and expiry for the closed event, or a new
/// window and its first event through `staged`. The mint holds the user lock, so two tokens of one
/// principal never race for the window. The caller commits `staged`.
///
/// # Errors
///
/// A closed lane ([`kn_audit::AuditError::LaneClosed`]) or a storage failure: the caller rolls the
/// mint back.
pub async fn observe_service_token(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    issue: &ServiceTokenIssue,
    window: Duration,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let target = super::events::service_principal(issue.principal, issue.name.clone());
    let target_json = serde_json::to_value(&target).map_err(|_| kn_audit::AuditError::Invalid("a window's target"))?;
    let expires_at = issue.expires_at.to_string();
    let details = serde_json::json!({ "jti": issue.jti, "expiresAt": expires_at });
    let (window_id, first, closed) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let row = sqlx::query(OPEN_SERVICE_TOKEN)
        .bind(window_id)
        .bind(tenant)
        .bind(issue.key(tenant))
        .bind(SERVICE_TOKEN_ISSUED)
        .bind(issue.principal)
        .bind(target_json)
        .bind(first)
        .bind(closed)
        .bind(window.as_secs_f64())
        .bind(details)
        .fetch_one(tx.conn())
        .await?;
    if !row.try_get::<bool, _>("inserted")? {
        return Ok(());
    }
    let ends = timestamp(row.try_get("ends_at")?)?.to_string();
    let event = super::events::service_token_issued(
        issue.principal,
        target,
        issue.jti,
        expires_at,
        Coalescing::first(window_id, ends, false),
        None,
    )
    .id(first)
    .observations(1)
    .build()?;
    staged.enqueue(queue, tx, event).await
}

/// One issued delegated token to audit (kn-dev spec p5/01 C18). Holds no token and no source
/// reference.
#[derive(Clone, Debug)]
pub struct DelegatedTokenIssue {
    /// The caller: the actor `user` and the event's user.
    pub caller: Uuid,
    /// The install's service principal: the actor's `via`.
    pub principal: Uuid,
    /// The install.
    pub install: Uuid,
    /// The delegated grant: the target.
    pub grant: Uuid,
    /// `access-token` or `pat`.
    pub source_type: &'static str,
    /// The token's `jti`.
    pub jti: Uuid,
    /// The token's `exp`.
    pub expires_at: Timestamp,
}

impl DelegatedTokenIssue {
    /// One window per caller, principal and source type.
    fn key(&self, tenant: Uuid) -> Vec<u8> {
        let mut key = Vec::new();
        field(&mut key, b"delegated-token");
        field(&mut key, tenant.as_bytes());
        field(&mut key, DELEGATED_TOKEN_ISSUED.as_bytes());
        field(&mut key, self.caller.as_bytes());
        field(&mut key, self.principal.as_bytes());
        field(&mut key, self.source_type.as_bytes());
        crate::util::sha256(&key).to_vec()
    }
}

/// Writes one issued delegated token in the mint's `tx` (kn-dev spec p5/01 C18), as
/// [`observe_service_token`] does: a repeat of the open window of the caller, principal and source
/// type, which keeps this token's details for the closed event, or a new window and its first
/// event through `staged`. The mint holds both users' locks, so two tokens of one window never race
/// for it. The caller commits `staged`.
///
/// # Errors
///
/// A closed lane or a storage failure: the caller rolls the mint back.
pub async fn observe_delegated_token(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    issue: &DelegatedTokenIssue,
    window: Duration,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let target = super::events::delegated_grant(issue.grant);
    let target_json = serde_json::to_value(&target).map_err(|_| kn_audit::AuditError::Invalid("a window's target"))?;
    let exp = issue.expires_at.to_string();
    let details = serde_json::json!({
        "jti": issue.jti,
        "exp": exp,
        "tenantModule": issue.install,
        "sourceType": issue.source_type,
        "principal": issue.principal,
    });
    let (window_id, first, closed) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let row = sqlx::query(OPEN_SERVICE_TOKEN)
        .bind(window_id)
        .bind(tenant)
        .bind(issue.key(tenant))
        .bind(DELEGATED_TOKEN_ISSUED)
        .bind(issue.caller)
        .bind(target_json)
        .bind(first)
        .bind(closed)
        .bind(window.as_secs_f64())
        .bind(details)
        .fetch_one(tx.conn())
        .await?;
    if !row.try_get::<bool, _>("inserted")? {
        return Ok(());
    }
    let ends = timestamp(row.try_get("ends_at")?)?.to_string();
    let event = super::events::delegated_token_issued(
        &super::events::DelegatedIssued {
            caller: issue.caller,
            principal: issue.principal,
            install: issue.install,
            source_type: issue.source_type.to_owned(),
            jti: issue.jti,
            exp,
        },
        target,
        Coalescing::first(window_id, ends, false),
        None,
    )
    .id(first)
    .observations(1)
    .build()?;
    staged.enqueue(queue, tx, event).await
}

/// One issued acting principal token to audit (kn-dev spec p5/01 C28). Holds no token.
#[derive(Clone, Debug)]
pub struct ActingTokenIssue {
    /// The caller: the actor `user` and the event's user.
    pub caller: Uuid,
    /// The install's service principal: the actor's `via`.
    pub principal: Uuid,
    /// The install.
    pub install: Uuid,
    /// The principal's grant: the target.
    pub grant: Uuid,
    /// The route's key.
    pub route: String,
    /// The token's `jti`.
    pub jti: Uuid,
    /// The token's `exp`.
    pub expires_at: Timestamp,
}

impl ActingTokenIssue {
    /// One window per caller, principal and route.
    fn key(&self, tenant: Uuid) -> Vec<u8> {
        let mut key = Vec::new();
        field(&mut key, b"acting-principal-token");
        field(&mut key, tenant.as_bytes());
        field(&mut key, ACTING_PRINCIPAL_TOKEN_ISSUED.as_bytes());
        field(&mut key, self.caller.as_bytes());
        field(&mut key, self.principal.as_bytes());
        field(&mut key, self.route.as_bytes());
        crate::util::sha256(&key).to_vec()
    }
}

/// Writes one issued acting principal token in the mint's `tx` (kn-dev spec p5/01 C28), as
/// [`observe_delegated_token`] does, one window per caller, principal and route.
///
/// # Errors
///
/// A closed lane or a storage failure: the caller rolls the mint back.
pub async fn observe_acting_principal_token(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    issue: &ActingTokenIssue,
    window: Duration,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let target = super::events::delegated_grant(issue.grant);
    let target_json = serde_json::to_value(&target).map_err(|_| kn_audit::AuditError::Invalid("a window's target"))?;
    let exp = issue.expires_at.to_string();
    let details = serde_json::json!({
        "jti": issue.jti,
        "exp": exp,
        "tenantModule": issue.install,
        "route": issue.route,
        "principal": issue.principal,
    });
    let (window_id, first, closed) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let row = sqlx::query(OPEN_SERVICE_TOKEN)
        .bind(window_id)
        .bind(tenant)
        .bind(issue.key(tenant))
        .bind(ACTING_PRINCIPAL_TOKEN_ISSUED)
        .bind(issue.caller)
        .bind(target_json)
        .bind(first)
        .bind(closed)
        .bind(window.as_secs_f64())
        .bind(details)
        .fetch_one(tx.conn())
        .await?;
    if !row.try_get::<bool, _>("inserted")? {
        return Ok(());
    }
    let ends = timestamp(row.try_get("ends_at")?)?.to_string();
    let event = super::events::acting_principal_token_issued(
        &super::events::ActingIssued {
            caller: issue.caller,
            principal: issue.principal,
            install: issue.install,
            route: issue.route.clone(),
            jti: issue.jti,
            exp,
        },
        target,
        Coalescing::first(window_id, ends, false),
        None,
    )
    .id(first)
    .observations(1)
    .build()?;
    staged.enqueue(queue, tx, event).await
}

/// The closed event of an `acting-principal-token.issued` window: the last token's details, and
/// how many more tokens the window counted.
fn acting_token_closed(
    row: &sqlx::postgres::PgRow,
    coalescing: Coalescing,
    repeats: u64,
) -> kn_audit::Result<AuditEventBuilder> {
    let invalid = || kn_audit::AuditError::Invalid("an acting-principal-token window's details");
    let details: Option<serde_json::Value> = row.try_get("details")?;
    let details = details.ok_or_else(invalid)?;
    let text = |name: &str| {
        details
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let id = |name: &str| text(name).and_then(|v| Uuid::parse_str(&v).map_err(|_| invalid()));
    let caller: Option<Uuid> = row.try_get("user_id")?;
    let issued = super::events::ActingIssued {
        caller: caller.ok_or_else(invalid)?,
        principal: id("principal")?,
        install: id("tenantModule")?,
        route: text("route")?,
        jti: id("jti")?,
        exp: text("exp")?,
    };
    let target: Option<serde_json::Value> = row.try_get("target")?;
    let target = target
        .map(serde_json::from_value::<Target>)
        .transpose()
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    Ok(super::events::acting_principal_token_issued(
        &issued,
        target,
        coalescing,
        Some(repeats),
    ))
}

/// The closed event of a `delegated-token.issued` window: the last token's details, and how many
/// more tokens the window counted.
fn delegated_token_closed(
    row: &sqlx::postgres::PgRow,
    coalescing: Coalescing,
    repeats: u64,
) -> kn_audit::Result<AuditEventBuilder> {
    let invalid = || kn_audit::AuditError::Invalid("a delegated-token window's details");
    let details: Option<serde_json::Value> = row.try_get("details")?;
    let details = details.ok_or_else(invalid)?;
    let text = |name: &str| {
        details
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let id = |name: &str| text(name).and_then(|v| Uuid::parse_str(&v).map_err(|_| invalid()));
    let caller: Option<Uuid> = row.try_get("user_id")?;
    let issued = super::events::DelegatedIssued {
        caller: caller.ok_or_else(invalid)?,
        principal: id("principal")?,
        install: id("tenantModule")?,
        source_type: text("sourceType")?,
        jti: id("jti")?,
        exp: text("exp")?,
    };
    let target: Option<serde_json::Value> = row.try_get("target")?;
    let target = target
        .map(serde_json::from_value::<Target>)
        .transpose()
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    Ok(super::events::delegated_token_issued(
        &issued,
        target,
        coalescing,
        Some(repeats),
    ))
}

/// The closed event of a `service-token.issued` window: the last token's `jti` and expiry, and
/// how many more tokens the window counted.
fn service_token_closed(
    row: &sqlx::postgres::PgRow,
    coalescing: Coalescing,
    repeats: u64,
) -> kn_audit::Result<AuditEventBuilder> {
    let invalid = || kn_audit::AuditError::Invalid("a service-token window's details");
    let details: Option<serde_json::Value> = row.try_get("details")?;
    let details = details.ok_or_else(invalid)?;
    let jti = details
        .get("jti")
        .and_then(serde_json::Value::as_str)
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(invalid)?;
    let expires_at = details
        .get("expiresAt")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(invalid)?
        .to_owned();
    let principal: Option<Uuid> = row.try_get("user_id")?;
    let principal = principal.ok_or_else(invalid)?;
    let target: Option<serde_json::Value> = row.try_get("target")?;
    let target = target
        .map(serde_json::from_value::<Target>)
        .transpose()
        .map_err(|_| invalid())?
        .unwrap_or_else(|| super::events::service_principal(principal, None));
    Ok(super::events::service_token_issued(
        principal,
        target,
        jti,
        expires_at,
        coalescing,
        Some(repeats),
    ))
}

/// A coalesced event's type, actor and details.
pub(super) fn phase(
    event_type: &str,
    reason: &str,
    coalescing: Coalescing,
    repeats: Option<u64>,
    login: Option<&str>,
    extra: &Extra,
) -> kn_audit::Result<AuditEventBuilder> {
    match event_type {
        SIGN_IN_FAILED => Ok(AuditEvent::builder(SIGN_IN_FAILED)
            .actor(login.map_or_else(Actor::anonymous, Actor::anonymous_login))
            .details(&SignInFailed {
                reason: reason.to_owned(),
                provider: extra.provider.clone(),
                auth_method: extra.auth_method.clone(),
                idp_error: extra.idp_error.clone(),
                check: extra.check.clone(),
                code: extra.code.clone(),
                claim: extra.claim.clone(),
                coalescing: Some(coalescing),
                repeats,
            })),
        REDEEM_FAILED => {
            Ok(AuditEvent::builder(REDEEM_FAILED)
                .actor(Actor::anonymous())
                .details(&ClaimLinkRedeemFailed {
                    reason: reason.to_owned(),
                    purpose: extra.purpose.clone(),
                    client_id: extra.client_id.clone(),
                    coalescing,
                    repeats,
                }))
        }
        RESET_REFUSED => Ok(AuditEvent::builder(RESET_REFUSED)
            .actor(login.map_or_else(Actor::anonymous, Actor::anonymous_login))
            .details(&PasswordResetRefused {
                reason: reason.to_owned(),
                coalescing: Some(coalescing),
                repeats,
            })),
        SIGNUP_REFUSED => Ok(AuditEvent::builder(SIGNUP_REFUSED)
            .actor(login.map_or_else(Actor::anonymous, Actor::anonymous_login))
            .details(&PortalSignupRefused {
                reason: reason.to_owned(),
                client_id: extra.client_id.clone(),
                coalescing: Some(coalescing),
                repeats,
            })),
        CHALLENGE_FAILED => {
            Ok(AuditEvent::builder(CHALLENGE_FAILED)
                .actor(Actor::anonymous())
                .details(&BotChallengeFailed {
                    reason: reason.to_owned(),
                    route: extra
                        .route
                        .clone()
                        .ok_or(kn_audit::AuditError::Invalid("a challenge window's route"))?,
                    client_id: extra.client_id.clone(),
                    coalescing: Some(coalescing),
                    repeats,
                }))
        }
        _ => Err(kn_audit::AuditError::Invalid("a window's event type")),
    }
}

const DUE: &str = "SELECT window_id, event_type, reason, aggregate, login, user_id, target, client_ip, \
     first_event_id, closed_event_id, observed, details, (extract(epoch FROM ends_at) * 1000000)::bigint AS ends_at \
     FROM identity.audit_window WHERE tenant_id = $1 AND ends_at <= clock_timestamp() \
     ORDER BY ends_at LIMIT $2 FOR UPDATE SKIP LOCKED";

const CLOSE: &str = "DELETE FROM identity.audit_window WHERE tenant_id = $1 AND window_id = $2";

const EARLIEST: &str = "SELECT (extract(epoch FROM min(ends_at) - clock_timestamp()) * 1000)::bigint \
     FROM identity.audit_window WHERE tenant_id = $1";

fn closed_event(row: &sqlx::postgres::PgRow) -> kn_audit::Result<(Uuid, Option<AuditEvent>)> {
    let window: Uuid = row.try_get("window_id")?;
    let event_type: String = row.try_get("event_type")?;
    if crate::connected_apps::audit::is_window_type(&event_type) {
        let observed: i64 = row.try_get("observed")?;
        let ends = timestamp(row.try_get("ends_at")?)?;
        let repeats = u64::try_from(observed - 1).unwrap_or(0);
        let coalescing = Coalescing::closed(window, ends.to_string(), row.try_get("first_event_id")?, false);
        let event = crate::connected_apps::audit::closed(row, &event_type, coalescing, repeats)?
            .map(|builder| builder.id(row.try_get("closed_event_id")?).at(ends).build())
            .transpose()?;
        return Ok((window, event));
    }
    if crate::consent::audit::is_window_type(&event_type) {
        let observed: i64 = row.try_get("observed")?;
        let ends = timestamp(row.try_get("ends_at")?)?;
        let repeats = u64::try_from(observed - 1).unwrap_or(0);
        let coalescing = Coalescing::closed(window, ends.to_string(), row.try_get("first_event_id")?, false);
        let event = crate::consent::audit::closed(row, &event_type, coalescing, repeats)?
            .id(row.try_get("closed_event_id")?)
            .at(ends)
            .build()?;
        return Ok((window, Some(event)));
    }
    let reason: Option<String> = row.try_get("reason")?;
    let aggregate: bool = row.try_get("aggregate")?;
    let login: Option<String> = row.try_get("login")?;
    let target: Option<serde_json::Value> = row.try_get("target")?;
    let client_ip: Option<String> = row.try_get("client_ip")?;
    let observed: i64 = row.try_get("observed")?;
    let ends = timestamp(row.try_get("ends_at")?)?;
    let target = target
        .map(serde_json::from_value::<Target>)
        .transpose()
        .map_err(|_| kn_audit::AuditError::Invalid("a window's target"))?;
    let repeats = u64::try_from(observed - 1).unwrap_or(0);
    let coalescing = Coalescing::closed(window, ends.to_string(), row.try_get("first_event_id")?, aggregate);
    if event_type == SERVICE_TOKEN_ISSUED
        || event_type == DELEGATED_TOKEN_ISSUED
        || event_type == ACTING_PRINCIPAL_TOKEN_ISSUED
    {
        let builder = if event_type == SERVICE_TOKEN_ISSUED {
            service_token_closed(row, coalescing, repeats)?
        } else if event_type == DELEGATED_TOKEN_ISSUED {
            delegated_token_closed(row, coalescing, repeats)?
        } else {
            acting_token_closed(row, coalescing, repeats)?
        };
        let event = builder
            .id(row.try_get("closed_event_id")?)
            .at(ends)
            .observations(repeats + 1)
            .build()?;
        return Ok((window, Some(event)));
    }
    let client = client_ip
        .and_then(|ip| ip.parse::<IpAddr>().ok())
        .map(|ip| Client::new(Some(ip), None));
    let event = phase(
        &event_type,
        reason.as_deref().unwrap_or_default(),
        coalescing,
        Some(repeats),
        login.as_deref(),
        &Extra::of(row.try_get("details")?),
    )?
    .id(row.try_get("closed_event_id")?)
    .at(ends)
    .user(row.try_get("user_id")?)
    .target(target)
    .client(client)
    .observations(repeats + 1)
    .build()?;
    Ok((window, Some(event)))
}

/// Closes `tenant`'s windows past their deadline in one transaction, whatever the lane: a closed
/// event's charge was taken with its repeats. Answers how long until the next deadline.
async fn close_tenant(state: &Identity, scope: &kn_db::TenantScope) -> kn_audit::Result<Option<Duration>> {
    let queue = &state.audit;
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:audit/coalesce"))
        .await?;
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(DUE)
        .bind(tenant)
        .bind(CLOSE_BATCH)
        .fetch_all(tx.conn())
        .await?;
    let mut staged = Staged::new();
    for row in &rows {
        let (window, event) = closed_event(row)?;
        if let Some(event) = event {
            let decided: LaneDecided = queue.decide_window_close();
            staged.enqueue_decided(queue, &mut tx, event, decided).await?;
        }
        sqlx::query(CLOSE).bind(tenant).bind(window).execute(tx.conn()).await?;
    }
    let earliest: Option<i64> = sqlx::query_scalar(EARLIEST).bind(tenant).fetch_one(tx.conn()).await?;
    staged.commit(queue, tx).await?;
    Ok(earliest.map(|ms| Duration::from_millis(u64::try_from(ms).unwrap_or(0))))
}

/// One pass over every tenant, one `TenantTx` each. Answers how long until the earliest deadline it
/// read; a tenant that fails is retried on the next pass.
pub async fn close_due(state: &Identity) -> Option<Duration> {
    let mut earliest: Option<Duration> = None;
    for tenant in state.tenants.all() {
        let Ok(id) = kn_db::TenantId::from_uuid(tenant.id) else {
            continue;
        };
        match close_tenant(state, &crate::store::scope(id)).await {
            Ok(next) => earliest = earliest.into_iter().chain(next).min(),
            Err(error) => tracing::warn!(%error, tenant_id = %tenant.id, "closing audit windows failed"),
        }
    }
    earliest
}

/// The `audit window closer`: runs until `cancel`, sleeping until the earliest deadline it read, at
/// most `audit.capacity.refresh-ms`.
pub async fn run(state: AppState, cancel: CancellationToken) {
    loop {
        let refresh = super::capacity::settings(&state.settings.platform()).refresh;
        let next = close_due(&state).await.map_or(refresh, |next| next.min(refresh));
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(next.max(Duration::from_millis(10))) => {}
        }
    }
}

#[cfg(test)]
mod it {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde_json::{Value, json};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::audit::it::{fast, fill, named};
    use crate::it::{Check, PASSWORD, Stack, stack_with};
    use crate::settings::{AUDIT_MAX_WINDOWS, MIN_FAILURE};

    const CAP: i64 = 10;
    /// A floor that four concurrent outcome writes on one window fit under on a loaded test node.
    const QUEUED: u64 = 2000;

    async fn fail(s: &Stack, login: &str) {
        assert!(matches!(s.check(login, "wrong").await, Check::Failed), "{login}");
    }

    /// Opens the tenant's whole cap (the setting's minimum) of windows on other logins.
    async fn at_the_cap(s: &Stack) {
        let mut admin = s.tdb.admin().await;
        for slot in 0..CAP {
            sqlx::query(
                "INSERT INTO identity.audit_window (window_id, tenant_id, key_hash, event_type, reason, aggregate, \
                 first_event_id, closed_event_id, observed, ends_at) \
                 VALUES ($1, $2, $3, 'sign-in.failed', 'unknown-login', false, $1, $1, 1, now() + interval '1 hour')",
            )
            .bind(Uuid::now_v7())
            .bind(s.tenant)
            .bind(crate::util::sha256(&slot.to_be_bytes()).to_vec())
            .execute(&mut admin)
            .await
            .unwrap();
        }
    }

    async fn windows(s: &Stack) -> i64 {
        let mut admin = s.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM identity.audit_window")
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn due_now(s: &Stack) {
        let mut admin = s.tdb.admin().await;
        sqlx::query("UPDATE identity.audit_window SET ends_at = now() - interval '1 second'")
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn close(s: &Stack) {
        close_due(&s.h.state).await;
    }

    fn details(event: &Value) -> &Value {
        &event["payload"]["details"]
    }

    /// C7: the first event commits at once; repeats wait for the closed event.
    #[sqlx::test(migrations = false)]
    async fn first_at_once_repeats_at_window_end(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        for _ in 0..3 {
            fail(&s, "nobody@example.test").await;
        }
        let events = named(&s, SIGN_IN_FAILED).await;
        assert_eq!(events.len(), 1);
        assert_eq!(details(&events[0])["coalescing"]["phase"], "first");
        assert!(details(&events[0]).get("repeats").is_none());
        due_now(&s).await;
        close(&s).await;
        let events = named(&s, SIGN_IN_FAILED).await;
        assert_eq!(events.len(), 2);
        let closed = &events[1];
        assert_eq!(details(closed)["coalescing"]["phase"], "closed");
        assert_eq!(details(closed)["repeats"], 2);
        assert_eq!(details(closed)["coalescing"]["firstEventId"], events[0]["eventId"]);
        assert_eq!(closed["payload"]["client"]["userAgent"], Value::Null);
        assert_eq!(windows(&s).await, 0);
    }

    /// C7: a known account's wrong password stays individual.
    #[sqlx::test(migrations = false)]
    async fn wrong_password_never_coalesced(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        s.user_with_password("ada@example.test", PASSWORD).await;
        fail(&s, "ada@example.test").await;
        fail(&s, "ada@example.test").await;
        assert_eq!(named(&s, SIGN_IN_FAILED).await.len(), 2);
        assert_eq!(windows(&s).await, 0);
    }

    /// C7: replicas share a window through its unique key.
    ///
    /// The four writes wait on each other's row lock, so the last one ends well after one write's
    /// time; on the seeded floor it can miss the floor and answer `Unavailable`. A longer floor
    /// leaves room for the queue.
    #[sqlx::test(migrations = false)]
    async fn concurrent_first_attempts_make_one_window(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, vec![(MIN_FAILURE, json!(QUEUED))], false).await;
        futures::future::join_all((0..4).map(|_| fail(&s, "nobody@example.test"))).await;
        assert_eq!(windows(&s).await, 1);
        assert_eq!(named(&s, SIGN_IN_FAILED).await.len(), 1);
        let mut admin = s.tdb.admin().await;
        let observed: i64 = sqlx::query_scalar("SELECT observed FROM identity.audit_window")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(observed, 4);
    }

    /// C7: a rollback removes the count, the window and the first event.
    #[sqlx::test(migrations = false)]
    async fn rollback_leaves_no_window_or_count(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        let state = &s.h.state;
        let attempt = crate::audit::attempt::admitted(state, &s.ctx()).await;
        let decided = attempt.decide().unwrap();
        let values = state.settings.tenant(s.tenant_id()).await.unwrap();
        let mut tx = state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let mut staged = Staged::new();
        let observation = Observation {
            event_type: SIGN_IN_FAILED,
            reason: "unknown-login",
            login: Some("nobody@example.test".to_owned()),
            user: None,
            target: None,
            ip: None,
            extra: Extra::default(),
        };
        observe(&attempt, &decided, &mut tx, &mut staged, &observation, &values)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(windows(&s).await, 0);
        assert!(named(&s, SIGN_IN_FAILED).await.is_empty());
    }

    /// C7: a window is a row, so a restart loses nothing.
    #[sqlx::test(migrations = false)]
    async fn repeats_survive_a_restart(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        fail(&s, "nobody@example.test").await;
        fail(&s, "nobody@example.test").await;
        due_now(&s).await;
        // A new closer: nothing of a window lives in the process.
        let closer = tokio_util::sync::CancellationToken::new();
        let task = tokio::spawn(run(s.h.state.clone(), closer.clone()));
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        closer.cancel();
        task.await.unwrap();
        assert_eq!(details(&named(&s, SIGN_IN_FAILED).await[1])["repeats"], 1);
    }

    /// C7: the closer loops tenants, one transaction each: a failing tenant leaves the others.
    #[sqlx::test(migrations = false)]
    async fn closer_loops_tenants_one_tx_each(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        fail(&s, "nobody@example.test").await;
        due_now(&s).await;
        s.h.core.add_tenant("not-in-the-database");
        s.h.state.tenants.load().await.unwrap();
        close(&s).await;
        assert_eq!(windows(&s).await, 0);
    }

    /// C7: past the cap attempts join the tenant's aggregate window.
    #[sqlx::test(migrations = false)]
    async fn past_the_cap_attempts_join_the_aggregate(pool: PgPoolOptions, connect: PgConnectOptions) {
        let values = [fast(), vec![(AUDIT_MAX_WINDOWS, json!(CAP))]].concat();
        let s = stack_with(pool, connect, values, false).await;
        at_the_cap(&s).await;
        for login in ["b@example.test", "c@example.test"] {
            fail(&s, login).await;
        }
        assert_eq!(windows(&s).await, CAP + 1);
        let mut admin = s.tdb.admin().await;
        let observed: i64 = sqlx::query_scalar("SELECT observed FROM identity.audit_window WHERE aggregate")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(observed, 2);
    }

    /// C7, Q4: an aggregate window's events hold no identity.
    #[sqlx::test(migrations = false)]
    async fn aggregate_events_hold_no_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
        let values = [fast(), vec![(AUDIT_MAX_WINDOWS, json!(CAP))]].concat();
        let s = stack_with(pool, connect, values, false).await;
        at_the_cap(&s).await;
        fail(&s, "a@example.test").await;
        fail(&s, "b@example.test").await;
        let mut admin = s.tdb.admin().await;
        sqlx::query("DELETE FROM identity.audit_window WHERE NOT aggregate")
            .execute(&mut admin)
            .await
            .unwrap();
        due_now(&s).await;
        close(&s).await;
        let events = named(&s, SIGN_IN_FAILED).await;
        assert_eq!(events.len(), 2);
        for event in &events {
            let payload = &event["payload"];
            assert_eq!(details(event)["coalescing"]["aggregate"], true);
            assert_eq!(payload["actor"]["login"], Value::Null);
            assert_eq!(payload["user"], Value::Null);
            assert_eq!(payload["target"], Value::Null);
            assert_eq!(payload["client"], Value::Null);
        }
    }

    /// Pending: a repeat after the deadline, before the close, counts in that window.
    #[sqlx::test(migrations = false)]
    async fn closer_counts_a_repeat_after_the_deadline(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        fail(&s, "nobody@example.test").await;
        due_now(&s).await;
        fail(&s, "nobody@example.test").await;
        close(&s).await;
        assert_eq!(details(&named(&s, SIGN_IN_FAILED).await[1])["repeats"], 1);
    }

    /// Pending: a closed lane cannot strand a window.
    #[sqlx::test(migrations = false)]
    async fn closed_lane_does_not_strand_a_window(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        fail(&s, "nobody@example.test").await;
        fill(&s, true);
        due_now(&s).await;
        close(&s).await;
        assert_eq!(windows(&s).await, 0);
        assert_eq!(named(&s, SIGN_IN_FAILED).await.len(), 2);
    }
}
