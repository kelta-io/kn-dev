//! The app registry (kn-dev spec p5/08 C9) and its reconcile (C10).
//!
//! Every routable tenant's apps, read from core's `GET /internal/connected-apps` (C4). The
//! registry changes only in its `connected-apps` `ConfigChanged` handler ([`ConnectedApps::apply`],
//! rule 3): a tenant's event reloads that tenant, a `reloaded` delivery every tenant. A failed
//! reload keeps the apps it has and counts `kn_identity_connected_apps_reload_failed_total`.
//! Until the startup load (the task `connected apps`) succeeds, kn-identity is not ready.
//!
//! Every load is followed by [`reconcile`]: from state, not from a diff, it revokes by spec
//! p1/09b's procedure every live grant of an app client that its app no longer allows, and
//! deletes the secrets of an app that is gone.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use kn_db::TenantId;
use kn_nats::config::{ConfigDelivery, ConfigRegistry};
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

use super::CONFIG;
use crate::clients::{AppLink, AuthMethod, Client, ClientType, RedirectRule};
use crate::core_client::{ConnectedApp, CoreApi, CoreError};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, apps::LiveAppGrant};
use crate::web::Identity;

/// The most pages one load reads (500 apps a page): a core that never ends its cursor is a bug,
/// and the load fails instead of looping.
const MAX_PAGES: usize = 10_000;

/// The most users one reconcile transaction locks.
const RECONCILE_USERS_PER_TX: usize = 100;

/// The live grants one reconcile query reads.
const RECONCILE_PAGE: i64 = 1000;

/// One tenant's apps, by `client_id`, and the origins of its active portal apps' and active public
/// code-flow apps' redirect URIs (kn-dev spec p5/11 → CORS, spec p10/15 R8), built with the apps,
/// so only the handler changes them (rule 3).
#[derive(Clone, Debug, Default)]
struct TenantApps {
    by_client: HashMap<String, Arc<ConnectedApp>>,
    app_origins: BTreeSet<String>,
}

impl TenantApps {
    fn insert(&mut self, app: ConnectedApp) {
        if app.is_portal() || app.is_public_code() {
            self.app_origins
                .extend(app.redirect_uris.iter().filter_map(|uri| portal_origin(uri)));
        }
        self.by_client.insert(app.client_id.clone(), Arc::new(app));
    }
}

/// The CORS origin of a portal app's redirect URI: an `https` origin, or a literal-loopback
/// `http` one (kn-dev spec p5/11 → CORS); none for any other URI.
pub fn portal_origin(uri: &str) -> Option<String> {
    let url = url::Url::parse(uri).ok()?;
    let loopback = match url.host()? {
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
        url::Host::Domain(_) => false,
    };
    match url.scheme() {
        "https" => Some(url.origin().ascii_serialization()),
        "http" if loopback => Some(url.origin().ascii_serialization()),
        _ => None,
    }
}

/// One snapshot of the registry.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    by_tenant: HashMap<Uuid, TenantApps>,
}

impl Snapshot {
    fn of(apps: Vec<ConnectedApp>) -> Self {
        let mut snapshot = Self::default();
        for app in apps {
            snapshot.by_tenant.entry(app.tenant_id).or_default().insert(app);
        }
        snapshot
    }

    fn replace_tenant(&mut self, tenant: Uuid, apps: Vec<ConnectedApp>) {
        let mut entry = TenantApps::default();
        for app in apps.into_iter().filter(|a| a.tenant_id == tenant) {
            entry.insert(app);
        }
        if entry.by_client.is_empty() {
            self.by_tenant.remove(&tenant);
        } else {
            self.by_tenant.insert(tenant, entry);
        }
    }
}

/// Which tenants a delivery reloaded: the reconcile runs for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reloaded {
    /// Nothing changed (another collection, or not loaded yet).
    Nothing,
    /// One tenant.
    Tenant(Uuid),
    /// Every tenant.
    All,
}

/// The registry.
#[derive(Clone)]
pub struct ConnectedApps {
    core: Arc<dyn CoreApi>,
    registry: Arc<OnceCell<ConfigRegistry<Snapshot>>>,
    init: Arc<Mutex<()>>,
}

impl std::fmt::Debug for ConnectedApps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectedApps")
            .field("loaded", &self.is_loaded())
            .finish_non_exhaustive()
    }
}

/// Every page of core's listing, `tenant`'s only when given.
async fn read_all(core: &dyn CoreApi, tenant: Option<Uuid>) -> Result<Vec<ConnectedApp>, CoreError> {
    let mut apps = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = core.connected_apps(tenant, after.as_deref()).await?;
        apps.extend(page.data);
        match page.next {
            Some(next) if Some(&next) != after.as_ref() => after = Some(next),
            Some(_) => return Err(CoreError::Unavailable("the connected-apps cursor did not move".into())),
            None => return Ok(apps),
        }
    }
    Err(CoreError::Unavailable(
        "the connected-apps listing has too many pages".into(),
    ))
}

impl ConnectedApps {
    /// An empty, unloaded registry over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            registry: Arc::new(OnceCell::new()),
            init: Arc::new(Mutex::new(())),
        }
    }

    /// The startup load (not a mutation: it builds the registry once).
    ///
    /// # Errors
    ///
    /// Core did not answer every page: the task retries and kn-identity stays not ready.
    pub async fn load(&self) -> Result<(), CoreError> {
        let _init = self.init.lock().await;
        if self.registry.get().is_some() {
            return Ok(());
        }
        let apps = read_all(self.core.as_ref(), None).await.inspect_err(|_| {
            crate::metrics::connected_apps_reload_failed();
        })?;
        let _ = self.registry.set(ConfigRegistry::new(Snapshot::of(apps)));
        Ok(())
    }

    /// Whether the first load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.registry.get().is_some()
    }

    /// The `connected-apps` handler: the only mutation. A tenant's event reloads that tenant; a
    /// `reloaded` delivery reloads every tenant. Answers what it reloaded, for [`reconcile`].
    ///
    /// # Errors
    ///
    /// Core did not answer: the registry keeps its apps, and the failure is counted.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<Reloaded, CoreError> {
        let registry = match self.registry.get() {
            Some(registry) => registry,
            None => {
                let _init = self.init.lock().await;
                match self.registry.get() {
                    Some(registry) => registry,
                    // Not loaded: the startup load reads the change.
                    None => return Ok(Reloaded::Nothing),
                }
            }
        };
        let result = if delivery.is_reloaded() {
            registry
                .apply(delivery, |_, _| async {
                    Ok::<_, CoreError>(Snapshot::of(read_all(self.core.as_ref(), None).await?))
                })
                .await
                .map(|_| Reloaded::All)
        } else if delivery.collection() != Some(CONFIG) {
            return Ok(Reloaded::Nothing);
        } else {
            let Some(tenant) = delivery.tenant() else {
                return Ok(Reloaded::Nothing);
            };
            let tenant = tenant.as_uuid();
            registry
                .apply(delivery, |current, _| async move {
                    let apps = read_all(self.core.as_ref(), Some(tenant)).await?;
                    let mut next = (*current).clone();
                    next.replace_tenant(tenant, apps);
                    Ok(next)
                })
                .await
                .map(|_| Reloaded::Tenant(tenant))
        };
        result.inspect_err(|error| {
            crate::metrics::connected_apps_reload_failed();
            tracing::warn!(%error, "connected apps: a reload failed; the apps read before stay");
        })
    }

    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.registry.get().map(ConfigRegistry::get)
    }

    /// The app with `client_id` in `tenant`, active or not.
    pub fn app_by_client(&self, tenant: Uuid, client_id: &str) -> Option<Arc<ConnectedApp>> {
        self.snapshot()?
            .by_tenant
            .get(&tenant)?
            .by_client
            .get(client_id)
            .cloned()
    }

    /// The app `app_id` of `tenant`, active or not.
    pub fn app(&self, tenant: Uuid, app_id: Uuid) -> Option<Arc<ConnectedApp>> {
        self.snapshot()?
            .by_tenant
            .get(&tenant)?
            .by_client
            .values()
            .find(|a| a.app_id == app_id)
            .cloned()
    }

    /// Every app of `tenant`, active or not.
    pub fn apps_of(&self, tenant: Uuid) -> Vec<Arc<ConnectedApp>> {
        self.snapshot()
            .and_then(|s| {
                s.by_tenant
                    .get(&tenant)
                    .map(|t| t.by_client.values().cloned().collect())
            })
            .unwrap_or_default()
    }

    /// The active portal app `client_id` of `tenant` (kn-dev spec p5/11 → The headless request,
    /// step 2): active, with the code flow and `signInLinks`. Any other app, a platform client
    /// and another tenant's app are none.
    pub fn portal_app(&self, tenant: Uuid, client_id: &str) -> Option<Arc<ConnectedApp>> {
        self.app_by_client(tenant, client_id).filter(|app| app.is_portal())
    }

    /// The app of `tenant` named `name` (its natural key), active or not.
    pub fn app_named(&self, tenant: Uuid, name: &str) -> Option<Arc<ConnectedApp>> {
        self.snapshot()?
            .by_tenant
            .get(&tenant)?
            .by_client
            .values()
            .find(|a| a.name == name)
            .cloned()
    }

    /// Whether `origin` is the origin of a web redirect URI of one of `tenant`'s active portal
    /// apps (kn-dev spec p5/11 → CORS) or active public code-flow apps (kn-dev spec p10/15 R8). A
    /// confidential app's origin is not one: it has a server.
    pub fn is_app_origin(&self, tenant: Uuid, origin: &str) -> bool {
        self.snapshot()
            .and_then(|s| s.by_tenant.get(&tenant).map(|t| t.app_origins.contains(origin)))
            .unwrap_or(false)
    }

    /// The client of `client_id` at `tenant`'s issuer: an active app of that tenant, mapped onto
    /// spec p1/09a's client (C9). An inactive app, or another tenant's, is unknown.
    pub fn client(&self, tenant: Uuid, client_id: &str) -> Option<Client> {
        let app = self.app_by_client(tenant, client_id)?;
        app.active.then(|| client_of(&app))
    }
}

/// C9: an app as spec p1/09a's client. PKCE is always required; a public app's literal
/// loopback `http` redirect URIs match on any port (RFC 8252 §7.3).
pub fn client_of(app: &ConnectedApp) -> Client {
    let confidential = app.client_type == ClientType::Confidential;
    Client {
        client_id: app.client_id.clone(),
        name: app.label().to_owned(),
        client_type: app.client_type,
        token_endpoint_auth_methods: if confidential {
            vec![AuthMethod::ClientSecretBasic, AuthMethod::ClientSecretPost]
        } else {
            Vec::new()
        },
        redirect_rule: RedirectRule::Exact,
        redirect_uris: app.redirect_uris.clone(),
        scopes: app.scopes.clone(),
        require_pkce: true,
        access_token_ttl_seconds: app.access_token_ttl_seconds,
        id_token_ttl_seconds: app.access_token_ttl_seconds,
        api_access: false,
        id_token_claims: Vec::new(),
        refresh_tokens: app.allows_grant("refresh_token"),
        post_logout_redirect_rule: None,
        post_logout_redirect_uris: Vec::new(),
        refresh_token_cookie: false,
        // Kn-dev spec p10/15 R1-R3: the native options are data on the app's item. A connected
        // app is never a platform client: every platform-only path (delegation's source, device
        // approval) reads `settings.platform().client(..)`, which never holds an app (R4).
        first_party: app.first_party,
        require_dpop: app.require_dpop,
        device_grant: false,
        browser_session_bound: app.browser_session_bound,
        app: Some(AppLink {
            app_id: app.app_id,
            tenant_id: app.tenant_id,
            name: app.name.clone(),
            principal_id: app.principal_id,
            grant_types: app.grant_types.clone(),
            loopback_any_port: !confidential,
            description: app.description.clone(),
            refresh_idle_seconds: app.refresh_idle_timeout_seconds,
            refresh_max_age_seconds: app.refresh_max_age_seconds,
        }),
        // Kn-dev spec p5/09 C1: a portal app (kn-dev spec p5/11) is the tenant's own, so its
        // client asks no consent and its refresh re-checks none (C9), whatever `requireConsent`;
        // so is a first-party app (kn-dev spec p10/15 R1).
        consent: app.require_consent && !app.is_portal() && !app.first_party,
        url: None,
    }
}

/// Why a live grant of an app client ends, if it does (C10).
pub fn verdict(app: Option<&ConnectedApp>, grant: &LiveAppGrant) -> Option<Reason> {
    let Some(app) = app else {
        return Some(Reason::ClientDeleted);
    };
    if !app.active {
        return Some(Reason::ClientInactive);
    }
    if !grant.scope.iter().all(|s| app.scopes.contains(s)) {
        return Some(Reason::ClientChanged);
    }
    if grant.refresh && !(app.allows_grant("refresh_token") && app.allows_grant("authorization_code")) {
        return Some(Reason::ClientChanged);
    }
    if grant.grant_type == super::CLIENT_CREDENTIALS && !app.allows_grant(super::CLIENT_CREDENTIALS) {
        return Some(Reason::ClientChanged);
    }
    None
}

/// What one reconcile did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// Grants revoked.
    pub revoked: usize,
    /// Secrets deleted.
    pub secrets_deleted: usize,
    /// Consents deleted (kn-dev spec p5/09 C12): of apps deleted or set inactive.
    pub consents_deleted: u64,
    /// Open link-codes revoked (kn-dev spec p5/11 C10).
    pub link_codes_revoked: usize,
}

/// C10 after a load: every tenant the delivery reloaded. A tenant that fails is logged and
/// caught by the next load (the backstop's `reloaded` among them).
pub async fn reconcile_after(state: &Identity, reloaded: &Reloaded) -> Reconciled {
    let tenants: Vec<Uuid> = match reloaded {
        Reloaded::Nothing => return Reconciled::default(),
        Reloaded::Tenant(tenant) => vec![*tenant],
        Reloaded::All => state.tenants.routable().into_iter().map(|t| t.id).collect(),
    };
    let mut total = Reconciled::default();
    for tenant in tenants {
        match reconcile(state, tenant).await {
            Ok(done) => {
                total.revoked += done.revoked;
                total.secrets_deleted += done.secrets_deleted;
                total.consents_deleted += done.consents_deleted;
                total.link_codes_revoked += done.link_codes_revoked;
            }
            Err(error) => tracing::warn!(tenant_id = %tenant, %error, "connected apps: a reconcile failed"),
        }
    }
    total
}

/// C10 for one tenant: revokes, under each user's lock and in batches, every live grant of an
/// app client the tenant's apps no longer allow, then deletes the secrets of apps that are gone.
/// Only a routable tenant is reconciled: core lists a routable tenant's apps only, and the tenant
/// sweep ends a tenant's grants when it stops being routable.
///
/// # Errors
///
/// A storage failure; what committed stays.
pub async fn reconcile(state: &Identity, tenant: Uuid) -> Result<Reconciled, crate::store::revoke::RevokeError> {
    use crate::store::revoke::RevokeError;
    if !state.tenants.by_id(tenant).is_some_and(|t| t.is_routable()) {
        return Ok(Reconciled::default());
    }
    let tenant_id = TenantId::from_uuid(tenant).map_err(|_| RevokeError::NoTenant)?;
    let scope = crate::store::scope(tenant_id);
    // Read every live app grant (by id pages), decide each from the registry now.
    let mut ending: BTreeMap<Uuid, Vec<(Uuid, Uuid, Reason)>> = BTreeMap::new();
    let mut after = Uuid::nil();
    loop {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
            .await?;
        let page = sql::apps::live_app_grants(&mut tx, after, RECONCILE_PAGE).await?;
        tx.commit().await.map_err(RevokeError::Begin)?;
        let Some(last) = page.last() else { break };
        after = last.id;
        let full = i64::try_from(page.len()).unwrap_or(i64::MAX) >= RECONCILE_PAGE;
        for grant in &page {
            let app = state.connected_apps.app_by_client(tenant, &grant.client_id);
            if let Some(reason) = verdict(app.as_deref(), grant) {
                let app_id = app.map_or(Uuid::nil(), |a| a.app_id);
                ending
                    .entry(grant.user_id)
                    .or_default()
                    .push((grant.id, app_id, reason));
            }
        }
        if !full {
            break;
        }
    }
    let mut done = Reconciled::default();
    let users: Vec<Uuid> = ending.keys().copied().collect();
    for batch in users.chunks(RECONCILE_USERS_PER_TX) {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
            .await?;
        let mut revocations = Revocations::new();
        let mut counts: BTreeMap<(Uuid, &'static str), u64> = BTreeMap::new();
        // Sorted user ids: the lock order every multi-lock transaction keeps.
        for user in batch {
            let lock = sql::lock_user(&mut tx, *user).await?;
            for (grant, app, reason) in ending.get(user).map(Vec::as_slice).unwrap_or_default() {
                let revoked = revocations
                    .revoke(&state.outbox, &mut tx, &lock, Selector::Grant(*grant), *reason)
                    .await?;
                if revoked > 0 && !app.is_nil() {
                    *counts.entry((*app, reason.as_str())).or_default() += 1;
                }
                done.revoked += revoked;
            }
        }
        let mut staged = crate::audit::Staged::new();
        for ((app, reason), count) in counts {
            super::audit::grants_revoked(&state.audit, &mut tx, &mut staged, app, None, reason, count)
                .await
                .map_err(|e| RevokeError::Db(sqlx::Error::Protocol(e.to_string())))?;
        }
        revocations
            .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
            .await?;
    }
    done.link_codes_revoked = revoke_link_codes(state, tenant, &scope).await?;
    done.secrets_deleted = delete_orphan_secrets(state, tenant, &scope).await?;
    done.consents_deleted = delete_stale_consents(state, tenant, &scope).await?;
    Ok(done)
}

/// Consents deleted per transaction by the reconcile.
const CONSENT_DELETE_BATCH: i64 = 1000;

/// kn-dev spec p5/09 C12: deletes the consents of every client that is not an active app of the
/// tenant (an app deleted or set inactive), in bounded batches, one `TenantTx` each. An admin who
/// deactivates and reactivates an app has every user asked again.
async fn delete_stale_consents(
    state: &Identity,
    tenant: Uuid,
    scope: &kn_db::TenantScope,
) -> Result<u64, crate::store::revoke::RevokeError> {
    use crate::store::revoke::RevokeError;
    let keep: Vec<String> = state
        .connected_apps
        .apps_of(tenant)
        .iter()
        .filter(|a| a.active)
        .map(|a| a.client_id.clone())
        .collect();
    let mut deleted = 0;
    loop {
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
            .await?;
        let done = sql::consent::delete_not_in(&mut tx, &keep, CONSENT_DELETE_BATCH).await?;
        tx.commit().await.map_err(RevokeError::Begin)?;
        deleted += done;
        if done < u64::try_from(CONSENT_DELETE_BATCH).unwrap_or(u64::MAX) {
            break;
        }
    }
    if deleted > 0 {
        tracing::info!(tenant_id = %tenant, deleted, "connected apps: consents of inactive or deleted apps deleted");
    }
    Ok(deleted)
}

/// Kn-dev spec p5/11 C10: revokes `ineligible` every open link-code whose app is no longer a portal
/// app (inactive, gone, no `signInLinks`, no `authorization_code`), and every open `PORTAL_SIGNUP`
/// link whose app no longer has `selfSignup`; each under its user's lock, with
/// `claim-link.revoked`.
async fn revoke_link_codes(
    state: &Identity,
    tenant: Uuid,
    scope: &kn_db::TenantScope,
) -> Result<usize, crate::store::revoke::RevokeError> {
    use crate::store::revoke::RevokeError;
    let mut ending = Vec::new();
    let mut after = Uuid::nil();
    loop {
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
            .await?;
        let page = crate::headless::store::open_codes(&mut tx, after, RECONCILE_PAGE).await?;
        tx.commit().await.map_err(RevokeError::Begin)?;
        let Some(last) = page.last() else { break };
        after = last.id;
        let full = i64::try_from(page.len()).unwrap_or(i64::MAX) >= RECONCILE_PAGE;
        for code in page {
            let keep = state
                .connected_apps
                .portal_app(tenant, &code.client_id)
                .is_some_and(|app| code.purpose != "PORTAL_SIGNUP" || app.offers_signup());
            if !keep {
                ending.push(code);
            }
        }
        if !full {
            break;
        }
    }
    ending.sort_by_key(|code| code.user_id);
    let mut revoked = 0;
    for batch in ending.chunk_by(|a, b| a.user_id == b.user_id) {
        let user = batch[0].user_id;
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
            .await?;
        let lock = sql::lock_user(&mut tx, user).await?;
        let mut ids = Vec::new();
        for code in batch {
            if crate::headless::store::revoke(&mut tx, &lock, code.id, "ineligible").await? {
                ids.push(code.id);
            }
        }
        let mut staged = crate::audit::Staged::new();
        crate::audit::links::stage_revoked(
            &state.audit,
            &mut tx,
            &mut staged,
            &crate::audit::links::Acting::system(),
            user,
        )
        .await
        .map_err(|e| RevokeError::Db(sqlx::Error::Protocol(e.to_string())))?;
        staged
            .commit(&state.audit, tx)
            .await
            .map_err(|e| RevokeError::Db(sqlx::Error::Protocol(e.to_string())))?;
        for id in ids {
            crate::claim::audit("claim_link.revoked", id, tenant, user, None, Some("ineligible"));
            revoked += 1;
        }
    }
    Ok(revoked)
}

/// Deletes the secrets of apps the registry no longer has, once core confirms each app is gone
/// (`404` on its one-row read while the tenant is routable): a secret is never deleted on a
/// listing that merely missed the tenant.
async fn delete_orphan_secrets(
    state: &Identity,
    tenant: Uuid,
    scope: &kn_db::TenantScope,
) -> Result<usize, crate::store::revoke::RevokeError> {
    use crate::store::revoke::RevokeError;
    let known: Vec<Uuid> = state.connected_apps.apps_of(tenant).iter().map(|a| a.app_id).collect();
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
        .await?;
    let orphans = sql::apps::secret_apps_not_in(&mut tx, &known).await?;
    tx.commit().await.map_err(RevokeError::Begin)?;
    let mut deleted = 0;
    for app in orphans {
        match state.core.connected_app(tenant, app, None).await {
            Err(CoreError::NotFound) => {}
            _ => continue,
        }
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:connected_apps/registry"))
            .await?;
        let rows = sql::apps::delete_app_secrets(&mut tx, app).await?;
        let mut staged = crate::audit::Staged::new();
        for row in &rows {
            super::audit::secret_deleted(&state.audit, &mut tx, &mut staged, None, row, None)
                .await
                .map_err(|e| RevokeError::Db(sqlx::Error::Protocol(e.to_string())))?;
        }
        staged
            .commit(&state.audit, tx)
            .await
            .map_err(|e| RevokeError::Db(sqlx::Error::Protocol(e.to_string())))?;
        deleted += rows.len();
    }
    Ok(deleted)
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use jiff::Timestamp;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};

    use super::*;
    use crate::testing::StubCore;

    pub(crate) fn app(tenant: Uuid, client: &str) -> ConnectedApp {
        ConnectedApp {
            tenant_id: tenant,
            app_id: Uuid::now_v7(),
            client_id: client.to_owned(),
            name: "acme-sync".into(),
            display_name: Some("Acme sync".into()),
            description: None,
            require_consent: true,
            client_type: ClientType::Confidential,
            grant_types: vec!["client_credentials".into()],
            redirect_uris: Vec::new(),
            scopes: vec!["api".into()],
            access_token_ttl_seconds: 900,
            active: true,
            principal_id: Some(Uuid::now_v7()),
            updated_at: Timestamp::now(),
            caller_covers: None,
            sign_in_links: false,
            self_signup: false,
            signup_profile_id: Uuid::nil(),
            signup_profile: "Portal User".into(),
            initiate_login_uri: None,
            first_party: false,
            require_dpop: false,
            browser_session_bound: true,
            refresh_idle_timeout_seconds: None,
            refresh_max_age_seconds: None,
        }
    }

    pub(crate) const CLIENT: &str = "kca_0123456789abcdefghjkmnpqrs";

    fn event(tenant: Uuid) -> ConfigDelivery {
        config_delivery(
            CONFIG,
            Some(TenantId::from_uuid(tenant).unwrap()),
            Uuid::now_v7(),
            ConfigChange::Updated,
        )
    }

    /// C9, rule 3: a change in core reaches the registry only through its handler.
    #[tokio::test]
    async fn reload_only_in_handler() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        let apps = ConnectedApps::new(core.clone());
        apps.apply(&event(tenant)).await.unwrap();
        assert!(!apps.is_loaded(), "an event before the load changes nothing");
        apps.load().await.unwrap();
        assert!(apps.client(tenant, CLIENT).is_none());
        core.put_app(app(tenant, CLIENT));
        assert!(apps.client(tenant, CLIENT).is_none(), "no delivery yet");
        let other = core.add_tenant("beta");
        assert_eq!(apps.apply(&event(other)).await.unwrap(), Reloaded::Tenant(other));
        assert!(apps.client(tenant, CLIENT).is_none(), "another tenant's event");
        assert_eq!(apps.apply(&event(tenant)).await.unwrap(), Reloaded::Tenant(tenant));
        assert!(apps.client(tenant, CLIENT).is_some());
        let unrelated = config_delivery(
            "tenants",
            Some(TenantId::from_uuid(tenant).unwrap()),
            tenant,
            ConfigChange::Updated,
        );
        assert_eq!(apps.apply(&unrelated).await.unwrap(), Reloaded::Nothing);
    }

    #[tokio::test]
    async fn reloaded_delivery_reloads_all() {
        let core = Arc::new(StubCore::default());
        let (a, b) = (core.add_tenant("acme"), core.add_tenant("beta"));
        let apps = ConnectedApps::new(core.clone());
        apps.load().await.unwrap();
        core.put_app(app(a, CLIENT));
        core.put_app(app(b, "kca_zzzzzzzzzzzzzzzzzzzzzzzzzz"));
        assert_eq!(apps.apply(&reloaded_delivery()).await.unwrap(), Reloaded::All);
        assert!(apps.client(a, CLIENT).is_some());
        assert!(apps.client(b, "kca_zzzzzzzzzzzzzzzzzzzzzzzzzz").is_some());
        assert!(
            apps.client(b, CLIENT).is_none(),
            "an app is a client only at its own tenant"
        );
    }

    #[tokio::test]
    async fn failed_reload_keeps_apps() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        core.put_app(app(tenant, CLIENT));
        let apps = ConnectedApps::new(core.clone());
        apps.load().await.unwrap();
        core.fail_connected_apps(true);
        // Each failure counts `kn_identity_connected_apps_reload_failed_total` (C23).
        assert!(apps.apply(&event(tenant)).await.is_err());
        assert!(apps.apply(&reloaded_delivery()).await.is_err());
        assert!(apps.client(tenant, CLIENT).is_some(), "the apps read before stay");
        core.fail_connected_apps(false);
        let mut off = core.connected_app_row(tenant, CLIENT).unwrap();
        off.active = false;
        core.put_app(off);
        apps.apply(&event(tenant)).await.unwrap();
        assert!(apps.client(tenant, CLIENT).is_none(), "the next delivery reloads");
    }

    /// C9: `identity.clients` first, then the tenant's active apps; an inactive app is unknown.
    #[tokio::test]
    async fn platform_clients_first() {
        use crate::testing::{harness, lazy_db};
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let mut shadow = app(tenant, "kelta-platform");
        shadow.client_type = ClientType::Public;
        h.core.put_app(shadow);
        h.core.put_app(app(tenant, CLIENT));
        h.state.connected_apps.apply(&reloaded_delivery()).await.unwrap();
        let platform = h.state.client(tenant, "kelta-platform").unwrap();
        assert!(platform.app.is_none(), "the platform client wins");
        assert!(h.state.client(tenant, CLIENT).unwrap().app.is_some());
    }

    /// kn-dev spec p5/09 C1: an app's `requireConsent` becomes its client's `consent`.
    #[tokio::test]
    async fn maps_require_consent() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        let other = "kca_zzzzzzzzzzzzzzzzzzzzzzzzzz";
        core.put_app(app(tenant, CLIENT));
        let mut off = app(tenant, other);
        off.require_consent = false;
        core.put_app(off);
        let apps = ConnectedApps::new(core.clone());
        apps.load().await.unwrap();
        assert!(apps.client(tenant, CLIENT).unwrap().consent);
        assert!(!apps.client(tenant, other).unwrap().consent);
    }

    /// kn-dev spec p5/09 C1: a portal app's client asks no consent, though its `requireConsent`
    /// is `true`; the same app without `signInLinks` asks.
    #[tokio::test]
    async fn a_portal_app_asks_no_consent() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        let other = "kca_zzzzzzzzzzzzzzzzzzzzzzzzzz";
        let portal = |client: &str, links: bool| {
            let mut app = app(tenant, client);
            app.grant_types = vec!["authorization_code".into(), "refresh_token".into()];
            app.redirect_uris = vec!["https://portal.example.test/cb".into()];
            app.client_type = ClientType::Public;
            app.sign_in_links = links;
            app
        };
        core.put_app(portal(CLIENT, true));
        core.put_app(portal(other, false));
        let apps = ConnectedApps::new(core.clone());
        apps.load().await.unwrap();
        assert!(apps.client(tenant, CLIENT).unwrap().app.is_some());
        assert!(!apps.client(tenant, CLIENT).unwrap().consent, "a portal app");
        assert!(
            apps.client(tenant, other).unwrap().consent,
            "the same app, no signInLinks"
        );
    }

    /// kn-dev spec p5/09 C1: a platform client (`identity.clients`) never asks, even when an
    /// app shadows its id.
    #[tokio::test]
    async fn platform_clients_never_consent() {
        use crate::testing::{harness, lazy_db};
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let mut shadow = app(tenant, "kelta-platform");
        shadow.client_type = ClientType::Public;
        h.core.put_app(shadow);
        h.state.connected_apps.apply(&reloaded_delivery()).await.unwrap();
        for client in h.state.settings.platform().clients() {
            assert!(!client.consent, "{}", client.client_id);
        }
        assert!(!h.state.client(tenant, "kelta-platform").unwrap().consent);
        assert!(!h.state.client(tenant, "kelta-cli").unwrap().consent);
    }

    #[tokio::test]
    async fn inactive_is_unknown() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        let mut off = app(tenant, CLIENT);
        off.active = false;
        core.put_app(off);
        let apps = ConnectedApps::new(core.clone());
        apps.load().await.unwrap();
        assert!(apps.client(tenant, CLIENT).is_none());
        assert!(
            apps.app_by_client(tenant, CLIENT).is_some(),
            "still known to the audit and the reconcile"
        );
    }

    #[test]
    fn maps_onto_client() {
        let tenant = Uuid::now_v7();
        let mut code = app(tenant, CLIENT);
        code.grant_types = vec!["authorization_code".into(), "refresh_token".into()];
        code.scopes = vec!["openid".into(), "api".into()];
        code.redirect_uris = vec!["https://app.example.test/cb".into()];
        code.access_token_ttl_seconds = 600;
        let client = client_of(&code);
        assert_eq!(client.client_type, ClientType::Confidential);
        assert_eq!(
            client.token_endpoint_auth_methods,
            vec![AuthMethod::ClientSecretBasic, AuthMethod::ClientSecretPost]
        );
        assert_eq!(client.redirect_rule, RedirectRule::Exact);
        assert!(client.require_pkce && client.refresh_tokens && !client.refresh_token_cookie);
        assert!(!client.api_access && !client.first_party);
        assert_eq!(client.id_token_ttl_seconds, 600);
        assert!(client.post_logout_redirect_rule.is_none() && client.post_logout_redirect_uris.is_empty());
        assert_eq!(client.name, "Acme sync");
        assert!(!client.app.as_ref().unwrap().loopback_any_port);
        let mut public = code.clone();
        public.client_type = ClientType::Public;
        let client = client_of(&public);
        assert!(client.token_endpoint_auth_methods.is_empty());
        assert!(client.app.unwrap().loopback_any_port);
        code.grant_types = vec!["authorization_code".into()];
        assert!(!client_of(&code).refresh_tokens);
    }

    #[test]
    fn any_port_only_for_public_literal_loopback() {
        use crate::clients::redirect_allowed;
        let tenant = Uuid::now_v7();
        let mut public = app(tenant, CLIENT);
        public.client_type = ClientType::Public;
        public.grant_types = vec!["authorization_code".into()];
        public.redirect_uris = vec![
            "http://127.0.0.1:53682/cb".into(),
            "http://[::1]/cb".into(),
            "https://app.example.test/cb".into(),
        ];
        let client = client_of(&public);
        assert!(redirect_allowed(&client, "acme", "http://127.0.0.1:61000/cb"));
        assert!(redirect_allowed(&client, "acme", "http://[::1]:8080/cb"));
        assert!(!redirect_allowed(&client, "acme", "http://127.0.0.1:61000/other"));
        assert!(!redirect_allowed(&client, "acme", "http://localhost:61000/cb"));
        assert!(!redirect_allowed(&client, "acme", "https://app.example.test:8443/cb"));
        let mut confidential = public.clone();
        confidential.client_type = ClientType::Confidential;
        let client = client_of(&confidential);
        assert!(redirect_allowed(&client, "acme", "http://127.0.0.1:53682/cb"));
        assert!(!redirect_allowed(&client, "acme", "http://127.0.0.1:61000/cb"));
    }

    #[test]
    fn verdicts() {
        let tenant = Uuid::now_v7();
        let grant = |scope: &[&str], grant_type: &str, refresh: bool| LiveAppGrant {
            id: Uuid::now_v7(),
            user_id: Uuid::now_v7(),
            client_id: CLIENT.into(),
            scope: scope.iter().map(|s| (*s).to_owned()).collect(),
            grant_type: grant_type.into(),
            refresh,
        };
        let machine = app(tenant, CLIENT);
        assert_eq!(
            verdict(None, &grant(&["api"], "client_credentials", false)),
            Some(Reason::ClientDeleted)
        );
        assert_eq!(
            verdict(Some(&machine), &grant(&["api"], "client_credentials", false)),
            None
        );
        let mut off = machine.clone();
        off.active = false;
        assert_eq!(
            verdict(Some(&off), &grant(&["api"], "client_credentials", false)),
            Some(Reason::ClientInactive)
        );
        let mut code = machine.clone();
        code.grant_types = vec!["authorization_code".into(), "refresh_token".into()];
        code.scopes = vec!["openid".into(), "api".into()];
        assert_eq!(
            verdict(Some(&code), &grant(&["openid", "api"], "authorization_code", true)),
            None
        );
        assert_eq!(
            verdict(Some(&code), &grant(&["api"], "client_credentials", false)),
            Some(Reason::ClientChanged)
        );
        let mut narrowed = code.clone();
        narrowed.scopes = vec!["openid".into()];
        assert_eq!(
            verdict(Some(&narrowed), &grant(&["openid", "api"], "authorization_code", true)),
            Some(Reason::ClientChanged)
        );
        let mut no_refresh = code.clone();
        no_refresh.grant_types = vec!["authorization_code".into()];
        assert_eq!(
            verdict(Some(&no_refresh), &grant(&["openid"], "authorization_code", true)),
            Some(Reason::ClientChanged)
        );
        assert_eq!(
            verdict(Some(&no_refresh), &grant(&["openid"], "authorization_code", false)),
            None
        );
    }
}
