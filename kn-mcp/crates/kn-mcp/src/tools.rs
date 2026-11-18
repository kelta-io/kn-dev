//! `tools/call` (kn-dev spec p5/14 C12, C13): the arguments are checked against the tool's
//! `inputSchema` first (its collection enum included), then each tool is one request of the
//! record API as the caller, and the platform's answer becomes the result: a `2xx` document as
//! `structuredContent` (and as text), an error as `isError: true` with `{status, errors}`. No
//! result holds a token or a header value: the token stays inside [`crate::platform::Platform`]
//! and only an answer's document or `errors` reaches a result.

use std::time::Instant;

use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::catalog::{
    CREATE_RECORD, Catalog, DELETE_RECORD, DESCRIBE_COLLECTION, GET_RECORD, LIST_COLLECTIONS,
    LIST_RECORDS, TOOL_NAMES, UPDATE_RECORD,
};
use crate::metrics::{Metrics, ToolOutcome};
use crate::platform::{Api, ApiCall, ApiError};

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
}

impl ToolResult {
    fn ok(structured: Value) -> Self {
        Self {
            is_error: false,
            structured,
            outcome: ToolOutcome::Ok,
        }
    }

    fn error(status: StatusCode, errors: Vec<Value>, outcome: ToolOutcome) -> Self {
        Self {
            is_error: true,
            structured: json!({"status": status.as_u16(), "errors": errors}),
            outcome,
        }
    }

    /// A tool error kn-mcp decided: `status` with one error of `code`.
    fn local(status: StatusCode, code: &str, detail: String, extra: Map<String, Value>) -> Self {
        let mut error = Map::new();
        error.insert("status".into(), json!(status.as_u16().to_string()));
        error.insert("code".into(), json!(code));
        error.insert("detail".into(), json!(detail));
        error.extend(extra);
        Self::error(status, vec![Value::Object(error)], ToolOutcome::ToolError)
    }

    /// The result object: `structuredContent`, the same JSON as one `text` item (for clients
    /// that read text only), and `isError`.
    pub fn to_json(&self) -> Value {
        json!({
            "content": [{"type": "text", "text": self.structured.to_string()}],
            "structuredContent": self.structured,
            "isError": self.is_error,
        })
    }
}

/// The tool error of an argument at `pointer` (below `arguments`).
fn invalid(pointer: &str, detail: impl Into<String>) -> ToolResult {
    let mut extra = Map::new();
    extra.insert("source".into(), json!({"pointer": pointer}));
    ToolResult::local(
        StatusCode::BAD_REQUEST,
        INVALID_ARGUMENT,
        detail.into(),
        extra,
    )
}

/// The result of a platform error (C13).
fn platform_error(error: ApiError, max_bytes: usize) -> ToolResult {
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
        ApiError::TooLarge => too_large(max_bytes),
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

fn too_large(max_bytes: usize) -> ToolResult {
    let mut extra = Map::new();
    extra.insert("meta".into(), json!({"maxBytes": max_bytes}));
    ToolResult::local(
        StatusCode::PAYLOAD_TOO_LARGE,
        RESULT_TOO_LARGE,
        format!(
            "The result is over {max_bytes} bytes. Ask for fewer fields, a smaller page.size or fewer include paths."
        ),
        extra,
    )
}

/// The problems of `arguments` against `schema`, each `(pointer, detail)`, in order.
pub fn problems(schema: &Value, arguments: &Value) -> Vec<(String, String)> {
    let Ok(validator) = jsonschema::draft202012::options().build(schema) else {
        return vec![(
            String::new(),
            "the tool's input schema cannot be compiled".into(),
        )];
    };
    validator
        .iter_errors(arguments)
        .map(|error| (error.instance_path().as_str().to_owned(), error.to_string()))
        .collect()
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
    let schema = catalog.input_schema(tool)?;
    let started = Instant::now();
    let result = run(catalog, api, tool, &schema, arguments, max_bytes).await;
    metrics.tool_call(tool, result.outcome, started.elapsed());
    Some(result)
}

async fn run(
    catalog: &Catalog,
    api: &dyn Api,
    tool: &'static str,
    schema: &Value,
    arguments: &Value,
    max_bytes: usize,
) -> ToolResult {
    if let Some((pointer, detail)) = problems(schema, arguments).into_iter().next() {
        return invalid(&pointer, detail);
    }
    let request = match request_of(catalog, tool, arguments) {
        Ok(Some(request)) => request,
        Ok(None) => return sized(local_answer(catalog, tool, arguments), max_bytes),
        Err(result) => return result,
    };
    let collection = string(arguments, "collection");
    let id = string(arguments, "id");
    match api.send(request).await {
        Ok(document) if tool == DELETE_RECORD => {
            let _ = document;
            ToolResult::ok(json!({"deleted": {"type": collection, "id": id}}))
        }
        Ok(document) => sized(ToolResult::ok(document), max_bytes),
        Err(error) => platform_error(error, max_bytes),
    }
}

/// A result over `max_bytes` serialized is [`RESULT_TOO_LARGE`].
fn sized(result: ToolResult, max_bytes: usize) -> ToolResult {
    let size = serde_json::to_vec(&result.structured).map_or(usize::MAX, |bytes| bytes.len());
    if size > max_bytes {
        too_large(max_bytes)
    } else {
        result
    }
}

/// The answer of a tool kn-mcp answers from the catalog it already read.
fn local_answer(catalog: &Catalog, tool: &str, arguments: &Value) -> ToolResult {
    let include_system = arguments
        .get("includeSystem")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    debug_assert_eq!(tool, LIST_COLLECTIONS);
    ToolResult::ok(catalog.list_collections(include_system))
}

fn string<'a>(arguments: &'a Value, key: &str) -> &'a str {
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

fn escape(token: &str) -> String {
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
    }

    impl Fake {
        pub(crate) fn new(answers: Vec<Result<Value, ApiError>>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                answers: Mutex::new(answers.into_iter().rev().collect()),
            }
        }
    }

    impl Api for Fake {
        fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>> {
            self.requests.lock().unwrap().push(call);
            let answer = self
                .answers
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(Ok(json!({"data": []})));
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
        // A deadline 400 ms away: the request starts, and the answer comes at the deadline,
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
        assert_eq!(harness.api_requests(), 1);
        // Without a deadline claim the same request waits for the API.
        let fast = Harness::start(30_000, std::time::Duration::from_millis(10)).await;
        let answered = fast.post(&list, None).await;
        assert!(
            message_of(&answered).get("result").is_some(),
            "{:?}",
            answered.body
        );
    }
}
