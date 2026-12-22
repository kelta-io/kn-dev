//! `POST /{slug}/api/bulk-jobs` (spec p6/09 C5–C8, C23): the create.
//!
//! In order, the first failure answering and nothing written (C6): this process's parse slot
//! (`503 BULK_BUSY`); the body's shape; in one read-only `TenantTx` as the caller, the job's own
//! permission, the collection, the operation's object grant, the match field, the active-job
//! counts and the caller's view of the fields; that transaction closed, the file decoded and
//! parsed with no connection held, and its columns checked against that view; then the generic
//! create of `bulk-jobs` with the parsed file as input-only values, whose hooks take the bulk
//! lock, count again and write the rows, the first queue job and the audit event (`hooks`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use core_api::error::ApiError;
use core_api::{Gate, Operation};
use core_metadata::{Actor, Amr, FieldError, InputOnly, WriteError};
use core_model::{Classification, Collection, Origin};
use core_query::{EngineError, Fresh, ReadScope};
use core_settings::api::RequestHead;
use kn_config::Secret;
use kn_service::RequestId;
use kn_service::assertion::Credential;
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization as _;
use uuid::Uuid;

use super::parse::{self, Format, ParseError, Parsed};
use super::{BULK_BUSY, BULK_FILE_TOO_LARGE, BULK_JOBS, BULK_TOO_MANY_ROWS, BulkJobs, BulkSettings, input};

/// The longest cleaned file name, in characters (spec p6/04's attachment rule).
const MAX_NAME_CHARS: usize = 255;
/// The most bytes of a create body this route reads before the cap check (the body limit of
/// the route, `settings::RouteBodyCap`, bounds it first).
const MAX_BODY_BYTES: usize = 80 << 20;

/// One of the four operations (R1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Insert,
    Update,
    Upsert,
    Delete,
}

impl Op {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "insert" => Some(Self::Insert),
            "update" => Some(Self::Update),
            "upsert" => Some(Self::Upsert),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }

    /// The object grants the operation needs (C6 step 3).
    fn grants(self) -> &'static [Operation] {
        match self {
            Self::Insert => &[Operation::Create],
            Self::Update => &[Operation::Update],
            Self::Upsert => &[Operation::Create, Operation::Update],
            Self::Delete => &[Operation::Delete],
        }
    }
}

/// A `400` with one field error at `/data/attributes/<field>`.
pub(crate) fn invalid(field: &str, code: &str, message: impl Into<String>) -> ApiError {
    ApiError::from(WriteError::Validation(vec![FieldError::new(field, code, message)]))
}

pub(crate) fn invalid_with(field: &str, code: &str, message: impl Into<String>, meta: Map<String, Value>) -> ApiError {
    ApiError::from(WriteError::Validation(vec![
        FieldError::new(field, code, message).with_meta(meta),
    ]))
}

pub(crate) fn meta(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

/// The cleaned file name (spec p6/04): NFC, the path before the last `/` or `\` removed,
/// control and bidi characters removed, 1–255 characters.
pub(crate) fn clean_name(name: &str) -> Option<String> {
    let removed =
        |c: char| c.is_control() || ('\u{202A}'..='\u{202E}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c);
    let normalized: String = name.nfc().collect();
    let base = normalized.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base.chars().filter(|c| !removed(*c)).collect();
    (1..=MAX_NAME_CHARS)
        .contains(&cleaned.chars().count())
        .then_some(cleaned)
}

/// The delimiter's byte, or `None` for one C5 does not allow.
fn delimiter_of(value: &str) -> Option<u8> {
    match value {
        "," => Some(b','),
        ";" => Some(b';'),
        "\t" => Some(b'\t'),
        "|" => Some(b'|'),
        _ => None,
    }
}

/// The request's file and the attributes it sends, checked for shape (C6 step 1).
pub(crate) struct Request {
    pub(crate) op: Op,
    pub(crate) collection: String,
    pub(crate) match_field: Option<String>,
    pub(crate) format: Format,
    pub(crate) delimiter: u8,
    pub(crate) name: String,
    pub(crate) content: String,
    /// The body without `file`: what the generic create reads.
    pub(crate) rest: Value,
}

/// What a create's body is: a file's rows, or a list's selection (kn-dev spec p8/26 R13).
pub(crate) enum Kind {
    File(Box<Request>),
    Selection(Box<super::selection::SelectionRequest>),
}

fn json_body(bytes: &[u8]) -> Result<Value, ApiError> {
    serde_json::from_slice(bytes).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "the body is not a JSON document",
        )
    })
}

/// The body's kind: a `source` or an `action` makes it a selection (exactly one of file or
/// source, `bulkSourceOrFile`).
pub(crate) fn kind(bytes: &[u8]) -> Result<Kind, ApiError> {
    let mut document = json_body(bytes)?;
    let selects = document
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .is_some_and(|a| a.contains_key("source") || a.contains_key("action"));
    if selects {
        super::selection::request(document).map(|r| Kind::Selection(Box::new(r)))
    } else {
        request_of(&mut document).map(|r| Kind::File(Box::new(r)))
    }
}

/// Parses the body's shape (C5, C6 step 1).
#[cfg(test)]
pub(crate) fn request(bytes: &[u8]) -> Result<Request, ApiError> {
    let mut body = json_body(bytes)?;
    request_of(&mut body)
}

fn request_of(body: &mut Value) -> Result<Request, ApiError> {
    let attributes = body
        .pointer_mut("/data/attributes")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| invalid("operation", "required", "a bulk job needs its attributes"))?;
    let file = attributes.remove("file");
    let text =
        |attributes: &Map<String, Value>, name: &str| attributes.get(name).and_then(Value::as_str).map(str::to_owned);
    let op = match attributes.get("operation") {
        None | Some(Value::Null) => return Err(invalid("operation", "required", "operation is required")),
        Some(value) => value
            .as_str()
            .and_then(Op::parse)
            .ok_or_else(|| invalid("operation", "enum", "operation is insert, update, upsert or delete"))?,
    };
    let collection =
        text(attributes, "collection").ok_or_else(|| invalid("collection", "required", "collection is required"))?;
    let match_field = match attributes.get("matchField") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => return Err(invalid("matchField", "type", "matchField is a field name")),
    };
    let Some(Value::Object(file)) = file else {
        return Err(invalid(
            "file",
            "required",
            "file is required: {name, mediaType, content}",
        ));
    };
    let name = file
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("file/name", "required", "file.name is required"))?;
    let name = clean_name(name).ok_or_else(|| invalid("file/name", "maxLength", "file.name is 1 to 255 characters"))?;
    let format = file
        .get("mediaType")
        .and_then(Value::as_str)
        .and_then(Format::of_media_type)
        .ok_or_else(|| {
            invalid(
                "file/mediaType",
                "enum",
                "file.mediaType is text/csv, application/json or the .xlsx type",
            )
        })?;
    let content = file
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("file/content", "required", "file.content is required"))?
        .to_owned();
    let delimiter = match attributes.get("delimiter") {
        None | Some(Value::Null) => b',',
        Some(_) if format != Format::Csv => {
            return Err(invalid(
                "delimiter",
                "bulkDelimiterNotAllowed",
                "a delimiter applies to a CSV file only",
            ));
        }
        Some(value) => value
            .as_str()
            .and_then(delimiter_of)
            .ok_or_else(|| invalid("delimiter", "enum", "delimiter is one of , ; tab |"))?,
    };
    Ok(Request {
        op,
        collection,
        match_field,
        format,
        delimiter,
        name,
        content,
        rest: body.take(),
    })
}

/// What the read-only checks learned (C6 steps 2–5): the collection and the caller's view of it.
pub(crate) struct Checked {
    pub(crate) collection: Collection,
    pub(crate) read: ReadScope,
    /// Fields the caller may not write, per write the operation makes.
    pub(crate) restricted: BTreeSet<String>,
    pub(crate) match_field: String,
    pub(crate) limits: BulkSettings,
    pub(crate) credential: Value,
}

/// Whether `name` is unique on its own in `collection` (C7).
fn unique(collection: &Collection, name: &str) -> bool {
    collection.field(name).is_some_and(core_model::Field::has_unique_index)
        || collection
            .unique_keys
            .iter()
            .any(|key| key.fields.len() == 1 && key.fields[0] == name)
}

/// C7: the match field, in order: absent for insert; an unknown or hidden field; not unique.
fn match_field(op: Op, given: Option<&str>, collection: &Collection, read: &ReadScope) -> Result<String, ApiError> {
    if op == Op::Insert {
        return match given {
            None => Ok(String::new()),
            Some(_) => Err(invalid(
                "matchField",
                "bulkMatchFieldNotAllowed",
                "an insert job has no match field",
            )),
        };
    }
    let name = given.unwrap_or("id");
    if name == "id" {
        return Ok(name.to_owned());
    }
    if collection.field(name).is_none() || read.hides(collection, name) {
        return Err(invalid(
            "matchField",
            "reference",
            format!("{name} is not a field of the collection"),
        ));
    }
    if !unique(collection, name) {
        return Err(invalid(
            "matchField",
            "bulkMatchFieldNotUnique",
            format!("{name} is not unique on its own"),
        ));
    }
    Ok(name.to_owned())
}

/// The creating credential (C2): `{kind: "pat", id}` for a personal access token (the edge's
/// `cpid`), `{kind: "app", id: <client id>}` for a connected app's token (its `capp`), `null`
/// for a browser session. The create route is tagged `credential-source`, so the edge signs the
/// id; a PAT or app caller whose assertion names none is refused rather than stored unchecked.
pub(crate) fn credential_of(amr: Option<Amr>, pat: Option<Uuid>, app: Option<&str>) -> Result<Value, ApiError> {
    match amr {
        Some(Amr::Oidc) | None => Ok(Value::Null),
        Some(Amr::App) => app
            .map(|client_id| json!({"kind": "app", "id": client_id}))
            .ok_or_else(ApiError::unauthorized),
        Some(_) => pat
            .map(|id| json!({"kind": "pat", "id": id}))
            .ok_or_else(ApiError::unauthorized),
    }
}

async fn checks(state: &BulkJobs, head: &RequestHead, request: &Request) -> Result<Checked, ApiError> {
    let records = &state.records;
    let gate = records.gate();
    let identity = gate.identify(head).await?;
    let scope = gate.scope(&identity);
    let limits = BulkSettings::of(records.settings(), scope.id()).await;
    let mut tx = records
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    match gate.actor(&caller) {
        Some(Actor::User { via: None, .. }) => {}
        Some(Actor::User { via: Some(_), .. }) => return Err(ApiError::forbidden("create", BULK_JOBS)),
        _ => return Err(ApiError::unauthorized()),
    }
    let authorization = gate.authorization(&identity, &caller);
    let engine = records.engine().with_user_authorization(authorization.clone());
    // C4: the job's own permission.
    let jobs = engine
        .resolve(&mut tx, BULK_JOBS, Fresh::Registry)
        .await?
        .collection
        .clone();
    gate.access(&caller, &mut tx, &jobs, Operation::Create).await?;
    // Kn-dev spec p8/26 R9: the collection also admits `RUN_BULK_ACTIONS`, which starts a
    // selection job only; a file job needs its own permission.
    if !gate.permission_result(&caller, super::BULK_RECORD_JOBS)? {
        return Err(ApiError::forbidden("create", BULK_JOBS));
    }
    // C6 step 2: a user collection the caller may read; one that does not exist answers alike.
    let unknown = || invalid("collection", "reference", "no collection of that name can be read");
    let collection = match engine.resolve(&mut tx, &request.collection, Fresh::Registry).await {
        Ok(resolved) => resolved.collection.clone(),
        Err(EngineError::CollectionNotFound(_)) => return Err(unknown()),
        Err(e) => return Err(e.into()),
    };
    if collection.origin != Origin::User {
        return Err(invalid(
            "collection",
            "bulkCollectionNotAllowed",
            "a bulk job writes a user collection",
        ));
    }
    let read = match gate.access(&caller, &mut tx, &collection, Operation::Read).await {
        Ok(read) => read,
        Err(e) if e.is_denial() => return Err(unknown()),
        Err(e) => return Err(e),
    };
    // C6 step 3: the operation's object grants.
    let mut restricted = BTreeSet::new();
    for grant in request.op.grants() {
        gate.access(&caller, &mut tx, &collection, *grant).await?;
        if matches!(grant, Operation::Create | Operation::Update) {
            let admissions = gate.admissions(&caller, &collection, *grant)?;
            if let Some(entry) = admissions.entry(collection.name()) {
                for field in &collection.fields {
                    if entry.restricts(field.name()) {
                        restricted.insert(field.name().to_owned());
                    }
                }
            }
        }
    }
    // C6 step 4.
    let match_field = match_field(request.op, request.match_field.as_deref(), &collection, &read)?;
    // C6 step 5: the early count (the create counts again under the bulk lock).
    let owner = gate.subject(&identity).ok_or_else(ApiError::unauthorized)?;
    let counts = super::hooks::active_counts(&mut tx, owner)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    if let Some(refusal) = super::hooks::limit_reached(&limits, counts) {
        return Err(refusal.into());
    }
    drop(tx);
    let pat = match gate.credential(&identity) {
        Some(Credential::Pat { id, .. }) => Some(id),
        _ => None,
    };
    let credential = credential_of(authorization.as_ref().map(|a| a.amr()), pat, identity.assertion_app())?;
    Ok(Checked {
        collection,
        read,
        restricted,
        match_field,
        limits,
        credential,
    })
}

/// C8's file errors, at `/data/attributes/file/content`, never quoting a cell.
fn file_error(error: ParseError) -> ApiError {
    const AT: &str = "file/content";
    match error {
        ParseError::Invalid { row, reason } => {
            let mut m = meta(&[("reason", json!(reason))]);
            if let Some(row) = row {
                m.insert("row".to_owned(), json!(row));
            }
            invalid_with(AT, "bulkFileInvalid", "the file cannot be read", m)
        }
        ParseError::Empty => invalid(AT, "bulkFileEmpty", "the file has no data row"),
        ParseError::TooManyRows { limit } => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            BULK_TOO_MANY_ROWS,
            format!("the file has more than {limit} data rows"),
        )
        .with_source(kn_jsonapi::Source::Pointer("/data/attributes/file/content".to_owned()))
        .with_meta(meta(&[("limit", json!(limit))])),
        ParseError::ColumnDuplicate { column } => invalid_with(
            AT,
            "bulkColumnDuplicate",
            "a column appears twice",
            meta(&[("column", json!(column))]),
        ),
    }
}

/// C8, C23: every column against what the caller may see and write.
pub(crate) fn check_columns(op: Op, columns: &[String], checked: &Checked, at: &str) -> Result<(), ApiError> {
    let collection = &checked.collection;
    let refuse = |code: &str, column: &str, message: &str| {
        Err(invalid_with(
            at,
            code,
            message.to_owned(),
            meta(&[("column", json!(column))]),
        ))
    };
    for column in columns {
        if column == "id" {
            if op == Op::Insert || checked.match_field != "id" {
                return refuse("bulkColumnNotAllowed", column, "id is a column only as the match field");
            }
            continue;
        }
        let Some(field) = collection.field(column).filter(|f| f.companion_of.is_none()) else {
            return refuse(
                "bulkColumnUnknown",
                column,
                "the column names no field of the collection",
            );
        };
        if checked.read.hides(collection, column) {
            return refuse(
                "bulkColumnUnknown",
                column,
                "the column names no field of the collection",
            );
        }
        if field.spec.encrypted || field.spec.classification == Some(Classification::Secret) || field.spec.server_only {
            return refuse(
                "bulkColumnProtected",
                column,
                "an encrypted or secret field cannot be loaded from a file",
            );
        }
        if op == Op::Delete {
            if *column != checked.match_field {
                return refuse(
                    "bulkColumnNotAllowed",
                    column,
                    "a delete file holds the match column only",
                );
            }
            continue;
        }
        if *column == checked.match_field && op == Op::Update {
            continue;
        }
        let fixed = matches!(op, Op::Update | Op::Upsert) && collection.is_immutable(column);
        let not_writable = field.audit
            || field.spec.system_maintained
            || field.spec.derived
            || field.entry.computed
            || field.spec.formula.is_some()
            || field.spec.rollup.is_some()
            || field.spec.auto_number.is_some()
            || checked.restricted.contains(column.as_str())
            || fixed;
        if not_writable {
            return refuse(
                "bulkColumnNotWritable",
                column,
                "the column names a field you cannot write",
            );
        }
    }
    if op != Op::Insert && !columns.contains(&checked.match_field) {
        return Err(invalid_with(
            at,
            "bulkMatchColumnMissing",
            "the file needs the match field's column",
            meta(&[("column", json!(checked.match_field))]),
        ));
    }
    Ok(())
}

/// The parsed rows as stored (C9): each row's present cells by column.
fn stored_rows(parsed: &Parsed) -> Vec<Value> {
    parsed
        .rows
        .iter()
        .map(|cells| {
            let row: Map<String, Value> = parsed
                .columns
                .iter()
                .zip(cells)
                .filter_map(|(column, cell)| cell.clone().map(|value| (column.clone(), value)))
                .collect();
            Value::Object(row)
        })
        .collect()
}

/// The slot of one parse in this process (C5): released when dropped.
pub(crate) struct Slot(Arc<std::sync::atomic::AtomicU64>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn slot(state: &BulkJobs) -> Option<Slot> {
    let max = BulkSettings::of_view(&state.records.settings().platform()).max_concurrent_creates;
    let taken = state.parsing.fetch_add(1, Ordering::AcqRel);
    let slot = Slot(state.parsing.clone());
    (taken < max).then_some(slot)
}

/// `POST /{slug}/api/bulk-jobs`.
pub(crate) async fn create(
    State(state): State<BulkJobs>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    body: Body,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    // C5: the slot before the body is read.
    let Some(_slot) = slot(&state) else {
        return ctx.error(
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                BULK_BUSY,
                "too many bulk jobs are being created; try again",
            )
            .with_retry_after(2),
        );
    };
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return ctx.error(ApiError::payload_too_large(MAX_BODY_BYTES as u64)),
    };
    match prepare_any(&state, &request_id, &head, &bytes).await {
        Ok((input, rest)) => {
            let records = state.records.with_input_only(Arc::new(input));
            core_api::records::create(
                State(records),
                request_id,
                head,
                Path((slug, BULK_JOBS.to_owned())),
                rest,
            )
            .await
        }
        Err(error) => ctx.error(error),
    }
}

/// Everything before the write, for either body.
async fn prepare_any(
    state: &BulkJobs,
    request_id: &RequestId,
    head: &RequestHead,
    bytes: &[u8],
) -> Result<(InputOnly, Bytes), ApiError> {
    // A caller with no subject is refused before the body is parsed, like every record route.
    let gate = state.records.gate();
    if gate.subject(&gate.identify(head).await?).is_none() {
        return Err(ApiError::worded(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED.no_credential",
            &[],
        ));
    }
    match kind(bytes)? {
        Kind::File(request) => prepare(state, head, *request).await,
        Kind::Selection(request) => super::selection::prepare(state, request_id, head, *request).await,
    }
}

/// A file job's checks, the decode, the parse, the column checks.
async fn prepare(state: &BulkJobs, head: &RequestHead, request: Request) -> Result<(InputOnly, Bytes), ApiError> {
    let checked = checks(state, head, &request).await?;
    // C5: the decode and the size, with no transaction open.
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(request.content.as_bytes())
        .map_err(|_| {
            invalid(
                "file/content",
                "contentEncoding",
                "file.content is not standard base64 with padding",
            )
        })?;
    let size = decoded.len() as u64;
    if size > checked.limits.max_file_bytes {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            BULK_FILE_TOO_LARGE,
            format!("the file is over {} bytes", checked.limits.max_file_bytes),
        )
        .with_source(kn_jsonapi::Source::Pointer("/data/attributes/file/content".to_owned()))
        .with_meta(meta(&[("limit", json!(checked.limits.max_file_bytes))])));
    }
    let (format, delimiter, limits) = (request.format, request.delimiter, checked.limits.parse_limits());
    let parsed = tokio::task::spawn_blocking(move || parse::parse(format, &decoded, delimiter, limits))
        .await
        .map_err(|e| ApiError::internal(&e))?
        .map_err(file_error)?;
    check_columns(request.op, &parsed.columns, &checked, "file/content")?;
    let collection_ref = checked
        .collection
        .id
        .map(|id| id.to_string())
        .ok_or_else(|| ApiError::internal(&"a user collection without its row id"))?;
    let values: BTreeMap<String, Secret<Value>> = [
        (input::FORMAT, json!(format.as_str())),
        (input::FILE_BYTES, json!(size)),
        (input::FILE_NAME, json!(request.name)),
        (input::COLUMNS, json!(parsed.columns)),
        (input::ROWS_TOTAL, json!(parsed.rows.len())),
        (input::COLLECTION_REF, json!(collection_ref)),
        (input::CREDENTIAL, checked.credential.clone()),
        (input::ROWS, Value::Array(stored_rows(&parsed))),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), Secret::new(value)))
    .collect();
    let rest = serde_json::to_vec(&request.rest).map_err(|e| ApiError::internal(&e))?;
    Ok((InputOnly::new(BULK_JOBS, values), Bytes::from(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(attributes: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": "bulk-jobs", "attributes": attributes}})).unwrap()
    }

    fn file(media_type: &str) -> Value {
        json!({"name": "../x/people.csv", "mediaType": media_type, "content": "aWQK"})
    }

    #[test]
    fn the_body_shape_is_checked_and_file_taken_out() {
        let ok = request(&body(
            json!({"operation": "insert", "collection": "people", "file": file("text/csv")}),
        ))
        .unwrap();
        assert_eq!(ok.op, Op::Insert);
        assert_eq!(ok.name, "people.csv");
        assert_eq!(ok.delimiter, b',');
        assert!(ok.rest.pointer("/data/attributes/file").is_none());
        let code = |attributes: Value| request(&body(attributes)).err().map(|e| e.errors()[0]["code"].clone());
        assert_eq!(
            code(json!({"operation": "merge", "collection": "p", "file": file("text/csv")})),
            Some(json!("enum"))
        );
        assert_eq!(
            code(json!({"operation": "insert", "collection": "p", "file": file("text/plain")})),
            Some(json!("enum"))
        );
        assert_eq!(
            code(json!({"operation": "insert", "collection": "p", "delimiter": ";", "file": file("application/json")})),
            Some(json!("bulkDelimiterNotAllowed"))
        );
        assert_eq!(
            code(json!({"operation": "insert", "collection": "p"})),
            Some(json!("required"))
        );
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("C:\\a\\b.csv").as_deref(), Some("b.csv"));
        assert_eq!(clean_name("a\u{202E}b.csv").as_deref(), Some("ab.csv"));
        assert_eq!(clean_name("dir/"), None);
        assert_eq!(clean_name(&"x".repeat(256)), None);
    }

    #[test]
    fn stored_rows_leave_absent_cells_out() {
        let parsed = Parsed {
            columns: vec!["a".into(), "b".into()],
            rows: vec![vec![Some(json!("1")), None], vec![None, Some(Value::Null)]],
        };
        assert_eq!(stored_rows(&parsed), vec![json!({"a": "1"}), json!({"b": null})]);
    }

    #[test]
    fn credentials_by_method() {
        let id = Uuid::from_u128(7);
        let app = "kca_01jz0000000000000000000000";
        assert_eq!(
            credential_of(Some(Amr::Oidc), Some(id), Some(app)).unwrap(),
            Value::Null
        );
        assert_eq!(credential_of(None, None, None).unwrap(), Value::Null);
        assert_eq!(
            credential_of(Some(Amr::Pat), Some(id), None).unwrap(),
            json!({"kind": "pat", "id": id})
        );
        assert_eq!(
            credential_of(Some(Amr::App), None, Some(app)).unwrap(),
            json!({"kind": "app", "id": app})
        );
        // A PAT or app caller whose assertion names no credential is refused, never stored bare.
        assert!(credential_of(Some(Amr::Pat), None, Some(app)).is_err());
        assert!(credential_of(Some(Amr::App), Some(id), None).is_err());
    }
}
