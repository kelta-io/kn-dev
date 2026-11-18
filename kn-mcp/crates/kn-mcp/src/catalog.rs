//! The tool catalog (kn-dev spec p5/14 C11, C12): built per request from the caller's view, with
//! no cache. [`Catalog::read`] reads `GET /api/collection-definitions` and
//! `GET /api/me/permissions` with the call's delegated token; [`Catalog::of`] turns the two
//! answers into the seven tools, each `collection` argument an `enum` of the user collections that
//! tool may act on for this caller. Nothing is kept after the request, so a collection, field or
//! grant change is in the next request's catalog and rule 3 has nothing to broadcast.

use serde_json::{Map, Value, json};

use crate::platform::{Api, ApiCall, ApiError};

/// The seven tools, in the order `tools/list` answers them.
pub const TOOL_NAMES: [&str; 7] = [
    LIST_COLLECTIONS,
    DESCRIBE_COLLECTION,
    LIST_RECORDS,
    GET_RECORD,
    CREATE_RECORD,
    UPDATE_RECORD,
    DELETE_RECORD,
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    collections: Vec<Collection>,
    truncated: bool,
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
                Some(Collection {
                    display_name: attributes
                        .get("displayName")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    description: schema
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    system: attributes
                        .get("systemCollection")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    schema_hash: attributes
                        .get("schemaHash")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    actions: Actions::of(objects.and_then(|objects| objects.get(&name))),
                    schema,
                    name,
                })
            })
            .collect();
        collections.sort_by(|a, b| a.name.cmp(&b.name));
        collections.dedup_by(|a, b| a.name == b.name);
        let truncated = collections.len() > max_collections;
        collections.truncate(max_collections);
        Self {
            collections,
            truncated,
        }
    }

    /// Reads the caller's catalog through `api` (C11): the definitions, `page[size]=200`, up to
    /// `max_collections`, then `/api/me/permissions`.
    ///
    /// # Errors
    /// The platform's [`ApiError`].
    pub async fn read(api: &dyn Api, max_collections: usize) -> Result<Self, ApiError> {
        let page_size = DEFINITIONS_PAGE_SIZE.min(max_collections.max(1));
        let mut definitions = Vec::new();
        let mut number = 1usize;
        // One more than the bound tells a full catalog from a truncated one.
        while definitions.len() <= max_collections {
            let document = api
                .send(ApiCall::get(
                    &["collection-definitions"],
                    vec![
                        ("page[size]".to_owned(), page_size.to_string()),
                        ("page[number]".to_owned(), number.to_string()),
                    ],
                ))
                .await?;
            let page = match document.get("data") {
                Some(Value::Array(page)) => page.clone(),
                _ => return Err(ApiError::Answer),
            };
            let last = page.len() < page_size || document.pointer("/links/next").is_none();
            definitions.extend(page);
            if last {
                break;
            }
            number += 1;
        }
        let permissions = api
            .send(ApiCall::get(&["me", "permissions"], Vec::new()))
            .await?;
        let attributes = permissions
            .pointer("/data/attributes")
            .cloned()
            .unwrap_or(Value::Null);
        Ok(Self::of(&definitions, &attributes, max_collections))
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

    /// The user collections an action of `tool` may name, by name (C11: system collections are in
    /// no enum).
    pub fn enum_of(&self, tool: &str) -> Vec<&str> {
        let allowed = |actions: Actions| match tool {
            CREATE_RECORD => actions.create,
            UPDATE_RECORD => actions.edit,
            DELETE_RECORD => actions.delete,
            _ => actions.read,
        };
        self.collections
            .iter()
            .filter(|c| !c.system && allowed(c.actions))
            .map(|c| c.name.as_str())
            .collect()
    }

    /// `tools/list`'s `tools` (C12): the seven tools, leaving out one whose enum would be empty.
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
        if tool == LIST_COLLECTIONS {
            return Some(json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "includeSystem": {
                        "type": "boolean",
                        "description": "Also list the system collections the caller may read."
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
                "type": ["string", "null"],
                "pattern": "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
            },
            "description": "Reference fields by name: the target record's id, or null to clear it. The collection's schema marks each with x-kn-ref."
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

    /// The `list_collections` answer (C12), also the resource `kn://collections` (C15).
    pub fn list_collections(&self, include_system: bool) -> Value {
        let collections: Vec<Value> = self
            .collections
            .iter()
            .filter(|c| include_system || !c.system)
            .map(|c| {
                json!({
                    "name": c.name,
                    "displayName": c.display_name,
                    "description": c.description,
                    "system": c.system,
                    "schemaHash": c.schema_hash,
                    "actions": c.actions.names(),
                })
            })
            .collect();
        json!({"collections": collections, "truncated": self.truncated})
    }
}

/// A tool's title, description and annotations (C12; `openWorldHint: false` on all, and an
/// explicit `destructiveHint` on every tool that is not read-only, since MCP defaults it to
/// `true`).
fn describe(tool: &str) -> Option<(&'static str, &'static str, Value)> {
    let read_only = json!({"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false});
    Some(match tool {
        LIST_COLLECTIONS => (
            "List collections",
            "Lists the collections you can read: name, label, description, whether it is a system collection, its schema hash and your actions on it.",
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
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;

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
}
