//! The `consent.*` audit entries (kn-dev spec p5/09 C13), in the decision's own transaction
//! through kn-identity's audit queue. The target is the app (`oauth-client`), `user` the user,
//! the actor the user. None holds a token, a code or the request id.
//!
//! - `consent.granted`: an approval that adds a scope or a resource is written at once; one that adds nothing
//!   is coalesced per (app, user) over `identity.connected-apps.audit-window-seconds`, with
//!   `repeats`, so a `prompt=consent` loop cannot flood the log.
//! - `consent.denied`: coalesced per (app, user) the same way.
//! - `consent.withdrawn`: one per withdrawal (containment lane), with the grants it revoked.

use std::time::Duration;

use kn_audit::details::Coalescing;
use kn_audit::{Actor, AuditEvent, AuditEventBuilder, AuditQueue, Target};
use kn_db::TenantTx;
use serde::Serialize;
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

/// Who a consent entry is about (kn-dev spec p8/07 C15): a connected app, or a URL client, whose
/// `appId` is null and which carries its `clientName` and `clientHost`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    /// A connected app.
    App(Uuid),
    /// A URL client: its ASCII host.
    Url {
        /// The `client_id`'s host.
        host: String,
    },
}

impl Subject {
    fn app_id(&self) -> Option<Uuid> {
        match self {
            Self::App(id) => Some(*id),
            Self::Url { .. } => None,
        }
    }

    fn host(&self) -> Option<&str> {
        match self {
            Self::App(_) => None,
            Self::Url { host } => Some(host),
        }
    }

    /// The entry's target: the app by id, or the URL client by host (an id never holds a path).
    fn target(&self, name: &str) -> Target {
        match self {
            Self::App(id) => app_target(*id, Some(name.to_owned())),
            Self::Url { host } => Target::new("oauth-client", host.clone(), Some(name.to_owned())),
        }
    }

    /// The window key part that stands for the client: the app id, or the `client_id`.
    fn key_part<'a>(&'a self, client_id: &'a str) -> &'a [u8] {
        match self {
            Self::App(id) => id.as_bytes(),
            Self::Url { .. } => client_id.as_bytes(),
        }
    }
}

/// The details of `consent.granted` and `consent.denied` (kn-protocol event-types; kn-dev spec
/// p8/07 C15 makes `appId` nullable and adds `resource`, `clientName`, `clientHost`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Details<'a> {
    app_id: Option<Uuid>,
    client_id: &'a str,
    scope: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    added: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_host: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    grants_revoked: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coalescing: Option<Coalescing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeats: Option<u64>,
}

/// One approval.
#[derive(Clone, Debug)]
pub struct Granted {
    /// The app or the URL client.
    pub subject: Subject,
    /// Its name, for the target (a URL client's `client_name`).
    pub name: String,
    /// Its `client_id`.
    pub client_id: String,
    /// The user.
    pub user: Uuid,
    /// The stored scopes after the approval.
    pub scope: Vec<String>,
    /// The scopes it added; never a resource (kn-dev spec p8/07 C15).
    pub added: Vec<String>,
    /// `prompt=consent` asked.
    pub prompted: bool,
    /// The resource approved (kn-dev spec p8/07 C15).
    pub resource: Option<String>,
    /// Whether the approval added [`Self::resource`] to the stored consent: the entry is then
    /// individual, which is how a reader tells it from a repeat.
    pub resource_added: bool,
}

impl Granted {
    /// Whether the approval added a scope or a resource, so it is never coalesced.
    fn adds(&self) -> bool {
        !self.added.is_empty() || self.resource_added
    }
}

/// One denial.
#[derive(Clone, Debug)]
pub struct Denied {
    /// The app or the URL client.
    pub subject: Subject,
    /// Its name, for the target.
    pub name: String,
    /// Its `client_id`.
    pub client_id: String,
    /// The user.
    pub user: Uuid,
    /// The requested scopes.
    pub scope: Vec<String>,
    /// The resource requested (kn-dev spec p8/07 C15).
    pub resource: Option<String>,
}

fn client_of(ctx: &TenantCtx) -> Option<kn_audit::Client> {
    Some(kn_audit::Client::new(ctx.assertion.client_ip, None))
}

fn url_name<'a>(subject: &Subject, name: &'a str) -> Option<&'a str> {
    subject.host().map(|_| name)
}

fn granted_event(g: &Granted, coalescing: Option<Coalescing>, repeats: Option<u64>) -> AuditEventBuilder {
    AuditEvent::builder(GRANTED)
        .actor(Actor::user(g.user))
        .user(Some(g.user))
        .target(Some(g.subject.target(&g.name)))
        .details(&Details {
            app_id: g.subject.app_id(),
            client_id: &g.client_id,
            scope: &g.scope,
            added: Some(&g.added),
            prompted: Some(g.prompted),
            resource: g.resource.as_deref(),
            client_name: url_name(&g.subject, &g.name),
            client_host: g.subject.host(),
            grants_revoked: None,
            coalescing,
            repeats,
        })
}

fn denied_event(d: &Denied, coalescing: Option<Coalescing>, repeats: Option<u64>) -> AuditEventBuilder {
    AuditEvent::builder(DENIED)
        .actor(Actor::user(d.user))
        .user(Some(d.user))
        .target(Some(d.subject.target(&d.name)))
        .details(&Details {
            app_id: d.subject.app_id(),
            client_id: &d.client_id,
            scope: &d.scope,
            added: None,
            prompted: None,
            resource: d.resource.as_deref(),
            client_name: url_name(&d.subject, &d.name),
            client_host: d.subject.host(),
            grants_revoked: None,
            coalescing,
            repeats,
        })
}

/// The window details of an entry: what [`closed`] rebuilds it from.
fn window_details(
    subject: &Subject,
    name: &str,
    client_id: &str,
    user: Uuid,
    scope: &[String],
    resource: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "appId": subject.app_id(),
        "clientHost": subject.host(),
        "name": name,
        "clientId": client_id,
        "userId": user,
        "scope": scope,
        "resource": resource,
    })
}

/// The coalescing key of `event_type` for (client, user): the app id, or a URL client's
/// `client_id` in its place (kn-dev spec p8/07 C15).
pub fn subject_window_key(tenant: Uuid, event_type: &str, subject: &Subject, client_id: &str, user: Uuid) -> Vec<u8> {
    window_key(tenant, event_type, &[subject.key_part(client_id), user.as_bytes()])
}

/// Writes one approval in `tx`: at once when it added a scope or a resource, else as a repeat of
/// the (app, user) window or its first event.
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
    if granted.adds() {
        let event = granted_event(granted, None, None).client(client_of(ctx)).build()?;
        return staged.enqueue(queue, tx, event).await;
    }
    let tenant = tx.tenant().as_uuid();
    let key = subject_window_key(tenant, GRANTED, &granted.subject, &granted.client_id, granted.user);
    let target = granted.subject.target(&granted.name);
    let mut details = window_details(
        &granted.subject,
        &granted.name,
        &granted.client_id,
        granted.user,
        &granted.scope,
        granted.resource.as_deref(),
    );
    details["prompted"] = serde_json::Value::Bool(granted.prompted);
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
    let key = subject_window_key(tenant, DENIED, &denied.subject, &denied.client_id, denied.user);
    let target = denied.subject.target(&denied.name);
    let details = window_details(
        &denied.subject,
        &denied.name,
        &denied.client_id,
        denied.user,
        &denied.scope,
        denied.resource.as_deref(),
    );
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
    app: (Subject, String),
    client_id: &str,
    user: Uuid,
    scope: &[String],
    resources: &[String],
    grants: u64,
) -> kn_audit::Result<()> {
    let (subject, name) = app;
    let event = AuditEvent::builder(WITHDRAWN)
        .actor(Actor::user(user))
        .user(Some(user))
        .target(Some(subject.target(&name)))
        .client(client_of(ctx))
        .details(&Details {
            app_id: subject.app_id(),
            client_id,
            scope,
            added: None,
            prompted: None,
            resource: resources.first().map(String::as_str),
            client_name: url_name(&subject, &name),
            client_host: subject.host(),
            grants_revoked: Some(grants),
            coalescing: None,
            repeats: None,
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
    let subject = match details.get("appId").and_then(serde_json::Value::as_str) {
        Some(_) => Subject::App(id("appId")?),
        None => Subject::Url {
            host: text("clientHost")?,
        },
    };
    let resource = details
        .get("resource")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let builder = match event_type {
        GRANTED => granted_event(
            &Granted {
                subject,
                name: text("name")?,
                client_id: text("clientId")?,
                user: id("userId")?,
                scope,
                added: Vec::new(),
                prompted: details
                    .get("prompted")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                resource,
                resource_added: false,
            },
            Some(coalescing),
            Some(repeats),
        ),
        DENIED => denied_event(
            &Denied {
                subject,
                name: text("name")?,
                client_id: text("clientId")?,
                user: id("userId")?,
                scope,
                resource,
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
            subject: Subject::App(Uuid::now_v7()),
            name: "acme".into(),
            client_id: "kca_0123456789abcdefghjkmnpqrs".into(),
            user: Uuid::now_v7(),
            scope: vec!["openid".into(), "api".into()],
            added: added.iter().map(|s| (*s).to_owned()).collect(),
            prompted: false,
            resource: None,
            resource_added: false,
        }
    }

    /// The details of `event`, checked as core's audit writer checks them: against the catalog's
    /// `detailsSchema`, values included.
    fn stored_details(event_type: &str, event: AuditEventBuilder) -> serde_json::Value {
        let schemas = kn_core::audit::DetailsSchemas::load().unwrap();
        let event = event.build().unwrap();
        let details = serde_json::from_str(event.payload().details.get()).unwrap();
        assert!(schemas.accepts(event_type, &details), "{event_type} {details}");
        details
    }

    /// Kn-dev spec p8/07 C15: the audit writer stores a resource approval. The resource is in
    /// `resource`, never in `added`, and an approval that adds only a resource is an addition.
    /// Every other consent decision fits its entry too.
    #[test]
    fn a_resource_approval_fits_the_catalog_schema() {
        let (repeat, denied) = url_entries();
        let first = Granted {
            resource_added: true,
            ..repeat.clone()
        };
        assert!(first.adds(), "a resource alone is an addition: never coalesced");
        assert!(!repeat.adds(), "an approval that adds nothing is coalesced");
        let details = stored_details(GRANTED, granted_event(&first, None, None));
        assert_eq!(details["added"], serde_json::json!([]));
        assert_eq!(details["resource"], RESOURCE);

        let window = || {
            Some(Coalescing::first(
                Uuid::now_v7(),
                "2026-12-27T00:00:00Z".to_owned(),
                false,
            ))
        };
        stored_details(GRANTED, granted_event(&repeat, window(), None));
        stored_details(DENIED, denied_event(&denied, window(), None));

        let scopes = granted(&["api"]);
        assert!(scopes.adds());
        stored_details(GRANTED, granted_event(&scopes, None, None));
    }

    /// C13: no entry holds a token, a code or a request id: only the app, the scopes and the
    /// counts.
    #[test]
    fn no_secret_in_any_entry() {
        let g = granted(&["api"]);
        let d = Denied {
            subject: g.subject.clone(),
            name: g.name.clone(),
            client_id: g.client_id.clone(),
            user: g.user,
            scope: g.scope.clone(),
            resource: None,
        };
        let (u, ud) = url_entries();
        for event in [
            granted_event(&g, None, None).build().unwrap(),
            denied_event(&d, None, None).build().unwrap(),
            granted_event(&u, None, None).build().unwrap(),
            denied_event(&ud, None, None).build().unwrap(),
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
                        "grantsRevoked",
                        "resource",
                        "clientName",
                        "clientHost"
                    ]
                    .contains(&key.as_str()),
                    "{key}"
                );
            }
        }
    }

    const URL_ID: &str = "https://agent.example.test/client.json";
    const RESOURCE: &str = "https://kelta.example.test/acme/modules/kn-mcp";

    fn url_entries() -> (Granted, Denied) {
        let subject = Subject::Url {
            host: "agent.example.test".into(),
        };
        let user = Uuid::now_v7();
        (
            Granted {
                subject: subject.clone(),
                name: "Acme Agent".into(),
                client_id: URL_ID.into(),
                user,
                scope: Vec::new(),
                added: Vec::new(),
                prompted: false,
                resource: Some(RESOURCE.into()),
                resource_added: false,
            },
            Denied {
                subject,
                name: "Acme Agent".into(),
                client_id: URL_ID.into(),
                user,
                scope: Vec::new(),
                resource: Some(RESOURCE.into()),
            },
        )
    }

    /// Kn-dev spec p8/07 C15: a URL client's entries carry `appId` null, `clientName`,
    /// `clientHost` and `resource`; the target is the host, never the path.
    #[test]
    fn url_client_details() {
        let (g, d) = url_entries();
        for event in [
            granted_event(&g, None, None).build().unwrap(),
            denied_event(&d, None, None).build().unwrap(),
        ] {
            let details: serde_json::Value = serde_json::from_str(event.payload().details.get()).unwrap();
            assert_eq!(details["appId"], serde_json::Value::Null);
            assert_eq!(details["clientId"], URL_ID);
            assert_eq!(details["clientName"], "Acme Agent");
            assert_eq!(details["clientHost"], "agent.example.test");
            assert_eq!(details["resource"], RESOURCE);
            let target = serde_json::to_value(&event.payload().target).unwrap();
            assert_eq!(target["id"], "agent.example.test");
            assert!(!target.to_string().contains("client.json"));
        }
        let app = granted(&[]);
        let details: serde_json::Value =
            serde_json::from_str(granted_event(&app, None, None).build().unwrap().payload().details.get()).unwrap();
        assert!(details["appId"].is_string());
        assert!(details.get("clientName").is_none() && details.get("resource").is_none());
    }

    /// Kn-dev spec p8/07 C15: a URL client's window is keyed by its `client_id` in place of the
    /// app id.
    #[test]
    fn url_client_window_key() {
        let tenant = Uuid::now_v7();
        let (g, _) = url_entries();
        let other = Subject::Url {
            host: "agent.example.test".into(),
        };
        let key = |id: &str, u: Uuid| subject_window_key(tenant, GRANTED, &other, id, u);
        assert_eq!(
            subject_window_key(tenant, GRANTED, &g.subject, URL_ID, g.user),
            key(URL_ID, g.user)
        );
        assert_ne!(
            key(URL_ID, g.user),
            key("https://agent.example.test/other.json", g.user)
        );
        assert_ne!(key(URL_ID, g.user), key(URL_ID, Uuid::now_v7()));
        assert_eq!(
            key(URL_ID, g.user),
            window_key(tenant, GRANTED, &[URL_ID.as_bytes(), g.user.as_bytes()])
        );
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
