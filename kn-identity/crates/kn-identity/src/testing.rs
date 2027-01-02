//! Test doubles: a core that answers from memory, a clock the test moves, and an [`Identity`]
//! built over them (a lazy pool, in-memory KV), so handlers run without a database or NATS when
//! the path under test reaches neither.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::{DatabaseBootstrap, Secret};
use kn_db::{Db, DbOptions};
use kn_service::assertion::Verifier;
use kn_service::assertion::testing::TestSigner;
use kn_settings::Settings;
use kn_settings::testing::StaticLayers;
use uuid::Uuid;

use crate::config::IssuerBase;
use crate::core_client::{CoreApi, CoreError, LoginMatch, Principal, TenantDoc};
use crate::keys::SigningKeys;
use crate::keys::testing::jwk_set;
use crate::pages::Pages;
use crate::password::Hasher;
use crate::registry::Tenants;
use crate::settings::{IdentitySettings, fallback_registry};
use crate::store::kv::{KvStore, MemoryKv};
use crate::util::Clock;
use crate::web::{AppState, Identity};

/// The internal token of every test.
pub(crate) const INTERNAL_TOKEN: &str = "test-internal-token-0123456789abcdef";
/// The previous encryption key of the test ring: a seed sealed with it opens and is rewrapped
/// (kn-dev spec p5/05 C5).
pub(crate) const PREVIOUS_KEY: [u8; 32] = [8; 32];

type SubjectPause = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

/// A via-keyed read's answer: the meet and the read-only meet.
type ViaGrants = (Vec<String>, Vec<String>);
/// An outcome core was told: `(plan, tenant, status, codes)`.
pub(crate) type PlanOutcome = (Uuid, Uuid, u16, Vec<String>);

/// A core that answers from memory.
#[derive(Default)]
pub(crate) struct StubCore {
    tenants: Mutex<HashMap<Uuid, TenantDoc>>,
    principals: Mutex<HashMap<(Uuid, Uuid), Principal>>,
    failing: Mutex<bool>,
    principal_delay_ms: AtomicUsize,
    principal_active: AtomicUsize,
    principal_peak: AtomicUsize,
    failing_principals: Mutex<HashSet<Uuid>>,
    logins: Mutex<Vec<(Uuid, Uuid)>>,
    lookups: Mutex<HashMap<(Uuid, String), Option<Uuid>>>,
    names: Mutex<HashMap<(Uuid, Uuid), Names>>,
    security: Mutex<Option<(Db, std::time::Duration)>>,
    security_requests: Mutex<Vec<serde_json::Value>>,
    security_subject_pauses: Mutex<HashMap<Uuid, SubjectPause>>,
    automatic_value: Mutex<Option<bool>>,
    automatic_calls: AtomicUsize,
    receipts: Mutex<Receipts>,
    subjects_failing: std::sync::atomic::AtomicBool,
    subject_delay: Mutex<Option<(std::time::Duration, std::time::Duration)>>,
    stale_subjects: AtomicUsize,
    subject_asked: Mutex<Vec<Uuid>>,
    grant_keys: Mutex<Vec<u8>>,
    grant_keys_failing: std::sync::atomic::AtomicBool,
    grant_key_fetches: AtomicUsize,
    sign_in: Mutex<SignInStub>,
    sign_in_reads: Mutex<Vec<(Uuid, Vec<String>)>>,
    /// Every `orgNode` a sign-in data read sent, in order (`None`: the root; kn-dev spec p9/08
    /// R14).
    sign_in_nodes: Mutex<Vec<Option<Uuid>>>,
    /// The brand name (`ui.brand.name`) the sign-in data answers, by node; the tenant's id is the
    /// root's (kn-dev spec p9/08 R14).
    brands: Mutex<HashMap<Uuid, String>>,
    apps: Mutex<Vec<crate::core_client::ConnectedApp>>,
    apps_failing: std::sync::atomic::AtomicBool,
    covers: Mutex<HashMap<Uuid, bool>>,
    app_reads: Mutex<Vec<(Uuid, Uuid, Option<Uuid>)>>,
    module_call_keys: Mutex<Vec<u8>>,
    oidc_secrets: Mutex<HashMap<(Uuid, String), String>>,
    oidc_secret_reads: AtomicUsize,
    /// Values the password policy observation answers instead of the fixture's (kn-dev spec
    /// p5/04: depth, refusal limit, classes).
    password_overrides: Mutex<serde_json::Map<String, serde_json::Value>>,
    /// What the federated-users route answers (kn-dev spec p5/07); none: unavailable.
    provisioning: Mutex<Option<ProvisionAnswer>>,
    /// Every provisioning request, as `(tenant, body)`.
    provision_requests: Mutex<Vec<(Uuid, serde_json::Value)>>,
    /// What the impersonation-checks route answers (kn-dev spec p10/14 R40); none: unavailable.
    impersonation: Mutex<Option<ImpersonationAnswer>>,
    /// Every impersonation check, as `(tenant, body)`.
    impersonation_requests: Mutex<Vec<(Uuid, serde_json::Value)>>,
    /// Core's portal-signup routes (kn-dev spec p5/11).
    pub(crate) signup: Mutex<SignupStub>,
    /// Core's resource routes per tenant (kn-dev spec p8/07 C11).
    resources: Mutex<Vec<(Uuid, crate::core_client::OauthResource)>>,
    /// Users that do not hold a resource route's permission.
    resource_denied: Mutex<HashSet<Uuid>>,
    resources_failing: std::sync::atomic::AtomicBool,
    /// Every resource read, as `(tenant, resource, caller)`.
    pub(crate) resource_reads: Mutex<Vec<(Uuid, String, Option<Uuid>)>>,
    /// The via-keyed principal reads core answers (kn-dev spec p8/06 R5(a)), by `(tenant, user,
    /// via)`: the meet and the read-only meet.
    via: Mutex<HashMap<(Uuid, Uuid, Uuid), ViaGrants>>,
    /// Every via-keyed read, in order.
    via_reads: Mutex<Vec<(Uuid, Uuid, Uuid)>>,
    /// What a reservation answers (`Err`: core unavailable); unset: `Reserved`.
    pub(crate) reservation_answer: Mutex<Option<Result<crate::core_client::plans::Reserved, String>>>,
    /// Every reservation, as `(plan, body)`.
    pub(crate) reservations: Mutex<Vec<(Uuid, crate::core_client::plans::Reservation)>>,
    /// Every outcome, as `(plan, tenant, status, codes)`.
    pub(crate) outcomes: Mutex<Vec<PlanOutcome>>,
    /// The org assignments (kn-dev spec p9/02); every principal gets its root one.
    assignments: Mutex<Vec<StubAssignment>>,
    /// The org nodes other than the tenants' roots.
    nodes: Mutex<HashMap<Uuid, StubNode>>,
    /// Every recorded assignment use, as `(tenant, assignment)` (R16).
    assignment_uses: Mutex<Vec<(Uuid, Uuid)>>,
    /// The use record fails.
    uses_failing: std::sync::atomic::AtomicBool,
    /// Every assignment-keyed principal read, as `(tenant, user, assignment)` (`None`: root).
    pub(crate) assignment_reads: Mutex<Vec<(Uuid, Uuid, Option<Uuid>)>>,
    /// Core's custom-host registry, by host (kn-dev spec p9/10 R18).
    custom_hosts: Mutex<std::collections::BTreeMap<String, crate::core_client::CustomHost>>,
    /// The custom-host read fails.
    custom_hosts_failing: std::sync::atomic::AtomicBool,
    /// The tenants' email domains (kn-dev spec p9/09 R1, R15, R21).
    email_domains: Mutex<Vec<StubEmailDomain>>,
    /// Node sign-in policy values (kn-dev spec p9/09 R24), by node; combined along the path.
    node_policies: Mutex<HashMap<Uuid, crate::core_client::SignInPolicy>>,
    /// Every sign-in data read's `(discoveryNode, homeRealmDomain)`, in order (R20, R21).
    sign_in_queries: Mutex<Vec<(Option<Uuid>, Option<String>)>>,
}

/// One email domain the stub knows (kn-dev spec p9/09 R1).
#[derive(Clone, Debug)]
pub(crate) struct StubEmailDomain {
    pub(crate) tenant: Uuid,
    pub(crate) domain: String,
    pub(crate) node: Uuid,
    pub(crate) method: Option<String>,
    pub(crate) active: bool,
}

/// One org assignment the stub answers (kn-dev spec p9/02).
#[derive(Clone, Debug)]
pub(crate) struct StubAssignment {
    pub(crate) tenant: Uuid,
    pub(crate) user: Uuid,
    pub(crate) id: Uuid,
    pub(crate) node: Uuid,
    /// `None`: the principal's own profile (a root assignment), else [`DEFAULT_PROFILE`].
    pub(crate) profile: Option<(Uuid, String)>,
    /// `None`: the principal's own permissions.
    pub(crate) permissions: Option<Vec<String>>,
    pub(crate) status: String,
    pub(crate) cutoff: Option<Timestamp>,
    pub(crate) last_used_at: Option<Timestamp>,
    pub(crate) created_at: Timestamp,
}

/// One org node of the stub: its parent (`None`: under the root), status and cutoff.
#[derive(Clone, Debug)]
pub(crate) struct StubNode {
    pub(crate) name: String,
    pub(crate) parent: Option<Uuid>,
    pub(crate) suspended: bool,
    pub(crate) cutoff: Option<Timestamp>,
}

/// The profile a root assignment answers for a principal without one: every assignment has a
/// profile in core.
pub(crate) const DEFAULT_PROFILE: &str = "Standard User";

/// The id of [`DEFAULT_PROFILE`].
pub(crate) fn default_profile_id() -> Uuid {
    Uuid::from_u128(0x5747_0000_0000_0000_0000_0000_0000_0001)
}

/// The root assignment id of `user` (the SDK's test binding, so test assertions name it).
pub(crate) fn root_assignment(tenant: Uuid, user: Uuid) -> Uuid {
    kn_service::assertion::testing::default_binding(tenant, user).assignment
}

/// The root binding of `user`.
pub(crate) fn root_bound(tenant: Uuid, user: Uuid) -> crate::assignments::Bound {
    crate::assignments::Bound {
        assignment: root_assignment(tenant, user),
        node: tenant,
    }
}

/// The root binding of `user`, picked now.
pub(crate) fn root_pick(tenant: Uuid, user: Uuid) -> crate::assignments::Pick {
    crate::assignments::Pick {
        assignment: root_assignment(tenant, user),
        node: tenant,
        at: Timestamp::now(),
    }
}

/// The stub's signup create: the tenant and the address, to core's answer.
pub(crate) type SignupCreate = Arc<
    dyn Fn(
            Uuid,
            String,
        )
            -> futures::future::BoxFuture<'static, Result<crate::headless::core::Signed, crate::headless::core::Refused>>
        + Send
        + Sync,
>;
/// The stub's activation: tenant, user and the link's generation, to core's answer.
pub(crate) type SignupActivate = Arc<
    dyn Fn(Uuid, Uuid, String) -> futures::future::BoxFuture<'static, crate::headless::core::Activation> + Send + Sync,
>;

/// What the stub's portal-signup routes answer; unset: unavailable.
#[derive(Default)]
pub(crate) struct SignupStub {
    /// The create route.
    pub(crate) create: Option<SignupCreate>,
    /// The activation route.
    pub(crate) activate: Option<SignupActivate>,
    /// The cleanup route's answers, in turn; empty: unavailable.
    pub(crate) expired: std::collections::VecDeque<crate::headless::core::Expired>,
    /// Every create, as `(tenant, email)`.
    pub(crate) creates: Vec<(Uuid, String)>,
    /// Every activation, as `(tenant, user)`.
    pub(crate) activations: Vec<(Uuid, Uuid)>,
    /// Every cleanup call's tenant.
    pub(crate) cleanups: Vec<Uuid>,
}

impl crate::headless::core::SignupCore for StubCore {
    fn create<'a>(
        &'a self,
        tenant: Uuid,
        signup: &'a crate::headless::core::NewSignup<'a>,
        _timeout: std::time::Duration,
    ) -> futures::future::BoxFuture<'a, Result<crate::headless::core::Signed, crate::headless::core::Refused>> {
        Box::pin(async move {
            let answer = {
                let mut stub = self.signup.lock().unwrap();
                stub.creates.push((tenant, signup.email.to_owned()));
                stub.create.clone()
            };
            match answer {
                Some(answer) => answer(tenant, signup.email.to_owned()).await,
                None => Err(crate::headless::core::Refused::Unavailable),
            }
        })
    }

    fn activate<'a>(
        &'a self,
        tenant: Uuid,
        user: Uuid,
        _email: &'a str,
        _client_id: &'a str,
        subject_generation: &'a str,
        _timeout: std::time::Duration,
    ) -> futures::future::BoxFuture<'a, crate::headless::core::Activation> {
        Box::pin(async move {
            let answer = {
                let mut stub = self.signup.lock().unwrap();
                stub.activations.push((tenant, user));
                stub.activate.clone()
            };
            match answer {
                Some(answer) => answer(tenant, user, subject_generation.to_owned()).await,
                None => crate::headless::core::Activation::Unavailable,
            }
        })
    }

    fn expired(
        &self,
        tenant: Uuid,
        _timeout: std::time::Duration,
    ) -> futures::future::BoxFuture<'_, Result<crate::headless::core::Expired, ()>> {
        Box::pin(async move {
            let mut stub = self.signup.lock().unwrap();
            stub.cleanups.push(tenant);
            stub.expired.pop_front().ok_or(())
        })
    }
}

/// The stub's federated-users route: the tenant and the request, to core's answer.
pub(crate) type ProvisionAnswer = Arc<
    dyn Fn(
            Uuid,
            &crate::core_client::provisioning::Request,
        )
            -> Result<crate::core_client::provisioning::Provisioned, crate::core_client::provisioning::ProvisionError>
        + Send
        + Sync,
>;

/// The stub's impersonation-checks route: the tenant and the request, to core's answer.
pub(crate) type ImpersonationAnswer = Arc<
    dyn Fn(
            Uuid,
            &crate::core_client::impersonation::Check,
        ) -> Result<crate::core_client::impersonation::Allowed, crate::core_client::impersonation::CheckError>
        + Send
        + Sync,
>;

/// A provisioned user of the stub's answers, `status` its status (`INTERNAL`, no profile unless
/// `profile` names one).
pub(crate) fn provisioned_user(
    id: Uuid,
    email: &str,
    status: &str,
    profile: Option<&str>,
) -> crate::core_client::provisioning::User {
    serde_json::from_value(serde_json::json!({
        "userId": id,
        "email": email,
        "profileId": profile.map(|_| Uuid::nil()),
        "profileName": profile,
        "userType": "INTERNAL",
        "displayName": email,
        "firstName": null,
        "lastName": null,
        "updatedAt": Timestamp::now(),
        "statusChangedAt": Timestamp::now(),
        "status": status,
    }))
    .unwrap()
}

/// What the stub answers to the sign-in data read (kn-dev spec p5/02 C7).
#[derive(Clone, Debug, Default)]
pub(crate) enum SignInStub {
    /// The seeded `password` row, no theme, no tenant copy.
    #[default]
    Seeded,
    /// This answer (its `tenantId` set to the asked tenant's).
    Data(serde_json::Value),
    /// Unavailable.
    Fail,
    /// No answer within the core timeout: unavailable, after a short wait.
    Hang,
    /// `404` `{"reason":"tenant-not-active"}`.
    NotActive,
    /// `404` without a body: a core without the route.
    RouteMissing,
}

/// The sign-in data of a tenant with the seeded `password` row.
/// The id the stub gives a method that names none: stable per name.
pub(crate) fn stub_method_id(name: &str) -> Uuid {
    let hex = crate::util::sha256_hex(format!("kn-identity-stub-method:{name}").as_bytes());
    Uuid::parse_str(&hex[..32]).unwrap_or_default()
}

pub(crate) fn seeded_sign_in() -> serde_json::Value {
    serde_json::json!({
        "tenantId": Uuid::nil(),
        "seeded": true,
        "methods": [{
            "name": "password", "kind": "password", "label": null, "position": 100,
            "userTypes": ["INTERNAL", "PORTAL"], "provider": null, "mfa": {"required": "never"},
        }],
        "theme": null,
        "locale": "en",
        "messages": {},
    })
}

/// What the stub answers to the receipt lookup: nothing stored, no storage state, until a test says.
#[derive(Default)]
pub(crate) struct Receipts {
    /// The events core stored.
    pub(crate) stored: HashSet<Uuid>,
    /// Every event counts as stored.
    pub(crate) store_all: bool,
    /// The storage states.
    pub(crate) at_watermark: bool,
    pub(crate) past_margin: bool,
    /// The lookup fails.
    pub(crate) failing: bool,
    /// Calls made.
    pub(crate) calls: usize,
    /// Run during each lookup, as the pass waits on core.
    pub(crate) during: Option<Arc<dyn Fn() + Send + Sync>>,
    /// A transaction to open during each lookup, to prove the pool has a free connection.
    pub(crate) probe: Option<(Db, kn_db::TenantScope)>,
    /// Whether it opened.
    pub(crate) probed: bool,
}

/// A user's first and last name, as the lookup answers them.
type Names = (Option<String>, Option<String>);

impl StubCore {
    /// Changes what the federated-users route answers (kn-dev spec p5/07).
    pub(crate) fn answer_provisioning(&self, answer: ProvisionAnswer) {
        *self.provisioning.lock().unwrap() = Some(answer);
    }

    /// Changes what the impersonation-checks route answers (kn-dev spec p10/14 R40).
    pub(crate) fn answer_impersonation(&self, answer: ImpersonationAnswer) {
        *self.impersonation.lock().unwrap() = Some(answer);
    }

    /// Every impersonation check, as `(tenant, body)`.
    pub(crate) fn impersonation_requests(&self) -> Vec<(Uuid, serde_json::Value)> {
        self.impersonation_requests.lock().unwrap().clone()
    }

    /// Every provisioning request, as `(tenant, body)`.
    pub(crate) fn provision_requests(&self) -> Vec<(Uuid, serde_json::Value)> {
        self.provision_requests.lock().unwrap().clone()
    }

    /// Changes what the sign-in data read answers.
    pub(crate) fn set_sign_in(&self, answer: SignInStub) {
        *self.sign_in.lock().unwrap() = answer;
    }

    /// Every sign-in data read, as `(tenant, locales)`.
    pub(crate) fn sign_in_reads(&self) -> Vec<(Uuid, Vec<String>)> {
        self.sign_in_reads.lock().unwrap().clone()
    }

    /// Every `orgNode` the sign-in data reads sent, in order (`None`: none).
    pub(crate) fn sign_in_nodes(&self) -> Vec<Option<Uuid>> {
        self.sign_in_nodes.lock().unwrap().clone()
    }

    /// Sets the brand name the sign-in data answers at `node` (a node of [`Self::add_node`], or
    /// the tenant's id for the root).
    pub(crate) fn set_brand(&self, node: Uuid, name: &str) {
        self.brands.lock().unwrap().insert(node, name.to_owned());
    }

    /// Changes what the receipt lookup answers.
    pub(crate) fn receipts(&self, change: impl FnOnce(&mut Receipts)) {
        change(&mut self.receipts.lock().unwrap());
    }

    /// Makes every `security_subject` call fail.
    pub(crate) fn fail_security_subjects(&self, failing: bool) {
        self.subjects_failing.store(failing, Ordering::SeqCst);
    }

    /// Delays every `security_subject` call by a random time in `low..high`.
    pub(crate) fn delay_security_subjects(&self, low: std::time::Duration, high: std::time::Duration) {
        *self.subject_delay.lock().unwrap() = Some((low, high));
    }

    /// Answers the next `count` `security_subject` calls with a revision the fence refuses.
    pub(crate) fn stale_security_subjects(&self, count: usize) {
        self.stale_subjects.store(count, Ordering::SeqCst);
    }

    /// The users each `security_subject` call asked about.
    pub(crate) fn security_subjects(&self) -> Vec<Uuid> {
        self.subject_asked.lock().unwrap().clone()
    }

    /// The password policy observation answers `key` = `value` from now on.
    pub(crate) fn password_policy_value(&self, key: &str, value: serde_json::Value) {
        self.password_overrides.lock().unwrap().insert(key.to_owned(), value);
    }

    pub(crate) fn automatic_policy_value(&self, value: bool) {
        *self.automatic_value.lock().unwrap() = Some(value);
    }
    pub(crate) fn automatic_policy_calls(&self) -> usize {
        self.automatic_calls.load(Ordering::SeqCst)
    }
    pub(crate) fn pause_security_subject(&self, user: Uuid) -> SubjectPause {
        let pair = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        self.security_subject_pauses.lock().unwrap().insert(user, pair.clone());
        pair
    }
    pub(crate) fn security_requests(&self) -> Vec<serde_json::Value> {
        self.security_requests.lock().unwrap().clone()
    }

    /// Enables explicit test-double security decisions. The subject projection/clock uses real
    /// PostgreSQL; permission fixtures remain a mock and are not Core authorization evidence.
    pub(crate) fn enable_security_fixture(&self, db: Db, ttl: std::time::Duration) {
        *self.security.lock().unwrap() = Some((db, ttl));
    }
    pub(crate) fn track_principal_reads(&self, delay_ms: usize) {
        self.principal_peak.store(0, Ordering::SeqCst);
        self.principal_delay_ms.store(delay_ms, Ordering::SeqCst);
    }

    pub(crate) fn peak_principal_reads(&self) -> usize {
        self.principal_peak.load(Ordering::SeqCst)
    }

    /// Adds or replaces a connected app (by tenant and `client_id`), as core's internal read
    /// answers it (kn-dev spec p5/08 C4).
    pub(crate) fn put_app(&self, app: crate::core_client::ConnectedApp) {
        let mut apps = self.apps.lock().unwrap();
        apps.retain(|a| !(a.tenant_id == app.tenant_id && a.client_id == app.client_id));
        apps.push(app);
    }

    /// Removes a connected app.
    pub(crate) fn remove_app(&self, tenant: Uuid, client_id: &str) {
        self.apps
            .lock()
            .unwrap()
            .retain(|a| !(a.tenant_id == tenant && a.client_id == client_id));
    }

    /// The app row of `client_id`.
    pub(crate) fn connected_app_row(&self, tenant: Uuid, client_id: &str) -> Option<crate::core_client::ConnectedApp> {
        self.apps
            .lock()
            .unwrap()
            .iter()
            .find(|a| a.tenant_id == tenant && a.client_id == client_id)
            .cloned()
    }

    /// Adds a resource route `resource` to `tenant` (kn-dev spec p8/07 C11), installed with
    /// `principal`; its title is "Acme MCP" and its permission `KN_MCP__USE`.
    pub(crate) fn add_resource(
        &self,
        tenant: Uuid,
        resource: &str,
        principal: Uuid,
    ) -> crate::core_client::OauthResource {
        let row = crate::core_client::OauthResource {
            resource: resource.to_owned(),
            module_id: "kn-mcp".to_owned(),
            install_id: Uuid::now_v7(),
            principal_id: principal,
            title: "Acme MCP".to_owned(),
            permission: "KN_MCP__USE".to_owned(),
            caller_holds: None,
        };
        self.resources.lock().unwrap().push((tenant, row.clone()));
        row
    }

    /// Removes every resource route of `tenant` (an uninstall).
    pub(crate) fn remove_resources(&self, tenant: Uuid) {
        self.resources.lock().unwrap().retain(|(t, _)| *t != tenant);
    }

    /// Whether `user` lacks every resource route's permission.
    pub(crate) fn deny_resource(&self, user: Uuid, denied: bool) {
        let mut set = self.resource_denied.lock().unwrap();
        if denied {
            set.insert(user);
        } else {
            set.remove(&user);
        }
    }

    /// Makes the resource read fail (or succeed again).
    pub(crate) fn fail_resources(&self, failing: bool) {
        self.resources_failing.store(failing, Ordering::SeqCst);
    }

    /// Makes both connected-app reads fail (or succeed again).
    pub(crate) fn fail_connected_apps(&self, failing: bool) {
        self.apps_failing.store(failing, Ordering::SeqCst);
    }

    /// Whether a caller covers the app's grants (`callerCovers`; default `true`).
    pub(crate) fn set_covers(&self, app: Uuid, covers: bool) {
        self.covers.lock().unwrap().insert(app, covers);
    }

    /// Every one-row app read: tenant, app, caller.
    pub(crate) fn app_reads(&self) -> Vec<(Uuid, Uuid, Option<Uuid>)> {
        self.app_reads.lock().unwrap().clone()
    }

    /// Serves `keys` as core's `module-call` JWKS.
    pub(crate) fn serve_module_call_keys(&self, keys: &[&kn_jose::jws::SigningKey]) {
        let set = kn_jose::jwk::KeySet::new(keys.iter().map(|k| k.public_key().clone()).collect());
        *self.module_call_keys.lock().unwrap() = serde_json::to_vec(&set.document()).unwrap();
    }

    /// Adds an `ACTIVE` tenant; answers its id.
    pub(crate) fn add_tenant(&self, slug: &str) -> Uuid {
        let id = Uuid::now_v7();
        self.put_tenant(id, slug);
        id
    }

    /// Adds the `ACTIVE` tenant `id`.
    pub(crate) fn put_tenant(&self, id: Uuid, slug: &str) {
        self.tenants.lock().unwrap().insert(
            id,
            TenantDoc {
                id,
                slug: slug.to_owned(),
                name: format!("Tenant {slug}"),
                status: "ACTIVE".to_owned(),
                status_changed_at: Timestamp::now() - jiff::SignedDuration::from_hours(1),
                parent_tenant_id: None,
                parent_status: None,
            },
        );
    }

    /// Makes `id` a sandbox of `parent` (kn-dev spec p6/03).
    pub(crate) fn set_parent(&self, id: Uuid, parent: Uuid) {
        if let Some(t) = self.tenants.lock().unwrap().get_mut(&id) {
            t.parent_tenant_id = Some(parent);
        }
    }

    /// Sets a tenant's status (and its `statusChangedAt` to now).
    pub(crate) fn set_status(&self, id: Uuid, status: &str) {
        if let Some(t) = self.tenants.lock().unwrap().get_mut(&id) {
            t.status = status.to_owned();
            t.status_changed_at = Timestamp::now();
        }
    }

    /// Adds an `ACTIVE` `INTERNAL` user; answers its principal.
    pub(crate) fn add_user(&self, tenant: Uuid, email: &str) -> Principal {
        self.put_user(tenant, Uuid::now_v7(), email)
    }

    /// Adds the `ACTIVE` `INTERNAL` user `id`; answers its principal.
    pub(crate) fn put_user(&self, tenant: Uuid, id: Uuid, email: &str) -> Principal {
        let principal = Principal {
            user_id: id,
            tenant_id: tenant,
            email: Some(email.to_owned()),
            user_type: "INTERNAL".to_owned(),
            status: "ACTIVE".to_owned(),
            status_changed_at: Timestamp::now() - jiff::SignedDuration::from_hours(1),
            email_verified: false,
            profile_id: None,
            profile_name: None,
            display_name: Some(email.to_owned()),
            system_permissions: Vec::new(),
            platform_admin: false,
            retired_at: None,
            tenant_module_id: None,
            delegation_profile_id: None,
            assignment: None,
        };
        self.put_principal(principal.clone());
        principal
    }

    /// Adds the `ACTIVE` `SERVICE` principal `id` (kn-dev spec p4/02 C14): no email, a service
    /// profile and a display name; answers it.
    pub(crate) fn put_service(&self, tenant: Uuid, id: Uuid) -> Principal {
        let principal = Principal {
            user_id: id,
            tenant_id: tenant,
            email: None,
            user_type: crate::core_client::SERVICE.to_owned(),
            status: "ACTIVE".to_owned(),
            status_changed_at: Timestamp::now() - jiff::SignedDuration::from_hours(1),
            email_verified: false,
            profile_id: Some(Uuid::now_v7()),
            profile_name: Some("Module service".to_owned()),
            display_name: Some("Module one".to_owned()),
            system_permissions: Vec::new(),
            platform_admin: false,
            retired_at: None,
            tenant_module_id: Some(Uuid::now_v7()),
            delegation_profile_id: Some(Uuid::now_v7()),
            assignment: None,
        };
        self.put_principal(principal.clone());
        principal
    }

    /// Stores `secret` as the client secret of `tenant`'s provider `provider` (the
    /// `identity.oidc-client` capability read, kn-dev spec p5/06 C8).
    pub(crate) fn put_oidc_secret(&self, tenant: Uuid, provider: &str, secret: &str) {
        self.oidc_secrets
            .lock()
            .unwrap()
            .insert((tenant, provider.to_owned()), secret.to_owned());
    }

    /// The capability reads so far.
    pub(crate) fn oidc_secret_reads(&self) -> usize {
        self.oidc_secret_reads.load(Ordering::SeqCst)
    }

    /// The principal core answers for `user`.
    /// Core's via-keyed read of `user` through the install principal `via`: the meet holds
    /// `system`, the read-only meet `read_only` (kn-dev spec p8/06 R5(a)).
    pub(crate) fn put_via(&self, tenant: Uuid, user: Uuid, via: Uuid, system: &[&str], read_only: &[&str]) {
        let owned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        self.via
            .lock()
            .unwrap()
            .insert((tenant, user, via), (owned(system), owned(read_only)));
    }

    /// Every via-keyed read, as `(tenant, user, via)`.
    pub(crate) fn via_reads(&self) -> Vec<(Uuid, Uuid, Uuid)> {
        self.via_reads.lock().unwrap().clone()
    }

    pub(crate) fn principal_of(&self, tenant: Uuid, user: Uuid) -> Principal {
        self.principals.lock().unwrap()[&(tenant, user)].clone()
    }

    /// Serves `keys` as core's `principal-grant` JWKS.
    pub(crate) fn serve_grant_keys(&self, keys: &[&kn_jose::jws::SigningKey]) {
        let set = kn_jose::jwk::KeySet::new(keys.iter().map(|k| k.public_key().clone()).collect());
        *self.grant_keys.lock().unwrap() = serde_json::to_vec(&set.document()).unwrap();
    }

    /// Makes the `principal-grant` JWKS read fail (or succeed again).
    pub(crate) fn fail_grant_keys(&self, failing: bool) {
        self.grant_keys_failing.store(failing, Ordering::SeqCst);
    }

    /// How many times the `principal-grant` JWKS was read.
    pub(crate) fn grant_key_fetches(&self) -> usize {
        self.grant_key_fetches.load(Ordering::SeqCst)
    }

    /// Sets a user's first and last name, as the lookup answers them.
    pub(crate) fn set_names(&self, tenant: Uuid, user: Uuid, first: Option<&str>, last: Option<&str>) {
        self.names
            .lock()
            .unwrap()
            .insert((tenant, user), (first.map(str::to_owned), last.map(str::to_owned)));
    }

    /// A principal, changed by `change` (and its `statusChangedAt` set to now).
    pub(crate) fn change_principal(&self, tenant: Uuid, user: Uuid, change: impl FnOnce(&mut Principal)) {
        let mut principals = self.principals.lock().unwrap();
        if let Some(p) = principals.get_mut(&(tenant, user)) {
            change(p);
            p.status_changed_at = Timestamp::now();
        }
    }

    /// Replaces a principal; a new one gets its root assignment.
    pub(crate) fn put_principal(&self, principal: Principal) {
        let (tenant, user) = (principal.tenant_id, principal.user_id);
        self.principals.lock().unwrap().insert((tenant, user), principal);
        let mut assignments = self.assignments.lock().unwrap();
        if !assignments.iter().any(|a| a.user == user && a.tenant == tenant) {
            assignments.push(StubAssignment {
                tenant,
                user,
                id: root_assignment(tenant, user),
                node: tenant,
                profile: None,
                permissions: None,
                status: "ACTIVE".to_owned(),
                cutoff: None,
                last_used_at: None,
                created_at: Timestamp::now() - jiff::SignedDuration::from_hours(2),
            });
        }
    }

    /// Makes `host` an active custom host of `tenant`, held by `domain` at `node` (kn-dev spec
    /// p9/10 R12); a new holder gets a new generation.
    pub(crate) fn put_custom_host(&self, host: &str, tenant: Uuid, domain: Uuid, node: Uuid) {
        let mut hosts = self.custom_hosts.lock().unwrap();
        let generation = hosts.values().map(|h| h.generation).max().unwrap_or(0) + 1;
        hosts.retain(|_, h| h.domain_id != domain);
        hosts.insert(
            host.to_owned(),
            crate::core_client::CustomHost {
                host: host.to_owned(),
                tenant_id: tenant,
                domain_id: domain,
                org_node_id: node,
                generation,
            },
        );
    }

    /// Releases `host`.
    pub(crate) fn remove_custom_host(&self, host: &str) {
        self.custom_hosts.lock().unwrap().remove(host);
    }

    /// Makes the custom-host read fail (or succeed again).
    pub(crate) fn fail_custom_hosts(&self, failing: bool) {
        self.custom_hosts_failing.store(failing, Ordering::SeqCst);
    }

    /// Adds an email domain of `tenant` at `node`, `ACTIVE` or `PENDING`, naming `method` (kn-dev
    /// spec p9/09 R1).
    pub(crate) fn put_email_domain(&self, tenant: Uuid, domain: &str, node: Uuid, method: Option<&str>, active: bool) {
        let mut domains = self.email_domains.lock().unwrap();
        domains.retain(|d| !(d.tenant == tenant && d.domain == domain));
        domains.push(StubEmailDomain {
            tenant,
            domain: domain.to_owned(),
            node,
            method: method.map(str::to_owned),
            active,
        });
    }

    /// Removes an email domain.
    pub(crate) fn remove_email_domain(&self, tenant: Uuid, domain: &str) {
        self.email_domains
            .lock()
            .unwrap()
            .retain(|d| !(d.tenant == tenant && d.domain == domain));
    }

    /// Sets the node sign-in policy value at `node` (kn-dev spec p9/09 R24).
    pub(crate) fn set_node_policy(&self, node: Uuid, policy: crate::core_client::SignInPolicy) {
        self.node_policies.lock().unwrap().insert(node, policy);
    }

    /// Every sign-in data read's `(discoveryNode, homeRealmDomain)`.
    pub(crate) fn sign_in_queries(&self) -> Vec<(Option<Uuid>, Option<String>)> {
        self.sign_in_queries.lock().unwrap().clone()
    }

    /// Kn-dev spec p9/09 R12, R15, R20, R21 as core answers them: a method without an `id` gets
    /// one derived from its name; a node-bound oidc method gets its subtree's `ACTIVE` domains;
    /// the discovery path, the form flag and the discovered domain.
    fn discovery(&self, tenant: Uuid, query: crate::core_client::sign_in::Query<'_>, value: &mut serde_json::Value) {
        let known = query
            .discovery_node
            .filter(|node| self.nodes.lock().unwrap().contains_key(node));
        let path = known.map_or_else(|| vec![tenant], |node| self.path_of(tenant, node));
        let domains: Vec<StubEmailDomain> = self
            .email_domains
            .lock()
            .unwrap()
            .iter()
            .filter(|d| d.tenant == tenant)
            .cloned()
            .collect();
        let mut method_nodes: HashMap<String, Option<Uuid>> = HashMap::new();
        if let Some(methods) = value.get_mut("methods").and_then(serde_json::Value::as_array_mut) {
            for method in methods {
                let name = method["name"].as_str().unwrap_or_default().to_owned();
                if method.get("id").is_none() {
                    method["id"] = serde_json::json!(stub_method_id(&name));
                }
                let node = method
                    .get("orgNodeId")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|n| Uuid::parse_str(n).ok());
                method_nodes.insert(name, node);
                if let (Some(node), Some(oidc)) = (node, method.get_mut("oidc").filter(|o| o.is_object()))
                    && oidc.get("emailDomains").is_none()
                {
                    let mut list: Vec<String> = domains
                        .iter()
                        .filter(|d| d.active && self.path_of(tenant, d.node).contains(&node))
                        .map(|d| d.domain.clone())
                        .collect();
                    list.sort();
                    oidc["emailDomains"] = serde_json::json!(list);
                }
            }
        }
        value["discoveryPath"] = serde_json::json!(path);
        value["homeRealmForm"] = serde_json::json!(domains.iter().any(|d| d.active && d.method.is_some()));
        let discovery = *path.first().unwrap_or(&tenant);
        let found = query.home_realm_domain.and_then(|domain| {
            domains.iter().find(|d| {
                d.active
                    && d.domain == domain
                    && self.path_of(tenant, d.node).contains(&discovery)
                    && d.method.as_ref().is_some_and(|m| {
                        method_nodes
                            .get(m)
                            .is_some_and(|node| node.is_none_or(|n| self.path_of(tenant, d.node).contains(&n)))
                    })
            })
        });
        value["homeRealm"] = match found {
            Some(d) => serde_json::json!({"domain": d.domain, "orgNodeId": d.node, "method": d.method}),
            None => serde_json::Value::Null,
        };
    }

    /// The ids of `node` and its ancestors, nearest first, `tenant` (the root) last.
    pub(crate) fn path_of(&self, tenant: Uuid, node: Uuid) -> Vec<Uuid> {
        let nodes = self.nodes.lock().unwrap();
        let mut out = Vec::new();
        let mut at = Some(node);
        while let Some(id) = at {
            if id == tenant {
                break;
            }
            let Some(n) = nodes.get(&id) else { break };
            out.push(id);
            at = n.parent;
        }
        out.push(tenant);
        out
    }

    /// The policy at a path, combined as core combines it (R24): `allowedMethods` intersects,
    /// `mfaRequired` is any, the password keys the strictest.
    fn policy_at(&self, path: &[Uuid]) -> crate::core_client::SignInPolicy {
        let policies = self.node_policies.lock().unwrap();
        let mut out = crate::core_client::SignInPolicy::default();
        for node in path.iter().rev() {
            let Some(p) = policies.get(node) else { continue };
            out.mfa_required |= p.mfa_required;
            if let Some(list) = &p.allowed_methods {
                out.allowed_methods = Some(match out.allowed_methods.take() {
                    None => list.clone(),
                    Some(have) => have.into_iter().filter(|m| list.contains(m)).collect(),
                });
            }
            if let Some(password) = &p.password {
                out.password = Some(match out.password.take() {
                    None => password.clone(),
                    Some(have) => crate::password::policy::strictest_node(&have, password),
                });
            }
        }
        out
    }

    /// Adds an org node under `parent` (`None`: the root); answers its id.
    pub(crate) fn add_node(&self, name: &str, parent: Option<Uuid>) -> Uuid {
        let id = Uuid::now_v7();
        self.nodes.lock().unwrap().insert(
            id,
            StubNode {
                name: name.to_owned(),
                parent,
                suspended: false,
                cutoff: None,
            },
        );
        id
    }

    /// Adds an `ACTIVE` assignment of `user` at `node` with the profile `profile` and the system
    /// permissions `permissions`; answers its id.
    pub(crate) fn add_assignment(
        &self,
        tenant: Uuid,
        user: Uuid,
        node: Uuid,
        profile: &str,
        permissions: &[&str],
    ) -> Uuid {
        let id = Uuid::now_v7();
        self.assignments.lock().unwrap().push(StubAssignment {
            tenant,
            user,
            id,
            node,
            profile: Some((Uuid::now_v7(), profile.to_owned())),
            permissions: Some(permissions.iter().map(|p| (*p).to_owned()).collect()),
            status: "ACTIVE".to_owned(),
            cutoff: None,
            last_used_at: None,
            created_at: Timestamp::now(),
        });
        id
    }

    /// Kn-dev spec p9/07 R18, as the stub knows it: `user` holds no platform-admin grant and at
    /// least one assignment, each at a node strictly below `node`.
    fn owned_below(&self, tenant: Uuid, node: Uuid, user: Uuid) -> bool {
        let granted = self
            .principals
            .lock()
            .unwrap()
            .get(&(tenant, user))
            .is_some_and(|p| p.platform_admin);
        if granted {
            return false;
        }
        let nodes = self.nodes.lock().unwrap();
        let below = |mut at: Uuid| {
            while let Some(parent) = nodes.get(&at).and_then(|n| n.parent) {
                if parent == node {
                    return true;
                }
                at = parent;
            }
            false
        };
        let held: Vec<Uuid> = self
            .assignments
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.tenant == tenant && a.user == user)
            .map(|a| a.node)
            .collect();
        !held.is_empty() && held.into_iter().all(below)
    }

    /// Changes an assignment.
    pub(crate) fn change_assignment(&self, id: Uuid, change: impl FnOnce(&mut StubAssignment)) {
        if let Some(a) = self.assignments.lock().unwrap().iter_mut().find(|a| a.id == id) {
            change(a);
        }
    }

    /// Suspends an assignment: its status and its cutoff, now (R34).
    pub(crate) fn suspend_assignment(&self, id: Uuid, at: Timestamp) {
        self.change_assignment(id, |a| {
            a.status = "SUSPENDED".to_owned();
            a.cutoff = Some(at);
        });
    }

    /// Resumes an assignment: the cutoff stays (R34).
    pub(crate) fn resume_assignment(&self, id: Uuid) {
        self.change_assignment(id, |a| a.status = "ACTIVE".to_owned());
    }

    /// Removes an assignment.
    pub(crate) fn remove_assignment(&self, id: Uuid) {
        self.assignments.lock().unwrap().retain(|a| a.id != id);
    }

    /// Suspends (or resumes) a node; suspending stamps its cutoff `at` (R34).
    pub(crate) fn suspend_node(&self, id: Uuid, suspended: bool, at: Timestamp) {
        if let Some(n) = self.nodes.lock().unwrap().get_mut(&id) {
            n.suspended = suspended;
            if suspended {
                n.cutoff = Some(at);
            }
        }
    }

    /// The assignment uses recorded so far (R16).
    pub(crate) fn assignment_uses(&self) -> Vec<(Uuid, Uuid)> {
        self.assignment_uses.lock().unwrap().clone()
    }

    /// Makes the use record fail (or succeed again).
    pub(crate) fn fail_assignment_uses(&self, failing: bool) {
        self.uses_failing.store(failing, Ordering::SeqCst);
    }

    /// A node and its ancestors, nearest first.
    fn chain(&self, node: Uuid) -> Vec<StubNode> {
        let nodes = self.nodes.lock().unwrap();
        let mut out = Vec::new();
        let mut at = Some(node);
        while let Some(id) = at {
            let Some(n) = nodes.get(&id) else { break };
            out.push(n.clone());
            at = n.parent;
        }
        out
    }

    /// The state core answers for `a`: status, effective suspension, effective cutoff.
    fn state_of(&self, a: &StubAssignment) -> crate::core_client::AssignmentState {
        let chain = self.chain(a.node);
        let cutoff = chain.iter().filter_map(|n| n.cutoff).chain(a.cutoff).max();
        crate::core_client::AssignmentState {
            id: a.id,
            org_node_id: a.node,
            status: a.status.clone(),
            effectively_suspended: chain.iter().any(|n| n.suspended),
            access_cutoff_at: cutoff,
        }
    }

    /// `a`'s profile, for `principal`.
    fn profile_of(a: &StubAssignment, principal: &Principal) -> (Uuid, String) {
        a.profile.clone().unwrap_or_else(|| {
            (
                principal.profile_id.unwrap_or_else(default_profile_id),
                principal
                    .profile_name
                    .clone()
                    .unwrap_or_else(|| DEFAULT_PROFILE.to_owned()),
            )
        })
    }

    /// The live assignments of `principal`, as the lookup answers them (R33).
    fn live_of(&self, principal: &Principal) -> Vec<crate::core_client::LiveAssignment> {
        let assignments: Vec<StubAssignment> = self
            .assignments
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.tenant == principal.tenant_id && a.user == principal.user_id)
            .cloned()
            .collect();
        let mut live: Vec<_> = assignments
            .iter()
            .filter(|a| {
                let state = self.state_of(a);
                state.status == "ACTIVE" && !state.effectively_suspended
            })
            .map(|a| {
                let (profile_id, profile_name) = Self::profile_of(a, principal);
                let root = a.node == a.tenant;
                crate::core_client::LiveAssignment {
                    id: a.id,
                    org_node_id: a.node,
                    org_node_name: if root {
                        "Company".to_owned()
                    } else {
                        self.chain(a.node).first().map(|n| n.name.clone()).unwrap_or_default()
                    },
                    org_node_type_display_name: if root { "Company" } else { "Team" }.to_owned(),
                    profile_id,
                    profile_name,
                    last_used_at: a.last_used_at,
                    created_at: a.created_at,
                    org_node_path: self.path_of(a.tenant, a.node),
                    sign_in_policy: Some(self.policy_at(&self.path_of(a.tenant, a.node))),
                }
            })
            .collect();
        live.sort_by(|x, y| {
            y.last_used_at
                .cmp(&x.last_used_at)
                .then(x.org_node_name.cmp(&y.org_node_name))
        });
        live
    }

    /// `principal` as core answers it with `at` (C14): the assignment's profile, permissions and
    /// flag, or none of them.
    fn principal_with(&self, mut principal: Principal, at: Option<crate::core_client::At>) -> Principal {
        let found = at.and_then(|at| {
            self.assignments
                .lock()
                .unwrap()
                .iter()
                .find(|a| {
                    a.tenant == principal.tenant_id
                        && a.user == principal.user_id
                        && match at {
                            crate::core_client::At::Root => a.node == a.tenant,
                            crate::core_client::At::Assignment(id) => a.id == id,
                        }
                })
                .cloned()
        });
        match found {
            Some(a) => {
                let (profile_id, profile_name) = Self::profile_of(&a, &principal);
                principal.profile_id = Some(profile_id);
                principal.profile_name = Some(profile_name);
                if let Some(permissions) = &a.permissions {
                    principal.system_permissions.clone_from(permissions);
                }
                principal.platform_admin = principal.platform_admin && a.node == a.tenant;
                principal.assignment = Some(self.state_of(&a));
            }
            None => {
                principal.profile_id = None;
                principal.profile_name = None;
                principal.system_permissions = Vec::new();
                principal.platform_admin = false;
                principal.assignment = None;
            }
        }
        principal
    }

    /// Makes every call fail as unavailable (or succeed again).
    pub(crate) fn set_failing(&self, failing: bool) {
        *self.failing.lock().unwrap() = failing;
    }

    /// Makes the principal read of `user` alone fail as unavailable.
    pub(crate) fn fail_principal(&self, user: Uuid) {
        self.failing_principals.lock().unwrap().insert(user);
    }

    /// Removes a principal: core answers `404` for it from now on.
    pub(crate) fn remove_principal(&self, tenant: Uuid, user: Uuid) {
        self.principals.lock().unwrap().remove(&(tenant, user));
    }

    /// Makes the lookup of `login` answer `user`'s principal (`None`: `404`), whatever the
    /// principals' emails say: a login that moved to another user, or vanished, between two calls.
    pub(crate) fn answer_lookup_with(&self, tenant: Uuid, login: &str, user: Option<Uuid>) {
        self.lookups
            .lock()
            .unwrap()
            .insert((tenant, login.to_ascii_lowercase()), user);
    }

    /// Every recorded login, as `(tenant, user)`.
    pub(crate) fn logins(&self) -> Vec<(Uuid, Uuid)> {
        self.logins.lock().unwrap().clone()
    }

    fn check(&self) -> Result<(), CoreError> {
        if *self.failing.lock().unwrap() {
            Err(CoreError::Unavailable("stub failing".to_owned()))
        } else {
            Ok(())
        }
    }
}

impl CoreApi for StubCore {
    fn impersonation_check<'a>(
        &'a self,
        tenant: Uuid,
        request: &'a crate::core_client::impersonation::Check,
    ) -> BoxFuture<'a, Result<crate::core_client::impersonation::Allowed, crate::core_client::impersonation::CheckError>>
    {
        use crate::core_client::impersonation::CheckError;
        Box::pin(async move {
            self.impersonation_requests
                .lock()
                .unwrap()
                .push((tenant, serde_json::to_value(request).unwrap()));
            if self.check().is_err() {
                return Err(CheckError::Unavailable("stub failing".to_owned()));
            }
            let answer = self.impersonation.lock().unwrap().clone();
            let answer = answer.ok_or_else(|| CheckError::Unavailable("no answer".to_owned()))?;
            answer(tenant, request)
        })
    }

    fn provision_federated_user<'a>(
        &'a self,
        tenant: Uuid,
        request: &'a crate::core_client::provisioning::Request,
    ) -> BoxFuture<
        'a,
        Result<crate::core_client::provisioning::Provisioned, crate::core_client::provisioning::ProvisionError>,
    > {
        use crate::core_client::provisioning::ProvisionError;
        Box::pin(async move {
            self.provision_requests
                .lock()
                .unwrap()
                .push((tenant, serde_json::to_value(request).unwrap()));
            if self.check().is_err() {
                return Err(ProvisionError::Unavailable("stub failing".to_owned()));
            }
            let answer = self.provisioning.lock().unwrap().clone();
            let answer = answer.ok_or_else(|| ProvisionError::Unavailable("no answer".to_owned()))?;
            let provisioned = answer(tenant, request)?;
            // Core's write: the user a create answers exists from now on; a reapply's profile.
            let user = &provisioned.user;
            let mut principals = self.principals.lock().unwrap();
            let entry = principals.entry((tenant, user.user_id)).or_insert_with(|| Principal {
                user_id: user.user_id,
                tenant_id: tenant,
                email: Some(user.email.clone()),
                user_type: user.user_type.clone(),
                status: user.status.clone(),
                status_changed_at: user.status_changed_at,
                email_verified: false,
                profile_id: None,
                profile_name: None,
                display_name: Some(user.display_name.clone()),
                system_permissions: Vec::new(),
                platform_admin: false,
                retired_at: None,
                tenant_module_id: None,
                delegation_profile_id: None,
                assignment: None,
            });
            entry.profile_id = user.profile_id;
            entry.profile_name.clone_from(&user.profile_name);
            let principal = entry.clone();
            drop(principals);
            self.put_principal(principal);
            Ok(provisioned)
        })
    }

    fn security_admit(
        &self,
        request: crate::core_client::security::AdmissionRequest,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<crate::core_client::security::CallerAdmission, crate::core_client::security::Error>> {
        Box::pin(async move {
            if *self.failing.lock().unwrap() {
                return Err(crate::core_client::security::Error::Unavailable);
            }

            use crate::core_client::security::{Error, testing as fixtures};
            self.security_requests
                .lock()
                .unwrap()
                .push(serde_json::to_value(&request).unwrap());
            let (db, ttl) = self.security.lock().unwrap().clone().ok_or(Error::Unavailable)?;
            let (tenant, user) = fixtures::actor(&request);
            let caller = self
                .principals
                .lock()
                .unwrap()
                .get(&(tenant, user))
                .cloned()
                .ok_or(Error::Unauthorized)?;
            if !caller.is_active_internal() {
                return Err(Error::Unauthorized);
            }
            // Kn-dev spec p9/07 R24, as core decides: the bound assignment's node and profile.
            // An assignment the stub does not hold is the root one (`default_binding`).
            let bound = self
                .assignments
                .lock()
                .unwrap()
                .iter()
                .find(|a| a.tenant == tenant && a.user == user && a.id == fixtures::assignment(&request))
                .cloned();
            let node = bound.as_ref().map_or(tenant, |a| a.node);
            let root = node == tenant;
            // (1) the own branch; kn-dev spec p5/03 C11: another tenant's user is never a
            // verification target.
            let own = request.is_own();
            if request.action() == crate::core_client::security::Action::EmailVerification
                && fixtures::target(&request) != tenant
            {
                return Err(Error::Forbidden);
            }
            if !own && root {
                // (2) a root binding as before.
                if (!caller.platform_admin && !caller.has(crate::claim::MANAGE_USERS))
                    || (fixtures::target(&request) != tenant && !caller.platform_admin)
                {
                    return Err(Error::Forbidden);
                }
            } else if !own {
                // (3) below the root, the bound profile's MANAGE_USERS; (4) an owned user only.
                let manages = bound
                    .as_ref()
                    .and_then(|a| a.permissions.as_ref())
                    .is_some_and(|p| p.iter().any(|p| p == crate::claim::MANAGE_USERS));
                if !manages {
                    return Err(Error::Forbidden);
                }
                let owned = fixtures::target_user(&request)
                    .is_some_and(|target| target != user && self.owned_below(tenant, node, target));
                if !owned
                    || fixtures::target(&request) != tenant
                    || request.action() == crate::core_client::security::Action::ClaimFirstPassword
                {
                    return Err(Error::NotFound);
                }
            }
            let platform_admin = root && caller.platform_admin;
            let tenant = kn_db::TenantId::from_uuid(tenant).map_err(|_| Error::Unavailable)?;
            let scope = crate::store::scope(tenant);
            let mut tx = tokio::time::timeout_at(deadline, db.begin_tenant(&scope, kn_db::NodeBinding::root("test")))
                .await
                .map_err(|_| Error::Unavailable)?
                .map_err(|_| Error::Unavailable)?;
            tx.bound_security_deadline(deadline).map_err(|_| Error::Unavailable)?;
            tx.security_metadata_shared(tenant)
                .await
                .map_err(|_| Error::Unavailable)?;
            let row = core_identity_data::security::target(&mut tx, user)
                .await
                .map_err(|_| Error::Unavailable)?
                .ok_or(Error::Unauthorized)?;
            // R2: the bound assignment's profile, never `platform_user.profile_id`.
            if !row.tenant_active || row.status != "ACTIVE" || row.user_type != "INTERNAL" {
                return Err(Error::Unauthorized);
            }
            let profile = bound
                .as_ref()
                .and_then(|a| a.profile.as_ref().map(|(id, _)| *id))
                .or(caller.profile_id)
                .or(row.profile_id)
                .unwrap_or_else(default_profile_id);
            let now = crate::store::sql::fresh_now(&mut tx)
                .await
                .map_err(|_| Error::Unavailable)?;
            let admission = fixtures::admission_fixture(request, &row, profile, platform_admin, now, ttl, deadline)?;
            tx.rollback().await.map_err(|_| Error::Unavailable)?;
            Ok(admission)
        })
    }
    fn security_subject(
        &self,
        tenant: Uuid,
        user: Uuid,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<crate::core_client::security::SubjectObservation, crate::core_client::security::Error>>
    {
        Box::pin(async move {
            if *self.failing.lock().unwrap() || self.subjects_failing.load(Ordering::SeqCst) {
                return Err(crate::core_client::security::Error::Unavailable);
            }

            use crate::core_client::security::{Error, testing as fixtures};
            self.subject_asked.lock().unwrap().push(user);
            let delay = *self.subject_delay.lock().unwrap();
            if let Some((low, high)) = delay {
                let spread = u64::try_from((high - low).as_millis()).unwrap_or(1).max(1);
                tokio::time::sleep(low + std::time::Duration::from_millis(crate::util::random_below(spread))).await;
            }
            let pause = self.security_subject_pauses.lock().unwrap().get(&user).cloned();
            if let Some((entered, release)) = pause {
                entered.notify_one();
                release.notified().await;
            }
            let (db, ttl) = self.security.lock().unwrap().clone().ok_or(Error::Unavailable)?;
            let protected = self
                .principals
                .lock()
                .unwrap()
                .get(&(tenant, user))
                .is_some_and(|p| p.platform_admin);
            let tenant = kn_db::TenantId::from_uuid(tenant).map_err(|_| Error::Unavailable)?;
            let scope = crate::store::scope(tenant);
            let mut tx = tokio::time::timeout_at(deadline, db.begin_tenant(&scope, kn_db::NodeBinding::root("test")))
                .await
                .map_err(|_| Error::Unavailable)?
                .map_err(|_| Error::Unavailable)?;
            tx.bound_security_deadline(deadline).map_err(|_| Error::Unavailable)?;
            tx.security_metadata_shared(tenant)
                .await
                .map_err(|_| Error::Unavailable)?;
            let mut row = core_identity_data::security::target(&mut tx, user)
                .await
                .map_err(|_| Error::Unavailable)?
                .ok_or(Error::NotFound)?;
            let stale = self
                .stale_subjects
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
                .is_ok();
            if stale {
                row.coordination.revision = "999999999".to_owned();
            }
            let now = crate::store::sql::fresh_now(&mut tx)
                .await
                .map_err(|_| Error::Unavailable)?;
            let observation = fixtures::subject_fixture(&row, protected, now, ttl, deadline)?;
            tx.rollback().await.map_err(|_| Error::Unavailable)?;
            Ok(observation)
        })
    }
    fn automatic_policy(
        &self,
        tenant: Uuid,
        origin: crate::core_client::security::Origin,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<crate::core_client::security::AutomaticPolicy, crate::core_client::security::Error>> {
        Box::pin(async move {
            use crate::core_client::security::{Error, testing as fixtures};
            self.automatic_calls.fetch_add(1, Ordering::SeqCst);
            if *self.failing.lock().unwrap() {
                return Err(Error::Unavailable);
            }
            let value = self.automatic_value.lock().unwrap().ok_or(Error::Unavailable)?;
            let (db, ttl) = self.security.lock().unwrap().clone().ok_or(Error::Unavailable)?;
            let scope = crate::store::scope(kn_db::TenantId::from_uuid(tenant).map_err(|_| Error::Unavailable)?);
            let mut tx = db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .map_err(|_| Error::Unavailable)?;
            tx.bound_security_deadline(deadline).map_err(|_| Error::Unavailable)?;
            let now = crate::store::sql::fresh_now(&mut tx)
                .await
                .map_err(|_| Error::Unavailable)?;
            let result = fixtures::automatic_fixture(tenant, origin, value, now, ttl, deadline)?;
            tx.rollback().await.map_err(|_| Error::Unavailable)?;
            Ok(result)
        })
    }
    fn password_policy(
        &self,
        tenant: Uuid,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<crate::core_client::security::PasswordPolicy, crate::core_client::security::Error>> {
        Box::pin(async move {
            if *self.failing.lock().unwrap() {
                return Err(crate::core_client::security::Error::Unavailable);
            }

            use crate::core_client::security::{Error, testing as fixtures};
            let (db, ttl) = self.security.lock().unwrap().clone().ok_or(Error::Unavailable)?;
            let scope = crate::store::scope(kn_db::TenantId::from_uuid(tenant).map_err(|_| Error::Unavailable)?);
            let mut tx = db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .map_err(|_| Error::Unavailable)?;
            tx.bound_security_deadline(deadline).map_err(|_| Error::Unavailable)?;
            let now = crate::store::sql::fresh_now(&mut tx)
                .await
                .map_err(|_| Error::Unavailable)?;
            let overrides = serde_json::Value::Object(self.password_overrides.lock().unwrap().clone());
            let result = fixtures::password_fixture_with(tenant, now, ttl, deadline, overrides)?;
            tx.rollback().await.map_err(|_| Error::Unavailable)?;
            Ok(result)
        })
    }
    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CoreError>> {
        Box::pin(async move {
            self.check()?;
            Ok(self.tenants.lock().unwrap().values().cloned().collect())
        })
    }

    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.tenants
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .ok_or(CoreError::NotFound)
        })
    }

    fn connected_apps<'a>(
        &'a self,
        tenant: Option<Uuid>,
        after: Option<&'a str>,
    ) -> BoxFuture<'a, Result<crate::core_client::ConnectedAppPage, CoreError>> {
        Box::pin(async move {
            if self.apps_failing.load(Ordering::SeqCst) {
                return Err(CoreError::Unavailable("stub failing".to_owned()));
            }
            let routable: HashSet<Uuid> = self
                .tenants
                .lock()
                .unwrap()
                .values()
                .filter(|t| t.is_routable())
                .map(|t| t.id)
                .collect();
            let mut rows: Vec<_> = self
                .apps
                .lock()
                .unwrap()
                .iter()
                .filter(|a| routable.contains(&a.tenant_id) && tenant.is_none_or(|t| t == a.tenant_id))
                .cloned()
                .collect();
            rows.sort_by_key(|a| (a.tenant_id, a.app_id));
            // Pages of two, so a test exercises the cursor.
            let cursor = |a: &crate::core_client::ConnectedApp| format!("{}.{}", a.tenant_id, a.app_id);
            let start = after.map_or(0, |after| {
                rows.iter()
                    .position(|a| cursor(a) == after)
                    .map_or(rows.len(), |i| i + 1)
            });
            let page: Vec<_> = rows.iter().skip(start).take(2).cloned().collect();
            let next = (start + page.len() < rows.len())
                .then(|| page.last().map(cursor))
                .flatten();
            Ok(crate::core_client::ConnectedAppPage { data: page, next })
        })
    }

    fn oauth_resource<'a>(
        &'a self,
        tenant: Uuid,
        resource: &'a str,
        caller: Option<Uuid>,
    ) -> BoxFuture<'a, Result<crate::core_client::OauthResource, CoreError>> {
        Box::pin(async move {
            self.resource_reads
                .lock()
                .unwrap()
                .push((tenant, resource.to_owned(), caller));
            if self.resources_failing.load(Ordering::SeqCst) {
                return Err(CoreError::Unavailable("stub failing".to_owned()));
            }
            let mut found = self
                .resources
                .lock()
                .unwrap()
                .iter()
                .find(|(t, r)| *t == tenant && r.resource == resource)
                .map(|(_, r)| r.clone())
                .ok_or(CoreError::NotFound)?;
            found.caller_holds = caller.map(|c| !self.resource_denied.lock().unwrap().contains(&c));
            Ok(found)
        })
    }

    fn connected_app(
        &self,
        tenant: Uuid,
        app: Uuid,
        caller: Option<Uuid>,
    ) -> BoxFuture<'_, Result<crate::core_client::ConnectedApp, CoreError>> {
        Box::pin(async move {
            self.app_reads.lock().unwrap().push((tenant, app, caller));
            if self.apps_failing.load(Ordering::SeqCst) {
                return Err(CoreError::Unavailable("stub failing".to_owned()));
            }
            let routable = self
                .tenants
                .lock()
                .unwrap()
                .get(&tenant)
                .is_some_and(|t| t.is_routable());
            let found = self
                .apps
                .lock()
                .unwrap()
                .iter()
                .find(|a| a.tenant_id == tenant && a.app_id == app)
                .cloned();
            let mut found = found.filter(|_| routable).ok_or(CoreError::NotFound)?;
            if caller.is_some() {
                found.caller_covers = Some(self.covers.lock().unwrap().get(&app).copied().unwrap_or(true));
            }
            Ok(found)
        })
    }

    fn module_call_jwks(&self) -> BoxFuture<'_, Result<bytes::Bytes, CoreError>> {
        Box::pin(async move {
            let body = self.module_call_keys.lock().unwrap().clone();
            if body.is_empty() {
                return Ok(bytes::Bytes::from_static(b"{\"keys\":[]}"));
            }
            Ok(bytes::Bytes::from(body))
        })
    }

    fn principal_grant_jwks(&self) -> BoxFuture<'_, Result<bytes::Bytes, CoreError>> {
        Box::pin(async move {
            self.grant_key_fetches.fetch_add(1, Ordering::SeqCst);
            if self.grant_keys_failing.load(Ordering::SeqCst) {
                return Err(CoreError::Unavailable("stub failing".to_owned()));
            }
            let body = self.grant_keys.lock().unwrap().clone();
            if body.is_empty() {
                return Ok(bytes::Bytes::from_static(b"{\"keys\":[]}"));
            }
            Ok(bytes::Bytes::from(body))
        })
    }

    fn oidc_client_secret<'a>(
        &'a self,
        tenant: Uuid,
        provider: &'a str,
    ) -> BoxFuture<'a, Result<Secret<String>, CoreError>> {
        Box::pin(async move {
            self.oidc_secret_reads.fetch_add(1, Ordering::SeqCst);
            if *self.failing.lock().unwrap() {
                return Err(CoreError::Unavailable("stub failing".to_owned()));
            }
            self.oidc_secrets
                .lock()
                .unwrap()
                .get(&(tenant, provider.to_owned()))
                .map(|s| Secret::new(s.clone()))
                .ok_or(CoreError::NotFound)
        })
    }

    fn sign_in_data<'a>(
        &'a self,
        tenant: Uuid,
        query: crate::core_client::sign_in::Query<'a>,
        locales: &'a [String],
    ) -> BoxFuture<'a, Result<crate::core_client::sign_in::SignInData, crate::core_client::sign_in::SignInDataError>>
    {
        use crate::core_client::sign_in::SignInDataError;
        let org_node = query.org_node;
        Box::pin(async move {
            self.sign_in_reads.lock().unwrap().push((tenant, locales.to_vec()));
            self.sign_in_nodes.lock().unwrap().push(org_node);
            self.sign_in_queries
                .lock()
                .unwrap()
                .push((query.discovery_node, query.home_realm_domain.map(str::to_owned)));
            if *self.failing.lock().unwrap() {
                return Err(SignInDataError::Unavailable("stub failing".to_owned()));
            }
            let answer = self.sign_in.lock().unwrap().clone();
            let mut value = match answer {
                SignInStub::Seeded => seeded_sign_in(),
                SignInStub::Data(value) => value,
                SignInStub::Fail => return Err(SignInDataError::Unavailable("stub failing".to_owned())),
                SignInStub::Hang => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    return Err(SignInDataError::Unavailable("timed out".to_owned()));
                }
                SignInStub::NotActive => {
                    return Err(crate::core_client::sign_in::not_found(
                        br#"{"reason":"tenant-not-active"}"#,
                    ));
                }
                SignInStub::RouteMissing => return Err(crate::core_client::sign_in::not_found(b"")),
            };
            value["tenantId"] = serde_json::json!(tenant);
            // R14, C11: a node the stub knows answers its own brand and names itself; any other
            // (none, the root, an unknown id) answers the root's.
            let at = org_node.filter(|node| self.nodes.lock().unwrap().contains_key(node));
            let brands = self.brands.lock().unwrap();
            let brand = brands.get(&at.unwrap_or(tenant)).cloned();
            if value.get("orgNodeId").is_none() || at.is_some() {
                value["orgNodeId"] = serde_json::json!(at);
            }
            if value.get("brandName").is_none() || brand.is_some() {
                value["brandName"] = serde_json::json!(brand);
            }
            drop(brands);
            self.discovery(tenant, query, &mut value);
            serde_json::from_value(value).map_err(|e| SignInDataError::Unavailable(e.to_string()))
        })
    }

    fn principal_via(
        &self,
        tenant: Uuid,
        user: Uuid,
        via: Uuid,
        assignment: Uuid,
    ) -> BoxFuture<'_, Result<crate::core_client::plans::ViaPrincipal, CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.via_reads.lock().unwrap().push((tenant, user, via));
            let (system, read_only) = self
                .via
                .lock()
                .unwrap()
                .get(&(tenant, user, via))
                .cloned()
                .ok_or(CoreError::NotFound)?;
            let found = self
                .principals
                .lock()
                .unwrap()
                .get(&(tenant, user))
                .cloned()
                .ok_or(CoreError::NotFound)?;
            let mut principal = self.principal_with(found, Some(crate::core_client::At::Assignment(assignment)));
            // The meet: what the caller holds and the install grants.
            principal.system_permissions.retain(|p| system.contains(p));
            principal.platform_admin = false;
            let own = principal.system_permissions.clone();
            let read_only = read_only.into_iter().filter(|p| !own.contains(p)).collect();
            Ok(crate::core_client::plans::ViaPrincipal {
                principal,
                read_only_system_permissions: read_only,
                via,
            })
        })
    }

    fn reserve_plan<'a>(
        &'a self,
        plan: Uuid,
        reservation: &'a crate::core_client::plans::Reservation,
    ) -> BoxFuture<'a, Result<crate::core_client::plans::Reserved, CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.reservations.lock().unwrap().push((plan, reservation.clone()));
            self.reservation_answer
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(Ok(crate::core_client::plans::Reserved::Reserved))
                .map_err(CoreError::Unavailable)
        })
    }

    fn plan_outcome<'a>(
        &'a self,
        plan: Uuid,
        tenant: Uuid,
        status: u16,
        codes: &'a [String],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            self.outcomes
                .lock()
                .unwrap()
                .push((plan, tenant, status, codes.to_vec()));
            Ok(())
        })
    }

    fn principal(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<Principal, CoreError>> {
        Box::pin(async move {
            self.check()?;
            let active = self.principal_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.principal_peak.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(
                self.principal_delay_ms.load(Ordering::SeqCst) as u64,
            ))
            .await;
            self.principal_active.fetch_sub(1, Ordering::SeqCst);
            if self.failing_principals.lock().unwrap().contains(&user) {
                return Err(CoreError::Unavailable("stub failing for this user".to_owned()));
            }
            let found = self
                .principals
                .lock()
                .unwrap()
                .get(&(tenant, user))
                .cloned()
                .ok_or(CoreError::NotFound)?;
            // Kn-dev spec p9/02 C14: without `orgAssignment`, the status fields only.
            Ok(self.principal_with(found, None))
        })
    }

    fn principal_at(
        &self,
        tenant: Uuid,
        user: Uuid,
        at: crate::core_client::At,
    ) -> BoxFuture<'_, Result<Principal, CoreError>> {
        Box::pin(async move {
            self.check()?;
            // A read at an assignment is a principal read: the same tracked delay and peak.
            let active = self.principal_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.principal_peak.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(
                self.principal_delay_ms.load(Ordering::SeqCst) as u64,
            ))
            .await;
            self.principal_active.fetch_sub(1, Ordering::SeqCst);
            if self.failing_principals.lock().unwrap().contains(&user) {
                return Err(CoreError::Unavailable("stub failing for this user".to_owned()));
            }
            self.assignment_reads.lock().unwrap().push((
                tenant,
                user,
                match at {
                    crate::core_client::At::Root => None,
                    crate::core_client::At::Assignment(id) => Some(id),
                },
            ));
            let found = self
                .principals
                .lock()
                .unwrap()
                .get(&(tenant, user))
                .cloned()
                .ok_or(CoreError::NotFound)?;
            Ok(self.principal_with(found, Some(at)))
        })
    }

    fn record_assignment_use(&self, tenant: Uuid, assignment: Uuid) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            self.check()?;
            if self.uses_failing.load(Ordering::SeqCst) {
                return Err(CoreError::Unavailable("stub: uses failing".to_owned()));
            }
            self.assignment_uses.lock().unwrap().push((tenant, assignment));
            self.change_assignment(assignment, |a| a.last_used_at = Some(Timestamp::now()));
            Ok(())
        })
    }

    fn custom_hosts<'a>(
        &'a self,
        after: Option<&'a str>,
        domain: Option<Uuid>,
    ) -> BoxFuture<'a, Result<crate::core_client::CustomHostPage, CoreError>> {
        Box::pin(async move {
            self.check()?;
            if self.custom_hosts_failing.load(Ordering::SeqCst) {
                return Err(CoreError::Unavailable("custom hosts failing".to_owned()));
            }
            let hosts = self.custom_hosts.lock().unwrap();
            let size = usize::try_from(crate::core_client::CUSTOM_HOSTS_PAGE_SIZE).unwrap();
            let mut data: Vec<crate::core_client::CustomHost> = hosts
                .values()
                .filter(|h| domain.is_none_or(|d| h.domain_id == d))
                .filter(|h| after.is_none_or(|a| h.host.as_str() > a))
                .take(size + 1)
                .cloned()
                .collect();
            let next = if data.len() > size {
                data.truncate(size);
                data.last().map(|h| h.host.clone())
            } else {
                None
            };
            Ok(crate::core_client::CustomHostPage { data, next })
        })
    }

    fn org_node_subtree(
        &self,
        _tenant: Uuid,
        node: Uuid,
    ) -> BoxFuture<'_, Result<Vec<crate::core_client::SubtreeNode>, CoreError>> {
        Box::pin(async move {
            self.check()?;
            let ids: Vec<Uuid> = self.nodes.lock().unwrap().keys().copied().collect();
            let mut out = Vec::new();
            for id in ids {
                let under = {
                    let nodes = self.nodes.lock().unwrap();
                    let mut at = Some(id);
                    let mut found = false;
                    while let Some(current) = at {
                        if current == node {
                            found = true;
                            break;
                        }
                        at = nodes.get(&current).and_then(|n| n.parent);
                    }
                    found
                };
                if under {
                    let cutoff = self.chain(id).iter().filter_map(|n| n.cutoff).max();
                    out.push(crate::core_client::SubtreeNode {
                        id,
                        access_cutoff_at: cutoff,
                    });
                }
            }
            Ok(out)
        })
    }

    fn lookup<'a>(&'a self, tenant: Uuid, login: &'a str) -> BoxFuture<'a, Result<LoginMatch, CoreError>> {
        Box::pin(async move {
            self.check()?;
            let principals = self.principals.lock().unwrap();
            let redirected = self
                .lookups
                .lock()
                .unwrap()
                .get(&(tenant, login.to_ascii_lowercase()))
                .copied();
            let found = match redirected {
                Some(user) => user
                    .and_then(|user| principals.get(&(tenant, user)))
                    .ok_or(CoreError::NotFound)?,
                None => principals
                    .values()
                    .find(|p| {
                        p.tenant_id == tenant
                            && p.email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(login))
                            && p.status == "ACTIVE"
                    })
                    .ok_or(CoreError::NotFound)?,
            };
            let (first_name, last_name) = self
                .names
                .lock()
                .unwrap()
                .get(&(tenant, found.user_id))
                .cloned()
                .unwrap_or_default();
            let found = found.clone();
            drop(principals);
            let assignments = self.live_of(&found);
            Ok(LoginMatch {
                user_id: found.user_id,
                email: found.email.clone().unwrap_or_default(),
                profile_id: found.profile_id,
                profile_name: found.profile_name.clone(),
                user_type: found.user_type.clone(),
                display_name: found.name().to_owned(),
                first_name,
                last_name,
                updated_at: Some(found.status_changed_at),
                status_changed_at: found.status_changed_at,
                email_verified: false,
                assignments,
            })
        })
    }

    fn lookup_any<'a>(
        &'a self,
        tenant: Uuid,
        login: &'a str,
    ) -> BoxFuture<'a, Result<crate::core_client::StatusMatch, CoreError>> {
        Box::pin(async move {
            self.check()?;
            let found = self
                .principals
                .lock()
                .unwrap()
                .values()
                .find(|p| {
                    p.tenant_id == tenant
                        && p.user_type != crate::core_client::SERVICE
                        && p.email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(login.trim()))
                })
                .cloned()
                .ok_or(CoreError::NotFound)?;
            let assignments = self.live_of(&found);
            Ok(crate::core_client::StatusMatch {
                matched: LoginMatch {
                    user_id: found.user_id,
                    email: found.email.clone().unwrap_or_default(),
                    profile_id: found.profile_id,
                    profile_name: found.profile_name.clone(),
                    user_type: found.user_type.clone(),
                    display_name: found.name().to_owned(),
                    first_name: None,
                    last_name: None,
                    updated_at: Some(found.status_changed_at),
                    status_changed_at: found.status_changed_at,
                    email_verified: false,
                    assignments,
                },
                status: found.status.clone(),
            })
        })
    }

    fn record_login(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            self.check()?;
            self.logins.lock().unwrap().push((tenant, user));
            Ok(())
        })
    }

    fn audit_receipts(
        &self,
        request: kn_audit::receipts::LookupRequest,
    ) -> BoxFuture<'_, Result<kn_audit::receipts::Lookup, CoreError>> {
        use kn_audit::receipts::{LookupAnswer, LookupResponse, ReceiptState, StorageAnswer};
        Box::pin(async move {
            let during = {
                let mut receipts = self.receipts.lock().unwrap();
                receipts.calls += 1;
                receipts.during.clone()
            };
            if let Some(during) = during {
                during();
            }
            let probe = self.receipts.lock().unwrap().probe.clone();
            if let Some((db, scope)) = probe {
                let opened = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    db.begin_tenant(&scope, kn_db::NodeBinding::root("test")),
                )
                .await;
                let probed = matches!(opened, Ok(Ok(_)));
                self.receipts.lock().unwrap().probed = probed;
            }
            let receipts = self.receipts.lock().unwrap();
            if receipts.failing {
                return Err(CoreError::Unavailable("stub lookup failing".to_owned()));
            }
            let items = request
                .items
                .iter()
                .map(|item| LookupAnswer {
                    event_id: item.event_id,
                    state: if receipts.store_all || receipts.stored.contains(&item.event_id) {
                        ReceiptState::Stored
                    } else {
                        ReceiptState::Missing
                    },
                })
                .collect();
            let storage = StorageAnswer {
                at_watermark: receipts.at_watermark,
                past_containment_margin: receipts.past_margin,
            };
            Ok(LookupResponse { items, storage }.into())
        })
    }
}

/// A clock the test sets.
#[derive(Debug)]
pub(crate) struct ManualClock(Mutex<Timestamp>);

impl ManualClock {
    /// Starts at the system time.
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Timestamp::now()))
    }

    /// Sets the clock.
    pub(crate) fn set(&self, to: Timestamp) {
        *self.0.lock().unwrap() = to;
    }

    /// Moves the clock by `by`.
    pub(crate) fn advance(&self, by: std::time::Duration) {
        let mut now = self.0.lock().unwrap();
        *now += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

/// The parts of a test [`Identity`] a test drives.
pub(crate) struct Harness {
    /// The state handlers get.
    pub(crate) state: AppState,
    /// Its core.
    pub(crate) core: Arc<StubCore>,
    /// Its KV.
    pub(crate) kv: Arc<MemoryKv>,
    /// The edge's assertion signer.
    pub(crate) signer: TestSigner,
    /// Its clock.
    pub(crate) clock: Arc<ManualClock>,
    /// The settings source: change a value, then apply a delivery (rule 3).
    pub(crate) layers: Arc<StaticLayers>,
}

/// The issuer base of every test.
pub(crate) const ISSUER_BASE: &str = "https://auth.example.test";

/// A public client with refresh tokens in the body (no `refreshTokenCookie`), as a relying party
/// other than the platform SPA registers it (spec p1/09b R2).
pub(crate) const BODY_CLIENT: &str = "body-spa";
/// A second public client with refresh tokens in the body.
pub(crate) const OTHER_CLIENT: &str = "other-spa";
/// A confidential client with refresh tokens (`client_secret_basic` and `client_secret_post`).
pub(crate) const CONFIDENTIAL_CLIENT: &str = "rp";
/// A public client without refresh tokens (`refreshTokens: false`), as kn-dev's fixtures copy
/// `kelta-cli` (spec p5/19 C12): the seeded CLI client has refresh tokens since C11.
pub(crate) const NO_REFRESH_CLIENT: &str = "no-refresh";

/// `identity.clients`: the seeded clients plus [`BODY_CLIENT`], [`OTHER_CLIENT`],
/// [`CONFIDENTIAL_CLIENT`] and [`NO_REFRESH_CLIENT`], each valid for 09a's and 09b's client rules.
pub(crate) fn test_clients() -> serde_json::Value {
    let mut clients = crate::settings::tests::values_with(&[]).get::<serde_json::Value>(crate::settings::CLIENTS);
    let public = |id: &str| {
        serde_json::json!({
            "clientId": id, "name": id, "type": "public", "redirectRule": "exact",
            "redirectUris": [format!("https://{id}.app.test/cb")], "scopes": ["openid", "profile", "email"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900, "apiAccess": true, "refreshTokens": true,
        })
    };
    let list = clients.as_array_mut().unwrap();
    list.push(public(BODY_CLIENT));
    list.push(public(OTHER_CLIENT));
    let mut no_refresh = public(NO_REFRESH_CLIENT);
    no_refresh["refreshTokens"] = serde_json::json!(false);
    list.push(no_refresh);
    list.push(serde_json::json!({
        "clientId": CONFIDENTIAL_CLIENT, "name": "RP", "type": "confidential",
        "tokenEndpointAuthMethods": ["client_secret_basic", "client_secret_post"],
        "redirectRule": "exact", "redirectUris": ["https://rp.test/cb"], "scopes": ["openid", "email"],
        "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900, "refreshTokens": true,
    }));
    clients
}

/// A lazy pool that never connects (paths that reach the database fail with `503`). Each
/// `begin` gives up after 1 s instead of the production 20 s.
pub(crate) fn lazy_db() -> Db {
    let database = DatabaseBootstrap::from_vars([("DATABASE_URL", "postgres://kelta@127.0.0.1:1/none")])
        .unwrap()
        .database;
    let options = DbOptions {
        acquire_timeout: std::time::Duration::from_secs(1),
        ..DbOptions::default()
    };
    Db::connect(&database, options).unwrap()
}

/// The test IdP's CA (kn-egress's test-only fixture: `localhost`), trusted beside the webpki
/// roots by every harness's federation client.
pub(crate) const TEST_IDP_CA: &[u8] =
    include_bytes!("../../../../kn-sdk-rust/crates/kn-egress/tests/fixtures/ca.test-only.pem");

pub(crate) fn test_idp_roots() -> kn_egress::Roots {
    kn_egress::Roots::with_extra_pem(TEST_IDP_CA).unwrap()
}

/// A loaded [`Identity`] over `db` and a stub core, with no platform setting values.
pub(crate) async fn harness(db: Db) -> Harness {
    harness_with(db, Vec::new(), false).await
}

/// A loaded [`Identity`] over `db`, with these platform setting values.
pub(crate) async fn harness_with(
    db: Db,
    values: Vec<(&str, serde_json::Value)>,
    direct_login_allowed: bool,
) -> Harness {
    harness_with_notify(db, values, direct_login_allowed, None).await
}

pub(crate) async fn harness_with_notify(
    db: Db,
    values: Vec<(&str, serde_json::Value)>,
    direct_login_allowed: bool,
    notify: Option<crate::delivery::notify::Client>,
) -> Harness {
    harness_at(ISSUER_BASE, db, values, direct_login_allowed, notify).await
}

/// [`harness_with_notify`] with the issuer base `issuer`.
pub(crate) async fn harness_at(
    issuer: &str,
    db: Db,
    values: Vec<(&str, serde_json::Value)>,
    direct_login_allowed: bool,
    notify: Option<crate::delivery::notify::Client>,
) -> Harness {
    let core = Arc::new(StubCore::default());
    let source = Arc::new(StaticLayers::new(crate::settings::tests::layers(values)));
    let settings = IdentitySettings::new(Settings::new(source.clone(), fallback_registry()));
    settings.settings().load().await.unwrap();
    settings.observe();
    let tenants = Tenants::new(core.clone());
    let hosts = crate::hosts::Hosts::new(core.clone());
    hosts.load().await.unwrap();
    let connected_apps = crate::connected_apps::ConnectedApps::new(core.clone());
    connected_apps.load().await.unwrap();
    let kv = Arc::new(MemoryKv::new());
    let signer = TestSigner::new();
    let clock = Arc::new(ManualClock::new());
    let admission_settings = settings.clone();
    let state = Arc::new(Identity {
        issuer: IssuerBase::parse(issuer).unwrap(),
        keys: Arc::new(SigningKeys::from_jwk_set(&jwk_set()).unwrap()),
        hash_key: Secret::new(vec![7_u8; 32]),
        direct_login_allowed,
        internal_token: Secret::new(INTERNAL_TOKEN.to_owned()),
        settings,
        tenants,
        hosts,
        connected_apps,
        core: core.clone(),
        core_keys: crate::core_keys::cache(core.clone()),
        job_calls: crate::retention::JobCalls::new(core.clone()),
        delivery_key: crate::delivery::crypto::Key::derive(&Secret::new([9; 32])).unwrap(),
        seed_keys: crate::mfa::seal::SeedKeys::new(&Secret::new([9; 32]), &[Secret::new(PREVIOUS_KEY)]).unwrap(),
        notify: notify.unwrap_or_else(|| {
            crate::delivery::notify::Client::of_identity(
                url::Url::parse("http://127.0.0.1:1").unwrap(),
                Secret::new(INTERNAL_TOKEN.to_owned()),
                &SigningKeys::from_jwk_set(&jwk_set()).unwrap(),
                &IssuerBase::parse(issuer).unwrap(),
            )
            .unwrap()
        }),
        kv: KvStore::new(kv.clone()),
        db,
        outbox: crate::store::outbox(),
        audit: crate::store::audit_queue(crate::audit::capacity_view()),
        admission: Arc::new(crate::audit::admission::LocalAdmission::new(
            crate::wiring::admission_limits(&admission_settings),
        )),
        attempts: tokio_util::task::TaskTracker::new(),
        signups: core.clone(),
        signup_work: Arc::default(),
        hasher: Hasher::new(4),
        verifier: Verifier::new(signer.keys(), crate::AUDIENCE),
        clock: clock.clone(),
        pages: Pages::new(),
        sign_in_log: crate::pages::read::Throttle::default(),
        federation: Arc::new(crate::federation::Client::new(&test_idp_roots()).unwrap()),
        client_documents: Arc::new(crate::clients::url::Documents::new(
            kn_egress::Egress::new(&test_idp_roots()).unwrap(),
        )),
    });
    Harness {
        state,
        core,
        kv,
        signer,
        clock,
        layers: source,
    }
}

impl Harness {
    /// Adds a tenant and reloads the registry the way a delivery would.
    pub(crate) async fn tenant(&self, slug: &str) -> Uuid {
        let id = self.core.add_tenant(slug);
        if self.state.tenants.is_loaded() {
            self.state
                .tenants
                .apply(&kn_nats::testing::reloaded_delivery())
                .await
                .unwrap();
        } else {
            self.state.tenants.load().await.unwrap();
        }
        id
    }

    /// Makes `host` an active custom host of `tenant` at `node` (kn-dev spec p9/10) and applies
    /// its delivery, as core's claim would; answers the domain id.
    pub(crate) async fn custom_host(&self, host: &str, tenant: Uuid, node: Uuid) -> Uuid {
        let domain = Uuid::now_v7();
        self.core.put_custom_host(host, tenant, domain, node);
        self.state
            .hosts
            .apply(&kn_nats::testing::config_delivery(
                crate::hosts::CUSTOM_HOSTS,
                None,
                domain,
                kn_nats::config::ConfigChange::Created,
            ))
            .await
            .unwrap();
        domain
    }

    /// Puts `app` in core and reloads the app registry the way a `reloaded` delivery would.
    pub(crate) async fn app(&self, app: crate::core_client::ConnectedApp) {
        self.core.put_app(app);
        self.reload_apps().await;
    }

    /// Reloads every tenant's apps, as a `reloaded` delivery would (no reconcile).
    pub(crate) async fn reload_apps(&self) {
        self.state
            .connected_apps
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
    }

    /// A tenant context as a handler gets it (the tenant must be in the registry).
    pub(crate) fn ctx(&self, tenant: Uuid, slug: &str) -> crate::web::TenantCtx {
        let path = format!("/{slug}/login");
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "kn-assertion",
            self.assertion(tenant, None, "GET", &path).parse().unwrap(),
        );
        crate::web::resolve(
            &self.state,
            &headers,
            &axum::http::Method::GET,
            &path.parse().unwrap(),
            slug,
        )
        .unwrap()
    }

    /// One request to `served`, with the edge's assertion for `tenant`.
    pub(crate) async fn call(
        &self,
        served: &Served,
        tenant: Uuid,
        method: &str,
        path: &str,
        body: Option<(&str, String)>,
    ) -> (u16, axum::http::HeaderMap, String) {
        self.call_with(served, tenant, method, path, &[], body).await
    }

    /// [`Harness::call`] with these extra request headers (a browser's `cookie`, say).
    pub(crate) async fn call_with(
        &self,
        served: &Served,
        tenant: Uuid,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Option<(&str, String)>,
    ) -> (u16, axum::http::HeaderMap, String) {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap();
        let mut request = client
            .request(method.parse().unwrap(), format!("http://{}{path}", served.addr))
            .header("kn-assertion", self.assertion(tenant, None, method, path));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if let Some((content_type, body)) = body {
            // A browser's POST carries its Origin: the issuer's own here, which the refresh
            // cookie clients require (spec 09b → Refresh cookie) and CORS ignores.
            request = request
                .header("origin", ISSUER_BASE)
                .header("content-type", content_type)
                .body(body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        (status, headers, response.text().await.unwrap())
    }

    /// The edge's assertion for one request.
    pub(crate) fn assertion(&self, tenant: Uuid, subject: Option<Uuid>, method: &str, path_and_query: &str) -> String {
        self.signer
            .for_request(crate::AUDIENCE, tenant, subject, method, path_and_query)
    }
}

/// The public routes over a harness's state, served on a loopback port by a real
/// `kn_service::Process` (no startup task: ready at once).
pub(crate) struct Served {
    /// `127.0.0.1:<port>`.
    pub(crate) addr: std::net::SocketAddr,
    stop: kn_service::SignalSender,
    task: tokio::task::JoinHandle<kn_service::Exit>,
}

impl Served {
    /// Serves `state`.
    pub(crate) async fn start(state: AppState) -> Self {
        let timings = kn_service::Timings {
            drain_delay: std::time::Duration::ZERO,
            ..kn_service::Timings::default()
        };
        let info = crate::wiring::info(&state.settings, state.direct_login_allowed);
        let limited = state.clone();
        let service = kn_service::Service::new(crate::SERVICE_NAME, crate::routes::routes(state.clone()))
            .body_limit(crate::web::body_limit(&state))
            .payload_too_large(
                move |too_large: kn_service::PayloadTooLarge,
                      request_id: kn_service::RequestId,
                      uri: axum::http::Uri| {
                    let state = limited.clone();
                    async move { crate::web::payload_too_large(&state, too_large, request_id, &uri) }
                },
            )
            .info(info);
        let process = kn_service::Process::new(crate::BUILD).timings(timings).service(service);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, signals) = kn_service::Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        Self { addr, stop, task }
    }

    /// Stops the process.
    pub(crate) async fn stop(self) {
        self.stop.send();
        let _ = self.task.await;
    }
}
