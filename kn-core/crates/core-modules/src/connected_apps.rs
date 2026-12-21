//! A connected app's grants and service principal (kn-dev spec p5/08 C13, C14). **Security path**
//! (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! - The validator `connected-app-grants` (C13) checks a changed `permissions` with the module
//!   grant rules ([`grants::check`]: `PERMISSION_UNKNOWN`, `PERMISSION_NOT_GRANTABLE`,
//!   `SYSTEM_COLLECTION_WRITE`, `COLLECTION_UNKNOWN`, `FIELD_UNKNOWN`, `400` at the value's
//!   pointer) against the tenant's catalog read in the write's transaction, and a user's write
//!   with the bound ([`grants::bound`]: `403 CONSENT_EXCEEDS_CALLER` for each grant the writer
//!   does not hold now). Only grants the write adds are bounded, so an admin who lacks a grant
//!   can still rename an app that holds it.
//! - The pre-store hook `connected-app-principal` (C14) runs the app principal's lifecycle in the
//!   app's write: the first `client_credentials` creates it (its id becomes `principalId`, so the
//!   answer carries it), a `permissions` change is `set_grants`, a name change `rename`, and
//!   `active` with `client_credentials` decides `suspend` or `resume`. Its delete guard retires
//!   the principal in `prepare`. Every write is [`Principals`]' as `PlatformWriter::CONNECTED_APPS`.
//! - The delete guards `connected-app-grant-prune` on `collections` and `fields` remove the
//!   entries naming the deleted row from every app's `permissions` in the same transaction, as
//!   `CONNECTED_APPS` (each app's history records it), so a later collection of the same name is
//!   never granted without the bound.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_identity_data::connected_apps::COLLECTION;
use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, PreStoreHook, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, PlatformWriter, Request, WriteError};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::installs::Finding;
use crate::installs::grants::{self, Catalog, CollectionFacts, Owned, PermissionFacts};
use crate::principals::{self, App, Principal, PrincipalError, Principals};

/// The validator of C13.
pub const GRANTS_HOOK: &str = "connected-app-grants";
/// The pre-store hook and delete guard of C14.
pub const PRINCIPAL_HOOK: &str = "connected-app-principal";
/// The delete guard of `collections` and `fields` (C13's prune).
pub const PRUNE_HOOK: &str = "connected-app-grant-prune";

/// The grant type that gives an app a principal.
pub const CLIENT_CREDENTIALS: &str = "client_credentials";

const WRITER: Actor = Actor::Platform(PlatformWriter::CONNECTED_APPS);

/// Binds C13's validator, C14's lifecycle and the prune guards. Bind after
/// `core_identity_data::connected_apps::bind`, whose validator checks the shape first.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let lifecycle = Arc::new(Lifecycle);
    let prune = Arc::new(Prune);
    builder
        .validator(COLLECTION, GRANTS_HOOK, Arc::new(GrantRules))
        .pre_store(COLLECTION, PRINCIPAL_HOOK, lifecycle.clone())
        .delete_guard(COLLECTION, PRINCIPAL_HOOK, lifecycle)
        .delete_guard(COLLECTIONS, PRUNE_HOOK, prune.clone())
        .delete_guard(FIELDS, PRUNE_HOOK, prune)
}

fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Result<&'t mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "connected apps are written in a tenant transaction".into(),
        )),
    }
}

/// An app's `permissions` as grants (`{}` when absent).
pub fn grants_of(record: &Record) -> principals::Grants {
    let permissions = record.get("permissions").cloned().unwrap_or_else(|| json!({}));
    grants::declared(&json!({ "permissions": permissions }))
}

fn grant_types(record: &Record) -> BTreeSet<&str> {
    record
        .get("grantTypes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

fn uuid_of(record: &Record, name: &str) -> Option<Uuid> {
    text(record, name).and_then(|s| Uuid::parse_str(s).ok())
}

/// `before` with `body`'s attributes over it.
fn merged(before: Option<&Record>, body: &Record) -> Record {
    let mut merged = before.cloned().unwrap_or_default();
    merged.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
    merged
}

// ---------------------------------------------------------------------------------------------
// The tenant's catalog, read in the write's transaction.

const PERMISSIONS: &str = "SELECT name, platform_only, data_actions, setup_grade, service_grantable, \
     delegation_grantable FROM permission WHERE tenant_id = $1";
const USER_COLLECTIONS: &str = "SELECT id, name FROM collection \
     WHERE tenant_id = $1 AND system_collection IS NOT TRUE AND coalesce(active, true)";
const USER_FIELDS: &str = "SELECT collection_id, name FROM field WHERE tenant_id = $1";

/// A [`PERMISSIONS`] row: name, platform-only, data actions, setup grade, service- and
/// delegation-grantable.
type PermissionRow = (
    String,
    Option<bool>,
    Option<Value>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
);

/// The tenant's permissions, the registry's system collections and the tenant's own collections
/// and fields, as [`grants::check`] reads them.
pub async fn catalog(
    tx: &mut TenantTx<'_>,
    registry: &core_model::SystemCollectionRegistry,
) -> Result<Catalog, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let mut catalog = Catalog::default();
    let rows: Vec<PermissionRow> = sqlx::query_as(PERMISSIONS).bind(tenant).fetch_all(tx.conn()).await?;
    for (name, platform_only, actions, setup_grade, service, delegation) in rows {
        let data_actions = actions
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        catalog.permissions.insert(
            name,
            PermissionFacts {
                setup_grade: setup_grade == Some(true),
                data_actions,
                platform_only: platform_only == Some(true),
                service_grantable: service != Some(false),
                delegation_grantable: delegation != Some(false),
                // A connected app has no delegated read-only grants (kn-dev spec p8/06 R3).
                delegation_readable: false,
            },
        );
    }
    for collection in registry.collections() {
        catalog.collections.insert(
            collection.name().to_owned(),
            CollectionFacts {
                system: true,
                fields: collection.fields.iter().map(|f| f.name().to_owned()).collect(),
                write_permission: collection.spec.write_permission.clone().unwrap_or_default(),
                writable_by_modules: collection.spec.writable_by == Some(core_model::WritableBy::Modules),
                agent_writes_directly: collection.spec.kind == core_model::Kind::Data
                    && collection
                        .spec
                        .agent
                        .as_ref()
                        .is_some_and(|agent| agent.write == core_model::AgentWrite::Direct),
            },
        );
    }
    let collections: Vec<(Uuid, String)> = sqlx::query_as(USER_COLLECTIONS)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    let mut by_id = std::collections::BTreeMap::new();
    for (id, name) in collections {
        catalog.collections.entry(name.clone()).or_default();
        by_id.insert(id, name);
    }
    let fields: Vec<(Uuid, String)> = sqlx::query_as(USER_FIELDS).bind(tenant).fetch_all(tx.conn()).await?;
    for (collection, name) in fields {
        if let Some(facts) = by_id.get(&collection).and_then(|c| catalog.collections.get_mut(c))
            && !facts.system
        {
            facts.fields.insert(name);
        }
    }
    Ok(catalog)
}

/// Whether `user` holds every grant of `grants` now (C4's `callerCovers`, C6's mint bound).
pub async fn covers(
    tx: &mut TenantTx<'_>,
    registry: &core_model::SystemCollectionRegistry,
    user: Uuid,
    platform_admin: bool,
    grants: &principals::Grants,
) -> Result<bool, sqlx::Error> {
    let Some(principal) = core_authz::principal::read(tx, user, platform_admin).await? else {
        return Ok(false);
    };
    if principal.status != "ACTIVE" {
        return Ok(false);
    }
    let catalog = catalog(tx, registry).await?;
    let caller = core_authz::access::load(tx, registry, &principal).await?;
    Ok(grants::bound(grants, &catalog, &Owned::default(), &caller).is_empty())
}

fn field_error(finding: &Finding) -> FieldError {
    let pointer = finding.pointer.as_deref().unwrap_or("/permissions");
    let mut error = FieldError::new(pointer.trim_start_matches('/'), finding.code, finding.detail.clone());
    if let Some(Value::Object(meta)) = &finding.meta {
        error.meta.extend(meta.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    error
}

/// The grant a bound finding names (`meta.grant`).
fn grant_of(finding: &Finding) -> Option<&Value> {
    finding.meta.as_ref().and_then(|m| m.get("grant"))
}

// ---------------------------------------------------------------------------------------------
// C13.

/// See the module docs.
#[derive(Debug, Default)]
pub struct GrantRules;

impl GrantRules {
    async fn problems(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let after_grants = grants_of(after);
        let before_grants = before.map(grants_of);
        if before_grants.as_ref() == Some(&after_grants) {
            return Ok(Vec::new());
        }
        let registry = context.registry;
        let tx = tenant_tx(tx)?;
        let catalog = catalog(tx, registry).await.map_err(WriteError::Database)?;
        let found = grants::check(&after_grants, &catalog);
        if !found.is_empty() {
            return Ok(found.iter().map(field_error).collect());
        }
        // The bound: a user's write only, on the grants it adds.
        let Actor::User { user_id, .. } = context.actor else {
            return Ok(Vec::new());
        };
        let platform_admin = context.user_authorization.is_some_and(|a| a.platform_admin());
        let principal = core_authz::principal::read(tx, *user_id, platform_admin)
            .await
            .map_err(WriteError::Database)?
            .ok_or_else(|| WriteError::Forbidden(COLLECTION.to_owned()))?;
        let caller = core_authz::access::load(tx, registry, &principal)
            .await
            .map_err(WriteError::Database)?;
        let owned = Owned::default();
        let held: Vec<Value> = match &before_grants {
            Some(before) => grants::bound(before, &catalog, &owned, &caller)
                .iter()
                .filter_map(grant_of)
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let exceeds: Vec<FieldError> = grants::bound(&after_grants, &catalog, &owned, &caller)
            .iter()
            .filter(|f| grant_of(f).is_none_or(|g| !held.contains(g)))
            .map(field_error)
            .collect();
        if exceeds.is_empty() {
            return Ok(Vec::new());
        }
        Err(WriteError::View {
            status: 403,
            errors: exceeds,
        })
    }
}

impl ValidatorHook for GrantRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { Self::problems(&context, tx, before, after).await }.boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // Compares the stored grants with the written ones.
        vec![StoredRead::new(
            Trigger::Field("permissions".into()),
            collection.name(),
            "permissions",
        )]
    }
}

// ---------------------------------------------------------------------------------------------
// C14.

/// See the module docs.
#[derive(Debug, Default)]
pub struct Lifecycle;

fn principal_error(error: PrincipalError) -> WriteError {
    match error {
        PrincipalError::Write(error) => error,
        // C13's validator ran first: anything else is a race or a bug, never the caller's.
        other => WriteError::Internal(format!("connected app principal: {other}")),
    }
}

impl Lifecycle {
    async fn run(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        body: &mut Record,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let app = merged(before, body);
        let machine = grant_types(&app).contains(CLIENT_CREDENTIALS);
        let active = app.get("active").and_then(Value::as_bool) != Some(false);
        let stored = before.and_then(|b| uuid_of(b, "principalId"));
        if stored.is_none() && !machine {
            return Ok(Vec::new());
        }
        let id = uuid_of(&app, "id").ok_or_else(|| WriteError::Internal("an app without an id".into()))?;
        let name = text(&app, "name").unwrap_or_default().to_owned();
        let display = text(&app, "displayName")
            .filter(|d| !d.trim().is_empty())
            .unwrap_or(&name)
            .to_owned();
        let owner = App {
            id,
            name: &name,
            correlation_id: context.correlation_id,
        };
        let principals = Principals::new(context.pipeline.clone());
        let tx = tenant_tx(tx)?;
        let mut pending = Vec::new();
        let principal = match stored {
            Some(user) => principals.of(tx, user).await.map_err(principal_error)?,
            None => {
                let done = principals
                    .create(tx, &owner, &display, &grants_of(&app))
                    .await
                    .map_err(principal_error)?;
                pending.extend(done.pending);
                body.insert("principalId".into(), json!(done.value.user_id));
                if !active {
                    pending.extend(
                        principals
                            .suspend(tx, &owner, &done.value)
                            .await
                            .map_err(principal_error)?,
                    );
                }
                return Ok(pending);
            }
        };
        let before = before.cloned().unwrap_or_default();
        if grants_of(&before) != grants_of(&app) {
            pending.extend(Self::retired_ok(
                principals.set_grants(tx, &owner, &principal, &grants_of(&app)).await,
            )?);
        }
        if text(&before, "displayName") != text(&app, "displayName") || text(&before, "name") != text(&app, "name") {
            pending.extend(
                principals
                    .rename(tx, &owner, &principal, &display)
                    .await
                    .map_err(principal_error)?,
            );
        }
        let step = if machine && active {
            Self::retired_ok(principals.resume(tx, &owner, &principal).await)?
        } else {
            principals
                .suspend(tx, &owner, &principal)
                .await
                .map_err(principal_error)?
        };
        pending.extend(step);
        Ok(pending)
    }

    /// A retired principal keeps its grants and stays inactive: nothing to do.
    fn retired_ok(result: Result<Vec<PendingReceipt>, PrincipalError>) -> Result<Vec<PendingReceipt>, WriteError> {
        match result {
            Err(PrincipalError::Retired) => Ok(Vec::new()),
            other => other.map_err(principal_error),
        }
    }

    async fn retire(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        app: &Record,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let Some(user) = uuid_of(app, "principalId") else {
            return Ok(Vec::new());
        };
        let id = uuid_of(app, "id").ok_or_else(|| WriteError::Internal("an app without an id".into()))?;
        let name = text(app, "name").unwrap_or_default();
        let owner = App {
            id,
            name,
            correlation_id: context.correlation_id,
        };
        let principals = Principals::new(context.pipeline.clone());
        let tx = tenant_tx(tx)?;
        let principal: Principal = principals.of(tx, user).await.map_err(principal_error)?;
        principals.retire(tx, &owner, &principal).await.map_err(principal_error)
    }
}

impl PreStoreHook for Lifecycle {
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move { Self::run(&context, tx, before, body).await }.boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        [
            "principalId",
            "grantTypes",
            "active",
            "permissions",
            "name",
            "displayName",
        ]
        .into_iter()
        .map(|name| StoredRead::new(Trigger::AnyUpdate, collection.name(), name))
        .collect()
    }
}

impl DeleteGuard for Lifecycle {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async { Ok(()) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Retires what `principalId` names; refuses nothing.
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move { Self::retire(&context, tx, record).await }.boxed()
    }
}

// ---------------------------------------------------------------------------------------------
// C13's prune.

/// See the module docs.
#[derive(Debug, Default)]
pub struct Prune;

const APPS_WITH_GRANTS: &str = "SELECT id, permissions FROM connected_app \
     WHERE tenant_id = $1 AND permissions IS NOT NULL AND permissions <> '{}'::jsonb ORDER BY id";

/// `permissions` without the entries naming `collection` (or only its `field`).
pub fn pruned(permissions: &Value, collection: &str, field: Option<&str>) -> Option<Value> {
    let mut out = permissions.as_object()?.clone();
    let mut changed = false;
    let names = |entry: &Value| {
        entry.get("collection").and_then(Value::as_str) == Some(collection)
            && field.is_none_or(|f| entry.get("field").and_then(Value::as_str) == Some(f))
    };
    for list in ["objects", "fields"] {
        if list == "objects" && field.is_some() {
            continue;
        }
        if let Some(Value::Array(entries)) = out.get_mut(list) {
            let before = entries.len();
            entries.retain(|entry| !names(entry));
            changed |= entries.len() != before;
            if entries.is_empty() {
                out.remove(list);
            }
        }
    }
    changed.then_some(Value::Object(out))
}

impl Prune {
    async fn run(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        record: &Record,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let Some(apps) = context.registry.get(COLLECTION) else {
            return Ok(Vec::new());
        };
        let (collection, field) = if context.collection.name() == COLLECTIONS {
            (text(record, "name").unwrap_or_default().to_owned(), None)
        } else {
            let collections = context
                .registry
                .get(COLLECTIONS)
                .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
            let parent = match uuid_of(record, "collectionId") {
                Some(id) => store::find(tx, collections, id, false).await?,
                None => None,
            };
            let Some(parent) = parent else {
                return Ok(Vec::new());
            };
            (
                text(&parent, "name").unwrap_or_default().to_owned(),
                text(record, "name").map(str::to_owned),
            )
        };
        let rows: Vec<(Uuid, Value)> = {
            let tx = tenant_tx(tx)?;
            let tenant = tx.tenant().as_uuid();
            sqlx::query_as(APPS_WITH_GRANTS)
                .bind(tenant)
                .fetch_all(tx.conn())
                .await
                .map_err(WriteError::Database)?
        };
        let request = Request::platform(PlatformWriter::CONNECTED_APPS, context.correlation_id, None);
        let mut pending = Vec::new();
        for (id, permissions) in rows {
            let Some(permissions) = pruned(&permissions, &collection, field.as_deref()) else {
                continue;
            };
            let mut body = Map::new();
            body.insert("permissions".into(), permissions);
            let written = context.pipeline.update(tx, &request, apps, id, body).await?;
            pending.extend(written.pending);
        }
        Ok(pending)
    }
}

impl DeleteGuard for Prune {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async { Ok(()) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Refuses nothing; `prepare` reads the apps, never the deleted row's hidden fields.
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if *context.actor == WRITER {
                return Ok(Vec::new());
            }
            Self::run(&context, tx, record).await
        }
        .boxed()
    }
}

// ---------------------------------------------------------------------------------------------
// C4: what kn-identity reads (`schemas/internal/connected-app.v1`). Never a secret or `permissions`.

/// The most rows one page answers.
pub const MAX_PAGE: i64 = 500;

/// The columns of a row. The portal fields (kn-dev spec p5/11, `connected-app.v1` v1.1) are one
/// `jsonb`: `signupProfileId` and `signupProfile` are the named profile's, or the built-in
/// `Portal User`'s when the app names none. Kn-dev spec p10/15 (`connected-app.v1` v1.2) adds the
/// customer-app members kn-identity maps onto its client: `firstParty`, `requireDpop`,
/// `browserSessionBound` and the two refresh limits (`realtime` and `rateLimitPerMinute` are core's
/// own).
macro_rules! columns {
    () => {
        "SELECT a.id, a.client_id, a.name, a.display_name, a.description, a.require_consent, \
     a.client_type, a.grant_types, a.redirect_uris, a.scopes, a.access_token_ttl_seconds, a.active, \
     a.principal_id, to_char(a.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
     jsonb_build_object('signInLinks', a.sign_in_links, 'selfSignup', a.self_signup, \
     'signupProfileId', p.id, 'signupProfile', coalesce(a.signup_profile, 'Portal User'), \
     'initiateLoginUri', a.initiate_login_uri, 'firstParty', a.first_party, 'requireDpop', a.require_dpop, \
     'browserSessionBound', a.browser_session_bound, \
     'refreshIdleTimeoutSeconds', a.refresh_idle_timeout_seconds, \
     'refreshMaxAgeSeconds', a.refresh_max_age_seconds) \
     FROM connected_app a LEFT JOIN profile p ON p.tenant_id = a.tenant_id \
     AND p.name = coalesce(a.signup_profile, 'Portal User')"
    };
}
const ROWS: &str = concat!(
    columns!(),
    " WHERE a.tenant_id = $1 AND a.id > $2 ORDER BY a.id LIMIT $3"
);
const ROW: &str = concat!(columns!(), " WHERE a.tenant_id = $1 AND a.id = $2");
const PERMISSIONS_OF: &str = "SELECT permissions FROM connected_app WHERE tenant_id = $1 AND id = $2";

type Row = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    bool,
    String,
    Value,
    Value,
    Value,
    i32,
    bool,
    Option<String>,
    String,
    Value,
);

fn row_doc(tenant: Uuid, row: Row) -> Value {
    let (
        id,
        client_id,
        name,
        display_name,
        description,
        require_consent,
        kind,
        grant_types,
        redirect_uris,
        scopes,
        ttl,
        active,
        principal,
        updated,
        portal,
    ) = row;
    let mut doc = json!({
        "tenantId": tenant,
        "appId": id,
        "clientId": client_id,
        "name": name,
        "displayName": display_name,
        "description": description,
        "requireConsent": require_consent,
        "type": kind,
        "grantTypes": grant_types,
        "redirectUris": redirect_uris,
        "scopes": scopes,
        "accessTokenTtlSeconds": ttl,
        "active": active,
        "principalId": principal,
        "updatedAt": updated,
    });
    if let (Value::Object(doc), Value::Object(portal)) = (&mut doc, portal) {
        doc.extend(portal);
    }
    doc
}

/// Up to `limit` apps of the tenant after `after` (by id), as `connected-app.v1` rows.
pub async fn page(tx: &mut TenantTx<'_>, after: Option<Uuid>, limit: i64) -> Result<Vec<(Uuid, Value)>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Row> = sqlx::query_as(ROWS)
        .bind(tenant)
        .bind(after.unwrap_or(Uuid::nil()))
        .bind(limit.clamp(1, MAX_PAGE))
        .fetch_all(tx.conn())
        .await?;
    Ok(rows.into_iter().map(|row| (row.0, row_doc(tenant, row))).collect())
}

/// One app of the tenant as a `connected-app.v1` row, with `callerCovers` for `caller` when
/// given (C4, C6): whether that user holds every grant of the app's `permissions` now.
pub async fn one(
    tx: &mut TenantTx<'_>,
    registry: &core_model::SystemCollectionRegistry,
    app: Uuid,
    caller: Option<(Uuid, bool)>,
) -> Result<Option<Value>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<Row> = sqlx::query_as(ROW)
        .bind(tenant)
        .bind(app)
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut doc = row_doc(tenant, row);
    if let Some((user, platform_admin)) = caller {
        let (permissions,): (Value,) = sqlx::query_as(PERMISSIONS_OF)
            .bind(tenant)
            .bind(app)
            .fetch_one(tx.conn())
            .await?;
        let grants = grants::declared(&json!({ "permissions": permissions }));
        let covered = covers(tx, registry, user, platform_admin, &grants).await?;
        if let Value::Object(map) = &mut doc {
            map.insert("callerCovers".into(), Value::Bool(covered));
        }
    }
    Ok(Some(doc))
}

#[cfg(test)]
mod tests;
