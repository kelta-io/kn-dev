//! Resources (kn-dev spec p5/14 C15): the docs, `kn://collections` and the template
//! `kn://collections/{name}`. A doc is package data: `kn-mcp/docs/agents/index.json` and its
//! markdown files, embedded in the binary. A collection resource is read as the caller, through the
//! delegated token, so a collection the caller cannot read, or one of another tenant, is
//! JSON-RPC `-32002` exactly as an unknown name is, and a hidden field is absent.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::catalog::Catalog;
use crate::platform::{Api, ApiCall, ApiError};

/// The docs index, embedded.
pub const INDEX: &str = include_str!("../../../docs/agents/index.json");

/// Each doc file of [`INDEX`], embedded, by file name.
pub const FILES: [(&str, &str); 3] = [
    ("api.md", include_str!("../../../docs/agents/api.md")),
    (
        "records.md",
        include_str!("../../../docs/agents/records.md"),
    ),
    (
        "collections.md",
        include_str!("../../../docs/agents/collections.md"),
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

/// `resources/list`'s `resources`: the docs and `kn://collections`.
pub fn list() -> Vec<Value> {
    let mut resources = vec![json!({
        "uri": COLLECTIONS_URI,
        "name": "collections",
        "title": "Collections",
        "description": "The collections you can read, with your actions on each (the list_collections answer).",
        "mimeType": JSON,
    })];
    resources.extend(docs().into_iter().map(|doc| {
        json!({
            "uri": format!("{DOC_PREFIX}{}", doc.topic),
            "name": doc.topic,
            "title": doc.title,
            "description": doc.description,
            "mimeType": MARKDOWN,
        })
    }));
    resources
}

/// `resources/templates/list`'s `resourceTemplates`.
pub fn templates() -> Vec<Value> {
    vec![json!({
        "uriTemplate": COLLECTION_TEMPLATE,
        "name": "collection",
        "title": "A collection",
        "description": "A collection's definition as you see it: its schema, its fields and its related lists (the describe_collection answer).",
        "mimeType": JSON,
    })]
}

/// `resources/read` of `uri` as the caller (`max_collections`: the install's setting).
///
/// # Errors
/// [`ReadError`].
pub async fn read(uri: &str, api: &dyn Api, max_collections: usize) -> Result<Value, ReadError> {
    if let Some(topic) = uri.strip_prefix(DOC_PREFIX) {
        let doc = docs()
            .into_iter()
            .find(|doc| doc.topic == topic)
            .ok_or(ReadError::NotFound)?;
        let text = text_of(&doc.file).ok_or(ReadError::NotFound)?;
        return Ok(contents(uri, MARKDOWN, text.to_owned()));
    }
    if uri == COLLECTIONS_URI {
        let catalog = Catalog::read(api, max_collections)
            .await
            .map_err(ReadError::Platform)?;
        return Ok(contents(
            uri,
            JSON,
            catalog.list_collections(false).to_string(),
        ));
    }
    let name = uri
        .strip_prefix(COLLECTION_PREFIX)
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .ok_or(ReadError::NotFound)?;
    match api
        .send(ApiCall::get(&["collection-definitions", name], Vec::new()))
        .await
    {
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

    /// C15: the index lists exactly the markdown files of `docs/agents/`, each embedded once,
    /// with the three topics this slice ships.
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
        assert_eq!(topics, ["api", "records", "collections"]);
        assert_eq!(docs().len(), 3);
        for (_, text) in FILES {
            assert!(text.len() > 100);
        }
    }

    #[test]
    fn the_list_names_the_docs_and_the_collections() {
        let uris: Vec<String> = list()
            .iter()
            .map(|r| r["uri"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            uris,
            [
                "kn://collections",
                "kn://docs/api",
                "kn://docs/records",
                "kn://docs/collections"
            ]
        );
        assert_eq!(templates()[0]["uriTemplate"], COLLECTION_TEMPLATE);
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
        let doc = read("kn://docs/api", &fake, 500).await.unwrap();
        assert_eq!(doc["contents"][0]["mimeType"], MARKDOWN);
        assert_eq!(
            read("kn://docs/nope", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        let orders = read("kn://collections/orders", &fake, 500).await.unwrap();
        assert_eq!(orders["contents"][0]["mimeType"], JSON);
        assert_eq!(
            read("kn://collections/theirs", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read("kn://collections/slow", &fake, 500).await,
            Err(ReadError::Platform(ApiError::Timeout))
        );
        assert_eq!(
            read("kn://openapi.json", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        assert_eq!(
            read("kn://collections/a/b", &fake, 500).await,
            Err(ReadError::NotFound)
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["collection-definitions", "orders"]);
        assert_eq!(sent.len(), 3);
    }
}
