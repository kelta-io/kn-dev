//! Pure tenant record Cedar compiler (p2/14). No SQL, transport or request-side cache fill.
//!
//! Every identifier/value enters Cedar through typed JSON constructors. Metadata names map
//! injectively to resource type names; no record fields are exposed. `access::allowed` is
//! solely the unit-test oracle, never a runtime decision path in this compiler.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr as _;

use cedar_policy::{
    Authorizer, Context, Decision, Entities, Entity, EntityId, EntityTypeName, EntityUid, Policy, PolicyId, PolicySet,
    Request, RestrictedExpression, Schema, ValidationMode, Validator,
};
use core_identity_data::me::{MANAGE_TENANTS, Principal};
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

/// One authorization-relevant resolved collection identity and metadata.
#[derive(Clone, Debug)]
pub struct CollectionInput {
    /// Immutable collection identity.
    pub id: Uuid,
    /// Authorization metadata, read with the grants in one repeatable tenant snapshot.
    pub access: CollectionAccess,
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
}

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

fn entity_type(attributes: Value) -> Value {
    json!({"shape": {"type": "Record", "attributes": attributes}})
}

fn schema(resources: impl Iterator<Item = String>) -> Result<Schema, Refused> {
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
    }));
    user["memberOfTypes"] = json!(["Group"]);
    types.insert("User".into(), user);
    for name in &resources {
        types.insert(
            name.clone(),
            entity_type(json!({"tenant": {"type": "Entity", "name": "Tenant"}, "id": {"type": "String"}})),
        );
    }
    let mut actions: serde_json::Map<String, Value> = Action::ALL
        .into_iter()
        .map(|action| {
            (
                action.word().to_owned(),
                json!({"appliesTo": {"principalTypes": ["User"],
            "resourceTypes": resources, "context": {"type": "Record", "attributes": {}}}}),
            )
        })
        .collect();
    for action in [FIELD_READ, FIELD_WRITE] {
        actions.insert(
            action.to_owned(),
            json!({"appliesTo": {"principalTypes": ["User"],
            "resourceTypes": ["Field"], "context": {"type": "Record", "attributes": {}}}}),
        );
    }
    Schema::from_json_value(json!({"": {"entityTypes": types, "actions": actions}})).map_err(refuse)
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
    let holds = |name: &str| {
        if name == MANAGE_TENANTS {
            platform_admin
        } else {
            profile.permissions.contains(name)
        }
    };
    if collection.access.system {
        let list = if action == Action::Read {
            &collection.access.read_permission
        } else {
            &collection.access.write_permission
        };
        list.as_ref().is_none_or(|names| names.iter().any(|name| holds(name)))
    } else {
        catalog
            .iter()
            .any(|entry| holds(&entry.name) && entry.data_actions.contains(&action))
    }
}

fn fingerprint(
    input: &Input,
    collections: &[&CollectionInput],
    catalog: &[&CatalogEntry],
) -> Result<InputHash, Refused> {
    let profiles: Vec<Value> = input.profiles.iter().map(|(id, profile)| json!({
        "id": id, "permissions": profile.permissions,
        "objects": profile.objects.iter().map(|(id, crud)| json!({"id": id, "actions": crud.to_json()})).collect::<Vec<_>>(),
        "fieldGrants": profile.field_grants.iter().map(|(id, visibility)| json!({"id": id, "visibility": visibility.as_str()})).collect::<Vec<_>>(),
    })).collect();
    let collections: Vec<Value> = collections
        .iter()
        .map(|c| {
            json!({"id": c.id, "name": c.access.name,
        "system": c.access.system, "readOnly": c.access.read_only,
        "readPermission": c.access.read_permission, "writePermission": c.access.write_permission})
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
        "catalog": catalog, "collections": collections, "fields": input.fields}))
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
            let grant = json!({"||": {"left": contains(false),
                "right": and(attr(principal, "platformAdmin"), contains(true))}});
            let policy = Policy::from_json(
                Some(PolicyId::new(format!("record-{}", action.word()))),
                json!({
                    "effect": "permit", "principal": {"op": "All"},
                    "action": {"op": "==", "entity": entity_ref("Action", action.word())},
                    "resource": {"op": "All"}, "conditions": [{"kind": "when", "body": and(binding, grant)}],
                }),
            )
            .map_err(refuse)?;
            policies.add(policy).map_err(refuse)?;
        }
        field_policies(&mut policies, input)?;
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
            for action in Action::ALL {
                for admin in [false, true] {
                    let identities = collections
                        .iter()
                        .filter(|collection| {
                            let normal = grants_action(profile, &input.catalog, collection, action, false);
                            if admin {
                                !normal && grants_action(profile, &input.catalog, collection, action, true)
                            } else {
                                normal
                            }
                        })
                        .map(|collection| RestrictedExpression::new_string(collection.id.to_string()));
                    attributes.insert(
                        action_attribute(action, admin).to_owned(),
                        RestrictedExpression::new_set(identities),
                    );
                }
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
        for (id, kind) in &resources {
            let mut attributes = tenant_attr();
            attributes.insert("id".to_owned(), RestrictedExpression::new_string(id.to_string()));
            entities.push(Entity::new(uid(kind, id)?, attributes, Default::default()).map_err(refuse)?);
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
        })
    }

    /// The exact durable revision and complete input fingerprint.
    pub fn metadata(&self) -> MetadataVersion {
        self.metadata
    }

    /// Constructs a fully bound request from authenticated principal facts. No caller-selected
    /// profile, tenant or permission name is accepted; cached permission names are ignored.
    fn request(
        &self,
        principal: &Principal,
        collection: Uuid,
        action: Action,
    ) -> Result<Option<(Request, Entities)>, Refused> {
        let Some(profile) = principal.profile_id else {
            tracing::debug!(reason = "no-profile", "authorization request not built; denied");
            return Ok(None);
        };
        if principal.tenant_id != self.tenant || principal.status != "ACTIVE" || !self.profiles.contains(&profile) {
            tracing::debug!(
                reason = "principal-not-in-bundle",
                same_tenant = principal.tenant_id == self.tenant,
                active = principal.status == "ACTIVE",
                profile_known = self.profiles.contains(&profile),
                "authorization request not built; denied"
            );
            return Ok(None);
        }
        let Some(kind) = self.resources.get(&collection) else {
            tracing::debug!(
                reason = "collection-not-in-bundle",
                "authorization request not built; denied"
            );
            return Ok(None);
        };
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
            ]
            .into_iter()
            .collect(),
            Default::default(),
        )
        .map_err(refuse)?;
        // Constant policies reference only this authenticated profile, tenant and resource.
        // Grant sets contain collection identities as strings, so unrelated tenant entities
        // are unnecessary. Every copied entity was strictly validated at compilation.
        let required = |kind: &str, id: String| -> Result<Entity, Refused> {
            self.entities
                .get(&uid(kind, id)?)
                .cloned()
                .ok_or_else(|| refuse("missing bound request entity"))
        };
        let entities = Entities::from_entities(
            [
                required("Tenant", self.tenant.to_string())?,
                required("Profile", profile.to_string())?,
                required(kind, collection.to_string())?,
                user,
            ],
            Some(&self.schema),
        )
        .map_err(refuse)?;
        let request = Request::new(
            user_uid,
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
        let Some(profile) = principal.profile_id else {
            return Ok(false);
        };
        if principal.tenant_id != self.tenant || !self.profiles.contains(&profile) {
            return Ok(false);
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
            ]
            .into_iter()
            .collect(),
            Default::default(),
        )
        .map_err(refuse)?;
        let required = |kind: &str, id: String| -> Result<Entity, Refused> {
            self.entities
                .get(&uid(kind, id)?)
                .cloned()
                .ok_or_else(|| refuse("missing bound request entity"))
        };
        let entities = Entities::from_entities(
            [
                required("Tenant", self.tenant.to_string())?,
                required("Profile", profile.to_string())?,
                required("Field", field.to_string())?,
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
        Ok(response.decision() == Decision::Allow)
    }

    /// Direct Cedar decision; any diagnostic error denies through an error result, including
    /// an apparent Allow caused by Cedar skipping an erroring policy.
    pub fn allowed(&self, principal: &Principal, collection: Uuid, action: Action) -> Result<bool, Refused> {
        let Some((request, entities)) = self.request(principal, collection, action)? else {
            return Ok(false);
        };
        let response = Authorizer::new().is_authorized(&request, &self.policies, &entities);
        if let Some(error) = response.diagnostics().errors().next() {
            return Err(refuse(error));
        }
        Ok(response.decision() == Decision::Allow)
    }

    /// Constant partial evaluation seam for ReadScope. All current inputs are known before
    /// the query. Residuals and diagnostic errors never become an all-row scope.
    pub fn read_allowed(&self, principal: &Principal, collection: Uuid) -> Result<bool, Refused> {
        let Some((request, entities)) = self.request(principal, collection, Action::Read)? else {
            return Ok(false);
        };
        let response = Authorizer::new().is_authorized_partial(&request, &self.policies, &entities);
        if response.nontrivial_residuals().next().is_some() || response.definitely_errored().next().is_some() {
            return Err(refuse("nonconstant or erroring read policy"));
        }
        let response = response.concretize();
        if let Some(error) = response.diagnostics().errors().next() {
            return Err(refuse(error));
        }
        Ok(response.decision() == Decision::Allow)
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
            email: "member@example.test".into(),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            profile_id: profile,
            profile_name: None,
            display_name: "Member".into(),
            system_permissions: BTreeMap::new(),
            platform_admin: false,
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
            },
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
                7,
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
        let (request, _) = compiled.request(&principal, collection, Action::Read).unwrap().unwrap();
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
}
