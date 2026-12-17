//! The edge's `access.denied` windows (kn-dev spec p2/11 → Coalescing).
//!
//! A window counts the repeats of one key from its first denial to a deadline fixed when it
//! opens. It reports two events, first and closed, with ids fixed at the open. Windows live in
//! this process's memory, so `repeats` is a per-process lower bound and a crash loses them.
//!
//! - **A window opens only with room.** [`Windows::observe`] takes the free buffer slots: without
//!   a slot for the first event (and one for each window it evicts) nothing opens, so a dropped
//!   first event never suppresses the denials after it.
//! - **A repeat always counts,** also past the deadline: it lands in the window until the closer
//!   takes it ([`Windows::close`]), and a closed event that finds no slot waits for one.
//! - **A first event lost after it left the buffer** ([`Windows::first_lost`]) labels the closed
//!   event `incomplete` and `lostRepeats`: the window's count is missing an observation.
//! - **`User-Agent` is no key dimension:** a caller could rotate it to open a window per request.
//!   The first event records its own; the closed event's is `null`.
//! - **Eviction** at `edge.audit.max-open-windows` closes the windows nearest their deadline. It
//!   bounds memory; flood protection is core's `intake` lane.

use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;
use kn_audit::details::{AccessDenied, Coalescing};
use kn_audit::{Actor, AuditError, AuditEvent, Client, Target};
use uuid::Uuid;

use super::reporter::ReportItem;
use crate::assertion::{AMR_APP, AMR_DELEGATED, AMR_PAT, AMR_SERVICE};
use crate::client_ip;

/// The catalog name of the edge's one event.
pub const ACCESS_DENIED: &str = "access.denied";

/// One route-check denial of a signed-in caller. Nothing else is reported: refusals without a
/// principal stay log lines and metrics.
#[derive(Clone, Copy, Debug)]
pub struct Denial<'a> {
    /// The tenant.
    pub tenant: Uuid,
    /// The caller, who is also the account: the edge sees no other.
    pub user: Uuid,
    /// The route's id.
    pub route: &'a str,
    /// The request method.
    pub method: &'a str,
    /// The assertion's `amr`.
    pub amr: &'a str,
    /// The acting principal of a delegated token (`amr` `delegated`, kn-dev spec p5/01 C18): a
    /// denial through a module is a window of its own.
    pub actor: Option<Uuid>,
    /// The permission the route needs, or `None` when a policy denied.
    pub permission: Option<&'a str>,
    /// The fingerprint of the set that denied, when no permission names the denial.
    pub policy: Option<&'a str>,
    /// The resolved client address.
    pub client: IpAddr,
    /// The raw `User-Agent`, untrusted.
    pub user_agent: Option<&'a [u8]>,
    /// The request id.
    pub request_id: &'a str,
}

/// What a closed event repeats, so what one window is about (spec p2/11 → Keys).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    tenant: Uuid,
    user: Uuid,
    client: IpAddr,
    route: String,
    method: String,
    auth_method: &'static str,
    actor: Option<Uuid>,
    permission: Option<String>,
    policy: Option<String>,
}

impl Key {
    fn of(denial: &Denial<'_>) -> Self {
        Self {
            tenant: denial.tenant,
            user: denial.user,
            client: client_ip::canonical(denial.client),
            route: denial.route.to_owned(),
            method: denial.method.to_owned(),
            // kn-dev spec p4/02 C18: a service principal is labelled as itself, not `jwt`, and so
            // is a delegated token (spec p5/01 C14).
            auth_method: match denial.amr {
                AMR_PAT => "pat",
                AMR_SERVICE => "service",
                AMR_DELEGATED => "delegated",
                // kn-dev spec p5/08 C17: an app's user token is labelled as itself.
                AMR_APP => "app",
                _ => "jwt",
            },
            actor: denial.actor.filter(|_| denial.amr == AMR_DELEGATED),
            permission: denial.permission.map(str::to_owned),
            policy: denial.policy.map(str::to_owned),
        }
    }
}

#[derive(Debug)]
struct Window {
    key: Arc<Key>,
    first_event: Uuid,
    closed_event: Uuid,
    ends_at: Timestamp,
    correlation: String,
    repeats: u64,
    first_lost: bool,
}

/// The settings a window reads when it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowLimits {
    /// `edge.audit.coalesce-seconds`.
    pub length: Duration,
    /// `edge.audit.max-open-windows`.
    pub max_open: usize,
}

/// A report item and, on a first event, its window.
#[derive(Clone, Debug)]
pub struct Observation {
    /// The wire item.
    pub item: ReportItem,
    /// The window whose first event this is.
    pub first_of: Option<Uuid>,
}

/// What became of one denial.
#[derive(Debug)]
pub enum Observed {
    /// It counted in its open window.
    Repeat,
    /// A window opened: its first event, and the closed events of the windows it evicted.
    Opened {
        /// The first event.
        first: Box<Observation>,
        /// The closed events, oldest first.
        evicted: Vec<Observation>,
    },
    /// No room for a first event: nothing opened.
    NoRoom,
    /// The catalog refused the event: nothing opened.
    Invalid(AuditError),
}

/// The open windows. Bounded by `edge.audit.max-open-windows`; each map holds every window once.
#[derive(Debug, Default)]
pub struct Windows {
    open: HashMap<Uuid, Window>,
    by_key: HashMap<Arc<Key>, Uuid>,
    by_deadline: BTreeSet<(Timestamp, Uuid)>,
}

impl Windows {
    /// The open windows.
    pub fn len(&self) -> usize {
        self.open.len()
    }

    /// `true` with no open window.
    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    /// Counts `denial` in its window, or opens one when `room` buffer slots hold what that adds.
    pub fn observe(&mut self, denial: &Denial<'_>, now: Timestamp, limits: WindowLimits, room: usize) -> Observed {
        let key = Key::of(denial);
        if let Some(window) = self.by_key.get(&key).and_then(|id| self.open.get_mut(id)) {
            window.repeats = window.repeats.saturating_add(1);
            return Observed::Repeat;
        }
        let evict = (self.open.len() + 1).saturating_sub(limits.max_open.max(1));
        if room < evict + 1 {
            return Observed::NoRoom;
        }
        let window_id = Uuid::now_v7();
        let ends_at = now.checked_add(limits.length).unwrap_or(Timestamp::MAX);
        let window = Window {
            key: Arc::new(key),
            first_event: Uuid::now_v7(),
            closed_event: Uuid::now_v7(),
            ends_at,
            correlation: denial.request_id.to_owned(),
            repeats: 0,
            first_lost: false,
        };
        let user_agent = denial.user_agent.map(clean_user_agent);
        let coalescing = Coalescing::first(window_id, normalized(ends_at), false);
        let event = item(
            &window,
            window.first_event,
            coalescing,
            None,
            user_agent.as_deref(),
            now,
        );
        let first = match event {
            Ok(item) => Observation {
                item,
                first_of: Some(window_id),
            },
            Err(error) => return Observed::Invalid(error),
        };
        let evicted = self.take_oldest(evict, now);
        self.by_key.insert(window.key.clone(), window_id);
        self.by_deadline.insert((ends_at, window_id));
        self.open.insert(window_id, window);
        Observed::Opened {
            first: Box::new(first),
            evicted,
        }
    }

    /// The closed events of the windows past their deadline, or of every window when `all`, at
    /// most `room`, nearest the deadline first. A window beyond `room` stays open.
    pub fn close(&mut self, now: Timestamp, all: bool, room: usize) -> Vec<Observation> {
        let due = self
            .by_deadline
            .iter()
            .take_while(|(ends_at, _)| all || *ends_at <= now)
            .take(room)
            .count();
        self.take_oldest(due, now)
    }

    /// Marks the windows of first events that will never reach core.
    pub fn first_lost(&mut self, windows: impl IntoIterator<Item = Uuid>) {
        for id in windows {
            if let Some(window) = self.open.get_mut(&id) {
                window.first_lost = true;
            }
        }
    }

    fn take_oldest(&mut self, count: usize, now: Timestamp) -> Vec<Observation> {
        let mut closed = Vec::with_capacity(count);
        for _ in 0..count {
            let Some((_, id)) = self.by_deadline.pop_first() else {
                break;
            };
            let Some(window) = self.open.remove(&id) else {
                continue;
            };
            self.by_key.remove(&window.key);
            let mut coalescing = Coalescing::closed(id, normalized(window.ends_at), window.first_event, false);
            coalescing.incomplete = window.first_lost;
            coalescing.lost_repeats = window.first_lost;
            match item(
                &window,
                window.closed_event,
                coalescing,
                Some(window.repeats),
                None,
                now,
            ) {
                Ok(item) => closed.push(Observation { item, first_of: None }),
                // The first event of this key passed the same checks.
                Err(error) => tracing::error!(%error, "closed access.denied event refused"),
            }
        }
        closed
    }
}

/// One event of `window`, validated by kn-audit's builder.
fn item(
    window: &Window,
    id: Uuid,
    coalescing: Coalescing,
    repeats: Option<u64>,
    user_agent: Option<&str>,
    at: Timestamp,
) -> Result<ReportItem, AuditError> {
    let key = &window.key;
    let details = AccessDenied {
        method: key.method.clone(),
        permission: key.permission.clone(),
        auth_method: key.auth_method.to_owned(),
        coalescing,
        repeats,
    };
    let event = AuditEvent::builder(ACCESS_DENIED)
        .id(id)
        .correlation(Some(window.correlation.clone()))
        .at(at)
        .actor(Actor::user(key.user))
        .user(Some(key.user))
        .target(Some(Target::new("route", key.route.clone(), None)))
        .client(Some(Client::new(Some(key.client), user_agent)))
        .details(&details)
        .build()?;
    Ok(ReportItem {
        event_id: event.id(),
        event_type: ACCESS_DENIED.to_owned(),
        tenant_id: key.tenant,
        correlation_id: Some(window.correlation.clone()),
        occurred_at: normalized(at),
        payload: event.payload().clone(),
    })
}

/// A client's `User-Agent` as text, control characters replaced by U+FFFD: it is untrusted
/// display data. kn-audit cuts it to 512 bytes at a character boundary.
fn clean_user_agent(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect()
}

/// RFC 3339 UTC with six fractional digits and `Z`, the contract's form.
fn normalized(at: Timestamp) -> String {
    let at = at.round(jiff::Unit::Microsecond).unwrap_or(at);
    DateTimePrinter::new().precision(Some(6)).timestamp_to_string(&at)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::{Value, json};

    use super::*;

    const LIMITS: WindowLimits = WindowLimits {
        length: Duration::from_secs(300),
        max_open: 100,
    };

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + seconds).unwrap()
    }

    fn denial(tenant: Uuid, user: Uuid) -> Denial<'static> {
        Denial {
            tenant,
            user,
            route: "core.api.admin",
            method: "GET",
            amr: "oidc",
            actor: None,
            permission: Some("MANAGE_USERS"),
            policy: None,
            client: "203.0.113.7".parse().unwrap(),
            user_agent: Some(b"curl/8.9.1"),
            request_id: "req-1",
        }
    }

    fn first(observed: Observed) -> ReportItem {
        match observed {
            Observed::Opened { first, .. } => first.item,
            other => panic!("nothing opened: {other:?}"),
        }
    }

    fn details(item: &ReportItem) -> Value {
        serde_json::from_str(item.payload.details.get()).unwrap()
    }

    fn wire(item: &ReportItem) -> Value {
        serde_json::to_value(item).unwrap()
    }

    #[test]
    fn first_at_once_and_closed_with_the_repeats_at_the_deadline() {
        let mut windows = Windows::default();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let opened = first(windows.observe(&denial(tenant, user), at(0), LIMITS, 10));
        let body = wire(&opened);
        assert_eq!(body["eventType"], "access.denied");
        assert_eq!(body["tenantId"], tenant.to_string());
        assert_eq!(body["correlationId"], "req-1");
        assert_eq!(body["occurredAt"], "2027-01-15T08:00:00.000000Z");
        assert_eq!(
            body["payload"],
            json!({
                "actor": {"type": "user", "kind": "person", "userId": user, "tenantId": null, "login": null},
                "user": user,
                "target": {"type": "route", "id": "core.api.admin", "name": null},
                "client": {"ip": "203.0.113.7", "userAgent": "curl/8.9.1"},
                "details": {
                    "method": "GET",
                    "permission": "MANAGE_USERS",
                    "authMethod": "jwt",
                    "coalescing": {
                        "windowId": details(&opened)["coalescing"]["windowId"],
                        "phase": "first",
                        "windowEndsAt": "2027-01-15T08:05:00.000000Z",
                    },
                },
            })
        );
        for _ in 0..3 {
            assert!(matches!(
                windows.observe(&denial(tenant, user), at(10), LIMITS, 10),
                Observed::Repeat
            ));
        }
        assert!(windows.close(at(299), false, 10).is_empty());
        let closed = windows.close(at(301), false, 10);
        assert_eq!(closed.len(), 1);
        let closed = &closed[0].item;
        assert_ne!(closed.event_id, opened.event_id);
        assert_eq!(closed.correlation_id.as_deref(), Some("req-1"));
        assert_eq!(closed.payload.client.as_ref().unwrap().user_agent, None);
        assert_eq!(
            closed.payload.client.as_ref().unwrap().ip.as_deref(),
            Some("203.0.113.7")
        );
        let details = details(closed);
        assert_eq!(details["repeats"], 3);
        assert_eq!(
            details["coalescing"],
            json!({
                "windowId": serde_json::from_str::<Value>(opened.payload.details.get()).unwrap()["coalescing"]["windowId"],
                "phase": "closed",
                "windowEndsAt": "2027-01-15T08:05:00.000000Z",
                "firstEventId": opened.event_id,
            })
        );
        assert!(windows.is_empty());
    }

    /// A window with no repeat still closes: the pair is the window's completion.
    #[test]
    fn a_window_without_repeats_closes_with_zero() {
        let mut windows = Windows::default();
        first(windows.observe(&denial(Uuid::now_v7(), Uuid::now_v7()), at(0), LIMITS, 10));
        let closed = windows.close(at(300), false, 10);
        assert_eq!(details(&closed[0].item)["repeats"], 0);
    }

    #[test]
    fn rotating_user_agent_opens_no_window() {
        let mut windows = Windows::default();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let opened = first(windows.observe(&denial(tenant, user), at(0), LIMITS, 10));
        assert_eq!(opened.payload.client.unwrap().user_agent.as_deref(), Some("curl/8.9.1"));
        for n in 0..50 {
            let agent = format!("agent/{n}");
            let rotated = Denial {
                user_agent: Some(agent.as_bytes()),
                ..denial(tenant, user)
            };
            assert!(matches!(windows.observe(&rotated, at(1), LIMITS, 10), Observed::Repeat));
        }
        assert_eq!(windows.len(), 1);
    }

    /// kn-dev spec p4/02 C18: a service principal's denial says `service`, not `jwt`, and opens
    /// its own window.
    #[test]
    fn service_is_labelled_service() {
        let mut windows = Windows::default();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let service = Denial {
            amr: crate::assertion::AMR_SERVICE,
            ..denial(tenant, user)
        };
        let opened = first(windows.observe(&service, at(0), LIMITS, 10));
        assert_eq!(details(&opened)["authMethod"], "service");
        let oidc = first(windows.observe(&denial(tenant, user), at(1), LIMITS, 10));
        assert_eq!(details(&oidc)["authMethod"], "jwt");
        assert_eq!(windows.len(), 2);
    }

    /// Kn-dev spec p5/01 C14, C18: a delegated token's denial says `delegated`, not `jwt`; it opens
    /// a window of its own, and one per acting principal.
    #[test]
    fn delegated_is_labelled_delegated() {
        let mut windows = Windows::default();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let module = Uuid::now_v7();
        let delegated = Denial {
            amr: crate::assertion::AMR_DELEGATED,
            actor: Some(module),
            ..denial(tenant, user)
        };
        let opened = first(windows.observe(&delegated, at(0), LIMITS, 10));
        assert_eq!(details(&opened)["authMethod"], "delegated");
        assert_eq!(opened.payload.actor.user_id, Some(user), "the actor is the caller");
        assert!(matches!(
            windows.observe(&delegated, at(1), LIMITS, 10),
            Observed::Repeat
        ));
        // Another module acting for the same caller is another window.
        let other = Denial {
            actor: Some(Uuid::now_v7()),
            ..delegated
        };
        assert_eq!(
            details(&first(windows.observe(&other, at(2), LIMITS, 10)))["authMethod"],
            "delegated"
        );
        // The caller's own sign-in is labelled `jwt`.
        let oidc = first(windows.observe(&denial(tenant, user), at(3), LIMITS, 10));
        assert_eq!(details(&oidc)["authMethod"], "jwt");
        assert_eq!(windows.len(), 3);
    }

    /// Every dimension the closed event repeats separates windows; a mapped address does not.
    #[test]
    fn each_key_dimension_opens_its_own_window() {
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let base = denial(tenant, user);
        let variants = [
            Denial {
                tenant: Uuid::now_v7(),
                ..base
            },
            Denial {
                user: Uuid::now_v7(),
                ..base
            },
            Denial {
                route: "core.api",
                ..base
            },
            Denial { method: "POST", ..base },
            Denial { amr: "pat", ..base },
            Denial {
                permission: Some("VIEW_SETUP"),
                ..base
            },
            Denial {
                permission: None,
                policy: Some("platform:1"),
                ..base
            },
            Denial {
                permission: None,
                policy: Some("platform:2"),
                ..base
            },
            Denial {
                client: "203.0.113.8".parse().unwrap(),
                ..base
            },
        ];
        let mut windows = Windows::default();
        first(windows.observe(&base, at(0), LIMITS, 100));
        for variant in &variants {
            first(windows.observe(variant, at(0), LIMITS, 100));
        }
        assert_eq!(windows.len(), variants.len() + 1);
        let mapped = Denial {
            client: "::ffff:203.0.113.7".parse().unwrap(),
            ..base
        };
        assert!(matches!(windows.observe(&mapped, at(0), LIMITS, 100), Observed::Repeat));
    }

    /// Spec p2/11: without a buffer slot nothing opens, so the next denial reports the first.
    #[test]
    fn no_room_leaves_no_window_and_the_next_denial_opens_it() {
        let mut windows = Windows::default();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        assert!(matches!(
            windows.observe(&denial(tenant, user), at(0), LIMITS, 0),
            Observed::NoRoom
        ));
        assert!(windows.is_empty());
        first(windows.observe(&denial(tenant, user), at(1), LIMITS, 1));
    }

    /// A repeat past the deadline counts in its window, and a window with no slot stays open
    /// and keeps counting until one frees.
    #[test]
    fn a_window_without_a_slot_waits_and_keeps_counting() {
        let mut windows = Windows::default();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        first(windows.observe(&denial(tenant, user), at(0), LIMITS, 1));
        assert!(windows.close(at(400), false, 0).is_empty());
        assert!(matches!(
            windows.observe(&denial(tenant, user), at(401), LIMITS, 0),
            Observed::Repeat
        ));
        let closed = windows.close(at(402), false, 1);
        assert_eq!(details(&closed[0].item)["repeats"], 1);
    }

    /// Flood at maximum cardinality: the open windows never pass the cap, each denial makes at
    /// most a first and an eviction's closed event, and an evicted window keeps its deadline.
    #[test]
    fn eviction_bounds_the_windows_and_closes_the_oldest() {
        let limits = WindowLimits {
            length: Duration::from_secs(300),
            max_open: 3,
        };
        let mut windows = Windows::default();
        let tenant = Uuid::now_v7();
        let mut firsts = Vec::new();
        let mut closed = Vec::new();
        for n in 0..10 {
            let Observed::Opened { first, evicted } =
                windows.observe(&denial(tenant, Uuid::now_v7()), at(n), limits, 2)
            else {
                panic!("not opened");
            };
            firsts.push(first.item);
            closed.extend(evicted.into_iter().map(|o| o.item));
            assert!(windows.len() <= 3);
        }
        assert_eq!(closed.len(), 7);
        assert_eq!(
            details(&closed[0])["coalescing"]["firstEventId"],
            json!(firsts[0].event_id)
        );
        assert_eq!(
            details(&closed[0])["coalescing"]["windowEndsAt"],
            details(&firsts[0])["coalescing"]["windowEndsAt"]
        );
        // An eviction needs its own slot beside the first event's.
        assert!(matches!(
            windows.observe(&denial(tenant, Uuid::now_v7()), at(11), limits, 1),
            Observed::NoRoom
        ));
        assert_eq!(windows.len(), 3);
    }

    /// `coalesce-seconds` changes new windows only: each window keeps the deadline it opened with.
    #[test]
    fn a_changed_length_applies_to_new_windows_only() {
        let mut windows = Windows::default();
        let tenant = Uuid::now_v7();
        first(windows.observe(&denial(tenant, Uuid::now_v7()), at(0), LIMITS, 10));
        let short = WindowLimits {
            length: Duration::from_secs(10),
            ..LIMITS
        };
        first(windows.observe(&denial(tenant, Uuid::now_v7()), at(1), short, 10));
        assert_eq!(windows.close(at(11), false, 10).len(), 1, "the short window only");
        assert_eq!(windows.len(), 1);
    }

    #[test]
    fn a_lost_first_labels_the_closed_event() {
        let mut windows = Windows::default();
        let opened = windows.observe(&denial(Uuid::now_v7(), Uuid::now_v7()), at(0), LIMITS, 10);
        let Observed::Opened { first, .. } = opened else {
            panic!("not opened");
        };
        windows.first_lost(first.first_of);
        let closed = windows.close(at(300), false, 10);
        let coalescing = &details(&closed[0].item)["coalescing"];
        assert_eq!(coalescing["incomplete"], true);
        assert_eq!(coalescing["lostRepeats"], true);
    }

    #[test]
    fn close_all_ignores_deadlines_and_respects_the_room() {
        let mut windows = Windows::default();
        let tenant = Uuid::now_v7();
        for _ in 0..3 {
            first(windows.observe(&denial(tenant, Uuid::now_v7()), at(0), LIMITS, 10));
        }
        assert_eq!(windows.close(at(1), true, 2).len(), 2);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows.close(at(1), true, 2).len(), 1);
        assert!(windows.by_key.is_empty() && windows.by_deadline.is_empty());
    }

    /// Spec p2/11: 512 means bytes at a character boundary, and control characters never reach
    /// the event. A header's bytes need not be UTF-8.
    #[test]
    fn the_user_agent_is_cleaned_and_cut_at_512_bytes() {
        let raw = format!("a\tb{}", "é".repeat(400));
        let long = Denial {
            user_agent: Some(raw.as_bytes()),
            ..denial(Uuid::now_v7(), Uuid::now_v7())
        };
        let mut windows = Windows::default();
        let agent = first(windows.observe(&long, at(0), LIMITS, 10))
            .payload
            .client
            .unwrap()
            .user_agent
            .unwrap();
        assert!(agent.starts_with("a\u{FFFD}b"), "{agent}");
        assert!(agent.len() <= 512 && agent.len() > 505, "{}", agent.len());
        let bytes = Denial {
            user_agent: Some(&[0x66, 0xff, 0x6f]),
            ..denial(Uuid::now_v7(), Uuid::now_v7())
        };
        let agent = first(windows.observe(&bytes, at(0), LIMITS, 10))
            .payload
            .client
            .unwrap()
            .user_agent
            .unwrap();
        assert_eq!(agent, "f\u{FFFD}o");
    }

    /// A route id the catalog refuses opens nothing.
    #[test]
    fn an_invalid_event_opens_no_window() {
        let long = "r".repeat(201);
        let invalid = Denial {
            route: &long,
            ..denial(Uuid::now_v7(), Uuid::now_v7())
        };
        let mut windows = Windows::default();
        assert!(matches!(
            windows.observe(&invalid, at(0), LIMITS, 10),
            Observed::Invalid(_)
        ));
        assert!(windows.is_empty());
    }
}
