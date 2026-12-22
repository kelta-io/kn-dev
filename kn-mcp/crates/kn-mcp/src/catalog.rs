//! The tool catalog (kn-dev spec p5/14 C11, C12; p5/15 C2–C4): built per request from the
//! caller's view, with no cache. [`Catalog::read`] reads `GET /api/collection-definitions` and
//! `GET /api/me/permissions` with the call's delegated token and, for a config reader (the meet
//! holds `VIEW_SETUP`), `GET /api/admin/config/types`; [`Catalog::of`] turns the answers into the
//! seven record tools, each `collection` argument an `enum` of the user collections that tool may
//! act on for this caller, and the eight config tools, each type argument an `enum` of the served
//! `readable` or `writable` flags. Nothing is kept after the request, so a collection, field,
//! type or grant change is in the next request's catalog and rule 3 has nothing to broadcast.
//!
//! Kn-dev spec p8/06 R6: the read tools (`list_records`, `get_record`, `describe_collection`) also
//! name each system collection the agent may read: one whose `readPermission` the meet holds (the
//! read-only set included) and that kn-mcp's generated grant reads (its manifest's
//! `permissions.delegated.objects`). The write tools stay user collections only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use crate::config_schema;
use crate::metrics::{CatalogPart, Metrics};
use crate::platform::{Api, ApiCall, ApiError};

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

/// The install's catalog bounds (module settings, spec p5/14 C17, p5/15 C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `max-collections`.
    pub max_collections: usize,
    /// `max-seed-records`.
    pub max_seed_records: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_collections: 500,
            max_seed_records: DEFAULT_MAX_SEED_RECORDS,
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

/// The system collections tagged `agent.read: true`, each with its `readPermission` (an any-of
/// list; empty when the collection needs none).
static AGENT_READABLE: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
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
            let needs = c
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
            Some((name, needs))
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
    let Some(needs) = AGENT_READABLE.get(name) else {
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

/// The system collections the agent writes as records (kn-dev spec p8/25 R16): tagged
/// `agent.write: direct` and granted the action by the manifest. A config type is `direct` too,
/// but the grant holds only its `read`, so the record tools never write one.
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
    /// Its JSON Schema in the caller's view (`collection-type-schema.v1`).
    pub schema: Value,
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
    config_types: Option<Vec<ConfigType>>,
    max_seed_records: usize,
    /// The system permissions the meet holds (`systemPermissions`), by name (spec p5/16 C10).
    system: Vec<String>,
    /// The `principal-permissions` attributes as served: the operation tools' gates read them
    /// (spec p8/05 C4).
    permissions: Value,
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
            system: Vec::new(),
            permissions: Value::Null,
        }
    }
}

impl Catalog {
    /// The catalog of `definitions` (`collection-definitions` resources, sorted by name) and the
    /// caller's `permissions` (the `principal-permissions` attributes), keeping the first
    /// `max_collections` by name; `truncated` when there were more.
    pub fn of(definitions: &[Value], permissions: &Value, max_collections: usize) -> Self {
        let objects = permissions.get("objectPermissions");
        let mut collections: Vec<Collection> = definitions
            .iter()
            .filter_map(|resource| {
                let attributes = resource.get("attributes")?;
                let name = attributes
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| resource.get("id").and_then(Value::as_str))?
                    .to_owned();
                let schema = attributes.get("schema").cloned().unwrap_or(Value::Null);
                let system = attributes
                    .get("systemCollection")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let actions = Actions::of(objects.and_then(|objects| objects.get(&name)));
                Some(Collection {
                    agent_read: system && actions.read && agent_readable(&name, permissions),
                    display_name: attributes
                        .get("displayName")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    description: schema
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    system,
                    schema_hash: attributes
                        .get("schemaHash")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    actions,
                    schema,
                    name,
                })
            })
            .collect();
        collections.sort_by(|a, b| a.name.cmp(&b.name));
        collections.dedup_by(|a, b| a.name == b.name);
        let truncated = collections.len() > max_collections;
        collections.truncate(max_collections);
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
            truncated,
            reader: holds(permissions, VIEW_SETUP),
            writer: holds(permissions, VIEW_SETUP) && holds(permissions, CUSTOMIZE_APPLICATION),
            config_types: None,
            max_seed_records: DEFAULT_MAX_SEED_RECORDS,
            system,
            permissions: permissions.clone(),
        }
    }

    /// This catalog with the served config types of `document` (a `config-types` document), for
    /// a config reader; a document that is none leaves the config tools out.
    #[must_use]
    pub fn with_config_types(mut self, document: &Value) -> Self {
        self.config_types = if self.reader {
            ConfigType::list(document)
        } else {
            None
        };
        self
    }

    /// This catalog with the install's `max-seed-records`.
    #[must_use]
    pub fn with_max_seed_records(mut self, max_seed_records: usize) -> Self {
        self.max_seed_records = max_seed_records;
        self
    }

    /// Whether the caller's view (the two-sided meet of `/api/me/permissions`) holds system
    /// permission `name` (spec p5/16 C10).
    pub fn holds_system(&self, name: &str) -> bool {
        self.system
            .binary_search_by(|held| held.as_str().cmp(name))
            .is_ok()
    }

    /// Reads the caller's catalog through `api` (spec p5/14 C11, p5/15 C2): the definitions,
    /// `page[size]=200`, up to `max_collections`, then `/api/me/permissions`, then, for a config
    /// reader only, `GET /api/admin/config/types` with no query. A failure of the types read
    /// leaves the config tools out and keeps the record tools. Each read is counted in
    /// `kn_mcp_catalog_reads_total{part, outcome}`.
    ///
    /// # Errors
    /// The platform's [`ApiError`] of the definitions or the permissions read.
    pub async fn read(api: &dyn Api, limits: Limits, metrics: &Metrics) -> Result<Self, ApiError> {
        let catalog = Self::read_records(api, limits, metrics).await?;
        if !catalog.reader {
            return Ok(catalog);
        }
        let types = api
            .send(ApiCall::get(&["admin", "config", "types"], Vec::new()))
            .await;
        let catalog = match types {
            Ok(document) => catalog.with_config_types(&document),
            Err(_) => catalog,
        };
        metrics.catalog_read(CatalogPart::ConfigTypes, catalog.config_types.is_some());
        Ok(catalog)
    }

    /// The catalog of a caller whose definitions read is refused below the root (kn-dev spec p9/06
    /// R54): `/api/me/permissions` only, no collection, no config types.
    ///
    /// # Errors
    /// The platform's [`ApiError`] of the permissions read.
    pub async fn read_permissions(
        api: &dyn Api,
        limits: Limits,
        metrics: &Metrics,
    ) -> Result<Self, ApiError> {
        let permissions = api
            .send(ApiCall::get(&["me", "permissions"], Vec::new()))
            .await;
        metrics.catalog_read(CatalogPart::Permissions, permissions.is_ok());
        let attributes = permissions?
            .pointer("/data/attributes")
            .cloned()
            .unwrap_or(Value::Null);
        Ok(Self::of(&[], &attributes, limits.max_collections)
            .with_max_seed_records(limits.max_seed_records))
    }

    /// The narrow read of the view app's relay (kn-dev spec p8/08 R16a): the definitions and
    /// `/api/me/permissions` only, never the config types (nor, in the caller, `/api/me`, the
    /// flows or the module actions).
    ///
    /// # Errors
    /// The platform's [`ApiError`] of the definitions or the permissions read.
    pub async fn read_records(
        api: &dyn Api,
        limits: Limits,
        metrics: &Metrics,
    ) -> Result<Self, ApiError> {
        Self::read_definitions_and_permissions(api, limits, metrics, None).await
    }

    /// The catalog of one record-tool call (spec p5/14 C11): the definition of `collection` alone
    /// (`filter[name]`) and `/api/me/permissions`, never the config types. Its enums hold that
    /// collection only when the caller's view holds it, so a caller checks the tool's
    /// [`Self::enum_of`] and reads the whole catalog when it is absent: a refusal then names the
    /// same enum the tool lists.
    ///
    /// # Errors
    /// The platform's [`ApiError`] of the definition or the permissions read.
    pub async fn read_one(
        api: &dyn Api,
        limits: Limits,
        metrics: &Metrics,
        collection: &str,
    ) -> Result<Self, ApiError> {
        Self::read_definitions_and_permissions(api, limits, metrics, Some(collection)).await
    }

    async fn read_definitions_and_permissions(
        api: &dyn Api,
        limits: Limits,
        metrics: &Metrics,
        only: Option<&str>,
    ) -> Result<Self, ApiError> {
        let definitions = read_definitions(api, limits.max_collections, only).await;
        metrics.catalog_read(CatalogPart::Definitions, definitions.is_ok());
        let definitions = definitions?;
        let permissions = api
            .send(ApiCall::get(&["me", "permissions"], Vec::new()))
            .await;
        metrics.catalog_read(CatalogPart::Permissions, permissions.is_ok());
        let attributes = permissions?
            .pointer("/data/attributes")
            .cloned()
            .unwrap_or(Value::Null);
        Ok(Self::of(&definitions, &attributes, limits.max_collections)
            .with_max_seed_records(limits.max_seed_records))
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
        self.config_types.as_deref()
    }

    /// The install's `max-seed-records`.
    pub fn max_seed_records(&self) -> usize {
        self.max_seed_records
    }

    /// The config types the caller may read (`readable: true`), as served.
    pub fn readable_types(&self) -> Vec<&str> {
        self.config_types
            .iter()
            .flatten()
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
        self.config_types
            .iter()
            .flatten()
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
                c.actions.read && (!c.system || c.agent_read)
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
    pub fn tools(&self) -> Vec<Value> {
        TOOL_NAMES
            .iter()
            .filter_map(|name| self.tool(name))
            .collect()
    }

    /// The definition of `tool` for this caller, `None` for an unknown name or a tool whose enum
    /// is empty.
    pub fn tool(&self, tool: &str) -> Option<Value> {
        let (title, description, annotations) = describe(tool)?;
        let schema = self.input_schema(tool)?;
        Some(json!({
            "name": tool,
            "title": title,
            "description": description,
            "inputSchema": schema,
            "annotations": annotations,
        }))
    }

    /// The `inputSchema` of `tool` (JSON Schema 2020-12, `additionalProperties: false`).
    pub fn input_schema(&self, tool: &str) -> Option<Value> {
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
            DESCRIBE_COLLECTION => {}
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
            PLAN_CONFIG | APPLY_CONFIG => {
                if !self.writer {
                    return None;
                }
                let writable = self.writable_types();
                if writable.is_empty() {
                    return None;
                }
                let base = if tool == PLAN_CONFIG {
                    config_schema::plan_input()
                } else {
                    config_schema::apply_input()
                };
                Some(config_schema::with_type_enums(base, &writable))
            }
            EXPORT_CONFIG => self.writer.then(|| config_schema::export_input().clone()),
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

    /// The `list_collections` answer (C12), also the resource `kn://collections` (C15).
    pub fn list_collections(&self, include_system: bool) -> Value {
        let collections: Vec<Value> = self
            .collections
            .iter()
            .filter(|c| include_system || !c.system)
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
                    entry["agentRead"] = json!(c.agent_read);
                }
                entry
            })
            .collect();
        json!({"collections": collections, "truncated": self.truncated})
    }
}

/// The attributes [`Catalog::of`] reads, the definitions read's sparse fieldset (C11). The rest of
/// a definition (`fields`, `relatedLists`, the relationships) is about two thirds of its size and
/// the catalog never reads it; `describe_collection` reads one whole definition by itself.
pub const DEFINITION_FIELDS: &str = "name,displayName,systemCollection,schema,schemaHash";

/// The definitions pages, up to one more than `max_collections` (C11), with the sparse fieldset
/// [`DEFINITION_FIELDS`]. Each page's resources are moved out of its document, never copied: the
/// catalog is built for every request, so its peak memory is what bounds kn-mcp's.
/// `only` names the one collection of a record-tool call (`filter[name]`): one short page.
async fn read_definitions(
    api: &dyn Api,
    max_collections: usize,
    only: Option<&str>,
) -> Result<Vec<Value>, ApiError> {
    let page_size = DEFINITIONS_PAGE_SIZE.min(max_collections.max(1));
    let mut definitions = Vec::new();
    let mut number = 1usize;
    // One more than the bound tells a full catalog from a truncated one.
    while definitions.len() <= max_collections {
        let mut query = vec![
            ("page[size]".to_owned(), page_size.to_string()),
            ("page[number]".to_owned(), number.to_string()),
            (
                "fields[collection-definitions]".to_owned(),
                DEFINITION_FIELDS.to_owned(),
            ),
        ];
        if let Some(name) = only {
            query.push(("filter[name]".to_owned(), name.to_owned()));
        }
        let mut document = api
            .send(ApiCall::get(&["collection-definitions"], query))
            .await?;
        let page = match document.get_mut("data").map(Value::take) {
            Some(Value::Array(page)) => page,
            _ => return Err(ApiError::Answer),
        };
        let last = page.len() < page_size || document.pointer("/links/next").is_none();
        definitions.extend(page);
        if last {
            break;
        }
        number += 1;
    }
    Ok(definitions)
}

/// A tool's title, description and annotations (C12; `openWorldHint: false` on all, and an
/// explicit `destructiveHint` on every tool that is not read-only, since MCP defaults it to
/// `true`).
fn describe(tool: &str) -> Option<(&'static str, &'static str, Value)> {
    let read_only = json!({"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false});
    Some(match tool {
        LIST_COLLECTIONS => (
            "List collections",
            "Lists the collections you can read: name, label, description, whether it is a system collection (and, for one, agentRead: whether the read tools reach it), its schema hash and your actions on it.",
            read_only,
        ),
        DESCRIBE_COLLECTION => (
            "Describe a collection",
            "Answers a collection's definition as you see it: its JSON Schema (every field you may read, x-kn-type, x-kn-ref for references, readOnly, required), its fields and its related lists.",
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

    /// The counting allocator of [`catalog_read_peak_is_bounded`]: kn-mcp's unit test binary
    /// allocates through it. nextest runs each test in its own process, so the counts a test reads
    /// are its own.
    mod alloc_probe {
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
        pub(super) fn region() -> Region<'static, System> {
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
    /// `read_definitions` allocates beyond the decoded page it is handed (and so its peak above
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
        let definitions = futures::executor::block_on(read_definitions(
            &api,
            Limits::default().max_collections,
            None,
        ))
        .unwrap();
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
        let listed = catalog.list_collections(false);
        assert_eq!(listed["collections"].as_array().unwrap().len(), 2);
        assert_eq!(
            listed["collections"][0]["actions"],
            json!(["read"]),
            "{listed}"
        );
        let with_system = catalog.list_collections(true);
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
        Fake::new(vec![
            Ok(json!({"data": [definition("notes", false, json!({}))]})),
            Ok(json!({"data": {"type": "principal-permissions", "attributes": permissions}})),
            types,
        ])
    }

    /// C2: a caller without `VIEW_SETUP` lists the record tools only and the catalog reads no
    /// types; with it, the four read tools.
    #[tokio::test]
    async fn config_tools_need_view_setup() {
        let fake = reads(system(&[CUSTOMIZE_APPLICATION]), Ok(types_document(&[])));
        let catalog = Catalog::read(&fake, Limits::default(), &Metrics::global())
            .await
            .unwrap();
        assert_eq!(fake.requests.lock().unwrap().len(), 2, "no types read");
        for name in CONFIG_TOOL_NAMES {
            assert!(!names(&catalog).contains(&name.to_owned()), "{name}");
        }
        let fake = reads(
            system(&[VIEW_SETUP]),
            Ok(types_document(&[("global-picklists", true, true)])),
        );
        let catalog = Catalog::read(&fake, Limits::default(), &Metrics::global())
            .await
            .unwrap();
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
            let catalog = Catalog::read(&fake, Limits::default(), &Metrics::global())
                .await
                .unwrap();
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
        Catalog::read(&fake, Limits::default(), &Metrics::global())
            .await
            .unwrap();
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
        Catalog::read(&fake, Limits::default(), &Metrics::global())
            .await
            .unwrap();
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["collection-definitions"]);
        assert_eq!(
            sent[0].query,
            [
                ("page[size]".to_owned(), "200".to_owned()),
                ("page[number]".to_owned(), "1".to_owned()),
                (
                    "fields[collection-definitions]".to_owned(),
                    DEFINITION_FIELDS.to_owned()
                ),
            ]
        );
    }

    /// C11: a definition cut to [`DEFINITION_FIELDS`] builds the same catalog as the whole one, so
    /// the fieldset leaves out nothing [`Catalog::of`] reads.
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
        let kept: Vec<&str> = DEFINITION_FIELDS.split(',').collect();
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
        let catalog = Catalog::read(&fake, Limits::default(), &Metrics::global())
            .await
            .unwrap();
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

    fn every_key(value: &Value, out: &mut BTreeSet<String>) {
        match value {
            Value::Object(members) => {
                for (key, value) in members {
                    out.insert(key.clone());
                    every_key(value, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| every_key(item, out)),
            _ => {}
        }
    }

    /// C4: the published write schemas hold no `$ref` and no top-level combinator, and keep the
    /// contract's members.
    #[test]
    fn write_schemas_are_self_contained() {
        let catalog = writer_catalog();
        for name in [PLAN_CONFIG, APPLY_CONFIG, EXPORT_CONFIG] {
            let schema = catalog.tool(name).unwrap()["inputSchema"].clone();
            let mut keys = BTreeSet::new();
            every_key(&schema, &mut keys);
            assert!(!keys.contains("$ref"), "{name}: {schema}");
            assert!(!keys.contains("$defs"), "{name}");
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
        assert_eq!(plan["properties"]["mode"]["enum"], json!(["full", "merge"]));
        assert!(
            plan["properties"]["bundle"]["properties"]["manifest"]["properties"]["name"]["pattern"]
                .is_string()
        );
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
        crate::tools::problems(schema, attributes).is_empty() && form.is_none()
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
        assert_eq!(catalog.list_collections(false)["truncated"], json!(true));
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

    /// Kn-dev spec p8/25 R16: the record tools write `record-entries` and no other system
    /// collection.
    #[test]
    fn the_agent_writes_entries_and_no_other_system_collection() {
        let all = json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
        let catalog = Catalog::of(
            &[
                definition("record-entries", true, json!({})),
                definition("flows", true, json!({})),
                definition("orders", false, json!({})),
            ],
            &json!({"objectPermissions": {"record-entries": all, "flows": all, "orders": all}}),
            500,
        );
        for tool in [CREATE_RECORD, UPDATE_RECORD] {
            assert_eq!(
                enum_names(&catalog, tool),
                ["orders", "record-entries"],
                "{tool}"
            );
        }
        assert_eq!(
            enum_names(&catalog, DELETE_RECORD),
            ["orders"],
            "{DELETE_RECORD}"
        );
        assert!(!enum_names(&catalog, SEED_RECORDS).contains(&"record-entries".to_owned()));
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
        let catalog = Catalog::of(&definitions, &granted, 500);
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
        let unread = Catalog::of(&definitions, &granted, 500);
        assert_eq!(enum_names(&unread, LIST_RECORDS), ["collections", "orders"]);
        // max-collections bounds the sum, system collections included.
        let cut = Catalog::of(&definitions, &granted, 2);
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
        let catalog = Catalog::of(&definitions, &granted, 500);
        let listed = catalog.list_collections(true);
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
            catalog.list_collections(false)["collections"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
