//! The stage 1a and delete hooks of plan and apply (spec p2/31 R33, R49). Bound in production
//! wiring, beside [`crate::records::CedarPermission`], because they read the gate's evidence.
//!
//! - [`SettingAccess`] is settings write checks 2 and 4 as an access hook of `setting-values`, so
//!   every path answers alike: the settings route, the record route, an apply and a bundle. It
//!   reads `key` from the stored row on update and delete, leaves an undefined key to stage 8,
//!   applies to `Actor::User` only, and decides on the authority pinned at admission. A caller
//!   not on a session is then refused a guard setting.
//! - [`PatConsent`] holds a PAT away from access and removal on the resource routes: every delete
//!   of a config item (a [`DeleteGuard`], confirmed or not), a write of a type that grants, and a
//!   change against the stored row of an attribute that changes access need the tenant setting
//!   [`DESTRUCTIVE_BY_PAT`]. A create at the attribute's default is no change. A cascade's members
//!   are judged by the same rule, on the same setting, so they pass only from a root that passed.
//!
//! - [`ManagedByGit`] (kn-dev spec p2/37 R13, R14): while the tenant's
//!   [`MANAGED_BY_GIT`] is `block`, a create, update or delete of any config type by
//!   `Actor::User` outside an apply is refused, on every path through the pipeline. Platform
//!   writers, platform admins and personal rows are exempt.
//!
//! `amr` fails closed: only verified evidence naming a session counts as one. Under an apply the
//! consent checks pass, since the coordinator decided consent for the whole plan (R32).
//!
//! This limits config; it does not contain a stolen PAT (R49, spec p2/31 §5).

use std::sync::Arc;

use core_metadata::hooks::{Access, AccessHook, DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Amr, WriteError};
use core_model::{Collection, Field, SystemCollectionRegistry};
use core_settings::authz::{self, Level};
use core_settings::service::SettingsFailure;
use futures::future::BoxFuture;
use kn_settings::{Definition, Registry, SETTING_VALUES, Settings};
use serde_json::Value;

use crate::records::trusted_evidence;

/// The access hook of `setting-values`.
pub const SETTING_ACCESS: &str = "setting-access";
/// The org node templates (kn-dev spec p9/12 R3), whose `settings` the access hook checks too.
pub const ORG_NODE_TEMPLATES: &str = "org-node-templates";

/// The setting keys a template's `settings` names (kn-dev spec p9/12 R3).
pub(crate) fn template_setting_keys(record: &Record) -> Vec<String> {
    record
        .get("settings")
        .and_then(Value::as_object)
        .map(|settings| settings.keys().cloned().collect())
        .unwrap_or_default()
}

/// The consent hook of every collection, and the delete guard of every config type.
pub const PAT_CONSENT: &str = "pat-consent";
/// The tenant setting that lets a PAT make destructive changes.
pub const DESTRUCTIVE_BY_PAT: &str = "config.apply.destructive-by-pat";
/// The access hook of every config type that holds a `block`ed tenant to its repository.
pub const MANAGED_BY_GIT_HOOK: &str = "managed-by-git";
/// The tenant setting naming who writes the tenant's configuration (kn-dev spec p2/37 R12).
pub const MANAGED_BY_GIT: &str = "config.managed-by-git";
/// The code of a config write refused under `block`.
pub const CONFIG_MANAGED_BY_GIT: &str = "CONFIG_MANAGED_BY_GIT";
/// The code of a change that needs a signed-in session.
pub const DESTRUCTIVE_NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";
/// The access hook of `connected-apps` (kn-dev spec p5/08 C3a).
pub const CONNECTED_APP_SESSION: &str = "connected-app-session";
/// The code of an app change that needs a signed-in admin (C3a).
pub const CONNECTED_APP_NEEDS_SESSION: &str = "CONNECTED_APP_NEEDS_SESSION";

/// Binds [`SettingAccess`] and [`PatConsent`]: bind after the permission hook, and before any
/// delete guard, so a refusal here never reads as `409 CONFIRMATION_REQUIRED`.
pub fn bind(builder: HooksBuilder, registry: &SystemCollectionRegistry, settings: &Settings) -> HooksBuilder {
    let consent = Arc::new(PatConsent(settings.clone()));
    let managed = Arc::new(ManagedByGit(settings.clone()));
    let access = Arc::new(SettingAccess(settings.clone()));
    let builder =
        builder
            .access_every(PAT_CONSENT, consent.clone())
            .access(SETTING_VALUES, SETTING_ACCESS, access.clone());
    // Kn-dev spec p9/12 R3: a template's settings are checked as writes of those values.
    let builder = match registry.get(ORG_NODE_TEMPLATES) {
        Some(_) => builder.access(ORG_NODE_TEMPLATES, SETTING_ACCESS, access),
        None => builder,
    };
    let builder = match registry.get(CONNECTED_APPS) {
        Some(_) => builder.access(CONNECTED_APPS, CONNECTED_APP_SESSION, Arc::new(ConnectedAppSession)),
        None => builder,
    };
    let egress = core_metadata::egress_hosts::COLLECTION;
    let builder = match registry.get(egress) {
        Some(_) => builder.access(
            egress,
            EGRESS_HOST_CONSENT,
            Arc::new(EgressHostConsent(settings.clone())),
        ),
        None => builder,
    };
    let builder = match registry.get(core_metadata::llm::MODELS) {
        Some(_) => builder.access(
            core_metadata::llm::MODELS,
            LLM_MODEL_CONSENT,
            Arc::new(LlmModelConsent(settings.clone())),
        ),
        None => builder,
    };
    registry
        .collections()
        .iter()
        .filter(|collection| core_metadata::schema::is_config_type(collection))
        .fold(builder, |builder, collection| {
            builder
                .access(collection.name(), MANAGED_BY_GIT_HOOK, managed.clone())
                .delete_guard(collection.name(), PAT_CONSENT, consent.clone())
        })
}

fn needs_session(detail: &str) -> WriteError {
    WriteError::Refused {
        code: DESTRUCTIVE_NEEDS_SESSION,
        detail: detail.to_owned(),
    }
}

/// The definitions this write reads: the apply's frozen map, else the live registry.
fn registry_of(settings: &Settings, context: &HookContext<'_>) -> Arc<Registry> {
    match context.pipeline.apply().and_then(|apply| apply.definitions()) {
        Some(frozen) => frozen.registry(),
        None => settings.registry(),
    }
}

/// Whether the write's caller is on a signed-in session, by the gate's own evidence for this
/// actor. Anything else, a missing `amr` included, is a PAT.
fn on_session(context: &HookContext<'_>) -> bool {
    let Actor::User { tenant_id, user_id, .. } = context.actor else {
        return false;
    };
    context
        .user_authorization
        .and_then(trusted_evidence)
        .is_some_and(|evidence| evidence.is_user(*tenant_id, *user_id) && evidence.amr_of() == Amr::Oidc)
}

/// Whether the write's caller is a service principal (spec p4/02 C18) or a module acting for its
/// caller (kn-dev spec p5/01 C12), by the gate's own evidence for this actor: the tenant's PAT
/// opt-in never extends to either.
fn on_service_token(context: &HookContext<'_>) -> bool {
    let Actor::User { tenant_id, user_id, .. } = context.actor else {
        return false;
    };
    context
        .user_authorization
        .and_then(trusted_evidence)
        .is_some_and(|evidence| {
            evidence.is_user(*tenant_id, *user_id)
                && matches!(evidence.amr_of(), Amr::Service | Amr::Delegated | Amr::App)
        })
}

/// What a write asks of [`PatConsent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Consent {
    /// Nothing.
    Pass,
    /// [`DESTRUCTIVE_BY_PAT`].
    Setting,
}

/// The decision of a create or update (a delete is the [`DeleteGuard`]'s), before the setting.
fn consent(
    actor: &Actor,
    apply: bool,
    session: bool,
    collection: &Collection,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> Consent {
    if !exposed(actor, apply, session) {
        return Consent::Pass;
    }
    if collection.spec.grants || changes_access(collection, stored, body) {
        Consent::Setting
    } else {
        Consent::Pass
    }
}

/// Whether the consent rules reach this write: an `Actor::User` not on a session, outside an
/// apply.
fn exposed(actor: &Actor, apply: bool, session: bool) -> bool {
    matches!(actor, Actor::User { .. }) && !apply && !session
}

/// Whether this is a write of one user's personal row (spec p2/22 P3): that row is outside every
/// config surface, so it is no config item and the consent rules do not reach it.
fn personal(context: &HookContext<'_>) -> bool {
    context.pipeline.personal_owner().is_some()
}

/// Whether `body` changes an access attribute: against the stored row on update, against the
/// attribute's default on create.
fn changes_access(collection: &Collection, stored: Option<&Record>, body: Option<&Record>) -> bool {
    let Some(body) = body else {
        return false;
    };
    collection
        .fields
        .iter()
        .filter(|field| field.spec.access.is_declared())
        .any(|field| {
            let Some(sent) = body.get(field.name()) else {
                return false;
            };
            let was = match stored {
                Some(stored) => stored.get(field.name()).cloned().unwrap_or(Value::Null),
                None => field
                    .spec
                    .default
                    .as_ref()
                    .map_or(Value::Null, |default| stored_form(field, default)),
            };
            // Spec p3/14 C1: a conditional attribute counts only a change to or from its values.
            field.spec.access.changes(Some(&was), Some(&stored_form(field, sent)))
        })
}

/// `value` as stage 6 stores it.
fn stored_form(field: &Field, value: &Value) -> Value {
    let coerced = field.coerce(value.clone());
    field.storage().normalize(&field.config(), &coerced)
}

/// Spec p2/31 R49: see the module docs.
pub struct PatConsent(Settings);

impl std::fmt::Debug for PatConsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatConsent").finish_non_exhaustive()
    }
}

impl PatConsent {
    /// Refuses unless the tenant allows it, read in the write's transaction: a value the same
    /// transaction wrote counts, and an unreadable value is off.
    async fn require(&self, context: &HookContext<'_>, tx: &mut Tx<'_, '_>) -> Result<(), WriteError> {
        let view = core_settings::hooks::view_for_tx(&self.0, tx).await?;
        if view.get::<bool>(DESTRUCTIVE_BY_PAT).unwrap_or(false) && !on_service_token(context) {
            return Ok(());
        }
        Err(needs_session(&format!(
            "A change to {} needs a signed-in session or an approved plan",
            context.collection.name()
        )))
    }
}

impl AccessHook for PatConsent {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if access == Access::Delete || personal(&context) {
                return Ok(());
            }
            // Kn-dev spec p5/08 C3a: an app's create and update are ConnectedAppSession's to
            // decide: a widening write needs a session whatever the tenant's setting says, and the
            // kill switch (`active: false`) admits a PAT. Its delete keeps the guard below.
            if context.collection.name() == CONNECTED_APPS {
                return Ok(());
            }
            let apply = context.pipeline.apply().is_some();
            let session = on_session(&context);
            match consent(context.actor, apply, session, context.collection, stored, body) {
                Consent::Pass => Ok(()),
                Consent::Setting => self.require(&context, tx).await,
            }
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update compares each `x-kn-access` attribute it sends with the stored row.
        let access = collection.fields.iter().filter(|field| field.spec.access.is_declared());
        access
            .map(|field| {
                let trigger = Trigger::Field(field.name().to_owned());
                StoredRead::new(trigger, collection.name(), field.name())
            })
            .collect()
    }
}

impl DeleteGuard for PatConsent {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let apply = context.pipeline.apply().is_some();
            if !personal(&context) && exposed(context.actor, apply, on_session(&context)) {
                self.require(&context, tx).await?;
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Decides on the credential and the tenant's setting, never on a stored value.
        Vec::new()
    }
}

/// Spec p3/05 C10: a credential write that sets or clears a secret, or changes a binding
/// property, asks what a destructive change asks (R49): a PAT (a missing `amr` included) outside
/// an apply is refused `403 DESTRUCTIVE_NEEDS_SESSION` unless [`DESTRUCTIVE_BY_PAT`] allows it,
/// read in the write's transaction. A signed-in session, an apply and a personal row pass. The
/// caller decides that the write is such a change; this decides on the credential.
pub async fn require_session_or_consent(
    settings: &Settings,
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
) -> Result<(), WriteError> {
    let apply = context.pipeline.apply().is_some();
    if personal(context) || !exposed(context.actor, apply, on_session(context)) {
        return Ok(());
    }
    PatConsent(settings.clone()).require(context, tx).await
}

/// The hook name of [`EgressHostConsent`] in the binding snapshot.
pub const EGRESS_HOST_CONSENT: &str = "egress-host-consent";

/// Kn-dev spec p6/10 C15: approving a host, or changing an approved host's `host` or `port`, opens
/// a destination for the tenant's flows, so it asks what a destructive change asks (R49): a PAT
/// outside an apply is `403 DESTRUCTIVE_NEEDS_SESSION` unless `config.apply.destructive-by-pat`
/// allows it. An apply asked at its plan (the step is destructive). A delete keeps the guard every
/// config delete has ([`PatConsent`]).
pub struct EgressHostConsent(Settings);

impl std::fmt::Debug for EgressHostConsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EgressHostConsent").finish_non_exhaustive()
    }
}

/// Whether a write of an approved host opens a destination: a create, or an update whose body
/// names a `host` or `port` other than the stored one.
pub fn opens_egress(access: Access, stored: Option<&Record>, body: Option<&Record>) -> bool {
    match access {
        Access::Create => true,
        Access::Update => {
            let (Some(stored), Some(body)) = (stored, body) else {
                return false;
            };
            let host = body.get("host").is_some_and(|h| stored.get("host") != Some(h));
            let port = body.contains_key("port")
                && core_metadata::egress_hosts::port_of(body) != core_metadata::egress_hosts::port_of(stored);
            host || port
        }
        _ => false,
    }
}

impl AccessHook for EgressHostConsent {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if opens_egress(access, stored, body) {
                require_session_or_consent(&self.0, &context, tx).await?;
            }
            Ok(())
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update compares the host and port it sends with the stored ones.
        ["host", "port"]
            .into_iter()
            .map(|field| StoredRead::new(Trigger::Field(field.to_owned()), collection.name(), field))
            .collect()
    }
}

/// The hook name of [`LlmModelConsent`] in the binding snapshot.
pub const LLM_MODEL_CONSENT: &str = "llm-model-consent";

/// Kn-dev spec p10/12 R15: creating a model, or changing where it calls or which credential it
/// sends, opens a destination for every flow, so a PAT needs what a destructive change needs
/// (`403 DESTRUCTIVE_NEEDS_SESSION` unless `config.apply.destructive-by-pat` allows it). An apply
/// asks at its plan (the step is destructive). Deleting keeps the guard every config delete has.
pub struct LlmModelConsent(Settings);

impl std::fmt::Debug for LlmModelConsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmModelConsent").finish_non_exhaustive()
    }
}

impl AccessHook for LlmModelConsent {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let opens = match access {
                Access::Create => true,
                Access::Update => core_metadata::llm::opens_destination(false, stored, body),
                _ => false,
            };
            if opens {
                require_session_or_consent(&self.0, &context, tx).await?;
            }
            Ok(())
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        core_metadata::llm::DESTINATION
            .into_iter()
            .map(|field| StoredRead::new(Trigger::Field(field.to_owned()), collection.name(), field))
            .collect()
    }
}

/// The connected-apps collection (kn-dev spec p5/08).
const CONNECTED_APPS: &str = "connected-apps";

/// The attributes of an app whose change widens what it may do (kn-dev spec p5/08 C3a; kn-dev
/// spec p5/11 adds `signupProfile` and `initiateLoginUri`).
const APP_WIDENING: [&str; 7] = [
    "clientType",
    "grantTypes",
    "redirectUris",
    "scopes",
    "permissions",
    "signupProfile",
    "initiateLoginUri",
];

/// The portal flags (kn-dev spec p5/11 → The connected app): turning one on widens the app,
/// turning it off is a kill switch a PAT may use, like `active: false`.
///
/// Kn-dev spec p10/15 adds `firstParty` (no consent) and `realtime` (the socket) to them, and
/// [`APP_UNBINDERS`] below: turning one on widens a customer app.
///
/// Kn-dev spec p6/17 R18 adds `signsDocuments`: a person may sign in that app.
const APP_SWITCHES: [&str; 6] = [
    "active",
    "signInLinks",
    "selfSignup",
    "firstParty",
    "realtime",
    "signsDocuments",
];

/// The members whose `false` widens the app (kn-dev spec p10/15 R3): a grant that is not tied to
/// a browser session outlives the browser's sign-out.
const APP_UNBINDERS: [&str; 1] = ["browserSessionBound"];

/// Kn-dev spec p5/08 C3a: only a signed-in admin widens an app. A user's create, and an update
/// that changes [`APP_WIDENING`] against the stored row, turns one of [`APP_SWITCHES`] on (from
/// anything but `true`) or sets `requireConsent: false` on an app that asks (kn-dev spec p5/09 C2),
/// needs `amr` `oidc`, on the resource routes and under an apply alike, whatever
/// [`DESTRUCTIVE_BY_PAT`] says: `403` [`CONNECTED_APP_NEEDS_SESSION`]. Turning a switch off (the
/// kill switches) and a rename admit a PAT; a delete keeps [`PatConsent`]'s guard. Platform writers
/// (`CONNECTED_APPS` pruning a deleted collection's grants) and platform admins pass.
#[derive(Debug, Default)]
pub struct ConnectedAppSession;

/// Whether a write of `body` over `stored` widens the app (C3a).
pub fn widens_app(access: Access, stored: Option<&Record>, body: Option<&Record>) -> bool {
    match access {
        Access::Delete => false,
        Access::Create => true,
        Access::Update => {
            let Some(body) = body else {
                return false;
            };
            let changed = |name: &str| {
                body.get(name)
                    .is_some_and(|value| stored.and_then(|s| s.get(name)) != Some(value))
            };
            APP_WIDENING.iter().any(|name| changed(name))
                || APP_SWITCHES.iter().any(|name| {
                    body.get(*name) == Some(&Value::Bool(true))
                        && stored.and_then(|s| s.get(*name)) != Some(&Value::Bool(true))
                })
                || APP_UNBINDERS.iter().any(|name| {
                    body.get(*name) == Some(&Value::Bool(false))
                        && stored.and_then(|s| s.get(*name)) != Some(&Value::Bool(false))
                })
                || (body.get("requireConsent") == Some(&Value::Bool(false))
                    && stored.and_then(|s| s.get("requireConsent")) != Some(&Value::Bool(false)))
        }
    }
}

impl AccessHook for ConnectedAppSession {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if !matches!(context.actor, Actor::User { .. }) || !widens_app(access, stored, body) {
                return Ok(());
            }
            if on_session(&context) {
                return Ok(());
            }
            Err(WriteError::Refused {
                code: CONNECTED_APP_NEEDS_SESSION,
                detail: "Creating or widening a connected app needs a signed-in session".to_owned(),
            })
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        APP_WIDENING
            .iter()
            .chain(APP_SWITCHES.iter())
            .chain(APP_UNBINDERS.iter())
            .chain(["requireConsent"].iter())
            .map(|name| StoredRead::new(Trigger::Field((*name).to_owned()), collection.name(), name))
            .collect()
    }
}

/// Whether [`ManagedByGit`] reaches this write at all (R13, R14): only a user's write outside an
/// apply, of a row that is not personal.
fn managed_reaches(actor: &Actor, apply: bool, personal: bool) -> bool {
    matches!(actor, Actor::User { .. }) && !apply && !personal
}

/// Spec p2/37 R13, R14: see the module docs.
pub struct ManagedByGit(Settings);

impl std::fmt::Debug for ManagedByGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagedByGit").finish_non_exhaustive()
    }
}

/// Spec p3/15 C2: whether the write is of a `local` setting's value, which no apply can write,
/// so `block` admits it. The definition is the created row's `key`, else the stored row's.
fn local_setting(
    settings: &Settings,
    context: &HookContext<'_>,
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> bool {
    if context.collection.name() != kn_settings::SETTING_VALUES {
        return false;
    }
    let row = if access == Access::Create { body } else { stored };
    let Some(key) = row.and_then(|row| row.get("key")).and_then(Value::as_str) else {
        return false;
    };
    registry_of(settings, context).definition(key).is_some_and(|d| d.local)
}

impl AccessHook for ManagedByGit {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let apply = context.pipeline.apply().is_some();
            if !managed_reaches(context.actor, apply, personal(&context)) {
                return Ok(());
            }
            if local_setting(&self.0, &context, access, stored, body) {
                return Ok(());
            }
            // Read in the write's transaction, so a value the same transaction wrote counts.
            let view = core_settings::hooks::view_for_tx(&self.0, tx).await?;
            if view.get::<String>(MANAGED_BY_GIT).is_ok_and(|mode| mode == "block") {
                return Err(WriteError::Refused {
                    code: CONFIG_MANAGED_BY_GIT,
                    detail: format!(
                        "This tenant's configuration is managed by git: change {} through its repository",
                        context.collection.name()
                    ),
                });
            }
            Ok(())
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // Decides on the actor and the tenant's setting; for a setting value, also on the stored
        // row's `key` (spec p3/15 C2: a local setting passes).
        if collection.name() != kn_settings::SETTING_VALUES {
            return Vec::new();
        }
        [Trigger::AnyUpdate, Trigger::Delete]
            .iter()
            .flat_map(|trigger| StoredRead::each(trigger, collection.name(), &["key"]))
            .collect()
    }
}

/// What [`SettingAccess`] decides, from the facts it read.
#[derive(Debug, PartialEq, Eq)]
enum SettingVerdict {
    /// Go on.
    Pass,
    /// Check 2: the caller may not see the key, so it answers as an undefined one.
    Hidden,
    /// Check 4.
    Forbidden,
    /// A guard setting, off a session.
    NeedsSession,
}

fn setting_verdict(
    definition: &Definition,
    holds: impl Fn(&str) -> bool,
    platform_admin: bool,
    apply: bool,
    session: bool,
) -> SettingVerdict {
    if !authz::sees(platform_admin, definition) {
        SettingVerdict::Hidden
    } else if !authz::permits(holds, platform_admin, definition, Level::Tenant) {
        SettingVerdict::Forbidden
    } else if definition.guard && !apply && !session {
        SettingVerdict::NeedsSession
    } else {
        SettingVerdict::Pass
    }
}

/// Settings write checks 2 and 4 on every path (spec p2/31 R49): see the module docs.
pub struct SettingAccess(Settings);

impl std::fmt::Debug for SettingAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingAccess").finish_non_exhaustive()
    }
}

impl AccessHook for SettingAccess {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Actor::User { tenant_id, user_id, .. } = context.actor else {
                return Ok(());
            };
            let template = context.collection.name() == ORG_NODE_TEMPLATES;
            let keys: Vec<String> = if template {
                // R3: the values the write sends, on a create and an update alike.
                match (access, body) {
                    (Access::Delete, _) | (_, None) => return Ok(()),
                    (_, Some(body)) => template_setting_keys(body),
                }
            } else {
                let row = if access == Access::Create { body } else { stored };
                match row.and_then(|row| row.get("key")).and_then(Value::as_str) {
                    Some(key) => vec![key.to_owned()],
                    None => return Ok(()),
                }
            };
            let registry = registry_of(&self.0, &context);
            let definitions: Vec<(&str, &Definition)> = keys
                .iter()
                .filter_map(|key| registry.definition(key).map(|d| (key.as_str(), d)))
                .collect();
            if definitions.is_empty() {
                return Ok(());
            }
            let forbidden = || WriteError::Forbidden(authz::FORBIDDEN_DETAIL.to_owned());
            let evidence = context
                .user_authorization
                .and_then(trusted_evidence)
                .filter(|evidence| evidence.is_user(*tenant_id, *user_id))
                .ok_or_else(forbidden)?;
            let apply = context.pipeline.apply().is_some();
            let read;
            let holds: Box<dyn Fn(&str) -> bool + Send> = match evidence.pinned_held() {
                Some(pinned) => Box::new(move |name| pinned.contains(name)),
                None if apply => return Err(forbidden()),
                None => {
                    let Tx::Tenant(tenant) = &mut *tx else {
                        return Err(forbidden());
                    };
                    read = evidence.read_principal(tenant, *user_id).await?.ok_or_else(forbidden)?;
                    Box::new(|name| read.has(name))
                }
            };
            let session = on_session(&context);
            for (key, definition) in definitions {
                let verdict = setting_verdict(definition, &holds, evidence.is_platform_admin(), apply, session);
                match (verdict, template) {
                    (SettingVerdict::Pass, _) => {}
                    // R3: a value the template's writer may not write, at its member.
                    (SettingVerdict::Hidden | SettingVerdict::Forbidden, true) => {
                        return Err(WriteError::RefusedAt(Box::new(core_metadata::ConflictAt {
                            code: "FORBIDDEN",
                            detail: authz::FORBIDDEN_DETAIL.to_owned(),
                            pointer: format!("/data/attributes/settings/{key}"),
                            meta: serde_json::Map::new(),
                        })));
                    }
                    (SettingVerdict::Hidden, false) => {
                        return Err(WriteError::Validation(core_settings::hooks::field_errors(
                            context.registry.prefixes(),
                            &SettingsFailure::NotFound(key.to_owned()),
                        )));
                    }
                    (SettingVerdict::Forbidden, false) => return Err(forbidden()),
                    (SettingVerdict::NeedsSession, _) => {
                        return Err(needs_session(&format!(
                            "Setting '{key}' needs a signed-in session or an approved plan"
                        )));
                    }
                }
            }
            Ok(())
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // A template's keys are the body's (R3): nothing stored is read.
        if collection.name() == ORG_NODE_TEMPLATES {
            return Vec::new();
        }
        // The definition is the stored row's `key`, on an update and a delete.
        [Trigger::AnyUpdate, Trigger::Delete]
            .iter()
            .flat_map(|trigger| StoredRead::each(trigger, collection.name(), &["key"]))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_metadata::store::Record;
    use kn_db::TenantId;
    use kn_settings::{DEFAULT_WRITE_PERMISSION, Exposure, Scope};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    /// Spec p2/37 R14: platform writers, platform admins, an apply and a personal row pass a
    /// `block`ed tenant; only a user's own write outside an apply meets the setting.
    #[test]
    fn managed_by_git_platform_actors_are_exempt() {
        assert!(managed_reaches(&user(), false, false));
        assert!(!managed_reaches(&user(), true, false));
        assert!(!managed_reaches(&user(), false, true));
        assert!(!managed_reaches(&Actor::MIGRATE, false, false));
        assert!(!managed_reaches(&Actor::PACKAGE_INSTALL, false, false));
        let admin = Actor::PlatformAdmin {
            user_id: Uuid::now_v7(),
            home_tenant_id: TenantId::generate(),
        };
        assert!(!managed_reaches(&admin, false, false));
    }

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map.into_iter().collect(),
            _ => unreachable!(),
        }
    }

    fn registry() -> SystemCollectionRegistry {
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    }

    fn user() -> Actor {
        Actor::User {
            tenant_id: TenantId::generate(),
            user_id: Uuid::now_v7(),
            via: None,
            credential: Default::default(),
        }
    }

    fn definition(guard: bool) -> Definition {
        Definition {
            key: "config.managed-by-git".into(),
            label: "x".into(),
            description: String::new(),
            category: "config".into(),
            schema: json!({"type": "string"}),
            default: json!("off"),
            allowed_scopes: vec![Scope::Tenant],
            exposure: Exposure::Admin,
            write_permission: DEFAULT_WRITE_PERMISSION.into(),
            user_editable: false,
            protected: false,
            guard,
            local: false,
            combine: None,
            owner: "core".into(),
        }
    }

    /// R49: a step the plan left non-destructive, or that holds the apply's consent, passes: the
    /// coordinator decided. The same write off an apply needs the setting.
    #[test]
    fn non_destructive_apply_step_passes_pat_consent() {
        let registry = registry();
        let grants = registry.get("profile-object-permissions").unwrap();
        assert!(grants.spec.grants);
        let body = record(json!({"canRead": true}));
        let actor = user();
        assert_eq!(
            consent(&actor, true, false, grants, None, Some(&body)),
            Consent::Pass,
            "an apply's PAT"
        );
        assert_eq!(
            consent(&actor, false, false, grants, None, Some(&body)),
            Consent::Setting,
            "the same PAT on the resource route"
        );
        assert_eq!(
            consent(&actor, false, true, grants, None, Some(&body)),
            Consent::Pass,
            "a session"
        );
        let admin = Actor::PlatformAdmin {
            user_id: Uuid::now_v7(),
            home_tenant_id: TenantId::generate(),
        };
        assert_eq!(
            consent(&admin, false, false, grants, None, Some(&body)),
            Consent::Pass,
            "only Actor::User"
        );
        assert!(!exposed(&actor, true, false), "the delete guard passes under an apply");
    }

    /// R21: a new collection at the attribute's default exposes nothing; another value, or a
    /// change against the stored row, is an access step.
    #[test]
    fn create_at_default_is_no_access_change() {
        let registry = registry();
        let collections = registry.get(core_model::kernel::COLLECTIONS).unwrap();
        let access = collections
            .fields
            .iter()
            .find(|field| field.spec.access.is_declared() && field.spec.default.is_some())
            .expect("an access attribute with a default");
        let name = access.name();
        let default = access.spec.default.clone().unwrap();
        let actor = user();
        let at_default = record(json!({ name: default }));
        let omitted = record(json!({"name": "orders"}));
        for body in [&at_default, &omitted] {
            assert_eq!(
                consent(&actor, false, false, collections, None, Some(body)),
                Consent::Pass,
                "{body:?}"
            );
        }
        let other = other_value(access);
        let changed = record(json!({ name: other }));
        assert_eq!(
            consent(&actor, false, false, collections, None, Some(&changed)),
            Consent::Setting,
            "a create off the default"
        );
        let stored = record(json!({ name: other }));
        assert_eq!(
            consent(&actor, false, false, collections, Some(&stored), Some(&changed)),
            Consent::Pass,
            "the stored value resent"
        );
        assert_eq!(
            consent(&actor, false, false, collections, Some(&stored), Some(&at_default)),
            Consent::Setting,
            "an update back to the default still changes the stored row"
        );
        assert_eq!(
            consent(&actor, false, false, collections, Some(&stored), Some(&omitted)),
            Consent::Pass,
            "an update that does not name it"
        );
    }

    fn other_value(field: &Field) -> Value {
        match &field.spec.default {
            Some(Value::Bool(value)) => json!(!value),
            _ => field
                .spec
                .enum_values
                .iter()
                .flatten()
                .find(|value| Some(&json!(value)) != field.spec.default.as_ref())
                .map_or(json!("x"), |value| json!(value)),
        }
    }

    /// Checks 2 and 4, then the guard. A hidden key stays hidden from a caller who could not
    /// write it anyway; a guard key is refused off a session, whatever the tenant setting says.
    #[test]
    fn setting_checks_run_in_order() {
        let has = |name: &str| name == DEFAULT_WRITE_PERMISSION;
        let none = |_: &str| false;
        let plain = definition(false);
        let guard = definition(true);
        let mut hidden = definition(true);
        hidden.exposure = Exposure::Platform;
        let mut protected = definition(false);
        protected.protected = true;
        assert_eq!(setting_verdict(&plain, has, false, false, false), SettingVerdict::Pass);
        assert_eq!(
            setting_verdict(&plain, none, false, false, true),
            SettingVerdict::Forbidden
        );
        assert_eq!(
            setting_verdict(&hidden, has, false, false, true),
            SettingVerdict::Hidden
        );
        assert_eq!(setting_verdict(&hidden, has, true, false, true), SettingVerdict::Pass);
        assert_eq!(
            setting_verdict(&protected, has, false, true, true),
            SettingVerdict::Forbidden,
            "a tenant admin cannot apply a raised limit"
        );
        assert_eq!(
            setting_verdict(&guard, has, false, false, false),
            SettingVerdict::NeedsSession
        );
        assert_eq!(setting_verdict(&guard, has, false, false, true), SettingVerdict::Pass);
        assert_eq!(
            setting_verdict(&guard, has, false, true, false),
            SettingVerdict::Pass,
            "R32 decided"
        );
        assert_eq!(
            setting_verdict(&guard, none, false, true, false),
            SettingVerdict::Forbidden,
            "an apply keeps check 4"
        );
    }

    /// Kn-dev spec p5/08 C3a and p6/17 R18: turning any switch on widens an app; turning one off, or
    /// sending what it holds, does not.
    #[test]
    fn each_app_switch_widens_only_when_turned_on() {
        assert!(APP_SWITCHES.contains(&"signsDocuments"));
        let row = |name: &str, value: bool| -> Record { [(name.to_owned(), json!(value))].into_iter().collect() };
        for name in APP_SWITCHES {
            let (on, off) = (row(name, true), row(name, false));
            assert!(widens_app(Access::Update, Some(&off), Some(&on)), "{name}");
            assert!(!widens_app(Access::Update, Some(&on), Some(&on)), "{name}");
            assert!(!widens_app(Access::Update, Some(&on), Some(&off)), "{name}");
        }
    }
}
