//! A module install's or a connected app's service principal (kn-dev spec p4/02 C14–C16, C25;
//! spec p5/08 C14: [`Owner`]). **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! One principal per install: a `SERVICE` user (no email, no username, no credential) holding its
//! own service profile `module-<install id>` (`servicePrincipal: true`), whose grants are the
//! version's declared `permissions` plus `API_ACCESS`. [`Principals`] is the only writer of them:
//! every write goes through the pipeline in the install's `TenantTx` as
//! `Actor::Platform(PlatformWriter::MODULE_HOST)` (an app's as `CONNECTED_APPS`, its profile
//! `connected-app-<app id>`), so validation, history, the outbox and the bundle recompile run as
//! for any write, and the `users` and `profiles` hooks refuse every other writer with
//! `403 MANAGED_BY_MODULE` (`MANAGED_BY_CONNECTED_APP`). A principal is never deleted: retired is a flag, and a
//! retired principal never resumes.
//!
//! Mechanism only: each name must resolve in the tenant's catalog, collections and fields, but
//! whether a module may ask for it (`serviceGrantable`, a system collection's write actions) and
//! whether the consenting admin holds it is slice 03's consent plan (C15a).

use std::collections::{BTreeMap, BTreeSet};

use core_identity_data::users::{SERVICE, service_display_name};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Pipeline, PlatformWriter, Request, WriteError, audit};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS, PROFILES, USERS};
use kn_audit::Target;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The permission every principal holds (C15a: never in the declared list).
pub const API_ACCESS: &str = "API_ACCESS";

const PERMISSIONS: &str = "permissions";
const SYSTEM_GRANTS: &str = "profile-system-permissions";
const OBJECT_GRANTS: &str = "profile-object-permissions";
const FIELD_GRANTS: &str = "profile-field-permissions";
/// The delegation profile's attribute holding `permissions.delegated.userCollections` (kn-dev spec
/// p5/14 C5), written only by the module host.
const DELEGATED_USER_COLLECTIONS: &str = "delegatedUserCollections";
/// Kn-dev spec p5/16 C6: the delegation profile's `delegatedDirectActions`.
const DELEGATED_DIRECT_ACTIONS: &str = "delegatedDirectActions";
/// Kn-dev spec p8/06 R3: the delegation profile's `delegatedReadOnlySystem`.
const DELEGATED_READ_ONLY_SYSTEM: &str = "delegatedReadOnlySystem";

/// A record action a grant allows on a collection (spec p2/04).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecordAction {
    /// `read`.
    Read,
    /// `create`.
    Create,
    /// `edit`.
    Edit,
    /// `delete`.
    Delete,
}

impl RecordAction {
    /// Every action, in the order a grant name lists them.
    pub const ALL: [Self; 4] = [Self::Read, Self::Create, Self::Edit, Self::Delete];

    /// The manifest's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Create => "create",
            Self::Edit => "edit",
            Self::Delete => "delete",
        }
    }

    /// The object grant row's flag.
    fn flag(self) -> &'static str {
        match self {
            Self::Read => "canRead",
            Self::Create => "canCreate",
            Self::Edit => "canEdit",
            Self::Delete => "canDelete",
        }
    }
}

/// A field's restriction (spec p2/04 C11): a field without one is `VISIBLE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Visibility {
    /// `READ_ONLY`.
    ReadOnly,
    /// `HIDDEN`.
    Hidden,
}

impl Visibility {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "READ_ONLY",
            Self::Hidden => "HIDDEN",
        }
    }
}

/// One `objects` entry of the manifest's `permissions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectGrant {
    /// The collection's name.
    pub collection: String,
    /// The actions allowed on it.
    pub actions: Vec<RecordAction>,
}

/// One `fields` entry of the manifest's `permissions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldGrant {
    /// The collection's name.
    pub collection: String,
    /// The field's name.
    pub field: String,
    /// Its restriction.
    pub visibility: Visibility,
}

/// One `permissions.delegated.moduleRoutes` entry (kn-dev spec p8/05 C9, p8/06 R7): the route
/// keys of another module whose `GET` the module may call for a caller, each a route that declares
/// `delegatedCallers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleRouteGrant {
    /// The other module's id.
    pub module: String,
    /// Its route keys, sorted, without repeats.
    pub routes: Vec<String>,
}

/// The grants a principal's profile holds: a module version's declared `permissions` (manifest
/// v2, C15a), which slice 03's consent approved. `API_ACCESS` is added, never listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// System permission names.
    pub system: Vec<String>,
    /// Record actions per collection.
    pub objects: Vec<ObjectGrant>,
    /// Field restrictions.
    pub fields: Vec<FieldGrant>,
    /// Kn-dev spec p5/14 C5: the record actions on every user collection of the tenant
    /// (`permissions.delegated.userCollections`), in the manifest's order. Only a delegation
    /// profile holds any (its `delegatedUserCollections`); empty everywhere else.
    pub user_collections: Vec<RecordAction>,
    /// Kn-dev spec p5/16 C6: `permissions.delegated.directActions`. Only a delegation profile
    /// holds it (its `delegatedDirectActions`); `false` everywhere else.
    pub direct_actions: bool,
    /// Kn-dev spec p8/06 R3: `permissions.delegated.readOnlySystem`, in the manifest's order. Only a
    /// delegation profile holds any (its `delegatedReadOnlySystem`); empty everywhere else.
    pub read_only_system: Vec<String>,
    /// Kn-dev spec p8/05 C9, p8/06 R7: `permissions.delegated.moduleRoutes`, sorted by module. Only
    /// an install's stored delegated grants hold any; core reads them when a delegated token calls
    /// a `delegatedCallers` route. Empty everywhere else.
    pub module_routes: Vec<ModuleRouteGrant>,
}

impl Grants {
    /// Kn-dev spec p8/05 C9, p8/06 R7: whether `moduleRoutes` names `module`'s route `key`.
    pub fn allows_module_route(&self, module: &str, key: &str) -> bool {
        self.module_routes
            .iter()
            .any(|grant| grant.module == module && grant.routes.iter().any(|route| route == key))
    }

    /// The grant names an audit entry lists (C25): `system:<name>`, `object:<collection>:<actions>`,
    /// `field:<collection>.<field>:<visibility>`, (kn-dev spec p5/14 C5) `userCollections:<actions>`
    /// and (kn-dev spec p5/16 C6) `directActions`. `API_ACCESS`, always held, is not listed.
    pub fn names(&self) -> BTreeSet<String> {
        let mut names: BTreeSet<String> = self
            .system
            .iter()
            .filter(|name| name.as_str() != API_ACCESS)
            .map(|name| format!("system:{name}"))
            .collect();
        for object in &self.objects {
            let held: BTreeSet<RecordAction> = object.actions.iter().copied().collect();
            if let Some(name) = object_name(&object.collection, &held) {
                names.insert(name);
            }
        }
        for field in &self.fields {
            names.insert(field_name(&field.collection, &field.field, field.visibility.as_str()));
        }
        let user = self.user_collection_words();
        if !user.is_empty() {
            names.insert(format!("userCollections:{}", user.join(",")));
        }
        if self.direct_actions {
            names.insert("directActions".to_owned());
        }
        for name in &self.read_only_system {
            names.insert(format!("readOnlySystem:{name}"));
        }
        for grant in &self.module_routes {
            for key in &grant.routes {
                names.insert(format!("moduleRoute:{}.{key}", grant.module));
            }
        }
        names
    }

    /// `user_collections` in the order read, create, edit, delete, without repeats: the stored
    /// `delegatedUserCollections` (kn-dev spec p5/14 C5).
    pub fn user_collection_words(&self) -> Vec<&'static str> {
        RecordAction::ALL
            .into_iter()
            .filter(|a| self.user_collections.contains(a))
            .map(RecordAction::as_str)
            .collect()
    }
}

fn object_name(collection: &str, actions: &BTreeSet<RecordAction>) -> Option<String> {
    if actions.is_empty() {
        return None;
    }
    let listed: Vec<&str> = RecordAction::ALL
        .iter()
        .filter(|a| actions.contains(a))
        .map(|a| a.as_str())
        .collect();
    Some(format!("object:{collection}:{}", listed.join(",")))
}

fn field_name(collection: &str, field: &str, visibility: &str) -> String {
    format!("field:{collection}.{field}:{visibility}")
}

/// The install a principal belongs to.
#[derive(Clone, Copy, Debug)]
pub struct Install<'a> {
    /// The install's id: the profile is `module-<id>`.
    pub id: Uuid,
    /// The installed module's id.
    pub module_id: &'a str,
    /// The request that changes the install, for the writes' and audit entries' correlation.
    pub correlation_id: Option<&'a str>,
}

/// A principal's owner (kn-dev spec p5/08 C14): who writes it, how its profile is named and what
/// its audit entries say. A module install's ([`Install`]) and a connected app's ([`App`]); each
/// writes only its own principals (the `users` and `profiles` hooks check it by the profile's name).
pub trait Owner {
    /// The platform writer every write runs as.
    fn writer(&self) -> PlatformWriter;
    /// The request that changes the owner, for the writes' and audit entries' correlation.
    fn correlation_id(&self) -> Option<&str>;
    /// The service profile's name.
    fn profile_name(&self) -> String;
    /// The service profile's description.
    fn profile_description(&self) -> String;
    /// The principal's name when the given one cleans to nothing.
    fn fallback_name(&self) -> &str;
    /// The audit event family: `module-principal` or `connected-app-principal`.
    fn family(&self) -> &'static str;
    /// The details member that names the owner: `installId` or `appId`, plus what `created` adds.
    fn identity(&self, created: bool) -> Map<String, Value>;
}

impl Owner for Install<'_> {
    fn writer(&self) -> PlatformWriter {
        PlatformWriter::MODULE_HOST
    }

    fn correlation_id(&self) -> Option<&str> {
        self.correlation_id
    }

    fn profile_name(&self) -> String {
        format!("module-{}", self.id)
    }

    fn profile_description(&self) -> String {
        format!("Service profile of an install of module {}", self.module_id)
    }

    fn fallback_name(&self) -> &str {
        self.module_id
    }

    fn family(&self) -> &'static str {
        "module-principal"
    }

    fn identity(&self, created: bool) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("installId".into(), json!(self.id));
        if created {
            map.insert("moduleId".into(), json!(self.module_id));
        }
        map
    }
}

/// The connected app a principal belongs to (kn-dev spec p5/08 C14).
#[derive(Clone, Copy, Debug)]
pub struct App<'a> {
    /// The app's id: the profile is `connected-app-<id>`.
    pub id: Uuid,
    /// The app's `name`.
    pub name: &'a str,
    /// The write that changes the app, for correlation.
    pub correlation_id: Option<&'a str>,
}

impl Owner for App<'_> {
    fn writer(&self) -> PlatformWriter {
        PlatformWriter::CONNECTED_APPS
    }

    fn correlation_id(&self) -> Option<&str> {
        self.correlation_id
    }

    fn profile_name(&self) -> String {
        format!("{}{}", core_identity_data::users::CONNECTED_APP_PROFILE_PREFIX, self.id)
    }

    fn profile_description(&self) -> String {
        format!("Service profile of connected app {}", self.name)
    }

    fn fallback_name(&self) -> &str {
        self.name
    }

    fn family(&self) -> &'static str {
        "connected-app-principal"
    }

    fn identity(&self, created: bool) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("appId".into(), json!(self.id));
        if created {
            map.insert("name".into(), json!(self.name));
        }
        map
    }
}

/// A principal: its user and its profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Principal {
    /// The `SERVICE` user.
    pub user_id: Uuid,
    /// Its service profile.
    pub profile_id: Uuid,
}

/// A lifecycle step's result: commit the transaction with `pending` (`Outbox::commit`).
#[derive(Debug)]
pub struct Done<T> {
    /// What the step made.
    pub value: T,
    /// The events and audit entries the step enqueued.
    pub pending: Vec<PendingReceipt>,
}

/// Why a lifecycle step was refused.
#[derive(Debug, thiserror::Error)]
pub enum PrincipalError {
    /// A retired principal never resumes or changes its grants (C16).
    #[error("the service principal is retired")]
    Retired,
    /// No `SERVICE` user with the principal's id and profile.
    #[error("no such service principal")]
    NotFound,
    /// A system permission the tenant's catalog does not have, or one only the platform-admin
    /// grant carries.
    #[error("permission {0} cannot be granted")]
    Permission(String),
    /// A collection the tenant does not have.
    #[error("unknown collection {0}")]
    Collection(String),
    /// A field the collection does not have.
    #[error("unknown field {collection}.{field}")]
    Field {
        /// The collection.
        collection: String,
        /// The field.
        field: String,
    },
    /// The pipeline refused a write.
    #[error(transparent)]
    Write(#[from] WriteError),
}

/// The grants as rows: system names (with `API_ACCESS`), object flags by collection id and
/// visibility by field id, and the audit names.
#[derive(Debug, Default)]
struct Resolved {
    system: BTreeSet<String>,
    objects: BTreeMap<Uuid, BTreeSet<RecordAction>>,
    fields: BTreeMap<Uuid, &'static str>,
    names: BTreeSet<String>,
}

/// The lifecycle functions (C16), public to slice 03. Each takes the install's `TenantTx`; the
/// caller commits it with the returned `pending`.
#[derive(Clone)]
pub struct Principals {
    pipeline: Pipeline,
}

impl std::fmt::Debug for Principals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Principals").finish_non_exhaustive()
    }
}

impl Principals {
    /// The lifecycle on `pipeline`, the tenant write pipeline.
    pub fn new(pipeline: Pipeline) -> Self {
        Self { pipeline }
    }

    fn request<'a>(owner: &'a impl Owner) -> Request<'a> {
        Request::platform(owner.writer(), owner.correlation_id(), None)
    }

    fn collection(&self, name: &str) -> Result<&Collection, WriteError> {
        self.pipeline
            .registry()
            .get(name)
            .ok_or_else(|| WriteError::Internal(format!("no {name} collection")))
    }

    /// Adds the profile `module-<install id>`, its grants (`grants` and `API_ACCESS`) and the
    /// `SERVICE` user holding it, `ACTIVE`, named `display_name` cleaned (C14; the module id when
    /// nothing is left). Audits `module-principal.created`.
    pub async fn create(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        display_name: &str,
        grants: &Grants,
    ) -> Result<Done<Principal>, PrincipalError> {
        let request = Self::request(install);
        let resolved = self.resolve(tx, grants).await?;
        let mut pending = Vec::new();
        let profile = record(json!({
            "name": install.profile_name(),
            "description": install.profile_description(),
            "servicePrincipal": true,
        }));
        let written = self
            .pipeline
            .create(&mut Tx::Tenant(tx), &request, self.collection(PROFILES)?, profile)
            .await?;
        pending.extend(written.pending);
        let profile_id = id(&written.record)?;
        pending.extend(self.write_grants(tx, install, profile_id, &resolved).await?);
        let mut name = service_display_name(display_name);
        if name.is_empty() {
            name = service_display_name(install.fallback_name());
        }
        let user = record(json!({
            "userType": SERVICE,
            "firstName": name,
            "status": "ACTIVE",
            "profileId": profile_id,
        }));
        let written = self
            .pipeline
            .create(&mut Tx::Tenant(tx), &request, self.collection(USERS)?, user)
            .await?;
        pending.extend(written.pending);
        let principal = Principal {
            user_id: id(&written.record)?,
            profile_id,
        };
        let mut details = install.identity(true);
        details.insert("profileId".into(), json!(profile_id));
        details.insert("grants".into(), json!(resolved.names.iter().collect::<Vec<_>>()));
        pending.push(self.audit(tx, install, "created", principal, &details).await?);
        Ok(Done {
            value: principal,
            pending,
        })
    }

    /// Replaces the profile's grants with `grants` and `API_ACCESS` (an upgrade, R12). Audits
    /// `module-principal.grants-changed` with the names added and removed, when any changed.
    pub async fn set_grants(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        principal: &Principal,
        grants: &Grants,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let stored = self.stored(tx, principal).await?;
        if retired(&stored) {
            return Err(PrincipalError::Retired);
        }
        let resolved = self.resolve(tx, grants).await?;
        let before = self.held_names(tx, principal.profile_id).await?;
        let mut pending = self.write_grants(tx, install, principal.profile_id, &resolved).await?;
        let added: Vec<String> = resolved.names.difference(&before).cloned().collect();
        let removed: Vec<String> = before.difference(&resolved.names).cloned().collect();
        if !added.is_empty() || !removed.is_empty() {
            let mut details = install.identity(false);
            details.insert("added".into(), json!(added));
            details.insert("removed".into(), json!(removed));
            pending.push(self.audit(tx, install, "grants-changed", *principal, &details).await?);
        }
        Ok(pending)
    }

    /// Kn-dev spec p5/01 C6: writes the install's delegated grants (`grants` and `API_ACCESS`) to
    /// its delegation profile `module-<install id>-delegated`, held by no user, creating the
    /// profile when `profile` is `None` (an install, or an upgrade that first declares any).
    /// Answers the profile's id. Uninstall leaves the profile: the principal's retirement ends
    /// every delegated token, and a profile with no holder grants nobody anything.
    pub async fn set_delegated_grants(
        &self,
        tx: &mut TenantTx<'_>,
        install: &Install<'_>,
        profile: Option<Uuid>,
        grants: &Grants,
    ) -> Result<Done<Uuid>, PrincipalError> {
        let request = Self::request(install);
        let resolved = self.resolve(tx, grants).await?;
        let mut pending = Vec::new();
        // Kn-dev spec p5/14 C5: the record actions on every user collection, which the bundle
        // compiles into the delegation side; null when the version declares none.
        let words = grants.user_collection_words();
        let user_collections = if words.is_empty() { Value::Null } else { json!(words) };
        // Kn-dev spec p8/06 R3: the read-only system names, sorted; null when none.
        let read_only: BTreeSet<&str> = grants.read_only_system.iter().map(String::as_str).collect();
        let read_only = if read_only.is_empty() {
            Value::Null
        } else {
            json!(read_only)
        };
        let profile_id = match profile {
            Some(id) => {
                let profiles = self.collection(PROFILES)?;
                let stored = store::find(&mut Tx::Tenant(tx), profiles, id, false).await?;
                let held = stored
                    .as_ref()
                    .and_then(|row| row.get(DELEGATED_USER_COLLECTIONS))
                    .cloned()
                    .unwrap_or(Value::Null);
                let held_direct = stored
                    .as_ref()
                    .and_then(|row| row.get(DELEGATED_DIRECT_ACTIONS))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let held_read_only = stored
                    .as_ref()
                    .and_then(|row| row.get(DELEGATED_READ_ONLY_SYSTEM))
                    .cloned()
                    .unwrap_or(Value::Null);
                if held != user_collections || held_direct != grants.direct_actions || held_read_only != read_only {
                    let body = record(json!({
                        DELEGATED_USER_COLLECTIONS: user_collections,
                        DELEGATED_DIRECT_ACTIONS: grants.direct_actions,
                        DELEGATED_READ_ONLY_SYSTEM: read_only,
                    }));
                    let written = self
                        .pipeline
                        .update(&mut Tx::Tenant(tx), &request, profiles, id, body)
                        .await?;
                    pending.extend(written.pending);
                }
                id
            }
            None => {
                let row = record(json!({
                    "name": format!("module-{}-delegated", install.id),
                    "description": format!(
                        "What an install of module {} may use for a caller (its delegated grants)",
                        install.module_id
                    ),
                    "servicePrincipal": true,
                    "delegation": true,
                    DELEGATED_USER_COLLECTIONS: user_collections,
                    DELEGATED_DIRECT_ACTIONS: grants.direct_actions,
                    DELEGATED_READ_ONLY_SYSTEM: read_only,
                }));
                let written = self
                    .pipeline
                    .create(&mut Tx::Tenant(tx), &request, self.collection(PROFILES)?, row)
                    .await?;
                pending.extend(written.pending);
                id(&written.record)?
            }
        };
        pending.extend(self.write_grants(tx, install, profile_id, &resolved).await?);
        Ok(Done {
            value: profile_id,
            pending,
        })
    }

    /// Sets the principal `INACTIVE` (the install is disabled): its tokens end (C24). Audits
    /// `module-principal.suspended`; nothing when it is already inactive.
    pub async fn suspend(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        principal: &Principal,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let stored = self.stored(tx, principal).await?;
        if text(&stored, "status") != Some("ACTIVE") {
            return Ok(Vec::new());
        }
        self.set_status(tx, install, principal, json!({"status": "INACTIVE"}), "suspended")
            .await
    }

    /// Sets the principal `ACTIVE` again (the install is enabled); no old token revives (C24).
    /// Audits `module-principal.resumed`; nothing when it is already active. A retired principal
    /// never resumes.
    pub async fn resume(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        principal: &Principal,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let stored = self.stored(tx, principal).await?;
        if retired(&stored) {
            return Err(PrincipalError::Retired);
        }
        if text(&stored, "status") == Some("ACTIVE") {
            return Ok(Vec::new());
        }
        self.set_status(tx, install, principal, json!({"status": "ACTIVE"}), "resumed")
            .await
    }

    /// Sets the principal `INACTIVE` for good and stamps `retiredAt` (the install is uninstalled).
    /// It is kept: records, history and audit keep naming it. Audits `module-principal.retired`;
    /// nothing when it is already retired.
    pub async fn retire(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        principal: &Principal,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let stored = self.stored(tx, principal).await?;
        if retired(&stored) {
            return Ok(Vec::new());
        }
        let body = json!({"status": "INACTIVE", "retiredAt": jiff::Timestamp::now().to_string()});
        self.set_status(tx, install, principal, body, "retired").await
    }

    /// Keeps the principal's name equal to its owner's (kn-dev spec p5/08 C14: an app's
    /// `displayName` or `name`, cleaned as [`Principals::create`] does). Nothing when it already is.
    pub async fn rename(
        &self,
        tx: &mut TenantTx<'_>,
        owner: &impl Owner,
        principal: &Principal,
        display_name: &str,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let stored = self.stored(tx, principal).await?;
        let mut name = service_display_name(display_name);
        if name.is_empty() {
            name = service_display_name(owner.fallback_name());
        }
        if text(&stored, "firstName") == Some(name.as_str()) {
            return Ok(Vec::new());
        }
        let written = self
            .pipeline
            .update(
                &mut Tx::Tenant(tx),
                &Self::request(owner),
                self.collection(USERS)?,
                principal.user_id,
                record(json!({"firstName": name})),
            )
            .await?;
        Ok(written.pending)
    }

    async fn set_status(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        principal: &Principal,
        body: Value,
        event: &str,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let written = self
            .pipeline
            .update(
                &mut Tx::Tenant(tx),
                &Self::request(install),
                self.collection(USERS)?,
                principal.user_id,
                record(body),
            )
            .await?;
        let mut pending = written.pending;
        let details = install.identity(false);
        pending.push(self.audit(tx, install, event, *principal, &details).await?);
        Ok(pending)
    }

    /// The principal's stored user row: a `SERVICE` row holding its profile.
    /// The principal whose `SERVICE` user is `user_id` (an install's `principal_id`), with its
    /// profile.
    pub async fn of(&self, tx: &mut TenantTx<'_>, user_id: Uuid) -> Result<Principal, PrincipalError> {
        let users = self.collection(USERS)?;
        let row = store::find(&mut Tx::Tenant(tx), users, user_id, false)
            .await?
            .filter(|row| text(row, "userType") == Some(SERVICE))
            .ok_or(PrincipalError::NotFound)?;
        let profile_id = text(&row, "profileId")
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or(PrincipalError::NotFound)?;
        Ok(Principal { user_id, profile_id })
    }

    async fn stored(&self, tx: &mut TenantTx<'_>, principal: &Principal) -> Result<Record, PrincipalError> {
        let users = self.collection(USERS)?;
        let row = store::find(&mut Tx::Tenant(tx), users, principal.user_id, false)
            .await?
            .filter(|row| text(row, "userType") == Some(SERVICE))
            .filter(|row| text(row, "profileId") == Some(principal.profile_id.to_string().as_str()));
        row.ok_or(PrincipalError::NotFound)
    }

    /// `grants` against the tenant's catalog, collections and fields.
    async fn resolve(&self, tx: &mut TenantTx<'_>, grants: &Grants) -> Result<Resolved, PrincipalError> {
        let mut resolved = Resolved {
            names: grants.names(),
            ..Resolved::default()
        };
        let permissions = self.collection(PERMISSIONS)?;
        resolved.system.insert(API_ACCESS.to_owned());
        for name in &grants.system {
            let entry = store::find_by(&mut Tx::Tenant(tx), permissions, "name", &json!(name)).await?;
            let grantable = entry
                .first()
                .is_some_and(|row| row.get("platformOnly").and_then(Value::as_bool) != Some(true));
            if !grantable {
                return Err(PrincipalError::Permission(name.clone()));
            }
            resolved.system.insert(name.clone());
        }
        for object in &grants.objects {
            let collection = self.collection_id(tx, &object.collection).await?;
            let actions = resolved.objects.entry(collection).or_default();
            actions.extend(object.actions.iter().copied());
        }
        for grant in &grants.fields {
            let collection = self.collection_id(tx, &grant.collection).await?;
            let fields = self.collection(FIELDS)?;
            let rows = store::find_by(&mut Tx::Tenant(tx), fields, "name", &json!(grant.field)).await?;
            let field = rows
                .iter()
                .find(|row| text(row, "collectionId") == Some(collection.to_string().as_str()))
                .ok_or_else(|| PrincipalError::Field {
                    collection: grant.collection.clone(),
                    field: grant.field.clone(),
                })?;
            resolved.fields.insert(id(field)?, grant.visibility.as_str());
        }
        Ok(resolved)
    }

    async fn collection_id(&self, tx: &mut TenantTx<'_>, name: &str) -> Result<Uuid, PrincipalError> {
        let collections = self.collection(COLLECTIONS)?;
        let rows = store::find_by(&mut Tx::Tenant(tx), collections, "name", &json!(name)).await?;
        match rows.first() {
            Some(row) => Ok(id(row)?),
            None => Err(PrincipalError::Collection(name.to_owned())),
        }
    }

    /// The names the profile's stored grants make (`API_ACCESS` left out).
    async fn held_names(&self, tx: &mut TenantTx<'_>, profile: Uuid) -> Result<BTreeSet<String>, PrincipalError> {
        let mut names = BTreeSet::new();
        for row in self.grant_rows(tx, SYSTEM_GRANTS, profile).await? {
            if let Some(name) = text(&row, "permissionName").filter(|name| *name != API_ACCESS) {
                names.insert(format!("system:{name}"));
            }
        }
        let collections = self.collection(COLLECTIONS)?;
        for row in self.grant_rows(tx, OBJECT_GRANTS, profile).await? {
            let held: BTreeSet<RecordAction> = RecordAction::ALL
                .into_iter()
                .filter(|a| row.get(a.flag()).and_then(Value::as_bool) == Some(true))
                .collect();
            let name = match uuid_of(&row, "collectionId") {
                Some(id) => store::find(&mut Tx::Tenant(tx), collections, id, false).await?,
                None => None,
            };
            if let Some(name) = name.as_ref().and_then(|c| text(c, "name"))
                && let Some(object) = object_name(name, &held)
            {
                names.insert(object);
            }
        }
        let fields = self.collection(FIELDS)?;
        for row in self.grant_rows(tx, FIELD_GRANTS, profile).await? {
            let field = match uuid_of(&row, "fieldId") {
                Some(id) => store::find(&mut Tx::Tenant(tx), fields, id, false).await?,
                None => None,
            };
            let Some(field) = field else {
                continue;
            };
            let collection = match uuid_of(&field, "collectionId") {
                Some(id) => store::find(&mut Tx::Tenant(tx), collections, id, false).await?,
                None => None,
            };
            if let (Some(collection), Some(name), Some(visibility)) = (
                collection.as_ref().and_then(|c| text(c, "name")),
                text(&field, "name"),
                text(&row, "visibility"),
            ) {
                names.insert(field_name(collection, name, visibility));
            }
        }
        Ok(names)
    }

    async fn grant_rows(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &str,
        profile: Uuid,
    ) -> Result<Vec<Record>, PrincipalError> {
        let collection = self.collection(collection)?;
        Ok(store::find_by(&mut Tx::Tenant(tx), collection, "profileId", &json!(profile)).await?)
    }

    /// Makes the profile's grant rows exactly `resolved`: each row added, changed or removed
    /// through the pipeline.
    async fn write_grants(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        profile: Uuid,
        resolved: &Resolved,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let request = Self::request(install);
        let mut pending = Vec::new();

        let system = self.collection(SYSTEM_GRANTS)?;
        let mut held = BTreeSet::new();
        for row in self.grant_rows(tx, SYSTEM_GRANTS, profile).await? {
            let name = text(&row, "permissionName").unwrap_or_default().to_owned();
            if resolved.system.contains(&name) {
                held.insert(name);
            } else {
                pending.extend(self.delete(tx, &request, system, &row).await?);
            }
        }
        for name in resolved.system.difference(&held) {
            let body = record(json!({"profileId": profile, "permissionName": name}));
            let written = self
                .pipeline
                .create(&mut Tx::Tenant(tx), &request, system, body)
                .await?;
            pending.extend(written.pending);
        }

        let objects = self.collection(OBJECT_GRANTS)?;
        let mut held = BTreeSet::new();
        for row in self.grant_rows(tx, OBJECT_GRANTS, profile).await? {
            let wanted = uuid_of(&row, "collectionId").and_then(|c| resolved.objects.get(&c).map(|a| (c, a)));
            let Some((collection, actions)) = wanted else {
                pending.extend(self.delete(tx, &request, objects, &row).await?);
                continue;
            };
            held.insert(collection);
            let flags = flags(actions);
            if flags.iter().any(|(flag, value)| row.get(flag) != Some(value)) {
                let written = self
                    .pipeline
                    .update(&mut Tx::Tenant(tx), &request, objects, id(&row)?, flags)
                    .await?;
                pending.extend(written.pending);
            }
        }
        for (collection, actions) in resolved.objects.iter().filter(|(c, _)| !held.contains(*c)) {
            let mut body = flags(actions);
            body.insert("profileId".into(), json!(profile));
            body.insert("collectionId".into(), json!(collection));
            let written = self
                .pipeline
                .create(&mut Tx::Tenant(tx), &request, objects, body)
                .await?;
            pending.extend(written.pending);
        }

        let fields = self.collection(FIELD_GRANTS)?;
        let mut held = BTreeSet::new();
        for row in self.grant_rows(tx, FIELD_GRANTS, profile).await? {
            let wanted = uuid_of(&row, "fieldId").and_then(|f| resolved.fields.get(&f).map(|v| (f, *v)));
            let Some((field, visibility)) = wanted else {
                pending.extend(self.delete(tx, &request, fields, &row).await?);
                continue;
            };
            held.insert(field);
            if text(&row, "visibility") != Some(visibility) {
                let body = record(json!({"visibility": visibility}));
                let written = self
                    .pipeline
                    .update(&mut Tx::Tenant(tx), &request, fields, id(&row)?, body)
                    .await?;
                pending.extend(written.pending);
            }
        }
        for (field, visibility) in resolved.fields.iter().filter(|(f, _)| !held.contains(*f)) {
            let body = record(json!({"profileId": profile, "fieldId": field, "visibility": visibility}));
            let written = self
                .pipeline
                .create(&mut Tx::Tenant(tx), &request, fields, body)
                .await?;
            pending.extend(written.pending);
        }
        Ok(pending)
    }

    async fn delete(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        row: &Record,
    ) -> Result<Vec<PendingReceipt>, PrincipalError> {
        let written = self
            .pipeline
            .delete(&mut Tx::Tenant(tx), request, collection, id(row)?, true)
            .await?;
        Ok(written.pending)
    }

    /// One `module-*` audit entry about the principal (C25), in the write's transaction. The
    /// actor is the module host's (`system`); the install's request correlates it.
    async fn audit(
        &self,
        tx: &mut TenantTx<'_>,
        install: &impl Owner,
        step: &str,
        principal: Principal,
        details: &Map<String, Value>,
    ) -> Result<PendingReceipt, PrincipalError> {
        let event = format!("{}.{step}", install.family());
        let queue = self
            .pipeline
            .emitter()
            .audit()
            .ok_or_else(|| WriteError::Internal("the module host needs the audit queue".into()))?;
        let actor = core_metadata::Actor::Platform(install.writer());
        let built = audit::builder(&event, &actor, install.correlation_id(), None)
            .user(Some(principal.user_id))
            .target(Some(Target::new("user", principal.user_id.to_string(), None)))
            .details(details)
            .build()
            .map_err(audit::refused)?;
        Ok(audit::record(queue, &mut Tx::Tenant(tx), built).await?)
    }
}

fn flags(actions: &BTreeSet<RecordAction>) -> Record {
    RecordAction::ALL
        .into_iter()
        .map(|a| (a.flag().to_owned(), Value::Bool(actions.contains(&a))))
        .collect()
}

fn retired(row: &Record) -> bool {
    row.get("retiredAt").is_some_and(|v| !v.is_null())
}

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn text<'r>(row: &'r Record, name: &str) -> Option<&'r str> {
    row.get(name).and_then(Value::as_str)
}

fn uuid_of(row: &Record, name: &str) -> Option<Uuid> {
    text(row, name).and_then(|s| Uuid::parse_str(s).ok())
}

fn id(row: &Record) -> Result<Uuid, WriteError> {
    uuid_of(row, "id").ok_or_else(|| WriteError::Internal("a stored row without an id".into()))
}

#[cfg(test)]
mod tests;
