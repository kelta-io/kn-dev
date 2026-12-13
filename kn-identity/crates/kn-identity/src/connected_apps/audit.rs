//! The `connected-app.*` audit events kn-identity writes (kn-dev spec p5/08 C22), in the write's
//! own transaction through kn-identity's audit queue.
//!
//! - `connected-app.secret-created` and `.secret-deleted`: one event per secret; the actor is the
//!   user (or `system` for the reconcile's delete of a gone app's secrets).
//! - `connected-app.token-issued`: coalesced per (app, subject) over
//!   `identity.connected-apps.audit-window-seconds`, as `service-token.issued` is
//!   ([`observe_issued`]); the window's row keeps the last issue for the closed event.
//! - `connected-app.token-refused`: only for a `client_id` that is one of the tenant's apps,
//!   coalesced per (app, reason) ([`observe_refused`]).
//! - `connected-app.grant-revoked`: an admin's revoke of one grant (C21).
//! - `connected-app.grants-revoked`: one per (app, reason) per reconcile transaction (C10); for
//!   C12's cap eviction (`grant-limit`) coalesced per app ([`observe_grant_limit`]): the first
//!   eviction of a window writes its event at once, later ones only count, and the closer writes
//!   one event with the count of the rest. A client with a valid secret therefore writes at most
//!   two containment entries per app and window, however often it fetches a token.
//!
//! The target is the app (`oauth-client`, the app's id, its name), except `grant-revoked`'s, the
//! grant. No entry holds a secret, a verifier or a token.

use std::time::Duration;

use kn_audit::details::{
    Coalescing, ConnectedAppGrantRevoked, ConnectedAppGrantsRevoked, ConnectedAppSecretCreated,
    ConnectedAppSecretDeleted, ConnectedAppTokenIssued, ConnectedAppTokenRefused,
};
use kn_audit::{Actor, AuditEvent, AuditEventBuilder, AuditQueue, Target};
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use crate::audit::Staged;
use crate::audit::coalesce::{OPEN_SERVICE_TOKEN, timestamp};
use crate::store::sql::apps::SecretRow;

/// `connected-app.secret-created`.
pub const SECRET_CREATED: &str = "connected-app.secret-created";
/// `connected-app.secret-deleted`.
pub const SECRET_DELETED: &str = "connected-app.secret-deleted";
/// `connected-app.token-issued`.
pub const TOKEN_ISSUED: &str = "connected-app.token-issued";
/// `connected-app.token-refused`.
pub const TOKEN_REFUSED: &str = "connected-app.token-refused";
/// `connected-app.grant-revoked`.
pub const GRANT_REVOKED: &str = "connected-app.grant-revoked";
/// `connected-app.grants-revoked`.
pub const GRANTS_REVOKED: &str = "connected-app.grants-revoked";

/// Whether the closer hands a window of `event_type` to [`closed`].
pub fn is_window_type(event_type: &str) -> bool {
    matches!(event_type, TOKEN_ISSUED | TOKEN_REFUSED | GRANTS_REVOKED)
}

/// The audit target of an app.
pub fn app_target(app: Uuid, name: Option<String>) -> Target {
    Target::new("oauth-client", app.to_string(), name)
}

fn field(key: &mut Vec<u8>, value: &[u8]) {
    key.extend_from_slice(&(value.len() as u64).to_be_bytes());
    key.extend_from_slice(value);
}

pub(crate) fn window_key(tenant: Uuid, event_type: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut key = Vec::new();
    field(&mut key, b"connected-app");
    field(&mut key, tenant.as_bytes());
    field(&mut key, event_type.as_bytes());
    for part in parts {
        field(&mut key, part);
    }
    crate::util::sha256(&key).to_vec()
}

fn invalid(what: &'static str) -> kn_audit::AuditError {
    kn_audit::AuditError::Invalid(what)
}

/// Opens or repeats a window: `true` when this call opened it (the first event is the caller's).
#[allow(clippy::too_many_arguments, reason = "the window row's columns")]
pub(crate) async fn open(
    tx: &mut TenantTx<'_>,
    event_type: &str,
    key: Vec<u8>,
    user: Option<Uuid>,
    target: &Target,
    ids: (Uuid, Uuid, Uuid),
    window: Duration,
    details: serde_json::Value,
) -> kn_audit::Result<Option<String>> {
    let tenant = tx.tenant().as_uuid();
    let target_json = serde_json::to_value(target).map_err(|_| invalid("a window's target"))?;
    let (window_id, first, closed) = ids;
    let row = sqlx::query(OPEN_SERVICE_TOKEN)
        .bind(window_id)
        .bind(tenant)
        .bind(key)
        .bind(event_type)
        .bind(user)
        .bind(target_json)
        .bind(first)
        .bind(closed)
        .bind(window.as_secs_f64())
        .bind(details)
        .fetch_one(tx.conn())
        .await?;
    if !row.try_get::<bool, _>("inserted")? {
        return Ok(None);
    }
    Ok(Some(timestamp(row.try_get("ends_at")?)?.to_string()))
}

/// One issued token of an app (C12, C16): a machine token or a user token. Holds no token.
#[derive(Clone, Debug)]
pub struct Issued {
    /// The app.
    pub app_id: Uuid,
    /// Its `client_id`.
    pub client_id: String,
    /// Its name, for the target.
    pub name: String,
    /// The grant.
    pub grant_id: Uuid,
    /// The token's `jti`.
    pub jti: Uuid,
    /// `client_credentials`, `authorization_code` or `refresh_token`.
    pub grant_type: &'static str,
    /// The granted scope.
    pub scope: Vec<String>,
    /// The token's `exp`.
    pub exp: jiff::Timestamp,
    /// The subject: the app principal or the person.
    pub subject: Uuid,
}

fn issued_event(issued: &Issued, coalescing: Coalescing, repeats: Option<u64>) -> AuditEventBuilder {
    AuditEvent::builder(TOKEN_ISSUED)
        .actor(Actor::system())
        .user(Some(issued.subject))
        .target(Some(app_target(issued.app_id, Some(issued.name.clone()))))
        .details(&ConnectedAppTokenIssued {
            app_id: issued.app_id,
            client_id: issued.client_id.clone(),
            grant_id: issued.grant_id,
            jti: issued.jti,
            grant_type: issued.grant_type.to_owned(),
            scope: issued.scope.clone(),
            exp: issued.exp.to_string(),
            subject_id: issued.subject,
            coalescing: Some(coalescing),
            repeats,
        })
}

fn issued_details(issued: &Issued) -> serde_json::Value {
    serde_json::json!({
        "appId": issued.app_id,
        "clientId": issued.client_id,
        "name": issued.name,
        "grantId": issued.grant_id,
        "jti": issued.jti,
        "grantType": issued.grant_type,
        "scope": issued.scope,
        "exp": issued.exp.to_string(),
        "subjectId": issued.subject,
    })
}

/// Writes one issue in the issuing `tx`: a repeat of the (app, subject) window, which keeps this
/// issue for the closed event, or a new window and its first event through `staged`.
///
/// # Errors
///
/// A closed lane or a storage failure: the caller rolls the issue back.
pub async fn observe_issued(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    issued: &Issued,
    window: Duration,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let key = window_key(
        tenant,
        TOKEN_ISSUED,
        &[issued.app_id.as_bytes(), issued.subject.as_bytes()],
    );
    let target = app_target(issued.app_id, Some(issued.name.clone()));
    let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let Some(ends) = open(
        tx,
        TOKEN_ISSUED,
        key,
        Some(issued.subject),
        &target,
        ids,
        window,
        issued_details(issued),
    )
    .await?
    else {
        return Ok(());
    };
    let event = issued_event(issued, Coalescing::first(ids.0, ends, false), None)
        .id(ids.1)
        .observations(1)
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// One user-token issue of `client` (`authorization_code` or `refresh_token`), for
/// [`commit_user_issue`].
#[derive(Clone, Copy, Debug)]
pub struct UserIssue<'a> {
    /// The grant.
    pub grant_id: Uuid,
    /// The access token's `jti`.
    pub jti: Uuid,
    /// The grant type.
    pub grant_type: &'static str,
    /// The token's scope.
    pub scope: &'a [String],
    /// The access token's `exp`.
    pub exp: jiff::Timestamp,
    /// The person.
    pub subject: Uuid,
}

/// Commits the issuing `tx` of a user token: for a connected app with
/// `connected-app.token-issued` (C22, coalesced per (app, person)) in the same transaction; for a
/// platform client `tx` alone.
///
/// # Errors
///
/// A closed lane or a storage failure: nothing is committed.
pub async fn commit_user_issue(
    queue: &AuditQueue,
    tx: TenantTx<'_>,
    client: &crate::clients::Client,
    issue: &UserIssue<'_>,
    window: Duration,
) -> Result<(), CommitError> {
    commit_user_issue_with(queue, tx, client, issue, window, Staged::new()).await
}

/// [`commit_user_issue`] of a transaction that staged audit entries of its own (a link-code's
/// redemption, kn-dev spec p5/11): one commit for all of them.
///
/// # Errors
///
/// As [`commit_user_issue`].
pub async fn commit_user_issue_with(
    queue: &AuditQueue,
    mut tx: TenantTx<'_>,
    client: &crate::clients::Client,
    issue: &UserIssue<'_>,
    window: Duration,
    staged: Staged,
) -> Result<(), CommitError> {
    let staged = stage_user_issue(queue, &mut tx, client, issue, window, staged).await?;
    staged.commit(queue, tx).await.map_err(CommitError::Outbox)
}

/// [`commit_user_issue_with`]'s staging without the commit, for a transaction that commits
/// through [`crate::store::revoke::Revocations::commit_audited`] (a switch revokes tokens in the
/// same transaction, kn-dev spec p9/02 R21).
///
/// # Errors
///
/// As [`commit_user_issue`].
pub async fn stage_user_issue(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    client: &crate::clients::Client,
    issue: &UserIssue<'_>,
    window: Duration,
    mut staged: Staged,
) -> Result<Staged, CommitError> {
    let Some(app) = &client.app else {
        return Ok(staged);
    };
    let issued = Issued {
        app_id: app.app_id,
        client_id: client.client_id.clone(),
        name: app.name.clone(),
        grant_id: issue.grant_id,
        jti: issue.jti,
        grant_type: issue.grant_type,
        scope: issue.scope.to_vec(),
        exp: issue.exp,
        subject: issue.subject,
    };
    observe_issued(queue, tx, &mut staged, &issued, window)
        .await
        .map_err(CommitError::Audit)?;
    Ok(staged)
}

/// Why [`commit_user_issue`] committed nothing.
#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    /// The commit.
    #[error("commit: {0}")]
    Db(kn_db::DbError),
    /// The audit entry.
    #[error("audit: {0}")]
    Audit(kn_audit::AuditError),
    /// The audit queue's commit.
    #[error("audit commit: {0}")]
    Outbox(kn_outbox::OutboxError),
}

/// One refusal for a `client_id` that is one of the tenant's apps (C22).
#[derive(Clone, Debug)]
pub struct Refused {
    /// The app.
    pub app_id: Uuid,
    /// Its `client_id`.
    pub client_id: String,
    /// Its name, for the target.
    pub name: String,
    /// The OAuth error.
    pub error: &'static str,
    /// Why.
    pub reason: &'static str,
}

fn refused_event(refused: &Refused, coalescing: Coalescing, repeats: Option<u64>) -> AuditEventBuilder {
    AuditEvent::builder(TOKEN_REFUSED)
        .actor(Actor::anonymous())
        .target(Some(app_target(refused.app_id, Some(refused.name.clone()))))
        .details(&ConnectedAppTokenRefused {
            app_id: refused.app_id,
            client_id: refused.client_id.clone(),
            error: refused.error.to_owned(),
            reason: refused.reason.to_owned(),
            coalescing: Some(coalescing),
            repeats,
        })
}

/// Writes one refusal in `tx`, coalesced per (app, reason).
///
/// # Errors
///
/// A closed lane or a storage failure.
pub async fn observe_refused(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    refused: &Refused,
    window: Duration,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let key = window_key(
        tenant,
        TOKEN_REFUSED,
        &[refused.app_id.as_bytes(), refused.reason.as_bytes()],
    );
    let target = app_target(refused.app_id, Some(refused.name.clone()));
    let details = serde_json::json!({
        "appId": refused.app_id,
        "clientId": refused.client_id,
        "name": refused.name,
        "error": refused.error,
        "reason": refused.reason,
    });
    let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let Some(ends) = open(tx, TOKEN_REFUSED, key, None, &target, ids, window, details).await? else {
        return Ok(());
    };
    let event = refused_event(refused, Coalescing::first(ids.0, ends, false), None)
        .id(ids.1)
        .observations(1)
        .build()?;
    staged.enqueue(queue, tx, event).await
}

fn grants_revoked_event(app: Uuid, name: Option<String>, reason: &str, count: u64) -> AuditEventBuilder {
    AuditEvent::builder(GRANTS_REVOKED)
        .actor(Actor::system())
        .target(Some(app_target(app, name)))
        .details(&ConnectedAppGrantsRevoked {
            app_id: app,
            reason: reason.to_owned(),
            count,
        })
}

/// One `connected-app.grants-revoked` (C10): `count` grants of `app` ended for `reason`.
///
/// # Errors
///
/// A closed lane or a storage failure.
pub async fn grants_revoked(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    app: Uuid,
    name: Option<String>,
    reason: &str,
    count: u64,
) -> kn_audit::Result<()> {
    if count == 0 {
        return Ok(());
    }
    let event = grants_revoked_event(app, name, reason, count).build()?;
    staged.enqueue(queue, tx, event).await
}

/// C12's cap eviction: the first of a window is written at once (count 1), later ones only count
/// in the window's row, and the closer writes one event with their count.
///
/// # Errors
///
/// A closed lane or a storage failure: the caller rolls the issue back.
pub async fn observe_grant_limit(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    app: Uuid,
    name: &str,
    window: Duration,
) -> kn_audit::Result<()> {
    let reason = crate::store::revoke::Reason::GrantLimit.as_str();
    let tenant = tx.tenant().as_uuid();
    let key = window_key(tenant, GRANTS_REVOKED, &[app.as_bytes(), reason.as_bytes()]);
    let target = app_target(app, Some(name.to_owned()));
    let details = serde_json::json!({ "appId": app, "name": name, "reason": reason });
    let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    if open(tx, GRANTS_REVOKED, key, None, &target, ids, window, details)
        .await?
        .is_none()
    {
        return Ok(());
    }
    let event = grants_revoked_event(app, Some(name.to_owned()), reason, 1)
        .id(ids.1)
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// The closed event of a connected-app window, `None` when there is nothing more to say (a
/// grant-limit window with no eviction after its first). The builder carries its observations;
/// the closer sets the id and the time.
///
/// # Errors
///
/// A window row this module did not write.
pub fn closed(
    row: &sqlx::postgres::PgRow,
    event_type: &str,
    coalescing: Coalescing,
    repeats: u64,
) -> kn_audit::Result<Option<AuditEventBuilder>> {
    let details: Option<serde_json::Value> = row.try_get("details")?;
    let details = details.ok_or_else(|| invalid("a connected-app window's details"))?;
    let text = |name: &str| {
        details
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| invalid("a connected-app window's details"))
    };
    let id = |name: &str| text(name).and_then(|v| Uuid::parse_str(&v).map_err(|_| invalid("a window's id")));
    let static_of = |value: String, allowed: &[&'static str]| {
        allowed
            .iter()
            .find(|a| **a == value)
            .copied()
            .ok_or_else(|| invalid("a window's code"))
    };
    match event_type {
        TOKEN_ISSUED => {
            let scope = details
                .get("scope")
                .and_then(serde_json::Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            let issued = Issued {
                app_id: id("appId")?,
                client_id: text("clientId")?,
                name: text("name")?,
                grant_id: id("grantId")?,
                jti: id("jti")?,
                grant_type: static_of(
                    text("grantType")?,
                    &["client_credentials", "authorization_code", "refresh_token"],
                )?,
                scope,
                exp: text("exp")?.parse().map_err(|_| invalid("a window's exp"))?,
                subject: id("subjectId")?,
            };
            Ok(Some(
                issued_event(&issued, coalescing, Some(repeats)).observations(repeats + 1),
            ))
        }
        TOKEN_REFUSED => {
            let refused = Refused {
                app_id: id("appId")?,
                client_id: text("clientId")?,
                name: text("name")?,
                error: static_of(text("error")?, &REFUSAL_ERRORS)?,
                reason: static_of(text("reason")?, &REFUSAL_REASONS)?,
            };
            Ok(Some(
                refused_event(&refused, coalescing, Some(repeats)).observations(repeats + 1),
            ))
        }
        GRANTS_REVOKED => {
            if repeats == 0 {
                return Ok(None);
            }
            Ok(Some(
                grants_revoked_event(id("appId")?, Some(text("name")?), &text("reason")?, repeats)
                    .observations(repeats),
            ))
        }
        _ => Err(invalid("a window's event type")),
    }
}

/// The OAuth errors of `token-refused` (the catalog's enum).
pub const REFUSAL_ERRORS: [&str; 5] = [
    "invalid_client",
    "invalid_grant",
    "unauthorized_client",
    "invalid_scope",
    "invalid_request",
];

/// The reasons a token request of an app is refused.
pub const REFUSAL_REASONS: [&str; 9] = [
    "unknown_client",
    "secret_mismatch",
    "secret_expired",
    "public_client",
    "grant_type",
    "scope",
    "principal_inactive",
    "principal_unknown",
    "auth_method",
];

fn secret_details(row: &SecretRow) -> (Uuid, String, Uuid, String, String) {
    (
        row.app_id,
        row.client_id.clone(),
        row.id,
        row.hint.clone().unwrap_or_default(),
        row.expires_at.map(|t| t.to_string()).unwrap_or_default(),
    )
}

/// `connected-app.secret-created`: `actor` made the secret `row` of the app named `name`.
///
/// # Errors
///
/// A closed lane or a storage failure: the mint rolls back.
pub async fn secret_created(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    actor: Uuid,
    row: &SecretRow,
    name: Option<String>,
) -> kn_audit::Result<()> {
    let (app_id, client_id, secret_id, hint, expires_at) = secret_details(row);
    let event = AuditEvent::builder(SECRET_CREATED)
        .actor(Actor::user(actor))
        .target(Some(app_target(app_id, name)))
        .details(&ConnectedAppSecretCreated {
            app_id,
            client_id,
            secret_id,
            hint,
            expires_at,
        })
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// `connected-app.secret-deleted`: by `actor`, or by the reconcile (`None`, the system).
///
/// # Errors
///
/// A closed lane or a storage failure.
pub async fn secret_deleted(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    actor: Option<Uuid>,
    row: &SecretRow,
    name: Option<String>,
) -> kn_audit::Result<()> {
    let (app_id, client_id, secret_id, hint, expires_at) = secret_details(row);
    let event = AuditEvent::builder(SECRET_DELETED)
        .actor(actor.map_or_else(Actor::system, Actor::user))
        .target(Some(app_target(app_id, name)))
        .details(&ConnectedAppSecretDeleted {
            app_id,
            client_id,
            secret_id,
            hint,
            expires_at,
        })
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// `connected-app.grant-revoked` (C21): `actor` revoked the grant of `user`.
///
/// # Errors
///
/// A closed lane or a storage failure: the revoke rolls back.
pub async fn grant_revoked(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    actor: Uuid,
    app: Uuid,
    grant: Uuid,
    user: Uuid,
) -> kn_audit::Result<()> {
    let event = AuditEvent::builder(GRANT_REVOKED)
        .actor(Actor::user(actor))
        .user(Some(user))
        .target(Some(Target::new("grant", grant.to_string(), None)))
        .details(&ConnectedAppGrantRevoked {
            app_id: app,
            grant_id: grant,
            user_id: user,
            reason: crate::store::revoke::Reason::AdminRevoke.as_str().to_owned(),
        })
        .build()?;
    staged.enqueue(queue, tx, event).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn issued() -> Issued {
        Issued {
            app_id: Uuid::now_v7(),
            client_id: crate::connected_apps::registry::tests::CLIENT.into(),
            name: "acme-sync".into(),
            grant_id: Uuid::now_v7(),
            jti: Uuid::now_v7(),
            grant_type: "client_credentials",
            scope: vec!["api".into()],
            exp: jiff::Timestamp::now(),
            subject: Uuid::now_v7(),
        }
    }

    /// C22: the events pass the catalog's checks (producer kn-identity) and hold no secret.
    #[test]
    fn no_secret_in_any_entry() {
        let one = issued();
        let first = issued_event(
            &one,
            Coalescing::first(Uuid::now_v7(), "2026-11-17T13:00:00Z".into(), false),
            None,
        )
        .observations(1)
        .build()
        .unwrap();
        let refused = refused_event(
            &Refused {
                app_id: one.app_id,
                client_id: one.client_id.clone(),
                name: one.name.clone(),
                error: "invalid_client",
                reason: "secret_mismatch",
            },
            Coalescing::first(Uuid::now_v7(), "2026-11-17T13:00:00Z".into(), false),
            None,
        )
        .observations(1)
        .build()
        .unwrap();
        let revoked = grants_revoked_event(one.app_id, Some(one.name.clone()), "grant-limit", 3)
            .build()
            .unwrap();
        for event in [first, refused, revoked] {
            let text = serde_json::to_string(event.payload()).unwrap();
            assert!(!text.contains("kcs_"), "{text}");
            assert!(text.contains(&one.app_id.to_string()), "the target is the app: {text}");
        }
    }

    #[test]
    fn window_types() {
        for t in [TOKEN_ISSUED, TOKEN_REFUSED, GRANTS_REVOKED] {
            assert!(is_window_type(t));
        }
        for t in [SECRET_CREATED, SECRET_DELETED, GRANT_REVOKED, "service-token.issued"] {
            assert!(!is_window_type(t));
        }
    }

    #[test]
    fn window_keys_split_by_app_subject_and_reason() {
        let tenant = Uuid::now_v7();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        assert_ne!(
            window_key(tenant, TOKEN_ISSUED, &[a.as_bytes(), b.as_bytes()]),
            window_key(tenant, TOKEN_ISSUED, &[b.as_bytes(), a.as_bytes()])
        );
        assert_ne!(
            window_key(tenant, TOKEN_REFUSED, &[a.as_bytes(), b"x"]),
            window_key(tenant, TOKEN_REFUSED, &[a.as_bytes(), b"y"])
        );
    }
}
