//! View watches (spec p2/29 → Update, revoke; annex §5; kn-protocol `view.*` frames): a lease on
//! one admitted view, not a copy of it. No frame carries a definition or a record.
//!
//! A watch is registered before its admission runs, so an event during the decision reaches it:
//! it then ends invalidated instead of subscribed. Every invalidation retires the watch. The
//! client takes a fresh subscription id and a fresh render, which rerun admission.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use kn_db::TenantId;
use serde_json::json;
use uuid::Uuid;

use crate::registry::SocketId;
use crate::socket::SendQueue;

/// Why a watch ended, ordered by precedence when several events cross an admission.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reason {
    /// The view or an input of its render changed.
    Refresh,
    /// The replica lost its proof of currency.
    Resync,
    /// The caller's access may have changed.
    Access,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Reason::Refresh => "refresh",
            Reason::Access => "access",
            Reason::Resync => "resync",
        }
    }
}

/// A view's admission as a watch needs it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admitted {
    /// The view's id.
    pub view: Uuid,
    /// Whether it is a setup view: only those depend on `ui-routes`.
    pub setup: bool,
}

/// What a config event means to the watches of its tenant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    /// Nothing reads it.
    None,
    /// Ends the watch of one view, or every watch when the id is unknown.
    View(Option<Uuid>),
    /// Ends every watch with [`Reason::Refresh`]: the catalog or a limit.
    Inputs,
    /// Ends every watch with [`Reason::Access`].
    Access,
    /// Ends the setup watches with [`Reason::Access`].
    SetupAccess,
    /// A user row changed: that user's own watches end with [`Reason::Access`], every watch when
    /// the id is unknown. Another user's row decides nothing about this one's admission (spec
    /// p2/29 annex §5, p2/41 R28).
    User(Option<Uuid>),
}

/// The effect of a change to `collection`.
pub fn effect(collection: &str, id: Option<Uuid>) -> Effect {
    match collection {
        "ui-views" => Effect::View(id),
        "components" | "setting-values" => Effect::Inputs,
        "ui-routes" => Effect::SetupAccess,
        "users" => Effect::User(id),
        "profiles" | "profile-system-permissions" | "permissions" | "tenants" => Effect::Access,
        _ => Effect::None,
    }
}

/// Why `effect` ends a watch of `user`'s socket; `None` when it does not.
///
/// A setup watch (spec p2/41 → Setup views and the watch, R28) closes only on its own inputs:
/// this view, the principal, profile and grants, the permission catalog, tenant status,
/// `ui-routes`, and C, L and G. For pending watches, `admitted` is absent and the caller
/// evaluates both possible areas. A route event must still end a pending app admission,
/// but as a refresh because routes cannot change app view access (p2/33 R29, p2/46 R40).
fn reason(effect: Effect, admitted: Option<Admitted>, setup: bool, user: Uuid) -> Option<Reason> {
    match effect {
        Effect::None => None,
        Effect::View(None) | Effect::Inputs => Some(Reason::Refresh),
        Effect::View(Some(id)) => match admitted {
            Some(admitted) if admitted.view != id => None,
            _ => Some(Reason::Refresh),
        },
        Effect::Access => Some(Reason::Access),
        Effect::SetupAccess if setup => Some(Reason::Access),
        Effect::SetupAccess if admitted.is_none() => Some(Reason::Refresh),
        Effect::SetupAccess => None,
        Effect::User(Some(changed)) if changed != user => None,
        Effect::User(_) => Some(Reason::Access),
    }
}

#[derive(Debug)]
struct Watch {
    generation: Uuid,
    admitted: Option<Admitted>,
    /// The strongest event that crossed this admission, for each possible area.
    stale_app: Option<Reason>,
    stale_setup: Option<Reason>,
}

struct SocketWatches {
    tenant: TenantId,
    user: Uuid,
    queue: Arc<SendQueue>,
    sequence: u64,
    /// Every id this socket used: an id is never reused, retired or not.
    used: Vec<Uuid>,
    watches: BTreeMap<Uuid, Watch>,
}

impl SocketWatches {
    fn next(&mut self) -> String {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence.to_string()
    }

    fn end(&mut self, subscription: Uuid, generation: Uuid, reason: Reason) {
        let sequence = self.next();
        self.queue.push_control(
            json!({"type": "view.invalidated", "subscriptionId": subscription, "watchGeneration": generation,
                   "sequence": sequence, "reason": reason.as_str()})
            .to_string(),
        );
    }

    fn apply(&mut self, select: impl Fn(Option<Admitted>, bool) -> Option<Reason>) {
        let ended: Vec<(Uuid, Uuid, Reason)> = self
            .watches
            .iter_mut()
            .filter_map(|(id, watch)| {
                if let Some(admitted) = watch.admitted {
                    let reason = select(Some(admitted), admitted.setup)?;
                    return Some((*id, watch.generation, reason));
                }
                watch.stale_app = watch.stale_app.max(select(None, false));
                watch.stale_setup = watch.stale_setup.max(select(None, true));
                None
            })
            .collect();
        for (id, generation, reason) in ended {
            self.watches.remove(&id);
            self.end(id, generation, reason);
        }
    }
}

/// Every socket's watches on this replica.
#[derive(Default)]
pub struct Watches {
    sockets: Mutex<HashMap<SocketId, SocketWatches>>,
}

/// Why a watch was not begun.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// The socket already used this id.
    Reused,
    /// Over `realtime.socket.max-subscriptions`.
    Limit,
}

impl Watches {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SocketId, SocketWatches>> {
        self.sockets.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Registers `subscription`, pending. Returns its server-owned generation.
    pub fn begin(
        &self,
        socket: SocketId,
        tenant: TenantId,
        user: Uuid,
        queue: &Arc<SendQueue>,
        subscription: Uuid,
        most: usize,
    ) -> Result<Uuid, Refused> {
        let mut sockets = self.lock();
        let entry = sockets.entry(socket).or_insert_with(|| SocketWatches {
            tenant,
            user,
            queue: queue.clone(),
            sequence: 0,
            used: Vec::new(),
            watches: BTreeMap::new(),
        });
        if entry.used.contains(&subscription) {
            return Err(Refused::Reused);
        }
        if entry.watches.len() >= most {
            return Err(Refused::Limit);
        }
        entry.used.push(subscription);
        let generation = Uuid::now_v7();
        entry.watches.insert(
            subscription,
            Watch {
                generation,
                admitted: None,
                stale_app: None,
                stale_setup: None,
            },
        );
        Ok(generation)
    }

    /// Ends the pending admission with `admitted`: `view.subscribed`, or `view.invalidated` when
    /// an event crossed the decision.
    pub fn admitted(&self, socket: SocketId, subscription: Uuid, admitted: Admitted) {
        let mut sockets = self.lock();
        let Some(entry) = sockets.get_mut(&socket) else { return };
        let Some(watch) = entry.watches.get_mut(&subscription) else {
            return;
        };
        let generation = watch.generation;
        let stale = if admitted.setup {
            watch.stale_setup
        } else {
            watch.stale_app
        };
        if let Some(reason) = stale {
            entry.watches.remove(&subscription);
            entry.end(subscription, generation, reason);
            return;
        }
        watch.admitted = Some(admitted);
        let sequence = entry.next();
        entry.queue.push_control(
            json!({"type": "view.subscribed", "subscriptionId": subscription, "watchGeneration": generation,
                   "sequence": sequence})
            .to_string(),
        );
    }

    /// Ends the pending admission with `view.denied` or `view.unavailable`.
    pub fn refused(&self, socket: SocketId, subscription: Uuid, denied: bool) {
        let mut sockets = self.lock();
        let Some(entry) = sockets.get_mut(&socket) else { return };
        let Some(watch) = entry.watches.remove(&subscription) else {
            return;
        };
        // With no successful admission we cannot narrow the possible area. A known access
        // change still closes the render gate, even when the fresh admission is unavailable.
        if !denied && watch.stale_app.max(watch.stale_setup) == Some(Reason::Access) {
            entry.end(subscription, watch.generation, Reason::Access);
            return;
        }
        let sequence = entry.next();
        let mut frame = json!({"type": if denied { "view.denied" } else { "view.unavailable" },
            "subscriptionId": subscription, "watchGeneration": watch.generation, "sequence": sequence});
        if denied {
            frame["code"] = json!("VIEW_NOT_FOUND");
        }
        entry.queue.push_control(frame.to_string());
    }

    /// `view.unsubscribe`: no acknowledgment; an unknown id is harmless.
    pub fn retire(&self, socket: SocketId, subscription: Uuid) {
        if let Some(entry) = self.lock().get_mut(&socket) {
            entry.watches.remove(&subscription);
        }
    }

    /// The socket closed.
    pub fn remove(&self, socket: SocketId) {
        self.lock().remove(&socket);
    }

    /// Applies `effect` to the watches of `tenant`.
    pub fn on_change(&self, tenant: TenantId, effect: Effect) {
        if effect == Effect::None {
            return;
        }
        for entry in self.lock().values_mut().filter(|entry| entry.tenant == tenant) {
            let user = entry.user;
            entry.apply(|admitted, setup| reason(effect, admitted, setup, user));
        }
    }

    /// `kn.config.reload` of `collection` for `tenant`, or every tenant with `None` (spec p2/41,
    /// R13): no record id is known. A `ui-*` type ends every app watch with
    /// [`Reason::Refresh`], so an open view re-admits; a setup watch still closes only on its
    /// own inputs (R28). A platform settings type is G: every watch re-reads.
    pub fn on_reload(&self, tenant: Option<TenantId>, collection: &str) {
        let ui = collection.starts_with("ui-");
        let effect = if collection.starts_with("setting") {
            Effect::Inputs
        } else {
            effect(collection, None)
        };
        let reaches = |entry: &SocketWatches| tenant.is_none_or(|tenant| entry.tenant == tenant);
        for entry in self.lock().values_mut().filter(|entry| reaches(entry)) {
            let user = entry.user;
            entry.apply(|admitted, setup| {
                if ui && !setup {
                    return Some(Reason::Refresh);
                }
                reason(effect, admitted, setup, user)
            });
        }
    }

    /// A platform input moved: every tenant's limits may have.
    pub fn on_platform(&self) {
        for entry in self.lock().values_mut() {
            entry.apply(|_, _| Some(Reason::Refresh));
        }
    }

    /// `kn.inval.principal.<user>`.
    pub fn on_principal(&self, user: Uuid) {
        for entry in self.lock().values_mut().filter(|entry| entry.user == user) {
            entry.apply(|_, _| Some(Reason::Access));
        }
    }

    /// The follower lost its stream: nothing here can prove currency.
    pub fn resync(&self) {
        for entry in self.lock().values_mut() {
            entry.apply(|_, _| Some(Reason::Resync));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SOCKET: SocketId = 1;

    fn watches() -> (Watches, Arc<SendQueue>, TenantId, Uuid) {
        (
            Watches::default(),
            Arc::new(SendQueue::new(16)),
            TenantId::generate(),
            Uuid::now_v7(),
        )
    }

    fn frames(queue: &SendQueue) -> Vec<Value> {
        queue
            .drain_for_test()
            .iter()
            .map(|text| serde_json::from_str(text).unwrap())
            .collect()
    }

    fn admit(watches: &Watches, queue: &Arc<SendQueue>, tenant: TenantId, user: Uuid, view: Uuid, setup: bool) -> Uuid {
        let id = Uuid::now_v7();
        watches.begin(SOCKET, tenant, user, queue, id, 8).unwrap();
        watches.admitted(SOCKET, id, Admitted { view, setup });
        id
    }

    #[test]
    fn an_event_during_admission_ends_the_watch_instead_of_acknowledging_it() {
        let (watches, queue, tenant, user) = watches();
        let id = Uuid::now_v7();
        watches.begin(SOCKET, tenant, user, &queue, id, 8).unwrap();
        watches.on_change(tenant, Effect::Access);
        watches.admitted(
            SOCKET,
            id,
            Admitted {
                view: Uuid::now_v7(),
                setup: false,
            },
        );
        let sent = frames(&queue);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["type"], "view.invalidated");
        assert_eq!(sent[0]["reason"], "access");
    }

    #[test]
    fn a_route_change_during_readmission_closes_setup_access_but_refreshes_an_app_watch() {
        let (watches, queue, tenant, user) = watches();
        let app = Uuid::now_v7();
        let setup = Uuid::now_v7();
        for subscription in [app, setup] {
            watches.begin(SOCKET, tenant, user, &queue, subscription, 8).unwrap();
        }
        watches.on_change(tenant, effect("ui-routes", None));
        assert!(frames(&queue).is_empty());
        watches.admitted(
            SOCKET,
            app,
            Admitted {
                view: Uuid::now_v7(),
                setup: false,
            },
        );
        watches.admitted(
            SOCKET,
            setup,
            Admitted {
                view: Uuid::now_v7(),
                setup: true,
            },
        );
        assert_eq!(
            reasons(&queue),
            [(json!(app), json!("refresh")), (json!(setup), json!("access"))]
        );
    }

    #[test]
    fn access_invalidation_takes_precedence_over_a_pending_refresh_or_resync() {
        let (watches, queue, tenant, user) = watches();
        for setup in [false, true] {
            let subscription = Uuid::now_v7();
            watches.begin(SOCKET, tenant, user, &queue, subscription, 8).unwrap();
            watches.resync();
            watches.on_platform();
            watches.on_change(tenant, effect("ui-routes", None));
            watches.on_change(tenant, Effect::User(Some(user)));
            watches.on_platform();
            watches.admitted(
                SOCKET,
                subscription,
                Admitted {
                    view: Uuid::now_v7(),
                    setup,
                },
            );
            assert_eq!(reasons(&queue), [(json!(subscription), json!("access"))]);
        }
    }

    #[test]
    fn a_pending_route_reload_closes_setup_access_but_refreshes_an_app_watch() {
        let (watches, queue, tenant, user) = watches();
        for setup in [false, true] {
            let subscription = Uuid::now_v7();
            watches.begin(SOCKET, tenant, user, &queue, subscription, 8).unwrap();
            watches.on_reload(Some(tenant), "ui-routes");
            watches.admitted(
                SOCKET,
                subscription,
                Admitted {
                    view: Uuid::now_v7(),
                    setup,
                },
            );
            assert_eq!(
                reasons(&queue),
                [(json!(subscription), json!(if setup { "access" } else { "refresh" }))]
            );
        }
    }

    #[test]
    fn pending_access_invalidation_survives_an_unavailable_admission() {
        let (watches, queue, tenant, user) = watches();
        for effect in [Effect::Access, Effect::SetupAccess] {
            let subscription = Uuid::now_v7();
            watches.begin(SOCKET, tenant, user, &queue, subscription, 8).unwrap();
            watches.on_change(tenant, effect);
            watches.refused(SOCKET, subscription, false);
            let sent = frames(&queue);
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["type"], "view.invalidated");
            assert_eq!(sent[0]["reason"], "access");
        }
    }

    #[test]
    fn a_subscription_id_is_never_reused_and_the_limit_holds() {
        let (watches, queue, tenant, user) = watches();
        let id = admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        watches.retire(SOCKET, id);
        assert_eq!(watches.begin(SOCKET, tenant, user, &queue, id, 8), Err(Refused::Reused));
        admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        assert_eq!(
            watches.begin(SOCKET, tenant, user, &queue, Uuid::now_v7(), 1),
            Err(Refused::Limit)
        );
    }

    #[test]
    fn an_unrelated_event_leaves_a_watch_alone_and_routes_reach_setup_watches_only() {
        let (watches, queue, tenant, user) = watches();
        let (app, setup) = (Uuid::now_v7(), Uuid::now_v7());
        admit(&watches, &queue, tenant, user, app, false);
        admit(&watches, &queue, tenant, user, setup, true);
        frames(&queue);
        watches.on_change(tenant, effect("event-types", None));
        watches.on_change(tenant, effect("ui-views", Some(Uuid::now_v7())));
        watches.on_change(TenantId::generate(), Effect::Access);
        assert!(frames(&queue).is_empty());
        watches.on_change(tenant, effect("ui-routes", None));
        assert_eq!(frames(&queue).len(), 1, "the app watch stays");
        watches.on_change(tenant, effect("ui-views", Some(app)));
        let sent = frames(&queue);
        assert_eq!(sent[0]["reason"], "refresh");
    }

    #[test]
    fn a_denial_and_an_outage_are_their_own_frames_with_no_view_detail() {
        let (watches, queue, tenant, user) = watches();
        let (denied, down) = (Uuid::now_v7(), Uuid::now_v7());
        watches.begin(SOCKET, tenant, user, &queue, denied, 8).unwrap();
        watches.begin(SOCKET, tenant, user, &queue, down, 8).unwrap();
        watches.refused(SOCKET, denied, true);
        watches.refused(SOCKET, down, false);
        let sent = frames(&queue);
        assert_eq!(sent[0]["type"], "view.denied");
        assert_eq!(sent[0]["code"], "VIEW_NOT_FOUND");
        assert_eq!(sent[1]["type"], "view.unavailable");
        assert_ne!(sent[0]["sequence"], sent[1]["sequence"]);
    }

    fn reasons(queue: &SendQueue) -> Vec<(Value, Value)> {
        frames(queue)
            .into_iter()
            .map(|frame| (frame["subscriptionId"].clone(), frame["reason"].clone()))
            .collect()
    }

    /// Spec p2/41 R13: a `ui-*` reload ends that tenant's view watches, app views included;
    /// another tenant's stay. A platform reload reaches every tenant.
    #[test]
    fn hub_closes_view_watches_on_a_ui_reload() {
        let (watches, queue, tenant, user) = watches();
        let other_queue = Arc::new(SendQueue::new(16));
        let other = TenantId::generate();
        let app = admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        let setup = admit(&watches, &queue, tenant, user, Uuid::now_v7(), true);
        let foreign = Uuid::now_v7();
        watches
            .begin(2, other, Uuid::now_v7(), &other_queue, foreign, 8)
            .unwrap();
        watches.admitted(
            2,
            foreign,
            Admitted {
                view: Uuid::now_v7(),
                setup: false,
            },
        );
        frames(&queue);
        frames(&other_queue);
        watches.on_reload(Some(tenant), "ui-views");
        assert_eq!(
            reasons(&queue),
            [(json!(app), json!("refresh")), (json!(setup), json!("refresh"))]
        );
        assert!(frames(&other_queue).is_empty(), "another tenant's watch stays");

        let app = admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        let setup = admit(&watches, &queue, tenant, user, Uuid::now_v7(), true);
        frames(&queue);
        watches.on_reload(None, "ui-routes");
        assert_eq!(
            reasons(&queue),
            [(json!(app), json!("refresh")), (json!(setup), json!("access"))]
        );
        assert_eq!(reasons(&other_queue), [(json!(foreign), json!("refresh"))]);
    }

    /// Spec p2/41 R28: a setup watch closes only on its own inputs. Another user's row, a
    /// menu, a theme, another view or a reload of a `ui-*` type it does not read leaves it
    /// open, while an app watch closes; its own user, `ui-routes`, C and L close it.
    #[test]
    fn setup_watch_ignores_an_unrelated_event() {
        let (watches, queue, tenant, user) = watches();
        let setup = admit(&watches, &queue, tenant, user, Uuid::now_v7(), true);
        frames(&queue);
        watches.on_change(tenant, effect("users", Some(Uuid::now_v7())));
        for collection in [
            "ui-menus",
            "ui-themes",
            "ui-slot-assignments",
            "event-types",
            "accounts",
        ] {
            watches.on_change(tenant, effect(collection, Some(Uuid::now_v7())));
            watches.on_reload(Some(tenant), collection);
        }
        watches.on_change(tenant, effect("ui-views", Some(Uuid::now_v7())));
        assert!(frames(&queue).is_empty(), "the setup watch stays open");

        watches.on_change(tenant, effect("users", Some(user)));
        assert_eq!(reasons(&queue), [(json!(setup), json!("access"))]);
        for (collection, expected) in [
            ("ui-routes", "access"),
            ("components", "refresh"),
            ("setting-values", "refresh"),
        ] {
            let setup = admit(&watches, &queue, tenant, user, Uuid::now_v7(), true);
            frames(&queue);
            watches.on_change(tenant, effect(collection, None));
            assert_eq!(reasons(&queue), [(json!(setup), json!(expected))], "{collection}");
        }
        let setup = admit(&watches, &queue, tenant, user, Uuid::now_v7(), true);
        frames(&queue);
        watches.on_reload(None, "setting-platform-values");
        assert_eq!(reasons(&queue), [(json!(setup), json!("refresh"))], "G");
    }

    /// Spec p2/29 annex §5: a change to one user ends that user's watches, a pending one included,
    /// and nobody else's; one that names no user ends every watch.
    #[test]
    fn a_user_change_ends_only_that_users_watches() {
        let (watches, queue, tenant, user) = watches();
        let app = admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        frames(&queue);
        watches.on_change(tenant, effect("users", Some(Uuid::now_v7())));
        assert!(frames(&queue).is_empty(), "another user's change");
        watches.on_change(tenant, effect("users", Some(user)));
        assert_eq!(reasons(&queue), [(json!(app), json!("access"))]);

        let app = admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        frames(&queue);
        watches.on_change(tenant, effect("users", None));
        assert_eq!(reasons(&queue), [(json!(app), json!("access"))]);
    }

    #[test]
    fn losing_the_follower_ends_every_watch_as_resync() {
        let (watches, queue, tenant, user) = watches();
        admit(&watches, &queue, tenant, user, Uuid::now_v7(), false);
        frames(&queue);
        watches.resync();
        assert_eq!(frames(&queue)[0]["reason"], "resync");
    }
}
