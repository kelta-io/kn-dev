//! Core-owned tenant route policy documents. Only startup/config lifecycle fetches them;
//! requests evaluate both platform and current tenant policies under the publication gate.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use cedar_policy::{Context, Entities, Entity, PolicySet, Request, RestrictedExpression};
use futures::StreamExt as _;
use kn_nats::Nats;
use kn_nats::config::ConfigDelivery;
use kn_routes::Route;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::audit;
use crate::authz::{self, Policies};
use crate::clients::{CallError, CoreApi};
use crate::errors::EdgeError;
use crate::guest;
use crate::metrics::metrics;
use crate::principal::Principal;
use crate::registry::CompiledTable;

/// The durable authorization invalidation resource.
pub const AUTHZ_GENERATIONS: &str = "authz-generations";
/// JSON's exact integer revision bound.
pub const MAX_GENERATION: u64 = 9_007_199_254_740_991;
/// A failed reload of one tenant is retried alone this many times, backing off from
/// [`RETRY_FIRST`] to [`RETRY_LAST`], before the whole follower resynchronizes.
const RETRY_ATTEMPTS: u32 = 10;
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_LAST: Duration = Duration::from_secs(4);
/// Tenants a full reload fetches at once. One after another, a replica that reconnects to NATS
/// stays closed for the sum of every tenant's fetch (seconds with a dozen tenants on a loaded
/// core); a bound keeps the burst on core small. Eight at once saturated a loaded all-in-one
/// core (gate pair 45286621949: every in-process call to core timed out in the same seconds),
/// so two.
const LOAD_CONCURRENCY: usize = 2;
/// Every compiler input followed by the edge, with tenant lifecycle changes.
pub const INPUT_NAMES: [&str; 11] = [
    AUTHZ_GENERATIONS,
    "tenants",
    "profiles",
    "profile-system-permissions",
    "profile-object-permissions",
    "permissions",
    "collections",
    "fields",
    "field-types",
    "global-picklists",
    // A tenant's module routes travel in its document (kn-dev spec p4/06 C8).
    TENANT_MODULES,
];
/// The config resource of a tenant's module installs (`kn.config.tenant-modules.changed.<tenantId>`).
pub const TENANT_MODULES: &str = "tenant-modules";

/// The internal-only immutable document served by Core.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TenantPolicyDoc {
    /// Bound tenant identity.
    pub tenant_id: Uuid,
    /// Durable committed tenant revision.
    pub generation: u64,
    /// Complete input/served-metadata fingerprint.
    pub input_hash: String,
    /// The shared strictly validated route schema.
    pub schema: String,
    /// Generated Cedar policies.
    pub policies: String,
    /// Tenant/profile entities, without credentials or record values.
    pub entities: Value,
    /// The tenant's guest admission fact (kn-dev spec p2/25). Absent means disabled: the edge
    /// deploys first, so a document without it must load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest: Option<GuestDoc>,
    /// The tenant's served module routes (kn-dev spec p4/06 C8): `edge-route.v1` routes derived
    /// from its active installs, sorted by id. Absent means none: the edge deploys first, so a
    /// document without the member must load. It is kept raw here because the member is checked
    /// and refused on its own ([`ModuleRoutes`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_routes: Option<Value>,
}

/// The `moduleRoutes` member of one loaded document (kn-dev spec p4/06 C8).
#[derive(Clone, Debug)]
pub enum ModuleRoutes {
    /// The checked set (`kn_routes::module::check_set`), compiled for matching.
    Served(Arc<CompiledTable>),
    /// The member was refused on its own: the rest of the document loaded, and every request
    /// under the tenant's module prefix answers `503` until a reload brings a set that passes.
    Refused,
}

impl ModuleRoutes {
    /// Checks and compiles the member. A missing member is the empty set.
    fn compile(member: Option<Value>) -> Self {
        let checked = match member {
            None => Ok(Vec::new()),
            Some(member) => serde_json::from_value::<Vec<Route>>(member)
                .map_err(|error| format!("does not match the schema: {error}"))
                .and_then(|routes| {
                    match kn_routes::module::check_document(&routes, kn_routes::ApiPrefixes::contract()) {
                        Ok(()) => Ok(routes),
                        Err(refused) => Err(crate::registry::refused_ids(&refused)),
                    }
                }),
        };
        let compiled = checked.and_then(|routes| {
            CompiledTable::of_module_routes(routes).map_err(|refused| crate::registry::refused_ids(&refused))
        });
        match compiled {
            Ok(table) => ModuleRoutes::Served(Arc::new(table)),
            Err(reason) => {
                // The reason names route ids and rules, never a tenant's data.
                tracing::warn!(reason = %reason.chars().take(1024).collect::<String>(), "module routes refused; the tenant's module prefix answers 503");
                metrics().module_routes_refused();
                ModuleRoutes::Refused
            }
        }
    }
}

/// `guest` of a [`TenantPolicyDoc`]: the grant fact only. No setting reaches this document; the
/// budgets are read per request ([`crate::guest`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestDoc {
    /// The built-in `Guest` profile holds a positive read or create grant on a data collection.
    pub enabled: bool,
    /// The tenant's built-in `Guest` profile.
    pub profile_id: Uuid,
}

/// The route check's answer to a request with no credential on a `guest` route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestGate {
    /// Both policy sets allow: the budgets come next.
    Admit,
    /// `401`, the edge's `Missing Authorization header`: no guests, no last-known guests, or a
    /// deny.
    Refuse,
    /// `503`, `Retry-After: 1`, at once: this tenant had guests and nothing can decide now.
    Closed,
}

/// The permission every API caller needs; on a delegated token's delegation side it always holds.
const API_ACCESS: &str = "API_ACCESS";

fn refused(message: impl std::fmt::Display) -> CallError {
    CallError::Unavailable(message.to_string().chars().take(1024).collect())
}

#[derive(Debug)]
struct Profile {
    permissions: BTreeSet<String>,
    entity: Entity,
}

#[derive(Debug)]
struct Compiled {
    tenant: Uuid,
    generation: u64,
    input_hash: String,
    policies: PolicySet,
    tenant_entity: Entity,
    profiles: BTreeMap<Uuid, Profile>,
    /// The `Guest` profile, when guests are enabled.
    guest: Option<Uuid>,
    /// The tenant's module routes (kn-dev spec p4/06 C8).
    modules: ModuleRoutes,
}

impl Compiled {
    fn compile(expected: Uuid, doc: TenantPolicyDoc) -> Result<Self, CallError> {
        if doc.tenant_id != expected || expected.is_nil() || doc.generation > MAX_GENERATION {
            return Err(refused("tenant policy identity/revision mismatch"));
        }
        if doc.input_hash.len() != 64
            || !doc
                .input_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(refused("invalid tenant policy input hash"));
        }
        if doc.schema != kn_routes::policies::SCHEMA_TEXT || doc.policies.len() > 1_048_576 {
            return Err(refused("tenant policy schema/size mismatch"));
        }
        let rows = doc
            .entities
            .as_array()
            .filter(|rows| rows.len() <= 100_000)
            .ok_or_else(|| refused("invalid tenant policy entity array"))?;
        let policies = kn_routes::policies::compile(&doc.policies).map_err(refused)?;
        let entities =
            Entities::from_json_value(doc.entities.clone(), Some(kn_routes::policies::schema())).map_err(refused)?;
        let mut profiles = BTreeMap::new();
        let mut tenant_entity = None;
        for row in rows {
            let object = row
                .as_object()
                .ok_or_else(|| refused("tenant entity must be an object"))?;
            if object.len() != 3 || !["uid", "attrs", "parents"].iter().all(|key| object.contains_key(*key)) {
                return Err(refused("tenant entity has missing/unknown properties"));
            }
            if !row["attrs"].is_object() {
                return Err(refused("tenant entity attributes must be an object"));
            }
            let uid = &row["uid"];
            if uid
                .as_object()
                .is_none_or(|uid| uid.len() != 2 || !uid.contains_key("type") || !uid.contains_key("id"))
            {
                return Err(refused("tenant entity uid has missing/unknown properties"));
            }
            let kind = uid["type"]
                .as_str()
                .ok_or_else(|| refused("missing tenant entity type"))?;
            let id = uid["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .ok_or_else(|| refused("invalid tenant entity id"))?;
            if row["parents"].as_array().is_none_or(|parents| !parents.is_empty()) {
                return Err(refused("tenant policy entities must not grant group/share ancestry"));
            }
            let entity = entities
                .get(&authz::uid(kind, id).map_err(refused)?)
                .cloned()
                .ok_or_else(|| refused("missing validated tenant entity"))?;
            match kind {
                "Tenant" if id == expected.to_string() && tenant_entity.is_none() => tenant_entity = Some(entity),
                "Profile" => {
                    let profile: Uuid = id.parse().map_err(refused)?;
                    if profile.is_nil() {
                        return Err(refused("nil tenant profile"));
                    }
                    let attrs = &row["attrs"];
                    let tenant = &attrs["tenant"]["__entity"];
                    if tenant["type"] != "Tenant" || tenant["id"] != expected.to_string() {
                        return Err(refused("foreign tenant profile binding"));
                    }
                    let names = attrs["permissions"]
                        .as_array()
                        .ok_or_else(|| refused("invalid profile permissions"))?;
                    let permissions: BTreeSet<String> = names
                        .iter()
                        .map(|name| {
                            let name = name
                                .as_str()
                                .filter(|name| !name.is_empty())
                                .ok_or_else(|| refused("invalid profile permission name"))?;
                            if name == "MANAGE_TENANTS" {
                                return Err(refused("platform-admin fact cannot be a profile permission"));
                            }
                            Ok(name.to_owned())
                        })
                        .collect::<Result<_, CallError>>()?;
                    if profiles.insert(profile, Profile { permissions, entity }).is_some() {
                        return Err(refused("duplicate tenant profile"));
                    }
                }
                "Action" if id == "route" => {}
                _ => return Err(refused("unexpected or foreign tenant policy entity")),
            }
        }
        let guest = doc.guest.filter(|guest| guest.enabled).map(|guest| guest.profile_id);
        if guest.is_some_and(|profile| !profiles.contains_key(&profile)) {
            return Err(refused("guest profile missing from tenant policy entities"));
        }
        // Last: every other member passed, so a refusal here is the member's own.
        let modules = ModuleRoutes::compile(doc.module_routes);
        Ok(Self {
            tenant: expected,
            generation: doc.generation,
            input_hash: doc.input_hash,
            policies,
            tenant_entity: tenant_entity.ok_or_else(|| refused("missing bound tenant entity"))?,
            profiles,
            guest,
            modules,
        })
    }

    /// The request of `principal` on `route`. With `grant_set` (a delegated token's delegation
    /// side, kn-dev spec p5/01 C11) the profile is a grant set that always holds `API_ACCESS`:
    /// the `Profile` entity is bound with it added.
    fn request(
        &self,
        principal: &Principal,
        route: &Route,
        amr: &str,
        grant_set: bool,
    ) -> Result<(Request, Entities), CallError> {
        let profile_id = principal
            .profile_id
            .ok_or_else(|| refused("principal has no profile"))?;
        let profile = self
            .profiles
            .get(&profile_id)
            .ok_or_else(|| refused("principal profile missing from current snapshot"))?;
        let implied;
        let profile = if grant_set && !profile.permissions.contains(API_ACCESS) {
            let mut permissions = profile.permissions.clone();
            permissions.insert(API_ACCESS.to_owned());
            let entity = Entity::new(
                authz::uid("Profile", &profile_id.to_string()).map_err(refused)?,
                std::collections::HashMap::from([
                    (
                        "tenant".to_owned(),
                        RestrictedExpression::new_entity_uid(
                            authz::uid("Tenant", &self.tenant.to_string()).map_err(refused)?,
                        ),
                    ),
                    (
                        "permissions".to_owned(),
                        RestrictedExpression::new_set(
                            permissions.iter().cloned().map(RestrictedExpression::new_string),
                        ),
                    ),
                ]),
                Default::default(),
            )
            .map_err(refused)?;
            implied = Profile { permissions, entity };
            &implied
        } else {
            profile
        };
        let mut current = principal.clone();
        current.system_permissions = profile.permissions.iter().cloned().collect();
        if principal.platform_admin {
            current.system_permissions.push("MANAGE_TENANTS".into());
        }
        let attributes = authz::user_attributes(&current);
        self.bind(
            &principal.user_id.to_string(),
            attributes,
            (profile_id, profile),
            route,
            amr,
        )
    }

    /// A guest's route request: the fixed `User` entity id, which is never a UUID and so matches
    /// no user, and the `Guest` profile's permissions (kn-dev spec p2/25 → Edge admission).
    fn guest_request(&self, profile_id: Uuid, route: &Route) -> Result<(Request, Entities), CallError> {
        let profile = self
            .profiles
            .get(&profile_id)
            .ok_or_else(|| refused("guest profile missing from current snapshot"))?;
        let permissions: Vec<String> = profile.permissions.iter().cloned().collect();
        let attributes = authz::subject_attributes(&permissions, guest::USER_TYPE, false);
        self.bind(guest::ENTITY_ID, attributes, (profile_id, profile), route, guest::AMR)
    }

    /// The bound entities and request of one `User` entity on `route`.
    fn bind(
        &self,
        user_id: &str,
        mut attributes: std::collections::HashMap<String, RestrictedExpression>,
        (profile_id, profile): (Uuid, &Profile),
        route: &Route,
        amr: &str,
    ) -> Result<(Request, Entities), CallError> {
        attributes.insert(
            "tenant".into(),
            RestrictedExpression::new_entity_uid(authz::uid("Tenant", &self.tenant.to_string()).map_err(refused)?),
        );
        attributes.insert(
            "profile".into(),
            RestrictedExpression::new_entity_uid(authz::uid("Profile", &profile_id.to_string()).map_err(refused)?),
        );
        let user_uid = authz::uid("User", user_id).map_err(refused)?;
        let route_uid = authz::uid("Route", &route.id).map_err(refused)?;
        let user = Entity::new(user_uid.clone(), attributes, Default::default()).map_err(refused)?;
        let resource =
            Entity::new(route_uid.clone(), authz::route_attributes(route), Default::default()).map_err(refused)?;
        let entities = Entities::from_entities(
            [self.tenant_entity.clone(), profile.entity.clone(), user, resource],
            Some(kn_routes::policies::schema()),
        )
        .map_err(refused)?;
        let request = Request::new(
            user_uid,
            authz::uid("Action", "route").map_err(refused)?,
            route_uid,
            Context::from_pairs([("amr".into(), RestrictedExpression::new_string(amr.to_owned()))]).map_err(refused)?,
            Some(kn_routes::policies::schema()),
        )
        .map_err(refused)?;
        Ok((request, entities))
    }
}

#[derive(Debug, Default)]
struct Entry {
    minimum: u64,
    epoch: u64,
    usable: bool,
    compiled: Option<Compiled>,
    /// `guest.enabled` of the last published document. It survives every closure, so a closed
    /// tenant that had guests answers `503` and one that had none keeps its `401` (kn-dev spec
    /// p2/25).
    guest_last_known: Option<bool>,
}

#[derive(Debug, Default)]
struct State {
    epoch: u64,
    ready: bool,
    /// A platform route-policy change is loading ([`TenantPolicies::platform_reloading`]).
    platform_reloading: bool,
    tenants: BTreeMap<Uuid, Entry>,
}

#[derive(Clone, Copy, Debug)]
struct Ticket {
    tenant: Uuid,
    follower: u64,
    local: u64,
    minimum: u64,
}

/// Tenant policy lifecycle and request gate. Retained last documents are diagnostic only.
pub struct TenantPolicies {
    core: Arc<dyn CoreApi>,
    state: RwLock<State>,
    transport: RwLock<Option<Nats>>,
    /// Woken by every publication and every follower loss: the refresh wait re-reads state.
    changed: tokio::sync::Notify,
    /// The durable heads core answered, and when ([`Self::confirm_behind`]).
    heads: std::sync::Mutex<std::collections::HashMap<Uuid, (std::time::Instant, u64)>>,
    /// Tenants whose confirmed-behind reload is running: one at a time.
    confirming: std::sync::Mutex<std::collections::HashSet<Uuid>>,
    /// Tenants whose failed reload is being retried alone ([`Self::apply_isolated`]).
    retrying: std::sync::Mutex<std::collections::HashSet<Uuid>>,
    /// Tenants whose event reload is queued or running ([`Self::apply_isolated`]), each with
    /// whether another event arrived for it since that reload began.
    coalescing: std::sync::Mutex<std::collections::HashMap<Uuid, bool>>,
    #[cfg(any(test, feature = "testing"))]
    test_connected: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for TenantPolicies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TenantPolicies").finish_non_exhaustive()
    }
}

impl TenantPolicies {
    /// Starts closed; service startup must bind its subscribed transport before loading.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            state: RwLock::new(State::default()),
            transport: RwLock::new(None),
            changed: tokio::sync::Notify::new(),
            heads: std::sync::Mutex::new(std::collections::HashMap::new()),
            confirming: std::sync::Mutex::new(std::collections::HashSet::new()),
            retrying: std::sync::Mutex::new(std::collections::HashSet::new()),
            coalescing: std::sync::Mutex::new(std::collections::HashMap::new()),
            #[cfg(any(test, feature = "testing"))]
            test_connected: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Initial lifecycle prerequisite: Core exports a usable tenant document only after
    /// its historical outbox drain and that tenant's complete bundle initialization. Check before
    /// subscribing so already-incorporated bootstrap events cannot queue behind our first
    /// reload and close admission after Ready. These documents never install or authorize;
    /// the subsequent subscribed full reload still owns all publication. Only the maximum
    /// observed revision survives as the normal invalidation watermark across retries.
    pub async fn core_initialized(&self) -> Result<(), CallError> {
        self.follower_lost();
        for tenant in self
            .core
            .tenants()
            .await?
            .into_iter()
            .filter(|tenant| tenant.is_routable())
        {
            let minimum = self
                .state
                .read()
                .map_err(refused)?
                .tenants
                .get(&tenant.id)
                .map_or(0, |entry| {
                    entry
                        .minimum
                        .max(entry.compiled.as_ref().map_or(0, |doc| doc.generation))
                });
            let document = self.core.tenant_edge_route_policies(tenant.id, minimum).await?;
            let compiled = Compiled::compile(tenant.id, document)?;
            if compiled.generation < minimum {
                return Err(refused(
                    "Core initialization reply below observed authorization revision",
                ));
            }
            // Retain only the monotonic revision, never this preflight's policies/entities.
            self.invalidate(tenant.id, compiled.generation)?;
        }
        Ok(())
    }

    /// Explicit production wiring. Rebinding closes all existing admission first.
    pub fn bind_transport(&self, nats: Nats) {
        self.follower_lost();
        if let Ok(mut transport) = self.transport.write() {
            *transport = Some(nats);
        }
    }

    /// Repository fixture transport control; no production endpoint or runtime switch exists.
    #[cfg(any(test, feature = "testing"))]
    pub fn set_test_connected(&self, connected: bool) {
        self.test_connected
            .store(connected, std::sync::atomic::Ordering::SeqCst);
        if !connected {
            self.follower_lost();
        }
    }

    fn connected(&self) -> bool {
        let Ok(transport) = self.transport.read() else {
            return false;
        };
        if let Some(nats) = &*transport {
            return nats.is_connected();
        }
        #[cfg(any(test, feature = "testing"))]
        {
            self.test_connected.load(std::sync::atomic::Ordering::SeqCst)
        }
        #[cfg(not(any(test, feature = "testing")))]
        {
            false
        }
    }

    /// Direct observed disconnect/gap/error transition, before any reload or retry await.
    pub fn follower_lost(&self) {
        if let Ok(mut state) = self.state.write() {
            state.ready = false;
            state.epoch = state.epoch.saturating_add(1);
            for entry in state.tenants.values_mut() {
                entry.usable = false;
            }
        }
        self.changed.notify_waiters();
    }

    /// Spec p2/14 → Platform route-policy change: while the platform set of a route-policy event
    /// loads, no decision can run, so requests wait as for a pending refresh. Tenant snapshots
    /// and the follower stay as they are: a tenant document does not depend on the platform set.
    pub fn platform_reloading(&self, reloading: bool) {
        if let Ok(mut state) = self.state.write() {
            state.platform_reloading = reloading;
        }
        self.changed.notify_waiters();
    }

    /// Raises the durable watermark and cancels work even when a standard config event does
    /// not yet carry the authz-generations revision. It never lowers a known minimum.
    pub fn invalidate(&self, tenant: Uuid, minimum: u64) -> Result<(), CallError> {
        if tenant.is_nil() || minimum > MAX_GENERATION {
            self.follower_lost();
            return Err(refused("invalid authorization invalidation"));
        }
        let mut state = self.state.write().map_err(refused)?;
        let entry = state.tenants.entry(tenant).or_default();
        entry.minimum = entry.minimum.max(minimum);
        // A revision the installed document already covers needs no refresh: closing the
        // snapshot for it would deny requests until a refetch of the same document returns,
        // and a stream of events would keep an in-flight refetch from ever publishing. The
        // publish guard compares the document's generation to the watermark, so a reply that
        // is behind is still refused without a new epoch. An event without a revision cannot
        // be compared, and stays closed until refreshed.
        let covered = minimum > 0
            && entry
                .compiled
                .as_ref()
                .is_some_and(|doc| doc.generation >= entry.minimum);
        if !covered {
            if minimum == 0 {
                entry.epoch = entry.epoch.saturating_add(1);
            }
            entry.usable = false;
        }
        Ok(())
    }

    fn begin(&self, tenant: Uuid) -> Result<Ticket, CallError> {
        let state = self.state.read().map_err(refused)?;
        let entry = state
            .tenants
            .get(&tenant)
            .ok_or_else(|| refused("tenant policy not invalidated"))?;
        if !state.ready || state.epoch == u64::MAX || entry.epoch == u64::MAX {
            return Err(refused("tenant policy follower unavailable"));
        }
        Ok(Ticket {
            tenant,
            follower: state.epoch,
            local: entry.epoch,
            minimum: entry.minimum,
        })
    }

    fn publish(&self, ticket: Ticket, compiled: Compiled) -> bool {
        let Ok(mut state) = self.state.write() else {
            return false;
        };
        if !state.ready || state.epoch != ticket.follower {
            return false;
        }
        let Some(entry) = state.tenants.get_mut(&ticket.tenant) else {
            return false;
        };
        if entry.epoch != ticket.local
            || compiled.tenant != ticket.tenant
            || compiled.generation < ticket.minimum.max(entry.minimum)
            || entry
                .compiled
                .as_ref()
                .is_some_and(|old| compiled.generation < old.generation)
        {
            return false;
        }
        entry.guest_last_known = Some(compiled.guest.is_some());
        entry.compiled = Some(compiled);
        entry.usable = true;
        drop(state);
        self.changed.notify_waiters();
        true
    }

    /// Startup/reload only. Checks connected transport on both sides of the authoritative
    /// tenant-list read; a loss during the await makes the recovery ticket obsolete.
    ///
    /// A tenant whose reload fails while this recovery still owns the follower stays closed and
    /// is retried alone, and the remaining tenants still load: the backstop calls this, and a
    /// failed backstop closes the whole follower until its retry (`events.subscribe.retry-ms`). One
    /// tenant's transient answer, such as a replica that has not yet reached a watermark another
    /// replica's event raised, must not close every tenant for that long.
    ///
    /// Tenants load [`LOAD_CONCURRENCY`] at a time, so the replica reopens after the slowest
    /// few fetches, not after the sum of all of them.
    pub async fn load_all(self: &Arc<Self>) -> Result<(), CallError> {
        self.follower_lost();
        let epoch = self.state.read().map_err(refused)?.epoch;
        if !self.connected() || epoch == u64::MAX {
            return Err(refused("tenant policy transport disconnected"));
        }
        let tenants = self.core.tenants().await?;
        if !self.connected() {
            return Err(refused("tenant policy transport disconnected"));
        }
        {
            let mut state = self.state.write().map_err(refused)?;
            if state.epoch != epoch {
                return Err(refused("obsolete tenant policy recovery"));
            }
            state.ready = true;
        }
        let mut loads = futures::stream::iter(tenants.into_iter().filter(|tenant| tenant.is_routable()))
            .map(|tenant| async move { (tenant.id, self.reload(tenant.id).await) })
            .buffer_unordered(LOAD_CONCURRENCY);
        while let Some((tenant, answer)) = loads.next().await {
            if let Err(error) = answer {
                if !self.owns_recovery(epoch) {
                    return Err(error);
                }
                tracing::warn!(%tenant, %error, "tenant policy load failed; retrying this tenant alone");
                self.retry_alone(tenant);
            }
        }
        Ok(())
    }

    /// The recovery that began at follower `epoch` still owns the follower: the transport is
    /// connected, the follower is ready and no loss has started a newer recovery since.
    fn owns_recovery(&self, epoch: u64) -> bool {
        self.connected() && self.state.read().is_ok_and(|state| state.ready && state.epoch == epoch)
    }

    /// Config lifecycle only; requests never fetch a tenant document or user policy.
    pub async fn reload(&self, tenant: Uuid) -> Result<(), CallError> {
        if !self.connected() {
            self.follower_lost();
            return Err(refused("tenant policy transport disconnected"));
        }
        // The event's own `observe` closed the snapshot for what it reported; a reload only
        // makes sure the tenant has an entry to fetch into.
        self.state.write().map_err(refused)?.tenants.entry(tenant).or_default();
        let ticket = self.begin(tenant)?;
        let doc = match self.core.tenant_edge_route_policies(tenant, ticket.minimum).await {
            Ok(doc) => doc,
            Err(error) => return Err(self.close_after_failed_reload(tenant, error)),
        };
        let compiled = match Compiled::compile(tenant, doc) {
            Ok(compiled) => compiled,
            Err(error) => return Err(self.close_after_failed_reload(tenant, error)),
        };
        if !self.connected() {
            self.follower_lost();
            return Err(refused("tenant policy transport disconnected"));
        }
        if !self.publish(ticket, compiled) {
            return Err(refused("obsolete or below-watermark tenant policy reply"));
        }
        Ok(())
    }

    /// A reload that could not fetch or accept a document leaves the tenant closed, whatever the
    /// snapshot held before: a failed refresh is never a reason to keep deciding on old policy.
    fn close_after_failed_reload(&self, tenant: Uuid, error: CallError) -> CallError {
        if let Ok(mut state) = self.state.write()
            && let Some(entry) = state.tenants.get_mut(&tenant)
        {
            entry.epoch = entry.epoch.saturating_add(1);
            entry.usable = false;
        }
        error
    }

    /// Synchronous pre-handler invalidation. Malformed notifications close all admission.
    pub fn observe(&self, delivery: &ConfigDelivery) -> Result<(), CallError> {
        if delivery.is_reloaded() {
            self.follower_lost();
            return Ok(());
        }
        match target(delivery) {
            Ok(Some((tenant, minimum))) => self.invalidate(tenant, minimum),
            Ok(None) => Ok(()),
            Err(error) => {
                self.follower_lost();
                Err(error)
            }
        }
    }

    /// Revalidates the event independently because the shared dispatcher continues after a
    /// failed earlier handler. Unknown/deleted/inactive tenants stay closed.
    pub async fn apply(self: &Arc<Self>, delivery: &ConfigDelivery) -> Result<(), CallError> {
        if delivery.is_reloaded() {
            return self.load_all().await;
        }
        let Some((tenant, _)) = target(delivery).inspect_err(|_| self.follower_lost())? else {
            return Ok(());
        };
        match self.core.tenant(tenant).await {
            Ok(tenant) if tenant.is_routable() => self.reload(tenant.id).await,
            Ok(_) | Err(CallError::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// [`Self::apply`] for the config dispatcher. A tenant's event does not wait for its reload:
    /// the event's own [`Self::observe`] already closed the snapshot, so the reload only reopens
    /// it, and it runs beside the follower, one per tenant at a time. Events for a tenant whose
    /// reload is queued or running fold into one more reload after it. Without this, a burst of
    /// row events (provisioning a tenant emits about a thousand for the inputs this follower reads,
    /// two core calls each) holds every later event behind it: another tenant's revocation or a
    /// new install's module routes (kn-dev spec p4/06 C8) wait for the whole burst.
    ///
    /// A reload that fails for one tenant while the follower is still connected and ready leaves
    /// that tenant closed (it is, since the failure) and retries it alone, instead of failing the
    /// delivery: a failed delivery recreates the config consumer and reloads every tenant, which
    /// closes the whole replica for seconds and, under a stream of events, again and again. A
    /// disconnected or resynchronizing follower fails the delivery at once, as before; a `reloaded`
    /// delivery and an event that names no tenant run [`Self::apply`] inline.
    pub async fn apply_isolated(self: &Arc<Self>, delivery: &ConfigDelivery) -> Result<(), CallError> {
        let Some((tenant, _)) = (if delivery.is_reloaded() {
            None
        } else {
            target(delivery).ok().flatten()
        }) else {
            return self.apply(delivery).await;
        };
        if !self.connected() {
            self.follower_lost();
            return Err(refused("tenant policy transport disconnected"));
        }
        if !self.is_ready() {
            return Err(refused("tenant policy follower unavailable"));
        }
        self.schedule_reload(tenant);
        Ok(())
    }

    /// Queues `tenant`'s event reload, or marks the queued one to run once more.
    fn schedule_reload(self: &Arc<Self>, tenant: Uuid) {
        {
            let mut queued = self
                .coalescing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(again) = queued.get_mut(&tenant) {
                *again = true;
                return;
            }
            queued.insert(tenant, false);
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let result = this.reload_routable(tenant).await;
                let rerun = {
                    let mut queued = this
                        .coalescing
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match queued.get_mut(&tenant) {
                        Some(again) if *again => {
                            *again = false;
                            true
                        }
                        _ => {
                            queued.remove(&tenant);
                            false
                        }
                    }
                };
                // An event that arrived meanwhile made this reply obsolete or behind: fetch again.
                if rerun {
                    continue;
                }
                if let Err(error) = result
                    && this.connected()
                    && this.is_ready()
                {
                    tracing::warn!(%tenant, %error, "tenant policy reload failed; retrying this tenant alone");
                    this.retry_alone(tenant);
                }
                return;
            }
        });
    }

    /// [`Self::apply`]'s lookup and reload for one tenant: an unknown or unroutable tenant stays
    /// closed.
    async fn reload_routable(&self, tenant: Uuid) -> Result<(), CallError> {
        match self.core.tenant(tenant).await {
            Ok(row) if row.is_routable() => self.reload(row.id).await,
            Ok(_) | Err(CallError::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn is_ready(&self) -> bool {
        self.state.read().is_ok_and(|state| state.ready)
    }

    /// One retry task per tenant: it backs off, stops as soon as the tenant needs no refresh or
    /// the follower is no longer ready (a resynchronization then owns it), and gives up into the
    /// whole-follower resynchronization after [`RETRY_ATTEMPTS`].
    fn retry_alone(self: &Arc<Self>, tenant: Uuid) {
        if !self.retrying.lock().is_ok_and(|mut set| set.insert(tenant)) {
            return;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut delay = RETRY_FIRST;
            for _ in 0..RETRY_ATTEMPTS {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(RETRY_LAST);
                if !this.connected() || !this.is_ready() || !this.refresh_pending_entry(tenant) {
                    this.finish_retry(tenant);
                    return;
                }
                match this.core.tenant(tenant).await {
                    Ok(row) if row.is_routable() => {
                        if this.reload(tenant).await.is_ok() {
                            this.finish_retry(tenant);
                            return;
                        }
                    }
                    Ok(_) | Err(CallError::NotFound) => {
                        this.finish_retry(tenant);
                        return;
                    }
                    Err(_) => {}
                }
            }
            this.finish_retry(tenant);
            this.follower_lost();
        });
    }

    fn finish_retry(&self, tenant: Uuid) {
        if let Ok(mut set) = self.retrying.lock() {
            set.remove(&tenant);
        }
    }

    /// The entry is closed or behind its watermark (as [`Self::refresh_pending`], without the
    /// transport and readiness conditions the retry checks itself).
    fn refresh_pending_entry(&self, tenant: Uuid) -> bool {
        self.state.read().is_ok_and(|state| {
            state.tenants.get(&tenant).is_some_and(|entry| {
                !entry.usable || entry.compiled.as_ref().is_none_or(|doc| doc.generation < entry.minimum)
            })
        })
    }

    /// True while the tenant's snapshot is closed only because a refresh is pending: the transport
    /// is connected and either the follower is resynchronizing (not ready: one failed reload
    /// recreates the config consumer and reloads every tenant, a few seconds), a platform set is
    /// loading, or the entry is known and not usable or below its minimum. Every other state
    /// answers at once through [`Self::check`], including a disconnected transport.
    pub(crate) fn refresh_pending(&self, tenant: Uuid) -> bool {
        if !self.connected() {
            return false;
        }
        let Ok(state) = self.state.read() else {
            return false;
        };
        !state.ready
            || state.platform_reloading
            || state.tenants.get(&tenant).is_some_and(|entry| {
                !entry.usable || entry.compiled.as_ref().is_none_or(|doc| doc.generation < entry.minimum)
            })
    }

    /// Spec p2/14 → convergence window. Waits at most `wait` for the pending refresh of
    /// `tenant` to publish, then returns so the unchanged [`Self::check`] decides on the
    /// published snapshot. It fetches nothing and serves no old snapshot. Expiry while the
    /// refresh is still pending is `503` with `Retry-After`, never `403` and never an allow.
    pub async fn settled(&self, tenant: Uuid, wait: Duration) -> Result<(), EdgeError> {
        if wait.is_zero() {
            return Ok(());
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.refresh_pending(tenant) {
                return Ok(());
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return if self.refresh_pending(tenant) {
                    Err(EdgeError::ServiceUnavailable { retry_after: Some(1) })
                } else {
                    Ok(())
                };
            }
        }
    }

    /// Spec p2/14 → Read-your-writes across replicas: asked before a route check answers a deny.
    /// Core's durable head (shared per tenant for 100 ms) is compared with the installed
    /// generation. Behind: the tenant is closed to the head, a reload is started (one at a time)
    /// and `true` answers that the caller must wait for the publication and decide again. At or
    /// past it, no head, a disconnected transport or a failed call: `false`, and the deny stands.
    /// Nothing here allows anything: the only way to an allow is a newer published snapshot run
    /// through the unchanged check.
    pub async fn confirm_behind(&self, tenant: Uuid) -> bool {
        const SHARED_FOR: Duration = Duration::from_millis(100);
        if !self.connected() {
            return false;
        }
        let cached = self.heads.lock().ok().and_then(|heads| {
            heads
                .get(&tenant)
                .filter(|(at, _)| at.elapsed() < SHARED_FOR)
                .map(|(_, head)| *head)
        });
        let head = match cached {
            Some(head) => head,
            None => {
                let Ok(head) = self.core.authz_head(tenant).await else {
                    return false;
                };
                if let Ok(mut heads) = self.heads.lock() {
                    heads.retain(|_, (at, _)| at.elapsed() < SHARED_FOR);
                    if heads.len() < 4096 {
                        heads.insert(tenant, (std::time::Instant::now(), head));
                    }
                }
                head
            }
        };
        if head > MAX_GENERATION || self.version(tenant).is_some_and(|(installed, _)| installed >= head) {
            return false;
        }
        // Already closed to this revision: a second invalidation would cancel the reload that is
        // publishing it, and every concurrent deny would do it again.
        let closed = self
            .state
            .read()
            .ok()
            .and_then(|state| state.tenants.get(&tenant).map(|entry| entry.minimum))
            .unwrap_or(0);
        if closed < head && self.invalidate(tenant, head).is_err() {
            return false;
        }
        let first = self.confirming.lock().is_ok_and(|mut running| running.insert(tenant));
        if first {
            // Best effort: a refused or late reply leaves the tenant closed for the event that
            // is on its way, and the caller's wait then ends in a 503, never a 403.
            let _ = self.reload(tenant).await;
            if let Ok(mut running) = self.confirming.lock() {
                running.remove(&tenant);
            }
        }
        true
    }

    /// Both policy sets use the same bound entities and current profile grant names. The
    /// principal cache contributes identity/status and the separate trusted admin fact only.
    ///
    /// Only a usable, current snapshot decides: a deny there is `403`. A snapshot that cannot
    /// decide now (transport disconnected, follower resynchronizing, entry or document not loaded,
    /// closed or below its minimum, the platform set closed) is [`EdgeError::PolicyUnavailable`],
    /// `503` with `Retry-After: 1`: fail closed, but a client retries a convergence instead of
    /// taking it for a denial (kn-dev spec p2/14 → Convergence window).
    pub fn check(&self, platform: &Policies, route: &Route, principal: &Principal, amr: &str) -> Result<(), EdgeError> {
        self.decide(platform, route, principal, amr, false)
    }

    /// The route check of a delegated token (kn-dev spec p5/01 C11, C14): both sides of
    /// [`authz::delegated_sides`] must permit, each an ordinary decision of both policy sets in
    /// the context `{amr: "delegated"}`, so every rule written `amr != "oidc"` (`session-only`,
    /// `credential-issuance`) refuses it. The caller's side first: its denial names the caller's
    /// missing permission. `API_ACCESS` holds on the delegation side always.
    pub fn check_delegated(
        &self,
        platform: &Policies,
        route: &Route,
        caller: &Principal,
        actor: &Principal,
    ) -> Result<(), EdgeError> {
        let (caller_side, delegation_side) = authz::delegated_sides(caller, actor)?;
        let amr = crate::assertion::AMR_DELEGATED;
        self.decide(platform, route, &caller_side, amr, false)?;
        self.decide(platform, route, &delegation_side, amr, true)
    }

    fn decide(
        &self,
        platform: &Policies,
        route: &Route,
        principal: &Principal,
        amr: &str,
        grant_set: bool,
    ) -> Result<(), EdgeError> {
        let refused = |reason: &str| {
            audit::authz_error(&route.id, reason);
            EdgeError::AccessDenied
        };
        let unavailable = |reason: &str| {
            audit::authz_error(&route.id, reason);
            EdgeError::PolicyUnavailable
        };
        if !self.connected() {
            return Err(unavailable("tenant policy transport disconnected"));
        }
        let state = self
            .state
            .read()
            .map_err(|_| unavailable("tenant policy state lock unavailable"))?;
        let entry = state
            .tenants
            .get(&principal.tenant_id)
            .ok_or_else(|| unavailable("tenant policy entry missing"))?;
        let compiled = entry
            .compiled
            .as_ref()
            .ok_or_else(|| unavailable("tenant policy snapshot missing"))?;
        if !state.ready || !entry.usable || compiled.generation < entry.minimum {
            return Err(unavailable(&format!(
                "tenant policy snapshot unusable: ready={}, usable={}, installed={}, minimum={}, tenant_epoch={}, follower_epoch={}",
                state.ready, entry.usable, compiled.generation, entry.minimum, entry.epoch, state.epoch
            )));
        }
        if principal.status != "ACTIVE" {
            return Err(refused("tenant policy principal inactive"));
        }
        let profile = principal
            .profile_id
            .and_then(|id| compiled.profiles.get(&id))
            .ok_or_else(|| refused("tenant policy current principal profile missing"))?;
        if !grant_set && !profile.permissions.contains(API_ACCESS) {
            return Err(EdgeError::InsufficientPermissions(API_ACCESS.into()));
        }
        let (request, entities) = compiled
            .request(principal, route, amr, grant_set)
            .map_err(|_| refused("tenant policy request binding refused"))?;
        let platform_result = platform
            .with_set(|set| authz::evaluate_request(set, &request, &entities))
            .ok_or_else(|| unavailable("platform route policy snapshot unavailable"))?;
        authz::verdict_result(route, platform_result, || platform.fingerprint())?;
        authz::verdict_result(
            route,
            authz::evaluate_request(&compiled.policies, &request, &entities),
            || format!("tenant:{}", compiled.input_hash),
        )
    }

    /// Guest admission's snapshot steps, for a request with no credential on a `guest` route
    /// (kn-dev spec p2/25 → Edge admission, steps 1–3). It never waits and never calls core: an
    /// unauthenticated flood must hold no connection open and drive no `authz-head` call, and a
    /// grant that has not arrived yet refuses, the safe direction.
    pub fn guest_gate(&self, platform: &Policies, route: &Route, tenant: Uuid) -> GuestGate {
        let media = kn_routes::guest_media_operation(route).is_some();
        let connected = self.connected();
        let Ok(state) = self.state.read() else {
            return if media { GuestGate::Closed } else { GuestGate::Refuse };
        };
        let entry = state.tenants.get(&tenant);
        let closed = if media || entry.and_then(|entry| entry.guest_last_known) == Some(true) {
            GuestGate::Closed
        } else {
            GuestGate::Refuse
        };
        let Some((entry, compiled)) = entry.and_then(|entry| Some((entry, entry.compiled.as_ref()?))) else {
            return closed;
        };
        if !connected
            || !state.ready
            || state.platform_reloading
            || !entry.usable
            || compiled.generation < entry.minimum
        {
            return closed;
        }
        let Some(profile) = compiled.guest else {
            return GuestGate::Refuse;
        };
        if !compiled
            .profiles
            .get(&profile)
            .is_some_and(|profile| profile.permissions.contains("API_ACCESS"))
        {
            return GuestGate::Refuse;
        }
        let Ok((request, entities)) = compiled.guest_request(profile, route) else {
            audit::authz_error(&route.id, "guest request binding refused");
            return GuestGate::Refuse;
        };
        let Some(platform_verdict) = platform.with_set(|set| authz::evaluate_request(set, &request, &entities)) else {
            return GuestGate::Closed;
        };
        let decided = authz::verdict_result(route, platform_verdict, || platform.fingerprint()).and_then(|()| {
            authz::verdict_result(
                route,
                authz::evaluate_request(&compiled.policies, &request, &entities),
                || format!("tenant:{}", compiled.input_hash),
            )
        });
        match decided {
            Ok(()) => GuestGate::Admit,
            Err(_) => GuestGate::Refuse,
        }
    }

    /// The tenant's module routes for step 7's match (kn-dev spec p4/06 C9), from the last
    /// document this replica loaded. `None`: no document was ever loaded here.
    ///
    /// It never waits and never calls core, and it answers from a closed snapshot too: the
    /// match only picks the route. A `required` route is then decided by [`Self::check`], which
    /// needs a usable snapshot, and core reads the install again before it calls the module, so
    /// a set that lags a disable admits nothing. An anonymous caller, who never drives a
    /// refresh, may meet the old set until the reload (spec C6).
    pub fn module_routes(&self, tenant: Uuid) -> Option<ModuleRoutes> {
        let state = self.state.read().ok()?;
        let compiled = state.tenants.get(&tenant)?.compiled.as_ref()?;
        Some(compiled.modules.clone())
    }

    /// Diagnostic generation/fingerprint; it cannot authorize or expose a policy handle.
    pub fn version(&self, tenant: Uuid) -> Option<(u64, String)> {
        let state = self.state.read().ok()?;
        let entry = state.tenants.get(&tenant)?;
        entry
            .compiled
            .as_ref()
            .map(|compiled| (compiled.generation, compiled.input_hash.clone()))
    }
}

fn target(delivery: &ConfigDelivery) -> Result<Option<(Uuid, u64)>, CallError> {
    let Some(change) = delivery.changed() else {
        return Ok(None);
    };
    if change.collection == "tenants" {
        if change.record_id.is_nil()
            || delivery
                .tenant()
                .is_some_and(|bound| bound.as_uuid() != change.record_id)
        {
            return Err(refused("invalid tenant lifecycle binding"));
        }
        return Ok(Some((change.record_id, 0)));
    }
    if change.collection == AUTHZ_GENERATIONS {
        let tenant = delivery
            .tenant()
            .ok_or_else(|| refused("authorization revision has no tenant"))?
            .as_uuid();
        let minimum = change
            .version
            .and_then(|version| u64::try_from(version).ok())
            .filter(|version| *version <= MAX_GENERATION)
            .ok_or_else(|| refused("authorization revision missing/out of bounds"))?;
        if tenant != change.record_id {
            return Err(refused("authorization revision tenant mismatch"));
        }
        return Ok(Some((tenant, minimum)));
    }
    if INPUT_NAMES.contains(&change.collection.as_str()) {
        return Ok(Some((
            delivery
                .tenant()
                .ok_or_else(|| refused("authorization input has no tenant"))?
                .as_uuid(),
            0,
        )));
    }
    Ok(None)
}

/// Repository-only Core document fixture. Production documents are generated solely by Core.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn test_document(
    tenant: Uuid,
    generation: u64,
    profiles: BTreeMap<Uuid, BTreeSet<String>>,
) -> TenantPolicyDoc {
    let policies = format!(
        r#"permit(principal, action == Action::"route", resource) when {{
        principal has tenant && principal.tenant == Tenant::"{tenant}" && principal has profile &&
        principal.profile.tenant == principal.tenant && principal.profile.permissions.contains("API_ACCESS") &&
        (if resource has permission then (if resource.permission == "MANAGE_TENANTS" then principal.platformAdmin else principal.profile.permissions.contains(resource.permission)) else true)
    }};"#
    );
    let mut entities = vec![serde_json::json!({"uid":{"type":"Tenant","id":tenant},"attrs":{},"parents":[]})];
    entities.extend(profiles.into_iter().map(|(id, permissions)| serde_json::json!({
        "uid":{"type":"Profile","id":id},"attrs":{"tenant":{"__entity":{"type":"Tenant","id":tenant}},"permissions":permissions},"parents":[]
    })));
    TenantPolicyDoc {
        tenant_id: tenant,
        generation,
        input_hash: format!("{generation:064x}"),
        schema: kn_routes::policies::SCHEMA_TEXT.into(),
        policies,
        entities: Value::Array(entities),
        guest: None,
        module_routes: None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::testing::{self, FakeCore};

    #[tokio::test]
    async fn closed_admission_logs_bounded_state_without_principal_or_policy_contents() {
        let fixture = Fixture::new().await;
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(5, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(fixture.policies.version(fixture.tenant).unwrap().0, 5);
        assert_eq!(fixture.check(), Ok(()));
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        let logs = testing::capture_logs(|| {
            assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
        });
        assert!(logs.contains("authz.error"));
        assert!(logs.contains("tenant policy snapshot unusable"));
        assert!(logs.contains("installed=5, minimum=6"));
        for excluded in [
            fixture.tenant.to_string(),
            fixture.profile.to_string(),
            fixture.principal.user_id.to_string(),
            "SYNTHETIC_ROUTE".into(),
            "permit(".into(),
        ] {
            assert!(!logs.contains(&excluded));
        }
        fixture.policies.set_test_connected(false);
        let logs = testing::capture_logs(|| {
            assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
        });
        assert!(logs.contains("tenant policy transport disconnected"));
    }

    #[tokio::test]
    async fn empty_core_preflight_never_admits_a_future_tenant_before_its_lifecycle_load() {
        let core = Arc::new(FakeCore::default());
        let policies = Arc::new(TenantPolicies::new(core.clone()));
        policies.set_test_connected(true);
        policies.core_initialized().await.unwrap();
        policies.load_all().await.unwrap();
        let tenant = core.add_tenant("future", "ACTIVE");
        let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        let principal = core.bound_principal(tenant, user).await.unwrap();
        let platform = Policies::new(core);
        platform.load().await.unwrap();
        let route = testing::route("core.api", "/api/**");
        assert!(policies.check(&platform, &route, &principal, "oidc").is_err());
        policies
            .apply(&kn_nats::testing::config_delivery(
                "tenants",
                None,
                tenant,
                kn_nats::config::ConfigChange::Created,
            ))
            .await
            .unwrap();
        assert_eq!(policies.check(&platform, &route, &principal, "oidc"), Ok(()));
    }

    #[tokio::test]
    async fn refused_core_preflight_keeps_prior_documents_unusable() {
        let fixture = Fixture::new().await;
        let mut refused = fixture.doc(2, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        refused.input_hash = "invalid".into();
        fixture.core.set_tenant_policy_document(fixture.tenant, refused);
        assert!(fixture.policies.core_initialized().await.is_err());
        assert!(
            fixture.check().is_err(),
            "preflight cannot reopen the retained old snapshot"
        );
    }

    #[tokio::test]
    async fn preflight_revision_survives_retry_and_rejects_older_then_installs_only_current_revocation() {
        let fixture = Fixture::new().await;
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(5, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        fixture.policies.core_initialized().await.unwrap();
        assert!(fixture.check().is_err(), "preflight never opens admission");
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(4, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        assert!(
            fixture.policies.core_initialized().await.is_err(),
            "retry must request the observed minimum"
        );
        fixture.policies.load_all().await.unwrap();
        assert!(
            fixture.check().is_err(),
            "the subscribed load cannot go backwards either: the tenant stays closed"
        );
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(6, &[]));
        fixture.policies.load_all().await.unwrap();
        assert_eq!(fixture.policies.version(fixture.tenant).unwrap().0, 6);
        assert_eq!(
            fixture.check(),
            Err(EdgeError::InsufficientPermissions("API_ACCESS".into()))
        );
    }

    /// Gate p2-b10, split topology: an event raised a tenant's watermark from one core replica
    /// while the backstop's reload read the other, still behind it. The refused reply failed the
    /// whole reload, the backstop's failure closed the follower, and every tenant answered `503`
    /// until the next backstop, ten minutes later.
    #[tokio::test]
    async fn a_tenant_behind_its_watermark_during_the_backstop_closes_only_itself_until_retried() {
        let fixture = Fixture::new().await;
        let other = fixture.core.add_tenant("globex", "ACTIVE");
        let user = fixture.core.add_principal(other, "ACTIVE", &["API_ACCESS"]);
        let other_principal = fixture.core.bound_principal(other, user).await.unwrap();
        let api = testing::route("core.api", "/api/**");
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(4, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        fixture.policies.invalidate(fixture.tenant, 5).unwrap();

        fixture.policies.load_all().await.unwrap();
        assert!(fixture.check().is_err(), "the tenant behind its watermark stays closed");
        assert_eq!(
            fixture
                .policies
                .check(&fixture.platform, &api, &other_principal, "oidc"),
            Ok(()),
            "a tenant after the refused one still loads"
        );
        assert!(
            fixture.policies.refresh_pending(fixture.tenant),
            "a refresh is pending, not a deny"
        );

        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(5, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        fixture
            .policies
            .settled(fixture.tenant, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(fixture.policies.version(fixture.tenant).unwrap().0, 5);
        assert_eq!(fixture.check(), Ok(()), "the retry reopens it without a backstop");
    }

    #[tokio::test]
    async fn a_deny_at_the_head_is_instant_and_asks_core_once_per_hundred_milliseconds() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.core.set_authz_head(fixture.tenant, 5);
        assert!(!fixture.policies.confirm_behind(fixture.tenant).await);
        assert!(!fixture.policies.confirm_behind(fixture.tenant).await);
        assert_eq!(fixture.core.authz_head_calls(), 1, "shared for 100 ms");
        assert_eq!(
            fixture.policies.version(fixture.tenant).unwrap().0,
            5,
            "nothing reloaded"
        );
    }

    #[tokio::test]
    async fn a_deny_behind_the_head_refreshes_and_is_decided_on_the_published_snapshot() {
        let fixture = Fixture::new().await;
        // Installed generation 5 lacks the route's permission; another replica granted it at 7.
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(5, &["API_ACCESS"]));
        fixture.policies.load_all().await.unwrap();
        assert!(fixture.check().is_err(), "the stale snapshot denies");
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(7, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        fixture.core.set_authz_head(fixture.tenant, 7);
        assert!(fixture.policies.confirm_behind(fixture.tenant).await, "behind the head");
        fixture
            .policies
            .settled(fixture.tenant, std::time::Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(fixture.policies.version(fixture.tenant).unwrap().0, 7);
        assert_eq!(fixture.check(), Ok(()), "decided on the published snapshot");
    }

    #[tokio::test]
    async fn a_failed_head_call_or_a_disconnected_transport_keeps_the_deny() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        assert!(
            !fixture.policies.confirm_behind(fixture.tenant).await,
            "no head answered: the deny stands"
        );
        fixture.core.set_authz_head(fixture.tenant, 9);
        fixture.policies.set_test_connected(false);
        assert!(!fixture.policies.confirm_behind(fixture.tenant).await);
        assert_eq!(
            fixture.core.authz_head_calls(),
            1,
            "a disconnected transport asks nothing"
        );
    }

    /// Phase 5 gate diagnostic 3 (all-in-one): after a NATS reconnect the follower reloaded
    /// eleven tenants one after another, about a second each on a loaded core, and every
    /// request in that window waited on `settled` past its five-second budget.
    #[tokio::test(start_paused = true)]
    async fn a_full_reload_fetches_tenants_concurrently_within_its_bound() {
        let core = Arc::new(FakeCore::default());
        let tenants: Vec<Uuid> = (0..20).map(|n| core.add_tenant(&format!("t{n}"), "ACTIVE")).collect();
        let policies = Arc::new(TenantPolicies::new(core.clone()));
        policies.set_test_connected(true);
        core.delay_tenant_policies(Duration::from_secs(1));
        let started = tokio::time::Instant::now();
        policies.load_all().await.unwrap();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(11), "20 one-second fetches took {took:?}");
        assert_eq!(core.tenant_policy_calls(), tenants.len());
        assert!(core.tenant_policy_peak() > 1, "the fetches overlap");
        assert!(took >= Duration::from_secs(10), "at most two at once: {took:?}");
        assert!(
            core.tenant_policy_peak() <= LOAD_CONCURRENCY,
            "at most {LOAD_CONCURRENCY} at once"
        );
        for tenant in tenants {
            assert!(policies.version(tenant).is_some(), "every tenant loaded");
        }
    }

    struct Fixture {
        core: Arc<FakeCore>,
        tenant: Uuid,
        profile: Uuid,
        principal: Principal,
        platform: Policies,
        policies: Arc<TenantPolicies>,
        route: Route,
    }

    impl Fixture {
        async fn new() -> Self {
            let core = Arc::new(FakeCore::default());
            let tenant = core.add_tenant("acme", "ACTIVE");
            let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS", "SYNTHETIC_ROUTE"]);
            let principal = core.bound_principal(tenant, user).await.unwrap();
            let profile = principal.profile_id.unwrap();
            let platform = Policies::new(core.clone());
            platform.load().await.unwrap();
            let policies = Arc::new(TenantPolicies::new(core.clone()));
            policies.set_test_connected(true);
            policies.load_all().await.unwrap();
            let mut route = testing::route("synthetic.permission", "/api/**");
            route.permission = Some("SYNTHETIC_ROUTE".into());
            Self {
                core,
                tenant,
                profile,
                principal,
                platform,
                policies,
                route,
            }
        }
        fn doc(&self, generation: u64, names: &[&str]) -> TenantPolicyDoc {
            test_document(
                self.tenant,
                generation,
                BTreeMap::from([(self.profile, names.iter().map(|name| (*name).into()).collect())]),
            )
        }
        fn check(&self) -> Result<(), EdgeError> {
            self.policies
                .check(&self.platform, &self.route, &self.principal, "oidc")
        }
    }

    async fn warm(fixture: &Fixture, generation: u64) {
        fixture.core.set_tenant_policy_document(
            fixture.tenant,
            fixture.doc(generation, &["API_ACCESS", "SYNTHETIC_ROUTE"]),
        );
        fixture.policies.reload(fixture.tenant).await.unwrap();
    }

    /// Spec p2/14 → Convergence window: a check that cannot decide answers what a retryable
    /// outage answers (`503`, `Retry-After: 1`), never the `403` of a decision.
    fn undecided(answer: Result<(), EdgeError>, state: &str) {
        assert_eq!(answer, Err(EdgeError::PolicyUnavailable), "{state}");
        let reply = crate::errors::render(&EdgeError::PolicyUnavailable, "rid", "/acme/api/users", true);
        assert_eq!(reply.status.as_u16(), 503, "{state}");
        assert_eq!(reply.headers[http::header::RETRY_AFTER], "1", "{state}");
    }

    #[tokio::test]
    async fn a_disconnected_transport_is_503_not_403() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.set_test_connected(false);
        undecided(fixture.check(), "transport disconnected");
    }

    #[tokio::test]
    async fn a_resynchronizing_follower_is_503_not_403() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.follower_lost();
        undecided(fixture.check(), "follower not ready");
    }

    #[tokio::test]
    async fn a_closed_behind_or_failed_snapshot_is_503_not_403() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 0).unwrap();
        undecided(fixture.check(), "closed by an event without a revision");
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        undecided(fixture.check(), "below its minimum");
        let mut refused = fixture.doc(6, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        refused.input_hash = "invalid".into();
        fixture.core.set_tenant_policy_document(fixture.tenant, refused);
        assert!(fixture.policies.reload(fixture.tenant).await.is_err());
        undecided(fixture.check(), "a failed reload");
    }

    #[tokio::test]
    async fn a_tenant_not_loaded_here_is_503_not_403() {
        let fixture = Fixture::new().await;
        let other = fixture.core.add_tenant("beta", "ACTIVE");
        let user = fixture
            .core
            .add_principal(other, "ACTIVE", &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        let principal = fixture.core.bound_principal(other, user).await.unwrap();
        let check = || {
            fixture
                .policies
                .check(&fixture.platform, &fixture.route, &principal, "oidc")
        };
        undecided(check(), "no entry: the tenant was created after the last load");
        fixture.policies.invalidate(other, 0).unwrap();
        undecided(check(), "an entry with no published document");
    }

    #[tokio::test]
    async fn a_closed_platform_set_is_503_not_403() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.core.set_policies(2, "not cedar");
        assert!(
            fixture
                .platform
                .apply(&kn_nats::testing::reloaded_delivery())
                .await
                .is_err()
        );
        undecided(fixture.check(), "the platform set is closed");
    }

    /// The other side: on a usable, current snapshot every refusal is a `403`.
    #[tokio::test]
    async fn only_a_usable_snapshot_answers_403() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        assert_eq!(fixture.check(), Ok(()));
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(6, &["API_ACCESS"]));
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(
            fixture.check(),
            Err(EdgeError::InsufficientPermissions("SYNTHETIC_ROUTE".into())),
            "a revoked grant"
        );
        let mut moved = fixture.principal.clone();
        moved.profile_id = Some(Uuid::now_v7());
        assert_eq!(
            fixture
                .policies
                .check(&fixture.platform, &fixture.route, &moved, "oidc"),
            Err(EdgeError::AccessDenied),
            "a profile the current snapshot does not hold"
        );
        let mut inactive = fixture.principal.clone();
        inactive.status = "SUSPENDED".into();
        assert_eq!(
            fixture
                .policies
                .check(&fixture.platform, &fixture.route, &inactive, "oidc"),
            Err(EdgeError::AccessDenied),
            "an inactive principal"
        );
        for error in [
            EdgeError::InsufficientPermissions("SYNTHETIC_ROUTE".into()),
            EdgeError::AccessDenied,
        ] {
            assert_eq!(
                crate::errors::render(&error, "rid", "/acme/api/users", true).status,
                403
            );
        }
    }

    #[tokio::test]
    async fn request_waits_for_pending_refresh_then_checks_the_published_snapshot() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
        let waiting = tokio::spawn({
            let policies = fixture.policies.clone();
            let tenant = fixture.tenant;
            async move { policies.settled(tenant, Duration::from_secs(5)).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "the refresh has not published");
        warm(&fixture, 6).await;
        assert_eq!(waiting.await.unwrap(), Ok(()));
        assert_eq!(fixture.check(), Ok(()));
    }

    #[tokio::test]
    async fn wait_expiry_is_503_retry_after_never_403_or_allow() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        assert_eq!(
            fixture
                .policies
                .settled(fixture.tenant, Duration::from_millis(60))
                .await,
            Err(EdgeError::ServiceUnavailable { retry_after: Some(1) })
        );
        assert_eq!(
            fixture.check(),
            Err(EdgeError::PolicyUnavailable),
            "the old grant is never served, and the closed snapshot is no deny"
        );
    }

    #[tokio::test]
    async fn revoke_published_during_wait_denies() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        let waiting = tokio::spawn({
            let policies = fixture.policies.clone();
            let tenant = fixture.tenant;
            async move { policies.settled(tenant, Duration::from_secs(5)).await }
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(6, &[]));
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(waiting.await.unwrap(), Ok(()));
        assert!(fixture.check().is_err(), "the published revoke is a deny, not an allow");
    }

    #[tokio::test]
    async fn zero_wait_keeps_the_immediate_answer() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        assert_eq!(fixture.policies.settled(fixture.tenant, Duration::ZERO).await, Ok(()));
        assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
    }

    #[tokio::test]
    async fn disconnected_transport_ends_the_wait() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        let waiting = tokio::spawn({
            let policies = fixture.policies.clone();
            let tenant = fixture.tenant;
            async move { policies.settled(tenant, Duration::from_secs(30)).await }
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        fixture.policies.set_test_connected(false);
        fixture.policies.follower_lost();
        let ended = tokio::time::timeout(Duration::from_secs(2), waiting).await;
        assert_eq!(ended.unwrap().unwrap(), Ok(()));
        assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
    }

    /// One failed reload recreates the config consumer and reloads every tenant: the follower is
    /// not ready for a few seconds while the transport is connected. Requests wait for that
    /// resynchronization and are then decided on the published snapshot (milestone p2-b5: a
    /// tenant creation closed every tenant for 4 s and the admin cases answered 403).
    #[tokio::test]
    async fn resynchronization_is_waited_for_then_decided_on_the_new_snapshot() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.follower_lost();
        assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
        let waiting = tokio::spawn({
            let policies = fixture.policies.clone();
            let tenant = fixture.tenant;
            async move { policies.settled(tenant, Duration::from_secs(5)).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "the follower has not resynchronized");
        fixture.policies.load_all().await.unwrap();
        assert_eq!(waiting.await.unwrap(), Ok(()));
        assert_eq!(fixture.check(), Ok(()));
    }

    #[tokio::test]
    async fn resynchronization_that_never_ends_is_503() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.follower_lost();
        assert_eq!(
            fixture
                .policies
                .settled(fixture.tenant, Duration::from_millis(60))
                .await,
            Err(EdgeError::ServiceUnavailable { retry_after: Some(1) })
        );
        assert_eq!(fixture.check(), Err(EdgeError::PolicyUnavailable));
    }

    #[tokio::test]
    async fn unknown_tenant_and_usable_snapshot_do_not_wait() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        let started = tokio::time::Instant::now();
        assert_eq!(
            fixture.policies.settled(fixture.tenant, Duration::from_secs(5)).await,
            Ok(())
        );
        assert_eq!(
            fixture.policies.settled(Uuid::now_v7(), Duration::from_secs(5)).await,
            Ok(())
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn an_event_the_installed_document_covers_keeps_the_snapshot_usable() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        assert_eq!(fixture.check(), Ok(()));
        // The same revision again, and an older one: nothing to refresh.
        fixture.policies.invalidate(fixture.tenant, 5).unwrap();
        fixture.policies.invalidate(fixture.tenant, 4).unwrap();
        assert!(!fixture.policies.refresh_pending(fixture.tenant));
        assert_eq!(fixture.check(), Ok(()));
        // A newer revision, and an event that names none, close it until refreshed.
        fixture.policies.invalidate(fixture.tenant, 6).unwrap();
        assert!(fixture.check().is_err());
        warm(&fixture, 6).await;
        assert_eq!(fixture.check(), Ok(()));
        fixture.policies.invalidate(fixture.tenant, 0).unwrap();
        assert!(fixture.check().is_err());
    }

    fn tenant_event(tenant: Uuid) -> ConfigDelivery {
        kn_nats::testing::config_delivery("tenants", None, tenant, kn_nats::config::ConfigChange::Updated)
    }

    #[tokio::test]
    async fn one_tenants_failed_reload_is_retried_alone_and_does_not_fail_the_delivery() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        assert_eq!(fixture.check(), Ok(()));
        // The tenant's refresh fails while the follower stays connected and ready.
        fixture.core.fail_endpoint("tenant-policies", true);
        fixture.policies.invalidate(fixture.tenant, 0).unwrap();
        assert_eq!(
            fixture.policies.apply_isolated(&tenant_event(fixture.tenant)).await,
            Ok(())
        );
        assert!(fixture.policies.is_ready(), "no whole-follower resynchronization");
        assert!(fixture.check().is_err(), "the failed tenant stays closed");
        // Core recovers: the tenant's own retry reopens it without another event.
        fixture.core.fail_endpoint("tenant-policies", false);
        tokio::time::timeout(Duration::from_secs(5), async {
            while fixture.check().is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the tenant reopens by its own retry");
        assert!(fixture.policies.is_ready());
    }

    #[tokio::test]
    async fn a_disconnected_follower_still_fails_the_delivery() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.set_test_connected(false);
        assert!(
            fixture
                .policies
                .apply_isolated(&tenant_event(fixture.tenant))
                .await
                .is_err()
        );
    }

    /// A burst of one tenant's events (a tenant's provisioning emits about a thousand) never
    /// waits for the tenant's reload, folds into one more reload after the one in flight, and the
    /// install's module routes are served once that reload publishes.
    #[tokio::test]
    async fn a_burst_of_a_tenants_events_coalesces_and_never_holds_the_follower() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        let mut doc = fixture.doc(6, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        doc.module_routes = Some(testing::module_routes());
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        let loads = fixture.core.tenant_policy_calls();
        let (reached, release) = fixture.core.pause_next_tenant_policy();
        let event = || {
            kn_nats::testing::config_delivery(
                "fields",
                Some(kn_db::TenantId::from_uuid(fixture.tenant).unwrap()),
                Uuid::now_v7(),
                kn_nats::config::ConfigChange::Created,
            )
        };
        let first = event();
        fixture.policies.observe(&first).unwrap();
        fixture.policies.apply_isolated(&first).await.unwrap();
        reached.notified().await;
        // The first reload is held at core; the rest of the burst is handled without waiting.
        tokio::time::timeout(Duration::from_secs(1), async {
            for _ in 0..1000 {
                let next = event();
                fixture.policies.observe(&next).unwrap();
                fixture.policies.apply_isolated(&next).await.unwrap();
            }
        })
        .await
        .expect("the burst never waits for a reload");
        assert!(
            fixture.check().is_err(),
            "closed until the reload after the burst publishes"
        );
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            while fixture.check().is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the coalesced reload reopens the tenant");
        assert_eq!(
            fixture.core.tenant_policy_calls(),
            loads + 2,
            "the held reload and one after it"
        );
        assert_eq!(served(&fixture.policies, fixture.tenant).len(), 5);
        assert!(fixture.policies.is_ready());
    }

    #[tokio::test]
    async fn a_resynchronizing_follower_still_fails_the_delivery() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        fixture.policies.follower_lost();
        let loads = fixture.core.tenant_policy_calls();
        assert!(
            fixture
                .policies
                .apply_isolated(&tenant_event(fixture.tenant))
                .await
                .is_err()
        );
        assert_eq!(fixture.core.tenant_policy_calls(), loads, "no reload is queued");
    }

    #[tokio::test]
    async fn a_failed_reload_closes_a_snapshot_that_was_usable() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        assert_eq!(fixture.check(), Ok(()));
        let mut doc = fixture.doc(6, &["API_ACCESS"]);
        doc.schema.push_str("entity Injected;");
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        assert!(fixture.policies.reload(fixture.tenant).await.is_err());
        assert!(fixture.check().is_err());
    }

    #[tokio::test]
    async fn current_grants_override_cached_permission_names_and_bind_profile_tenant() {
        let fixture = Fixture::new().await;
        assert_eq!(fixture.check(), Ok(()));
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(2, &["API_ACCESS"]));
        fixture.policies.invalidate(fixture.tenant, 2).unwrap();
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert!(
            fixture
                .principal
                .system_permissions
                .iter()
                .any(|name| name == "SYNTHETIC_ROUTE")
        );
        assert!(
            fixture.check().is_err(),
            "cached synthetic route grant cannot survive current snapshot revoke"
        );
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(3, &["SYNTHETIC_ROUTE"]));
        fixture.policies.invalidate(fixture.tenant, 3).unwrap();
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(
            fixture.check(),
            Err(EdgeError::InsufficientPermissions("API_ACCESS".into()))
        );
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(4, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        fixture.policies.reload(fixture.tenant).await.unwrap();
        for profile in [None, Some(Uuid::now_v7())] {
            let mut principal = fixture.principal.clone();
            principal.profile_id = profile;
            principal.platform_admin = true;
            assert!(
                fixture
                    .policies
                    .check(&fixture.platform, &fixture.route, &principal, "oidc")
                    .is_err()
            );
        }
        let mut principal = fixture.principal.clone();
        principal.tenant_id = Uuid::now_v7();
        assert!(
            fixture
                .policies
                .check(&fixture.platform, &fixture.route, &principal, "oidc")
                .is_err()
        );
        let mut admin_route = fixture.route.clone();
        admin_route.permission = Some("MANAGE_TENANTS".into());
        principal = fixture.principal.clone();
        principal.platform_admin = true;
        assert_eq!(
            fixture
                .policies
                .check(&fixture.platform, &admin_route, &principal, "oidc"),
            Ok(())
        );
        principal.platform_admin = false;
        assert!(
            fixture
                .policies
                .check(&fixture.platform, &admin_route, &principal, "oidc")
                .is_err()
        );
        let mut credentials = fixture.route.clone();
        credentials.tags.push("credential-issuance".into());
        assert_eq!(
            fixture
                .policies
                .check(&fixture.platform, &credentials, &fixture.principal, "pat"),
            Err(EdgeError::PolicyDenied("platform:1".into()))
        );
    }

    #[tokio::test]
    async fn out_of_order_snapshot_replies_never_lower_watermark_or_reopen() {
        let fixture = Fixture::new().await;
        let (observed, release) = fixture.core.pause_next_tenant_policy();
        let old_policies = fixture.policies.clone();
        let tenant = fixture.tenant;
        let old = tokio::spawn(async move { old_policies.reload(tenant).await });
        observed.notified().await;
        fixture.policies.invalidate(tenant, 2).unwrap();
        assert!(fixture.check().is_err());
        fixture
            .core
            .set_tenant_policy_document(tenant, fixture.doc(2, &["API_ACCESS"]));
        fixture.policies.reload(tenant).await.unwrap();
        release.notify_one();
        assert!(old.await.unwrap().is_err());
        assert_eq!(fixture.policies.version(tenant).unwrap().0, 2);
        assert!(fixture.check().is_err());
        fixture
            .core
            .set_tenant_policy_document(tenant, fixture.doc(1, &["API_ACCESS", "SYNTHETIC_ROUTE"]));
        assert!(fixture.policies.reload(tenant).await.is_err());
        assert_eq!(
            fixture.policies.version(tenant).unwrap().0,
            2,
            "last document is diagnostic only"
        );
        assert!(
            fixture.check().is_err(),
            "a duplicate/old reply cannot reopen an invalidated tenant"
        );
        fixture
            .core
            .set_tenant_policy_document(tenant, fixture.doc(2, &["API_ACCESS"]));
        fixture.policies.reload(tenant).await.unwrap();
        let (observed, release) = fixture.core.pause_next_tenant_policy();
        let old_policies = fixture.policies.clone();
        let old = tokio::spawn(async move { old_policies.reload(tenant).await });
        observed.notified().await;
        fixture.policies.follower_lost();
        release.notify_one();
        assert!(
            old.await.unwrap().is_err(),
            "obsolete follower epoch reply must not install"
        );
        assert!(fixture.check().is_err());
    }

    #[tokio::test]
    async fn disconnect_before_revoke_denies_until_current_resynchronization() {
        let fixture = Fixture::new().await;
        assert_eq!(fixture.check(), Ok(()));
        fixture.policies.set_test_connected(false);
        assert!(
            fixture.check().is_err(),
            "observed disconnect closes a warm allow before revoke"
        );
        fixture
            .core
            .set_tenant_policy_document(fixture.tenant, fixture.doc(2, &["API_ACCESS"]));
        assert!(
            fixture.policies.load_all().await.is_err(),
            "reachable Core cannot reopen disconnected config follower"
        );
        assert!(fixture.check().is_err());
        fixture.policies.set_test_connected(true);
        fixture.policies.load_all().await.unwrap();
        assert_eq!(fixture.policies.version(fixture.tenant).unwrap().0, 2);
        assert!(fixture.check().is_err(), "revoked route stays denied after recovery");
        let api = testing::route("core.api", "/api/**");
        assert_eq!(
            fixture
                .policies
                .check(&fixture.platform, &api, &fixture.principal, "oidc"),
            Ok(())
        );
    }

    #[tokio::test]
    async fn malformed_or_apparently_allowed_diagnostic_document_stays_closed() {
        let fixture = Fixture::new().await;
        let mut invalid = Vec::new();
        let mut doc = fixture.doc(2, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        doc.tenant_id = Uuid::now_v7();
        invalid.push(doc);
        let mut doc = fixture.doc(MAX_GENERATION + 1, &["API_ACCESS"]);
        doc.input_hash = "a".repeat(64);
        invalid.push(doc);
        let mut doc = fixture.doc(2, &["API_ACCESS"]);
        doc.schema.push_str("entity Injected;");
        invalid.push(doc);
        let mut doc = fixture.doc(2, &["API_ACCESS"]);
        doc.entities[1]["attrs"]["tenant"]["__entity"]["id"] = serde_json::json!(Uuid::now_v7());
        invalid.push(doc);
        let mut doc = fixture.doc(2, &["API_ACCESS"]);
        doc.input_hash = "A".repeat(64);
        invalid.push(doc);
        let mut doc = fixture.doc(2, &["API_ACCESS"]);
        doc.entities[0]["tags"] = serde_json::json!({});
        invalid.push(doc);
        let mut doc = fixture.doc(2, &["API_ACCESS"]);
        doc.entities[0]["uid"]["extra"] = serde_json::json!(true);
        invalid.push(doc);
        for doc in invalid {
            fixture.core.set_tenant_policy_document(fixture.tenant, doc);
            assert!(fixture.policies.reload(fixture.tenant).await.is_err());
            assert!(fixture.check().is_err());
        }
        let mut doc = fixture.doc(2, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        doc.policies.push_str(
            "\nforbid(principal, action == Action::\"route\", resource) when { 9223372036854775807 + 1 > 0 };",
        );
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(
            fixture.check(),
            Err(EdgeError::AccessDenied),
            "Cedar skips the overflowing forbid; its apparent allow must deny"
        );
    }
    #[test]
    fn lifecycle_target_accepts_real_matching_tenant_envelope_and_rejects_foreign_identity() {
        let tenant = kn_db::TenantId::generate();
        let foreign = kn_db::TenantId::generate();
        for envelope in [Some(tenant), None] {
            let delivery = kn_nats::testing::config_delivery(
                "tenants",
                envelope,
                tenant.as_uuid(),
                kn_nats::config::ConfigChange::Updated,
            );
            assert_eq!(target(&delivery).unwrap(), Some((tenant.as_uuid(), 0)));
        }
        let mismatch = kn_nats::testing::config_delivery(
            "tenants",
            Some(tenant),
            foreign.as_uuid(),
            kn_nats::config::ConfigChange::Updated,
        );
        assert!(target(&mismatch).is_err());
    }
    #[tokio::test]
    async fn http_policy_catch_up_keeps_other_tenant_usable_and_preserves_revocation() {
        use axum::{Json, Router, extract::Path, response::IntoResponse, routing::get};
        use futures::FutureExt as _;
        use kn_config::{Live, Secret};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        let a = Fixture::new().await;
        let b = Fixture::new().await;
        let a_id = a.tenant;
        let b_id = b.tenant;
        let ready = Arc::new(AtomicBool::new(true));
        let observed = Arc::new(tokio::sync::Notify::new());
        let documents = Arc::new(RwLock::new(BTreeMap::from([
            (a_id, a.doc(1, &["API_ACCESS", "SYNTHETIC_ROUTE"])),
            (b_id, b.doc(1, &["API_ACCESS", "SYNTHETIC_ROUTE"])),
        ])));
        let app = Router::new()
            .route(
                "/internal/tenants",
                get(move || async move {
                    Json(serde_json::json!({"tenants":[
                        {"id":a_id,"slug":"alpha","status":"ACTIVE","statusChangedAt":"2026-01-01T00:00:00Z"},
                        {"id":b_id,"slug":"beta","status":"ACTIVE","statusChangedAt":"2026-01-01T00:00:00Z"}
                    ]}))
                }),
            )
            .route(
                "/internal/tenants/{id}/edge-route-policies",
                get({
                    let ready = ready.clone();
                    let observed = observed.clone();
                    let documents = documents.clone();
                    move |Path(id): Path<Uuid>| {
                        let response = if id == a_id && !ready.load(Ordering::SeqCst) {
                            observed.notify_one();
                            http::StatusCode::SERVICE_UNAVAILABLE.into_response()
                        } else {
                            Json(documents.read().unwrap().get(&id).unwrap().clone()).into_response()
                        };
                        async move { response }
                    }
                }),
            );
        let server = testing::serve(app).await;
        let client = crate::clients::CoreClient::new(
            &server.upstream(),
            Secret::new(testing::INTERNAL_TOKEN.into()),
            Live::fixed(Duration::from_secs(2)),
            Live::fixed(Duration::from_millis(10)),
        );
        let policies = Arc::new(TenantPolicies::new(Arc::new(client)));
        policies.set_test_connected(true);
        policies.load_all().await.unwrap();
        let check = |fixture: &Fixture| policies.check(&fixture.platform, &fixture.route, &fixture.principal, "oidc");
        assert_eq!(check(&a), Ok(()));
        assert_eq!(check(&b), Ok(()));
        ready.store(false, Ordering::SeqCst);
        policies.invalidate(a_id, 2).unwrap();
        let loading = policies.clone();
        let task = tokio::spawn(async move { loading.reload(a_id).await });
        observed.notified().await;
        assert!(check(&a).is_err(), "the catching-up target remains closed");
        assert_eq!(check(&b), Ok(()), "a503 in A must not invalidate B");
        documents.write().unwrap().insert(a_id, a.doc(2, &["API_ACCESS"]));
        ready.store(true, Ordering::SeqCst);
        task.await.unwrap().unwrap();
        assert_eq!(policies.version(a_id).unwrap().0, 2);
        assert!(check(&a).is_err(), "the new response revokes the old permission");
        assert_eq!(check(&b), Ok(()));
        // A newer local invalidation while the same HTTP attempt sequence is pending must
        // obsolete its ticket, even when a syntactically valid response eventually arrives.
        ready.store(false, Ordering::SeqCst);
        let _ = observed.notified().now_or_never();
        let loading = policies.clone();
        let task = tokio::spawn(async move { loading.reload(a_id).await });
        observed.notified().await;
        policies.invalidate(a_id, 3).unwrap();
        ready.store(true, Ordering::SeqCst);
        assert!(task.await.unwrap().is_err());
        assert!(check(&a).is_err());
        assert_eq!(check(&b), Ok(()));
        ready.store(false, Ordering::SeqCst);
        let _ = observed.notified().now_or_never();
        let loading = policies.clone();
        let task = tokio::spawn(async move { loading.reload(a_id).await });
        observed.notified().await;
        policies.set_test_connected(false);
        ready.store(true, Ordering::SeqCst);
        assert!(task.await.unwrap().is_err());
        assert!(check(&a).is_err());
        assert!(check(&b).is_err(), "a real follower loss still closes every tenant");
    }

    // Module routes in the tenant document (kn-dev spec p4/06 C8).

    fn served(policies: &TenantPolicies, tenant: Uuid) -> Vec<String> {
        match policies.module_routes(tenant) {
            Some(ModuleRoutes::Served(table)) => table.routes().map(|route| route.route.id.clone()).collect(),
            other => panic!("not served: {other:?}"),
        }
    }

    /// A member `check_set` refuses: a route outside its own module's prefix.
    fn refused_member() -> Value {
        let mut routes = testing::module_routes();
        routes[0]["path"] = serde_json::json!("/modules/other/plans");
        routes
    }

    /// The edge deploys first: a document from a core that does not serve the member loads.
    #[tokio::test]
    async fn a_document_without_module_routes_loads_empty() {
        let fixture = Fixture::new().await;
        let doc = serde_json::to_value(fixture.doc(5, &["API_ACCESS", "SYNTHETIC_ROUTE"])).unwrap();
        assert!(doc.get("moduleRoutes").is_none());
        let doc: TenantPolicyDoc = serde_json::from_value(doc).unwrap();
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert!(served(&fixture.policies, fixture.tenant).is_empty());
        assert_eq!(fixture.check(), Ok(()));
        // The member, when core serves it, is the tenant's set.
        let mut doc = fixture.doc(6, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        doc.module_routes = Some(testing::module_routes());
        let wire = serde_json::to_value(&doc).unwrap();
        assert_eq!(wire["moduleRoutes"].as_array().unwrap().len(), 5);
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(
            served(&fixture.policies, fixture.tenant),
            [
                "module.acc-x.checkout",
                "module.acc-x.events",
                "module.acc-x.hook",
                "module.acc-x.live",
                "module.acc-x.plans"
            ]
        );
        // A tenant this replica never loaded has no set.
        assert!(fixture.policies.module_routes(Uuid::now_v7()).is_none());
    }

    /// Finding M8: a module route set this edge's kn-routes refuses must not close the tenant's
    /// own API. Module paths answer `503`; everything else is served.
    #[tokio::test]
    async fn a_refused_module_route_set_keeps_the_rest_of_the_document() {
        use crate::pipeline::{Decision, Phase};
        for member in [
            refused_member(),
            // Not the schema at all.
            serde_json::json!({"routes": []}),
            serde_json::json!([{"id": "module.acc-x.plans"}]),
        ] {
            let builder = testing::EdgeBuilder::new();
            builder.core.set_module_routes(builder.tenant, Some(member));
            let edge = builder.build_loaded().await;
            assert!(matches!(
                edge.tenant_policies().module_routes(builder.tenant),
                Some(ModuleRoutes::Refused)
            ));
            let api = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
            assert!(matches!(edge.decide(&api, Phase::Ready).await, Decision::Forward(_)));
            for head in [
                testing::authorized(&builder, "GET", "/acme/modules/acc-x/plans", &[]),
                testing::authorized(&builder, "GET", "/acme/modules/none", &[]),
                testing::head("POST", "/acme/modules/acc-x/webhooks/stripe", &[]),
            ] {
                let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
                    panic!("a refused set forwarded a module path");
                };
                assert_eq!(reply.status, http::StatusCode::SERVICE_UNAVAILABLE);
                let body: Value = serde_json::from_slice(&reply.body).unwrap();
                assert_eq!(body["errors"][0]["code"], "SERVICE_UNAVAILABLE");
            }
        }
    }

    #[tokio::test]
    async fn a_refused_module_route_set_is_checked_again_on_reload() {
        let fixture = Fixture::new().await;
        let mut doc = fixture.doc(5, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        doc.module_routes = Some(refused_member());
        fixture.core.set_tenant_policy_document(fixture.tenant, doc.clone());
        let (_, logs) = testing::capture_logs_async(async {
            fixture.policies.reload(fixture.tenant).await.unwrap();
        })
        .await;
        assert!(logs.contains("module routes refused"), "{logs}");
        assert!(matches!(
            fixture.policies.module_routes(fixture.tenant),
            Some(ModuleRoutes::Refused)
        ));
        assert_eq!(fixture.check(), Ok(()), "the rest of the document decides");
        // The same member again is refused again, and a set that passes is served.
        doc.generation = 6;
        fixture.core.set_tenant_policy_document(fixture.tenant, doc.clone());
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert!(matches!(
            fixture.policies.module_routes(fixture.tenant),
            Some(ModuleRoutes::Refused)
        ));
        doc.generation = 7;
        doc.module_routes = Some(testing::module_routes());
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        fixture.policies.reload(fixture.tenant).await.unwrap();
        assert_eq!(served(&fixture.policies, fixture.tenant).len(), 5);
    }

    /// Rule 3: the set changes only through the follower, on the install's own config event.
    #[tokio::test]
    async fn tenant_modules_changed_reloads_the_tenant() {
        let fixture = Fixture::new().await;
        warm(&fixture, 5).await;
        assert!(INPUT_NAMES.contains(&TENANT_MODULES));
        let mut doc = fixture.doc(6, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
        doc.module_routes = Some(testing::module_routes());
        fixture.core.set_tenant_policy_document(fixture.tenant, doc);
        let event = kn_nats::testing::config_delivery(
            TENANT_MODULES,
            Some(kn_db::TenantId::from_uuid(fixture.tenant).unwrap()),
            Uuid::now_v7(),
            kn_nats::config::ConfigChange::Updated,
        );
        let loads = fixture.core.tenant_policy_calls();
        // The event closes the snapshot before its handler runs, and the handler reloads it.
        fixture.policies.observe(&event).unwrap();
        assert!(fixture.check().is_err());
        fixture.policies.apply(&event).await.unwrap();
        assert_eq!(fixture.core.tenant_policy_calls(), loads + 1);
        assert_eq!(served(&fixture.policies, fixture.tenant).len(), 5);
        assert_eq!(fixture.check(), Ok(()));
        // Another tenant's event leaves this one alone.
        let other = kn_nats::testing::config_delivery(
            TENANT_MODULES,
            Some(kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap()),
            Uuid::now_v7(),
            kn_nats::config::ConfigChange::Updated,
        );
        fixture.policies.observe(&other).unwrap();
        assert_eq!(fixture.check(), Ok(()));
    }
}
