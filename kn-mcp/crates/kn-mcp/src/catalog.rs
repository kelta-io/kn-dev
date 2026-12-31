//! The tool catalog (kn-dev spec p5/14 C11, C12; p5/15 C2–C4): built per request from the
//! caller's view. [`crate::parts`] reads the parts a call needs with the call's delegated token
//! (the collections core lists, `GET /api/me/permissions` and, for a config reader (the meet holds
//! `VIEW_SETUP`), `GET /api/admin/config/types`; kn-dev spec p8/37 R1, R2) or takes them from the
//! process's [`crate::cache`]; [`Catalog::from_parts`] turns them into the seven record tools, each
//! `collection` argument an `enum` of the user collections that tool may act on for this caller,
//! and the eight config tools, each type argument an `enum` of the served `readable` or `writable`
//! flags. A listing, and a refusal, always rests on parts read for it (p8/37 R8, R10).
//!
//! Kn-dev spec p8/06 R6: the read tools (`list_records`, `get_record`, `describe_collection`) also
//! name each system collection the agent may read: one whose `readPermission` the meet holds (the
//! read-only set included) and that kn-mcp's generated grant reads (its manifest's
//! `permissions.delegated.objects`). The write tools stay user collections only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use serde_json::{Map, Value, json};

use crate::config_schema;
use crate::describe::{Checked, Definition};
use crate::parts::{Entry, Index, Schemas};
use crate::servers::Address;

/// The record tools (spec p5/14 C12), in the order `tools/list` answers them.
pub const RECORD_TOOL_NAMES: [&str; 7] = [
    LIST_COLLECTIONS,
    DESCRIBE_COLLECTION,
    LIST_RECORDS,
    GET_RECORD,
    CREATE_RECORD,
    UPDATE_RECORD,
    DELETE_RECORD,
];

/// The config tools (spec p5/15 C3), in the order `tools/list` answers them.
pub const CONFIG_TOOL_NAMES: [&str; 8] = [
    LIST_CONFIG_TYPES,
    DESCRIBE_CONFIG_TYPE,
    LIST_CONFIG_ITEMS,
    GET_CONFIG_ITEM,
    PLAN_CONFIG,
    APPLY_CONFIG,
    EXPORT_CONFIG,
    SEED_RECORDS,
];

/// Every tool this binary may list, in the order `tools/list` answers them: the record tools,
/// then the config tools. A later slice appends its own table here.
pub const TOOL_NAMES: [&str; 15] = [
    LIST_COLLECTIONS,
    DESCRIBE_COLLECTION,
    LIST_RECORDS,
    GET_RECORD,
    CREATE_RECORD,
    UPDATE_RECORD,
    DELETE_RECORD,
    LIST_CONFIG_TYPES,
    DESCRIBE_CONFIG_TYPE,
    LIST_CONFIG_ITEMS,
    GET_CONFIG_ITEM,
    PLAN_CONFIG,
    APPLY_CONFIG,
    EXPORT_CONFIG,
    SEED_RECORDS,
];

/// `list_collections`.
pub const LIST_COLLECTIONS: &str = "list_collections";
/// `describe_collection`.
pub const DESCRIBE_COLLECTION: &str = "describe_collection";
/// `list_records`.
pub const LIST_RECORDS: &str = "list_records";
/// `get_record`.
pub const GET_RECORD: &str = "get_record";
/// `create_record`.
pub const CREATE_RECORD: &str = "create_record";
/// `update_record`.
pub const UPDATE_RECORD: &str = "update_record";
/// `delete_record`.
pub const DELETE_RECORD: &str = "delete_record";
/// `list_config_types`.
pub const LIST_CONFIG_TYPES: &str = "list_config_types";
/// `describe_config_type`.
pub const DESCRIBE_CONFIG_TYPE: &str = "describe_config_type";
/// `list_config_items`.
pub const LIST_CONFIG_ITEMS: &str = "list_config_items";
/// `get_config_item`.
pub const GET_CONFIG_ITEM: &str = "get_config_item";
/// `plan_config`.
pub const PLAN_CONFIG: &str = "plan_config";
/// `apply_config`.
pub const APPLY_CONFIG: &str = "apply_config";
/// `export_config`.
pub const EXPORT_CONFIG: &str = "export_config";
/// `seed_records`.
pub const SEED_RECORDS: &str = "seed_records";

/// The system permission of a config reader (spec p5/15 Terms).
pub const VIEW_SETUP: &str = "VIEW_SETUP";
/// The system permission a config writer also holds (spec p5/15 Terms).
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";

/// The default of the module setting `max-seed-records` (spec p5/15 C13).
pub const DEFAULT_MAX_SEED_RECORDS: usize = 200;
/// The default of the module setting `max-listed-collection-names` (kn-dev spec p8/37 C5).
pub const DEFAULT_MAX_LISTED_COLLECTION_NAMES: usize = 60;

/// The install's catalog bounds (module settings, spec p5/14 C17, p5/15 C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `max-collections`.
    pub max_collections: usize,
    /// `max-seed-records`.
    pub max_seed_records: usize,
    /// `max-listed-collection-names` (kn-dev spec p8/37 R23).
    pub max_listed_collection_names: usize,
    /// The address the call came to (kn-dev spec p8/41 R17), not a module setting.
    pub address: Address,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_collections: 500,
            max_seed_records: DEFAULT_MAX_SEED_RECORDS,
            max_listed_collection_names: DEFAULT_MAX_LISTED_COLLECTION_NAMES,
            address: Address::User,
        }
    }
}

/// One config type of `GET /api/admin/config/types`, with the caller's two flags (spec p5/15 C6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigType {
    /// Its name (the resource `id`).
    pub name: String,
    /// `readable`: the caller may read its items.
    pub readable: bool,
    /// `writable`: the caller may plan and apply its items.
    pub writable: bool,
}

impl ConfigType {
    /// The types of a `config-types` document; `None` when it is not one.
    pub fn list(document: &Value) -> Option<Vec<Self>> {
        let Value::Array(data) = document.get("data")? else {
            return None;
        };
        Some(
            data.iter()
                .filter_map(|resource| {
                    let name = resource.get("id").and_then(Value::as_str)?.to_owned();
                    let flag = |key: &str| {
                        resource
                            .pointer(&format!("/attributes/{key}"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    };
                    Some(Self {
                        readable: flag("readable"),
                        writable: flag("writable"),
                        name,
                    })
                })
                .collect(),
        )
    }
}

/// Whether `permissions` (the `principal-permissions` attributes) holds system permission `name`.
pub fn holds(permissions: &Value, name: &str) -> bool {
    permissions
        .get("systemPermissions")
        .and_then(|system| system.get(name))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// kn-protocol `generated/system-collection-agents.json` (spec p8/04 R7, R8): each system
/// collection's `agent` and `readPermission`.
pub const SYSTEM_COLLECTION_AGENTS: &str = include_str!("../agent/system-collection-agents.json");

/// A system collection tagged `agent.read: true`.
struct AgentReadable {
    /// Its `readPermission`, an any-of list; empty when the collection needs none.
    needs: Vec<String>,
    /// The user address's read tools name it (kn-dev spec p8/41 R17): it holds data (`kind`), or
    /// anyone may read it. Configuration and logs are the admin address's.
    everyday: bool,
}

/// The system collections tagged `agent.read: true`, by name.
static AGENT_READABLE: LazyLock<BTreeMap<String, AgentReadable>> = LazyLock::new(|| {
    let Ok(doc) = serde_json::from_str::<Value>(SYSTEM_COLLECTION_AGENTS) else {
        return BTreeMap::new();
    };
    doc.get("collections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|c| c.pointer("/agent/read").and_then(Value::as_bool) == Some(true))
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?.to_owned();
            let needs: Vec<String> = c
                .get("readPermission")
                .and_then(Value::as_array)
                .map(|names| {
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let everyday =
                needs.is_empty() || c.get("kind").and_then(Value::as_str) == Some("data");
            Some((name, AgentReadable { needs, everyday }))
        })
        .collect()
});

/// The system collections kn-mcp's delegated grant reads (its manifest's
/// `permissions.delegated.objects` with `read`, written by kn-protocol `scripts/agent-grant.mjs`).
static GRANT_READS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let Ok(manifest) = serde_json::from_slice::<Value>(crate::package::MANIFEST) else {
        return Vec::new();
    };
    manifest
        .pointer("/permissions/delegated/objects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|o| {
            o.get("actions")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|x| x == "read"))
        })
        .filter_map(|o| {
            o.get("collection")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
});

/// Whether the agent may read system collection `name` for this caller (spec p8/06 R6): it is
/// tagged `agent.read`, the grant reads it, and the meet holds a member of its `readPermission`
/// (`systemPermissions` or `readOnlySystemPermissions`), or it needs none.
pub fn agent_readable(name: &str, permissions: &Value) -> bool {
    let Some(AgentReadable { needs, .. }) = AGENT_READABLE.get(name) else {
        return false;
    };
    if !GRANT_READS.iter().any(|c| c == name) {
        return false;
    }
    let held = |member: &str, permission: &str| {
        permissions
            .get(member)
            .and_then(|set| set.get(permission))
            .and_then(Value::as_bool)
            == Some(true)
    };
    needs.is_empty()
        || needs
            .iter()
            .any(|p| held("systemPermissions", p) || held("readOnlySystemPermissions", p))
}

/// Whether `address`'s read tools reach the agent-readable system collection `name` (kn-dev spec
/// p8/41 R17).
pub fn on_address(name: &str, address: Address) -> bool {
    address == Address::Admin
        || AGENT_READABLE
            .get(name)
            .is_some_and(|readable| readable.everyday)
}

/// The system collections the agent writes as records (kn-dev spec p8/25 R16): tagged
/// `agent.write: direct` and granted the action by the manifest. A config type is `direct` too,
/// but the grant holds only its `read`, so the record tools never write one. `reports` is the one
/// config type granted more (p11/02 R43): a person's own reports are theirs to write, and core
/// refuses a workspace one here, which goes through the config tools.
pub fn agent_writes(name: &str, action: &str) -> bool {
    AGENT_DIRECT.contains(name)
        && GRANT_ACTIONS
            .get(name)
            .is_some_and(|actions| actions.contains(action))
}

static AGENT_DIRECT: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(SYSTEM_COLLECTION_AGENTS)
        .ok()
        .and_then(|doc| doc.get("collections").and_then(Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter(|c| c.pointer("/agent/write").and_then(Value::as_str) == Some("direct"))
        .filter_map(|c| c.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect()
});

/// Each granted system collection's actions.
static GRANT_ACTIONS: LazyLock<BTreeMap<String, BTreeSet<String>>> = LazyLock::new(|| {
    let Ok(manifest) = serde_json::from_slice::<Value>(crate::package::MANIFEST) else {
        return BTreeMap::new();
    };
    manifest
        .pointer("/permissions/delegated/objects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let name = o.get("collection").and_then(Value::as_str)?.to_owned();
            let actions = o
                .get("actions")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|a| a.as_str().map(str::to_owned))
                .collect();
            Some((name, actions))
        })
        .collect()
});

/// The page size of the definitions read (C11).
pub const DEFINITIONS_PAGE_SIZE: usize = 200;

/// The record actions a caller has on a collection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    /// `canRead`.
    pub read: bool,
    /// `canCreate`.
    pub create: bool,
    /// `canEdit`.
    pub edit: bool,
    /// `canDelete`.
    pub delete: bool,
}

impl Actions {
    /// Every action: what a client reads for a collection `objectPermissions` does not list
    /// (`principal-permissions.v1`). Core decides each call again, so this only shapes the enums.
    pub const ALL: Self = Self {
        read: true,
        create: true,
        edit: true,
        delete: true,
    };

    fn of(entry: Option<&Value>) -> Self {
        let Some(entry) = entry else {
            return Self::ALL;
        };
        let flag = |key: &str| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
        Self {
            read: flag("canRead"),
            create: flag("canCreate"),
            edit: flag("canEdit"),
            delete: flag("canDelete"),
        }
    }

    /// The action names, in `read`, `create`, `edit`, `delete` order.
    pub fn names(self) -> Vec<&'static str> {
        [
            (self.read, "read"),
            (self.create, "create"),
            (self.edit, "edit"),
            (self.delete, "delete"),
        ]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect()
    }
}

/// One collection of the caller's view.
#[derive(Clone, Debug, PartialEq)]
pub struct Collection {
    /// Its name: the record API's path segment and resource type.
    pub name: String,
    /// Its label.
    pub display_name: Option<String>,
    /// Its schema's `description`.
    pub description: Option<String>,
    /// A system collection.
    pub system: bool,
    /// A system collection the agent may read for this caller (spec p8/06 R6): it is in the read
    /// tools' enums. Always false for a user collection.
    pub agent_read: bool,
    /// Its JSON Schema in the caller's view (`collection-type-schema.v1`); `null` when the call
    /// read no definition of it.
    pub schema: Arc<Value>,
    /// `schemaHash`.
    pub schema_hash: Option<String>,
    /// The caller's actions on it.
    pub actions: Actions,
}

impl Collection {
    /// The resource type of relationship `field`: the `x-kn-ref.type` of a by-id reference
    /// property, else `None` (not a relationship of this collection).
    pub fn relationship_type(&self, field: &str) -> Option<&str> {
        let reference = self
            .schema
            .pointer(&format!("/properties/{}/x-kn-ref", escape(field)))?;
        if reference
            .get("by")
            .and_then(Value::as_str)
            .is_some_and(|by| by != "id")
        {
            return None;
        }
        reference.get("type").and_then(Value::as_str)
    }
}

impl Collection {
    /// The collections this one's by-id references name (kn-dev spec p8/37 R3).
    pub fn reference_targets(&self) -> impl Iterator<Item = &str> {
        self.schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|properties| properties.keys())
            .filter_map(|field| self.relationship_type(field))
    }
}

/// JSON pointer escaping of one reference token (RFC 6901).
fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// The caller's catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    collections: Vec<Collection>,
    truncated: bool,
    /// The meet holds `VIEW_SETUP`.
    reader: bool,
    /// The meet holds `VIEW_SETUP` and `CUSTOMIZE_APPLICATION`.
    writer: bool,
    /// The served config types, for a reader whose types read answered.
    config_types: Option<Arc<Vec<ConfigType>>>,
    max_seed_records: usize,
    max_listed_names: usize,
    address: Address,
    /// The system permissions the meet holds (`systemPermissions`), by name (spec p5/16 C10).
    system: Vec<String>,
    /// The `principal-permissions` attributes as served: the operation tools' gates read them
    /// (spec p8/05 C4).
    permissions: Arc<Value>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            collections: Vec::new(),
            truncated: false,
            reader: false,
            writer: false,
            config_types: None,
            max_seed_records: DEFAULT_MAX_SEED_RECORDS,
            max_listed_names: DEFAULT_MAX_LISTED_COLLECTION_NAMES,
            address: Address::User,
            system: Vec::new(),
            permissions: Arc::default(),
        }
    }
}

impl Catalog {
    /// The catalog of whole `definitions` (`collection-definitions` resources) and the caller's
    /// `permissions` (the `principal-permissions` attributes), keeping the first `max_collections`
    /// by name: [`Catalog::from_parts`] with every definition known.
    pub fn of(definitions: &[Value], permissions: &Value, max_collections: usize) -> Self {
        let schemas: Schemas = definitions
            .iter()
            .filter_map(|resource| {
                let schema = resource.pointer("/attributes/schema").cloned();
                Some((
                    Entry::of(resource)?.name,
                    Arc::new(schema.unwrap_or(Value::Null)),
                ))
            })
            .collect();
        let entries = definitions.iter().filter_map(Entry::of).collect();
        let mut catalog = Self::from_parts(
            &Index::of(entries, max_collections),
            Arc::new(permissions.clone()),
        );
        catalog.define(&schemas);
        catalog
    }

    /// The catalog of the collections core lists and the caller's `permissions`: what every tool's
    /// listing and admission need (kn-dev spec p8/37 R2). `truncated` when core listed more than
    /// the install's bound.
    pub fn from_parts(index: &Index, permissions: Arc<Value>) -> Self {
        let objects = permissions.get("objectPermissions");
        let collections = index
            .entries
            .iter()
            .map(|entry| {
                let actions = Actions::of(objects.and_then(|objects| objects.get(&entry.name)));
                Collection {
                    agent_read: entry.system
                        && actions.read
                        && agent_readable(&entry.name, &permissions),
                    name: entry.name.clone(),
                    display_name: entry.display_name.clone(),
                    description: entry.description.clone(),
                    system: entry.system,
                    schema: Arc::default(),
                    schema_hash: entry.schema_hash.clone(),
                    actions,
                }
            })
            .collect();
        let mut system: Vec<String> = permissions
            .get("systemPermissions")
            .and_then(Value::as_object)
            .map(|held| {
                held.iter()
                    .filter(|(_, value)| value.as_bool() == Some(true))
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default();
        system.sort();
        Self {
            collections,
            truncated: index.truncated,
            reader: holds(&permissions, VIEW_SETUP),
            writer: holds(&permissions, VIEW_SETUP) && holds(&permissions, CUSTOMIZE_APPLICATION),
            config_types: None,
            max_seed_records: DEFAULT_MAX_SEED_RECORDS,
            max_listed_names: DEFAULT_MAX_LISTED_COLLECTION_NAMES,
            address: Address::User,
            system,
            permissions,
        }
    }

    /// Gives this catalog's collections the schemas `schemas` holds of them (kn-dev spec p8/37
    /// R2, R3).
    pub fn define(&mut self, schemas: &Schemas) {
        for collection in &mut self.collections {
            if let Some(schema) = schemas.get(&collection.name) {
                collection.schema = schema.clone();
            }
        }
    }

    /// This catalog with the served config types, for a config reader whose types read answered.
    #[must_use]
    pub fn with_types(mut self, types: Option<Arc<Vec<ConfigType>>>) -> Self {
        self.config_types = types.filter(|_| self.reader);
        self
    }

    /// This catalog with the install's bounds.
    #[must_use]
    pub fn with_bounds(mut self, limits: Limits) -> Self {
        self.max_seed_records = limits.max_seed_records;
        self.max_listed_names = limits.max_listed_collection_names;
        self.address = limits.address;
        self
    }

    /// The address the call came to.
    pub fn address(&self) -> Address {
        self.address
    }

    /// Whether the read tools reach system collection `c` here (spec p8/06 R6; kn-dev spec p8/41
    /// R17).
    fn agent_reads(&self, c: &Collection) -> bool {
        c.agent_read && on_address(&c.name, self.address)
    }

    /// Whether the caller's view (the two-sided meet of `/api/me/permissions`) holds system
    /// permission `name` (spec p5/16 C10).
    pub fn holds_system(&self, name: &str) -> bool {
        self.system
            .binary_search_by(|held| held.as_str().cmp(name))
            .is_ok()
    }

    /// The caller's `principal-permissions` attributes, as served (spec p8/05 C4).
    pub fn permissions(&self) -> &Value {
        &self.permissions
    }

    /// The meet holds `VIEW_SETUP`: the caller reads config types (spec p5/15 C2).
    pub fn reads_config(&self) -> bool {
        self.reader
    }

    /// The served config types, when this caller is a config reader whose types read answered.
    pub fn config_types(&self) -> Option<&[ConfigType]> {
        self.config_types.as_ref().map(|types| types.as_slice())
    }

    /// The install's `max-seed-records`.
    pub fn max_seed_records(&self) -> usize {
        self.max_seed_records
    }

    /// The config types the caller may read (`readable: true`), as served.
    pub fn readable_types(&self) -> Vec<&str> {
        self.config_types()
            .unwrap_or_default()
            .iter()
            .filter(|t| t.readable)
            .map(|t| t.name.as_str())
            .collect()
    }

    /// The config types the caller may write (`writable: true`), as served; none for a caller
    /// who is not a config writer.
    pub fn writable_types(&self) -> Vec<&str> {
        if !self.writer {
            return Vec::new();
        }
        self.config_types()
            .unwrap_or_default()
            .iter()
            .filter(|t| t.writable)
            .map(|t| t.name.as_str())
            .collect()
    }

    /// Every collection of the view, by name.
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    /// Whether `max_collections` cut the view.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The user collection `name`, when the view has it.
    pub fn collection(&self, name: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.name == name)
    }

    /// The collections an action of `tool` may name, by name: the user collections of its action
    /// (C11) and, for a read tool, the system collections the agent may read (spec p8/06 R6).
    /// `create_record` and `update_record` name the system collections the agent writes
    /// ([`agent_writes`], kn-dev spec p8/25 R16). `seed_records` names `create_record`'s user
    /// collections (spec p5/15 C12).
    pub fn enum_of(&self, tool: &str) -> Vec<&str> {
        let seeding = tool == SEED_RECORDS;
        let allowed = |c: &Collection, tool: &str| match tool {
            CREATE_RECORD => {
                c.actions.create && (!c.system || (!seeding && agent_writes(&c.name, "create")))
            }
            UPDATE_RECORD => c.actions.edit && (!c.system || agent_writes(&c.name, "edit")),
            DELETE_RECORD => !c.system && c.actions.delete,
            LIST_RECORDS | GET_RECORD | DESCRIBE_COLLECTION => {
                c.actions.read && (!c.system || self.agent_reads(c))
            }
            _ => !c.system && c.actions.read,
        };
        let tool = if seeding { CREATE_RECORD } else { tool };
        self.collections
            .iter()
            .filter(|c| allowed(c, tool))
            .map(|c| c.name.as_str())
            .collect()
    }

    /// `tools/list`'s `tools` (spec p5/14 C12, p5/15 C2): every tool of [`TOOL_NAMES`] this
    /// caller may call, leaving out one whose enum would be empty.
    pub fn definitions(&self) -> impl Iterator<Item = Definition> + '_ {
        TOOL_NAMES.iter().filter_map(|name| self.definition(name))
    }

    /// The definition of `tool` for this caller, `None` for an unknown name or a tool whose enum
    /// is empty.
    pub fn definition(&self, tool: &str) -> Option<Definition> {
        let (title, description, annotations) = describe(tool)?;
        let head = json!({
            "name": tool,
            "title": title,
            "description": description,
            "annotations": annotations,
        });
        Some(Definition::fixed(head, self.checked(tool)?))
    }

    /// This catalog at `address`.
    #[cfg(test)]
    pub(crate) fn at(mut self, address: Address) -> Self {
        self.address = address;
        self
    }

    /// Every tool with the whole schema it is checked against.
    #[cfg(test)]
    pub(crate) fn tools(&self) -> Vec<Value> {
        self.definitions().map(|d| d.whole()).collect()
    }

    /// `tool` with the whole schema it is checked against.
    #[cfg(test)]
    pub(crate) fn tool(&self, tool: &str) -> Option<Value> {
        self.definition(tool).map(|d| d.whole())
    }

    /// The schema a call of `tool` is checked against (kn-dev spec p8/41 R6): the packaged
    /// contract of a write of configuration with the caller's types, else [`Self::input_schema`].
    pub fn checked(&self, tool: &str) -> Option<Checked> {
        if ![PLAN_CONFIG, APPLY_CONFIG, EXPORT_CONFIG].contains(&tool) {
            return self.input_schema(tool).map(Checked::own);
        }
        self.config_types.as_ref()?;
        if !self.writer {
            return None;
        }
        if tool == EXPORT_CONFIG {
            let contract = config_schema::export_input().clone();
            return Some(Checked::packaged(contract, Value::Null));
        }
        let writable = self.writable_types();
        if writable.is_empty() {
            return None;
        }
        let contract = if tool == PLAN_CONFIG {
            config_schema::plan_input()
        } else {
            config_schema::apply_input()
        };
        Some(Checked::packaged(
            contract.clone(),
            config_schema::type_enums(&writable),
        ))
    }

    /// The `inputSchema` of `tool` (JSON Schema 2020-12, `additionalProperties: false`), for a
    /// tool that has no packaged contract.
    fn input_schema(&self, tool: &str) -> Option<Value> {
        if CONFIG_TOOL_NAMES.contains(&tool) {
            return self.config_input_schema(tool);
        }
        if tool == LIST_COLLECTIONS {
            return Some(json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "includeSystem": {
                        "type": "boolean",
                        "description": "Also list the system collections the caller may read; agentRead says whether list_records, get_record and describe_collection reach each one."
                    },
                    "search": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 100,
                        "description": "Only the collections whose name or label holds this text, in any case."
                    }
                }
            }));
        }
        let names = self.enum_of(tool);
        if names.is_empty() {
            return None;
        }
        let collection = json!({
            "type": "string",
            "enum": names,
            "description": "The collection's name."
        });
        let id = json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 512,
            "description": "The record's id (a UUID)."
        });
        let strings = |description: &str| {
            json!({
                "type": "array",
                "items": {"type": "string", "minLength": 1},
                "description": description
            })
        };
        let fields = strings("Field names to return (a sparse fieldset of the collection).");
        let include = strings("Relationship paths to include, e.g. createdBy.");
        let attributes = json!({
            "type": "object",
            "description": "Field values by name. The collection's schema (describe_collection, or the resource kn://collections/{name}) names every field; a reference is a relationship, never an attribute."
        });
        let relationships = json!({
            "type": "object",
            "additionalProperties": {
                "type": ["string", "object", "null"],
                "pattern": "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
            },
            "description": "Reference fields by name: the target record's id, or null to clear it. The collection's schema marks each with x-kn-ref. A reference whose target collection varies (record-entries' record) takes {\"type\": <collection>, \"id\": <id>}."
        });
        let mut properties = Map::new();
        properties.insert("collection".into(), collection);
        let mut required = vec!["collection"];
        let mut min_properties = None;
        match tool {
            DESCRIBE_COLLECTION => {
                properties.insert(
                    "detail".into(),
                    json!({
                        "type": "string",
                        "enum": ["compact", "full"],
                        "default": "compact",
                        "description": "compact (the default): the JSON Schema and each type's operators. full: the platform's whole document, with fields, picklists, validation rules and the collection's own settings."
                    }),
                );
            }
            LIST_RECORDS => {
                properties.insert(
                    "filter".into(),
                    json!({
                        "type": "object",
                        "description": "Conditions by field: {field: value} for equality, {field: {operator: value}} for another operator of the record API (eq, neq, gt, gte, lt, lte, in, isnull, contains, starts, ends, icontains, ...). An array value is joined with commas (for in)."
                    }),
                );
                properties.insert(
                    "sort".into(),
                    strings("Field names to sort by; a leading - sorts descending."),
                );
                properties.insert("fields".into(), fields);
                properties.insert("include".into(), include);
                properties.insert(
                    "page".into(),
                    json!({
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "number": {"type": "integer", "minimum": 1},
                            "size": {"type": "integer", "minimum": 1}
                        }
                    }),
                );
            }
            GET_RECORD => {
                properties.insert(
                    "id".into(),
                    json!({
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 512,
                        "description": "The record's id (a UUID), or the value of its display field."
                    }),
                );
                properties.insert("fields".into(), fields);
                properties.insert("include".into(), include);
                required.push("id");
            }
            CREATE_RECORD => {
                properties.insert("attributes".into(), attributes);
                properties.insert("relationships".into(), relationships);
                required.push("attributes");
            }
            UPDATE_RECORD => {
                properties.insert("id".into(), id);
                properties.insert("attributes".into(), attributes);
                properties.insert("relationships".into(), relationships);
                required.push("id");
                // At least one of `attributes` and `relationships` (C12).
                min_properties = Some(3);
            }
            DELETE_RECORD => {
                properties.insert("id".into(), id);
                required.push("id");
            }
            _ => return None,
        }
        let mut schema = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": properties,
            "required": required,
        });
        if let Some(min) = min_properties {
            schema["minProperties"] = json!(min);
        }
        Some(schema)
    }

    /// The `inputSchema` of config tool `tool` (spec p5/15 C2–C4, C12), `None` when this caller
    /// may not call it: no config tool for a caller who is not a config reader or whose types read
    /// failed, no write tool for a reader who is not a writer, and none whose enum is empty.
    fn config_input_schema(&self, tool: &str) -> Option<Value> {
        self.config_types.as_ref()?;
        let closed = |properties: Value, required: &[&str]| {
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": properties,
                "required": required,
            })
        };
        let readable = || {
            let names = self.readable_types();
            (!names.is_empty()).then(|| {
                json!({
                    "type": "string",
                    "enum": names,
                    "description": "The config type's name (list_config_types names them)."
                })
            })
        };
        let key = json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 8192,
            "description": "The item's natural key: its key fields joined by the type's naturalKeySeparator (list_config_types), never an id."
        });
        match tool {
            LIST_CONFIG_TYPES => Some(closed(json!({}), &[])),
            DESCRIBE_CONFIG_TYPE => Some(closed(json!({"type": readable()?}), &["type"])),
            LIST_CONFIG_ITEMS => Some(closed(
                json!({
                    "type": readable()?,
                    "key": key,
                    "provenance": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Only items of this provenance: core, module:<id>, tenant or platform."
                    },
                    "inTree": {
                        "type": "boolean",
                        "description": "Only items in (true) or out of (false) the exported tree."
                    },
                    "page": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "number": {"type": "integer", "minimum": 1},
                            "size": {"type": "integer", "minimum": 1}
                        }
                    }
                }),
                &["type"],
            )),
            GET_CONFIG_ITEM => Some(closed(
                json!({"type": readable()?, "key": key}),
                &["type", "key"],
            )),
            SEED_RECORDS => {
                if !self.writer {
                    return None;
                }
                let names = self.enum_of(SEED_RECORDS);
                if names.is_empty() {
                    return None;
                }
                Some(closed(
                    json!({
                        "collection": {
                            "type": "string",
                            "enum": names,
                            "description": "The collection to create the records in."
                        },
                        "records": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": self.max_seed_records,
                            "items": {"type": "object"},
                            "description": "The records' attributes, created in this order. A reference field named in references holds the target's natural key value instead of an id."
                        },
                        "references": {
                            "type": "object",
                            "additionalProperties": {
                                "type": "string",
                                "pattern": "^[a-z][a-z0-9_]*\\.[A-Za-z_][A-Za-z0-9_]*$"
                            },
                            "description": "Reference fields by name, each <collection>.<keyField>: the record of that collection whose keyField equals the value in each record. Every value is resolved before anything is written."
                        }
                    }),
                    &["collection", "records"],
                ))
            }
            _ => None,
        }
    }

    /// Kn-dev spec p8/37 R23: `tool` as `tools/list` answers it. A `collection` argument whose
    /// enum names more than `max-listed-collection-names` of this caller's collections becomes a
    /// string whose description says where the names are; a call is still checked against the
    /// enum of [`Self::input_schema`].
    #[must_use]
    pub fn listed(&self, mut tool: Value) -> Value {
        let long = tool
            .pointer("/inputSchema/properties/collection/enum")
            .and_then(Value::as_array)
            .is_some_and(|names| {
                names.len() > self.max_listed_names
                    && names.iter().all(|name| {
                        name.as_str()
                            .is_some_and(|name| self.collection(name).is_some())
                    })
            });
        if long
            && let Some(collection) = tool
                .pointer_mut("/inputSchema/properties/collection")
                .and_then(Value::as_object_mut)
        {
            collection.remove("enum");
            let said = collection
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("The collection's name.");
            let said = format!("{said} list_collections names the ones you may use.");
            collection.insert("description".to_owned(), Value::String(said));
        }
        tool
    }

    /// The `list_collections` answer (C12), also the resource `kn://collections` (C15); with
    /// `search`, only the collections whose name or label holds it, in any case (kn-dev spec
    /// p8/41 R21).
    pub fn list_collections(&self, include_system: bool, search: Option<&str>) -> Value {
        let search = search.map(str::to_lowercase);
        let found = |text: Option<&str>| {
            search
                .as_deref()
                .is_none_or(|search| text.is_some_and(|t| t.to_lowercase().contains(search)))
        };
        let collections: Vec<Value> = self
            .collections
            .iter()
            .filter(|c| include_system || !c.system)
            // Kn-dev spec p8/37 R5a: core's index names every active collection; one the caller
            // may do nothing with is not theirs to know of.
            .filter(|c| !c.actions.names().is_empty())
            .filter(|c| found(Some(&c.name)) || found(c.display_name.as_deref()))
            .map(|c| {
                let mut entry = json!({
                    "name": c.name,
                    "displayName": c.display_name,
                    "description": c.description,
                    "system": c.system,
                    "schemaHash": c.schema_hash,
                    "actions": c.actions.names(),
                });
                // Spec p8/06 R6: whether the read tools name it.
                if c.system {
                    entry["agentRead"] = json!(self.agent_reads(c));
                }
                entry
            })
            .collect();
        json!({"collections": collections, "truncated": self.truncated})
    }
}

/// A `list_collections` answer cut to each collection's `name`, `displayName` and `system`, with
/// `shortened: true` (kn-dev spec p8/41 R21).
pub fn shorten(answer: &mut Value) {
    if let Some(collections) = answer.get_mut("collections").and_then(Value::as_array_mut) {
        for collection in collections.iter_mut().filter_map(Value::as_object_mut) {
            collection.retain(|key, _| ["name", "displayName", "system"].contains(&key.as_str()));
        }
    }
    answer["shortened"] = json!(true);
}

/// A tool's title, description and annotations (C12; `openWorldHint: false` on all, and an
/// explicit `destructiveHint` on every tool that is not read-only, since MCP defaults it to
/// `true`).
fn describe(tool: &str) -> Option<(&'static str, &'static str, Value)> {
    let read_only = json!({"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false});
    Some(match tool {
        LIST_COLLECTIONS => (
            "List collections",
            "Lists the collections you can read: name, label, description, whether it is a system collection (and, for one, agentRead: whether the read tools reach it), its schema hash and your actions on it. search finds one by its name or label; a very long list has names and labels only (shortened: true).",
            read_only,
        ),
        DESCRIBE_COLLECTION => (
            "Describe a collection",
            "Answers a collection as you see it: its JSON Schema (every field you may read, x-kn-type, x-kn-ref for references, readOnly, required), the filter operators of each field type and its related lists. detail: full answers the platform's whole document.",
            read_only,
        ),
        LIST_RECORDS => (
            "List records",
            "Lists a collection's records as a JSON:API document, with filters, sort, sparse fields, includes and pages. Read the collection's schema first: describe_collection or the resource kn://collections/{name}.",
            read_only,
        ),
        GET_RECORD => (
            "Get a record",
            "Reads one record by its id or the value of its display field, as a JSON:API document.",
            read_only,
        ),
        CREATE_RECORD => (
            "Create a record",
            "Creates a record as you. The collection's schema names every field; references are relationships (a record id), never attributes.",
            json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}),
        ),
        UPDATE_RECORD => (
            "Update a record",
            "Changes a record's attributes or relationships as you; give at least one of them. The collection's schema names every field; references are relationships.",
            json!({"readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false}),
        ),
        DELETE_RECORD => (
            "Delete a record",
            "Deletes a record as you. A second delete of the same record is not found.",
            json!({"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}),
        ),
        LIST_CONFIG_TYPES => (
            "List config types",
            "Lists the tenant's config types as the server serves them: each one's naturalKey, naturalKeySeparator, displayField, readOnly, and whether you may read (readable) and write (writable) it. An item is named by its natural key, never by an id. The guides are kn://docs/configuration and the other kn://docs/* resources.",
            read_only,
        ),
        DESCRIBE_CONFIG_TYPE => (
            "Describe a config type",
            "Answers a config type's definition: its item JSON Schema, natural key and references. Read it before you write items of the type; it is also the resource kn://config-types/{type}.",
            read_only,
        ),
        LIST_CONFIG_ITEMS => (
            "List config items",
            "Lists a config type's items as a JSON:API document: each item's key, content, provenance and flags. Filter by natural key, provenance or inTree; follow links.next for the next page.",
            read_only,
        ),
        GET_CONFIG_ITEM => (
            "Get a config item",
            "Reads one config item by its natural key (the key fields joined by the type's naturalKeySeparator). Its content is the item form plan_config takes back. A missing or deleted item is CONFIG_ITEM_NOT_FOUND.",
            read_only,
        ),
        PLAN_CONFIG => (
            "Plan a configuration change",
            "Plans a change and writes nothing: the items form (items and deletes, each item an item form with its configType), a tree as files, or a bundle. Read describe_config_type first. The plan lists every step, which are destructive, and which are unwritable and why. The plan checks views and fields against its end state (a view over a collection the same plan creates passes) and refuses with every problem at its item's pointer. Show the person the steps before you apply, then call apply_config with the plan's digest. See kn://docs/configuration.",
            read_only,
        ),
        APPLY_CONFIG => (
            "Apply a configuration plan",
            "Applies exactly a plan you showed the person: send the same request as plan_config plus planDigest (its digest), touchesAdministrators (its flag) and allowDestructive only when the person agreed to the destructive steps. A destructive plan needs the person's approval: the error DESTRUCTIVE_NEEDS_SESSION carries the kelta approve command to ask them to run. The same digest twice is PLAN_STALE.",
            json!({"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}),
        ),
        EXPORT_CONFIG => (
            "Export configuration",
            "Exports the tenant's configuration as files: roots (items by type and natural key) with a closure, or the whole tree when roots is left out. The files plan back as the files form of plan_config. A large tree is better selected by roots.",
            read_only,
        ),
        SEED_RECORDS => (
            "Seed records",
            "Creates up to the install's maximum records of one collection, in order, as you. A reference field named in references holds the target record's natural key value; every value is resolved before anything is written. It stops at the first failure and says which records were created. Not atomic.",
            json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}),
        ),
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use crate::metrics::Metrics;
    use crate::parts::{Bounds, DEFINITION_FIELDS, Definitions as _, Needs, Source};
    use crate::platform::{Api, ApiCall, ApiError};
    use std::sync::Arc;

    impl Catalog {
        /// This catalog with a served types document's.
        pub(crate) fn with_config_types(self, document: &Value) -> Self {
            self.with_types(ConfigType::list(document).map(Arc::new))
        }
    }

    pub(crate) fn bounds() -> Bounds {
        Bounds {
            catalog: Limits::default(),
            automation: crate::automation::Limits::default(),
        }
    }

    /// The catalog of the parts `needs` names.
    async fn read(api: &dyn Api, needs: Needs) -> Catalog {
        let metrics = Metrics::global();
        Source::new(api, bounds(), crate::tree::Reach::ROOT, &metrics)
            .read(needs, None)
            .await
            .unwrap()
            .catalog
    }

    const TYPES: Needs = Needs {
        config_types: true,
        ..Needs::INDEX
    };

    /// The counting allocator of [`catalog_read_peak_is_bounded`]: kn-mcp's unit test binary
    /// allocates through it. nextest runs each test in its own process, so the counts a test reads
    /// are its own.
    pub(crate) mod alloc_probe {
        use std::alloc::System;

        use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

        #[global_allocator]
        static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

        /// Bytes live now.
        pub(super) fn live() -> usize {
            let stats = GLOBAL.stats();
            stats
                .bytes_allocated
                .saturating_sub(stats.bytes_deallocated)
        }

        /// A region: what was allocated from its start, growth by `realloc` included.
        pub(crate) fn region() -> Region<'static, System> {
            Region::new(GLOBAL)
        }
    }

    /// A platform whose definitions pages are already decoded: [`Api::send`] hands each over by
    /// move, so what the read allocates is the read's own.
    struct Decoded(std::sync::Mutex<Vec<Value>>);

    impl Api for Decoded {
        fn send<'a>(
            &'a self,
            _call: ApiCall,
        ) -> futures::future::BoxFuture<'a, Result<Value, ApiError>> {
            let page = self.0.lock().unwrap().pop().unwrap_or(json!({"data": []}));
            Box::pin(async move { Ok(page) })
        }
    }

    /// Kn-dev spec p8/21 R10: one copy of a page. Over the 75-collection fixture, everything
    /// a definitions read allocates beyond the decoded page it is handed (and so its peak above
    /// the decoded size) stays under a quarter of that size; a clone of the page would double it.
    #[test]
    fn catalog_read_peak_is_bounded() {
        let fields = |n: usize| {
            let mut properties = Map::new();
            for i in 0..12 {
                properties.insert(
                    format!("field_{n}_{i}"),
                    json!({"type": "string", "maxLength": 255, "x-kn-type": "TEXT", "title": format!("Field {i} of collection {n}")}),
                );
            }
            json!({"type": "object", "properties": properties, "required": [format!("field_{n}_0")]})
        };
        let rows: Vec<Value> = (0..75)
            .map(|n| definition(&format!("collection_{n}"), false, fields(n)))
            .collect();
        let text = serde_json::to_string(&json!({"data": rows, "links": {}})).unwrap();
        let before = alloc_probe::live();
        let page: Value = serde_json::from_str(&text).unwrap();
        let decoded = alloc_probe::live().saturating_sub(before);
        drop(text);
        assert!(
            decoded > 100_000,
            "the fixture is a real page: {decoded} bytes"
        );
        let api = Decoded(std::sync::Mutex::new(vec![page]));
        let region = alloc_probe::region();
        let metrics = Metrics::global();
        let source = Source::new(&api, bounds(), crate::tree::Reach::ROOT, &metrics);
        let definitions = futures::executor::block_on(source.schemas(None)).unwrap();
        let change = region.change();
        assert_eq!(definitions.len(), 75);
        let grown =
            change.bytes_allocated + usize::try_from(change.bytes_reallocated.max(0)).unwrap();
        eprintln!("p8/21 R10: decoded page {decoded} bytes, read allocated {grown} bytes more");
        assert!(
            grown * 4 <= decoded,
            "peak {} bytes over a decoded page of {decoded}: more than 1.25x",
            decoded + grown
        );
    }

    pub(crate) fn definition(name: &str, system: bool, schema: Value) -> Value {
        json!({
            "type": "collection-definitions",
            "id": name,
            "attributes": {
                "name": name,
                "displayName": name.to_uppercase(),
                "systemCollection": system,
                "schema": schema,
                "schemaHash": "0".repeat(64),
            }
        })
    }

    fn permissions(entries: &[(&str, [bool; 4])]) -> Value {
        let mut objects = Map::new();
        for (name, [create, read, edit, delete]) in entries {
            objects.insert(
                (*name).to_owned(),
                json!({"canCreate": create, "canRead": read, "canEdit": edit, "canDelete": delete}),
            );
        }
        json!({"systemPermissions": {}, "objectPermissions": objects, "fieldPermissions": {}})
    }

    fn enum_names(catalog: &Catalog, tool: &str) -> Vec<String> {
        catalog
            .tool(tool)
            .and_then(|t| {
                t.pointer("/inputSchema/properties/collection/enum")
                    .cloned()
            })
            .map(|e| serde_json::from_value(e).unwrap())
            .unwrap_or_default()
    }

    /// C11: each tool's enum is the user collections of its action; system ones are in none.
    #[test]
    fn enums_follow_object_permissions() {
        let definitions = [
            definition("orders", false, json!({})),
            definition("notes", false, json!({})),
            definition("users", true, json!({})),
        ];
        let catalog = Catalog::of(
            &definitions,
            &permissions(&[
                ("orders", [true, true, true, true]),
                ("notes", [false, true, false, false]),
                ("users", [true, true, true, true]),
            ]),
            500,
        );
        assert_eq!(enum_names(&catalog, LIST_RECORDS), ["notes", "orders"]);
        assert_eq!(
            enum_names(&catalog, DESCRIBE_COLLECTION),
            ["notes", "orders"]
        );
        assert_eq!(enum_names(&catalog, CREATE_RECORD), ["orders"]);
        assert_eq!(enum_names(&catalog, UPDATE_RECORD), ["orders"]);
        assert_eq!(enum_names(&catalog, DELETE_RECORD), ["orders"]);
        let listed = catalog.list_collections(false, None);
        assert_eq!(listed["collections"].as_array().unwrap().len(), 2);
        assert_eq!(
            listed["collections"][0]["actions"],
            json!(["read"]),
            "{listed}"
        );
        let with_system = catalog.list_collections(true, None);
        assert_eq!(with_system["collections"].as_array().unwrap().len(), 3);
    }

    /// C11: a tool whose enum would be empty is left out; `list_collections` always stays.
    #[test]
    fn empty_enum_drops_the_tool() {
        let catalog = Catalog::of(
            &[definition("notes", false, json!({}))],
            &permissions(&[("notes", [false, true, false, false])]),
            500,
        );
        let names: Vec<String> = catalog
            .tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                LIST_COLLECTIONS,
                DESCRIBE_COLLECTION,
                LIST_RECORDS,
                GET_RECORD
            ]
        );
        let empty = Catalog::of(&[], &permissions(&[]), 500);
        let names: Vec<String> = empty
            .tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, [LIST_COLLECTIONS]);
    }

    // ---------------------------------------------------------------------------------------
    // Config tools (spec p5/15 C2–C4)
    // ---------------------------------------------------------------------------------------

    use crate::tools::tests::Fake;
    use std::collections::BTreeSet;

    fn system(entries: &[&str]) -> Value {
        let mut system = Map::new();
        for name in entries {
            system.insert((*name).to_owned(), json!(true));
        }
        json!({"systemPermissions": system, "objectPermissions": {}, "fieldPermissions": {}})
    }

    pub(crate) fn types_document(entries: &[(&str, bool, bool)]) -> Value {
        let data: Vec<Value> = entries
            .iter()
            .map(|(name, readable, writable)| {
                json!({"type": "config-types", "id": name, "attributes": {
                    "naturalKey": ["name"], "naturalKeySeparator": ".", "readOnly": false,
                    "readable": readable, "writable": writable
                }})
            })
            .collect();
        json!({"data": data})
    }

    /// A config writer's catalog over `notes` and three types.
    pub(crate) fn writer_catalog() -> Catalog {
        Catalog::of(
            &[definition("notes", false, json!({}))],
            &system(&[VIEW_SETUP, CUSTOMIZE_APPLICATION]),
            500,
        )
        .with_config_types(&types_document(&[
            ("global-picklists", true, true),
            ("flows", true, true),
            ("auth-methods", true, false),
            ("profile-system-permissions", false, false),
        ]))
        .at(Address::Admin)
    }

    /// Kn-dev spec p8/17 R7: `plan_config`'s, `show_view`'s and `show_record`'s descriptions say
    /// the plan checks views and fields.
    #[test]
    fn descriptions_name_the_plan_checks() {
        let catalog = writer_catalog();
        let mut tools = catalog.tools();
        tools.extend(crate::view::tools(&catalog, None));
        for name in [
            PLAN_CONFIG,
            crate::view::SHOW_VIEW,
            crate::view::SHOW_RECORD,
        ] {
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{name} not listed"));
            let description = tool["description"].as_str().unwrap();
            assert!(
                description.contains("the plan checks views and fields")
                    || description.contains("The plan checks views and fields"),
                "{name}: {description}"
            );
        }
    }

    fn names(catalog: &Catalog) -> Vec<String> {
        catalog
            .tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn at(catalog: &Catalog, tool: &str, pointer: &str) -> Vec<String> {
        catalog
            .tool(tool)
            .and_then(|t| t.pointer(&format!("/inputSchema{pointer}")).cloned())
            .map(|e| serde_json::from_value(e).unwrap())
            .unwrap_or_default()
    }

    /// The answers of a catalog read: one definitions page, the permissions, then the types.
    fn reads(permissions: Value, types: Result<Value, ApiError>) -> Fake {
        let fake = Fake::new(Vec::new());
        fake.answer_at(
            "collection-definitions",
            Ok(json!({"data": [definition("notes", false, json!({}))]})),
        );
        fake.answer_at(
            "me/permissions",
            Ok(json!({"data": {"type": "principal-permissions", "attributes": permissions}})),
        );
        fake.answer_at("admin/config/types", types);
        fake
    }

    /// C2: a caller without `VIEW_SETUP` lists the record tools only and the catalog reads no
    /// types; with it, the four read tools.
    #[tokio::test]
    async fn config_tools_need_view_setup() {
        let fake = reads(system(&[CUSTOMIZE_APPLICATION]), Ok(types_document(&[])));
        let catalog = read(&fake, TYPES).await;
        assert_eq!(fake.requests.lock().unwrap().len(), 2, "no types read");
        for name in CONFIG_TOOL_NAMES {
            assert!(!names(&catalog).contains(&name.to_owned()), "{name}");
        }
        let fake = reads(
            system(&[VIEW_SETUP]),
            Ok(types_document(&[("global-picklists", true, true)])),
        );
        let catalog = read(&fake, TYPES).await;
        let listed = names(&catalog);
        for name in [
            LIST_CONFIG_TYPES,
            DESCRIBE_CONFIG_TYPE,
            LIST_CONFIG_ITEMS,
            GET_CONFIG_ITEM,
        ] {
            assert!(listed.contains(&name.to_owned()), "{name}: {listed:?}");
        }
        assert!(listed.contains(&LIST_RECORDS.to_owned()));
    }

    /// C2: the four write tools need `CUSTOMIZE_APPLICATION` too; a reader's write enum is empty
    /// even where the server says `writable`.
    #[test]
    fn write_tools_need_customize_application() {
        let reader = Catalog::of(
            &[definition("notes", false, json!({}))],
            &system(&[VIEW_SETUP]),
            500,
        )
        .with_config_types(&types_document(&[("global-picklists", true, true)]));
        let listed = names(&reader);
        for name in [PLAN_CONFIG, APPLY_CONFIG, EXPORT_CONFIG, SEED_RECORDS] {
            assert!(!listed.contains(&name.to_owned()), "{name}");
            assert!(reader.tool(name).is_none());
        }
        assert!(reader.writable_types().is_empty());
        let listed = names(&writer_catalog());
        for name in CONFIG_TOOL_NAMES {
            assert!(listed.contains(&name.to_owned()), "{name}: {listed:?}");
        }
        assert_eq!(
            listed,
            TOOL_NAMES
                .iter()
                .map(|n| (*n).to_owned())
                .collect::<Vec<_>>(),
            "the record tools, then the config tools"
        );
        // CUSTOMIZE_APPLICATION without VIEW_SETUP is no reader at all.
        let neither = Catalog::of(&[], &system(&[CUSTOMIZE_APPLICATION]), 500)
            .with_config_types(&types_document(&[("flows", true, true)]));
        assert!(neither.config_types().is_none());
    }

    /// C2, C6: the read enums are the served `readable` flags, the write enums the `writable`
    /// ones; a tool whose enum would be empty is left out.
    #[test]
    fn enums_are_the_served_flags() {
        let catalog = writer_catalog();
        let readable = ["global-picklists", "flows", "auth-methods"];
        for tool in [DESCRIBE_CONFIG_TYPE, LIST_CONFIG_ITEMS, GET_CONFIG_ITEM] {
            assert_eq!(
                at(&catalog, tool, "/properties/type/enum"),
                readable,
                "{tool}"
            );
        }
        for tool in [PLAN_CONFIG, APPLY_CONFIG] {
            assert_eq!(
                at(
                    &catalog,
                    tool,
                    "/properties/items/items/properties/configType/enum"
                ),
                ["global-picklists", "flows"],
                "{tool}"
            );
            assert_eq!(
                at(
                    &catalog,
                    tool,
                    "/properties/deletes/items/properties/type/enum"
                ),
                ["global-picklists", "flows"],
                "{tool}"
            );
        }
        assert_eq!(
            at(&catalog, SEED_RECORDS, "/properties/collection/enum"),
            ["notes"]
        );
        let nothing = Catalog::of(&[], &system(&[VIEW_SETUP, CUSTOMIZE_APPLICATION]), 500)
            .with_config_types(&types_document(&[("auth-methods", false, false)]));
        assert_eq!(
            names(&nothing),
            [LIST_COLLECTIONS, LIST_CONFIG_TYPES, EXPORT_CONFIG]
        );
    }

    /// C2: a failed types read drops the config tools for the request and keeps the record
    /// tools; the read is counted as an error.
    #[tokio::test]
    async fn a_types_failure_keeps_the_record_tools() {
        for failure in [
            Err(ApiError::Timeout),
            Err(ApiError::Api {
                status: http::StatusCode::INTERNAL_SERVER_ERROR,
                errors: Vec::new(),
            }),
            Ok(json!({"data": {"not": "a list"}})),
        ] {
            let fake = reads(system(&[VIEW_SETUP, CUSTOMIZE_APPLICATION]), failure);
            let catalog = read(&fake, TYPES).await;
            assert!(catalog.config_types().is_none());
            assert_eq!(
                names(&catalog),
                RECORD_TOOL_NAMES
                    .iter()
                    .map(|n| (*n).to_owned())
                    .collect::<Vec<_>>()
            );
        }
    }

    /// C2: the types read is one `GET /api/admin/config/types` with no query parameter.
    #[tokio::test]
    async fn types_read_sends_no_query() {
        let fake = reads(
            system(&[VIEW_SETUP]),
            Ok(types_document(&[("flows", true, false)])),
        );
        read(&fake, TYPES).await;
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2].method, http::Method::GET);
        assert_eq!(sent[2].segments, ["admin", "config", "types"]);
        assert!(sent[2].query.is_empty());
        assert!(sent[2].body.is_none());
    }

    /// C11: the definitions read asks for the attributes the catalog reads and no others, so a
    /// tenant's `fields` and `relatedLists` (about two thirds of a definition) never reach kn-mcp
    /// on the per-request path.
    #[tokio::test]
    async fn definitions_read_asks_for_the_catalog_attributes_only() {
        let fake = reads(system(&[]), Ok(types_document(&[])));
        read(&fake, Needs::WHOLE).await;
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["collection-definitions"]);
        assert_eq!(
            sent[0].query,
            [
                ("page[size]".to_owned(), "200".to_owned()),
                ("page[number]".to_owned(), "1".to_owned()),
                (
                    "fields[collection-definitions]".to_owned(),
                    crate::parts::SUMMARY_FIELDS.to_owned()
                ),
            ]
        );
        assert!(sent.iter().any(|call| call.query.contains(&(
            "fields[collection-definitions]".to_owned(),
            DEFINITION_FIELDS.to_owned()
        ))));
    }

    /// C11: a definition cut to the parts' fieldsets builds the same catalog as the whole one, so
    /// they leave out nothing [`Catalog::of`] reads.
    #[test]
    fn the_fieldset_keeps_what_the_catalog_reads() {
        let schema = json!({"description": "Notes", "properties": {
            "owner": {"type": "string", "x-kn-ref": {"type": "users", "by": "id"}}}});
        let mut whole = definition("notes", false, schema);
        let attributes = whole["attributes"].as_object_mut().unwrap();
        attributes.insert("fields".to_owned(), json!([{"name": "owner"}]));
        attributes.insert("relatedLists".to_owned(), json!([]));
        attributes.insert("displayField".to_owned(), json!("owner"));
        let mut sparse = whole.clone();
        let kept: Vec<&str> = crate::parts::SUMMARY_FIELDS.split(',').collect();
        sparse["attributes"]
            .as_object_mut()
            .unwrap()
            .retain(|key, _| kept.contains(&key.as_str()));
        let permissions = permissions(&[("notes", [true, true, true, true])]);
        assert_eq!(
            Catalog::of(&[sparse], &permissions, 500),
            Catalog::of(&[whole], &permissions, 500)
        );
    }

    /// C1, C2: an install still on 1.0.0 holds no setup grant on the delegation side, so the
    /// meet has no `VIEW_SETUP` (whatever the person holds) and the catalog is the record tools.
    #[tokio::test]
    async fn an_older_install_lists_no_config_tool() {
        let meet = json!({"systemPermissions": {"VIEW_SETUP": false, "CUSTOMIZE_APPLICATION": false, "KN_MCP__USE": true}});
        let fake = reads(meet, Ok(types_document(&[("flows", true, true)])));
        let catalog = read(&fake, TYPES).await;
        assert_eq!(fake.requests.lock().unwrap().len(), 2);
        assert_eq!(
            names(&catalog),
            RECORD_TOOL_NAMES
                .iter()
                .map(|n| (*n).to_owned())
                .collect::<Vec<_>>()
        );
    }

    /// C3: titles, descriptions and annotations of the eight tools; every input schema closed.
    #[test]
    fn config_annotations() {
        let catalog = writer_catalog();
        let tool = |name: &str| catalog.tool(name).unwrap();
        for name in CONFIG_TOOL_NAMES {
            let t = tool(name);
            assert_eq!(t["annotations"]["openWorldHint"], json!(false), "{name}");
            assert!(
                t["title"].is_string() && t["description"].is_string(),
                "{name}"
            );
            assert_eq!(t["inputSchema"]["type"], "object", "{name}");
            assert_eq!(
                t["inputSchema"]["additionalProperties"],
                json!(false),
                "{name}"
            );
        }
        for name in [
            LIST_CONFIG_TYPES,
            DESCRIBE_CONFIG_TYPE,
            LIST_CONFIG_ITEMS,
            GET_CONFIG_ITEM,
            PLAN_CONFIG,
            EXPORT_CONFIG,
        ] {
            assert_eq!(
                tool(name)["annotations"]["readOnlyHint"],
                json!(true),
                "{name}"
            );
            assert_eq!(
                tool(name)["annotations"]["idempotentHint"],
                json!(true),
                "{name}"
            );
        }
        let apply = tool(APPLY_CONFIG);
        assert_eq!(
            apply["annotations"],
            json!({"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false})
        );
        let seed = tool(SEED_RECORDS);
        assert_eq!(
            seed["annotations"],
            json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false})
        );
        let plan = tool(PLAN_CONFIG)["description"]
            .as_str()
            .unwrap()
            .to_owned();
        for phrase in [
            "describe_config_type",
            "apply_config",
            "digest",
            "kn://docs/configuration",
        ] {
            assert!(plan.contains(phrase), "{phrase}");
        }
        assert!(
            tool(APPLY_CONFIG)["description"]
                .as_str()
                .unwrap()
                .contains("kelta approve")
        );
        assert!(
            tool(LIST_CONFIG_TYPES)["description"]
                .as_str()
                .unwrap()
                .contains("natural key")
        );
        assert_eq!(
            tool(GET_CONFIG_ITEM)["inputSchema"]["required"],
            json!(["type", "key"])
        );
    }

    /// C4, kn-dev spec p8/41 R6: a write schema's references are all to its own `$defs`, it holds
    /// no top-level combinator, and it keeps the contract's members.
    #[test]
    fn write_schemas_are_self_contained() {
        fn refs(value: &Value, out: &mut BTreeSet<String>) {
            match value {
                Value::Object(members) => {
                    if let Some(Value::String(to)) = members.get("$ref") {
                        out.insert(to.clone());
                    }
                    members.values().for_each(|value| refs(value, out));
                }
                Value::Array(items) => items.iter().for_each(|item| refs(item, out)),
                _ => {}
            }
        }
        let catalog = writer_catalog();
        for name in [PLAN_CONFIG, APPLY_CONFIG, EXPORT_CONFIG] {
            let schema = catalog.tool(name).unwrap()["inputSchema"].clone();
            let mut to = BTreeSet::new();
            refs(&schema, &mut to);
            for to in to {
                let pointer = to
                    .strip_prefix('#')
                    .unwrap_or_else(|| panic!("{name}: {to}"));
                assert!(pointer.starts_with("/$defs/"), "{name}: {to}");
                assert!(schema.pointer(pointer).is_some(), "{name}: {to}");
            }
            for keyword in config_schema::TOP_LEVEL_COMBINATORS {
                assert!(schema.get(keyword).is_none(), "{name}: {keyword}");
            }
            assert!(
                jsonschema::draft202012::options().build(&schema).is_ok(),
                "{name}"
            );
        }
        let plan = catalog.tool(PLAN_CONFIG).unwrap()["inputSchema"].clone();
        let members: BTreeSet<&str> = plan["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            members,
            BTreeSet::from(["bundle", "deletes", "environment", "files", "items", "mode"])
        );
        let part = |argument: &str| {
            let checked = catalog.checked(PLAN_CONFIG).unwrap();
            crate::describe::answer(PLAN_CONFIG, &checked, Some(argument)).unwrap()["schema"].take()
        };
        assert_eq!(part("/mode")["enum"], json!(["full", "merge"]));
        assert!(part("/bundle/manifest/name")["pattern"].is_string());
        let apply = catalog.tool(APPLY_CONFIG).unwrap()["inputSchema"].clone();
        assert_eq!(apply["required"], json!(["planDigest"]));
        for member in ["planDigest", "allowDestructive", "touchesAdministrators"] {
            assert!(apply["properties"].get(member).is_some(), "{member}");
        }
    }

    /// kn-protocol's own verdict on `attributes` as `$defs/<name>` of `config-plan.v1` (or
    /// `config-export.v1`), its `$ref`s resolved from the embedded files.
    fn protocol_verdict(file: &str, name: &str, attributes: &Value) -> bool {
        struct Files;
        impl jsonschema::Retrieve for Files {
            fn retrieve(
                &self,
                uri: &jsonschema::Uri<String>,
            ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
                let text = match uri.as_str().trim_end_matches('#').rsplit('/').next() {
                    Some("config-plan.v1.schema.json") => config_schema::PLAN_SCHEMA,
                    Some("bundle.v1.schema.json") => config_schema::BUNDLE_SCHEMA,
                    Some("config-export.v1.schema.json") => config_schema::EXPORT_SCHEMA,
                    // Only a sandbox refresh plan's answer names it (kn-dev spec p6/03 C11).
                    Some("sandbox.v1.schema.json") => {
                        include_str!("../schemas/sandbox.v1.schema.json")
                    }
                    // Only the export's request document names it; no request attribute does.
                    Some("document.schema.json") => r#"{"$defs": {"jsonapi": {}}}"#,
                    _ => return Err("no other schema".into()),
                };
                Ok(serde_json::from_str(text)?)
            }
        }
        let base = format!("https://schemas.kelta.io/kn-protocol/schemas/config/{file}");
        let schema = json!({"$ref": format!("{base}#/$defs/{name}")});
        jsonschema::draft202012::options()
            .with_retriever(Files)
            .build(&schema)
            .unwrap()
            .is_valid(attributes)
    }

    /// kn-mcp's verdict: the published schema, then its own form check.
    fn mcp_verdict(tool: &str, attributes: &Value) -> bool {
        let (schema, form) = match tool {
            PLAN_CONFIG => (
                config_schema::plan_input(),
                config_schema::plan_form_problem(attributes),
            ),
            APPLY_CONFIG => (
                config_schema::apply_input(),
                config_schema::plan_form_problem(attributes),
            ),
            _ => (
                config_schema::export_input(),
                config_schema::export_form_problem(attributes),
            ),
        };
        schema.problems(attributes).is_empty() && form.is_none()
    }

    /// C4: the dereferenced schema plus kn-mcp's form check give kn-protocol's verdict on the
    /// p5/20 items-form vectors (kn-protocol `scripts/config-plan.test.mjs`) and the request
    /// vectors beside them.
    #[test]
    fn write_schemas_validate_like_the_protocols() {
        let h = "a".repeat(64);
        let file = json!({"path": "collections/k~acc.json", "content": "{}\n"});
        let entry = json!({"configType": "global-picklists", "content": {"name": "priority"}});
        let reference = json!({"type": "global-picklists", "key": "old"});
        let manifest = json!({"formatVersion": 1, "name": "starter", "version": "1.0.0", "title": "Starter", "requires": {}});
        let plans = [
            (json!({"files": [file], "mode": "full"}), true),
            (json!({"files": [file], "tenantId": h}), false),
            (json!({"files": [file], "mode": "skip"}), false),
            (json!({"items": [entry]}), true),
            (json!({"deletes": [reference]}), true),
            (
                json!({"items": [entry], "deletes": [reference], "mode": "merge"}),
                true,
            ),
            (json!({"items": [entry], "files": [file]}), false),
            (json!({"items": [entry], "mode": "full"}), false),
            (json!({"mode": "merge"}), false),
            (
                json!({"items": [{"configType": "x", "content": ["no"]}]}),
                false,
            ),
            (json!({"deletes": [{"type": "x"}]}), false),
            (json!({"items": [], "deletes": []}), true),
            (
                json!({"files": [file], "bundle": {"manifest": manifest}}),
                true,
            ),
            (
                json!({"items": [entry], "bundle": {"manifest": manifest}}),
                false,
            ),
            (
                json!({"files": [file], "bundle": {"manifest": {"name": "x"}}}),
                false,
            ),
            (json!({"files": [], "items": [], "mode": "merge"}), false),
        ];
        for (attributes, valid) in &plans {
            let protocol = protocol_verdict(
                "config-plan.v1.schema.json",
                "PlanRequestAttributes",
                attributes,
            );
            assert_eq!(protocol, *valid, "kn-protocol on {attributes}");
            assert_eq!(
                mcp_verdict(PLAN_CONFIG, attributes),
                protocol,
                "plan {attributes}"
            );
        }
        let applies = [
            (json!({"files": [file], "planDigest": h}), true),
            (json!({"files": [file]}), false),
            (
                json!({"items": [entry], "planDigest": h, "allowDestructive": true}),
                true,
            ),
            (json!({"items": [entry]}), false),
            (
                json!({"deletes": [reference], "planDigest": "short"}),
                false,
            ),
            (
                json!({"items": [entry], "files": [file], "planDigest": h}),
                false,
            ),
            (
                json!({"deletes": [reference], "planDigest": h, "touchesAdministrators": true}),
                true,
            ),
        ];
        for (attributes, valid) in &applies {
            let protocol = protocol_verdict(
                "config-plan.v1.schema.json",
                "ApplyRequestAttributes",
                attributes,
            );
            assert_eq!(protocol, *valid, "kn-protocol on {attributes}");
            assert_eq!(
                mcp_verdict(APPLY_CONFIG, attributes),
                protocol,
                "apply {attributes}"
            );
        }
        let exports = [
            (json!({}), true),
            (json!({"roots": [reference], "closure": "exact"}), true),
            (json!({"closure": "exact"}), false),
            (json!({"roots": [], "excludeTypes": ["flows"]}), true),
            (
                json!({"roots": [reference], "closure": "everything"}),
                false,
            ),
        ];
        for (attributes, valid) in &exports {
            let protocol = protocol_verdict(
                "config-export.v1.schema.json",
                "RequestAttributes",
                attributes,
            );
            assert_eq!(protocol, *valid, "kn-protocol on {attributes}");
            assert_eq!(
                mcp_verdict(EXPORT_CONFIG, attributes),
                protocol,
                "export {attributes}"
            );
        }
    }

    /// C17: past `maxCollections` the catalog keeps the first by name and says `truncated`.
    #[test]
    fn max_collections_truncates() {
        let definitions: Vec<Value> = ["c", "a", "d", "b"]
            .iter()
            .map(|name| definition(name, false, json!({})))
            .collect();
        let catalog = Catalog::of(&definitions, &permissions(&[]), 2);
        assert!(catalog.truncated());
        assert_eq!(enum_names(&catalog, LIST_RECORDS), ["a", "b"]);
        assert_eq!(
            catalog.list_collections(false, None)["truncated"],
            json!(true)
        );
        let whole = Catalog::of(&definitions, &permissions(&[]), 4);
        assert!(!whole.truncated());
    }

    /// C12: the annotations, `create_record`'s explicit `destructiveHint: false` included, and
    /// `additionalProperties: false` on every input schema.
    #[test]
    fn annotations() {
        let catalog = Catalog::of(
            &[definition("notes", false, json!({}))],
            &permissions(&[]),
            500,
        );
        let tools = catalog.tools();
        assert_eq!(tools.len(), 7);
        for tool in &tools {
            assert_eq!(tool["annotations"]["openWorldHint"], json!(false), "{tool}");
            assert_eq!(
                tool["inputSchema"]["additionalProperties"],
                json!(false),
                "{tool}"
            );
            if tool["annotations"]["readOnlyHint"] == json!(false) {
                assert!(
                    tool["annotations"]["destructiveHint"].is_boolean(),
                    "{tool}"
                );
            }
        }
        let by = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap().clone();
        assert_eq!(
            by(CREATE_RECORD)["annotations"]["destructiveHint"],
            json!(false)
        );
        assert_eq!(
            by(DELETE_RECORD)["annotations"]["destructiveHint"],
            json!(true)
        );
        assert_eq!(
            by(DELETE_RECORD)["annotations"]["idempotentHint"],
            json!(false)
        );
        assert_eq!(
            by(UPDATE_RECORD)["annotations"]["idempotentHint"],
            json!(true)
        );
        assert_eq!(by(LIST_RECORDS)["annotations"]["readOnlyHint"], json!(true));
    }

    #[test]
    fn a_missing_permissions_entry_reads_as_every_action() {
        let catalog = Catalog::of(&[definition("notes", false, json!({}))], &json!({}), 500);
        assert_eq!(enum_names(&catalog, DELETE_RECORD), ["notes"]);
    }

    /// Kn-dev specs p8/25 R16 and p11/02 R43: the record tools write `record-entries` and `reports`,
    /// delete neither, and write no other system collection.
    #[test]
    fn the_agent_writes_entries_and_reports_and_no_other_system_collection() {
        let all = json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
        let catalog = Catalog::of(
            &[
                definition("record-entries", true, json!({})),
                definition("reports", true, json!({})),
                definition("report-shares", true, json!({})),
                definition("flows", true, json!({})),
                definition("orders", false, json!({})),
            ],
            &json!({"objectPermissions": {
                "record-entries": all, "reports": all, "report-shares": all, "flows": all, "orders": all
            }}),
            500,
        );
        for tool in [CREATE_RECORD, UPDATE_RECORD] {
            assert_eq!(
                enum_names(&catalog, tool),
                ["orders", "record-entries", "reports"],
                "{tool}"
            );
        }
        assert_eq!(
            enum_names(&catalog, DELETE_RECORD),
            ["orders"],
            "{DELETE_RECORD}"
        );
        assert_eq!(catalog.enum_of(SEED_RECORDS), ["orders"]);
    }

    #[test]
    fn relationship_type_is_a_by_id_reference() {
        let catalog = Catalog::of(
            &[definition(
                "orders",
                false,
                json!({"properties": {
                    "customer": {"type": "string", "x-kn-ref": {"type": "customers", "by": "id"}},
                    "code": {"type": "string", "x-kn-ref": {"type": "codes", "by": "key"}},
                    "title": {"type": "string"}
                }}),
            )],
            &permissions(&[]),
            500,
        );
        let orders = catalog.collection("orders").unwrap();
        assert_eq!(orders.relationship_type("customer"), Some("customers"));
        assert_eq!(orders.relationship_type("code"), None);
        assert_eq!(orders.relationship_type("title"), None);
        assert_eq!(orders.relationship_type("missing"), None);
    }

    /// Spec p8/06 R6: a system collection the meet may read (its readPermission held, the
    /// read-only set included) and the grant reads is in the read tools' enums, never in a write
    /// tool's; one the meet may not read, one the grant does not read and one not tagged
    /// agent.read are in none.
    #[test]
    fn system_collections_in_read_enums_only() {
        assert!(GRANT_READS.iter().any(|c| c == "connected-apps"));
        assert!(
            !GRANT_READS.iter().any(|c| c == "bulk-jobs"),
            "not reachable by delegation"
        );
        let definitions = [
            definition("orders", false, json!({})),
            definition("connected-apps", true, json!({})),
            definition("sandboxes", true, json!({})),
            definition("collections", true, json!({})),
            definition("bulk-jobs", true, json!({})),
            definition("no-such-system", true, json!({})),
        ];
        let mut granted = permissions(&[
            ("orders", [true, true, true, true]),
            ("connected-apps", [true, true, true, true]),
            ("sandboxes", [true, true, true, true]),
            ("collections", [true, true, true, true]),
            ("bulk-jobs", [true, true, true, true]),
            ("no-such-system", [true, true, true, true]),
        ]);
        granted["systemPermissions"] = json!({"BULK_RECORD_JOBS": true, "MANAGE_SANDBOXES": false});
        granted["readOnlySystemPermissions"] = json!({"MANAGE_CONNECTED_APPS": true});
        let catalog = Catalog::of(&definitions, &granted, 500).at(Address::Admin);
        for tool in [LIST_RECORDS, GET_RECORD, DESCRIBE_COLLECTION] {
            assert_eq!(
                enum_names(&catalog, tool),
                ["collections", "connected-apps", "orders"],
                "{tool}: sandboxes needs MANAGE_SANDBOXES; bulk-jobs is not granted"
            );
        }
        for tool in [CREATE_RECORD, UPDATE_RECORD, DELETE_RECORD] {
            assert_eq!(enum_names(&catalog, tool), ["orders"], "{tool}");
        }
        // A system collection the caller cannot read through the meet's actions stays out.
        granted["objectPermissions"]["connected-apps"]["canRead"] = json!(false);
        let unread = Catalog::of(&definitions, &granted, 500).at(Address::Admin);
        assert_eq!(enum_names(&unread, LIST_RECORDS), ["collections", "orders"]);
        // max-collections bounds the sum, system collections included.
        let cut = Catalog::of(&definitions, &granted, 2).at(Address::Admin);
        assert_eq!(cut.collections().len(), 2);
        assert!(cut.truncated());
    }

    /// Spec p8/06 R6: `list_collections` with `includeSystem` marks each system collection
    /// `agentRead`; a user collection has no such member.
    #[test]
    fn list_collections_marks_agent_read() {
        let definitions = [
            definition("orders", false, json!({})),
            definition("sandboxes", true, json!({})),
            definition("bulk-jobs", true, json!({})),
        ];
        let mut granted = permissions(&[]);
        granted["readOnlySystemPermissions"] = json!({"MANAGE_SANDBOXES": true});
        granted["systemPermissions"] = json!({"BULK_RECORD_JOBS": true});
        let catalog = Catalog::of(&definitions, &granted, 500).at(Address::Admin);
        let listed = catalog.list_collections(true, None);
        let by_name = |name: &str| {
            listed["collections"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name)
                .cloned()
                .unwrap()
        };
        assert_eq!(by_name("sandboxes")["agentRead"], json!(true));
        assert_eq!(by_name("bulk-jobs")["agentRead"], json!(false));
        assert!(by_name("orders").get("agentRead").is_none());
        assert_eq!(
            catalog.list_collections(false, None)["collections"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    // ---------------------------------------------------------------------------------------
    // The parts a call reads (kn-dev spec p8/37 R1–R5a, R23)
    // ---------------------------------------------------------------------------------------

    use crate::fixture::{self, HIDDEN, Tenant};
    use crate::transport::{Host, Rpc, Settings, answer};
    use std::time::Duration;

    fn call_of(method: &str, params: Value) -> Rpc {
        Rpc {
            id: json!(1),
            method: method.to_owned(),
            params,
            version: crate::transport::LATEST,
        }
    }

    async fn ask(tenant: &Tenant, method: &str, params: Value, settings: &Settings) -> Value {
        answer(
            &call_of(method, params),
            tenant,
            settings,
            "1.0.0",
            &Metrics::global(),
            None,
            &Host::default(),
        )
        .await
    }

    async fn call_tool(tenant: &Tenant, tool: &str, arguments: Value) -> Value {
        let params = json!({"name": tool, "arguments": arguments});
        let settings = Settings {
            address: fixture::address_of(tool),
            ..Settings::default()
        };
        ask(tenant, "tools/call", params, &settings).await
    }

    /// The parts a call of `tool` about `orders` reads beside the index and the permissions
    /// (R2's table, written a second time).
    fn expected_parts(tool: &str) -> Vec<&'static str> {
        match tool {
            "list_collections" => vec!["permissions", "summary"],
            "create_record" | "update_record" | "show_view" | "show_record" | "view_open" => {
                vec!["definition:orders", "index", "permissions"]
            }
            "seed_records" => vec!["definition:orders", "index", "permissions", "types"],
            "list_config_types"
            | "describe_config_type"
            | "list_config_items"
            | "get_config_item"
            | "plan_config"
            | "apply_config"
            | "export_config" => {
                vec!["index", "permissions", "types"]
            }
            "describe_flow" | "run_flow" | "list_flow_runs" => {
                vec!["flows", "index", "permissions"]
            }
            "list_approvals" => vec!["index", "me", "permissions"],
            // What the user address's listing reads (kn-dev spec p8/41 R5).
            "describe_tool" => vec!["actions", "flows", "index", "me", "permissions"],
            "acme.refund" => vec!["actions", "index", "permissions"],
            _ => vec!["index", "permissions"],
        }
    }

    /// R1, R2: every tool, every generated operation and every draft reads its own parts and no
    /// other, once each.
    #[tokio::test]
    async fn each_tool_reads_its_parts_and_no_other() {
        let tenant = Tenant::new(fixture::rows());
        for tool in fixture::every_tool() {
            // These send, as their own request, what a listing reads as a part.
            let own = match tool.as_str() {
                "list_config_types" => Some("types"),
                "get_me" => Some("me"),
                "get_my_permissions" => Some("permissions"),
                _ => None,
            };
            call_tool(&tenant, &tool, fixture::arguments(&tool)).await;
            let (mut parts, _) = tenant.take_parts();
            let mut expected = expected_parts(&tool);
            if let Some(own) = own
                && parts.len() == expected.len() + 1
            {
                expected.push(own);
                expected.sort_unstable();
            }
            parts.sort();
            assert_eq!(parts, expected, "{tool}");
        }
    }

    /// R2: a name without an arm is no tool: the call is refused before any read.
    #[tokio::test]
    async fn a_tool_without_an_arm_fails() {
        let tenant = Tenant::new(fixture::rows());
        for name in ["no_such_tool", "LIST_RECORDS", "draft_nothing", ""] {
            assert_eq!(crate::parts::needs(name), None, "{name}");
            let answer = call_tool(&tenant, name, json!({})).await;
            assert_eq!(answer["error"]["message"], "Unknown tool", "{answer}");
        }
        assert!(tenant.take().is_empty());
        // Every listed tool has one.
        let listed = ask(&tenant, "tools/list", json!({}), &Settings::default()).await;
        let listed = listed["result"]["tools"].as_array().unwrap();
        assert!(listed.len() > 30, "{}", listed.len());
        for tool in listed {
            let name = tool["name"].as_str().unwrap();
            assert!(crate::parts::needs(name).is_some(), "{name}");
        }
    }

    const STEP: Duration = Duration::from_millis(100);

    /// R4: what a call needs is sent at once, so it waits for the slowest read, not for their sum.
    #[tokio::test(start_paused = true)]
    async fn missing_parts_are_sent_together() {
        let tenant = Tenant::slow(fixture::rows(), STEP);
        let begun = tokio::time::Instant::now();
        call_tool(
            &tenant,
            "create_record",
            fixture::arguments("create_record"),
        )
        .await;
        let sent = tenant.take();
        assert_eq!(sent.len(), 4);
        assert!(sent[..3].iter().all(|read| read.at == begun), "{sent:?}");
        assert_eq!(sent[3].call.method, http::Method::POST);
        assert_eq!(begun.elapsed(), STEP * 2);
        let begun = tokio::time::Instant::now();
        ask(&tenant, "tools/list", json!({}), &Settings::default()).await;
        let at_once = tenant.take().iter().filter(|r| r.at == begun).count();
        assert_eq!(at_once, 5, "index, permissions, me, flows, actions");
    }

    /// R4: the config types are read once the permissions show `VIEW_SETUP`, and never without.
    #[tokio::test(start_paused = true)]
    async fn config_types_wait_for_view_setup() {
        let tenant = Tenant::slow(fixture::rows(), STEP);
        let begun = tokio::time::Instant::now();
        call_tool(&tenant, "plan_config", json!({})).await;
        let sent = tenant.take();
        let types = sent.iter().find(|r| r.part().as_deref() == Some("types"));
        assert_eq!(types.unwrap().at, begun + STEP);
        tenant.change(|rows| rows.permissions = fixture::permissions(&[], &[]));
        call_tool(&tenant, "plan_config", json!({})).await;
        assert_eq!(tenant.take_parts().0, ["index", "permissions"]);
    }

    /// R4: a failed actions read leaves only the action tools out; a failed flows read fails the
    /// listing, as it did.
    #[tokio::test]
    async fn a_failed_actions_read_drops_only_action_tools() {
        let names = |answer: &Value| -> Vec<String> {
            answer["result"]["tools"]
                .as_array()
                .unwrap_or_else(|| panic!("{answer}"))
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_owned())
                .collect()
        };
        let tenant = Tenant::new(fixture::rows());
        let settings = Settings::default();
        let mut whole = names(&ask(&tenant, "tools/list", json!({}), &settings).await);
        tenant.change(|rows| {
            let failed = Err(fixture::refused(http::StatusCode::INTERNAL_SERVER_ERROR));
            rows.answers.insert("module-actions".to_owned(), failed);
        });
        let cut = names(&ask(&tenant, "tools/list", json!({}), &settings).await);
        whole.retain(|name| name != "acme.refund");
        assert_eq!(cut, whole);
        tenant.change(|rows| {
            let failed = Err(ApiError::Unavailable);
            rows.answers.insert("launchable-flows".to_owned(), failed);
        });
        let failed = ask(&tenant, "tools/list", json!({}), &settings).await;
        assert!(failed.get("error").is_some(), "{failed}");
        // A call that needs no flows does not notice.
        let read = call_tool(&tenant, "list_records", json!({"collection": "orders"})).await;
        assert_eq!(read["result"]["isError"], false, "{read}");
    }

    /// R4, p9/06 R54: below the root a `403` of the flows leaves their tools out and keeps the
    /// record tools; any other failure of theirs is still the answer's.
    #[tokio::test]
    async fn below_root_reads_as_p9_06() {
        let tenant = Tenant::new(fixture::rows());
        let settings = Settings {
            reach: crate::tree::Reach::BELOW_ROOT,
            ..Settings::default()
        };
        let refuse = |status| {
            tenant.change(|rows| {
                let refused = Err(fixture::refused(status));
                rows.answers.insert("launchable-flows".to_owned(), refused);
            });
        };
        refuse(http::StatusCode::FORBIDDEN);
        let listed = ask(&tenant, "tools/list", json!({}), &settings)
            .await
            .to_string();
        assert!(listed.contains("list_records"), "{listed}");
        assert!(!listed.contains("run_flow"), "{listed}");
        refuse(http::StatusCode::INTERNAL_SERVER_ERROR);
        let failed = ask(&tenant, "tools/list", json!({}), &settings).await;
        assert!(failed.get("error").is_some(), "{failed}");
        // Another part's failure is not taken for the refusal of one.
        refuse(http::StatusCode::FORBIDDEN);
        tenant.change(|rows| {
            rows.answers
                .insert("me".to_owned(), Err(ApiError::Unavailable));
        });
        let failed = ask(&tenant, "tools/list", json!({}), &settings).await;
        assert!(failed.get("error").is_some(), "{failed}");
    }

    /// R5a: core's index names a collection the caller cannot read; no listing, enum, error,
    /// resource, view refusal or log does.
    #[tokio::test]
    async fn an_unreadable_collection_is_named_nowhere() {
        let tenant = Tenant::new(fixture::rows());
        let logs = fixture::Logs::default();
        let _guard = tracing::subscriber::set_default(logs.clone());
        let settings = Settings::default();
        let mut answers = vec![
            ask(&tenant, "tools/list", json!({}), &settings).await,
            ask(&tenant, "resources/list", json!({}), &settings).await,
            ask(
                &tenant,
                "resources/read",
                json!({"uri": "kn://collections"}),
                &settings,
            )
            .await,
        ];
        for tool in fixture::every_tool() {
            for mut arguments in [
                fixture::arguments(&tool),
                json!({}),
                json!({"collection": "no-such-collection"}),
            ] {
                // `get_my_permissions` is core's own answer to the caller, every entry included.
                if tool != "get_my_permissions" {
                    answers.push(call_tool(&tenant, &tool, arguments.clone()).await);
                }
                // Asked about it by name, only the caller's own word comes back.
                if arguments.get("collection").is_some() {
                    arguments["collection"] = json!(HIDDEN);
                    let answer = call_tool(&tenant, &tool, arguments).await;
                    let told = answer.to_string().replace("a value of its list", "");
                    assert!(!told.contains("Who earns what"), "{tool}: {told}");
                }
            }
        }
        let system = json!({"includeSystem": true});
        answers.push(call_tool(&tenant, "list_collections", system).await);
        let sent = tenant.take();
        assert!(
            sent.iter()
                .any(|read| read.part().as_deref() == Some("index"))
        );
        // A view that does not check reads every definition, and still names none of the others.
        let bad = json!({"definition": fixture::table_view("no-such-collection", &["title"])});
        answers.push(call_tool(&tenant, "show_view", bad).await);
        for answer in &mut answers {
            // A view result carries the caller's own `/api/me/permissions` as core answers it
            // (p8/08 R4), which has an entry for every collection.
            if let Some(content) = answer.pointer_mut("/result/structuredContent")
                && content["kind"] == "kn-view"
            {
                content["permissions"].take();
            }
            let text = answer.to_string();
            assert!(!text.contains(HIDDEN), "{text}");
        }
        let logged = logs.text();
        assert!(logged.contains("mcp catalog read"), "{logged}");
        assert!(!logged.contains(HIDDEN), "{logged}");
    }

    /// R23: an enum of more collections than `max-listed-collection-names` becomes a described
    /// string that says where the names are; one of as many stays.
    #[tokio::test]
    async fn a_long_enum_becomes_a_described_string() {
        let tenant = Tenant::new(fixture::rows());
        let collection_of = |listed: &Value, tool: &str| {
            listed["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|one| one["name"] == tool)
                .unwrap()["inputSchema"]["properties"]["collection"]
                .clone()
        };
        let with = |max| Settings {
            max_listed_collection_names: max,
            ..Settings::default()
        };
        // The caller creates in two user collections and reads three.
        let whole = ask(&tenant, "tools/list", json!({}), &with(2)).await;
        let create = collection_of(&whole, "create_record");
        assert_eq!(create["enum"].as_array().unwrap().len(), 2, "{create}");
        let read = collection_of(&whole, "show_record");
        assert_eq!(read["type"], "string");
        assert!(read.get("enum").is_none(), "{read}");
        let described = read["description"].as_str().unwrap();
        assert!(described.contains("list_collections"), "{described}");
        assert!(
            whole["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|tool| {
                    tool["inputSchema"]["properties"]["collection"]["enum"]
                        .as_array()
                        .is_none_or(|names| names.len() <= 2)
                })
        );
        let short = ask(&tenant, "tools/list", json!({}), &with(1)).await;
        assert!(collection_of(&short, "create_record").get("enum").is_none());
    }

    /// R23: a call is checked as before: the refusal has the same code and pointer and names the
    /// same collections, whatever the listing showed.
    #[tokio::test]
    async fn the_call_still_checks_the_name() {
        let tenant = Tenant::new(fixture::rows());
        for collection in ["no-such-collection", HIDDEN, "notes"] {
            let params = json!({"name": "create_record", "arguments":
                {"collection": collection, "attributes": {}}});
            let settings = |max| Settings {
                max_listed_collection_names: max,
                ..Settings::default()
            };
            let short = ask(&tenant, "tools/call", params.clone(), &settings(0)).await;
            let long = ask(&tenant, "tools/call", params, &settings(2000)).await;
            assert_eq!(short, long);
            let error = &short["result"]["structuredContent"]["errors"][0];
            assert_eq!(error["code"], "INVALID_ARGUMENT");
            assert_eq!(error["source"]["pointer"], "/collection");
            assert!(error["detail"].to_string().contains("orders"), "{error}");
        }
    }

    // ---------------------------------------------------------------------------------------
    // The two addresses and list_collections (kn-dev spec p8/41 R17, R21)
    // ---------------------------------------------------------------------------------------

    /// Every system collection, for a caller who may read them all.
    fn every_system_collection(address: Address) -> Catalog {
        let agents: Value = serde_json::from_str(SYSTEM_COLLECTION_AGENTS).unwrap();
        let rows = agents["collections"].as_array().unwrap();
        let mut definitions = vec![definition("orders", false, json!({}))];
        let mut gates: Vec<&str> = Vec::new();
        for row in rows {
            definitions.push(definition(row["name"].as_str().unwrap(), true, json!({})));
            let needs = row["readPermission"].as_array().into_iter().flatten();
            gates.extend(needs.filter_map(Value::as_str));
        }
        Catalog::of(&definitions, &system(&gates), 500).at(address)
    }

    fn reads_of(catalog: &Catalog) -> Vec<String> {
        at(catalog, LIST_RECORDS, "/properties/collection/enum")
    }

    /// R17: data, and what everyone may read; not configuration or logs.
    #[test]
    fn the_user_address_names_data_and_open_system_collections() {
        let named = reads_of(&every_system_collection(Address::User));
        for name in [
            "orders",
            "users",
            "record-entries",
            "list-views",
            "org-nodes",
        ] {
            assert!(named.iter().any(|n| n == name), "{name}: {named:?}");
        }
        for name in [
            "profile-system-permissions",
            "config-applies",
            "audit-events",
            "connected-apps",
            "bulk-jobs",
        ] {
            assert!(!named.iter().any(|n| n == name), "{name}");
        }
        let agents: Value = serde_json::from_str(SYSTEM_COLLECTION_AGENTS).unwrap();
        for row in agents["collections"].as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            let open =
                row["kind"] == "data" || row["readPermission"].as_array().is_none_or(Vec::is_empty);
            if !open {
                assert!(!named.iter().any(|n| n == name), "{name}");
            }
        }
    }

    /// R17: the admin address names every one the caller may read, the user address's too.
    #[test]
    fn the_admin_address_names_every_readable_one() {
        let admin = reads_of(&every_system_collection(Address::Admin));
        for name in [
            "orders",
            "profile-system-permissions",
            "config-applies",
            "audit-events",
        ] {
            assert!(admin.iter().any(|n| n == name), "{name}: {admin:?}");
        }
        for name in reads_of(&every_system_collection(Address::User)) {
            assert!(admin.contains(&name), "{name}");
        }
    }

    fn found(catalog: &Catalog, search: &str) -> Vec<String> {
        catalog.list_collections(true, Some(search))["collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// R21: part of a name or a label, in any case.
    #[tokio::test]
    async fn list_collections_searches() {
        let mut labelled = definition("sales-orders", false, json!({}));
        labelled["attributes"]["displayName"] = json!("What we sold");
        let definitions = [
            labelled,
            definition("customers", false, json!({})),
            definition("orders", false, json!({})),
        ];
        let catalog = Catalog::of(&definitions, &permissions(&[]), 500);
        assert_eq!(found(&catalog, "ORDER"), ["orders", "sales-orders"]);
        assert_eq!(found(&catalog, "we SOLD"), ["sales-orders"]);
        assert!(found(&catalog, "nothing").is_empty());
        // Through the tool.
        let tenant = Tenant::new(fixture::rows());
        let answer = call_tool(&tenant, LIST_COLLECTIONS, json!({"search": "cust"})).await;
        let collections = answer["result"]["structuredContent"]["collections"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(collections.len(), 1, "{answer}");
        assert_eq!(collections[0]["name"], "customers");
        assert_eq!(collections[0]["description"], "Who buys");
    }

    /// R21: over the bound the answer has every collection, by name and label.
    #[tokio::test]
    async fn list_collections_is_shortened_over_the_bound() {
        let definitions: Vec<Value> = (0..200)
            .map(|i| {
                let about = json!({"description": "What it holds. ".repeat(20)});
                definition(&format!("collection-{i:03}"), false, about)
            })
            .collect();
        let catalog = Catalog::of(&definitions, &permissions(&[]), 500);
        let fake = crate::tools::tests::Fake::new(Vec::new());
        let list = async |bytes: usize, arguments: Value| {
            crate::tools::call(
                &catalog,
                &fake,
                LIST_COLLECTIONS,
                &arguments,
                bytes,
                &Metrics::global(),
            )
            .await
            .unwrap()
        };
        let whole = list(1_048_576, json!({})).await;
        assert!(whole.structured.get("shortened").is_none());
        let size = crate::describe::size_of(&whole.structured);
        let bound = size / 2;
        let short = list(bound, json!({})).await;
        assert!(!short.is_error, "{}", short.structured);
        assert_eq!(short.structured["shortened"], true);
        assert!(crate::describe::size_of(&short.structured) <= bound);
        let collections = short.structured["collections"].as_array().unwrap();
        assert_eq!(collections.len(), 200);
        for collection in collections {
            let keys: Vec<&String> = collection.as_object().unwrap().keys().collect();
            assert_eq!(keys, ["name", "displayName", "system"]);
        }
        // Too many even so: the hint is the search.
        let over = list(2_048, json!({})).await;
        assert!(over.is_error);
        let detail = over.structured["errors"][0]["detail"].as_str().unwrap();
        assert!(detail.contains("search"), "{detail}");
        let one = list(2_048, json!({"search": "collection-07"})).await;
        assert!(!one.is_error, "{}", one.structured);
    }

    /// R21, p8/37 R5a: a search says nothing of a collection the caller may do nothing with.
    #[tokio::test]
    async fn an_unreadable_collection_matches_no_search() {
        let tenant = Tenant::new(fixture::rows());
        for search in [HIDDEN, &HIDDEN[..3]] {
            let answer = call_tool(&tenant, LIST_COLLECTIONS, json!({"search": search})).await;
            let result = &answer["result"]["structuredContent"];
            assert!(!result.to_string().contains(HIDDEN), "{answer}");
        }
        let one = call_tool(&tenant, LIST_COLLECTIONS, json!({"search": HIDDEN})).await;
        let none = call_tool(&tenant, LIST_COLLECTIONS, json!({"search": "no-such"})).await;
        assert_eq!(one, none);
    }
}
