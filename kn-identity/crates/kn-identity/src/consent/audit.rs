//! The `consent.*` audit entries (kn-dev spec p5/09 C13), in the decision's own transaction
//! through kn-identity's audit queue. The target is the app (`oauth-client`), `user` the user,
//! the actor the user. None holds a token, a code or the request id.
//!
//! - `consent.granted`: an approval that adds a scope is written at once; one that adds nothing
//!   is coalesced per (app, user) over `identity.connected-apps.audit-window-seconds`, with
//!   `repeats`, so a `prompt=consent` loop cannot flood the log.
//! - `consent.denied`: coalesced per (app, user) the same way.
//! - `consent.withdrawn`: one per withdrawal (containment lane), with the grants it revoked.

use std::time::Duration;

use kn_audit::details::{Coalescing, ConsentDenied, ConsentGranted, ConsentWithdrawn};
use kn_audit::{Actor, AuditEvent, AuditEventBuilder, AuditQueue};
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use crate::audit::Staged;
use crate::connected_apps::audit::{app_target, open, window_key};
use crate::web::TenantCtx;

/// `consent.granted`.
pub const GRANTED: &str = "consent.granted";
/// `consent.denied`.
pub const DENIED: &str = "consent.denied";
/// `consent.withdrawn`.
pub const WITHDRAWN: &str = "consent.withdrawn";

/// Whether the closer hands a window of `event_type` to [`closed`].
pub fn is_window_type(event_type: &str) -> bool {
    matches!(event_type, GRANTED | DENIED)
}

/// One approval.
#[derive(Clone, Debug)]
pub struct Granted {
    /// The app.
    pub app_id: Uuid,
    /// Its name, for the target.
    pub name: String,
    /// Its `client_id`.
    pub client_id: String,
    /// The user.
    pub user: Uuid,
    /// The stored scopes after the approval.
    pub scope: Vec<String>,
    /// The scopes it added.
    pub added: Vec<String>,
    /// `prompt=consent` asked.
    pub prompted: bool,
}

/// One denial.
#[derive(Clone, Debug)]
pub struct Denied {
    /// The app.
    pub app_id: Uuid,
    /// Its name, for the target.
    pub name: String,
    /// Its `client_id`.
    pub client_id: String,
    /// The user.
    pub user: Uuid,
    /// The requested scopes.
    pub scope: Vec<String>,
}

fn client_of(ctx: &TenantCtx) -> Option<kn_audit::Client> {
    Some(kn_audit::Client::new(ctx.assertion.client_ip, None))
}

fn granted_event(g: &Granted, coalescing: Option<Coalescing>, repeats: Option<u64>) -> AuditEventBuilder {
    AuditEvent::builder(GRANTED)
        .actor(Actor::user(g.user))
        .user(Some(g.user))
        .target(Some(app_target(g.app_id, Some(g.name.clone()))))
        .details(&ConsentGranted {
            app_id: g.app_id,
            client_id: g.client_id.clone(),
            scope: g.scope.clone(),
            added: g.added.clone(),
            prompted: g.prompted,
            coalescing,
            repeats,
        })
}

fn denied_event(d: &Denied, coalescing: Option<Coalescing>, repeats: Option<u64>) -> AuditEventBuilder {
    AuditEvent::builder(DENIED)
        .actor(Actor::user(d.user))
        .user(Some(d.user))
        .target(Some(app_target(d.app_id, Some(d.name.clone()))))
        .details(&ConsentDenied {
            app_id: d.app_id,
            client_id: d.client_id.clone(),
            scope: d.scope.clone(),
            coalescing,
            repeats,
        })
}

/// Writes one approval in `tx`: at once when it added a scope, else as a repeat of the (app,
/// user) window or its first event.
///
/// # Errors
///
/// A closed lane or a storage failure: the caller rolls the approval back.
pub async fn observe_granted(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    ctx: &TenantCtx,
    granted: &Granted,
    window: Duration,
) -> kn_audit::Result<()> {
    if !granted.added.is_empty() {
        let event = granted_event(granted, None, None).client(client_of(ctx)).build()?;
        return staged.enqueue(queue, tx, event).await;
    }
    let tenant = tx.tenant().as_uuid();
    let key = window_key(tenant, GRANTED, &[granted.app_id.as_bytes(), granted.user.as_bytes()]);
    let target = app_target(granted.app_id, Some(granted.name.clone()));
    let details = serde_json::json!({
        "appId": granted.app_id,
        "name": granted.name,
        "clientId": granted.client_id,
        "userId": granted.user,
        "scope": granted.scope,
        "prompted": granted.prompted,
    });
    let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let Some(ends) = open(tx, GRANTED, key, Some(granted.user), &target, ids, window, details).await? else {
        return Ok(());
    };
    let event = granted_event(granted, Some(Coalescing::first(ids.0, ends, false)), None)
        .id(ids.1)
        .observations(1)
        .client(client_of(ctx))
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// Writes one denial in `tx`, coalesced per (app, user).
///
/// # Errors
///
/// A closed lane or a storage failure.
pub async fn observe_denied(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    ctx: &TenantCtx,
    denied: &Denied,
    window: Duration,
) -> kn_audit::Result<()> {
    let tenant = tx.tenant().as_uuid();
    let key = window_key(tenant, DENIED, &[denied.app_id.as_bytes(), denied.user.as_bytes()]);
    let target = app_target(denied.app_id, Some(denied.name.clone()));
    let details = serde_json::json!({
        "appId": denied.app_id,
        "name": denied.name,
        "clientId": denied.client_id,
        "userId": denied.user,
        "scope": denied.scope,
    });
    let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let Some(ends) = open(tx, DENIED, key, Some(denied.user), &target, ids, window, details).await? else {
        return Ok(());
    };
    let event = denied_event(denied, Some(Coalescing::first(ids.0, ends, false)), None)
        .id(ids.1)
        .observations(1)
        .client(client_of(ctx))
        .build()?;
    staged.enqueue(queue, tx, event).await
}

/// `consent.withdrawn`: `user` withdrew `scope` for the app, ending `grants` grants.
///
/// # Errors
///
/// A closed lane or a storage failure.
#[allow(clippy::too_many_arguments, reason = "the entry's fields")]
pub async fn withdrawn(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    staged: &mut Staged,
    ctx: &TenantCtx,
    app: (Uuid, Option<String>),
    client_id: &str,
    user: Uuid,
    scope: &[String],
    grants: u64,
) -> kn_audit::Result<()> {
    let event = AuditEvent::builder(WITHDRAWN)
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(app_target(app.0, app.1)))
        .client(client_of(ctx))
        .details(&ConsentWithdrawn {
            app_id: app.0,
            client_id: client_id.to_owned(),
            scope: scope.to_vec(),
            grants_revoked: grants,
        })
        .build()?;
    staged.enqueue(queue, tx, event).await
}

fn invalid(what: &'static str) -> kn_audit::AuditError {
    kn_audit::AuditError::Invalid(what)
}

/// The closed event of a consent window (the builder carries its observations; the closer sets
/// the id and the time).
///
/// # Errors
///
/// A window row this module did not write.
pub fn closed(
    row: &sqlx::postgres::PgRow,
    event_type: &str,
    coalescing: Coalescing,
    repeats: u64,
) -> kn_audit::Result<AuditEventBuilder> {
    let details: Option<serde_json::Value> = row.try_get("details")?;
    let details = details.ok_or_else(|| invalid("a consent window's details"))?;
    let text = |name: &str| {
        details
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| invalid("a consent window's details"))
    };
    let id = |name: &str| text(name).and_then(|v| Uuid::parse_str(&v).map_err(|_| invalid("a window's id")));
    let scope: Vec<String> = details
        .get("scope")
        .and_then(serde_json::Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let builder = match event_type {
        GRANTED => granted_event(
            &Granted {
                app_id: id("appId")?,
                name: text("name")?,
                client_id: text("clientId")?,
                user: id("userId")?,
                scope,
                added: Vec::new(),
                prompted: details
                    .get("prompted")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            },
            Some(coalescing),
            Some(repeats),
        ),
        DENIED => denied_event(
            &Denied {
                app_id: id("appId")?,
                name: text("name")?,
                client_id: text("clientId")?,
                user: id("userId")?,
                scope,
            },
            Some(coalescing),
            Some(repeats),
        ),
        _ => return Err(invalid("a window's event type")),
    };
    Ok(builder.observations(repeats + 1))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn granted(added: &[&str]) -> Granted {
        Granted {
            app_id: Uuid::now_v7(),
            name: "acme".into(),
            client_id: "kca_0123456789abcdefghjkmnpqrs".into(),
            user: Uuid::now_v7(),
            scope: vec!["openid".into(), "api".into()],
            added: added.iter().map(|s| (*s).to_owned()).collect(),
            prompted: false,
        }
    }

    /// C13: no entry holds a token, a code or a request id: only the app, the scopes and the
    /// counts.
    #[test]
    fn no_secret_in_any_entry() {
        let g = granted(&["api"]);
        let d = Denied {
            app_id: g.app_id,
            name: g.name.clone(),
            client_id: g.client_id.clone(),
            user: g.user,
            scope: g.scope.clone(),
        };
        for event in [
            granted_event(&g, None, None).build().unwrap(),
            denied_event(&d, None, None).build().unwrap(),
        ] {
            let details: serde_json::Value = serde_json::from_str(event.payload().details.get()).unwrap();
            let details = details.as_object().unwrap();
            for key in details.keys() {
                assert!(
                    [
                        "appId",
                        "clientId",
                        "scope",
                        "added",
                        "prompted",
                        "coalescing",
                        "repeats",
                        "grantsRevoked"
                    ]
                    .contains(&key.as_str()),
                    "{key}"
                );
            }
        }
    }

    /// C13: denials and approvals that add nothing are the window types; withdrawals are not.
    #[test]
    fn denials_and_empty_approvals_coalesce_per_app_and_user() {
        assert!(is_window_type(GRANTED));
        assert!(is_window_type(DENIED));
        assert!(!is_window_type(WITHDRAWN));
        let tenant = Uuid::now_v7();
        let (app, user, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let key = |event: &str, u: Uuid| window_key(tenant, event, &[app.as_bytes(), u.as_bytes()]);
        assert_eq!(key(DENIED, user), key(DENIED, user));
        assert_ne!(key(DENIED, user), key(DENIED, other));
        assert_ne!(key(DENIED, user), key(GRANTED, user));
    }
}
