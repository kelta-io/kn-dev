//! `tools/call` (kn-dev spec p5/14 C12, C13; p5/15 C3–C5): the arguments are checked against the
//! tool's `inputSchema` first (its collection or type enum included), then each record tool is one
//! request of the record API as the caller (the config tools are [`crate::config_tools`]), and the platform's answer becomes the result: a `2xx` document as
//! `structuredContent` (and as text), an error as `isError: true` with `{status, errors}`. No
//! result holds a token or a header value: the token stays inside [`crate::platform::Platform`]
//! and only an answer's document or `errors` reaches a result.

use std::time::Instant;

use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::catalog::{
    APPLY_CONFIG, CONFIG_TOOL_NAMES, CREATE_RECORD, Catalog, DELETE_RECORD, DESCRIBE_COLLECTION,
    GET_RECORD, LIST_COLLECTIONS, LIST_RECORDS, TOOL_NAMES, UPDATE_RECORD,
};
use crate::describe::{Checked, refusal, size_of};
use crate::metrics::{Metrics, ToolOutcome};
use crate::platform::{Api, ApiCall, ApiError};
use crate::results::Over;

/// A local argument error's code (C13).
pub const INVALID_ARGUMENT: &str = "INVALID_ARGUMENT";
/// A transport failure's code (C13).
pub const PLATFORM_UNAVAILABLE: &str = "PLATFORM_UNAVAILABLE";
/// A deadline's code (C13, C18).
pub const PLATFORM_TIMEOUT: &str = "PLATFORM_TIMEOUT";
/// A result over `max-result-bytes` (C13, C17).
pub const RESULT_TOO_LARGE: &str = "RESULT_TOO_LARGE";

/// A tool call's result (MCP → Tools → Tool result).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    /// `isError`.
    pub is_error: bool,
    /// `structuredContent`.
    pub structured: Value,
    /// The metrics outcome.
    pub outcome: ToolOutcome,
    /// The `text` item, when it is not the structured JSON (kn-dev spec p8/08 R4: `show_view`'s
    /// summary for a client without MCP Apps).
    pub text: Option<String>,
    /// The `content` items in place of the one `text` item: a blob's embedded `resource` (kn-dev
    /// spec p8/05 C5).
    pub content: Option<Box<Value>>,
}

impl ToolResult {
    pub(crate) fn ok(structured: Value) -> Self {
        Self {
            is_error: false,
            structured,
            outcome: ToolOutcome::Ok,
            text: None,
            content: None,
        }
    }

    pub(crate) fn error(status: StatusCode, errors: Vec<Value>, outcome: ToolOutcome) -> Self {
        Self {
            is_error: true,
            structured: json!({"status": status.as_u16(), "errors": errors}),
            outcome,
            text: None,
            content: None,
        }
    }

    /// A tool error kn-mcp decided: `status` with one error of `code`.
    pub(crate) fn local(
        status: StatusCode,
        code: &str,
        detail: String,
        extra: Map<String, Value>,
    ) -> Self {
        let mut error = Map::new();
        error.insert("status".into(), json!(status.as_u16().to_string()));
        error.insert("code".into(), json!(code));
        error.insert("detail".into(), json!(detail));
        error.extend(extra);
        Self::error(status, vec![Value::Object(error)], ToolOutcome::ToolError)
    }

    /// The result object: `structuredContent`, the same JSON as one `text` item (for clients
    /// that read text only) unless the result has a text or `content` of its own, and `isError`.
    pub fn to_json(&self) -> Value {
        if let Some(content) = &self.content {
            return json!({
                "content": content,
                "structuredContent": self.structured,
                "isError": self.is_error,
            });
        }
        let text = self
            .text
            .clone()
            .unwrap_or_else(|| self.structured.to_string());
        json!({
            "content": [{"type": "text", "text": text}],
            "structuredContent": self.structured,
            "isError": self.is_error,
        })
    }
}

/// The tool error of an argument at `pointer` (below `arguments`).
pub(crate) fn invalid(pointer: &str, detail: impl Into<String>) -> ToolResult {
    let mut extra = Map::new();
    extra.insert("source".into(), json!({"pointer": pointer}));
    ToolResult::local(
        StatusCode::BAD_REQUEST,
        INVALID_ARGUMENT,
        detail.into(),
        extra,
    )
}

/// The result of a platform error (C13); `over` is what becomes of a result too large.
pub(crate) fn platform_error(error: ApiError, max_bytes: usize, over: &Over) -> ToolResult {
    match error {
        ApiError::Api { status, errors } => {
            let errors = if errors.is_empty() {
                vec![json!({
                    "status": status.as_u16().to_string(),
                    "code": "PLATFORM_ERROR",
                    "title": status.canonical_reason().unwrap_or("Error"),
                })]
            } else {
                errors
            };
            ToolResult::error(status, errors, ToolOutcome::PlatformError)
        }
        ApiError::Timeout => {
            let mut result = ToolResult::local(
                StatusCode::GATEWAY_TIMEOUT,
                PLATFORM_TIMEOUT,
                "The platform did not answer before the call's deadline.".into(),
                Map::new(),
            );
            result.outcome = ToolOutcome::PlatformError;
            result
        }
        ApiError::TooLarge => over.answer(None, None, max_bytes),
        ApiError::Unavailable | ApiError::Answer => {
            let mut result = ToolResult::local(
                StatusCode::BAD_GATEWAY,
                PLATFORM_UNAVAILABLE,
                "The platform could not be reached.".into(),
                Map::new(),
            );
            result.outcome = ToolOutcome::PlatformError;
            result
        }
    }
}

/// The problems of `arguments` against `schema`, each `(pointer, detail)`, in order (kn-dev spec
/// p8/41 R8), compiled for this call: a small schema built for the caller.
pub fn problems(schema: &Value, arguments: &Value) -> Vec<(String, String)> {
    crate::describe::problems(schema, arguments)
}

/// One `tools/call` (C13): `None` when `name` is no tool of this caller's catalog (JSON-RPC
/// `-32602`, the transport's), else the result. `max_bytes` is the install's `max-result-bytes`.
pub async fn call(
    catalog: &Catalog,
    api: &dyn Api,
    name: &str,
    arguments: &Value,
    max_bytes: usize,
    metrics: &Metrics,
) -> Option<ToolResult> {
    let tool = TOOL_NAMES.iter().copied().find(|t| *t == name)?;
    let checked = catalog.checked(tool)?;
    let started = Instant::now();
    let result = run(catalog, api, tool, &checked, arguments, max_bytes).await;
    metrics.tool_call(tool, result.outcome, started.elapsed());
    Some(result)
}

async fn run(
    catalog: &Catalog,
    api: &dyn Api,
    tool: &'static str,
    checked: &Checked,
    arguments: &Value,
    max_bytes: usize,
) -> ToolResult {
    // Spec p5/15 C5: an apply repeats a plan the agent read, so its digest is checked first.
    if tool == APPLY_CONFIG && arguments.get("planDigest").is_none() {
        return invalid(
            "/planDigest",
            "apply_config applies a plan: call plan_config with the same request, show the person its steps, then send its digest as planDigest",
        );
    }
    if let Some(refused) = refusal(checked.problems(arguments)) {
        return refused;
    }
    if CONFIG_TOOL_NAMES.contains(&tool) {
        return crate::config_tools::run(catalog, api, tool, arguments, max_bytes).await;
    }
    let request = match request_of(catalog, tool, arguments) {
        Ok(Some(request)) => request,
        Ok(None) => {
            return local_answer(catalog, tool, arguments, max_bytes);
        }
        Err(result) => return result,
    };
    let collection = string(arguments, "collection");
    let id = string(arguments, "id");
    let over = Over::of(tool, arguments);
    match api.send(request).await {
        Ok(document) if tool == DELETE_RECORD => {
            let _ = document;
            ToolResult::ok(json!({"deleted": {"type": collection, "id": id}}))
        }
        // Kn-dev spec p8/37 R20, R22: the compact form, unless the call asks for all of it.
        Ok(document) if tool == DESCRIBE_COLLECTION && string(arguments, "detail") != "full" => {
            let attributes = document.pointer("/data/attributes");
            let compact = crate::compact::of(attributes.unwrap_or(&Value::Null));
            sized(ToolResult::ok(compact), max_bytes, &over)
        }
        Ok(document) => sized(ToolResult::ok(document), max_bytes, &over),
        Err(error) => platform_error(error, max_bytes, &over),
    }
}

/// `result`, or what `over` answers in its place when it is over `max_bytes` serialized.
pub(crate) fn sized(result: ToolResult, max_bytes: usize, over: &Over) -> ToolResult {
    // A result with `content` of its own (a blob, kn-dev spec p8/05 C5) counts it too.
    let size = size_of(&result.structured).saturating_add(
        result
            .content
            .as_ref()
            .map_or(0, |content| size_of(content)),
    );
    if size > max_bytes {
        over.answer(Some(&result.structured), Some(size), max_bytes)
    } else {
        result
    }
}

/// The answer of a tool kn-mcp answers from the catalog it already read: `list_collections`, whose
/// entries are cut to their names over the bound (kn-dev spec p8/41 R21).
fn local_answer(catalog: &Catalog, tool: &str, arguments: &Value, max_bytes: usize) -> ToolResult {
    let include_system = arguments
        .get("includeSystem")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let search = arguments.get("search").and_then(Value::as_str);
    debug_assert_eq!(tool, LIST_COLLECTIONS);
    let mut answer = catalog.list_collections(include_system, search);
    if size_of(&answer) > max_bytes {
        crate::catalog::shorten(&mut answer);
    }
    sized(
        ToolResult::ok(answer),
        max_bytes,
        &Over::of(tool, arguments),
    )
}

pub(crate) fn string<'a>(arguments: &'a Value, key: &str) -> &'a str {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn strings(arguments: &Value, key: &str) -> Option<String> {
    let values: Vec<&str> = arguments
        .get(key)?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    (!values.is_empty()).then(|| values.join(","))
}

/// The request of `tool` (C12): `Ok(None)` for a tool kn-mcp answers itself, `Err` for an
/// argument the schema cannot say is wrong (a filter value, a relationship of no reference).
///
/// # Errors
/// The tool error of the argument.
pub fn request_of(
    catalog: &Catalog,
    tool: &str,
    arguments: &Value,
) -> Result<Option<ApiCall>, ToolResult> {
    let collection = string(arguments, "collection");
    let id = string(arguments, "id");
    Ok(Some(match tool {
        LIST_COLLECTIONS => return Ok(None),
        DESCRIBE_COLLECTION => ApiCall::get(&["collection-definitions", collection], Vec::new()),
        LIST_RECORDS => ApiCall::get(&[collection], list_query(collection, arguments)?),
        GET_RECORD => ApiCall::get(&[collection, id], read_query(collection, arguments)),
        CREATE_RECORD => ApiCall::new(
            Method::POST,
            &[collection],
            Vec::new(),
            Some(document(catalog, collection, None, arguments)?),
        ),
        UPDATE_RECORD => ApiCall::new(
            Method::PATCH,
            &[collection, id],
            Vec::new(),
            Some(document(catalog, collection, Some(id), arguments)?),
        ),
        DELETE_RECORD => ApiCall::new(Method::DELETE, &[collection, id], Vec::new(), None),
        _ => return Err(invalid("", "unknown tool")),
    }))
}

/// `fields[<collection>]` and `include` of a read.
fn read_query(collection: &str, arguments: &Value) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if let Some(fields) = strings(arguments, "fields") {
        pairs.push((format!("fields[{collection}]"), fields));
    }
    if let Some(include) = strings(arguments, "include") {
        pairs.push(("include".to_owned(), include));
    }
    pairs
}

/// The list grammar's query of `list_records` (kn-core `docs/query.md` → The list grammar).
///
/// # Errors
/// A filter value that is neither a scalar, an array of scalars nor an operator object.
pub fn list_query(
    collection: &str,
    arguments: &Value,
) -> Result<Vec<(String, String)>, ToolResult> {
    let mut pairs = Vec::new();
    if let Some(filter) = arguments.get("filter").and_then(Value::as_object) {
        pairs.extend(filter_pairs(filter)?);
    }
    if let Some(sort) = strings(arguments, "sort") {
        pairs.push(("sort".to_owned(), sort));
    }
    pairs.extend(read_query(collection, arguments));
    if let Some(page) = arguments.get("page").and_then(Value::as_object) {
        for key in ["number", "size"] {
            if let Some(value) = page.get(key).and_then(Value::as_u64) {
                pairs.push((format!("page[{key}]"), value.to_string()));
            }
        }
    }
    Ok(pairs)
}

/// `filter` (C12): `{field: value}` is `filter[field]=value`, `{field: {operator: value}}` is
/// `filter[field][operator]=value`, an array value is joined with commas.
///
/// # Errors
/// A value that cannot be a query value, at its pointer.
pub fn filter_pairs(filter: &Map<String, Value>) -> Result<Vec<(String, String)>, ToolResult> {
    let mut pairs = Vec::new();
    for (field, condition) in filter {
        let pointer = format!("/filter/{}", escape(field));
        match condition {
            Value::Object(operators) => {
                for (operator, value) in operators {
                    let at = format!("{pointer}/{}", escape(operator));
                    pairs.push((
                        format!("filter[{field}][{operator}]"),
                        query_value(value, &at)?,
                    ));
                }
            }
            value => pairs.push((format!("filter[{field}]"), query_value(value, &pointer)?)),
        }
    }
    Ok(pairs)
}

pub(crate) fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

fn query_value(value: &Value, pointer: &str) -> Result<String, ToolResult> {
    let scalar = |value: &Value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some("null".to_owned()),
        Value::Array(_) | Value::Object(_) => None,
    };
    match value {
        Value::Array(items) => items
            .iter()
            .map(scalar)
            .collect::<Option<Vec<String>>>()
            .map(|items| items.join(",")),
        value => scalar(value),
    }
    .ok_or_else(|| {
        invalid(
            pointer,
            "a filter value is a string, a number, a boolean, null or an array of them",
        )
    })
}

/// The JSON:API document of a create or an update (C12): `attributes` as given, each
/// relationship `{data: {type: <x-kn-ref.type>, id}}` (or `{data: null}`).
///
/// # Errors
/// A relationship that is not a reference field of the collection in the caller's view.
pub fn document(
    catalog: &Catalog,
    collection: &str,
    id: Option<&str>,
    arguments: &Value,
) -> Result<Value, ToolResult> {
    let mut data = Map::new();
    data.insert("type".into(), json!(collection));
    if let Some(id) = id {
        data.insert("id".into(), json!(id));
    }
    if let Some(attributes) = arguments.get("attributes") {
        data.insert("attributes".into(), attributes.clone());
    }
    if let Some(relationships) = arguments.get("relationships").and_then(Value::as_object) {
        data.insert(
            "relationships".into(),
            linkage(catalog, collection, relationships)?,
        );
    }
    Ok(json!({"data": data}))
}

/// `relationships` as JSON:API linkage.
///
/// # Errors
/// A field that is no by-id reference of `collection`, at `/relationships/<field>`.
pub fn linkage(
    catalog: &Catalog,
    collection: &str,
    relationships: &Map<String, Value>,
) -> Result<Value, ToolResult> {
    let definition = catalog.collection(collection);
    let mut out = Map::new();
    for (field, target) in relationships {
        let pointer = format!("/relationships/{}", escape(field));
        // A reference whose type the record names (kn-dev spec p8/25 R16) is given whole.
        if let Some(object) = target.as_object()
            && object.len() == 2
            && object.get("type").is_some_and(Value::is_string)
            && object.get("id").is_some_and(Value::is_string)
        {
            out.insert(field.clone(), json!({"data": target}));
            continue;
        }
        let Some(target_type) = definition.and_then(|c| c.relationship_type(field)) else {
            return Err(invalid(
                &pointer,
                format!(
                    "{field} is not a reference field of {collection}; set other fields in attributes"
                ),
            ));
        };
        let data = match target {
            Value::Null => Value::Null,
            Value::String(id) => json!({"type": target_type, "id": id}),
            _ => return Err(invalid(&pointer, "a relationship is a record id or null")),
        };
        out.insert(field.clone(), json!({"data": data}));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use crate::catalog::tests::definition;
    use futures::future::BoxFuture;
    use std::sync::Mutex;

    /// A platform that records each request and answers from a list, in order.
    pub(crate) struct Fake {
        pub(crate) requests: Mutex<Vec<ApiCall>>,
        answers: Mutex<Vec<Result<Value, ApiError>>>,
        /// The answers of these paths, before [`Self::answers`].
        at: Mutex<std::collections::BTreeMap<String, Result<Value, ApiError>>>,
        /// The answers of [`Api::bytes`], in order, and the bound of each call.
        blobs: Mutex<Vec<Result<kn_module::client::ModuleBytes, ApiError>>>,
        pub(crate) bounds: Mutex<Vec<usize>>,
    }

    impl Fake {
        pub(crate) fn new(answers: Vec<Result<Value, ApiError>>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                answers: Mutex::new(answers.into_iter().rev().collect()),
                at: Mutex::default(),
                blobs: Mutex::new(Vec::new()),
                bounds: Mutex::new(Vec::new()),
            }
        }

        /// Every request of `path` (its segments joined with `/`) gets `answer`.
        pub(crate) fn answer_at(&self, path: &str, answer: Result<Value, ApiError>) {
            self.at.lock().unwrap().insert(path.to_owned(), answer);
        }

        /// A platform whose [`Api::bytes`] answers `blobs`, in order.
        pub(crate) fn with_blobs(
            blobs: Vec<Result<kn_module::client::ModuleBytes, ApiError>>,
        ) -> Self {
            let fake = Self::new(Vec::new());
            *fake.blobs.lock().unwrap() = blobs.into_iter().rev().collect();
            fake
        }
    }

    impl Api for Fake {
        fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>> {
            let path = call.segments.join("/");
            self.requests.lock().unwrap().push(call);
            if let Some(answer) = self.at.lock().unwrap().get(&path).cloned() {
                return Box::pin(async move { answer });
            }
            let answer = self
                .answers
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(Ok(json!({"data": []})));
            Box::pin(async move { answer })
        }

        fn bytes<'a>(
            &'a self,
            call: ApiCall,
            max_bytes: usize,
        ) -> BoxFuture<'a, Result<kn_module::client::ModuleBytes, ApiError>> {
            self.requests.lock().unwrap().push(call);
            self.bounds.lock().unwrap().push(max_bytes);
            let answer = self
                .blobs
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(Err(ApiError::Answer));
            Box::pin(async move { answer })
        }
    }

    pub(crate) fn catalog() -> Catalog {
        Catalog::of(
            &[definition(
                "orders",
                false,
                json!({"properties": {
                    "title": {"type": "string"},
                    "customer": {"type": "string", "x-kn-ref": {"type": "customers", "by": "id"}}
                }}),
            )],
            &json!({}),
            500,
        )
    }

    async fn run_tool(fake: &Fake, tool: &str, arguments: Value) -> ToolResult {
        call(
            &catalog(),
            fake,
            tool,
            &arguments,
            1_048_576,
            &Metrics::global(),
        )
        .await
        .unwrap()
    }

    /// C12: filter, sort, fields, include and page in the list grammar.
    #[test]
    fn filter_translation() {
        let arguments = json!({
            "collection": "orders",
            "filter": {"title": {"starts": "mcp-"}, "status": "OPEN", "id": {"in": ["a", "b"]}, "count": {"gt": 3}},
            "sort": ["-title", "createdAt"],
            "fields": ["title"],
            "include": ["createdBy"],
            "page": {"number": 2, "size": 5}
        });
        let pairs = list_query("orders", &arguments).unwrap();
        let mut filters: Vec<(String, String)> = pairs
            .iter()
            .filter(|(key, _)| key.starts_with("filter["))
            .cloned()
            .collect();
        filters.sort();
        assert_eq!(
            filters,
            [
                ("filter[count][gt]".to_owned(), "3".to_owned()),
                ("filter[id][in]".to_owned(), "a,b".to_owned()),
                ("filter[status]".to_owned(), "OPEN".to_owned()),
                ("filter[title][starts]".to_owned(), "mcp-".to_owned()),
            ]
        );
        let rest: Vec<(String, String)> = pairs
            .into_iter()
            .filter(|(key, _)| !key.starts_with("filter["))
            .collect();
        assert_eq!(
            rest,
            [
                ("sort".to_owned(), "-title,createdAt".to_owned()),
                ("fields[orders]".to_owned(), "title".to_owned()),
                ("include".to_owned(), "createdBy".to_owned()),
                ("page[number]".to_owned(), "2".to_owned()),
                ("page[size]".to_owned(), "5".to_owned()),
            ]
        );
        let nested = json!({"collection": "orders", "filter": {"title": {"eq": {"deep": 1}}}});
        let refused = list_query("orders", &nested).unwrap_err();
        assert_eq!(
            refused.structured["errors"][0]["source"]["pointer"],
            "/filter/title/eq"
        );
    }

    /// C12: a relationship is `{data: {type: <x-kn-ref.type>, id}}`; a field that is no reference
    /// is an argument error.
    #[test]
    fn relationships_as_linkage() {
        let id = "0190f5c4-1111-7000-8000-000000000001";
        let arguments = json!({"collection": "orders", "attributes": {"title": "x"}, "relationships": {"customer": id}});
        let body = document(&catalog(), "orders", None, &arguments).unwrap();
        assert_eq!(
            body,
            json!({"data": {"type": "orders", "attributes": {"title": "x"},
                "relationships": {"customer": {"data": {"type": "customers", "id": id}}}}})
        );
        let cleared =
            json!({"collection": "orders", "id": id, "relationships": {"customer": null}});
        let body = document(&catalog(), "orders", Some(id), &cleared).unwrap();
        assert_eq!(
            body["data"]["relationships"]["customer"],
            json!({"data": null})
        );
        assert_eq!(body["data"]["id"], id);
        let wrong =
            json!({"collection": "orders", "attributes": {}, "relationships": {"title": id}});
        let refused = document(&catalog(), "orders", None, &wrong).unwrap_err();
        assert_eq!(refused.structured["status"], 400);
        assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
        assert_eq!(
            refused.structured["errors"][0]["source"]["pointer"],
            "/relationships/title"
        );
    }

    /// C12: `update_record` needs `attributes` or `relationships`.
    #[tokio::test]
    async fn update_needs_one_member() {
        let fake = Fake::new(Vec::new());
        let id = "0190f5c4-1111-7000-8000-000000000001";
        let result = run_tool(
            &fake,
            UPDATE_RECORD,
            json!({"collection": "orders", "id": id}),
        )
        .await;
        assert!(result.is_error);
        assert_eq!(result.structured["status"], 400);
        assert_eq!(result.structured["errors"][0]["code"], INVALID_ARGUMENT);
        assert!(fake.requests.lock().unwrap().is_empty());
        let fake = Fake::new(vec![Ok(json!({"data": {"type": "orders", "id": id}}))]);
        let result = run_tool(
            &fake,
            UPDATE_RECORD,
            json!({"collection": "orders", "id": id, "attributes": {"title": "y"}}),
        )
        .await;
        assert!(!result.is_error, "{:?}", result.structured);
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].method, Method::PATCH);
        assert_eq!(sent[0].segments, ["orders", id]);
    }

    /// C12: `get_record`'s id may be the display value: it is the path segment as given (the
    /// client percent-encodes it), and core's get resolves it.
    #[tokio::test]
    async fn get_record_by_display_value() {
        let fake = Fake::new(vec![Ok(json!({"data": {"type": "orders", "id": "x"}}))]);
        let result = run_tool(
            &fake,
            GET_RECORD,
            json!({"collection": "orders", "id": "Order 7/A", "fields": ["title"]}),
        )
        .await;
        assert!(!result.is_error);
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["orders", "Order 7/A"]);
        assert_eq!(
            sent[0].query,
            [("fields[orders]".to_owned(), "title".to_owned())]
        );
    }

    /// C13: an argument outside the schema (the enum included) is a tool error and sends nothing.
    #[tokio::test]
    async fn arguments_are_checked_first() {
        let fake = Fake::new(Vec::new());
        for arguments in [
            json!({"collection": "elsewhere"}),
            json!({}),
            json!({"collection": "orders", "extra": 1}),
        ] {
            let result = run_tool(&fake, LIST_RECORDS, arguments.clone()).await;
            assert!(result.is_error, "{arguments}");
            assert_eq!(result.structured["errors"][0]["code"], INVALID_ARGUMENT);
            assert!(result.structured["errors"][0]["source"]["pointer"].is_string());
        }
        assert!(fake.requests.lock().unwrap().is_empty());
        assert!(
            call(
                &catalog(),
                &fake,
                "no_such_tool",
                &json!({}),
                1024,
                &Metrics::global()
            )
            .await
            .is_none()
        );
    }

    /// C13: platform errors, transport failures, deadlines and a large result.
    #[tokio::test]
    async fn results_of_the_platform() {
        let fake = Fake::new(vec![
            Err(ApiError::Api {
                status: StatusCode::BAD_REQUEST,
                errors: vec![
                    json!({"status": "400", "code": "INVALID_FILTER", "source": {"parameter": "filter[x]"}}),
                ],
            }),
            Err(ApiError::Timeout),
            Err(ApiError::Unavailable),
            Ok(
                json!({"data": [{"type": "orders", "id": "1", "attributes": {"title": "y".repeat(5000)}}]}),
            ),
            Ok(Value::Null),
        ]);
        let list = json!({"collection": "orders"});
        let bad = run_tool(&fake, LIST_RECORDS, list.clone()).await;
        assert_eq!(bad.structured["status"], 400);
        assert_eq!(bad.structured["errors"][0]["code"], "INVALID_FILTER");
        assert_eq!(bad.outcome, ToolOutcome::PlatformError);
        let late = run_tool(&fake, LIST_RECORDS, list.clone()).await;
        assert_eq!(late.structured["status"], 504);
        assert_eq!(late.structured["errors"][0]["code"], PLATFORM_TIMEOUT);
        let down = run_tool(&fake, LIST_RECORDS, list.clone()).await;
        assert_eq!(down.structured["status"], 502);
        assert_eq!(down.structured["errors"][0]["code"], PLATFORM_UNAVAILABLE);
        let big = call(
            &catalog(),
            &fake,
            LIST_RECORDS,
            &list,
            1024,
            &Metrics::global(),
        )
        .await
        .unwrap();
        assert_eq!(big.structured["status"], 413);
        assert_eq!(big.structured["errors"][0]["meta"]["maxBytes"], 1024);
        let id = "0190f5c4-1111-7000-8000-000000000001";
        let deleted = run_tool(
            &fake,
            DELETE_RECORD,
            json!({"collection": "orders", "id": id}),
        )
        .await;
        assert_eq!(
            deleted.structured,
            json!({"deleted": {"type": "orders", "id": id}})
        );
        let text = deleted.to_json();
        assert_eq!(text["content"][0]["type"], "text");
        assert_eq!(
            serde_json::from_str::<Value>(text["content"][0]["text"].as_str().unwrap()).unwrap(),
            deleted.structured
        );
    }

    /// R7, C13: a result is the platform's document or errors and nothing else: no token, no
    /// header, even when the platform's error echoes request details it should not.
    #[tokio::test]
    async fn no_result_or_log_holds_the_token() {
        const TOKEN: &str = "kn-delegated-token-0123456789";
        let fake = Fake::new(vec![
            Err(ApiError::Api {
                status: StatusCode::UNAUTHORIZED,
                errors: Vec::new(),
            }),
            Err(ApiError::Unavailable),
            Ok(json!({"data": []})),
        ]);
        let list = json!({"collection": "orders"});
        for _ in 0..3 {
            let result = run_tool(&fake, LIST_RECORDS, list.clone()).await;
            let text = result.to_json().to_string();
            assert!(!text.contains(TOKEN), "{text}");
            assert!(
                !text.to_ascii_lowercase().contains("authorization"),
                "{text}"
            );
            assert!(!text.to_ascii_lowercase().contains("bearer"), "{text}");
        }
        // The seam carries no credential: a request is method, path, query and body only.
        let sent = fake.requests.lock().unwrap().clone();
        assert!(sent.iter().all(|call| !format!("{call:?}").contains(TOKEN)));
    }

    /// C18: the platform client of a route call gives up at the call's `route.deadline`
    /// (epoch milliseconds), before `KN_MODULE_API_TIMEOUT_MS`: a past deadline sends no request,
    /// and a near one ends a slow request at the deadline, as a JSON-RPC error.
    #[tokio::test]
    async fn platform_deadline_is_the_route_deadline_claim() {
        use crate::route_harness::{Harness, message_of};
        let now = || {
            i64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis(),
            )
            .unwrap()
        };
        let list = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"});
        let harness = Harness::start(30_000, std::time::Duration::from_secs(5)).await;
        // A deadline already past: no platform request, an error answer.
        let past = harness.post(&list, Some(now() - 1)).await;
        assert!(message_of(&past).get("error").is_some(), "{:?}", past.body);
        assert_eq!(harness.api_requests(), 0);
        // A deadline 400 ms away: the first reads start together (kn-dev spec p8/37 R4), and the answer comes at the deadline,
        // long before the API's 5 s.
        let started = std::time::Instant::now();
        let near = harness.post(&list, Some(now() + 400)).await;
        let message = message_of(&near);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        assert!(message.get("error").is_some(), "{message}");
        assert_eq!(harness.api_requests(), 5);
        // Without a deadline claim the same request waits for the API.
        let fast = Harness::start(30_000, std::time::Duration::from_millis(10)).await;
        let answered = fast.post(&list, None).await;
        assert!(
            message_of(&answered).get("result").is_some(),
            "{:?}",
            answered.body
        );
    }

    // ---------------------------------------------------------------------------------------
    // Config tools (spec p5/15 C3–C5, C10, C12)
    // ---------------------------------------------------------------------------------------

    use crate::catalog::tests::writer_catalog;
    use crate::catalog::{APPLY_CONFIG, EXPORT_CONFIG, GET_CONFIG_ITEM, PLAN_CONFIG, SEED_RECORDS};
    use crate::config_tools::{
        APPROVAL_FILE, CONFIG_ITEM_NOT_FOUND, SEED_REFERENCE_AMBIGUOUS, SEED_REFERENCE_UNRESOLVED,
    };

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    async fn run_on(catalog: &Catalog, fake: &Fake, tool: &str, arguments: Value) -> ToolResult {
        call(
            catalog,
            fake,
            tool,
            &arguments,
            1_048_576,
            &Metrics::global(),
        )
        .await
        .unwrap()
    }

    fn item(key: &str, deleted: bool) -> Value {
        json!({"type": "config-items", "id": format!("global-picklists/{key}"), "attributes": {
            "configType": "global-picklists", "key": key, "content": {"name": key},
            "provenance": "tenant", "modified": false, "inTree": true, "deleted": deleted
        }})
    }

    /// C3: `get_config_item` is the list filtered by key, and its result the one served resource.
    #[tokio::test]
    async fn get_config_item_is_the_served_resource() {
        let fake = Fake::new(vec![Ok(json!({"data": [item("priority", false)]}))]);
        let result = run_on(
            &writer_catalog(),
            &fake,
            GET_CONFIG_ITEM,
            json!({"type": "global-picklists", "key": "priority"}),
        )
        .await;
        assert!(!result.is_error, "{}", result.structured);
        assert_eq!(result.structured, json!({"data": item("priority", false)}));
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(
            sent[0].segments,
            ["admin", "config", "types", "global-picklists", "items"]
        );
        assert_eq!(
            sent[0].query,
            [("filter[key]".to_owned(), "priority".to_owned())]
        );
    }

    /// C3: a match the tenant deleted is `404 CONFIG_ITEM_NOT_FOUND`.
    #[tokio::test]
    async fn get_config_item_deleted_is_404() {
        let fake = Fake::new(vec![Ok(json!({"data": [item("priority", true)]}))]);
        let result = run_on(
            &writer_catalog(),
            &fake,
            GET_CONFIG_ITEM,
            json!({"type": "global-picklists", "key": "priority"}),
        )
        .await;
        assert!(result.is_error);
        assert_eq!(result.structured["status"], 404);
        assert_eq!(
            result.structured["errors"][0]["code"],
            CONFIG_ITEM_NOT_FOUND
        );
    }

    /// C3: no match, or a match of another key, is `404 CONFIG_ITEM_NOT_FOUND`.
    #[tokio::test]
    async fn get_config_item_missing_is_404() {
        let fake = Fake::new(vec![
            Ok(json!({"data": []})),
            Ok(json!({"data": [item("other", false)]})),
        ]);
        for _ in 0..2 {
            let result = run_on(
                &writer_catalog(),
                &fake,
                GET_CONFIG_ITEM,
                json!({"type": "global-picklists", "key": "priority"}),
            )
            .await;
            assert_eq!(result.structured["status"], 404, "{}", result.structured);
            assert_eq!(
                result.structured["errors"][0]["code"],
                CONFIG_ITEM_NOT_FOUND
            );
            assert_eq!(result.outcome, ToolOutcome::ToolError);
        }
    }

    /// C4: the files form and the items form together are an argument error before any request,
    /// as are an items form with a bundle or `mode: full`; a type outside the enum too.
    #[tokio::test]
    async fn files_and_items_together_is_invalid_argument() {
        let fake = Fake::new(Vec::new());
        let entry = json!({"configType": "global-picklists", "content": {"name": "p"}});
        for (arguments, pointer) in [
            (
                json!({"items": [entry], "files": [], "mode": "merge"}),
                "/files",
            ),
            (json!({"deletes": [], "files": []}), "/files"),
            (json!({"items": [entry], "mode": "full"}), "/mode"),
            (json!({"mode": "merge"}), ""),
            (
                json!({"items": [{"configType": "no-such-type", "content": {}}]}),
                "/items/0/configType",
            ),
            (
                json!({"items": [], "deletes": [{"type": "auth-methods", "key": "password"}]}),
                "/deletes/0/type",
            ),
        ] {
            let result = run_on(&writer_catalog(), &fake, PLAN_CONFIG, arguments.clone()).await;
            assert_eq!(result.structured["status"], 400, "{arguments}");
            assert_eq!(result.structured["errors"][0]["code"], INVALID_ARGUMENT);
            assert_eq!(
                result.structured["errors"][0]["source"]["pointer"], pointer,
                "{arguments}"
            );
        }
        assert!(fake.requests.lock().unwrap().is_empty());
    }

    /// C4: the request is the arguments as the `config-plans` resource, unchanged, and the
    /// answer and the engine's refusals (their pointers) come back unchanged; an empty items form
    /// reaches the server.
    #[tokio::test]
    async fn plan_request_is_sent_verbatim() {
        let plan = json!({"data": {"type": "config-plans", "id": DIGEST, "attributes": {"digest": DIGEST, "empty": false}}});
        let refusal = vec![
            json!({"status": "422", "code": "TREE_INVALID", "source": {"pointer": "/data/attributes/items/0/content/values"}}),
        ];
        let fake = Fake::new(vec![
            Ok(plan.clone()),
            Err(ApiError::Api {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                errors: refusal.clone(),
            }),
        ]);
        let arguments = json!({
            "items": [{"configType": "global-picklists", "content": {"name": "p", "values": [{"value": "low"}]}}],
            "deletes": [{"type": "flows", "key": "old"}],
            "environment": "default"
        });
        let result = run_on(&writer_catalog(), &fake, PLAN_CONFIG, arguments.clone()).await;
        assert_eq!(result.structured, plan);
        let refused = run_on(
            &writer_catalog(),
            &fake,
            PLAN_CONFIG,
            json!({"items": [], "deletes": []}),
        )
        .await;
        assert_eq!(
            refused.structured,
            json!({"status": 422, "errors": refusal})
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].method, Method::POST);
        assert_eq!(sent[0].segments, ["admin", "config", "plans"]);
        assert!(sent[0].query.is_empty());
        assert_eq!(
            sent[0].body,
            Some(json!({"data": {"type": "config-plans", "attributes": arguments}}))
        );
        assert_eq!(
            sent[1].body,
            Some(
                json!({"data": {"type": "config-plans", "attributes": {"items": [], "deletes": []}}})
            )
        );
    }

    /// C5: an apply without `planDigest` is refused at `/planDigest` before any request; with it,
    /// `allowDestructive` is sent only as given.
    #[tokio::test]
    async fn apply_needs_plan_digest() {
        let fake = Fake::new(vec![Ok(
            json!({"data": {"type": "config-applies", "id": "x"}}),
        )]);
        let items = json!([{"configType": "global-picklists", "content": {"name": "p"}}]);
        let result = run_on(
            &writer_catalog(),
            &fake,
            APPLY_CONFIG,
            json!({"items": items}),
        )
        .await;
        assert_eq!(result.structured["status"], 400);
        assert_eq!(result.structured["errors"][0]["code"], INVALID_ARGUMENT);
        assert_eq!(
            result.structured["errors"][0]["source"]["pointer"],
            "/planDigest"
        );
        assert!(fake.requests.lock().unwrap().is_empty());
        let arguments =
            json!({"items": items, "planDigest": DIGEST, "touchesAdministrators": false});
        let applied = run_on(&writer_catalog(), &fake, APPLY_CONFIG, arguments.clone()).await;
        assert!(!applied.is_error, "{}", applied.structured);
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["admin", "config", "applies"]);
        assert_eq!(
            sent[0].body,
            Some(json!({"data": {"type": "config-applies", "attributes": arguments}}))
        );
        assert!(
            sent[0]
                .body
                .as_ref()
                .unwrap()
                .pointer("/data/attributes/allowDestructive")
                .is_none()
        );
    }

    /// C5: a deadline during an apply says it may have committed and that a new plan tells.
    #[tokio::test]
    async fn timeout_detail_says_plan_again() {
        let fake = Fake::new(vec![Err(ApiError::Timeout), Err(ApiError::Timeout)]);
        let arguments = json!({"deletes": [{"type": "flows", "key": "old"}], "planDigest": DIGEST});
        let result = run_on(&writer_catalog(), &fake, APPLY_CONFIG, arguments).await;
        assert_eq!(result.structured["status"], 504);
        assert_eq!(result.structured["errors"][0]["code"], PLATFORM_TIMEOUT);
        let detail = result.structured["errors"][0]["detail"].as_str().unwrap();
        assert!(detail.contains("may have committed"), "{detail}");
        assert!(detail.contains("plan_config"), "{detail}");
        assert!(detail.contains("empty plan"), "{detail}");
        assert_eq!(result.outcome, ToolOutcome::PlatformError);
        // A plan's deadline is the ordinary one.
        let plan = run_on(
            &writer_catalog(),
            &fake,
            PLAN_CONFIG,
            json!({"deletes": [{"type": "flows", "key": "old"}]}),
        )
        .await;
        let detail = plan.structured["errors"][0]["detail"].as_str().unwrap();
        assert!(!detail.contains("committed"), "{detail}");
    }

    /// C3, C13: an export over `max-result-bytes` is `RESULT_TOO_LARGE`, asking for roots with
    /// a closure.
    #[tokio::test]
    async fn export_over_max_result_bytes() {
        let big = json!({"data": {"type": "config-exports", "attributes": {"files": [{"path": "a", "content": "x".repeat(4096)}]}}});
        let fake = Fake::new(vec![Ok(big), Err(ApiError::TooLarge)]);
        for _ in 0..2 {
            let result = call(
                &writer_catalog(),
                &fake,
                EXPORT_CONFIG,
                &json!({}),
                1024,
                &Metrics::global(),
            )
            .await
            .unwrap();
            assert_eq!(result.structured["status"], 413);
            assert_eq!(result.structured["errors"][0]["code"], RESULT_TOO_LARGE);
            let detail = result.structured["errors"][0]["detail"].as_str().unwrap();
            assert!(
                detail.contains("roots") && detail.contains("closure"),
                "{detail}"
            );
        }
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent[0].segments, ["admin", "config", "exports"]);
        assert_eq!(
            sent[0].body,
            Some(json!({"data": {"type": "config-exports", "attributes": {}}}))
        );
        // `closure` without `roots` is refused before any request.
        let refused = run_on(
            &writer_catalog(),
            &fake,
            EXPORT_CONFIG,
            json!({"closure": "exact"}),
        )
        .await;
        assert_eq!(
            refused.structured["errors"][0]["source"]["pointer"],
            "/closure"
        );
        assert_eq!(fake.requests.lock().unwrap().len(), 2);
    }

    /// C10: `DESTRUCTIVE_NEEDS_SESSION` keeps the platform's errors and adds the approval
    /// command for the plan's digest.
    #[tokio::test]
    async fn destructive_needs_session_adds_the_approve_command() {
        let errors = vec![
            json!({"status": "403", "code": "DESTRUCTIVE_NEEDS_SESSION", "detail": "approve"}),
        ];
        let fake = Fake::new(vec![
            Err(ApiError::Api {
                status: StatusCode::FORBIDDEN,
                errors: errors.clone(),
            }),
            Err(ApiError::Api {
                status: StatusCode::FORBIDDEN,
                errors: vec![json!({"status": "403", "code": "FORBIDDEN"})],
            }),
        ]);
        let arguments = json!({"deletes": [{"type": "global-picklists", "key": "old"}], "planDigest": DIGEST, "allowDestructive": true});
        let result = run_on(&writer_catalog(), &fake, APPLY_CONFIG, arguments.clone()).await;
        assert!(result.is_error);
        assert_eq!(result.structured["status"], 403);
        assert_eq!(result.structured["errors"], json!(errors));
        let approval = &result.structured["approval"];
        assert_eq!(approval["digest"], DIGEST);
        assert_eq!(
            approval["command"],
            format!("kelta approve --digest {DIGEST} -f {APPROVAL_FILE}")
        );
        let detail = approval["detail"].as_str().unwrap();
        for phrase in [
            APPROVAL_FILE,
            "without planDigest, allowDestructive and touchesAdministrators",
            "apply_config again",
        ] {
            assert!(detail.contains(phrase), "{phrase}: {detail}");
        }
        let other = run_on(&writer_catalog(), &fake, APPLY_CONFIG, arguments).await;
        assert!(other.structured.get("approval").is_none());
    }

    /// A catalog whose `contacts.account` references `accounts` by id.
    fn seed_catalog(max_seed_records: usize) -> Catalog {
        Catalog::of(
            &[
                definition(
                    "accounts",
                    false,
                    json!({"properties": {"name": {"type": "string"}}}),
                ),
                definition(
                    "contacts",
                    false,
                    json!({"properties": {
                        "email": {"type": "string"},
                        "account": {"type": "string", "x-kn-ref": {"type": "accounts", "by": "id"}},
                        "code": {"type": "string", "x-kn-ref": {"type": "codes", "by": "key"}}
                    }}),
                ),
            ],
            &json!({"systemPermissions": {"VIEW_SETUP": true, "CUSTOMIZE_APPLICATION": true}}),
            500,
        )
        .with_config_types(&crate::catalog::tests::types_document(&[(
            "flows", true, true,
        )]))
        .with_bounds(crate::catalog::Limits {
            max_seed_records,
            ..crate::catalog::Limits::default()
        })
    }

    fn found(ids: &[&str]) -> Result<Value, ApiError> {
        let data: Vec<Value> = ids
            .iter()
            .map(|id| json!({"type": "accounts", "id": id}))
            .collect();
        Ok(json!({"data": data}))
    }

    /// C12: every distinct reference value is resolved, as the caller, before the first create;
    /// each record is then created in order with its reference as linkage.
    #[tokio::test]
    async fn seed_resolves_before_writing() {
        let fake = Fake::new(vec![
            found(&["a1"]),
            found(&["a2"]),
            Ok(json!({"data": {"type": "contacts", "id": "c1"}})),
            Ok(json!({"data": {"type": "contacts", "id": "c2"}})),
            Ok(json!({"data": {"type": "contacts", "id": "c3"}})),
        ]);
        let arguments = json!({
            "collection": "contacts",
            "records": [
                {"email": "a@example.com", "account": "Northwind"},
                {"email": "b@example.com", "account": "Contoso"},
                {"email": "c@example.com", "account": "Northwind"}
            ],
            "references": {"account": "accounts.name"}
        });
        let result = run_on(&seed_catalog(200), &fake, SEED_RECORDS, arguments).await;
        assert_eq!(
            result.structured,
            json!({"created": [{"index": 0, "id": "c1"}, {"index": 1, "id": "c2"}, {"index": 2, "id": "c3"}], "failed": null})
        );
        let sent = fake.requests.lock().unwrap().clone();
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[0].method, Method::GET);
        assert_eq!(sent[0].segments, ["accounts"]);
        assert_eq!(
            sent[0].query,
            [
                ("filter[name]".to_owned(), "Northwind".to_owned()),
                ("fields[accounts]".to_owned(), "name".to_owned()),
                ("page[size]".to_owned(), "2".to_owned()),
            ]
        );
        assert_eq!(sent[1].query[0].1, "Contoso");
        assert!(
            sent[2..]
                .iter()
                .all(|call| call.method == Method::POST && call.segments == ["contacts"])
        );
        assert_eq!(
            sent[2].body,
            Some(
                json!({"data": {"type": "contacts", "attributes": {"email": "a@example.com"},
                "relationships": {"account": {"data": {"type": "accounts", "id": "a1"}}}}})
            )
        );
        assert_eq!(
            sent[4].body.as_ref().unwrap()["data"]["relationships"]["account"]["data"]["id"],
            "a1"
        );
    }

    /// C12: a value naming two records is `422 SEED_REFERENCE_AMBIGUOUS` at its record and
    /// field, an unknown one `SEED_REFERENCE_UNRESOLVED`, and nothing is written.
    #[tokio::test]
    async fn seed_ambiguous_reference() {
        let fake = Fake::new(vec![found(&["a1", "a2"]), found(&[])]);
        let arguments = json!({
            "collection": "contacts",
            "records": [{"email": "a@example.com", "account": "Twins"}, {"email": "b@example.com", "account": "Nobody"}],
            "references": {"account": "accounts.name"}
        });
        let result = run_on(&seed_catalog(200), &fake, SEED_RECORDS, arguments).await;
        assert_eq!(result.structured["status"], 422);
        let errors = result.structured["errors"].as_array().unwrap();
        assert_eq!(errors[0]["code"], SEED_REFERENCE_AMBIGUOUS);
        assert_eq!(errors[0]["source"]["pointer"], "/records/0/account");
        assert_eq!(errors[1]["code"], SEED_REFERENCE_UNRESOLVED);
        assert_eq!(errors[1]["source"]["pointer"], "/records/1/account");
        assert_eq!(result.structured["created"], json!([]));
        let sent = fake.requests.lock().unwrap().clone();
        assert!(
            sent.iter().all(|call| call.method == Method::GET),
            "nothing written"
        );
    }

    /// C12: the first failing create stops the call; the error says which records exist.
    #[tokio::test]
    async fn seed_stops_at_first_failure() {
        let errors = vec![
            json!({"status": "400", "code": "INVALID_PAYLOAD", "source": {"pointer": "/data/attributes/noSuchField"}}),
        ];
        let fake = Fake::new(vec![
            Ok(json!({"data": {"type": "contacts", "id": "c1"}})),
            Err(ApiError::Api {
                status: StatusCode::BAD_REQUEST,
                errors: errors.clone(),
            }),
        ]);
        let arguments = json!({
            "collection": "contacts",
            "records": [{"email": "e@example.com"}, {"email": "f@example.com", "noSuchField": true}, {"email": "g@example.com"}]
        });
        let result = run_on(&seed_catalog(200), &fake, SEED_RECORDS, arguments).await;
        assert!(result.is_error);
        assert_eq!(
            result.structured,
            json!({"status": 400, "errors": errors, "created": [{"index": 0, "id": "c1"}], "failed": {"index": 1}})
        );
        assert_eq!(
            fake.requests.lock().unwrap().len(),
            2,
            "the third is never sent"
        );
    }

    /// C12: a reference field must be a by-id `x-kn-ref` of the collection, naming its target.
    #[tokio::test]
    async fn seed_references_must_be_by_id_refs() {
        let fake = Fake::new(Vec::new());
        for (field, spec) in [
            ("email", "accounts.name"),
            ("code", "codes.name"),
            ("missing", "accounts.name"),
            ("account", "contacts.email"),
        ] {
            let arguments = json!({
                "collection": "contacts",
                "records": [{"email": "a@example.com"}],
                "references": {field: spec}
            });
            let result = run_on(&seed_catalog(200), &fake, SEED_RECORDS, arguments).await;
            assert_eq!(
                result.structured["errors"][0]["code"], INVALID_ARGUMENT,
                "{field}"
            );
            assert_eq!(
                result.structured["errors"][0]["source"]["pointer"],
                format!("/references/{field}")
            );
        }
        assert!(fake.requests.lock().unwrap().is_empty());
    }

    /// C12, C13: `records` holds 1 to `max-seed-records` records.
    #[tokio::test]
    async fn seed_bound_is_the_setting() {
        let catalog = seed_catalog(2);
        let schema = catalog.checked(SEED_RECORDS).unwrap().whole();
        assert_eq!(schema["properties"]["records"]["maxItems"], 2);
        assert_eq!(schema["properties"]["records"]["minItems"], 1);
        assert_eq!(
            seed_catalog(200).checked(SEED_RECORDS).unwrap().whole()["properties"]["records"]["maxItems"],
            200
        );
        let fake = Fake::new(Vec::new());
        for records in [json!([]), json!([{}, {}, {}])] {
            let result = run_on(
                &catalog,
                &fake,
                SEED_RECORDS,
                json!({"collection": "contacts", "records": records}),
            )
            .await;
            assert_eq!(result.structured["errors"][0]["code"], INVALID_ARGUMENT);
            assert_eq!(
                result.structured["errors"][0]["source"]["pointer"],
                "/records"
            );
        }
        assert!(fake.requests.lock().unwrap().is_empty());
        let settings = crate::transport::Settings::of(
            &serde_json::from_value(json!({"max-seed-records": 7})).unwrap(),
        );
        assert_eq!(settings.limits().max_seed_records, 7);
        let out_of_range = crate::transport::Settings::of(
            &serde_json::from_value(json!({"max-seed-records": 1001})).unwrap(),
        );
        assert_eq!(out_of_range.limits().max_seed_records, 200);
    }

    // --- Kn-dev spec p9/06 R54, R67: a caller bound below the root ---

    /// A platform that answers by path: a member's permissions (a config reader), `/api/me`, and
    /// `403 ORG_NODE_NOT_ENFORCED` for the reads the tree table keeps at the root.
    struct ByPath;

    impl Api for ByPath {
        fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>> {
            let path = call.segments.join("/");
            let answer = match path.as_str() {
                "me/permissions" => Ok(json!({"data": {"attributes": {
                    "systemPermissions": {"VIEW_SETUP": true, "CUSTOMIZE_APPLICATION": true, "API_ACCESS": true},
                    "objectPermissions": {"orders": {"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true}},
                    "fieldPermissions": {},
                }}})),
                "me" => Ok(json!({"data": {"type": "users", "id": "u-1"}})),
                // Kn-dev spec p9/05 opened the definitions read below the root.
                "collection-definitions" => Ok(json!({"data": [definition(
                    "orders",
                    false,
                    json!({"properties": {}})
                )]})),
                "admin/config/types" | "launchable-flows" | "module-actions" | "agent-views" => {
                    Err(refused())
                }
                _ => Ok(json!({"data": []})),
            };
            Box::pin(async move { answer })
        }
    }

    fn refused() -> ApiError {
        ApiError::Api {
            status: http::StatusCode::FORBIDDEN,
            errors: vec![json!({"status": "403", "code": "ORG_NODE_NOT_ENFORCED"})],
        }
    }

    fn rpc(method: &str, params: Value) -> crate::transport::Rpc {
        crate::transport::Rpc {
            id: json!(1),
            method: method.to_owned(),
            params,
            version: crate::transport::LATEST,
        }
    }

    async fn listed(
        api: &dyn Api,
        reach: crate::tree::Reach,
        address: crate::servers::Address,
    ) -> Vec<String> {
        let settings = crate::transport::Settings {
            reach,
            address,
            ..crate::transport::Settings::default()
        };
        let answer = crate::transport::answer(
            &rpc("tools/list", json!({})),
            api,
            &settings,
            "1.0.0",
            &crate::metrics::Metrics::global(),
            None,
            &crate::transport::Host::default(),
        )
        .await;
        answer["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("{answer}"))
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// R54: below the root, `tools/list` keeps the tools whose operations are `reach` or `self`
    /// and leaves out the `root-only` ones (`list_config_types`), and a `tools/call` of a
    /// left-out tool is the unknown-tool error; at the root the same tool is listed. The binding
    /// is below the root exactly when `nid` is not the tenant's id.
    #[tokio::test]
    async fn left_out_below_the_root() {
        let tenant = uuid::Uuid::now_v7();
        assert_eq!(
            crate::tree::Reach::of(Some(tenant), Some(tenant)),
            crate::tree::Reach::ROOT
        );
        assert_eq!(
            crate::tree::Reach::of(Some(tenant), None),
            crate::tree::Reach::ROOT
        );
        assert_eq!(
            crate::tree::Reach::of(Some(tenant), Some(uuid::Uuid::now_v7())),
            crate::tree::Reach::BELOW_ROOT
        );
        assert!(crate::tree::table_loads(), "the embedded tree table parses");

        let at_root = Fake::new(vec![
            Ok(json!({"data": [definition("orders", false, json!({"properties": {}}))]})),
            Ok(json!({"data": {"attributes": {
                "systemPermissions": {"VIEW_SETUP": true},
                "objectPermissions": {"orders": {"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true}},
                "fieldPermissions": {},
            }}})),
        ]);
        let admin = crate::servers::Address::Admin;
        let root = listed(&at_root, crate::tree::Reach::ROOT, admin).await;
        assert!(root.contains(&"list_config_types".to_owned()), "{root:?}");

        let mut below = Vec::new();
        for address in crate::servers::Address::ALL {
            below.extend(listed(&ByPath, crate::tree::Reach::BELOW_ROOT, address).await);
        }
        assert!(
            below.contains(&"get_me".to_owned()),
            "a `self` tool stays: {below:?}"
        );
        assert!(
            !below.contains(&"list_config_types".to_owned()),
            "{below:?}"
        );
        for name in &below {
            let operations = crate::tree::operations_of(name).unwrap_or_else(|| panic!("{name}"));
            for operation in operations {
                let scope = crate::tree::scope_of(&operation);
                assert!(
                    scope.is_some_and(crate::tree::opens),
                    "{name}: {operation} is {scope:?}"
                );
            }
        }
        let settings = crate::transport::Settings {
            reach: crate::tree::Reach::BELOW_ROOT,
            address: crate::servers::Address::Admin,
            ..crate::transport::Settings::default()
        };
        let call = crate::transport::answer(
            &rpc(
                "tools/call",
                json!({"name": "list_config_types", "arguments": {}}),
            ),
            &ByPath,
            &settings,
            "1.0.0",
            &crate::metrics::Metrics::global(),
            None,
            &crate::transport::Host::default(),
        )
        .await;
        assert_eq!(
            call["error"]["code"],
            crate::transport::INVALID_PARAMS,
            "{call}"
        );
        assert_eq!(call["error"]["message"], "Unknown tool");
    }

    /// R54: while the definitions read is `root-only`, a caller below the root is shown no tool
    /// that needs it (the record tools), and the catalog is built from the permissions alone.
    /// Once the read opens (p9/05 opened it), the record tools follow their own operations'
    /// scopes. A left-out tool's call is the unknown-tool error before any request.
    #[tokio::test]
    async fn catalog_refusal_leaves_out_record_tools() {
        use kn_routes::tree::Scope;
        let root_only = |op: &str| match op {
            crate::tree::CATALOG_READ => Some(Scope::RootOnly),
            _ => Some(Scope::Reach),
        };
        let opened = |op: &str| match op {
            crate::tree::CATALOG_READ | "listRecords" | "getRecord" => Some(Scope::Reach),
            _ => Some(Scope::RootOnly),
        };
        assert!(crate::tree::catalog_refused_with(true, &root_only));
        assert!(!crate::tree::catalog_refused_with(false, &root_only));
        for tool in [
            "list_records",
            "get_record",
            "create_record",
            "seed_records",
            "list_collections",
        ] {
            assert!(
                !crate::tree::admits_tool_with(true, tool, &root_only),
                "{tool}"
            );
            assert!(
                crate::tree::admits_tool_with(false, tool, &root_only),
                "{tool} at the root"
            );
        }
        assert!(crate::tree::admits_tool_with(true, "list_records", &opened));
        assert!(!crate::tree::admits_tool_with(
            true,
            "create_record",
            &opened
        ));

        assert!(!crate::tree::Reach::BELOW_ROOT.catalog_refused());
        let below = listed(
            &ByPath,
            crate::tree::Reach::BELOW_ROOT,
            crate::servers::Address::User,
        )
        .await;
        assert!(below.contains(&"list_records".to_owned()), "{below:?}");
        let fake = Fake::new(Vec::new());
        let settings = crate::transport::Settings {
            reach: crate::tree::Reach::BELOW_ROOT,
            address: crate::servers::Address::Admin,
            ..crate::transport::Settings::default()
        };
        let call = crate::transport::answer(
            &rpc(
                "tools/call",
                json!({"name": "list_config_types", "arguments": {}}),
            ),
            &fake,
            &settings,
            "1.0.0",
            &crate::metrics::Metrics::global(),
            None,
            &crate::transport::Host::default(),
        )
        .await;
        assert_eq!(
            call["error"]["code"],
            crate::transport::INVALID_PARAMS,
            "{call}"
        );
        assert!(fake.requests.lock().unwrap().is_empty(), "nothing is sent");
    }

    /// R67: a tool whose operation is `subtree-admin` is left out below the root, though the
    /// scope admits a non-root binding elsewhere; a tool kn-mcp cannot name is left out too.
    #[test]
    fn subtree_admin_tools_left_out() {
        use kn_routes::tree::Scope;
        assert!(Scope::SubtreeAdmin.admits_non_root());
        assert!(!crate::tree::opens(Scope::SubtreeAdmin));
        assert!(crate::tree::opens(Scope::Own) && crate::tree::opens(Scope::Reach));
        let admin = |op: &str| match op {
            "listRecords" => Some(Scope::SubtreeAdmin),
            _ => Some(Scope::Reach),
        };
        assert!(!crate::tree::admits_tool_with(true, "list_records", &admin));
        assert!(crate::tree::admits_tool_with(false, "list_records", &admin));
        let generated = crate::operations::GENERATED
            .iter()
            .find(|op| crate::tree::scope_of(&op.operation_id).is_some())
            .expect("a generated tool in the table");
        let named = |op: &str| {
            if op == generated.operation_id {
                Some(Scope::SubtreeAdmin)
            } else {
                Some(Scope::Reach)
            }
        };
        assert!(
            !crate::tree::admits_tool_with(true, &generated.name, &named),
            "{}",
            generated.name
        );
        assert!(!crate::tree::admits_tool_with(
            true,
            "no_such_tool",
            &|_| Some(Scope::Reach)
        ));
    }

    // ---------------------------------------------------------------------------------------------
    // The compact `describe_collection` (kn-dev spec p8/37 R20–R22)
    // ---------------------------------------------------------------------------------------------

    /// What core serves an admin for a collection of 40 fields (kn-core `request_cpu.rs`'s `c001`).
    const FORTY: &str = include_str!("../testdata/collection-definition-40.json");

    async fn described(document: &Value, detail: Option<&str>) -> Value {
        let fake = Fake::new(Vec::new());
        fake.answer_at("collection-definitions/orders", Ok(document.clone()));
        let mut arguments = json!({"collection": "orders"});
        if let Some(detail) = detail {
            arguments["detail"] = json!(detail);
        }
        let result = run_tool(&fake, DESCRIBE_COLLECTION, arguments).await;
        assert!(!result.is_error, "{:?}", result.structured);
        result.structured
    }

    fn definition_of(fields: Value, properties: Value) -> Value {
        json!({"data": {"type": "collection-definitions", "id": "orders", "attributes": {
            "name": "orders", "displayName": "Orders", "displayField": null, "schemaHash": "h",
            "fields": fields, "schema": {"type": "object", "properties": properties}}}})
    }

    /// R20, R22: the members, one statement of each operator list, at most 12 KB and 40% of the
    /// whole document for 40 fields; `full` is that document.
    #[tokio::test]
    async fn compact_schema_shape_and_size() {
        let whole: Value = serde_json::from_str(FORTY).unwrap();
        let compact = described(&whole, None).await;
        assert_eq!(compact, described(&whole, Some("compact")).await);
        let mut members: Vec<&String> = compact.as_object().unwrap().keys().collect();
        members.sort_unstable();
        let mut expected = [
            "name",
            "displayName",
            "displayField",
            "schemaHash",
            "schema",
            "operators",
            "relatedLists",
        ];
        expected.sort_unstable();
        assert_eq!(members, expected);
        let served = &whole["data"]["attributes"];
        assert_eq!(compact["schemaHash"], served["schemaHash"]);
        let properties = compact["schema"]["properties"].as_object().unwrap();
        // The fixture's 40 fields and the served audit times.
        assert_eq!(properties.len(), 42);
        assert!(!compact["schema"].to_string().contains("x-kn-operators"));
        let operators = compact["operators"].as_object().unwrap();
        for field in served["fields"].as_array().unwrap() {
            let kind = field["type"].as_str().unwrap();
            let name = field["name"].as_str().unwrap();
            let names: Vec<&Value> = field["operators"]
                .as_array()
                .unwrap()
                .iter()
                .map(|operator| &operator["name"])
                .collect();
            let said = operators.get(name).unwrap_or(&operators[kind]);
            assert_eq!(*said, json!(names), "{name}");
        }
        let (small, large) = (compact.to_string().len(), whole.to_string().len());
        eprintln!("compact {small} bytes of {large}");
        assert!(small <= 12 * 1024, "{small} bytes");
        assert!(small * 100 <= large * 40, "{small} of {large} bytes");
        assert_eq!(described(&whole, Some("full")).await, whole);
        let fake = Fake::new(Vec::new());
        let other = json!({"collection": "orders", "detail": "all"});
        let refused = run_tool(&fake, DESCRIBE_COLLECTION, other).await;
        assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
    }

    /// R20: `operators` has the list most fields of a type share, and each other field's own.
    #[tokio::test]
    async fn a_field_with_its_own_operators_is_named() {
        let of = |names: &[&str]| -> Value {
            names
                .iter()
                .map(|name| json!({"name": name, "operand": "value"}))
                .collect()
        };
        let field = |name: &str, kind: &str, names: &[&str]| json!({"name": name, "type": kind, "operators": of(names)});
        let document = definition_of(
            json!([
                field("secret", "STRING", &[]),
                field("title", "STRING", &["eq", "contains"]),
                field("code", "STRING", &["eq", "contains"]),
                field("parent", "LOOKUP", &["eq", "ancestors-of"]),
                {"name": "odd", "type": "JSON"},
            ]),
            json!({}),
        );
        let compact = described(&document, None).await;
        assert_eq!(
            compact["operators"],
            json!({"STRING": ["eq", "contains"], "secret": [], "LOOKUP": ["eq", "ancestors-of"]})
        );
        assert_eq!(compact["relatedLists"], json!([]));
    }

    /// R21: every member `kn://docs/collections` explains, on a property that has it, is in the
    /// compact answer.
    #[tokio::test]
    async fn every_documented_member_survives() {
        let guide = include_str!("../../../docs/agents/collections.md");
        let table = guide.split("## What a property says").nth(1).unwrap();
        let members: Vec<&str> = table
            .lines()
            .skip_while(|line| !line.starts_with("|---"))
            .skip(1)
            .take_while(|line| line.starts_with('|'))
            .flat_map(|line| {
                let cell = line.split('|').nth(1).unwrap();
                cell.split('`').skip(1).step_by(2)
            })
            .collect();
        assert!(members.len() >= 16, "{members:?}");
        for expected in [
            "type",
            "x-kn-ref",
            "derive",
            "applicableWhen",
            "deprecated",
            "title",
        ] {
            assert!(members.contains(&expected), "{expected}");
        }
        let property: Map<String, Value> = members
            .iter()
            .map(|member| ((*member).to_owned(), json!({"said": member})))
            .collect();
        let document = definition_of(json!([]), json!({"title": property}));
        let compact = described(&document, None).await;
        assert_eq!(compact["schema"]["properties"]["title"], json!(property));
    }

    /// R21: what only the `fields` entry says is carried to the property; what a property says
    /// itself stands, a `false` flag is not said, and no property is added.
    #[tokio::test]
    async fn derive_condition_and_deprecated_are_carried() {
        let derive = json!({"expression": "a + 1", "editable": true});
        let document = definition_of(
            json!([
                {"name": "net", "type": "DOUBLE", "derive": derive, "applicableWhen": "a > 1",
                    "deprecated": true, "readOnly": true, "unique": true, "immutable": true},
                {"name": "plain", "type": "STRING", "derive": null, "deprecated": false,
                    "unique": false, "immutable": false},
                {"name": "own", "type": "STRING", "deprecated": true},
                {"name": "createdAt", "type": "DATETIME", "deprecated": true},
            ]),
            json!({"net": {"title": "Net"}, "plain": {"title": "Plain"},
                "own": {"deprecated": false}}),
        );
        let compact = described(&document, None).await;
        assert_eq!(
            compact["schema"]["properties"],
            json!({
                "net": {"title": "Net", "derive": derive, "applicableWhen": "a > 1",
                    "deprecated": true, "readOnly": true, "x-kn-unique": true,
                    "x-kn-immutable": true},
                "plain": {"title": "Plain"},
                "own": {"deprecated": false},
            })
        );
    }

    // ---------------------------------------------------------------------------------------
    // Kn-dev spec p8/41: the errors of a refused argument (R8) and the size of a result (R18–R20)
    // ---------------------------------------------------------------------------------------

    use crate::fixture::{self, Tenant};
    use crate::servers::Address;
    use crate::transport::Settings;

    /// A call through the transport, at the address of `tool`.
    async fn called(tenant: &Tenant, tool: &str, arguments: Value, settings: Settings) -> Value {
        let settings = Settings {
            address: fixture::address_of(tool),
            ..settings
        };
        let answer = crate::transport::answer(
            &rpc("tools/call", json!({"name": tool, "arguments": arguments})),
            tenant,
            &settings,
            "1.0.0",
            &Metrics::global(),
            None,
            &crate::transport::Host::default(),
        )
        .await;
        assert!(answer.get("error").is_none(), "{tool}: {answer}");
        answer["result"].clone()
    }

    async fn errors_of(tool: &str, arguments: Value) -> Vec<Value> {
        let tenant = Tenant::new(fixture::rows());
        let result = called(&tenant, tool, arguments, Settings::default()).await;
        assert_eq!(result["isError"], true, "{result}");
        let (_, sent) = tenant.take_parts();
        assert!(sent.is_empty(), "refused before any request: {sent:?}");
        result["structuredContent"]["errors"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn template(body: Value) -> Value {
        json!({"attributes": {"record": "ord_0000000000000000000001", "definition":
            {"key": "x", "label": "X", "collection": "orders", "body": body}}})
    }

    fn pointers(errors: &[Value]) -> Vec<&str> {
        errors
            .iter()
            .map(|e| e["source"]["pointer"].as_str().unwrap())
            .collect()
    }

    /// R8: a block's `type` says which contract it means, so its errors are that contract's; and
    /// each mistake is one error.
    #[tokio::test]
    async fn a_union_answers_for_the_named_member() {
        let errors = errors_of(
            "preview_document",
            template(json!([
                {"type": "heading", "level": 9, "content": [{"type": "text", "text": "A"}]},
                {"type": "spacer"},
                {"type": "divider", "colour": "red"}
            ])),
        )
        .await;
        assert_eq!(
            pointers(&errors),
            [
                "/attributes/definition/body/0/level",
                "/attributes/definition/body/1",
                "/attributes/definition/body/2"
            ],
            "{errors:?}"
        );
        assert!(errors.iter().all(|e| e["code"] == INVALID_ARGUMENT));
        let detail = |index: usize| errors[index]["detail"].as_str().unwrap();
        assert!(detail(1).contains("height"), "{}", detail(1));
        assert!(detail(2).contains("colour"), "{}", detail(2));
    }

    #[tokio::test]
    async fn an_unknown_member_lists_the_allowed_values() {
        let errors = errors_of("preview_document", template(json!([{"type": "typst"}]))).await;
        assert_eq!(
            pointers(&errors),
            ["/attributes/definition/body/0/type"],
            "{errors:?}"
        );
        let detail = errors[0]["detail"].as_str().unwrap();
        for block in ["heading", "paragraph", "table", "spacer", "grid"] {
            assert!(detail.contains(block), "{detail}");
        }
    }

    #[tokio::test]
    async fn errors_are_at_most_twenty_and_8_kb() {
        let blocks: Vec<Value> = (0..60).map(|_| json!({"type": "spacer"})).collect();
        let errors = errors_of("preview_document", template(json!(blocks))).await;
        assert_eq!(errors.len(), 20);
        let long: Vec<Value> = (0..60)
            .map(|i| json!({"type": format!("{i}-{}", "x".repeat(2_000))}))
            .collect();
        let errors = errors_of("preview_document", template(json!(long))).await;
        assert!((1..=20).contains(&errors.len()));
        assert!(
            size_of(&json!(errors)) <= 8_192,
            "{}",
            size_of(&json!(errors))
        );
    }

    /// R8: a model that wrote from a short argument is told where its schema is; one that saw the
    /// whole schema is not.
    #[tokio::test]
    async fn a_short_argument_names_describe_tool() {
        let errors = errors_of("preview_document", template(json!([{"type": "typst"}]))).await;
        assert_eq!(
            errors[0]["meta"]["describe"],
            json!({"tool": "preview_document", "argument": "/attributes/definition"})
        );
        let small = errors_of("list_records", json!({"collection": "orders", "page": 7})).await;
        assert!(small[0].pointer("/meta/describe").is_none(), "{small:?}");
        let beside = errors_of(
            "preview_document",
            json!({"attributes": {"template": "a", "record": "ord_0000000000000000000001", "dpi": 7}}),
        )
        .await;
        assert_eq!(pointers(&beside), ["/attributes/dpi"]);
        assert!(beside[0].pointer("/meta/describe").is_none(), "{beside:?}");
    }

    fn page_of(bytes: usize) -> Value {
        json!({"data": [{"type": "orders", "id": "ord_1", "attributes": {"title": "x".repeat(bytes)}}]})
    }

    /// Every request of `path` answers `document`.
    fn answering(path: &str, document: Value) -> Tenant {
        let tenant = Tenant::new(fixture::rows());
        tenant.change(|rows| {
            rows.answers.insert(path.to_owned(), Ok(document.clone()));
        });
        tenant
    }

    /// R18, R19: a read over `max-model-result-bytes` says its size, the bound and what makes it
    /// smaller; one under it answers.
    #[tokio::test]
    async fn the_model_bound_holds_for_reads() {
        let arguments = json!({"collection": "orders"});
        let tenant = answering("orders", page_of(60_000));
        let over = called(
            &tenant,
            "list_records",
            arguments.clone(),
            Settings::default(),
        )
        .await;
        assert_eq!(over["isError"], true);
        let error = &over["structuredContent"]["errors"][0];
        assert_eq!(error["code"], RESULT_TOO_LARGE);
        assert_eq!(error["meta"]["maxBytes"], 49_152);
        assert!(error["meta"]["bytes"].as_u64().unwrap() > 60_000, "{error}");
        let detail = error["detail"].as_str().unwrap();
        for argument in ["fields", "page.size", "filter"] {
            assert!(detail.contains(argument), "{detail}");
        }
        let tenant = answering("orders", page_of(40_000));
        let under = called(&tenant, "list_records", arguments, Settings::default()).await;
        assert_ne!(under["isError"], true);
    }

    /// R18: a person approves a plan they can see whole.
    #[test]
    fn a_plan_is_not_bounded_by_it() {
        let settings = Settings::default();
        for tool in [
            PLAN_CONFIG,
            APPLY_CONFIG,
            "get_operation_plan",
            "draft_refresh_sandbox",
        ] {
            assert_eq!(
                settings.result_bytes(tool),
                settings.max_result_bytes,
                "{tool}"
            );
        }
    }

    /// R18: an install that lowered `max-result-bytes` keeps it.
    #[test]
    fn the_smaller_bound_holds() {
        let settings = |model: usize, all: usize| Settings {
            max_model_result_bytes: model,
            max_result_bytes: all,
            ..Settings::default()
        };
        assert_eq!(settings(49_152, 20_000).result_bytes(LIST_RECORDS), 20_000);
        assert_eq!(
            settings(16_384, 1_048_576).result_bytes(LIST_RECORDS),
            16_384
        );
        assert_eq!(
            settings(16_384, 1_048_576).result_bytes(PLAN_CONFIG),
            1_048_576
        );
    }

    /// Whether a value of `tool`'s arguments may have a member at `path` (`page.size`).
    fn takes(tool: &str, path: &str) -> bool {
        let address = fixture::address_of(tool);
        let settings = Settings {
            address,
            ..Settings::default()
        };
        let definitions = crate::transport::tests::budget_definitions(&settings, &[], 1);
        let definition = definitions.iter().find(|d| d.name() == tool).unwrap();
        let pointer = format!("/{}", path.replace('.', "/"));
        crate::describe::answer(tool, definition.checked(), Some(&pointer)).is_ok()
    }

    /// R19: today `RESULT_TOO_LARGE` told every caller to use `fields` and `page.size`, whether the
    /// tool had them or not.
    #[test]
    fn a_hint_names_only_arguments_the_tool_has() {
        let mut hinted = 0;
        for tool in fixture::every_tool() {
            for argument in crate::results::narrowing(&tool) {
                assert!(takes(&tool, argument), "{tool} has no {argument}");
                hinted += 1;
            }
        }
        assert!(hinted > 50, "{hinted}");
    }

    /// R19: the reads that no argument makes smaller, bounded by `max-result-bytes` alone. A new one
    /// is added here with its reason, or given an argument.
    #[test]
    fn tools_that_cannot_be_narrowed() {
        let settings = Settings::default();
        let found: Vec<String> = fixture::every_tool()
            .into_iter()
            .filter(|tool| !crate::automation::is_action_name(tool))
            .filter(|tool| !crate::results::WHOLE.contains(&tool.as_str()))
            .filter(|tool| crate::operations::draft(tool).is_none())
            .filter(|tool| !crate::operations::generated(tool).is_some_and(|op| op.blob))
            .filter(|tool| settings.result_bytes(tool) == settings.max_result_bytes)
            .collect();
        assert_eq!(found, UNNARROWED);
        for tool in &found {
            assert!(crate::results::narrowing(tool).is_empty(), "{tool}");
        }
    }

    /// One thing's own document, a check's or a preview's answer, or a list without pages.
    const UNNARROWED: [&str; 51] = [
        "describe_collection",
        "list_config_types",
        "describe_config_type",
        "get_config_item",
        "describe_flow",
        "get_flow_run",
        "describe_report_format",
        "create_calendar_evaluation",
        "diff_record_versions",
        "get_record_version",
        "get_config_apply",
        "get_config_audit_entry",
        "get_config_state",
        "get_packaged_config_item",
        "list_config_item_dependants",
        "list_config_item_dependencies",
        "get_document",
        "get_document_page",
        "get_form_document",
        "create_decision_table_evaluation",
        "create_flow_script_evaluation",
        "create_formula_check",
        "inspect_form_template",
        "preview_document",
        "preview_form_template",
        "preview_message_template",
        "get_me",
        "get_my_permissions",
        "get_my_setting",
        "get_own_list_view",
        "get_own_menu",
        "get_own_setting_value",
        "list_my_org_assignments",
        "list_own_menus",
        "get_attachment",
        "get_metric_definition",
        // The records of one figure, at most `reports.max-records` (kn-dev spec p11/02 R30).
        "drill_report",
        // The largest changes of a few fields, as many as `reports.*` allows (kn-dev spec p11/03 R38).
        "explain_report_change",
        "get_admin_setting",
        "get_connected_app_grant",
        "get_delivery",
        "get_request",
        "get_request_span",
        "get_sandbox",
        "get_search_reindex",
        "get_setting_value",
        "get_user_delivery_work",
        "list_channel_usage",
        "list_request_spans",
        "list_search_indexes",
        "plan_tenant_module",
    ];

    /// R20: an error would make a model write twice.
    #[tokio::test]
    async fn a_large_answer_to_a_write_is_done() {
        let id = "ord_0000000000000000000001";
        let written = json!({"data": {"type": "orders", "id": id, "attributes": {"title": "x".repeat(60_000)}}});
        for (tool, path, arguments, operation) in [
            (
                "update_record",
                format!("orders/{id}"),
                json!({"collection": "orders", "id": id, "attributes": {"title": "A"}}),
                "patchRecord",
            ),
            (
                "create_record",
                "orders".to_owned(),
                json!({"collection": "orders", "attributes": {"title": "A"}}),
                "createRecord",
            ),
        ] {
            let tenant = answering(&path, written.clone());
            let result = called(&tenant, tool, arguments, Settings::default()).await;
            assert_ne!(result["isError"], true, "{tool}: {result}");
            let answer = &result["structuredContent"];
            assert_eq!(answer["done"], json!({"operation": operation, "id": id}));
            assert_eq!(answer["omitted"]["maxBytes"], 49_152);
            assert!(answer["omitted"]["bytes"].as_u64().unwrap() > 60_000);
            let (_, sent) = tenant.take_parts();
            assert_eq!(sent.len(), 1, "written once: {sent:?}");
        }
        assert_eq!(Address::User, fixture::address_of("update_record"));
    }
}
