//! Resources (kn-dev spec p5/14 C15, p5/15 C15): the docs, `kn://collections` and the templates
//! `kn://collections/{name}` and `kn://config-types/{type}`. A doc is package data:
//! `kn-mcp/docs/agents/index.json` and its markdown files, embedded in the binary. A collection or
//! config type resource is read as the caller, through the delegated token, so one the caller
//! cannot read, or one of another tenant, is JSON-RPC `-32002` exactly as an unknown name is, and
//! a hidden field is absent.
//! Kn-dev spec p5/16 C11 adds the template `kn://flows/{name}` (`describe_flow`'s answer, read as
//! the caller: a flow the caller may not launch is `-32002`, kn-dev spec p8/19 R22) and C18 the
//! doc `automation`.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::metrics::Metrics;
use crate::parts::{Needs, Source};
use crate::platform::{Api, ApiCall, ApiError};
use crate::servers::Address;

/// The docs index, embedded.
pub const INDEX: &str = include_str!("../../../docs/agents/index.json");

/// Each doc file of [`INDEX`], embedded, by file name.
pub const FILES: [(&str, &str); 15] = [
    ("api.md", include_str!("../../../docs/agents/api.md")),
    (
        "records.md",
        include_str!("../../../docs/agents/records.md"),
    ),
    (
        "collections.md",
        include_str!("../../../docs/agents/collections.md"),
    ),
    (
        "configuration.md",
        include_str!("../../../docs/agents/configuration.md"),
    ),
    ("views.md", include_str!("../../../docs/agents/views.md")),
    (
        "list-views.md",
        include_str!("../../../docs/agents/list-views.md"),
    ),
    ("menus.md", include_str!("../../../docs/agents/menus.md")),
    ("flows.md", include_str!("../../../docs/agents/flows.md")),
    (
        "packages.md",
        include_str!("../../../docs/agents/packages.md"),
    ),
    (
        "automation.md",
        include_str!("../../../docs/agents/automation.md"),
    ),
    (
        "operations.md",
        include_str!("../../../docs/agents/operations.md"),
    ),
    (
        "view-app.md",
        include_str!("../../../docs/agents/view-app.md"),
    ),
    // Kn-dev spec p8/09 R17.
    (
        "metrics.md",
        include_str!("../../../docs/agents/metrics.md"),
    ),
    // Kn-dev spec p11/01 R47.
    (
        "reports.md",
        include_str!("../../../docs/agents/reports.md"),
    ),
    (
        "administration.md",
        include_str!("../../../docs/agents/administration.md"),
    ),
];

/// The resource of the collections list.
pub const COLLECTIONS_URI: &str = "kn://collections";
/// A collection resource's prefix.
pub const COLLECTION_PREFIX: &str = "kn://collections/";
/// A doc's prefix.
pub const DOC_PREFIX: &str = "kn://docs/";
/// The collection template.
pub const COLLECTION_TEMPLATE: &str = "kn://collections/{name}";
/// A config type resource's prefix (spec p5/15 C15).
pub const CONFIG_TYPE_PREFIX: &str = "kn://config-types/";
/// The config type template (spec p5/15 C15).
pub const CONFIG_TYPE_TEMPLATE: &str = "kn://config-types/{type}";
/// A flow resource's prefix (spec p5/16 C11).
pub const FLOW_PREFIX: &str = "kn://flows/";
/// The flow template (spec p5/16 C11).
pub const FLOW_TEMPLATE: &str = "kn://flows/{name}";

const JSON: &str = "application/json";
const MARKDOWN: &str = "text/markdown";

/// One entry of [`INDEX`].
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Doc {
    /// `kn://docs/{topic}`.
    pub topic: String,
    /// Its title.
    pub title: String,
    /// What it covers.
    pub description: String,
    /// Its markdown file, beside the index.
    pub file: String,
    /// The addresses it is served at (kn-dev spec p8/41 R28), by [`Address::name`].
    pub addresses: Vec<String>,
}

impl Doc {
    fn is_at(&self, address: Address) -> bool {
        self.addresses.iter().any(|name| name == address.name())
    }
}

/// The docs of [`INDEX`]; an entry whose file is not embedded is left out (a test keeps the two
/// equal).
pub fn docs() -> Vec<Doc> {
    serde_json::from_str::<Vec<Doc>>(INDEX)
        .unwrap_or_default()
        .into_iter()
        .filter(|doc| text_of(&doc.file).is_some())
        .collect()
}

fn text_of(file: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, text)| *text)
}

/// Why `resources/read` has no contents.
#[derive(Clone, Debug, PartialEq)]
pub enum ReadError {
    /// JSON-RPC `-32002`: unknown, unreadable or another tenant's.
    NotFound,
    /// The platform could not answer (JSON-RPC `-32603`).
    Platform(ApiError),
}

/// `resources/list`'s `resources` at `address`: its docs and `kn://collections`.
pub fn list(address: Address) -> Vec<Value> {
    let mut resources = vec![json!({
        "uri": COLLECTIONS_URI,
        "name": "collections",
        "title": "Collections",
        "description": "The collections you can read, with your actions on each (the list_collections answer).",
        "mimeType": JSON,
    })];
    // Kn-dev spec p8/17 R5: the blocks a view may place.
    resources.push(crate::components::resources());
    resources.extend(
        docs()
            .into_iter()
            .filter(|doc| doc.is_at(address))
            .map(|doc| {
                json!({
                    "uri": format!("{DOC_PREFIX}{}", doc.topic),
                    "name": doc.topic,
                    "title": doc.title,
                    "description": doc.description,
                    "mimeType": MARKDOWN,
                })
            }),
    );
    resources
}

/// Whether the template of `prefix` is `address`'s (kn-dev spec p8/41 R28), as the tool that
/// answers the same is.
fn templated(prefix: &str, address: Address) -> bool {
    match prefix {
        CONFIG_TYPE_PREFIX => address.admits(crate::catalog::DESCRIBE_CONFIG_TYPE),
        FLOW_PREFIX => address.admits(crate::automation::DESCRIBE_FLOW),
        _ => true,
    }
}

/// `resources/templates/list`'s `resourceTemplates` at `address`.
pub fn templates(address: Address) -> Vec<Value> {
    let mut templates = vec![
        json!({
            "uriTemplate": COLLECTION_TEMPLATE,
            "name": "collection",
            "title": "A collection",
            "description": "A collection's definition as you see it: its schema, its fields and its related lists (the describe_collection answer).",
            "mimeType": JSON,
        }),
        json!({
            "uriTemplate": CONFIG_TYPE_TEMPLATE,
            "name": "config-type",
            "title": "A config type",
            "description": "A config type's definition as you may read it: its item schema, natural key and references (the describe_config_type answer).",
            "mimeType": JSON,
        }),
        json!({
            "uriTemplate": FLOW_TEMPLATE,
            "name": "flow",
            "title": "A flow",
            "description": "The launch description of a flow you may run: its label, description, collection and the JSON Schema of its input (the describe_flow answer).",
            "mimeType": JSON,
        }),
        crate::components::template(),
    ];
    templates.retain(|template| {
        let uri = template["uriTemplate"].as_str().unwrap_or_default();
        templated(uri.split('{').next().unwrap_or_default(), address)
    });
    templates
}

/// `resources/read` of `uri` as the caller; `source` reads the catalog's parts.
///
/// # Errors
/// [`ReadError`].
pub async fn read(
    uri: &str,
    api: &dyn Api,
    source: &Source<'_>,
    metrics: &Metrics,
) -> Result<Value, ReadError> {
    // Kn-dev spec p8/08 R6: the view app, the one UI resource; any other `ui://` is not found.
    if uri.starts_with(crate::view::UI_SCHEME) {
        return if uri == crate::view::VIEW_URI {
            Ok(crate::view::resource())
        } else {
            Err(ReadError::NotFound)
        };
    }
    if let Some(topic) = uri.strip_prefix(DOC_PREFIX) {
        let doc = docs()
            .into_iter()
            .find(|doc| doc.topic == topic && doc.is_at(source.address()))
            .ok_or(ReadError::NotFound)?;
        let text = text_of(&doc.file).ok_or(ReadError::NotFound)?;
        return Ok(contents(uri, MARKDOWN, text.to_owned()));
    }
    // Kn-dev spec p8/17 R5: the components index and one block's descriptor, as the caller.
    if let Some(read) = crate::components::read(uri, api, source, metrics).await {
        return match read {
            Ok(Some(document)) => Ok(contents(uri, JSON, document.to_string())),
            Ok(None) => Err(ReadError::NotFound),
            Err(ApiError::Api { status, .. }) if status.is_client_error() => {
                Err(ReadError::NotFound)
            }
            Err(error) => Err(ReadError::Platform(error)),
        };
    }
    if uri == COLLECTIONS_URI {
        let catalog = source
            .read(Needs::SUMMARY, None)
            .await
            .map_err(ReadError::Platform)?
            .catalog;
        return Ok(contents(
            uri,
            JSON,
            catalog.list_collections(false, None).to_string(),
        ));
    }
    // Kn-dev spec p8/41 R16, R28: refused before any platform request.
    for prefix in [CONFIG_TYPE_PREFIX, FLOW_PREFIX] {
        if uri.starts_with(prefix) && !templated(prefix, source.address()) {
            return Err(ReadError::NotFound);
        }
    }
    if let Some(name) = uri.strip_prefix(FLOW_PREFIX) {
        if name.is_empty() || name.contains('/') {
            return Err(ReadError::NotFound);
        }
        return match crate::automation_tools::describe_flow(api, name).await {
            Ok(Some(described)) => Ok(contents(uri, JSON, described.to_string())),
            Ok(None) => Err(ReadError::NotFound),
            Err(ApiError::Api { status, .. }) if status.is_client_error() => {
                Err(ReadError::NotFound)
            }
            Err(error) => Err(ReadError::Platform(error)),
        };
    }
    let segment = |prefix: &str| {
        uri.strip_prefix(prefix)
            .filter(|name| !name.is_empty() && !name.contains('/'))
    };
    let path: Vec<&str> = if let Some(name) = segment(COLLECTION_PREFIX) {
        vec!["collection-definitions", name]
    } else if let Some(name) = segment(CONFIG_TYPE_PREFIX) {
        // As describe_config_type, as the caller: a member without VIEW_SETUP, a type the caller
        // cannot read and an unknown type are all the platform's 4xx, so all -32002.
        vec!["admin", "config", "types", name]
    } else {
        return Err(ReadError::NotFound);
    };
    match api.send(ApiCall::get(&path, Vec::new())).await {
        Ok(document) => Ok(contents(uri, JSON, document.to_string())),
        Err(ApiError::Api { status, .. }) if status.is_client_error() => Err(ReadError::NotFound),
        Err(error) => Err(ReadError::Platform(error)),
    }
}

fn contents(uri: &str, mime_type: &str, text: String) -> Value {
    json!({"contents": [{"uri": uri, "mimeType": mime_type, "text": text}]})
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::tools::tests::Fake;
    use http::StatusCode;
    use std::collections::BTreeSet;

    /// Spec p5/14 C15, p5/15 C15: the index lists exactly the markdown files of `docs/agents/`,
    /// each embedded once, with the three record topics and the six configuration topics.
    #[test]
    fn index_equals_the_files() {
        let index: Vec<Doc> = serde_json::from_str(INDEX).unwrap();
        let indexed: BTreeSet<&str> = index.iter().map(|doc| doc.file.as_str()).collect();
        let embedded: BTreeSet<&str> = FILES.iter().map(|(name, _)| *name).collect();
        assert_eq!(indexed, embedded);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/agents");
        let on_disk: BTreeSet<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".md"))
            .collect();
        assert_eq!(
            on_disk,
            embedded.iter().map(|name| (*name).to_owned()).collect()
        );
        let topics: Vec<&str> = index.iter().map(|doc| doc.topic.as_str()).collect();
        assert_eq!(
            topics,
            [
                "api",
                "records",
                "collections",
                "configuration",
                "views",
                "list-views",
                "menus",
                "flows",
                "packages",
                "automation",
                "operations",
                "view-app",
                "metrics",
                "reports",
                "administration"
            ]
        );
        assert_eq!(docs().len(), 15);
        // Spec p5/15 C15: each configuration doc names the config types it covers and points to
        // describe_config_type for the schema.
        for topic in [
            "configuration",
            "views",
            "list-views",
            "menus",
            "flows",
            "packages",
        ] {
            let doc = docs().into_iter().find(|doc| doc.topic == topic).unwrap();
            let text = text_of(&doc.file).unwrap();
            assert!(text.contains("describe_config_type"), "{topic}");
            assert!(text.contains("Config types"), "{topic}");
        }
        for (_, text) in FILES {
            assert!(text.len() > 100);
        }
    }

    /// Kn-dev spec p8/06 R20: the `administration` topic is listed and served, and says what a
    /// draft does, how the person approves it, that no secret comes back, and that a plan protects
    /// nothing with the person's own CLI profile.
    #[test]
    fn administration_doc_is_listed() {
        let doc = docs()
            .into_iter()
            .find(|doc| doc.topic == "administration")
            .expect("the administration topic");
        assert_eq!(doc.file, "administration.md");
        assert!(
            list(Address::Admin)
                .iter()
                .any(|r| r["uri"] == "kn://docs/administration")
        );
        let text = text_of(&doc.file).unwrap();
        for needed in [
            "read-only grants",
            "MANAGE_USERS",
            "MANAGE_CONNECTED_APPS",
            "MANAGE_SANDBOXES",
            "A draft changes nothing",
            "kelta approve",
            "get_operation_plan",
            "No secret comes back",
            "own CLI profile",
            "protects nothing",
        ] {
            assert!(text.contains(needed), "{needed}");
        }
        let instructions = include_str!("../../../instructions-admin.md");
        assert!(instructions.contains("kn://docs/administration"));
        assert!(instructions.contains("draft_*"));
    }

    fn uris(address: Address) -> Vec<String> {
        list(address)
            .iter()
            .map(|r| r["uri"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn the_list_names_the_docs_and_the_collections() {
        for address in Address::ALL {
            let uris = uris(address);
            assert_eq!(uris[..2], ["kn://collections", "kn://components"]);
            assert!(
                uris.iter()
                    .all(|uri| !uri.starts_with(crate::view::UI_SCHEME))
            );
            assert_eq!(templates(address)[0]["uriTemplate"], COLLECTION_TEMPLATE);
        }
    }

    /// Kn-dev spec p8/41 R17: each address lists the documents of its own tools, and answers no
    /// other's.
    #[tokio::test]
    async fn docs_follow_the_address() {
        let topics = |address| -> Vec<String> {
            uris(address)
                .iter()
                .filter_map(|uri| uri.strip_prefix("kn://docs/").map(str::to_owned))
                .collect()
        };
        assert_eq!(
            topics(Address::User),
            [
                "api",
                "records",
                "collections",
                "automation",
                "operations",
                "view-app",
                "metrics",
                "reports"
            ]
        );
        assert_eq!(
            topics(Address::Admin),
            [
                "api",
                "records",
                "collections",
                "configuration",
                "views",
                "list-views",
                "menus",
                "flows",
                "packages",
                "operations",
                "view-app",
                "administration"
            ]
        );
        let fake = Fake::new(Vec::new());
        for doc in docs() {
            let uri = format!("kn://docs/{}", doc.topic);
            for address in Address::ALL {
                let read = read_at(&uri, &fake, 500, address).await;
                assert_eq!(
                    read.is_ok(),
                    topics(address).contains(&doc.topic),
                    "{address:?} {uri}"
                );
            }
        }
        assert!(fake.requests.lock().unwrap().is_empty());
    }

    /// Kn-dev spec p8/41 R17: the config types are the admin address's: the other neither offers
    /// the template nor asks the platform. A flow is the user address's.
    #[tokio::test]
    async fn config_types_are_the_admin_addresss() {
        let offered = |address: Address, template: &str| {
            templates(address)
                .iter()
                .any(|t| t["uriTemplate"] == template)
        };
        assert!(offered(Address::Admin, CONFIG_TYPE_TEMPLATE));
        assert!(!offered(Address::User, CONFIG_TYPE_TEMPLATE));
        assert!(offered(Address::User, FLOW_TEMPLATE));
        assert!(!offered(Address::Admin, FLOW_TEMPLATE));
        let fake = Fake::new(Vec::new());
        for (uri, address) in [
            ("kn://config-types/flows", Address::User),
            ("kn://flows/alpha", Address::Admin),
        ] {
            assert_eq!(
                read_at(uri, &fake, 500, address).await,
                Err(ReadError::NotFound),
                "{uri}"
            );
        }
        assert!(fake.requests.lock().unwrap().is_empty());
    }

    /// Reads `uri` at the address that has it.
    async fn read_as(uri: &str, fake: &Fake, max_collections: usize) -> Result<Value, ReadError> {
        let address = if uri.starts_with("kn://config-types") {
            Address::Admin
        } else {
            Address::User
        };
        read_at(uri, fake, max_collections, address).await
    }

    async fn read_at(
        uri: &str,
        fake: &Fake,
        max_collections: usize,
        address: Address,
    ) -> Result<Value, ReadError> {
        let bounds = crate::parts::Bounds {
            catalog: crate::catalog::Limits {
                max_collections,
                address,
                ..crate::catalog::Limits::default()
            },
            automation: crate::automation::Limits::default(),
        };
        let metrics = Metrics::global();
        let source = Source::new(fake, bounds, crate::tree::Reach::ROOT, &metrics);
        read(uri, fake, &source, &metrics).await
    }

    /// Spec p5/15 C15: `kn://config-types/{type}` is `describe_config_type` as the caller: its
    /// document as served, and a 403 (a member, an unreadable type) or a 404 (unknown) is -32002.
    #[tokio::test]
    async fn config_type_template_reads_as_the_caller() {
        let described = json!({"data": {"type": "config-types", "id": "global-picklists",
            "attributes": {"schema": {"type": "object"}}}});
        let fake = Fake::new(vec![
            Ok(described.clone()),
            Err(ApiError::Api {
                status: StatusCode::FORBIDDEN,
                errors: Vec::new(),
            }),
            Err(ApiError::Api {
                status: StatusCode::NOT_FOUND,
                errors: Vec::new(),
            }),
            Err(ApiError::Unavailable),
        ]);
        let read = read_as("kn://config-types/global-picklists", &fake, 500)
            .await
            .unwrap();
        assert_eq!(read["contents"][0]["mimeType"], JSON);
        assert_eq!(
            serde_json::from_str::<Value>(read["contents"][0]["text"].as_str().unwrap()).unwrap(),
            described
        );
        assert_eq!(
            read_as("kn://config-types/profile-system-permissions", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read_as("kn://config-types/no-such-type", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read_as("kn://config-types/down", &fake, 500).await,
            Err(ReadError::Platform(ApiError::Unavailable))
        );
        assert_eq!(
            read_as("kn://config-types/", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read_as("kn://config-types/a/b", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert_eq!(
            sent[0].segments,
            ["admin", "config", "types", "global-picklists"]
        );
        assert!(sent.iter().all(|call| call.query.is_empty()));
    }

    #[tokio::test]
    async fn reads_docs_and_collections_as_the_caller() {
        let fake = Fake::new(vec![
            Ok(json!({"data": {"type": "collection-definitions", "id": "orders"}})),
            Err(ApiError::Api {
                status: StatusCode::NOT_FOUND,
                errors: Vec::new(),
            }),
            Err(ApiError::Timeout),
        ]);
        let doc = read_as("kn://docs/api", &fake, 500).await.unwrap();
        assert_eq!(doc["contents"][0]["mimeType"], MARKDOWN);
        assert_eq!(
            read_as("kn://docs/nope", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        let orders = read_as("kn://collections/orders", &fake, 500)
            .await
            .unwrap();
        assert_eq!(orders["contents"][0]["mimeType"], JSON);
        assert_eq!(
            read_as("kn://collections/theirs", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read_as("kn://collections/slow", &fake, 500).await,
            Err(ReadError::Platform(ApiError::Timeout))
        );
        assert_eq!(
            read_as("kn://openapi.json", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read_as("kn://collections/a/b", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["collection-definitions", "orders"]);
        assert_eq!(sent.len(), 3);
    }

    /// Spec p5/16 C11, kn-dev spec p8/19 R22: a flow the caller may not launch (the platform's
    /// `403`, or no row of `launchable-flows`) is `-32002`, as an unknown name is; a launchable one
    /// is `describe_flow`'s answer.
    #[tokio::test]
    async fn an_unreadable_flow_is_32002() {
        let fake = Fake::new(vec![
            Err(ApiError::Api {
                status: StatusCode::FORBIDDEN,
                errors: Vec::new(),
            }),
            Ok(json!({"data": []})),
            Ok(
                json!({"data": [{"type": "launchable-flows", "id": "f-1", "attributes": {
                "name": "alpha", "inputSchema": {"type": "object"}}}]}),
            ),
        ]);
        assert_eq!(
            read_as("kn://flows/alpha", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read_as("kn://flows/theirs", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        let read = read_as("kn://flows/alpha", &fake, 500).await.unwrap();
        let text = read["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"inputSchema\""), "{text}");
        assert!(!text.contains("definition"), "{text}");
        let sent = fake.requests.lock().unwrap().clone();
        assert!(
            sent.iter()
                .all(|call| call.segments == ["launchable-flows"]),
            "{sent:?}"
        );
    }

    fn doc(name: &str) -> &'static str {
        FILES.iter().find(|(file, _)| *file == name).unwrap().1
    }

    /// The fenced `json` blocks of a doc that are view definitions.
    fn definitions(text: &str) -> Vec<Value> {
        text.split("```json")
            .skip(1)
            .filter_map(|rest| rest.split("```").next())
            .map(|block| {
                serde_json::from_str::<Value>(block).unwrap_or_else(|e| panic!("{e}: {block}"))
            })
            .filter(|value| value.get("schemaVersion").is_some())
            .collect()
    }

    /// Kn-dev spec p8/17 R6: each example definition of `kn://docs/views` checks against the
    /// seeded catalog, as a saved view of a reader of `orders`.
    #[test]
    fn views_doc_examples_check() {
        let catalog = crate::catalog::Catalog::of(
            &[crate::catalog::tests::definition(
                "orders",
                false,
                json!({"type": "object", "required": ["name"], "properties": {
                    "name": {"type": "string"}, "amount": {"type": "number"},
                    "status": {"type": "string", "enum": ["open", "won"]}}}),
            )],
            &json!({"systemPermissions": {}, "fieldPermissions": {}, "objectPermissions": {"orders":
                {"canCreate": true, "canRead": true, "canEdit": true, "canDelete": false}}}),
            500,
        );
        let examples = definitions(doc("views.md"));
        assert!(examples.len() >= 5, "{} examples", examples.len());
        for example in examples {
            let routes = BTreeSet::from(["orders.list".to_owned()]);
            let problems = crate::view::check_saved(&catalog, &example, routes);
            assert!(problems.is_empty(), "{problems:?} in {example}");
        }
    }

    /// Kn-dev spec p8/17 R6: the guide shows a button that runs a flow.
    #[test]
    fn views_doc_names_the_flow_button() {
        let text = doc("views.md");
        let button = definitions(text).into_iter().find(|example| {
            example["actions"].as_object().is_some_and(|actions| {
                actions
                    .values()
                    .any(|a| a["adapter"] == "flow" && a["operation"] == "flow.launch")
            })
        });
        let button = button.expect("no flow.launch example");
        assert_eq!(button["nodes"][0]["type"], "kn.button");
        assert!(text.contains("MANAGE_WORKFLOWS"));
        assert!(text.contains("describe_view_components"));
    }

    /// Kn-dev spec p8/17 R6, R9: the guide no longer says a view is checked only at apply.
    #[test]
    fn views_doc_has_no_apply_only_claim() {
        let text = doc("views.md");
        assert!(!text.contains("run on the plan's apply"), "{text}");
        assert!(text.contains("The plan checks views and fields"));
    }

    /// Kn-dev spec p8/17 K8: no guide holds a JSON Schema object; each points to
    /// `describe_config_type` or `describe_view_components` instead.
    #[test]
    fn no_doc_copies_a_schema() {
        for (name, text) in FILES {
            for block in text
                .split("```json")
                .skip(1)
                .filter_map(|rest| rest.split("```").next())
            {
                assert!(!block.contains("\"$schema\""), "{name} copies a schema");
                assert!(
                    !block.contains("\"propsSchema\""),
                    "{name} copies a props schema"
                );
                assert!(
                    !(block.contains("\"properties\"") && block.contains("\"type\": \"object\"")),
                    "{name} copies a schema: {block}"
                );
            }
        }
    }
}
