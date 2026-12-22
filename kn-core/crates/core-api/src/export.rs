//! `GET /{slug}/api/{collection}/_export` (kn-dev spec p8/26 R21–R28): a collection's list, as
//! the caller may read it, streamed as CSV or JSON.
//!
//! The rows are the list's own: every page is `GET /{collection}` as the caller through the
//! record routes ([`crate::records::list_with`]), so rows, fields, the filter grammar and the
//! sort are the list's and nothing is read another way. The export adds the checks and the
//! shape: `EXPORT_RECORDS` and the collection's read (`403` before a byte), the column set (a
//! field the caller cannot read, an encrypted or secret field or an unknown name is
//! `400 INVALID_QUERY`), the row cap `data-export.max-rows` (`422 DATA_EXPORT_TOO_LARGE` with
//! `meta.count` and `meta.limit`, before a byte), the deadline `data-export.deadline-seconds`
//! (the stream is cut, never ended cleanly), and the audit event `data-export.created` (the
//! collection, the format, the row and column counts; never a value) in the outbox.
//! [`cells`] writes each value as `kn-protocol/ui/export-values.v1.json` says.

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use core_model::{Classification, Collection};
use core_query::Fresh;
use core_settings::api::RequestHead;
use kn_service::RequestId;
use serde_json::{Map, Value, json};

use crate::error::ApiError;
use crate::records::{Gate, Operation, RecordsState, context, list_with, query_params};

/// The route's path.
pub const EXPORT_PATH: &str = "/{slug}/api/{collection}/_export";
/// The permission an export needs, beside the collection's read.
pub const EXPORT_RECORDS: &str = "EXPORT_RECORDS";
/// `422`: more rows than `data-export.max-rows`.
pub const DATA_EXPORT_TOO_LARGE: &str = "DATA_EXPORT_TOO_LARGE";
/// The audit event.
pub const CREATED: &str = "data-export.created";

/// The route's own query parameters; every other one is the list's.
const OWN: [&str; 5] = ["exportColumns", "fileFormat", "headerLabels", "includeIds", "addBom"];
/// Rows per page of the walk: the HTTP list's own most.
const PAGE: u64 = 200;

/// How a column's value is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Text and anything without a rule of its own.
    Text,
    /// A whole number.
    Integer,
    /// An exact or floating number, kept as served.
    Decimal,
    /// `true` or `false`.
    Boolean,
    /// A calendar date, ISO 8601.
    Date,
    /// An instant, RFC 3339 in UTC.
    DateTime,
    /// One option, written as its label.
    Picklist,
    /// Several options, their labels joined by `;`.
    MultiPicklist,
    /// A record of another collection: its title, and with `includeIds` its id in a column.
    Reference,
    /// An amount and its code in the column beside it.
    Currency,
    /// A rich-text document as plain text.
    RichText,
    /// A file, written as its name.
    File,
}

impl Kind {
    /// The kind a vector's `type` names.
    pub fn of_name(name: &str) -> Self {
        match name {
            "integer" => Self::Integer,
            "decimal" => Self::Decimal,
            "boolean" => Self::Boolean,
            "date" => Self::Date,
            "datetime" => Self::DateTime,
            "picklist" => Self::Picklist,
            "multipicklist" => Self::MultiPicklist,
            "reference" => Self::Reference,
            "currency" => Self::Currency,
            "rich_text" => Self::RichText,
            "file" => Self::File,
            _ => Self::Text,
        }
    }
}

/// One exported field.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// The field's API name.
    pub name: String,
    /// Its display name.
    pub display: String,
    /// How its value is written.
    pub kind: Kind,
    /// A picklist's `(value, label)` options.
    pub labels: Vec<(String, String)>,
}

impl Column {
    /// The column's headers: the field's display name with `header_labels`, else its API name;
    /// a reference with `include_ids` adds `<name>.id`, a currency adds `<name>_currency_code`.
    pub fn headers(&self, header_labels: bool, include_ids: bool) -> Vec<String> {
        let first = if header_labels { &self.display } else { &self.name };
        let mut headers = vec![first.clone()];
        match self.kind {
            Kind::Reference if include_ids => headers.push(format!("{}.id", self.name)),
            Kind::Currency => headers.push(format!("{}_currency_code", self.name)),
            _ => {}
        }
        headers
    }
}

/// The text of a scalar JSON value.
fn scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// A rich-text document's plain text: blocks on their own lines.
fn plain(node: &Value) -> String {
    if let Some(text) = node.get("text").and_then(Value::as_str) {
        return text.to_owned();
    }
    let children: Vec<&Value> = node
        .get("content")
        .and_then(Value::as_array)
        .map(|c| c.iter().collect())
        .unwrap_or_default();
    let blocks = children.iter().any(|child| child.get("content").is_some());
    let texts = children.iter().map(|child| plain(child));
    if blocks {
        texts.collect::<Vec<_>>().join("\n")
    } else {
        texts.collect()
    }
}

/// An instant as RFC 3339 in UTC; the text itself when it is none.
fn instant(text: &str) -> String {
    text.parse::<jiff::Timestamp>()
        .map_or_else(|_| text.to_owned(), |t| t.to_string())
}

/// `column`'s cells for one record's `value` (the stored value as the list serves it; a
/// reference as `{id, title}`, a currency as `{amount, currency}`, a file as `{fileName}`), as
/// many as [`Column::headers`] has headers; a picklist is its label with `labels` (the request's
/// `headerLabels`), else its stored value. The text before CSV quoting and neutralizing.
pub fn cells(column: &Column, value: &Value, include_ids: bool, labels: bool) -> Vec<String> {
    let label = |text: &str| {
        column
            .labels
            .iter()
            .filter(|_| labels)
            .find(|(stored, _)| stored == text)
            .map_or_else(|| text.to_owned(), |(_, label)| label.clone())
    };
    match (column.kind, value) {
        (Kind::Reference, value) => {
            let title = value.get("title").map(scalar).unwrap_or_default();
            let id = value.get("id").map(scalar).unwrap_or_default();
            if include_ids { vec![title, id] } else { vec![title] }
        }
        (Kind::Currency, value) => vec![
            value.get("amount").map(scalar).unwrap_or_default(),
            value.get("currency").map(scalar).unwrap_or_default(),
        ],
        (_, Value::Null) => vec![String::new()],
        (Kind::Picklist, Value::String(text)) => vec![label(text)],
        (Kind::MultiPicklist | Kind::Picklist, Value::Array(items)) => {
            vec![
                items
                    .iter()
                    .map(|item| label(&scalar(item)))
                    .collect::<Vec<_>>()
                    .join(";"),
            ]
        }
        (Kind::DateTime, Value::String(text)) => vec![instant(text)],
        (Kind::RichText, document) => vec![plain(document)],
        (Kind::File, file) => vec![file.get("fileName").map_or_else(|| scalar(file), scalar)],
        (_, Value::Array(items)) if items.iter().all(|i| !i.is_object() && !i.is_array()) => {
            vec![items.iter().map(scalar).collect::<Vec<_>>().join(";")]
        }
        (_, value) => vec![scalar(value)],
    }
}

/// A CSV cell quoted per RFC 4180, a leading formula character neutralized with `'` (so a
/// spreadsheet never runs it).
pub fn csv_cell(text: &str) -> String {
    let neutral = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    format!("\"{}\"", neutral.replace('"', "\"\""))
}

fn csv_line(cells: &[String]) -> String {
    let mut line = cells.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(",");
    line.push_str("\r\n");
    line
}

/// The columns of `collection` for what the caller may read and asked for.
fn columns(
    collection: &Collection,
    read: &core_query::ReadScope,
    asked: Option<Vec<String>>,
) -> Result<Vec<Column>, ApiError> {
    let exportable = |name: &str| -> Result<Column, ApiError> {
        let refused = || {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY",
                format!("{name} is not a field that can be exported"),
            )
            .with_source(kn_jsonapi::Source::Parameter("exportColumns".to_owned()))
        };
        let field = collection
            .field(name)
            .filter(|f| f.companion_of.is_none())
            .ok_or_else(refused)?;
        if read.hides(collection, name)
            || field.spec.encrypted
            || field.spec.server_only
            || field.spec.classification == Some(Classification::Secret)
        {
            return Err(refused());
        }
        let labels: Vec<(String, String)> = field
            .spec
            .picklist
            .as_ref()
            .and_then(|p| p.get("values"))
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| {
                        let value = v.get("value")?.as_str()?.to_owned();
                        let label = v.get("label").and_then(Value::as_str).unwrap_or(&value).to_owned();
                        Some((value, label))
                    })
                    .collect()
            })
            .unwrap_or_default();
        use core_catalogs::StorageType as S;
        let kind = if field.target().is_some() {
            Kind::Reference
        } else if field.spec.picklist.is_some() {
            Kind::Picklist
        } else if field.entry.codec.is_some() {
            Kind::RichText
        } else {
            match field.storage() {
                S::Money => Kind::Currency,
                S::Integer => Kind::Integer,
                S::Decimal | S::Float => Kind::Decimal,
                S::Boolean => Kind::Boolean,
                S::Date => Kind::Date,
                S::Datetime => Kind::DateTime,
                _ => Kind::Text,
            }
        };
        Ok(Column {
            name: name.to_owned(),
            display: field.spec.display_name.clone().unwrap_or_else(|| name.to_owned()),
            kind,
            labels,
        })
    };
    match asked {
        Some(names) => names.iter().map(|name| exportable(name)).collect(),
        None => Ok(collection
            .fields
            .iter()
            .filter(|f| f.companion_of.is_none())
            .filter_map(|f| exportable(f.name()).ok())
            .collect()),
    }
}

/// A record resource's value of `column`, as [`cells`] reads it.
fn value_of(column: &Column, resource: &Value) -> Value {
    if column.kind == Kind::Reference {
        let relationship = resource.pointer(&format!("/relationships/{}", column.name));
        return match relationship.and_then(|r| r.get("data")).filter(|d| !d.is_null()) {
            Some(data) => json!({
                "id": data.get("id").cloned().unwrap_or(Value::Null),
                "title": relationship
                    .and_then(|r| r.pointer("/meta/label"))
                    .or_else(|| relationship.and_then(|r| r.pointer("/data/meta/label")))
                    .cloned()
                    .unwrap_or(Value::Null),
            }),
            None => Value::Null,
        };
    }
    resource
        .pointer(&format!("/attributes/{}", column.name))
        .cloned()
        .unwrap_or(Value::Null)
}

/// The request's options.
#[derive(Clone, Debug)]
struct Options {
    csv: bool,
    header_labels: bool,
    include_ids: bool,
    bom: bool,
    columns: Option<Vec<String>>,
}

fn bad_parameter(name: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail)
        .with_source(kn_jsonapi::Source::Parameter(name.to_owned()))
}

fn options(params: &[(String, String)], accept: Option<&str>) -> Result<Options, ApiError> {
    let get = |name: &str| params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let flag = |name: &str, default: bool| match get(name) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(bad_parameter(name, "the value is true or false")),
    };
    let wants = |media: &str| accept.is_some_and(|a| a.split(',').any(|part| part.trim().starts_with(media)));
    let csv = match get("fileFormat") {
        Some("csv") => true,
        Some("json") => false,
        Some(_) => return Err(bad_parameter("fileFormat", "the format is csv or json")),
        None => !wants("application/json") || wants("text/csv"),
    };
    // 406: an Accept that names neither the chosen type nor a wildcard.
    if let Some(accept) = accept {
        let media = if csv { "text/csv" } else { "application/json" };
        let family = media.split('/').next().unwrap_or_default();
        let any = accept.split(',').any(|part| {
            let part = part.trim();
            part.starts_with(media) || part.starts_with("*/*") || part.starts_with(&format!("{family}/*"))
        });
        if !any {
            return Err(ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "NOT_ACCEPTABLE",
                "an export is text/csv or application/json",
            ));
        }
    }
    let columns = get("exportColumns").map(|names| {
        names
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    Ok(Options {
        csv,
        header_labels: flag("headerLabels", true)?,
        include_ids: flag("includeIds", false)?,
        bom: flag("addBom", false)?,
        columns,
    })
}

/// What the stream needs after the checks.
struct Plan<G: Gate> {
    state: RecordsState<G>,
    request_id: RequestId,
    head: RequestHead,
    collection: String,
    params: Vec<(String, String)>,
    deadline: tokio::time::Instant,
}

/// How rows are written: the chosen columns and options.
struct Render {
    columns: Vec<Column>,
    options: Options,
}

enum Phase {
    Head,
    Page(u64),
    Tail,
    Done,
}

/// One page of the walk: its resources and whether another follows.
async fn fetch<G: Gate>(plan: &Plan<G>, number: u64) -> Result<(Vec<Value>, bool), std::io::Error> {
    if tokio::time::Instant::now() >= plan.deadline {
        return Err(std::io::Error::other("the export passed its deadline"));
    }
    let mut params = plan.params.clone();
    params.push(("page[number]".to_owned(), number.to_string()));
    let answer = list_with(
        State(plan.state.clone()),
        plan.request_id.clone(),
        plan.head.clone(),
        &plan.collection,
        &params,
    )
    .await;
    if !answer.status().is_success() {
        return Err(std::io::Error::other("a page of the export failed"));
    }
    let bytes = axum::body::to_bytes(answer.into_body(), 64 << 20)
        .await
        .map_err(std::io::Error::other)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    let data = document
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let more = document.pointer("/links/next").is_some_and(|n| n.is_string());
    Ok((data, more))
}

impl Render {
    fn header(&self) -> String {
        let mut headers: Vec<String> = Vec::new();
        if self.options.include_ids {
            headers.push("id".to_owned());
        }
        for column in &self.columns {
            headers.extend(column.headers(self.options.header_labels, self.options.include_ids));
        }
        let mut text = if self.options.bom {
            "\u{feff}".to_owned()
        } else {
            String::new()
        };
        text.push_str(&csv_line(&headers));
        text
    }

    fn csv_rows(&self, rows: &[Value]) -> String {
        rows.iter()
            .map(|resource| {
                let mut line = Vec::new();
                if self.options.include_ids {
                    line.push(resource.get("id").map(scalar).unwrap_or_default());
                }
                for column in &self.columns {
                    line.extend(cells(
                        column,
                        &value_of(column, resource),
                        self.options.include_ids,
                        self.options.header_labels,
                    ));
                }
                csv_line(&line)
            })
            .collect()
    }

    fn json_rows(&self, rows: &[Value], first: bool) -> String {
        rows.iter()
            .enumerate()
            .map(|(i, resource)| {
                let mut object = Map::new();
                if self.options.include_ids {
                    object.insert("id".to_owned(), resource.get("id").cloned().unwrap_or(Value::Null));
                }
                for column in &self.columns {
                    let value = if column.kind == Kind::Reference {
                        resource
                            .pointer(&format!("/relationships/{}/data/id", column.name))
                            .cloned()
                            .unwrap_or(Value::Null)
                    } else {
                        value_of(column, resource)
                    };
                    object.insert(column.name.clone(), value);
                }
                let separator = if first && i == 0 { "" } else { "," };
                format!("{separator}{}", Value::Object(object))
            })
            .collect()
    }
}

/// The body of an export, one page at a time: a failed page ends the stream with an error, so
/// the connection is cut and a reader never takes a short file for a whole one. `pages` reads
/// page `n` (from 2; page 1 is `first`).
fn stream<F, Fut>(
    render: Render,
    first: (Vec<Value>, bool),
    pages: F,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>>
where
    F: Fn(u64) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<Value>, bool), std::io::Error>>,
{
    let state = (render, Phase::Head, Some(first), pages);
    futures::stream::unfold(state, |(render, phase, mut first, pages)| async move {
        match phase {
            Phase::Done => None,
            Phase::Head => {
                let head = if render.options.csv {
                    render.header()
                } else {
                    "[".to_owned()
                };
                Some((Ok(Bytes::from(head)), (render, Phase::Page(1), first, pages)))
            }
            Phase::Tail => {
                let tail = if render.options.csv {
                    String::new()
                } else {
                    "]".to_owned()
                };
                Some((Ok(Bytes::from(tail)), (render, Phase::Done, first, pages)))
            }
            Phase::Page(number) => {
                let page = match first.take() {
                    Some(page) if number == 1 => Ok(page),
                    _ => pages(number).await,
                };
                match page {
                    Err(error) => Some((Err(error), (render, Phase::Done, None, pages))),
                    Ok((rows, more)) => {
                        let text = if render.options.csv {
                            render.csv_rows(&rows)
                        } else {
                            render.json_rows(&rows, number == 1)
                        };
                        let next = if more { Phase::Page(number + 1) } else { Phase::Tail };
                        Some((Ok(Bytes::from(text)), (render, next, None, pages)))
                    }
                }
            }
        }
    })
}

/// `GET /{slug}/api/{collection}/_export`.
pub async fn export<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, collection)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id.clone(), &head, state.settings());
    match prepare(state, request_id, head, collection).await {
        Ok(response) => response,
        Err(refusal) => match refusal {
            Refusal::Error(error) => ctx.error(*error),
            Refusal::Answer(answer) => *answer,
        },
    }
}

enum Refusal {
    Error(Box<ApiError>),
    Answer(Box<Response>),
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self::Error(Box::new(error))
    }
}

async fn prepare<G: Gate>(
    state: RecordsState<G>,
    request_id: RequestId,
    head: RequestHead,
    collection_name: String,
) -> Result<Response, Refusal> {
    let all = query_params(&head);
    let accept = head
        .headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let options = options(&all, accept.as_deref())?;
    let mut params: Vec<(String, String)> = all
        .into_iter()
        .filter(|(key, _)| {
            !OWN.contains(&key.as_str()) && !key.starts_with("page[") && !key.starts_with("fields[") && key != "include"
        })
        .collect();
    // A stable order for offset pages: the caller's sort, `id` last.
    match params.iter_mut().find(|(key, _)| key == "sort") {
        Some((_, sort)) => {
            if !sort.split(',').any(|part| part.trim_start_matches('-') == "id") {
                sort.push_str(",id");
            }
        }
        None => params.push(("sort".to_owned(), "id".to_owned())),
    }
    params.push(("page[size]".to_owned(), PAGE.to_string()));

    let gate = state.gate();
    let identity = gate.identify(&head).await?;
    // A guest or an assertion with no subject is not a caller: the same `401` as every route.
    if gate.is_guest(&identity) || gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential().into());
    }
    let scope = gate.scope(&identity);
    let view = match state.settings().tenant(scope.id()).await {
        Ok(view) => view,
        Err(_) => state.settings().platform(),
    };
    let max_rows = view.u64_or("data-export.max-rows", 50_000).clamp(1, 1_000_000);
    let deadline_seconds = view.u64_or("data-export.deadline-seconds", 60).clamp(1, 600);
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.permission_result(&caller, EXPORT_RECORDS)? {
        return Err(ApiError::forbidden("export", &collection_name).into());
    }
    let authorization = gate.authorization(&identity, &caller);
    let engine = state.engine().with_user_authorization(authorization);
    let collection = match engine.resolve(&mut tx, &collection_name, Fresh::Registry).await {
        Ok(resolved) => resolved.collection.clone(),
        Err(core_query::EngineError::CollectionNotFound(_)) => {
            return Err(ApiError::forbidden("export", &collection_name).into());
        }
        Err(e) => return Err(ApiError::from(e).into()),
    };
    let read = gate.access(&caller, &mut tx, &collection, Operation::Read).await?;
    let columns = columns(&collection, &read, options.columns.clone())?;
    drop(tx);

    // The first page decides the rest: the list's own refusal is the export's, and the count is
    // checked before a byte is sent.
    let mut first_params = params.clone();
    first_params.push(("page[number]".to_owned(), "1".to_owned()));
    let answer = list_with(
        State(state.clone()),
        request_id.clone(),
        head.clone(),
        &collection_name,
        &first_params,
    )
    .await;
    if !answer.status().is_success() {
        return Err(Refusal::Answer(Box::new(answer)));
    }
    let bytes = axum::body::to_bytes(answer.into_body(), 64 << 20)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|e| ApiError::internal(&e))?;
    let total = document
        .pointer("/meta/page/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if total > max_rows {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            DATA_EXPORT_TOO_LARGE,
            format!("the export has {total} rows; at most {max_rows} may be exported"),
        )
        .with_meta(Map::from_iter([
            ("count".to_owned(), json!(total)),
            ("limit".to_owned(), json!(max_rows)),
        ]))
        .into());
    }
    let first = (
        document
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        document.pointer("/links/next").is_some_and(Value::is_string),
    );
    audit(
        &state,
        &identity,
        &head,
        &request_id,
        &collection_name,
        &options,
        total,
        columns.len(),
    )
    .await?;

    let media = if options.csv {
        "text/csv; charset=utf-8"
    } else {
        "application/json"
    };
    let extension = if options.csv { "csv" } else { "json" };
    let date = jiff::Timestamp::now().to_string();
    let filename = format!("{collection_name}-{}.{extension}", &date[..10]);
    let render = Render { columns, options };
    let plan = Plan {
        state,
        request_id,
        head,
        collection: collection_name,
        params,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(deadline_seconds),
    };
    let plan = std::sync::Arc::new(plan);
    let pages = move |number: u64| {
        let plan = std::sync::Arc::clone(&plan);
        async move { fetch(&plan, number).await }
    };
    let mut response = Response::new(Body::from_stream(stream(render, first, pages)));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(media) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(response.into_response())
}

/// `data-export.created` in the outbox (R25): who exported what, in which shape, how many rows
/// and columns; never a value.
#[allow(clippy::too_many_arguments)]
async fn audit<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    head: &RequestHead,
    request_id: &RequestId,
    collection: &str,
    options: &Options,
    rows: u64,
    columns: usize,
) -> Result<(), ApiError> {
    let gate = state.gate();
    let scope = gate.scope(identity);
    let mut tx = state
        .db()
        .begin_tenant(&scope, gate.binding(identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(identity, &mut tx).await?;
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let emitter = state.engine().pipeline().emitter();
    let queue = emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"an export needs the audit queue"))?;
    let agent = head.headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok());
    let ip = gate.client_ip(identity);
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    let details = json!({
        "collection": collection,
        "format": if options.csv { "csv" } else { "json" },
        "rows": rows,
        "columns": columns,
        "includeIds": options.include_ids,
    });
    let event = core_metadata::audit::builder(CREATED, &actor, Some(request_id.as_str()), client.as_ref())
        .target(Some(kn_audit::Target::new("collection", collection.to_owned(), None)))
        .details(&details)
        .build()
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    let receipt = kn_audit::enqueue(queue, &mut tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    emitter
        .outbox()
        .commit(tx, vec![receipt])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const VECTORS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../kn-protocol/ui/export-values.v1.json"
    ));

    /// R22: every case of the shared table, the cells and the headers in order.
    #[test]
    fn export_values_table() {
        let table: Value = serde_json::from_str(VECTORS).unwrap();
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let field = &case["field"];
            let options = &case["options"];
            let labels = field
                .pointer("/picklist/values")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .map(|v| {
                            (
                                v["value"].as_str().unwrap().to_owned(),
                                v["label"].as_str().unwrap().to_owned(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let column = Column {
                name: field["name"].as_str().unwrap().to_owned(),
                display: field["displayName"].as_str().unwrap().to_owned(),
                kind: Kind::of_name(field["type"].as_str().unwrap()),
                labels,
            };
            if options.get("refused").is_some() {
                assert!(case["expected"].is_null(), "{name}");
                assert_eq!(field["encrypted"], true, "{name}");
                continue;
            }
            let header_labels = options["headerLabels"].as_bool().unwrap();
            let include_ids = options["includeIds"].as_bool().unwrap();
            let headers = column.headers(header_labels, include_ids);
            let written = cells(&column, &case["value"], include_ids, header_labels);
            let neutral: Vec<String> = written
                .iter()
                .map(|cell| {
                    let quoted = csv_cell(cell);
                    quoted[1..quoted.len() - 1].replace("\"\"", "\"")
                })
                .collect();
            let expected: Vec<(String, String)> = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    (
                        e["header"].as_str().unwrap().to_owned(),
                        e["cell"].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            let actual: Vec<(String, String)> = headers.into_iter().zip(neutral).collect();
            assert_eq!(actual, expected, "{name}");
        }
    }

    /// R23: a page that fails ends the stream with an error item and nothing after it, never a
    /// clean end; a later page the reader never asked for is not read.
    #[tokio::test]
    async fn a_failed_page_cuts_the_stream() {
        use futures::StreamExt as _;
        let params = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
        };
        let options = options(&params(&[("fileFormat", "json")]), None).unwrap();
        let render = Render {
            columns: Vec::new(),
            options,
        };
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counted = std::sync::Arc::clone(&reads);
        let pages = move |number: u64| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                if number == 2 {
                    Err(std::io::Error::other("page 2 failed"))
                } else {
                    Ok((Vec::new(), true))
                }
            }
        };
        let items: Vec<_> = stream(render, (Vec::new(), true), pages).collect().await;
        assert!(
            items.last().is_some_and(Result::is_err),
            "the stream ends in its error: {items:?}"
        );
        assert_eq!(
            items.iter().filter(|item| item.is_err()).count(),
            1,
            "nothing follows the error, no closing bracket: {items:?}"
        );
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "page 3 was never read"
        );
        let written: String = items
            .iter()
            .filter_map(|item| item.as_ref().ok())
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .collect();
        assert!(!written.contains(']'), "a cut JSON file is never closed: {written}");
    }

    #[test]
    fn the_options_are_checked() {
        let params = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
        };
        let ok = options(&params(&[("exportColumns", "a, b"), ("addBom", "true")]), None).unwrap();
        assert!(ok.csv && ok.bom && ok.header_labels && !ok.include_ids);
        assert_eq!(ok.columns, Some(vec!["a".to_owned(), "b".to_owned()]));
        assert!(!options(&params(&[("fileFormat", "json")]), Some("text/csv")).is_ok());
        assert!(!options(&params(&[]), Some("application/json")).unwrap().csv);
        assert!(options(&params(&[("fileFormat", "xml")]), None).is_err());
        assert!(options(&params(&[("includeIds", "yes")]), None).is_err());
        assert!(options(&params(&[]), Some("image/png")).is_err());
    }
}
