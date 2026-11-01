//! Inputs of the policy compiler: the same data `CerbosPolicySyncService.syncTenant` loads
//! (profiles with system/object/field permissions, active collections, custom rules), plus the
//! collection metadata Kelta Next generates the schema from (field types, owner scope).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    pub tenant_id: String,
    pub collections: Vec<Collection>,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub custom_rules: Vec<CustomRule>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: String,
    pub name: String,
    #[serde(default = "yes")]
    pub active: bool,
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub owner_field: Option<String>,
    #[serde(default)]
    pub owner_scope: OwnerScope,
    #[serde(default = "yes")]
    pub owner_scope_reads: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum OwnerScope {
    #[default]
    None,
    Portal,
    All,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub system_permissions: BTreeMap<String, bool>,
    /// collection id -> grants
    #[serde(default)]
    pub object_permissions: BTreeMap<String, ObjectPermission>,
    /// collection name -> field name -> visibility
    #[serde(default)]
    pub field_permissions: BTreeMap<String, BTreeMap<String, String>>,
}

impl Profile {
    pub fn has_system(&self, permission: &str) -> bool {
        self.system_permissions.get(permission).copied().unwrap_or(false)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectPermission {
    #[serde(default)]
    pub can_create: bool,
    #[serde(default)]
    pub can_read: bool,
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default)]
    pub can_delete: bool,
}

impl ObjectPermission {
    pub fn allows(&self, action: &str) -> bool {
        match action {
            "create" => self.can_create,
            "read" => self.can_read,
            "edit" => self.can_edit,
            "delete" => self.can_delete,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomRule {
    pub id: String,
    pub profile_id: String,
    pub collection_id: String,
    pub action: String,
    pub effect: String,
    /// `{expression}` (advanced editor) or `{field, operator, value}` (visual editor).
    #[serde(default)]
    pub condition: Option<Value>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

impl CustomRule {
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }
}

pub const CRUD: [&str; 4] = ["create", "read", "edit", "delete"];

impl Fixture {
    pub fn active_collections(&self) -> impl Iterator<Item = &Collection> {
        self.collections.iter().filter(|c| c.active)
    }

    /// `resolveCollectionRef`: collection id -> API name, falling back to the id.
    pub fn collection_ref(&self, collection_id: &str) -> String {
        self.active_collections()
            .find(|c| c.id == collection_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| collection_id.to_string())
    }

    pub fn collection_by_name(&self, name: &str) -> Option<&Collection> {
        self.active_collections().find(|c| c.name == name)
    }
}
