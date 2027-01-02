//! The access model (spec p2/04 → Access model): the one rule the platform decides collection and
//! field access by. `/api/me/permissions` reports it ([`report`]), and the compiler (slice p2/14)
//! builds the Cedar entities from the same [`decides`], so the two cannot differ.
//!
//! [`allowed`]`(caller, C, a)`, for a record action `a`, in order:
//!
//! 1. `C` read-only and `a` not `read`: no. `C` written by modules alone (kn-dev specs p4/12 C32,
//!    p4/13 C2), `a` not `read` and the caller's profile not one of its writers: no.
//! 2. The profile's object grant on `C` sets `a`: yes.
//! 3. `C` a system collection: its `readPermission` (`read`) or `writePermission` (the writes);
//!    absent: yes; present: yes when the caller holds one of its names. One that modules write
//!    needs the object grant.
//! 4. `C` a data collection: yes when the caller holds a permission whose catalog entry's
//!    `dataActions` lists `a`.
//! 5. Otherwise no.
//!
//! `visibility(caller, F)`: the profile's field grant on `F`, else `VISIBLE`; no permission
//! overrides it. No permission name appears here: what a permission grants is data (C7).

use std::collections::{BTreeMap, BTreeSet};

use core_identity_data::me::{MANAGE_TENANTS, Principal};
use core_model::{SystemCollectionRegistry, WritableBy};
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::loader;

/// A record action: today's vocabulary (spec p1/08 → the permission hook's `403` detail).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    /// List and get.
    Read,
    /// Create.
    Create,
    /// Update.
    Edit,
    /// Delete.
    Delete,
}

impl Action {
    /// The four actions, in `/api/me`'s order.
    pub const ALL: [Action; 4] = [Action::Create, Action::Read, Action::Edit, Action::Delete];

    /// The action's word, as a catalog entry's `dataActions` lists it.
    pub fn word(self) -> &'static str {
        match self {
            Action::Read => "read",
            Action::Create => "create",
            Action::Edit => "edit",
            Action::Delete => "delete",
        }
    }

    /// The action a `dataActions` word names.
    pub fn from_word(word: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.word() == word)
    }

    /// The `/api/me` flag of the action.
    pub fn flag(self) -> &'static str {
        match self {
            Action::Read => "canRead",
            Action::Create => "canCreate",
            Action::Edit => "canEdit",
            Action::Delete => "canDelete",
        }
    }
}

/// The four record actions a caller has on one collection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Crud {
    /// `canCreate`.
    pub create: bool,
    /// `canRead`.
    pub read: bool,
    /// `canEdit`.
    pub edit: bool,
    /// `canDelete`.
    pub delete: bool,
}

impl Crud {
    /// Whether `action` is set.
    pub fn allows(self, action: Action) -> bool {
        match action {
            Action::Read => self.read,
            Action::Create => self.create,
            Action::Edit => self.edit,
            Action::Delete => self.delete,
        }
    }

    pub(crate) fn set(&mut self, action: Action) {
        match action {
            Action::Read => self.read = true,
            Action::Create => self.create = true,
            Action::Edit => self.edit = true,
            Action::Delete => self.delete = true,
        }
    }

    /// The `/api/me` object: the four flags.
    pub fn to_json(self) -> Value {
        json!({
            "canCreate": self.create,
            "canRead": self.read,
            "canEdit": self.edit,
            "canDelete": self.delete,
        })
    }
}

/// One catalog entry as the model reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    /// The permission.
    pub name: String,
    /// Held only through the platform-admin grant.
    pub platform_only: bool,
    /// What holding it grants on every data collection.
    pub data_actions: BTreeSet<Action>,
    /// Qualified fields its route serves as stored copies (spec p2/24 → Copies).
    pub copies: Vec<String>,
}

/// One served collection as the model reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionAccess {
    /// The collection's name.
    pub name: String,
    /// `systemCollection`.
    pub system: bool,
    /// `readOnly`.
    pub read_only: bool,
    /// `readPermission`.
    pub read_permission: Option<Vec<String>>,
    /// `writePermission`.
    pub write_permission: Option<Vec<String>>,
    /// `sharing.createPermission` (kn-dev spec p11/02 R8): it opens the collection's writes too, for
    /// the rows a person owns; [`crate::sharing::judge`] decides which row.
    pub create_permission: Option<String>,
    /// `writableBy` (kn-dev specs p4/12 C32, p4/13 C2): the profiles that may create, edit or
    /// delete its records, the service profiles of the owning module's installs (`module`) or of
    /// every install (`modules`). Every other profile's grant is clamped to read, whatever it
    /// holds. `None`: the grants decide.
    pub writers: Option<BTreeSet<Uuid>>,
}

impl CollectionAccess {
    /// Whether the collection lets `profile` hold `action` at all: a read always, a write unless
    /// other profiles alone write it.
    pub fn may_write(&self, profile: Option<&Uuid>, action: Action) -> bool {
        action == Action::Read
            || self
                .writers
                .as_ref()
                .is_none_or(|writers| profile.is_some_and(|profile| writers.contains(profile)))
    }
}

/// A field's visibility for a profile (spec p2/04 R10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    /// Read and write.
    Visible,
    /// Read only.
    ReadOnly,
    /// Neither.
    Hidden,
}

impl Visibility {
    /// The stored value.
    pub fn parse(value: &str) -> Option<Visibility> {
        match value {
            "VISIBLE" => Some(Visibility::Visible),
            "READ_ONLY" => Some(Visibility::ReadOnly),
            "HIDDEN" => Some(Visibility::Hidden),
            _ => None,
        }
    }

    /// Whether this restricts more than `other`.
    pub fn tighter_than(self, other: Visibility) -> bool {
        let rank = |visibility| match visibility {
            Visibility::Visible => 0,
            Visibility::ReadOnly => 1,
            Visibility::Hidden => 2,
        };
        rank(self) > rank(other)
    }

    /// The stored and reported value.
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Visible => "VISIBLE",
            Visibility::ReadOnly => "READ_ONLY",
            Visibility::Hidden => "HIDDEN",
        }
    }
}

/// What the model decides for one caller: the held permissions and the profile's grants.
#[derive(Clone, Debug, Default)]
pub struct Grants {
    /// The caller's profile, which a collection's [`CollectionAccess::writers`] names.
    pub profile: Option<Uuid>,
    /// The held permissions: the profile's system grants, plus `MANAGE_TENANTS` with an effective
    /// platform-admin grant.
    pub held: BTreeSet<String>,
    /// The profile's object grants, by collection name.
    pub objects: BTreeMap<String, Crud>,
    /// The profile's field grants, by collection name, then field name.
    pub fields: BTreeMap<String, BTreeMap<String, Visibility>>,
    /// A delegated caller's read-only system permissions (kn-dev spec p8/06 R3, R4): they pass a
    /// system collection's `readPermission` only, never a write permission or a data action.
    pub read_only: BTreeSet<String>,
}

/// What one profile holds, as [`decides`] reads it.
pub(crate) struct Holder<'a> {
    /// Its object grant on the collection.
    pub object: Option<Crud>,
    /// Its actions on every data collection (kn-dev spec p5/14 C5), the ones created later included.
    pub user_collections: Crud,
    /// Whether it holds the permission.
    pub holds: &'a dyn Fn(&str) -> bool,
    /// Whether it holds the permission for reads only (kn-dev spec p8/06 R4).
    pub reads: &'a dyn Fn(&str) -> bool,
}

/// Whether the grants of `holder` give `action` on `collection`, the writers aside
/// ([`CollectionAccess::may_write`]). The compiler and [`allowed`] both decide by it.
pub(crate) fn decides(
    catalog: &[CatalogEntry],
    collection: &CollectionAccess,
    holder: &Holder<'_>,
    action: Action,
) -> bool {
    // 1.
    if collection.read_only && action != Action::Read {
        return false;
    }
    // 2.
    if holder.object.is_some_and(|crud| crud.allows(action)) {
        return true;
    }
    if !collection.system {
        // 4.
        return holder.user_collections.allows(action)
            || catalog
                .iter()
                .any(|entry| (holder.holds)(&entry.name) && entry.data_actions.contains(&action));
    }
    // 3.
    if action == Action::Read {
        return collection
            .read_permission
            .as_ref()
            .is_none_or(|names| names.iter().any(|name| (holder.holds)(name) || (holder.reads)(name)));
    }
    // Kn-dev spec p4/13 C2: no permission list opens a write the consent did not give.
    if collection.writers.is_some() {
        return false;
    }
    // Kn-dev spec p11/02 R8: the rows a person owns; `sharing::judge` decides which row.
    collection.create_permission.as_deref().is_some_and(holder.holds)
        || collection
            .write_permission
            .as_ref()
            .is_none_or(|names| names.iter().any(|name| (holder.holds)(name)))
}

/// `allowed(caller, collection, action)`.
pub fn allowed(grants: &Grants, catalog: &[CatalogEntry], collection: &CollectionAccess, action: Action) -> bool {
    let holder = Holder {
        object: grants.objects.get(&collection.name).copied(),
        user_collections: Crud::default(),
        holds: &|name| grants.held.contains(name),
        reads: &|name| grants.read_only.contains(name),
    };
    collection.may_write(grants.profile.as_ref(), action) && decides(catalog, collection, &holder, action)
}

/// The caller's four actions on `collection`.
pub fn crud(grants: &Grants, catalog: &[CatalogEntry], collection: &CollectionAccess) -> Crud {
    let mut crud = Crud::default();
    for action in Action::ALL {
        if allowed(grants, catalog, collection, action) {
            crud.set(action);
        }
    }
    crud
}

/// `visibility(caller, field)`.
pub fn visibility(grants: &Grants, collection: &str, field: &str) -> Visibility {
    grants
        .fields
        .get(collection)
        .and_then(|fields| fields.get(field))
        .copied()
        .unwrap_or(Visibility::Visible)
}

/// `objectPermissions` and `fieldPermissions` of `/api/me/permissions` (spec p2/04 C3): every
/// served collection with its four actions; for each readable collection, its fields whose
/// visibility is not `VISIBLE` (`served_fields(collection)` says which fields are served).
pub fn report(
    grants: &Grants,
    catalog: &[CatalogEntry],
    collections: &[CollectionAccess],
    served_field: &dyn Fn(&str, &str) -> bool,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut objects = Map::new();
    let mut fields = Map::new();
    for collection in collections {
        let crud = crud(grants, catalog, collection);
        objects.insert(collection.name.clone(), crud.to_json());
        if !crud.read {
            continue;
        }
        let restricted: Map<String, Value> = grants
            .fields
            .get(&collection.name)
            .into_iter()
            .flatten()
            .filter(|(field, visibility)| **visibility != Visibility::Visible && served_field(&collection.name, field))
            .map(|(field, visibility)| (field.clone(), Value::String(visibility.as_str().to_owned())))
            .collect();
        if !restricted.is_empty() {
            fields.insert(collection.name.clone(), Value::Object(restricted));
        }
    }
    (objects, fields)
}

/// The tenant's catalog.
const CATALOG: &str = "SELECT name, platform_only, data_actions FROM permission WHERE tenant_id = $1 ORDER BY name";

/// The tenant's data collections that are served.
const DATA_COLLECTIONS: &str = "SELECT id, name FROM collection \
     WHERE tenant_id = $1 AND system_collection IS NOT TRUE AND coalesce(active, true) ORDER BY name";

/// A profile's object grants, by collection name.
const OBJECT_GRANTS: &str = "SELECT c.name, g.can_create, g.can_read, g.can_edit, g.can_delete \
     FROM profile_object_permission g JOIN collection c ON c.tenant_id = g.tenant_id AND c.id = g.collection_id \
     WHERE g.tenant_id = $1 AND g.profile_id = $2";

/// A profile's field grants on active fields, by collection and field name.
const FIELD_GRANTS: &str = "SELECT c.name, f.name, g.visibility \
     FROM profile_field_permission g \
     JOIN field f ON f.tenant_id = g.tenant_id AND f.id = g.field_id \
     JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE g.tenant_id = $1 AND g.profile_id = $2 AND coalesce(f.active, true)";

/// What the model reads for one caller, in the caller's `TenantTx` (spec p2/04 →
/// `/api/me/permissions`: computed per request, no cache).
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// The tenant's catalog.
    pub catalog: Vec<CatalogEntry>,
    /// Every served collection: the system ones of the registry, then the tenant's data ones.
    pub collections: Vec<CollectionAccess>,
    /// The caller's held permissions and profile grants.
    pub grants: Grants,
}

/// Reads the model's inputs for `principal` in `tx`; the system collections are `registry`'s.
pub async fn load(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    principal: &Principal,
) -> Result<Inputs, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(String, bool, Value)> = sqlx::query_as(CATALOG).bind(tenant).fetch_all(tx.conn()).await?;
    let catalog = rows
        .into_iter()
        .map(|(name, platform_only, actions)| CatalogEntry {
            name,
            platform_only,
            copies: Vec::new(),
            data_actions: actions
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(Action::from_word)
                .collect(),
        })
        .collect();
    let module_profiles: Vec<(String, Uuid)> = sqlx::query_as(loader::MODULE_PROFILES)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    let module_written: Vec<(Uuid, Option<String>)> = sqlx::query_as(loader::MODULE_WRITTEN)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    let mut writers: BTreeMap<Uuid, BTreeSet<Uuid>> = module_written
        .into_iter()
        .map(|(id, package)| (id, loader::module_writers(package.as_deref(), &module_profiles)))
        .collect();
    let mut collections: Vec<CollectionAccess> = registry
        .collections()
        .iter()
        .map(|c| CollectionAccess {
            name: c.name().to_owned(),
            system: true,
            read_only: c.spec.read_only,
            read_permission: c.spec.read_permission.clone(),
            write_permission: c.spec.write_permission.clone(),
            create_permission: c.spec.sharing.as_ref().map(|s| s.create_permission.clone()),
            writers: (c.spec.writable_by == Some(WritableBy::Modules))
                .then(|| loader::all_module_writers(&module_profiles)),
        })
        .collect();
    let data: Vec<(Uuid, String)> = sqlx::query_as(DATA_COLLECTIONS)
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    collections.extend(data.into_iter().map(|(id, name)| CollectionAccess {
        name,
        system: false,
        read_only: false,
        read_permission: None,
        write_permission: None,
        create_permission: None,
        writers: writers.remove(&id),
    }));
    let mut grants = Grants {
        profile: principal.profile_id,
        held: principal.granted().map(str::to_owned).collect(),
        read_only: principal.read_only_system.clone(),
        ..Grants::default()
    };
    if principal.platform_admin {
        grants.held.insert(MANAGE_TENANTS.to_owned());
    }
    if let Some(profile) = principal.profile_id {
        (grants.objects, grants.fields) = profile_grants(tx, tenant, profile).await?;
        // Kn-dev spec p5/01 C11: a delegated request's object grants are both sides', and each
        // field's visibility is the stricter of the two.
        if let Some(delegation) = principal.delegation {
            let (mut objects, fields) = profile_grants(tx, tenant, delegation.profile_id).await?;
            // Kn-dev spec p5/14 C5: the delegation side's actions on every user collection.
            let user = user_collections(tx, tenant, delegation.profile_id).await?;
            for collection in collections.iter().filter(|c| !c.system) {
                let crud = objects.entry(collection.name.clone()).or_default();
                for action in Action::ALL {
                    if user.allows(action) {
                        crud.set(action);
                    }
                }
            }
            grants.objects = meet_objects(&grants.objects, &objects);
            grants.fields = meet_fields(&grants.fields, &fields);
        }
    } else if principal.delegation.is_some() {
        grants.objects.clear();
    }
    Ok(Inputs {
        catalog,
        collections,
        grants,
    })
}

type FieldGrants = BTreeMap<String, BTreeMap<String, Visibility>>;

async fn profile_grants(
    tx: &mut TenantTx<'_>,
    tenant: Uuid,
    profile: Uuid,
) -> Result<(BTreeMap<String, Crud>, FieldGrants), sqlx::Error> {
    let objects = object_grants(tx, tenant, profile).await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(FIELD_GRANTS)
        .bind(tenant)
        .bind(profile)
        .fetch_all(tx.conn())
        .await?;
    let mut fields = FieldGrants::new();
    for (collection, field, visibility) in rows {
        if let Some(visibility) = Visibility::parse(&visibility) {
            fields.entry(collection).or_default().insert(field, visibility);
        }
    }
    Ok((objects, fields))
}

/// A delegation profile's `delegatedUserCollections` (kn-dev spec p5/14 C5); none on any other
/// profile, and an unknown word grants nothing.
async fn user_collections(tx: &mut TenantTx<'_>, tenant: Uuid, profile: Uuid) -> Result<Crud, sqlx::Error> {
    let stored: Option<Value> = sqlx::query_scalar(
        "SELECT delegated_user_collections FROM profile WHERE tenant_id = $1 AND id = $2 AND delegation",
    )
    .bind(tenant)
    .bind(profile)
    .fetch_optional(tx.conn())
    .await?
    .flatten();
    let mut crud = Crud::default();
    for action in stored
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(Action::from_word)
    {
        crud.set(action);
    }
    Ok(crud)
}

/// Each collection's actions both sides grant (kn-dev spec p5/01 C11).
fn meet_objects(caller: &BTreeMap<String, Crud>, delegated: &BTreeMap<String, Crud>) -> BTreeMap<String, Crud> {
    caller
        .iter()
        .filter_map(|(name, own)| {
            let other = delegated.get(name)?;
            Some((
                name.clone(),
                Crud {
                    create: own.create && other.create,
                    read: own.read && other.read,
                    edit: own.edit && other.edit,
                    delete: own.delete && other.delete,
                },
            ))
        })
        .collect()
}

/// Each field's stricter visibility of both sides (kn-dev spec p5/01 C11).
fn meet_fields(caller: &FieldGrants, delegated: &FieldGrants) -> FieldGrants {
    let mut met = caller.clone();
    for (collection, fields) in delegated {
        let entry = met.entry(collection.clone()).or_default();
        for (field, visibility) in fields {
            let current = entry.get(field).copied().unwrap_or(Visibility::Visible);
            if visibility.tighter_than(current) {
                entry.insert(field.clone(), *visibility);
            }
        }
    }
    met
}

async fn object_grants(
    tx: &mut TenantTx<'_>,
    tenant: Uuid,
    profile: Uuid,
) -> Result<BTreeMap<String, Crud>, sqlx::Error> {
    let rows: Vec<(String, bool, bool, bool, bool)> = sqlx::query_as(OBJECT_GRANTS)
        .bind(tenant)
        .bind(profile)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows
        .into_iter()
        .map(|(name, create, read, edit, delete)| {
            (
                name,
                Crud {
                    create,
                    read,
                    edit,
                    delete,
                },
            )
        })
        .collect())
}

/// `/api/me/permissions`' three maps for `principal` (spec p2/04 → `/api/me/permissions`; spec
/// p1/06 R24 for a caller without a profile). A system collection's server-only field is never
/// reported.
pub fn permissions(principal: &Principal, inputs: &Inputs, registry: &SystemCollectionRegistry) -> Value {
    let grantable: Vec<&str> = inputs
        .catalog
        .iter()
        .filter(|e| !e.platform_only)
        .map(|e| e.name.as_str())
        .collect();
    let served = |collection: &str, field: &str| {
        registry
            .get(collection)
            .is_none_or(|c| c.field(field).is_some_and(|f| !f.spec.server_only))
    };
    let (objects, fields) = report(&inputs.grants, &inputs.catalog, &inputs.collections, &served);
    core_identity_data::me::permissions(principal, &grantable, objects, fields)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn entry(name: &str, platform_only: bool, actions: &[Action]) -> CatalogEntry {
        CatalogEntry {
            name: name.into(),
            platform_only,
            data_actions: actions.iter().copied().collect(),
            copies: Vec::new(),
        }
    }

    fn catalog() -> Vec<CatalogEntry> {
        vec![
            entry("API_ACCESS", false, &[]),
            entry("VIEW_ALL_DATA", false, &[Action::Read]),
            entry(
                "MODIFY_ALL_DATA",
                false,
                &[Action::Create, Action::Edit, Action::Delete],
            ),
            entry("MANAGE_USERS", false, &[]),
            entry("MANAGE_TENANTS", true, &[]),
        ]
    }

    fn system(name: &str, read: Option<&[&str]>, write: Option<&[&str]>) -> CollectionAccess {
        let list = |l: Option<&[&str]>| l.map(|l| l.iter().map(|s| (*s).to_owned()).collect());
        CollectionAccess {
            name: name.into(),
            system: true,
            read_only: false,
            read_permission: list(read),
            write_permission: list(write),
            create_permission: None,
            writers: None,
        }
    }

    fn data(name: &str) -> CollectionAccess {
        CollectionAccess {
            name: name.into(),
            system: false,
            read_only: false,
            read_permission: None,
            write_permission: None,
            create_permission: None,
            writers: None,
        }
    }

    fn holding(names: &[&str]) -> Grants {
        Grants {
            held: names.iter().map(|s| (*s).to_owned()).collect(),
            ..Grants::default()
        }
    }

    const ALL: Crud = Crud {
        create: true,
        read: true,
        edit: true,
        delete: true,
    };
    const READ: Crud = Crud {
        create: false,
        read: true,
        edit: false,
        delete: false,
    };

    /// Step 1: a read-only collection is never written, not with a grant of every action and
    /// not with every permission.
    #[test]
    fn step1_read_only_is_never_written() {
        let mut catalog_collection = system("permissions", None, None);
        catalog_collection.read_only = true;
        let mut grants = holding(&["MODIFY_ALL_DATA", "MANAGE_USERS", "MANAGE_TENANTS"]);
        grants.objects.insert("permissions".into(), ALL);
        assert_eq!(crud(&grants, &catalog(), &catalog_collection), READ);
        let mut data_ro = data("archive");
        data_ro.read_only = true;
        assert_eq!(crud(&grants, &catalog(), &data_ro), Crud::default());
    }

    /// Step 1: a collection that modules write is read by whoever may read it and written by the
    /// writers' profiles alone, whatever else a caller holds. A system one's writer needs the object
    /// grant its consent gave; no permission list stands in for it.
    #[test]
    fn step1_what_modules_write_is_theirs_alone() {
        let (module, person) = (Uuid::now_v7(), Uuid::now_v7());
        let mut mirror = data("mirror");
        mirror.writers = Some([module].into());
        let mut entitlements = system("user-entitlements", None, None);
        entitlements.writers = Some([module].into());
        for collection in [&mirror, &entitlements] {
            let mut grants = holding(&["VIEW_ALL_DATA", "MODIFY_ALL_DATA", "MANAGE_TENANTS"]);
            grants.objects.insert(collection.name.clone(), ALL);
            assert_eq!(crud(&grants, &catalog(), collection), READ, "no profile");
            grants.profile = Some(person);
            assert_eq!(crud(&grants, &catalog(), collection), READ, "a person's");
            grants.profile = Some(module);
            assert_eq!(crud(&grants, &catalog(), collection), ALL, "the writer's");
            grants.objects.clear();
            let without = crud(&grants, &catalog(), collection);
            assert_eq!(without.create, !collection.system, "{}", collection.name);
        }
    }

    /// Step 2: an object grant admits what the permission lists and the data actions do not.
    #[test]
    fn step2_an_object_grant_adds_to_the_lists() {
        let users = system(
            "users",
            Some(&["VIEW_ALL_DATA", "MANAGE_USERS"]),
            Some(&["MANAGE_USERS"]),
        );
        let mut grants = holding(&["API_ACCESS"]);
        assert_eq!(crud(&grants, &catalog(), &users), Crud::default());
        grants.objects.insert(
            "users".into(),
            Crud {
                read: true,
                ..Crud::default()
            },
        );
        assert_eq!(crud(&grants, &catalog(), &users), READ);
        let accounts = data("accounts");
        grants.objects.insert(
            "accounts".into(),
            Crud {
                create: true,
                read: true,
                ..Crud::default()
            },
        );
        assert_eq!(
            crud(&grants, &catalog(), &accounts),
            Crud {
                create: true,
                read: true,
                ..Crud::default()
            }
        );
    }

    /// Step 3: a system collection follows its lists; an absent list admits everyone; the data
    /// actions never reach a system collection.
    #[test]
    fn step3_system_collections_follow_their_lists() {
        let profiles = system("profiles", None, Some(&["MANAGE_USERS", "MODIFY_ALL_DATA"]));
        assert_eq!(crud(&holding(&["API_ACCESS"]), &catalog(), &profiles), READ);
        assert_eq!(crud(&holding(&["MANAGE_USERS"]), &catalog(), &profiles), ALL);
        let users = system("users", Some(&["MANAGE_USERS"]), Some(&["MANAGE_USERS"]));
        assert_eq!(crud(&holding(&["VIEW_ALL_DATA"]), &catalog(), &users), Crud::default());
    }

    /// Step 4 (C7): the catalog's `dataActions`, never a permission name in code: an entry with
    /// other actions grants them.
    #[test]
    fn step4_data_collections_follow_the_catalog() {
        let accounts = data("accounts");
        assert_eq!(crud(&holding(&["VIEW_ALL_DATA"]), &catalog(), &accounts), READ);
        assert_eq!(
            crud(&holding(&["MODIFY_ALL_DATA"]), &catalog(), &accounts),
            Crud { read: false, ..ALL }
        );
        assert_eq!(
            crud(&holding(&["VIEW_ALL_DATA", "MODIFY_ALL_DATA"]), &catalog(), &accounts),
            ALL
        );
        let mut custom = catalog();
        custom.push(entry("READ_EVERYTHING", false, &[Action::Read, Action::Delete]));
        assert_eq!(
            crud(&holding(&["READ_EVERYTHING"]), &custom, &accounts),
            Crud {
                read: true,
                delete: true,
                ..Crud::default()
            }
        );
        // A held name that is not in the catalog grants nothing.
        assert_eq!(
            crud(&holding(&["READ_EVERYTHING"]), &catalog(), &accounts),
            Crud::default()
        );
    }

    /// Step 5 (R9): a new data collection is closed to a profile with neither a grant nor a data
    /// permission.
    #[test]
    fn step5_otherwise_closed() {
        assert_eq!(
            crud(&holding(&["API_ACCESS", "MANAGE_USERS"]), &catalog(), &data("fresh")),
            Crud::default()
        );
    }

    /// Visibility: the field grant, else `VISIBLE`; the report lists only restricted served
    /// fields of readable collections.
    #[test]
    fn report_lists_restricted_fields_of_readable_collections() {
        let mut grants = holding(&["API_ACCESS"]);
        grants.objects.insert("open".into(), READ);
        let mut open = BTreeMap::new();
        open.insert("hidden".to_owned(), Visibility::Hidden);
        open.insert("fixed".to_owned(), Visibility::ReadOnly);
        open.insert("plain".to_owned(), Visibility::Visible);
        open.insert("gone".to_owned(), Visibility::Hidden);
        grants.fields.insert("open".into(), open);
        let mut closed = BTreeMap::new();
        closed.insert("hidden".to_owned(), Visibility::Hidden);
        grants.fields.insert("closed".into(), closed);
        assert_eq!(visibility(&grants, "open", "hidden"), Visibility::Hidden);
        assert_eq!(visibility(&grants, "open", "other"), Visibility::Visible);
        let (objects, fields) = report(&grants, &catalog(), &[data("open"), data("closed")], &|_, field| {
            field != "gone"
        });
        assert_eq!(objects["open"], READ.to_json());
        assert_eq!(objects["closed"], Crud::default().to_json());
        assert_eq!(
            Value::Object(fields),
            json!({"open": {"hidden": "HIDDEN", "fixed": "READ_ONLY"}})
        );
    }
}
