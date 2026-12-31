//! Pure tenant record Cedar compiler (p2/14). No SQL, transport or request-side cache fill.
//!
//! Every identifier/value enters Cedar through typed JSON constructors. Metadata names map
//! injectively to resource type names; no record fields are exposed. `access::allowed` is
//! solely the unit-test oracle, never a runtime decision path in this compiler.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr as _;

use cedar_policy::{
    Authorizer, Context, Decision as CedarDecision, Entities, Entity, EntityId, EntityTypeName, EntityUid, Policy,
    PolicyId, PolicySet, Request, RestrictedExpression, Schema, ValidationMode, Validator,
};
use core_identity_data::me::{MANAGE_TENANTS, Principal};
pub use core_metadata::CreateScope;
use core_model::OwnerScope;
use kn_db::TenantId;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::access::{Action, CatalogEntry, CollectionAccess, Crud, Visibility};
use crate::snapshot::{Generation, InputHash, MetadataVersion};

/// A profile's compiler inputs; user membership and platform-admin status are separate
/// authenticated principal facts and never compiled into the profile grants.
#[derive(Clone, Debug, Default)]
pub struct ProfileInput {
    /// Current non-platform system permission names.
    pub permissions: BTreeSet<String>,
    /// Collection identity to its four independent object flags.
    pub objects: BTreeMap<Uuid, Crud>,
    /// Field identity to its grant, on active fields.
    pub field_grants: BTreeMap<Uuid, Visibility>,
    /// Hidden field identities, written by `field_access::compile` (spec p2/24).
    pub hidden_fields: BTreeSet<Uuid>,
    /// Read-only field identities, closure-derived ones included, written by the same.
    pub read_only_fields: BTreeSet<Uuid>,
    /// Kn-dev spec p5/14 C5: a delegation profile's record actions on every user collection
    /// (`delegatedUserCollections`), now and later; never a system collection. No field grant
    /// comes with it, so each field is `VISIBLE` on this side. Empty on every other profile.
    pub user_collections: Crud,
    /// Kn-dev spec p5/16 C6: on a delegation profile with `delegatedDirectActions`, the catalog's
    /// delegation-grantable permission names, which pass the delegation side of a direct
    /// module action's permission check ([`crate::delegated::may_call_direct`]) and nothing
    /// else. Never part of `permissions`, so no route, setting or data-action check sees it.
    /// Empty on every other profile.
    pub direct_actions: BTreeSet<String>,
    /// Kn-dev spec p8/06 R3, R4: on a delegation profile, its `readOnlySystem` names still flagged
    /// `delegationReadable` and not `platformOnly`. They pass the delegation side of a read
    /// permission only ([`crate::delegated::holds_for_read`]); never part of `permissions`, so no
    /// write check, route, setting or data-action check sees them. Empty on every other profile.
    pub read_only: BTreeSet<String>,
}

/// One `field` row, as the field compile reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldRow {
    /// The field's identity, what a grant names.
    pub id: Uuid,
    /// Its collection's identity.
    pub collection: Uuid,
    /// Its name.
    pub name: String,
    /// Whether it is active.
    pub active: bool,
}

/// The owner scope of a collection (spec p2/25 R1): what the `owner:` policies are generated
/// from, and what a lowered [`Decision::Conditions`] is built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerRule {
    /// The field holding the owner: `createdBy`, or a `LOOKUP` to `users`.
    pub field: String,
    /// Who is scoped.
    pub scope: OwnerScope,
    /// Whether reads are scoped too (`ownerScopeReads`).
    pub reads: bool,
    /// Whether a row with no owner is readable by every reader of the collection (kn-dev spec
    /// p4/13 C1: the one named exception to spec p2/25 R7, core's package only).
    pub ownerless_readable: bool,
    /// The profiles the scope does not narrow: the install principals of the module whose package
    /// created the collection (kn-dev spec p6/02 C7b). Its consented object grants still decide
    /// each action; the owner scope stays on every other caller, a delegated side included.
    pub custodians: BTreeSet<Uuid>,
}

/// One authorization-relevant resolved collection identity and metadata.
#[derive(Clone, Debug)]
pub struct CollectionInput {
    /// Immutable collection identity.
    pub id: Uuid,
    /// Authorization metadata, read with the grants in one repeatable tenant snapshot.
    pub access: CollectionAccess,
    /// The owner scope; `None` when the collection is not owner-scoped.
    pub owner: Option<OwnerRule>,
    /// `kind: config`: a portal caller never writes one (spec p2/25 C20).
    pub config: bool,
    /// A stored owner configuration that cannot hold (spec p2/25 C17): every action is forbidden
    /// on this collection alone, and the rest of the tenant keeps working.
    pub closed: bool,
    /// `writableBy: module` (kn-dev spec p4/12 C32): the profiles that may create, edit or delete
    /// its records, the service profiles of the owning module's installs. Every other profile's
    /// grant is clamped to read, whatever it holds. `None`: the grants decide.
    pub writers: Option<BTreeSet<Uuid>>,
}

/// Whether `collection` lets `profile` hold `action` at all: a read always, a write unless the
/// collection is its module's alone (kn-dev spec p4/12 C32).
pub(crate) fn may_write(collection: &CollectionInput, profile: &Uuid, action: Action) -> bool {
    action == Action::Read
        || collection
            .writers
            .as_ref()
            .is_none_or(|writers| writers.contains(profile))
}

/// Complete pure compiler input. The loader must read all of these plus the revision in one
/// `Db::begin_tenant_read` transaction, then align the served registry before publication.
#[derive(Clone, Debug)]
pub struct Input {
    /// Bound tenant; no foreign tenant rows are accepted by the loader.
    pub tenant: TenantId,
    /// Durable committed revision, not a pod counter.
    pub generation: Generation,
    /// Current profiles keyed by identity.
    pub profiles: BTreeMap<Uuid, ProfileInput>,
    /// Permission catalog, ordered deterministically during compilation.
    pub catalog: Vec<CatalogEntry>,
    /// Served collections; names and ids must both be unique.
    pub collections: Vec<CollectionInput>,
    /// Canonical authorization-relevant field metadata from the same transaction. This
    /// binds registry publication without exposing unused field/record values to Cedar.
    pub fields: BTreeMap<Uuid, Value>,
    /// The `field` rows of the same transaction, what a field grant resolves through.
    pub field_rows: Vec<FieldRow>,
    /// The tenant's built-in `Guest` profile (spec p2/25), a key of `profiles`.
    pub guest_profile: Option<Uuid>,
    /// The derived routes of the tenant's `active` module installs, sorted by route id (kn-dev
    /// spec p4/06 C7, C8): the edge document's `moduleRoutes`. No grant depends on them.
    pub module_routes: Vec<Value>,
}

/// Who a record decision is for (spec p2/25 → Caller and principal).
#[derive(Clone, Copy, Debug)]
pub enum Subject<'a> {
    /// A signed-in user.
    User(&'a Principal),
    /// An anonymous visitor of a tenant, with the bundle's Guest profile.
    Guest,
}

/// The row condition of a narrowed action: the owner field equals the caller. A null owner matches
/// no caller (spec p2/25 R7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerCondition {
    /// The owner field's name.
    pub field: String,
    /// The caller.
    pub owner: Uuid,
    /// A row with no owner matches too (a read of a collection whose rule says so).
    pub ownerless: bool,
}

/// One record action's decision (spec p2/25 → One decision for all four actions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// No row.
    Deny,
    /// Every row; a `create` says whether it must be owned.
    All(CreateScope),
    /// Only the rows matching the condition.
    Conditions(OwnerCondition),
}

impl Decision {
    /// Whether the caller may do this on at least some rows.
    pub fn allows(&self) -> bool {
        !matches!(self, Self::Deny)
    }

    /// The condition of a narrowed action.
    pub fn condition(&self) -> Option<&OwnerCondition> {
        match self {
            Self::Conditions(condition) => Some(condition),
            Self::Deny | Self::All(_) => None,
        }
    }
}

/// A compiler, entity/request construction or Cedar diagnostic failure. Callers deny and log
/// bounded internal `authz.error`; they never return this detail in a public response.
#[derive(Clone, Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// An immutable, strictly validated complete tenant policy snapshot.
#[derive(Debug)]
pub struct Compiled {
    tenant: TenantId,
    metadata: MetadataVersion,
    schema: Schema,
    policies: PolicySet,
    entities: Entities,
    profiles: BTreeSet<Uuid>,
    resources: BTreeMap<Uuid, String>,
    /// The owner rule of each owner-scoped collection.
    owners: BTreeMap<Uuid, OwnerRule>,
    /// The `config` collections, which a request's resource entity must repeat.
    config: BTreeSet<Uuid>,
    /// The profiles holding a catalog permission with `create` in `dataActions` (spec p2/25 R2).
    create_exempt: BTreeSet<Uuid>,
    /// Those with `edit` and with `delete`: what an `ADMIN_ONLY` record lock defers to (kn-dev spec
    /// p3/11 C11, D2).
    edit_exempt: BTreeSet<Uuid>,
    delete_exempt: BTreeSet<Uuid>,
    /// The system permission names each profile holds (kn-dev spec p2/47 C3).
    held: BTreeMap<Uuid, BTreeSet<String>>,
    /// The tenant's Guest profile.
    guest: Option<Uuid>,
    guest_grants: bool,
}

/// What a request's resource entity says of its row's owner.
#[derive(Clone, Copy, Debug)]
enum RowOwner {
    /// The collection as a whole: `owner` is unknown, so an owner forbid stays a residual.
    Unknown,
    /// One row (the differential oracle): this owner, or none.
    #[cfg(test)]
    Row(Option<Uuid>),
}

/// The one identity of a tenant's Guest principal.
const GUEST_ID: &str = "guest";
/// The user types a principal may have (spec p2/25 R13, C8). Any other denies.
const USER_TYPES: [&str; 3] = ["INTERNAL", "PORTAL", "SERVICE"];
/// The type a portal member has.
const PORTAL: &str = "PORTAL";

/// The Cedar action of reading a field (spec p2/24).
const FIELD_READ: &str = "field.read";
/// The Cedar action of writing a field.
const FIELD_WRITE: &str = "field.write";

fn refuse(error: impl std::fmt::Display) -> Refused {
    Refused(error.to_string().chars().take(1024).collect())
}

/// Injective metadata-name encoding from the protocol's record schema generation contract.
pub fn collection_type(name: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::from("c_");
    for byte in name.as_bytes() {
        // Writing a byte's hex to an owned String cannot fail.
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn entity_ref(kind: &str, id: impl ToString) -> Value {
    json!({"type": kind, "id": id.to_string()})
}

fn uid(kind: &str, id: impl ToString) -> Result<EntityUid, Refused> {
    Ok(EntityUid::from_type_name_and_id(
        EntityTypeName::from_str(kind).map_err(refuse)?,
        EntityId::new(id.to_string()),
    ))
}

fn attr(base: Value, name: &str) -> Value {
    json!({".": {"left": base, "attr": name}})
}

fn eq(left: Value, right: Value) -> Value {
    json!({"==": {"left": left, "right": right}})
}

fn and(left: Value, right: Value) -> Value {
    json!({"&&": {"left": left, "right": right}})
}

fn action_attribute(action: Action, admin: bool) -> &'static str {
    match (action, admin) {
        (Action::Read, false) => "readCollections",
        (Action::Create, false) => "createCollections",
        (Action::Edit, false) => "editCollections",
        (Action::Delete, false) => "deleteCollections",
        (Action::Read, true) => "adminReadCollections",
        (Action::Create, true) => "adminCreateCollections",
        (Action::Edit, true) => "adminEditCollections",
        (Action::Delete, true) => "adminDeleteCollections",
    }
}

/// The `Profile` attribute of the collections step 3 of p2/14 alone grants (spec p2/25 C20).
fn absent_attribute(action: Action) -> &'static str {
    match action {
        Action::Read => "absentRead",
        Action::Create => "absentCreate",
        Action::Edit => "absentEdit",
        Action::Delete => "absentDelete",
    }
}

/// The `Profile` attribute saying a catalog permission exempts it from an owner scope (R2, C7).
fn exempt_attribute(action: Action) -> &'static str {
    match action {
        Action::Read => "ownerExemptRead",
        Action::Create => "ownerExemptCreate",
        Action::Edit => "ownerExemptEdit",
        Action::Delete => "ownerExemptDelete",
    }
}

fn entity_type(attributes: Value) -> Value {
    json!({"shape": {"type": "Record", "attributes": attributes}})
}

fn schema(resources: impl Iterator<Item = String>) -> Result<Schema, Refused> {
    Schema::from_json_value(schema_json(resources)).map_err(refuse)
}

/// The Cedar schema of a bundle whose record resource types are `resources`, as JSON. It has no
/// org-node entity (kn-dev spec p9/03 C4): a binding's reach is a row condition of the read
/// scope, not a Cedar decision.
fn schema_json(resources: impl Iterator<Item = String>) -> Value {
    let resources: Vec<String> = resources.collect();
    let mut types = serde_json::Map::new();
    types.insert("Tenant".into(), entity_type(json!({})));
    types.insert("Group".into(), entity_type(json!({})));
    types.insert(
        "Share".into(),
        entity_type(json!({"target": {"type": "Entity", "name": "Group"}})),
    );
    let mut profile_attributes =
        serde_json::Map::from_iter([("tenant".to_owned(), json!({"type": "Entity", "name": "Tenant"}))]);
    for action in Action::ALL {
        for admin in [false, true] {
            profile_attributes.insert(
                action_attribute(action, admin).to_owned(),
                json!({"type": "Set", "element": {"type": "String"}}),
            );
        }
        profile_attributes.insert(
            absent_attribute(action).to_owned(),
            json!({"type": "Set", "element": {"type": "String"}}),
        );
        profile_attributes.insert(exempt_attribute(action).to_owned(), json!({"type": "Boolean"}));
    }
    for name in ["hiddenFields", "readOnlyFields"] {
        profile_attributes.insert(name.to_owned(), json!({"type": "Set", "element": {"type": "String"}}));
    }
    types.insert("Profile".into(), entity_type(Value::Object(profile_attributes)));
    types.insert(
        "Field".into(),
        entity_type(json!({"tenant": {"type": "Entity", "name": "Tenant"}, "id": {"type": "String"}})),
    );
    let mut user = entity_type(json!({
        "tenant": {"type": "Entity", "name": "Tenant"},
        "profile": {"type": "Entity", "name": "Profile"},
        "platformAdmin": {"type": "Boolean"},
        "callerType": {"type": "String"},
    }));
    user["memberOfTypes"] = json!(["Group"]);
    types.insert("User".into(), user);
    types.insert(
        "Guest".into(),
        entity_type(json!({
            "tenant": {"type": "Entity", "name": "Tenant"},
            "profile": {"type": "Entity", "name": "Profile"},
        })),
    );
    for name in &resources {
        types.insert(
            name.clone(),
            entity_type(json!({
                "tenant": {"type": "Entity", "name": "Tenant"},
                "id": {"type": "String"},
                "owner": {"type": "Entity", "name": "User", "required": false},
                "config": {"type": "Boolean"},
            })),
        );
    }
    let mut actions: serde_json::Map<String, Value> = Action::ALL
        .into_iter()
        .map(|action| {
            (
                action.word().to_owned(),
                json!({"appliesTo": {"principalTypes": ["User", "Guest"],
            "resourceTypes": resources, "context": {"type": "Record", "attributes": {}}}}),
            )
        })
        .collect();
    for action in [FIELD_READ, FIELD_WRITE] {
        actions.insert(
            action.to_owned(),
            json!({"appliesTo": {"principalTypes": ["User", "Guest"],
            "resourceTypes": ["Field"], "context": {"type": "Record", "attributes": {}}}}),
        );
    }
    json!({"": {"entityTypes": types, "actions": actions}})
}

// This is policy generation logic, not a second request-time authorization path. False
// object flags add no grant; read-only prevents its identity entering any write set.
pub(crate) fn grants_action(
    profile: &ProfileInput,
    catalog: &[CatalogEntry],
    collection: &CollectionInput,
    action: Action,
    platform_admin: bool,
) -> bool {
    if collection.access.read_only && action != Action::Read {
        return false;
    }
    if profile
        .objects
        .get(&collection.id)
        .is_some_and(|grant| grant.allows(action))
    {
        return true;
    }
    // Kn-dev spec p5/14 C5: every user collection, the ones created later included.
    if !collection.access.system && profile.user_collections.allows(action) {
        return true;
    }
    // A system collection `writableBy: modules` (kn-dev spec p4/13 C2) is written only under an
    // object grant: no permission list or catalog action opens a write the consent did not give.
    if collection.access.system && collection.writers.is_some() && action != Action::Read {
        return false;
    }
    let holds = |name: &str| {
        if name == MANAGE_TENANTS {
            platform_admin
        } else {
            profile.permissions.contains(name)
        }
    };
    if collection.access.system {
        // Kn-dev spec p11/02 R8: the rows a person owns; `sharing::judge` decides which row.
        if action != Action::Read && collection.access.create_permission.as_deref().is_some_and(holds) {
            return true;
        }
        let list = if action == Action::Read {
            &collection.access.read_permission
        } else {
            &collection.access.write_permission
        };
        // Kn-dev spec p8/06 R4: a delegation profile's read-only grant passes a read permission
        // only, never a write permission.
        let read_only = |name: &str| action == Action::Read && profile.read_only.contains(name);
        list.as_ref()
            .is_none_or(|names| names.iter().any(|name| holds(name) || read_only(name)))
    } else {
        catalog
            .iter()
            .any(|entry| holds(&entry.name) && entry.data_actions.contains(&action))
    }
}

/// Whether only step 3 of p2/14, an absent permission list, grants `action`: the part a `PORTAL`
/// caller does not get (spec p2/25 C20). A positive object grant still applies.
fn absent_only(profile: &ProfileInput, collection: &CollectionInput, action: Action) -> bool {
    let list = if action == Action::Read {
        &collection.access.read_permission
    } else {
        &collection.access.write_permission
    };
    // Kn-dev spec p11/02 R8: a `sharing` collection's read is narrowed to the rows a share names a
    // portal caller in, so the absent list does not close it to them.
    let shared = action == Action::Read && collection.access.create_permission.is_some();
    collection.access.system
        && !shared
        && list.is_none()
        && !(collection.access.read_only && action != Action::Read)
        && !profile
            .objects
            .get(&collection.id)
            .is_some_and(|grant| grant.allows(action))
}

/// The Guest decision (spec p2/25 → Built-in profiles), steps 1 to 4: a read-only collection forbids
/// writes, a system collection denies, a positive grant allows `read` and `create` only, and
/// nothing else allows. A grant of another kind that reached the row is ignored here (C10, C15).
pub(crate) fn guest_grants(profile: &ProfileInput, collection: &CollectionInput, action: Action) -> bool {
    !collection.access.system
        && matches!(action, Action::Read | Action::Create)
        && !(collection.access.read_only && action != Action::Read)
        && profile
            .objects
            .get(&collection.id)
            .is_some_and(|grant| grant.allows(action))
}

/// Whether `profile` holds a catalog permission with `action` in its `dataActions` (spec p2/25 C7).
fn owner_exempt(profile: &ProfileInput, catalog: &[CatalogEntry], action: Action) -> bool {
    catalog
        .iter()
        .any(|entry| profile.permissions.contains(&entry.name) && entry.data_actions.contains(&action))
}

fn fingerprint(
    input: &Input,
    collections: &[&CollectionInput],
    catalog: &[&CatalogEntry],
) -> Result<InputHash, Refused> {
    let profiles: Vec<Value> = input.profiles.iter().map(|(id, profile)| {
        let mut entry = json!({
            "id": id, "permissions": profile.permissions,
            "objects": profile.objects.iter().map(|(id, crud)| json!({"id": id, "actions": crud.to_json()})).collect::<Vec<_>>(),
            "fieldGrants": profile.field_grants.iter().map(|(id, visibility)| json!({"id": id, "visibility": visibility.as_str()})).collect::<Vec<_>>(),
            "userCollections": profile.user_collections.to_json(),
        });
        // Kn-dev spec p5/16 C6: only on a profile that has it, so every other bundle's hash stays.
        if !profile.direct_actions.is_empty() {
            entry["directActions"] = json!(profile.direct_actions);
        }
        entry
    }).collect();
    let collections: Vec<Value> = collections
        .iter()
        .map(|c| {
            let mut entry = json!({"id": c.id, "name": c.access.name,
            "system": c.access.system, "readOnly": c.access.read_only,
            "readPermission": c.access.read_permission, "writePermission": c.access.write_permission,
            "config": c.config, "closed": c.closed, "writers": c.writers,
            "owner": c.owner.as_ref().map(|o| {
                let mut owner = json!({"field": o.field, "scope": format!("{:?}", o.scope), "reads": o.reads});
                // Kn-dev spec p6/02 C7b: only on a rule that has custodians, so every other bundle's
                // hash stays.
                if !o.custodians.is_empty() {
                    owner["custodians"] = json!(o.custodians);
                }
                owner
            })});
            // Kn-dev spec p11/02 R8: only on a collection that has it.
            if let Some(create) = &c.access.create_permission {
                entry["createPermission"] = json!(create);
            }
            entry
        })
        .collect();
    let catalog: Vec<Value> = catalog
        .iter()
        .map(|entry| {
            json!({"name": entry.name, "platformOnly": entry.platform_only, "copies": entry.copies,
        "dataActions": entry.data_actions.iter().map(|action| action.word()).collect::<Vec<_>>()})
        })
        .collect();
    let bytes = serde_json::to_vec(&json!({"tenant": input.tenant.as_uuid(), "profiles": profiles,
        "catalog": catalog, "collections": collections, "fields": input.fields, "guestProfile": input.guest_profile,
        "moduleRoutes": input.module_routes}))
    .map_err(refuse)?;
    Ok(InputHash(Sha256::digest(bytes).into()))
}

/// The three constant field policies (spec p2/24 §8): a default permit of both actions, and a
/// forbid per restriction. Trusted profile entities carry field identities, never values.
fn field_policies(policies: &mut PolicySet, input: &Input) -> Result<(), Refused> {
    let principal = json!({"Var": "principal"});
    let resource = json!({"Var": "resource"});
    let profile = attr(principal.clone(), "profile");
    let set =
        |name: &str| json!({"contains": {"left": attr(profile.clone(), name), "right": attr(resource.clone(), "id")}});
    let binding = and(
        eq(
            attr(principal.clone(), "tenant"),
            json!({"Value": {"__entity": entity_ref("Tenant", input.tenant)}}),
        ),
        eq(attr(resource.clone(), "tenant"), attr(principal, "tenant")),
    );
    let field_is = json!({"op": "is", "entity_type": "Field"});
    let action = |word: &str| json!({"op": "==", "entity": entity_ref("Action", word)});
    let both = json!({"op": "in", "entities": [entity_ref("Action", FIELD_READ), entity_ref("Action", FIELD_WRITE)]});
    let hidden = set("hiddenFields");
    let restricted = json!({"||": {"left": hidden.clone(), "right": set("readOnlyFields")}});
    for (name, effect, actions, condition) in [
        ("field-default", "permit", both, binding),
        ("field-read-hidden", "forbid", action(FIELD_READ), hidden),
        ("field-write-restricted", "forbid", action(FIELD_WRITE), restricted),
    ] {
        let policy = Policy::from_json(
            Some(PolicyId::new(name)),
            json!({
                "effect": effect, "principal": {"op": "All"}, "action": actions,
                "resource": field_is, "conditions": [{"kind": "when", "body": condition}],
            }),
        )
        .map_err(refuse)?;
        policies.add(policy).map_err(refuse)?;
    }
    Ok(())
}

/// The `when` of an owner forbid (spec p2/25 → Owner template): `PORTAL` callers always, and under
/// `ALL` any other caller without the action's exemption (R2, R16) that is not one of the
/// collection's custodians (kn-dev spec p6/02 C7b).
fn owner_scoped(rule: &OwnerRule, action: Action) -> Value {
    let principal = json!({"Var": "principal"});
    let portal = eq(attr(principal.clone(), "callerType"), json!({"Value": PORTAL}));
    match rule.scope {
        OwnerScope::Portal => portal,
        OwnerScope::All => {
            let profile = attr(principal, "profile");
            let mut scoped = json!({"!": {"arg": attr(profile.clone(), exempt_attribute(action))}});
            for custodian in &rule.custodians {
                let custodian = eq(
                    profile.clone(),
                    json!({"Value": {"__entity": entity_ref("Profile", custodian)}}),
                );
                scoped = and(scoped, json!({"!": {"arg": custodian}}));
            }
            json!({"||": {"left": portal, "right": scoped}})
        }
    }
}

/// The owner forbids of one collection, its guest forbid and, for an invalid configuration, its
/// closure. Each is added by [`PolicyId`], the id a residual is matched against.
fn owner_policies(policies: &mut PolicySet, collection: &CollectionInput, kind: &str) -> Result<(), Refused> {
    let resource = json!({"op": "is", "entity_type": kind});
    let action_is = |action: Action| json!({"op": "==", "entity": entity_ref("Action", action.word())});
    let mut add = |id: String, policy: Value| -> Result<(), Refused> {
        let policy = Policy::from_json(Some(PolicyId::new(id)), policy).map_err(refuse)?;
        policies.add(policy).map_err(refuse)
    };
    if collection.closed {
        let actions: Vec<Value> = Action::ALL
            .into_iter()
            .map(|action| entity_ref("Action", action.word()))
            .collect();
        return add(
            format!("closed:{}", collection.id),
            json!({
                "effect": "forbid", "principal": {"op": "All"},
                "action": {"op": "in", "entities": actions},
                "resource": resource, "conditions": [],
            }),
        );
    }
    let Some(owner) = &collection.owner else {
        return Ok(());
    };
    let principal = json!({"Var": "principal"});
    let target = json!({"Var": "resource"});
    let mine = and(
        json!({"has": {"left": target.clone(), "attr": "owner"}}),
        eq(attr(target.clone(), "owner"), principal),
    );
    for action in [Action::Read, Action::Edit, Action::Delete] {
        if action == Action::Read && !owner.reads {
            continue;
        }
        // Kn-dev spec p4/13 C1: a row with no owner describes no one, so every reader reads it.
        let allowed = if action == Action::Read && owner.ownerless_readable {
            let ownerless = json!({"!": {"arg": {"has": {"left": target.clone(), "attr": "owner"}}}});
            json!({"||": {"left": mine.clone(), "right": ownerless}})
        } else {
            mine.clone()
        };
        add(
            owner_policy(collection.id, action),
            json!({
                "effect": "forbid", "principal": {"op": "is", "entity_type": "User"},
                "action": action_is(action), "resource": resource,
                "conditions": [
                    {"kind": "when", "body": owner_scoped(owner, action)},
                    {"kind": "unless", "body": allowed},
                ],
            }),
        )?;
    }
    if owner.reads {
        add(
            format!("guest:{}:read", collection.id),
            json!({
                "effect": "forbid", "principal": {"op": "is", "entity_type": "Guest"},
                "action": action_is(Action::Read), "resource": resource, "conditions": [],
            }),
        )?;
    }
    Ok(())
}

/// The id of a collection's owner forbid for `action`.
fn owner_policy(collection: Uuid, action: Action) -> String {
    format!("owner:{collection}:{}", action.word())
}

/// The permits `guest-read` and `guest-create`, and one forbid per write action for `PORTAL`
/// callers on `kind: config` (spec p2/25 C20).
fn caller_policies(policies: &mut PolicySet, input: &Input) -> Result<(), Refused> {
    let principal = json!({"Var": "principal"});
    let resource = json!({"Var": "resource"});
    let profile = attr(principal.clone(), "profile");
    let tenant = json!({"Value": {"__entity": entity_ref("Tenant", input.tenant)}});
    let binding = and(
        and(
            eq(attr(principal.clone(), "tenant"), tenant),
            eq(attr(profile.clone(), "tenant"), attr(principal.clone(), "tenant")),
        ),
        eq(attr(resource.clone(), "tenant"), attr(principal.clone(), "tenant")),
    );
    for action in [Action::Read, Action::Create] {
        let granted = json!({"contains": {
            "left": attr(profile.clone(), action_attribute(action, false)),
            "right": attr(resource.clone(), "id"),
        }});
        let policy = Policy::from_json(
            Some(PolicyId::new(format!("guest-{}", action.word()))),
            json!({
                "effect": "permit", "principal": {"op": "is", "entity_type": "Guest"},
                "action": {"op": "==", "entity": entity_ref("Action", action.word())},
                "resource": {"op": "All"},
                "conditions": [{"kind": "when", "body": and(binding.clone(), granted)}],
            }),
        )
        .map_err(refuse)?;
        policies.add(policy).map_err(refuse)?;
    }
    for action in [Action::Create, Action::Edit, Action::Delete] {
        let portal_config = and(
            eq(attr(principal.clone(), "callerType"), json!({"Value": PORTAL})),
            attr(resource.clone(), "config"),
        );
        let policy = Policy::from_json(
            Some(PolicyId::new(format!("portal-no-config-{}", action.word()))),
            json!({
                "effect": "forbid", "principal": {"op": "is", "entity_type": "User"},
                "action": {"op": "==", "entity": entity_ref("Action", action.word())},
                "resource": {"op": "All"}, "conditions": [{"kind": "when", "body": portal_config}],
            }),
        )
        .map_err(refuse)?;
        policies.add(policy).map_err(refuse)?;
    }
    Ok(())
}

impl Compiled {
    /// Compiles only the supplied repeatable snapshot, without I/O or shared cache mutation.
    pub fn compile(input: &Input) -> Result<Self, Refused> {
        let mut collections: Vec<&CollectionInput> = input.collections.iter().collect();
        collections.sort_by_key(|c| c.id);
        let mut names = BTreeSet::new();
        let mut resources = BTreeMap::new();
        for collection in &collections {
            if !names.insert(&collection.access.name)
                || resources
                    .insert(collection.id, collection_type(&collection.access.name))
                    .is_some()
            {
                return Err(refuse("duplicate collection name or identity"));
            }
        }
        let mut catalog: Vec<&CatalogEntry> = input.catalog.iter().collect();
        catalog.sort_by(|a, b| a.name.cmp(&b.name));
        if catalog.windows(2).any(|w| w[0].name == w[1].name) {
            return Err(refuse("duplicate permission catalog identity"));
        }
        let grantable: BTreeSet<&str> = catalog
            .iter()
            .filter(|entry| !entry.platform_only)
            .map(|entry| entry.name.as_str())
            .collect();
        for profile in input.profiles.values() {
            if profile
                .permissions
                .iter()
                .any(|name| name == MANAGE_TENANTS || !grantable.contains(name.as_str()))
                || profile.objects.keys().any(|id| !resources.contains_key(id))
            {
                return Err(refuse("profile references an unknown or ungrantable compiler input"));
            }
        }
        let metadata = MetadataVersion {
            generation: input.generation,
            input_hash: fingerprint(input, &collections, &catalog)?,
        };
        let schema = schema(resources.values().cloned())?;
        let mut policies = PolicySet::new();
        // Four constant policies; trusted profile entities carry collection-identity sets.
        // This keeps decision cost independent of the number of profile/collection grants.
        // Only an owner-scoped collection adds policies of its own (spec p2/25).
        for action in Action::ALL {
            let principal = json!({"Var": "principal"});
            let resource = json!({"Var": "resource"});
            let profile = attr(principal.clone(), "profile");
            let binding = and(
                eq(
                    attr(principal.clone(), "tenant"),
                    json!({"Value": {"__entity": entity_ref("Tenant", input.tenant)}}),
                ),
                eq(attr(profile.clone(), "tenant"), attr(principal.clone(), "tenant")),
            );
            let binding = and(
                binding,
                eq(attr(resource.clone(), "tenant"), attr(principal.clone(), "tenant")),
            );
            let contains = |admin| {
                json!({"contains": {
                    "left": attr(profile.clone(), action_attribute(action, admin)),
                    "right": attr(resource.clone(), "id"),
                }})
            };
            let absent = and(
                json!({"!=": {"left": attr(principal.clone(), "callerType"), "right": {"Value": PORTAL}}}),
                json!({"contains": {
                    "left": attr(profile.clone(), absent_attribute(action)),
                    "right": attr(resource.clone(), "id"),
                }}),
            );
            let grant = json!({"||": {
                "left": {"||": {"left": contains(false), "right": absent}},
                "right": and(attr(principal, "platformAdmin"), contains(true)),
            }});
            let policy = Policy::from_json(
                Some(PolicyId::new(format!("record-{}", action.word()))),
                json!({
                    "effect": "permit", "principal": {"op": "is", "entity_type": "User"},
                    "action": {"op": "==", "entity": entity_ref("Action", action.word())},
                    "resource": {"op": "All"}, "conditions": [{"kind": "when", "body": and(binding, grant)}],
                }),
            )
            .map_err(refuse)?;
            policies.add(policy).map_err(refuse)?;
        }
        field_policies(&mut policies, input)?;
        caller_policies(&mut policies, input)?;
        for collection in &collections {
            let kind = resources
                .get(&collection.id)
                .ok_or_else(|| refuse("missing resource type"))?;
            owner_policies(&mut policies, collection, kind)?;
        }
        let validation = Validator::new(schema.clone()).validate(&policies, ValidationMode::Strict);
        if !validation.validation_passed() {
            return Err(refuse(
                validation
                    .validation_errors()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            ));
        }
        let mut entities = vec![Entity::new_no_attrs(uid("Tenant", input.tenant)?, Default::default())];
        let tenant_reference = RestrictedExpression::new_entity_uid(uid("Tenant", input.tenant)?);
        let tenant_attr = || -> std::collections::HashMap<String, RestrictedExpression> {
            [("tenant".to_owned(), tenant_reference.clone())].into_iter().collect()
        };
        for (id, profile) in &input.profiles {
            let mut attributes = tenant_attr();
            let guest = input.guest_profile == Some(*id);
            for action in Action::ALL {
                for admin in [false, true] {
                    let identities = collections
                        .iter()
                        .filter(|collection| {
                            if !may_write(collection, id, action) {
                                return false;
                            }
                            if guest {
                                return !admin && guest_grants(profile, collection, action);
                            }
                            let normal = grants_action(profile, &input.catalog, collection, action, false);
                            if admin {
                                !normal && grants_action(profile, &input.catalog, collection, action, true)
                            } else {
                                normal && !absent_only(profile, collection, action)
                            }
                        })
                        .map(|collection| RestrictedExpression::new_string(collection.id.to_string()));
                    attributes.insert(
                        action_attribute(action, admin).to_owned(),
                        RestrictedExpression::new_set(identities),
                    );
                }
                let absent = collections
                    .iter()
                    .filter(|collection| {
                        !guest
                            && may_write(collection, id, action)
                            && grants_action(profile, &input.catalog, collection, action, false)
                            && absent_only(profile, collection, action)
                    })
                    .map(|collection| RestrictedExpression::new_string(collection.id.to_string()));
                attributes.insert(
                    absent_attribute(action).to_owned(),
                    RestrictedExpression::new_set(absent),
                );
                attributes.insert(
                    exempt_attribute(action).to_owned(),
                    RestrictedExpression::new_bool(owner_exempt(profile, &input.catalog, action)),
                );
            }
            for (name, set) in [
                ("hiddenFields", &profile.hidden_fields),
                ("readOnlyFields", &profile.read_only_fields),
            ] {
                let identities = set.iter().map(|id| RestrictedExpression::new_string(id.to_string()));
                attributes.insert(name.to_owned(), RestrictedExpression::new_set(identities));
            }
            entities.push(Entity::new(uid("Profile", id)?, attributes, Default::default()).map_err(refuse)?);
        }
        let config: BTreeSet<Uuid> = collections.iter().filter(|c| c.config).map(|c| c.id).collect();
        for (id, kind) in &resources {
            let mut attributes = tenant_attr();
            attributes.insert("id".to_owned(), RestrictedExpression::new_string(id.to_string()));
            attributes.insert("config".to_owned(), RestrictedExpression::new_bool(config.contains(id)));
            entities.push(Entity::new(uid(kind, id)?, attributes, Default::default()).map_err(refuse)?);
        }
        if let Some(profile) = input.guest_profile {
            if !input.profiles.contains_key(&profile) {
                return Err(refuse("the Guest profile is not a profile of this input"));
            }
            let mut attributes = tenant_attr();
            attributes.insert(
                "profile".to_owned(),
                RestrictedExpression::new_entity_uid(uid("Profile", profile)?),
            );
            entities.push(Entity::new(uid("Guest", GUEST_ID)?, attributes, Default::default()).map_err(refuse)?);
        }
        for row in &input.field_rows {
            let mut attributes = tenant_attr();
            attributes.insert("id".to_owned(), RestrictedExpression::new_string(row.id.to_string()));
            entities.push(Entity::new(uid("Field", row.id)?, attributes, Default::default()).map_err(refuse)?);
        }
        let entities = Entities::from_entities(entities, Some(&schema)).map_err(refuse)?;
        Ok(Self {
            tenant: input.tenant,
            metadata,
            schema,
            policies,
            entities,
            profiles: input.profiles.keys().copied().collect(),
            resources,
            owners: collections
                .iter()
                .filter(|c| !c.closed)
                .filter_map(|c| c.owner.clone().map(|rule| (c.id, rule)))
                .collect(),
            config,
            create_exempt: input
                .profiles
                .iter()
                .filter(|(_, profile)| owner_exempt(profile, &input.catalog, Action::Create))
                .map(|(id, _)| *id)
                .collect(),
            edit_exempt: input
                .profiles
                .iter()
                .filter(|(_, profile)| owner_exempt(profile, &input.catalog, Action::Edit))
                .map(|(id, _)| *id)
                .collect(),
            delete_exempt: input
                .profiles
                .iter()
                .filter(|(_, profile)| owner_exempt(profile, &input.catalog, Action::Delete))
                .map(|(id, _)| *id)
                .collect(),
            held: input
                .profiles
                .iter()
                .map(|(id, profile)| (*id, profile.permissions.clone()))
                .collect(),
            guest: input.guest_profile,
            guest_grants: input
                .guest_profile
                .and_then(|id| input.profiles.get(&id))
                .is_some_and(|profile| {
                    collections.iter().any(|collection| {
                        guest_grants(profile, collection, Action::Read)
                            || guest_grants(profile, collection, Action::Create)
                    })
                }),
        })
    }

    /// The exact durable revision and complete input fingerprint.
    pub fn metadata(&self) -> MetadataVersion {
        self.metadata
    }

    /// The tenant's Guest profile.
    pub fn guest_profile(&self) -> Option<Uuid> {
        self.guest
    }

    /// `guest.enabled` (spec p2/25 → Edge admission): the Guest profile holds a positive read or
    /// create on a data collection. The grant fact only; the budgets are the edge's per request.
    pub fn guest_enabled(&self) -> bool {
        self.guest_grants
    }

    /// A request's `User` entity, from authenticated principal facts. `None` for a principal the
    /// bundle does not bind: another tenant's, an unknown profile, or the Guest profile, which no
    /// user holds (spec p2/25 C12) however the row got there.
    fn user(&self, principal: &Principal) -> Result<Option<(EntityUid, Uuid, Entity)>, Refused> {
        let Some(profile) = principal.profile_id else {
            tracing::debug!(reason = "no-profile", "authorization request not built; denied");
            return Ok(None);
        };
        if principal.tenant_id != self.tenant
            || !self.profiles.contains(&profile)
            || self.guest == Some(profile)
            || !USER_TYPES.contains(&principal.user_type.as_str())
        {
            tracing::debug!(
                reason = "principal-not-in-bundle",
                same_tenant = principal.tenant_id == self.tenant,
                profile_known = self.profiles.contains(&profile),
                "authorization request not built; denied"
            );
            return Ok(None);
        }
        let user_uid = uid("User", principal.user_id)?;
        let user = Entity::new(
            user_uid.clone(),
            [
                (
                    "tenant".to_owned(),
                    RestrictedExpression::new_entity_uid(uid("Tenant", self.tenant)?),
                ),
                (
                    "profile".to_owned(),
                    RestrictedExpression::new_entity_uid(uid("Profile", profile)?),
                ),
                (
                    "platformAdmin".to_owned(),
                    RestrictedExpression::new_bool(principal.platform_admin),
                ),
                (
                    "callerType".to_owned(),
                    RestrictedExpression::new_string(principal.user_type.clone()),
                ),
            ]
            .into_iter()
            .collect(),
            Default::default(),
        )
        .map_err(refuse)?;
        Ok(Some((user_uid, profile, user)))
    }

    /// One copied compile-time entity. Every one was strictly validated at compilation.
    fn required(&self, kind: &str, id: String) -> Result<Entity, Refused> {
        self.entities
            .get(&uid(kind, id)?)
            .cloned()
            .ok_or_else(|| refuse("missing bound request entity"))
    }

    /// The resource entity of a request: the compiled one, with `owner` set on an owner-scoped
    /// collection. Omitting the attribute would give a concrete deny, not a residual.
    fn resource(&self, kind: &str, collection: Uuid, owner: RowOwner) -> Result<Entity, Refused> {
        if !self.owners.contains_key(&collection) {
            return self.required(kind, collection.to_string());
        }
        let mut attributes: std::collections::HashMap<String, RestrictedExpression> = [
            (
                "tenant".to_owned(),
                RestrictedExpression::new_entity_uid(uid("Tenant", self.tenant)?),
            ),
            (
                "id".to_owned(),
                RestrictedExpression::new_string(collection.to_string()),
            ),
            (
                "config".to_owned(),
                RestrictedExpression::new_bool(self.config.contains(&collection)),
            ),
        ]
        .into_iter()
        .collect();
        match owner {
            RowOwner::Unknown => {
                let unknown = RestrictedExpression::new_unknown("owner");
                attributes.insert("owner".to_owned(), unknown);
            }
            #[cfg(test)]
            RowOwner::Row(Some(id)) => {
                let user = RestrictedExpression::new_entity_uid(uid("User", id)?);
                attributes.insert("owner".to_owned(), user);
            }
            #[cfg(test)]
            RowOwner::Row(None) => {}
        }
        Entity::new(uid(kind, collection)?, attributes, Default::default()).map_err(refuse)
    }

    /// The request subject: its identity, its profile and its entity; `None` denies (an inactive
    /// user, a principal outside the bundle, a guest with no guest profile).
    fn subject(&self, subject: Subject<'_>) -> Result<Option<(EntityUid, Uuid, Entity)>, Refused> {
        match subject {
            Subject::User(principal) => {
                if principal.status != "ACTIVE" {
                    tracing::debug!(reason = "inactive", "authorization request not built; denied");
                    return Ok(None);
                }
                self.user(principal)
            }
            Subject::Guest => {
                let Some(profile) = self.guest else {
                    return Ok(None);
                };
                Ok(Some((
                    uid("Guest", GUEST_ID)?,
                    profile,
                    self.required("Guest", GUEST_ID.to_owned())?,
                )))
            }
        }
    }

    /// Constructs a fully bound request from authenticated facts. No caller-selected profile,
    /// tenant or permission name is accepted; cached permission names are ignored.
    fn request(
        &self,
        subject: Subject<'_>,
        collection: Uuid,
        action: Action,
        owner: RowOwner,
    ) -> Result<Option<(Request, Entities)>, Refused> {
        let Some((subject_uid, profile, subject_entity)) = self.subject(subject)? else {
            return Ok(None);
        };
        let Some(kind) = self.resources.get(&collection) else {
            tracing::debug!(
                reason = "collection-not-in-bundle",
                "authorization request not built; denied"
            );
            return Ok(None);
        };
        // Constant policies reference only this authenticated profile, tenant and resource.
        // Grant sets contain collection identities as strings, so unrelated tenant entities
        // are unnecessary.
        let entities = Entities::from_entities(
            [
                self.required("Tenant", self.tenant.to_string())?,
                self.required("Profile", profile.to_string())?,
                self.resource(kind, collection, owner)?,
                subject_entity,
            ],
            Some(&self.schema),
        )
        .map_err(refuse)?;
        let request = Request::new(
            subject_uid,
            uid("Action", action.word())?,
            uid(kind, collection)?,
            Context::empty(),
            Some(&self.schema),
        )
        .map_err(refuse)?;
        Ok(Some((request, entities)))
    }

    /// Direct Cedar evaluation of a field action: the oracle of a [`crate::field_access`] table
    /// (spec p2/24 N10). Request paths read the table; this checks it.
    pub fn field_allowed(&self, principal: &Principal, field: Uuid, write: bool) -> Result<bool, Refused> {
        let Some((user_uid, profile, user)) = self.user(principal)? else {
            return Ok(false);
        };
        let entities = Entities::from_entities(
            [
                self.required("Tenant", self.tenant.to_string())?,
                self.required("Profile", profile.to_string())?,
                self.required("Field", field.to_string())?,
                user,
            ],
            Some(&self.schema),
        )
        .map_err(refuse)?;
        let action = if write { FIELD_WRITE } else { FIELD_READ };
        let request = Request::new(
            user_uid,
            uid("Action", action)?,
            uid("Field", field)?,
            Context::empty(),
            Some(&self.schema),
        )
        .map_err(refuse)?;
        let response = Authorizer::new().is_authorized(&request, &self.policies, &entities);
        if let Some(error) = response.diagnostics().errors().next() {
            return Err(refuse(error));
        }
        Ok(response.decision() == CedarDecision::Allow)
    }

    /// One record action's decision (spec p2/25 → One decision for all four actions), evaluated
    /// partially with `owner` unknown. Each step is checked in this order: with no grant, the run
    /// gives `Some(Deny)` with the owner forbid still a nontrivial residual, so a rule reading
    /// residuals first would admit that caller. A diagnostic error is a refusal, so denied and
    /// diagnosed, including an apparent Allow caused by Cedar skipping an erroring policy.
    ///
    /// A delegated request (kn-dev spec p5/01 C11) is decided twice: the caller as themself, then
    /// the install's delegation profile as a grant set only ([`crate::delegated::side`]). The
    /// caller's decision holds only where the delegation side allows the action; its rows stay the
    /// caller's.
    pub fn decide(&self, subject: Subject<'_>, collection: Uuid, action: Action) -> Result<Decision, Refused> {
        let decided = self.decide_one(subject, collection, action)?;
        let Subject::User(principal) = subject else {
            return Ok(decided);
        };
        let Some(side) = crate::delegated::side(principal) else {
            return Ok(decided);
        };
        if !decided.allows() {
            return Ok(decided);
        }
        let granted = self.decide_one(Subject::User(&side), collection, action)?.allows();
        Ok(crate::delegated::conjoin(decided, granted))
    }

    /// One side's decision: [`Self::decide`] of a request that is not delegated.
    fn decide_one(&self, subject: Subject<'_>, collection: Uuid, action: Action) -> Result<Decision, Refused> {
        let Some((request, entities)) = self.request(subject, collection, action, RowOwner::Unknown)? else {
            return Ok(Decision::Deny);
        };
        self.evaluate(subject, collection, action, &request, &entities)
    }

    /// Whether `subject` may do each action ([`Action::ALL`]'s order) on at least some rows of
    /// each of `collections`: [`Self::decide`]'s `allows()` for every pair, a refused decision
    /// `false`. The request entities are built and validated once for the set rather than once
    /// per decision (what `GET /api/me/permissions` asks of every collection). Each request reads
    /// only its own resource entity, so the other resources in the set change no answer; an
    /// unknown collection denies, as [`Self::decide`] does.
    pub fn allowed_all(&self, subject: Subject<'_>, collections: &[Uuid]) -> Result<Vec<[bool; 4]>, Refused> {
        let caller = self.allowed_side(subject, collections)?;
        let Subject::User(principal) = subject else {
            return Ok(caller);
        };
        let Some(side) = crate::delegated::side(principal) else {
            return Ok(caller);
        };
        let granted = self.allowed_side(Subject::User(&side), collections)?;
        Ok(caller
            .into_iter()
            .zip(granted)
            .map(|(caller, granted)| std::array::from_fn(|at| caller[at] && granted[at]))
            .collect())
    }

    /// [`Self::allowed_all`] of one side: [`Self::decide_one`] for every pair.
    fn allowed_side(&self, subject: Subject<'_>, collections: &[Uuid]) -> Result<Vec<[bool; 4]>, Refused> {
        let mut allowed = vec![[false; 4]; collections.len()];
        let Some((subject_uid, profile, subject_entity)) = self.subject(subject)? else {
            return Ok(allowed);
        };
        let known: Vec<(usize, Uuid, &str)> = collections
            .iter()
            .enumerate()
            .filter_map(|(at, id)| self.resources.get(id).map(|kind| (at, *id, kind.as_str())))
            .collect();
        let mut members = vec![
            self.required("Tenant", self.tenant.to_string())?,
            self.required("Profile", profile.to_string())?,
            subject_entity,
        ];
        for (_, collection, kind) in &known {
            members.push(self.resource(kind, *collection, RowOwner::Unknown)?);
        }
        let entities = Entities::from_entities(members, Some(&self.schema)).map_err(refuse)?;
        for (at, collection, kind) in known {
            for (slot, action) in Action::ALL.into_iter().enumerate() {
                let request = Request::new(
                    subject_uid.clone(),
                    uid("Action", action.word())?,
                    uid(kind, collection)?,
                    Context::empty(),
                    Some(&self.schema),
                )
                .map_err(refuse)?;
                allowed[at][slot] = self
                    .evaluate(subject, collection, action, &request, &entities)
                    .is_ok_and(|decided| decided.allows());
            }
        }
        Ok(allowed)
    }

    /// The decision of one bound request.
    fn evaluate(
        &self,
        subject: Subject<'_>,
        collection: Uuid,
        action: Action,
        request: &Request,
        entities: &Entities,
    ) -> Result<Decision, Refused> {
        let response = Authorizer::new().is_authorized_partial(request, &self.policies, entities);
        if response.definitely_errored().next().is_some() {
            return Err(refuse("erroring record policy"));
        }
        let residuals: Vec<PolicyId> = response
            .nontrivial_residuals()
            .map(|policy| policy.id().clone())
            .collect();
        match response.decision() {
            Some(CedarDecision::Deny) => Ok(Decision::Deny),
            Some(CedarDecision::Allow) if residuals.is_empty() => {
                Ok(Decision::All(self.create_scope(subject, collection, action)))
            }
            None if self.permitted(&response, action) => {
                let Subject::User(principal) = subject else {
                    return Err(refuse("a nonconstant guest policy"));
                };
                let wanted = PolicyId::new(owner_policy(collection, action));
                let rule = self.owners.get(&collection);
                match (residuals.as_slice(), rule) {
                    ([id], Some(rule)) if *id == wanted => Ok(Decision::Conditions(OwnerCondition {
                        field: rule.field.clone(),
                        owner: principal.user_id,
                        ownerless: rule.ownerless_readable && action == Action::Read,
                    })),
                    _ => Err(refuse("a residual of another policy")),
                }
            }
            _ => Err(refuse("nonconstant record policy")),
        }
    }

    /// Whether `subject` has custody of this collection through a module or an explicit object grant.
    pub fn custodian_of(&self, subject: Subject<'_>, collection: Uuid) -> bool {
        let Subject::User(principal) = subject else {
            return false;
        };
        principal.user_type != PORTAL
            && principal.profile_id.is_some_and(|id| {
                self.owners
                    .get(&collection)
                    .is_some_and(|rule| rule.custodians.contains(&id))
            })
    }

    /// The system permission names `profile` holds (kn-dev spec p2/47 C3); none for a profile the
    /// bundle does not know.
    pub fn held(&self, profile: Uuid) -> BTreeSet<String> {
        self.held.get(&profile).cloned().unwrap_or_default()
    }

    /// Whether `subject`'s profile is owner-exempt for `action` (spec p2/25 R2): a catalog
    /// permission with that data action. A guest never is.
    pub fn owner_exempt(&self, subject: Subject<'_>, action: Action) -> bool {
        let Subject::User(principal) = subject else {
            return false;
        };
        let exempt = match action {
            Action::Create => &self.create_exempt,
            Action::Edit => &self.edit_exempt,
            Action::Delete => &self.delete_exempt,
            Action::Read => return false,
        };
        principal.profile_id.is_some_and(|id| exempt.contains(&id))
    }

    /// Whether the partial run definitely satisfied this action's record or guest permit.
    fn permitted(&self, response: &cedar_policy::PartialResponse, action: Action) -> bool {
        let record = PolicyId::new(format!("record-{}", action.word()));
        let guest = PolicyId::new(format!("guest-{}", action.word()));
        response
            .definitely_satisfied()
            .any(|policy| *policy.id() == record || *policy.id() == guest)
    }

    /// `Owned` when the collection is owner-scoped and `subject` is scoped for `create` (R2): a
    /// `PORTAL` caller always, under `ALL` anyone else without the exemption. A guest stamps nothing.
    fn create_scope(&self, subject: Subject<'_>, collection: Uuid, action: Action) -> CreateScope {
        let (Action::Create, Subject::User(principal), Some(rule)) = (action, subject, self.owners.get(&collection))
        else {
            return CreateScope::Free;
        };
        let portal = principal.user_type == PORTAL;
        let exempt = principal
            .profile_id
            .is_some_and(|id| self.create_exempt.contains(&id) || rule.custodians.contains(&id));
        match rule.scope {
            OwnerScope::Portal if portal => CreateScope::Owned,
            OwnerScope::All if portal || !exempt => CreateScope::Owned,
            OwnerScope::Portal | OwnerScope::All => CreateScope::Free,
        }
    }

    /// Whether a user may do `action` on at least some rows of `collection`.
    #[cfg(test)]
    pub(crate) fn allowed(&self, principal: &Principal, collection: Uuid, action: Action) -> Result<bool, Refused> {
        self.decide(Subject::User(principal), collection, action)
            .map(|decided| decided.allows())
    }

    /// [`Self::allowed`] for `read`.
    #[cfg(test)]
    fn read_allowed(&self, principal: &Principal, collection: Uuid) -> Result<bool, Refused> {
        self.allowed(principal, collection, Action::Read)
    }

    /// The concrete decision on one row (the differential oracle of [`Self::decide`]).
    #[cfg(test)]
    fn row_allowed(
        &self,
        subject: Subject<'_>,
        collection: Uuid,
        action: Action,
        owner: Option<Uuid>,
    ) -> Result<bool, Refused> {
        let Some((request, entities)) = self.request(subject, collection, action, RowOwner::Row(owner))? else {
            return Ok(false);
        };
        let response = Authorizer::new().is_authorized(&request, &self.policies, &entities);
        if let Some(error) = response.diagnostics().errors().next() {
            return Err(refuse(error));
        }
        Ok(response.decision() == CedarDecision::Allow)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::access::{self, Grants};

    fn principal(tenant: TenantId, profile: Option<Uuid>) -> Principal {
        Principal {
            tenant_id: tenant,
            user_id: Uuid::now_v7(),
            email: Some("member@example.test".into()),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            retired_at: None,
            email_verified_at: None,
            profile_id: profile,
            profile_name: None,
            display_name: "Member".into(),
            system_permissions: BTreeMap::new(),
            platform_admin: false,
            delegation: None,
            read_only_system: std::collections::BTreeSet::new(),
            read_intent: false,
            staff: None,
            credential: None,
            assignment: None,
        }
    }

    fn collection(id: Uuid, system: bool, read_only: bool, permissions: Option<Vec<String>>) -> CollectionInput {
        CollectionInput {
            id,
            access: CollectionAccess {
                name: format!("items_{}", id.simple()),
                system,
                read_only,
                read_permission: permissions.clone(),
                write_permission: permissions,
                create_permission: None,
            },
            owner: None,
            config: false,
            closed: false,
            writers: None,
        }
    }

    fn basic() -> Input {
        let collection = collection(Uuid::now_v7(), false, false, None);
        let mut profile = ProfileInput::default();
        profile.objects.insert(
            collection.id,
            Crud {
                read: true,
                ..Crud::default()
            },
        );
        Input {
            tenant: TenantId::generate(),
            generation: Generation::new(1).unwrap(),
            profiles: BTreeMap::from([(Uuid::now_v7(), profile)]),
            catalog: Vec::new(),
            collections: vec![collection],
            fields: BTreeMap::new(),
            field_rows: Vec::new(),
            guest_profile: None,
            module_routes: Vec::new(),
        }
    }

    #[test]
    fn compiler_matches_access_oracle_for_independent_flags_catalog_actions_and_collection_kinds() {
        let mut input = basic();
        input.profiles.clear();
        input.collections.clear();
        for system in [false, true] {
            for read_only in [false, true] {
                for list in [None, Some(vec![]), Some(vec!["SYSTEM".to_owned()])] {
                    input
                        .collections
                        .push(collection(Uuid::now_v7(), system, read_only, list));
                }
            }
        }
        for flags in 0..16 {
            for held in 0..4 {
                let permissions = ["GLOBAL", "SYSTEM"]
                    .into_iter()
                    .enumerate()
                    .filter(|(bit, _)| held & (1 << bit) != 0)
                    .map(|(_, name)| name.to_owned())
                    .collect();
                let crud = Crud {
                    create: flags & 1 != 0,
                    read: flags & 2 != 0,
                    edit: flags & 4 != 0,
                    delete: flags & 8 != 0,
                };
                input.profiles.insert(
                    Uuid::now_v7(),
                    ProfileInput {
                        permissions,
                        objects: input.collections.iter().map(|c| (c.id, crud)).collect(),
                        field_grants: BTreeMap::new(),
                        hidden_fields: BTreeSet::new(),
                        read_only_fields: BTreeSet::new(),
                        user_collections: Crud::default(),
                        direct_actions: BTreeSet::new(),
                        read_only: std::collections::BTreeSet::new(),
                    },
                );
            }
        }
        for actions in 0..16 {
            input.catalog = vec![
                CatalogEntry {
                    name: "GLOBAL".into(),
                    platform_only: false,
                    data_actions: Action::ALL
                        .into_iter()
                        .enumerate()
                        .filter(|(bit, _)| actions & (1 << bit) != 0)
                        .map(|(_, action)| action)
                        .collect(),
                    copies: Vec::new(),
                },
                CatalogEntry {
                    name: "SYSTEM".into(),
                    platform_only: false,
                    data_actions: BTreeSet::new(),
                    copies: Vec::new(),
                },
            ];
            let compiled = Compiled::compile(&input).unwrap();
            assert_eq!(
                compiled.policies.policies().count(),
                12,
                "policy count is independent of grant matrix size"
            );
            for (profile_id, profile) in &input.profiles {
                let principal = principal(input.tenant, Some(*profile_id));
                let grants = Grants {
                    held: profile.permissions.clone(),
                    objects: input
                        .collections
                        .iter()
                        .map(|c| (c.access.name.clone(), profile.objects[&c.id]))
                        .collect(),
                    fields: BTreeMap::new(),
                    read_only: BTreeSet::new(),
                };
                for c in &input.collections {
                    for action in Action::ALL {
                        let expected = access::allowed(&grants, &input.catalog, &c.access, action);
                        assert_eq!(
                            compiled.allowed(&principal, c.id, action).unwrap(),
                            expected,
                            "{} {}: flags {:?}, actions {actions}",
                            c.access.name,
                            action.word(),
                            profile.objects[&c.id]
                        );
                        if action == Action::Read {
                            assert_eq!(compiled.read_allowed(&principal, c.id).unwrap(), expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn missing_foreign_unknown_and_inactive_profiles_deny() {
        let input = basic();
        let compiled = Compiled::compile(&input).unwrap();
        let profile = *input.profiles.keys().next().unwrap();
        let collection = input.collections[0].id;
        for principal in [
            principal(input.tenant, None),
            principal(input.tenant, Some(Uuid::now_v7())),
            principal(TenantId::generate(), Some(profile)),
        ] {
            assert!(!compiled.allowed(&principal, collection, Action::Read).unwrap());
            assert!(!compiled.read_allowed(&principal, collection).unwrap());
        }
        let mut inactive = principal(input.tenant, Some(profile));
        inactive.status = "INACTIVE".into();
        assert!(!compiled.allowed(&inactive, collection, Action::Read).unwrap());
        // A stale permission bag is never authority for compiled object access.
        inactive.status = "ACTIVE".into();
        inactive.system_permissions.insert("MODIFY_ALL_DATA".into(), true);
        assert!(!compiled.allowed(&inactive, collection, Action::Delete).unwrap());
    }

    #[test]
    fn effective_platform_admin_is_separate_and_never_an_implicit_data_override() {
        let mut input = basic();
        let profile = *input.profiles.keys().next().unwrap();
        input.profiles.get_mut(&profile).unwrap().objects.clear();
        let mut system = collection(Uuid::now_v7(), true, false, Some(vec![MANAGE_TENANTS.to_owned()]));
        system.access.name = "administration".into();
        input.collections.push(system);
        input.catalog.push(CatalogEntry {
            name: MANAGE_TENANTS.into(),
            platform_only: true,
            data_actions: BTreeSet::new(),
            copies: Vec::new(),
        });
        let compiled = Compiled::compile(&input).unwrap();
        let mut principal = principal(input.tenant, Some(profile));
        assert!(
            !compiled
                .allowed(&principal, input.collections[1].id, Action::Read)
                .unwrap()
        );
        principal.platform_admin = true;
        assert!(
            compiled
                .allowed(&principal, input.collections[1].id, Action::Read)
                .unwrap()
        );
        assert!(
            !compiled
                .allowed(&principal, input.collections[0].id, Action::Read)
                .unwrap()
        );
        input
            .profiles
            .get_mut(&profile)
            .unwrap()
            .permissions
            .insert(MANAGE_TENANTS.into());
        assert!(
            Compiled::compile(&input).is_err(),
            "a profile cannot mint platform-admin status"
        );
    }

    #[test]
    fn metadata_name_encoding_and_fingerprint_are_injective_and_order_independent() {
        let names = ["a-b", "a_b", "ab", "a.b", "a\"b", "é", "e", "c_6162"];
        let encoded: BTreeSet<String> = names.into_iter().map(collection_type).collect();
        assert_eq!(encoded.len(), names.len());
        assert!(
            encoded
                .iter()
                .all(|name| name.starts_with("c_") && name[2..].bytes().all(|b| b.is_ascii_hexdigit()))
        );
        let mut input = basic();
        input.collections.push(collection(Uuid::now_v7(), true, true, None));
        let original = Compiled::compile(&input).unwrap().metadata();
        input.collections.reverse();
        assert_eq!(Compiled::compile(&input).unwrap().metadata(), original);
        input
            .fields
            .insert(Uuid::now_v7(), json!({"name": "label", "active": true}));
        assert_ne!(
            Compiled::compile(&input).unwrap().metadata().input_hash,
            original.input_hash
        );
        let mut foreign = input.clone();
        foreign.tenant = TenantId::generate();
        assert_ne!(
            Compiled::compile(&foreign).unwrap().metadata().input_hash,
            Compiled::compile(&input).unwrap().metadata().input_hash
        );
    }

    #[test]
    fn apparent_allow_with_any_diagnostic_denies_and_residual_is_not_all_rows() {
        let input = basic();
        let mut compiled = Compiled::compile(&input).unwrap();
        let principal = principal(input.tenant, Some(*input.profiles.keys().next().unwrap()));
        let collection = input.collections[0].id;
        // Test fixture only: strict compile prevents such policies entering production.
        compiled.policies = PolicySet::from_str(
            r#"permit(principal, action, resource);
            forbid(principal, action, resource) when { principal.missing == 1 };"#,
        )
        .unwrap();
        assert!(compiled.allowed(&principal, collection, Action::Read).is_err());
        assert!(compiled.read_allowed(&principal, collection).is_err());
        let compiled = Compiled::compile(&input).unwrap();
        let (request, _) = compiled
            .request(Subject::User(&principal), collection, Action::Read, RowOwner::Unknown)
            .unwrap()
            .unwrap();
        let residual =
            Authorizer::new().is_authorized_partial(&request, &compiled.policies, &Entities::empty().partial());
        assert!(residual.nontrivial_residuals().next().is_some());
        assert!(residual.concretize().diagnostics().errors().next().is_some());
    }

    #[test]
    fn missing_bound_entities_deny_instead_of_using_an_incomplete_snapshot() {
        let input = basic();
        let mut compiled = Compiled::compile(&input).unwrap();
        let principal = principal(input.tenant, Some(*input.profiles.keys().next().unwrap()));
        compiled.entities = Entities::empty();
        assert!(
            compiled
                .allowed(&principal, input.collections[0].id, Action::Read)
                .is_err()
        );
        assert!(compiled.read_allowed(&principal, input.collections[0].id).is_err());
    }

    /// One owner-scoped collection, with `profiles` over it.
    fn owned(scope: OwnerScope, reads: bool, config: bool) -> (Input, Uuid) {
        let mut input = basic();
        input.profiles.clear();
        let id = input.collections[0].id;
        input.collections[0].config = config;
        input.collections[0].owner = Some(OwnerRule {
            field: "createdBy".into(),
            scope,
            reads,
            ownerless_readable: false,
            custodians: BTreeSet::new(),
        });
        input.catalog = vec![
            CatalogEntry {
                name: "VIEW_ALL_DATA".into(),
                platform_only: false,
                data_actions: BTreeSet::from([Action::Read]),
                copies: Vec::new(),
            },
            CatalogEntry {
                name: "MODIFY_ALL_DATA".into(),
                platform_only: false,
                data_actions: BTreeSet::from([Action::Create, Action::Edit, Action::Delete]),
                copies: Vec::new(),
            },
        ];
        (input, id)
    }

    fn crud(on: bool) -> Crud {
        Crud {
            create: on,
            read: on,
            edit: on,
            delete: on,
        }
    }

    fn profile(collection: Uuid, granted: bool, permissions: &[&str]) -> ProfileInput {
        let mut profile = ProfileInput {
            permissions: permissions.iter().map(|name| (*name).to_owned()).collect(),
            ..ProfileInput::default()
        };
        profile.objects.insert(collection, crud(granted));
        profile
    }

    fn typed(mut principal: Principal, user_type: &str) -> Principal {
        principal.user_type = user_type.into();
        principal
    }

    /// `allowed_all` is `decide(..).allows()` for every pair: owner-scoped and plain collections,
    /// every caller type, a delegated caller (both sides), an inactive caller, a caller outside the
    /// bundle and a collection outside it.
    #[test]
    fn allowed_all_equals_one_decision_each() {
        let mut held_by = Vec::new();
        for scope in [OwnerScope::Portal, OwnerScope::All] {
            let (mut input, owned_id) = owned(scope, true, false);
            let plain = collection(Uuid::now_v7(), false, false, None);
            let system = collection(Uuid::now_v7(), true, true, Some(vec!["VIEW_ALL_DATA".to_owned()]));
            input.collections.push(plain.clone());
            input.collections.push(system.clone());
            let mut profiles = Vec::new();
            for held in [&[][..], &["VIEW_ALL_DATA"][..], &["MODIFY_ALL_DATA"][..]] {
                for granted in [false, true] {
                    let id = Uuid::now_v7();
                    let mut member = profile(owned_id, granted, held);
                    member.objects.insert(plain.id, crud(!granted));
                    input.profiles.insert(id, member);
                    profiles.push(id);
                }
            }
            let compiled = Compiled::compile(&input).unwrap();
            let ids = [owned_id, plain.id, system.id, Uuid::now_v7()];
            let mut callers = Vec::new();
            for profile in &profiles {
                for user_type in USER_TYPES {
                    callers.push(typed(principal(input.tenant, Some(*profile)), user_type));
                }
                for delegation in &profiles {
                    let mut delegated = principal(input.tenant, Some(*profile));
                    delegated.delegation = Some(core_identity_data::me::Delegation {
                        principal_id: Uuid::now_v7(),
                        profile_id: *delegation,
                    });
                    callers.push(delegated);
                }
            }
            let mut inactive = principal(input.tenant, Some(profiles[1]));
            inactive.status = "SUSPENDED".into();
            callers.push(inactive);
            callers.push(principal(input.tenant, Some(Uuid::now_v7())));
            callers.push(principal(TenantId::generate(), Some(profiles[1])));
            for caller in &callers {
                let batch = compiled.allowed_all(Subject::User(caller), &ids).unwrap();
                for (at, id) in ids.iter().enumerate() {
                    let one = Action::ALL.map(|action| {
                        compiled
                            .decide(Subject::User(caller), *id, action)
                            .is_ok_and(|decided| decided.allows())
                    });
                    assert_eq!(batch[at], one, "{scope:?} {caller:?} collection {at}");
                    held_by.push(one.iter().any(|allowed| *allowed));
                }
            }
        }
        assert!(held_by.iter().any(|allowed| *allowed) && held_by.iter().any(|allowed| !*allowed));
    }

    /// C1: every principal kind, grant state, action, scope, owner state and row: the lowered
    /// condition agrees with the concrete Cedar decision with the owner set.
    #[test]
    fn owner_lowering_equals_concrete_decision() {
        for scope in [OwnerScope::Portal, OwnerScope::All] {
            for reads in [true, false] {
                for held in [&[][..], &["VIEW_ALL_DATA"][..], &["MODIFY_ALL_DATA"][..]] {
                    for granted in [false, true] {
                        let (mut input, id) = owned(scope, reads, false);
                        let member = Uuid::now_v7();
                        input.profiles.insert(member, profile(id, granted, held));
                        let compiled = Compiled::compile(&input).unwrap();
                        for user_type in USER_TYPES {
                            let caller = typed(principal(input.tenant, Some(member)), user_type);
                            let subject = Subject::User(&caller);
                            for action in Action::ALL {
                                let decided = compiled.decide(subject, id, action).unwrap();
                                for row in [Some(caller.user_id), Some(Uuid::now_v7()), None] {
                                    let lowered = match &decided {
                                        Decision::Deny => false,
                                        Decision::All(_) => true,
                                        Decision::Conditions(condition) => {
                                            assert_eq!(condition.field, "createdBy");
                                            row == Some(condition.owner)
                                        }
                                    };
                                    assert_eq!(
                                        lowered,
                                        compiled.row_allowed(subject, id, action, row).unwrap(),
                                        "{scope:?} reads={reads} held={held:?} granted={granted} \
                                         {user_type} {action:?} {row:?}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// C1, R8: `CreateScope` follows R2 for each caller type.
    #[test]
    fn create_scope_follows_r2() {
        for (scope, user_type, held, expected) in [
            (OwnerScope::Portal, "PORTAL", &[][..], CreateScope::Owned),
            (
                OwnerScope::Portal,
                "PORTAL",
                &["MODIFY_ALL_DATA"][..],
                CreateScope::Owned,
            ),
            (OwnerScope::Portal, "INTERNAL", &[][..], CreateScope::Free),
            (OwnerScope::All, "PORTAL", &["MODIFY_ALL_DATA"][..], CreateScope::Owned),
            (OwnerScope::All, "INTERNAL", &[][..], CreateScope::Owned),
            (OwnerScope::All, "SERVICE", &[][..], CreateScope::Owned),
            (OwnerScope::All, "INTERNAL", &["MODIFY_ALL_DATA"][..], CreateScope::Free),
            (OwnerScope::All, "INTERNAL", &["VIEW_ALL_DATA"][..], CreateScope::Owned),
        ] {
            let (mut input, id) = owned(scope, true, false);
            let member = Uuid::now_v7();
            input.profiles.insert(member, profile(id, true, held));
            let compiled = Compiled::compile(&input).unwrap();
            let caller = typed(principal(input.tenant, Some(member)), user_type);
            assert_eq!(
                compiled.decide(Subject::User(&caller), id, Action::Create).unwrap(),
                Decision::All(expected),
                "{scope:?} {user_type} {held:?}"
            );
        }
    }

    /// Kn-dev spec p6/02 C7b: a custodian of an `ALL`-scoped collection (the install principal of
    /// the module whose package created it) reads, edits and creates every member's rows under its
    /// grants; another `SERVICE` profile with the same grants stays scoped.
    #[test]
    fn a_custodian_is_not_owner_scoped() {
        let (mut input, id) = owned(OwnerScope::All, true, false);
        let custodian = Uuid::now_v7();
        let other = Uuid::now_v7();
        input.collections[0].owner.as_mut().unwrap().custodians = BTreeSet::from([custodian]);
        input.profiles.insert(custodian, profile(id, true, &[]));
        input.profiles.insert(other, profile(id, true, &[]));
        let compiled = Compiled::compile(&input).unwrap();
        let member = Some(Uuid::now_v7());
        for (profile, user_type, scoped) in [
            (custodian, "SERVICE", false),
            (custodian, "INTERNAL", false),
            (custodian, PORTAL, true),
            (other, "SERVICE", true),
        ] {
            let caller = typed(principal(input.tenant, Some(profile)), user_type);
            for action in [Action::Read, Action::Edit, Action::Delete] {
                assert_eq!(
                    compiled
                        .row_allowed(Subject::User(&caller), id, action, member)
                        .unwrap(),
                    !scoped,
                    "{action:?} of a member's row, scoped {scoped}"
                );
            }
            assert_eq!(compiled.custodian_of(Subject::User(&caller), id), !scoped);
            let create = if scoped { CreateScope::Owned } else { CreateScope::Free };
            assert_eq!(
                compiled.decide(Subject::User(&caller), id, Action::Create).unwrap(),
                Decision::All(create)
            );
        }
    }

    /// C1: with no grant the run gives a deny with the owner forbid still a residual.
    #[test]
    fn no_grant_with_an_owner_residual_denies() {
        let (mut input, id) = owned(OwnerScope::All, true, false);
        let member = Uuid::now_v7();
        input.profiles.insert(member, profile(id, false, &[]));
        let compiled = Compiled::compile(&input).unwrap();
        let caller = principal(input.tenant, Some(member));
        assert_eq!(
            compiled.decide(Subject::User(&caller), id, Action::Read).unwrap(),
            Decision::Deny
        );
    }

    /// C1: a policy id is the [`PolicyId`], not an annotation, and any other residual is refused,
    /// so a nonconstant policy cannot yield an all-row scope.
    #[test]
    fn a_residual_with_any_other_policy_id_is_refused() {
        let (mut input, id) = owned(OwnerScope::All, true, false);
        let member = Uuid::now_v7();
        input.profiles.insert(member, profile(id, true, &[]));
        let mut compiled = Compiled::compile(&input).unwrap();
        let caller = principal(input.tenant, Some(member));
        let wanted = PolicyId::new(owner_policy(id, Action::Read));
        assert!(compiled.policies.policy(&wanted).is_some());
        assert!(matches!(
            compiled.decide(Subject::User(&caller), id, Action::Read).unwrap(),
            Decision::Conditions(_)
        ));
        let kind = compiled.resources[&id].clone();
        let other = Policy::from_json(
            Some(PolicyId::new("another")),
            json!({
                "effect": "forbid", "principal": {"op": "is", "entity_type": "User"},
                "action": {"op": "==", "entity": entity_ref("Action", "read")},
                "resource": {"op": "is", "entity_type": kind},
                "conditions": [{"kind": "when", "body": {"has": {"left": {"Var": "resource"}, "attr": "owner"}}},
                    {"kind": "when", "body": eq(attr(json!({"Var": "resource"}), "owner"), json!({"Var": "principal"}))}],
            }),
        )
        .unwrap();
        compiled.policies.add(other).unwrap();
        assert!(compiled.decide(Subject::User(&caller), id, Action::Read).is_err());
    }

    /// C7: the exemption is the catalog's `dataActions`, not a name.
    #[test]
    fn exemption_follows_data_actions() {
        let (mut input, id) = owned(OwnerScope::All, true, false);
        let (renamed, emptied) = (Uuid::now_v7(), Uuid::now_v7());
        input.catalog.push(CatalogEntry {
            name: "SEE_EVERYTHING".into(),
            platform_only: false,
            data_actions: BTreeSet::from([Action::Read]),
            copies: Vec::new(),
        });
        input.catalog[0].data_actions.clear();
        input.profiles.insert(renamed, profile(id, true, &["SEE_EVERYTHING"]));
        input.profiles.insert(emptied, profile(id, true, &["VIEW_ALL_DATA"]));
        let compiled = Compiled::compile(&input).unwrap();
        let (a, b) = (
            principal(input.tenant, Some(renamed)),
            principal(input.tenant, Some(emptied)),
        );
        assert!(matches!(
            compiled.decide(Subject::User(&a), id, Action::Read).unwrap(),
            Decision::All(_)
        ));
        assert!(matches!(
            compiled.decide(Subject::User(&b), id, Action::Read).unwrap(),
            Decision::Conditions(_)
        ));
    }

    /// C20: no portal write on a `config` collection, with a permission and a positive grant; a
    /// positive read grant still reads.
    #[test]
    fn portal_write_on_config_is_forbidden() {
        let mut input = basic();
        input.profiles.clear();
        let id = input.collections[0].id;
        input.collections[0].access.system = true;
        input.collections[0].config = true;
        let member = Uuid::now_v7();
        input.profiles.insert(member, profile(id, true, &[]));
        let compiled = Compiled::compile(&input).unwrap();
        let portal = typed(principal(input.tenant, Some(member)), "PORTAL");
        let internal = principal(input.tenant, Some(member));
        for action in [Action::Create, Action::Edit, Action::Delete] {
            assert_eq!(
                compiled.decide(Subject::User(&portal), id, action).unwrap(),
                Decision::Deny
            );
            assert!(compiled.decide(Subject::User(&internal), id, action).unwrap().allows());
        }
        assert!(
            compiled
                .decide(Subject::User(&portal), id, Action::Read)
                .unwrap()
                .allows()
        );
    }

    /// C20: an absent permission list does not reach a portal caller.
    /// Kn-dev spec p2/47 C3: the system permissions a profile holds are a fact of the compiled
    /// bundle, read for the seal override. Another profile, and none, hold nothing; a held
    /// permission is exactly the profile's own (no `MODIFY_ALL_DATA` reach).
    #[test]
    fn held_permissions_are_a_fact() {
        let mut input = basic();
        input.profiles.clear();
        input.catalog = ["VIEW_ALL_DATA", "MODIFY_ALL_DATA"]
            .into_iter()
            .map(|name| CatalogEntry {
                name: name.into(),
                platform_only: false,
                data_actions: BTreeSet::new(),
                copies: Vec::new(),
            })
            .collect();
        let (overrider, plain) = (Uuid::now_v7(), Uuid::now_v7());
        input.profiles.insert(
            overrider,
            ProfileInput {
                permissions: ["VIEW_ALL_DATA".to_owned()].into_iter().collect(),
                ..ProfileInput::default()
            },
        );
        input.profiles.insert(
            plain,
            ProfileInput {
                permissions: ["MODIFY_ALL_DATA".to_owned()].into_iter().collect(),
                ..ProfileInput::default()
            },
        );
        let compiled = Compiled::compile(&input).unwrap();
        assert!(compiled.held(overrider).contains("VIEW_ALL_DATA"));
        assert!(!compiled.held(overrider).contains("MODIFY_ALL_DATA"));
        assert!(!compiled.held(plain).contains("VIEW_ALL_DATA"));
        assert!(compiled.held(Uuid::now_v7()).is_empty());
    }

    #[test]
    fn portal_gets_no_absent_list_access() {
        let mut input = basic();
        input.profiles.clear();
        let id = input.collections[0].id;
        input.collections[0].access.system = true;
        let member = Uuid::now_v7();
        input.profiles.insert(member, ProfileInput::default());
        let compiled = Compiled::compile(&input).unwrap();
        let portal = typed(principal(input.tenant, Some(member)), "PORTAL");
        let internal = principal(input.tenant, Some(member));
        assert_eq!(
            compiled.decide(Subject::User(&portal), id, Action::Read).unwrap(),
            Decision::Deny
        );
        assert!(
            compiled
                .decide(Subject::User(&internal), id, Action::Read)
                .unwrap()
                .allows()
        );
    }

    /// The Guest decision: a bundle with `Guest` compiles strictly, the record permits apply to
    /// `User` only, and a guest is read and create on data collections alone (C9, C10, C15).
    #[test]
    fn guest_schema_validates_strictly() {
        let mut input = basic();
        input.profiles.clear();
        let open = input.collections[0].id;
        let scoped = collection(Uuid::now_v7(), false, false, None);
        let closed_reads = collection(Uuid::now_v7(), false, false, None);
        let system = collection(Uuid::now_v7(), true, false, None);
        let read_only = collection(Uuid::now_v7(), false, true, None);
        let ids = [scoped.id, closed_reads.id, system.id, read_only.id];
        input.collections.extend([scoped, closed_reads, system, read_only]);
        for (collection, reads) in input.collections[1..3].iter_mut().zip([true, false]) {
            collection.owner = Some(OwnerRule {
                field: "createdBy".into(),
                scope: OwnerScope::Portal,
                reads,
                ownerless_readable: false,
                custodians: BTreeSet::new(),
            });
        }
        let guest = Uuid::now_v7();
        let mut grants = ProfileInput::default();
        for id in std::iter::once(open).chain(ids) {
            grants.objects.insert(id, crud(true));
        }
        input.profiles.insert(guest, grants);
        input.guest_profile = Some(guest);
        let compiled = Compiled::compile(&input).unwrap();
        let can = |id, action| compiled.decide(Subject::Guest, id, action).unwrap().allows();
        assert!(can(open, Action::Read) && can(open, Action::Create));
        assert!(!can(open, Action::Edit) && !can(open, Action::Delete), "C15");
        assert!(!can(ids[0], Action::Read) && can(ids[0], Action::Create), "C9");
        assert!(can(ids[1], Action::Read), "reads open");
        assert!(!can(ids[2], Action::Read) && !can(ids[2], Action::Create), "C10");
        assert!(can(ids[3], Action::Read) && !can(ids[3], Action::Create), "read-only");
    }

    /// C12: a user holding the Guest profile is refused like an unknown profile.
    #[test]
    fn user_on_guest_profile_is_refused() {
        let mut input = basic();
        input.profiles.clear();
        let id = input.collections[0].id;
        let guest = Uuid::now_v7();
        input.profiles.insert(guest, profile(id, true, &[]));
        input.guest_profile = Some(guest);
        let compiled = Compiled::compile(&input).unwrap();
        let caller = principal(input.tenant, Some(guest));
        assert_eq!(
            compiled.decide(Subject::User(&caller), id, Action::Read).unwrap(),
            Decision::Deny
        );
    }

    /// C8: an unknown user type denies.
    #[test]
    fn unknown_user_type_denies() {
        let mut input = basic();
        let id = input.collections[0].id;
        let member = *input.profiles.keys().next().unwrap();
        input.profiles.get_mut(&member).unwrap().objects.insert(id, crud(true));
        let compiled = Compiled::compile(&input).unwrap();
        let caller = typed(principal(input.tenant, Some(member)), "ROBOT");
        assert_eq!(
            compiled.decide(Subject::User(&caller), id, Action::Read).unwrap(),
            Decision::Deny
        );
    }

    /// C17: an invalid owner configuration closes that collection alone, for everyone.
    #[test]
    fn invalid_owner_config_closes_only_that_collection() {
        let mut input = basic();
        input.profiles.clear();
        let closed = input.collections[0].id;
        input.collections[0].closed = true;
        let open = collection(Uuid::now_v7(), false, false, None);
        let open_id = open.id;
        input.collections.push(open);
        let member = Uuid::now_v7();
        let mut grants = profile(closed, true, &[]);
        grants.objects.insert(open_id, crud(true));
        input.profiles.insert(member, grants);
        let compiled = Compiled::compile(&input).unwrap();
        let mut caller = principal(input.tenant, Some(member));
        caller.platform_admin = true;
        for action in Action::ALL {
            assert_eq!(
                compiled.decide(Subject::User(&caller), closed, action).unwrap(),
                Decision::Deny
            );
            assert!(
                compiled
                    .decide(Subject::User(&caller), open_id, action)
                    .unwrap()
                    .allows()
            );
        }
    }

    /// Kn-dev spec p9/03 C4: the Cedar schema of a bundle is unchanged by the org tree. Reach is a
    /// row condition of the read scope, so there is no `OrgNode` entity, no node attribute on a
    /// principal or a resource, and no node action. The snapshot pins the whole schema.
    #[test]
    fn bundle_is_unchanged() {
        let schema = schema_json(["accounts".to_owned(), "notes".to_owned()].into_iter());
        let text = serde_json::to_string_pretty(&schema).unwrap();
        for word in ["OrgNode", "orgNode", "org_node", "reach"] {
            assert!(!text.contains(word), "the Cedar schema names {word}");
        }
        assert!(Schema::from_json_value(schema).is_ok(), "the schema is valid Cedar");
        insta::assert_snapshot!(text);
    }
}
