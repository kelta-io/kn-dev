//! Atomic multi-record writes (kn-dev spec p10/02): `POST /{slug}/api/operations`, JSON:API 1.1's
//! Atomic Operations extension, and the engine a flow's `record.transaction` shares.
//!
//! - [`parse`] reads the document (R2, R3, R4): every structural fault with its pointer into the
//!   request, `lid`s checked statically (declared once, before use, with one type).
//! - [`run`] runs the operations in order against a [`Runner`] (R5, R10, R12): each is the single
//!   write as the caller, in its own savepoint; a failed one is collected and the next is still
//!   checked, unless it uses a `lid` a failed `add` declared; the pass stops at
//!   `atomic.max-errors`, at a server fault (`5xx`) and at `atomic.max-written-rows`.
//! - [`locate`] gives a write's error its place in the request (R13).
//! - [`operations`] is the route (R1, R6–R9, R14–R24): one transaction, the idempotency key row
//!   first ([`keys`], R16–R19), the group checks and the outbox commit last, `dryRun` rolled back.
//!
//! The record entry is [`crate::records::atomic_call`]: nothing here re-implements a stage.

pub mod keys;
pub mod ledger;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use core_metadata::group_check::{Change, Touched};
use core_metadata::hooks::RuleWarning;
use core_settings::api::RequestHead;
use futures::future::BoxFuture;
use kn_jsonapi::{ErrorObject, Policy, Source};
use kn_service::RequestId;
use kn_settings::View;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::error::{ApiError, Context, VALIDATION_TITLE};
use crate::records::{self, AtomicCall, Gate, RecordsState, ToolOperation, ToolReady, context, db_error};

/// The extension's URI (R1).
pub const EXT: &str = "https://jsonapi.org/ext/atomic";
/// The route (R1).
pub const PATH: &str = "/{slug}/api/operations";
/// The route's negotiation: `dryRun` and the extension, on this route only (spec p2/40 D9).
pub const POLICY: Policy = Policy::new().params(&["dryRun"]).ext(&[EXT]);

/// `atomic.max-operations` (R2).
pub const MAX_OPERATIONS: &str = "atomic.max-operations";
/// `atomic.max-body-bytes` (R2).
pub const MAX_BODY_BYTES: &str = "atomic.max-body-bytes";
/// `atomic.max-written-rows` (R20).
pub const MAX_WRITTEN_ROWS: &str = "atomic.max-written-rows";
/// `atomic.deadline-ms` (R20).
pub const DEADLINE_MS: &str = "atomic.deadline-ms";
/// `atomic.max-errors` (R12).
pub const MAX_ERRORS: &str = "atomic.max-errors";
/// `atomic.idempotency-ttl-hours` (R19).
pub const TTL_HOURS: &str = "atomic.idempotency-ttl-hours";
/// `atomic.max-stored-response-bytes` (R19).
pub const MAX_STORED_BYTES: &str = "atomic.max-stored-response-bytes";
/// `service.shutdown.deadline-ms`: the deadline never passes it less 2000 ms (R20).
pub const SHUTDOWN_DEADLINE_MS: &str = "service.shutdown.deadline-ms";

/// `422`: the request would write more records than `atomic.max-written-rows` (R20).
pub const ATOMIC_TOO_LARGE: &str = "ATOMIC_TOO_LARGE";
/// `422`: a collection definition write mixed with data writes (R24).
pub const ATOMIC_DDL_MIXED: &str = "ATOMIC_DDL_MIXED";
/// `504`: the request's deadline passed (R20).
pub const ATOMIC_TIMEOUT: &str = "ATOMIC_TIMEOUT";
/// `409`: an `Idempotency-Key` used with another body (R18).
pub const IDEMPOTENCY_KEY_REUSED: &str = "IDEMPOTENCY_KEY_REUSED";
/// `400`: a `lid` declared twice (R4).
pub const LID_DUPLICATE: &str = "lidDuplicate";
/// `400`: a `lid` used before, or without, its `add` (R4).
pub const LID_UNRESOLVED: &str = "lidUnresolved";
/// `400`: a relationship operation or an `href` (R3).
pub const UNSUPPORTED_OPERATION: &str = "unsupportedOperation";
/// `meta.operation` of a delegated refusal (R8).
pub const NEEDS_APPROVAL: &str = "OPERATION_NEEDS_APPROVAL";
/// The request header of R16.
pub const IDEMPOTENCY_HEADER: &str = "Idempotency-Key";

/// Which part of a collection's definition is DDL (R24): `collections` and `fields` rows.
const DEFINITION_COLLECTIONS: [&str; 2] = [core_model::kernel::COLLECTIONS, core_model::kernel::FIELDS];

// ---- The document ---------------------------------------------------------------------------

/// What an operation does (R3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Creates a record.
    Add,
    /// Changes one.
    Update,
    /// Deletes one.
    Remove,
}

impl Kind {
    fn change(self) -> Change {
        match self {
            Kind::Add => Change::Add,
            Kind::Update => Change::Update,
            Kind::Remove => Change::Remove,
        }
    }
}

/// The record an `update` or `remove` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// By id.
    Id(String),
    /// By the `lid` of an earlier `add`.
    Lid(String),
}

/// One parsed operation (R3).
#[derive(Clone, Debug)]
pub struct Operation {
    /// Its place in the request.
    pub index: usize,
    /// What it does.
    pub kind: Kind,
    /// The collection (`type`).
    pub collection: String,
    /// The record an `update` or `remove` names.
    pub target: Option<Target>,
    /// Whether `ref` named the target, for an error's pointer.
    pub by_ref: bool,
    /// The `lid` an `add` declares.
    pub declares: Option<String>,
    /// `data.attributes`.
    pub attributes: Option<Value>,
    /// `data.relationships`, linkages possibly by `lid`.
    pub relationships: Option<Map<String, Value>>,
    /// `meta.ifMatch` (R7).
    pub if_match: Option<String>,
    /// `meta.postingKey` (kn-dev spec p10/04 R10): the `add`s of one collection that share a key
    /// are one ledger posting group.
    pub posting_key: Option<String>,
    /// The entry a ledger reversal's contra entry reverses (kn-dev spec p10/04 R16): set by the
    /// `_reversals` route only, never parsed from a request.
    pub reverses: Option<uuid::Uuid>,
    /// Every `lid` the operation uses: its target's and its relationships'.
    pub uses: Vec<String>,
}

impl Operation {
    /// The `lid` the operation is known by in an error: its declared one, or its target's.
    pub fn lid(&self) -> Option<&str> {
        self.declares.as_deref().or(match &self.target {
            Some(Target::Lid(lid)) => Some(lid.as_str()),
            _ => None,
        })
    }
}

/// The limits of one request (R2, R12, R20).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `atomic.max-operations`.
    pub operations: usize,
    /// `atomic.max-written-rows`.
    pub written: u64,
    /// `atomic.max-errors`.
    pub errors: usize,
}

impl Limits {
    /// The limits `view` holds.
    pub fn of(view: &View) -> Self {
        Self {
            operations: usize::try_from(view.u64_or(MAX_OPERATIONS, 100)).unwrap_or(100).max(1),
            written: view.u64_or(MAX_WRITTEN_ROWS, 1000).max(1),
            errors: usize::try_from(view.u64_or(MAX_ERRORS, 50)).unwrap_or(50).max(1),
        }
    }
}

fn at(pointer: String) -> Source {
    Source::Pointer(pointer)
}

fn field(code: &str, detail: impl Into<String>, pointer: String) -> ApiError {
    ApiError::of(
        ErrorObject::new(StatusCode::BAD_REQUEST, code, detail)
            .with_title(VALIDATION_TITLE)
            .with_source(at(pointer)),
    )
}

fn payload(detail: impl Into<String>, pointer: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(at(pointer))
}

/// Whether `lid` is a valid local id (R4).
pub fn valid_lid(lid: &str) -> bool {
    (1..=64).contains(&lid.len())
        && lid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

/// What a `lid`-bearing member is, for the static checks.
struct Lids {
    /// `lid` to the collection it was declared for.
    declared: BTreeMap<String, String>,
}

impl Lids {
    fn resolve(&self, lid: &str, collection: &str, pointer: &str, errors: &mut Vec<ApiError>) -> bool {
        match self.declared.get(lid) {
            None => {
                errors.push(field(
                    LID_UNRESOLVED,
                    format!("The lid '{lid}' names no record an earlier operation adds"),
                    pointer.to_owned(),
                ));
                false
            }
            Some(declared) if declared != collection => {
                errors.push(
                    ApiError::worded(
                        StatusCode::CONFLICT,
                        "TYPE_CONFLICT",
                        &[("sent", collection), ("expected", declared)],
                    )
                    .with_source(at(pointer.to_owned())),
                );
                false
            }
            Some(_) => true,
        }
    }
}

/// Checks and collects the `lid` linkages of `relationships` (R4): `{type, lid}` of a to-one or of
/// each to-many member.
fn relationship_lids(
    relationships: &Map<String, Value>,
    base: &str,
    lids: &Lids,
    uses: &mut Vec<String>,
    errors: &mut Vec<ApiError>,
) {
    for (name, relationship) in relationships {
        let at_data = format!("{base}/relationships/{name}/data");
        let Some(data) = relationship.get("data") else {
            continue;
        };
        let identifiers: Vec<(String, &Value)> = match data {
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| (format!("{at_data}/{i}"), item))
                .collect(),
            other => vec![(at_data, other)],
        };
        for (pointer, identifier) in identifiers {
            let Some(object) = identifier.as_object() else {
                continue;
            };
            let Some(lid) = object.get("lid").and_then(Value::as_str) else {
                continue;
            };
            let kind = object.get("type").and_then(Value::as_str).unwrap_or_default();
            if !valid_lid(lid) {
                errors.push(field(
                    "pattern",
                    "A lid is 1 to 64 letters, digits, dots, underscores or hyphens",
                    format!("{pointer}/lid"),
                ));
            } else if lids.resolve(lid, kind, &pointer, errors) {
                uses.push(lid.to_owned());
            }
        }
    }
}

/// The document of a request (R2, R3, R4): its operations, or every structural fault at once.
///
/// # Errors
/// The faults, each with its pointer; none of them has run any operation (R14).
pub fn parse(bytes: &[u8], max_operations: usize) -> Result<Vec<Operation>, ApiError> {
    let document: Value = serde_json::from_slice(bytes)
        .map_err(|_| ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_json", &[]))?;
    let Value::Object(document) = document else {
        return Err(ApiError::worded(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD.not_object",
            &[],
        ));
    };
    if let Some(name) = document
        .keys()
        .find(|k| !matches!(k.as_str(), "atomic:operations" | "meta"))
    {
        return Err(payload(
            "A request has atomic:operations and meta",
            format!("/{}", name.replace('~', "~0").replace('/', "~1")),
        ));
    }
    let Some(Value::Array(items)) = document.get("atomic:operations") else {
        return Err(field(
            "required",
            "A request has an atomic:operations array",
            "/atomic:operations".to_owned(),
        ));
    };
    if items.is_empty() {
        return Err(field(
            "minItems",
            "atomic:operations holds at least one operation",
            "/atomic:operations".to_owned(),
        ));
    }
    if items.len() > max_operations {
        return Err(field(
            "maxItems",
            format!("atomic:operations holds at most {max_operations} operations"),
            "/atomic:operations".to_owned(),
        )
        .with_meta(Map::from_iter([("limit".to_owned(), json!(max_operations))])));
    }
    let mut lids = Lids {
        declared: BTreeMap::new(),
    };
    let mut operations = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(operation) = parse_operation(index, item, &mut lids, &mut errors) {
            operations.push(operation);
        }
    }
    match ApiError::all(errors) {
        Some(errors) => Err(errors),
        None => Ok(operations),
    }
}

#[allow(clippy::too_many_lines)] // one operation's checks, in the order the rules list them
fn parse_operation(index: usize, item: &Value, lids: &mut Lids, errors: &mut Vec<ApiError>) -> Option<Operation> {
    let base = format!("/atomic:operations/{index}");
    let Some(object) = item.as_object() else {
        errors.push(payload("An operation is an object", base));
        return None;
    };
    let before = errors.len();
    for name in object.keys() {
        if !matches!(name.as_str(), "op" | "ref" | "href" | "data" | "meta") {
            errors.push(payload(
                "An operation has op, ref, data and meta",
                format!("{base}/{name}"),
            ));
        }
    }
    if object.contains_key("href") {
        errors.push(field(
            UNSUPPORTED_OPERATION,
            "An operation addresses a resource by ref, never by href",
            format!("{base}/href"),
        ));
    }
    let kind = match object.get("op").and_then(Value::as_str) {
        Some("add") => Some(Kind::Add),
        Some("update") => Some(Kind::Update),
        Some("remove") => Some(Kind::Remove),
        Some(_) => {
            errors.push(field("enum", "op is add, update or remove", format!("{base}/op")));
            None
        }
        None => {
            errors.push(field("required", "An operation has an op", format!("{base}/op")));
            None
        }
    };
    let kind = kind?;
    let reference = match object.get("ref") {
        None | Some(Value::Null) => None,
        Some(Value::Object(reference)) => Some(reference),
        Some(_) => {
            errors.push(payload("ref is an object", format!("{base}/ref")));
            return None;
        }
    };
    let data = match object.get("data") {
        None | Some(Value::Null) => None,
        Some(Value::Object(data)) => Some(data),
        Some(_) => {
            errors.push(payload("data is a resource object", format!("{base}/data")));
            return None;
        }
    };
    if let Some(reference) = reference {
        if reference.contains_key("relationship") {
            errors.push(field(
                UNSUPPORTED_OPERATION,
                "A relationship is set by the resource's own relationships",
                format!("{base}/ref/relationship"),
            ));
        }
        if let Some(name) = reference
            .keys()
            .find(|k| !matches!(k.as_str(), "type" | "id" | "lid" | "relationship"))
        {
            errors.push(payload("ref has type, id and lid", format!("{base}/ref/{name}")));
        }
    }
    // The collection and the target.
    let sent = |value: Option<&Map<String, Value>>, name: &str| {
        value
            .and_then(|v| v.get(name))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let (ref_type, ref_id, ref_lid) = (sent(reference, "type"), sent(reference, "id"), sent(reference, "lid"));
    let (data_type, data_id, data_lid) = (sent(data, "type"), sent(data, "id"), sent(data, "lid"));
    let mut operation = Operation {
        index,
        kind,
        collection: String::new(),
        target: None,
        by_ref: reference.is_some(),
        declares: None,
        attributes: None,
        relationships: None,
        if_match: None,
        posting_key: None,
        reverses: None,
        uses: Vec::new(),
    };
    match kind {
        Kind::Add => {
            if reference.is_some() {
                errors.push(payload("An add takes no ref", format!("{base}/ref")));
            }
            let Some(data) = data else {
                errors.push(field("required", "An add has data", format!("{base}/data")));
                return None;
            };
            match &data_type {
                Some(kind) => kind.clone_into(&mut operation.collection),
                None => errors.push(field("required", "data has a type", format!("{base}/data/type"))),
            }
            if data.contains_key("id") {
                errors.push(
                    ApiError::worded(StatusCode::FORBIDDEN, "CLIENT_ID_UNSUPPORTED", &[])
                        .with_source(at(format!("{base}/data/id"))),
                );
            }
            if let Some(lid) = data_lid {
                if !valid_lid(&lid) {
                    errors.push(field(
                        "pattern",
                        "A lid is 1 to 64 letters, digits, dots, underscores or hyphens",
                        format!("{base}/data/lid"),
                    ));
                } else if lids.declared.contains_key(&lid) {
                    errors.push(field(
                        LID_DUPLICATE,
                        format!("The lid '{lid}' is declared by an earlier operation"),
                        format!("{base}/data/lid"),
                    ));
                } else if !operation.collection.is_empty() {
                    operation.declares = Some(lid);
                }
            } else if data.contains_key("lid") {
                errors.push(payload("A lid is a string", format!("{base}/data/lid")));
            }
        }
        Kind::Update | Kind::Remove => {
            let (kind_at, id, lid, id_at) = match (reference, data) {
                (Some(_), _) => (ref_type, ref_id, ref_lid, format!("{base}/ref")),
                (None, Some(_)) if kind == Kind::Update => (
                    data_type.clone(),
                    data_id.clone(),
                    data_lid.clone(),
                    format!("{base}/data"),
                ),
                _ => {
                    errors.push(field("required", "An operation has a ref", format!("{base}/ref")));
                    return None;
                }
            };
            match kind_at {
                Some(kind) => kind.clone_into(&mut operation.collection),
                None => errors.push(field("required", "A ref has a type", format!("{id_at}/type"))),
            }
            // An update may name its target by ref and repeat it in data: they must agree.
            if reference.is_some()
                && kind == Kind::Update
                && let Some(sent) = data_type.as_deref()
                && !operation.collection.is_empty()
                && sent != operation.collection
            {
                errors.push(
                    ApiError::worded(
                        StatusCode::CONFLICT,
                        "TYPE_CONFLICT",
                        &[("sent", sent), ("expected", &operation.collection)],
                    )
                    .with_source(at(format!("{base}/data/type"))),
                );
            }
            if reference.is_some()
                && kind == Kind::Update
                && let (Some(sent), Some(named)) = (data_id.as_deref(), ref_id_of(reference))
                && sent != named
            {
                errors.push(
                    ApiError::worded(
                        StatusCode::CONFLICT,
                        "ID_CONFLICT",
                        &[("sent", sent), ("expected", named)],
                    )
                    .with_source(at(format!("{base}/data/id"))),
                );
            }
            match (id, lid) {
                (Some(_), Some(_)) => errors.push(payload("A target has an id or a lid, not both", id_at)),
                (Some(id), None) => operation.target = Some(Target::Id(id)),
                (None, Some(lid)) => {
                    if !valid_lid(&lid) {
                        errors.push(field(
                            "pattern",
                            "A lid is 1 to 64 letters, digits, dots, underscores or hyphens",
                            format!("{id_at}/lid"),
                        ));
                    } else if !operation.collection.is_empty()
                        && lids.resolve(&lid, &operation.collection, &format!("{id_at}/lid"), errors)
                    {
                        operation.uses.push(lid.clone());
                        operation.target = Some(Target::Lid(lid));
                    }
                }
                (None, None) => errors.push(field("required", "A target has an id or a lid", format!("{id_at}/id"))),
            }
            if kind == Kind::Remove && data.is_some() {
                errors.push(payload("A remove takes no data", format!("{base}/data")));
            }
            if kind == Kind::Update && data.is_none() {
                errors.push(field("required", "An update has data", format!("{base}/data")));
            }
        }
    }
    if let Some(data) = data {
        if let Some(name) = data.keys().find(|k| {
            !matches!(
                k.as_str(),
                "type" | "id" | "lid" | "attributes" | "relationships" | "meta"
            )
        }) {
            errors.push(payload(
                "data has type, id, lid, attributes and relationships",
                format!("{base}/data/{name}"),
            ));
        }
        match data.get("attributes") {
            None | Some(Value::Null) => {}
            Some(attributes @ Value::Object(_)) => operation.attributes = Some(attributes.clone()),
            Some(_) => errors.push(payload("attributes is an object", format!("{base}/data/attributes"))),
        }
        match data.get("relationships") {
            None | Some(Value::Null) => {}
            Some(Value::Object(relationships)) => {
                let mut uses = Vec::new();
                relationship_lids(relationships, &format!("{base}/data"), lids, &mut uses, errors);
                operation.uses.extend(uses);
                operation.relationships = Some(relationships.clone());
            }
            Some(_) => errors.push(payload(
                "relationships is an object",
                format!("{base}/data/relationships"),
            )),
        }
    }
    match object.get("meta") {
        None | Some(Value::Null) => {}
        Some(Value::Object(meta)) => {
            match meta.get("ifMatch") {
                None => {}
                Some(Value::String(tag)) => operation.if_match = Some(tag.clone()),
                Some(_) => errors.push(field("type", "ifMatch is a string", format!("{base}/meta/ifMatch"))),
            }
            match meta.get("postingKey") {
                None => {}
                Some(Value::String(key)) if (1..=100).contains(&key.chars().count()) && kind == Kind::Add => {
                    operation.posting_key = Some(key.clone());
                }
                Some(_) => errors.push(field(
                    "pattern",
                    "postingKey is a string of 1 to 100 characters, on an add",
                    format!("{base}/meta/postingKey"),
                )),
            }
        }
        Some(_) => errors.push(payload("meta is an object", format!("{base}/meta"))),
    }
    if errors.len() > before {
        return None;
    }
    // The lid is taken only once the whole operation is sound, so a later operation never
    // resolves against an add that did not parse.
    if let Some(lid) = &operation.declares {
        lids.declared.insert(lid.clone(), operation.collection.clone());
    }
    Some(operation)
}

fn ref_id_of(reference: Option<&Map<String, Value>>) -> Option<&str> {
    reference.and_then(|r| r.get("id")).and_then(Value::as_str)
}

/// The operations of a flow's `record.transaction` input (R25): `{op, collection, id?, lid?,
/// attributes?, references?}`, as the same [`Operation`]s. A fault is at a pointer into the tool's
/// `operations`.
///
/// # Errors
/// The faults, each at `/operations/<i>/…`.
pub fn parse_tool(input: &Value, max_operations: usize) -> Result<Vec<Operation>, ApiError> {
    let Some(items) = input.get("operations").and_then(Value::as_array) else {
        return Err(field("required", "operations is an array", "/operations".to_owned()));
    };
    if items.is_empty() {
        return Err(field(
            "minItems",
            "operations holds an operation",
            "/operations".to_owned(),
        ));
    }
    if items.len() > max_operations {
        return Err(field(
            "maxItems",
            format!("operations holds at most {max_operations} operations"),
            "/operations".to_owned(),
        ));
    }
    // The tool's shape becomes the document's, so one parser judges both.
    let converted: Vec<Value> = items
        .iter()
        .map(|item| {
            let text = |name: &str| item.get(name).and_then(Value::as_str);
            let mut data = Map::new();
            if let Some(collection) = text("collection") {
                data.insert("type".into(), json!(collection));
            }
            if let Some(attributes) = item.get("attributes") {
                data.insert("attributes".into(), attributes.clone());
            }
            if let Some(Value::Object(references)) = item.get("references") {
                let relationships: Map<String, Value> = references
                    .iter()
                    .map(|(name, identifier)| (name.clone(), json!({"data": identifier})))
                    .collect();
                data.insert("relationships".into(), Value::Object(relationships));
            }
            let mut operation = Map::new();
            let verb = text("op").unwrap_or_default();
            operation.insert("op".into(), json!(verb));
            let mut target = Map::new();
            if let Some(collection) = text("collection") {
                target.insert("type".into(), json!(collection));
            }
            if let Some(id) = text("id") {
                target.insert("id".into(), json!(id));
            }
            match verb {
                "add" => {
                    if let Some(lid) = text("lid") {
                        data.insert("lid".into(), json!(lid));
                    }
                    operation.insert("data".into(), Value::Object(data));
                }
                _ => {
                    if let Some(lid) = text("lid") {
                        target.insert("lid".into(), json!(lid));
                    }
                    operation.insert("ref".into(), Value::Object(target));
                    if verb == "update" {
                        operation.insert("data".into(), Value::Object(data));
                    }
                }
            }
            Value::Object(operation)
        })
        .collect();
    let bytes = serde_json::to_vec(&json!({ "atomic:operations": converted })).unwrap_or_default();
    parse(&bytes, max_operations).map_err(|error| to_tool_pointers(error, &[]))
}

/// A parse fault's pointers in the tool's own shape: `/atomic:operations/<i>/data/attributes/<f>`
/// as `/operations/<i>/attributes/<f>`.
fn to_tool_pointers(error: ApiError, _: &[()]) -> ApiError {
    map_pointers(error, tool_pointer)
}

fn map_pointers(error: ApiError, f: impl Fn(&str) -> String) -> ApiError {
    let status = error.status();
    let retryable = error.is_retryable();
    let objects = error
        .error_objects()
        .iter()
        .cloned()
        .map(|mut object| {
            if let Some(Source::Pointer(pointer)) = object.source_mut() {
                *pointer = f(pointer);
            }
            object
        })
        .collect();
    let mapped = ApiError::from_objects(status, objects);
    if retryable { mapped.retryable() } else { mapped }
}

/// The tool's pointer of a request pointer (R25).
fn tool_pointer(pointer: &str) -> String {
    let Some(rest) = pointer.strip_prefix("/atomic:operations") else {
        return pointer.replace("/data/attributes", "/attributes");
    };
    let (index, tail) = rest
        .trim_start_matches('/')
        .split_once('/')
        .map_or((rest.trim_start_matches('/'), ""), |(i, t)| (i, t));
    if index.is_empty() {
        return "/operations".to_owned();
    }
    let tail = tail
        .strip_prefix("data/attributes")
        .map(|t| format!("/attributes{t}"))
        .or_else(|| {
            tail.strip_prefix("data/relationships")
                .map(|t| format!("/references{}", t.strip_suffix("/data").unwrap_or(t)))
        })
        .or_else(|| tail.strip_prefix("ref/id").map(|_| "/id".to_owned()))
        .or_else(|| tail.strip_prefix("data/id").map(|_| "/id".to_owned()))
        .or_else(|| tail.strip_prefix("ref/lid").map(|_| "/lid".to_owned()))
        .or_else(|| tail.strip_prefix("data/lid").map(|_| "/lid".to_owned()))
        .or_else(|| tail.strip_prefix("data/type").map(|_| "/collection".to_owned()))
        .or_else(|| tail.strip_prefix("ref/type").map(|_| "/collection".to_owned()))
        .or_else(|| tail.strip_prefix("op").map(|_| "/op".to_owned()))
        .unwrap_or_default();
    format!("/operations/{index}{tail}")
}

// ---- Running --------------------------------------------------------------------------------

/// One operation as the runner runs it: the single write's own request, lids resolved.
#[derive(Debug)]
pub struct Step<'a> {
    /// Its place in the request.
    pub index: usize,
    /// What it does.
    pub kind: Kind,
    /// The collection.
    pub collection: &'a str,
    /// The write's operation at the record entry.
    pub operation: ToolOperation,
    /// `meta.ifMatch`.
    pub if_match: Option<&'a str>,
}

/// What a step answered.
#[derive(Debug, Default)]
pub struct Stepped {
    /// The record's id (an `add`'s new one).
    pub id: Option<String>,
    /// The resource the single route serves for it; `None` after a remove.
    pub resource: Option<Value>,
    /// Records written, cascades and derived writes included (R20): the events it enqueued.
    pub written: u64,
    /// The true `WARNING` rules of the write (kn-dev spec p8/32 R13a).
    pub warnings: Vec<RuleWarning>,
}

/// What runs a step against the record entry, in the request's transaction.
pub trait Runner: Send {
    /// Runs `step` in a savepoint: a failure leaves the transaction as it was before the step.
    fn run<'a>(&'a mut self, step: Step<'a>) -> BoxFuture<'a, Result<Stepped, ApiError>>;
}

/// An operation that failed: its error, before it is located in the request.
#[derive(Debug)]
pub struct Failed {
    /// The operation's index.
    pub index: usize,
    /// The single write's own error.
    pub error: ApiError,
}

/// What [`run`] found.
#[derive(Debug)]
pub struct Finished {
    /// One entry per operation: the resource of an `add` and an `update`, `None` otherwise.
    pub resources: Vec<Option<Value>>,
    /// Each operation's true `WARNING` rules (kn-dev spec p8/32 R13a).
    pub warnings: Vec<Vec<RuleWarning>>,
    /// The id each operation wrote, in order (a skipped or failed one has none).
    pub ids: Vec<Option<String>>,
    /// The failures, in order (R12).
    pub failed: Vec<Failed>,
    /// The operations not run because a `lid` they use was declared by a failed `add` (R12).
    pub skipped: Vec<usize>,
    /// The error cap was reached (R12).
    pub truncated: bool,
    /// What each successful operation did, in order (R22).
    pub touched: Vec<Touched>,
    /// Records written by the successful operations.
    pub written: u64,
}

/// How a pass ended without a verdict per operation: a fault of the request as a whole.
#[derive(Debug)]
pub enum Aborted {
    /// A server fault or a busy database in operation `index` (R21): the request is that error.
    Fault {
        /// The operation.
        index: usize,
        /// Its error.
        error: ApiError,
    },
    /// The request would write more than `atomic.max-written-rows` (R20).
    TooLarge {
        /// The limit.
        limit: u64,
    },
}

/// The step of `operation` with its lids resolved from `ids` (R4).
fn step_of<'a>(operation: &'a Operation, ids: &BTreeMap<String, String>) -> Step<'a> {
    let target = match &operation.target {
        Some(Target::Id(id)) => Some(id.clone()),
        Some(Target::Lid(lid)) => ids.get(lid).cloned(),
        None => None,
    };
    let document = |id: Option<&str>| {
        let mut data = Map::new();
        data.insert("type".into(), json!(operation.collection));
        if let Some(id) = id {
            data.insert("id".into(), json!(id));
        }
        if let Some(attributes) = &operation.attributes {
            data.insert("attributes".into(), attributes.clone());
        }
        if let Some(relationships) = &operation.relationships {
            data.insert("relationships".into(), Value::Object(resolved(relationships, ids)));
        }
        Bytes::from(json!({ "data": data }).to_string())
    };
    let call = match (operation.kind, target) {
        (Kind::Add, _) => ToolOperation::Create(document(None)),
        (Kind::Update, Some(id)) => {
            let bytes = document(Some(&id));
            ToolOperation::Update(id, bytes)
        }
        (Kind::Remove, Some(id)) => ToolOperation::Delete(id),
        // A target by a lid with no id cannot reach here: its add failed, so the step was skipped.
        (_, None) => ToolOperation::Delete(String::new()),
    };
    Step {
        index: operation.index,
        kind: operation.kind,
        collection: &operation.collection,
        operation: call,
        if_match: operation.if_match.as_deref(),
    }
}

/// `relationships` with each `{type, lid}` linkage as `{type, id}` (R4).
fn resolved(relationships: &Map<String, Value>, ids: &BTreeMap<String, String>) -> Map<String, Value> {
    let identify = |identifier: &Value| -> Value {
        let Some(object) = identifier.as_object() else {
            return identifier.clone();
        };
        match object.get("lid").and_then(Value::as_str).and_then(|lid| ids.get(lid)) {
            Some(id) => json!({"type": object.get("type").cloned().unwrap_or(Value::Null), "id": id}),
            None => identifier.clone(),
        }
    };
    relationships
        .iter()
        .map(|(name, relationship)| {
            let mut relationship = relationship.clone();
            if let Some(data) = relationship.get_mut("data") {
                *data = match &*data {
                    Value::Array(items) => Value::Array(items.iter().map(identify).collect()),
                    other => identify(other),
                };
            }
            (name.clone(), relationship)
        })
        .collect()
}

/// **The pass** (R5, R10, R12, R20, R21): `operations` in order against `runner`. See the module
/// docs for what stops it.
///
/// # Errors
/// [`Aborted`] when a fault or the row cap ends the request before every operation had its verdict.
pub async fn run<R: Runner>(operations: &[Operation], limits: Limits, runner: &mut R) -> Result<Finished, Aborted> {
    let mut finished = Finished {
        resources: vec![None; operations.len()],
        warnings: vec![Vec::new(); operations.len()],
        ids: vec![None; operations.len()],
        failed: Vec::new(),
        skipped: Vec::new(),
        truncated: false,
        touched: Vec::new(),
        written: 0,
    };
    let mut lids: BTreeMap<String, String> = BTreeMap::new();
    let mut broken: BTreeSet<&str> = BTreeSet::new();
    for operation in operations {
        if operation.uses.iter().any(|lid| broken.contains(lid.as_str())) {
            if let Some(lid) = &operation.declares {
                broken.insert(lid);
            }
            finished.skipped.push(operation.index);
            continue;
        }
        let step = step_of(operation, &lids);
        match runner.run(step).await {
            Ok(stepped) => {
                finished.written += stepped.written;
                if finished.written > limits.written {
                    return Err(Aborted::TooLarge { limit: limits.written });
                }
                if let (Some(lid), Some(id)) = (&operation.declares, &stepped.id) {
                    lids.insert(lid.clone(), id.clone());
                }
                let id = stepped.id.clone().or_else(|| match &operation.target {
                    Some(Target::Id(id)) => Some(id.clone()),
                    Some(Target::Lid(lid)) => lids.get(lid).cloned(),
                    None => None,
                });
                if let Some(id) = &id {
                    finished.touched.push(Touched {
                        operation: operation.index,
                        collection: operation.collection.clone(),
                        id: crate::body::stored_text(id),
                        change: operation.kind.change(),
                    });
                }
                finished.ids[operation.index] = id;
                finished.resources[operation.index] = stepped.resource;
                finished.warnings[operation.index] = stepped.warnings;
            }
            Err(error) if error.status().is_server_error() => {
                return Err(Aborted::Fault {
                    index: operation.index,
                    error,
                });
            }
            Err(error) => {
                if let Some(lid) = &operation.declares {
                    broken.insert(lid);
                }
                finished.failed.push(Failed {
                    index: operation.index,
                    error,
                });
                if finished.failed.len() >= limits.errors {
                    finished.truncated = true;
                    break;
                }
            }
        }
    }
    Ok(finished)
}

// ---- Errors in place ------------------------------------------------------------------------

/// Where a request's error pointers point (R13, R25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `/atomic:operations/<i>/…`.
    Document,
    /// `/operations/<i>/…`, a flow tool's.
    Tool,
}

/// `error`, the single write's own for `operation`, as an error of the request (R13): each
/// `source.pointer` prefixed by the operation's place, an error with no pointer at the operation,
/// `meta.operation` and `meta.lid` added.
pub fn locate(operation: &Operation, error: ApiError, style: Style) -> ApiError {
    let base = format!("/atomic:operations/{}", operation.index);
    let status = error.status();
    let retryable = error.is_retryable();
    let objects = error
        .error_objects()
        .iter()
        .cloned()
        .map(|mut object| {
            let code = object.code().to_owned();
            let record_missing = code == "NOT_FOUND" && operation.kind != Kind::Add;
            let pointer = match object.source().cloned() {
                Some(Source::Pointer(pointer)) => format!("{base}{pointer}"),
                _ if record_missing && operation.by_ref => format!("{base}/ref/id"),
                _ if record_missing => format!("{base}/data/id"),
                _ => base.clone(),
            };
            *object.source_mut() = Some(Source::Pointer(match style {
                Style::Document => pointer,
                Style::Tool => tool_pointer(&pointer),
            }));
            let marker = if code == NEEDS_APPROVAL {
                Value::String("atomic-operations".to_owned())
            } else {
                json!(operation.index)
            };
            let mut object = object.with_meta("operation", marker);
            if let Some(lid) = operation.lid() {
                object = object.with_meta("lid", Value::String(lid.to_owned()));
            }
            object
        })
        .collect();
    let located = ApiError::from_objects(status, objects);
    if retryable { located.retryable() } else { located }
}

/// The error of a failed request: every failure located (R13), the first one's status (R14).
pub fn failure(operations: &[Operation], failed: Vec<Failed>, style: Style) -> Option<ApiError> {
    let mut located: Vec<ApiError> = failed
        .into_iter()
        .filter_map(|failed| {
            operations
                .iter()
                .find(|operation| operation.index == failed.index)
                .map(|operation| locate(operation, failed.error, style))
        })
        .collect();
    let first = located.first()?.status();
    let mut objects = Vec::new();
    for error in &mut located {
        objects.extend(error.error_objects().iter().cloned());
    }
    Some(ApiError::from_objects(first, objects))
}

/// The refusal of a group check (R22): at its operation's pointer when it names one, else at
/// `/atomic:operations`.
pub fn refusal(refusal: core_metadata::Refusal, operations: &[Operation], style: Style) -> ApiError {
    let error = ApiError::from(*refusal.error);
    match refusal.operation.and_then(|i| operations.iter().find(|o| o.index == i)) {
        Some(operation) => locate(operation, error, style),
        None => {
            let pointer = match style {
                Style::Document => "/atomic:operations",
                Style::Tool => "/operations",
            };
            let status = error.status();
            let objects = error
                .error_objects()
                .iter()
                .cloned()
                .map(|object| object.with_source(at(pointer.to_owned())))
                .collect();
            ApiError::from_objects(status, objects)
        }
    }
}

/// `422 ATOMIC_TOO_LARGE` (R20).
pub fn too_large(limit: u64) -> ApiError {
    ApiError::of(
        ErrorObject::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            ATOMIC_TOO_LARGE,
            "The request would write more records than one atomic request may",
        )
        .with_title("Unprocessable Content")
        .with_meta("limit", json!(limit)),
    )
}

/// `422 ATOMIC_DDL_MIXED` at the first definition operation (R24), when the request has one next
/// to any other operation.
pub fn ddl_mixed(operations: &[Operation]) -> Option<ApiError> {
    let first = operations
        .iter()
        .find(|operation| DEFINITION_COLLECTIONS.contains(&operation.collection.as_str()))?;
    operations
        .iter()
        .any(|operation| !DEFINITION_COLLECTIONS.contains(&operation.collection.as_str()))
        .then(|| {
            ApiError::of(
                ErrorObject::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    ATOMIC_DDL_MIXED,
                    "A collection definition change cannot join a data transaction",
                )
                .with_title("Unprocessable Content")
                .with_source(at(format!("/atomic:operations/{}", first.index)))
                .with_meta("operation", json!(first.index)),
            )
        })
}

// ---- The route ------------------------------------------------------------------------------

/// What the route answers when it does not answer a document: an error and the top-level `meta`.
struct Reply {
    error: ApiError,
    meta: Map<String, Value>,
}

impl From<ApiError> for Reply {
    fn from(error: ApiError) -> Self {
        Self {
            error,
            meta: Map::new(),
        }
    }
}

/// Whether `Content-Type` carries the extension (R1).
fn carries_ext(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .is_some_and(|text| {
            text.split(';').skip(1).any(|parameter| {
                parameter.split_once('=').is_some_and(|(name, value)| {
                    name.trim().eq_ignore_ascii_case("ext")
                        && value.trim().trim_matches('"').split_whitespace().any(|uri| uri == EXT)
                })
            })
        })
}

/// The `Idempotency-Key` of a request (R16): `Ok(None)` without one.
fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let mut values = headers.get_all(IDEMPOTENCY_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let refused = |detail: &str| {
        ApiError::of(
            ErrorObject::new(StatusCode::BAD_REQUEST, "pattern", detail)
                .with_title(VALIDATION_TITLE)
                .with_source(Source::Header(IDEMPOTENCY_HEADER.to_owned())),
        )
    };
    if values.next().is_some() {
        return Err(refused("Idempotency-Key is sent once"));
    }
    let key = value
        .to_str()
        .map_err(|_| refused("Idempotency-Key is 1 to 128 letters, digits and . _ : -"))?;
    let valid = (1..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    if valid {
        Ok(Some(key.to_owned()))
    } else {
        Err(refused("Idempotency-Key is 1 to 128 letters, digits and . _ : -"))
    }
}

/// The request's digest (R18): SHA-256 of the JCS form of `{body, ext, route}`.
pub fn digest(body: &Value) -> String {
    let subject = json!({"body": body, "ext": EXT, "route": PATH});
    Sha256::digest(kn_service::operation_plan::jcs(&subject).as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The `dryRun` parameter (R15).
fn dry_run(head: &RequestHead) -> Result<bool, ApiError> {
    let mut found = None;
    for (name, value) in head
        .uri
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    {
        if name == "dryRun" {
            found = Some(match value.as_str() {
                "true" => true,
                "false" => false,
                _ => {
                    return Err(core_query::QueryError::new("dryRun", "dryRun is true or false").into());
                }
            });
        }
    }
    Ok(found.unwrap_or(false))
}

/// The resource an `add` or `update` served, with its `ETag` in `meta.etag` (R6).
fn served(resource: &Value) -> Value {
    let mut resource = resource.clone();
    let updated = resource.pointer("/attributes/updatedAt").cloned();
    if let (Some(updated), Value::Object(map)) = (updated, &mut resource) {
        let record = core_metadata::store::Record::from_iter([("updatedAt".to_owned(), updated)]);
        if let Some(tag) = core_query::etag(&record) {
            let meta = map.entry("meta").or_insert_with(|| json!({}));
            if let Value::Object(meta) = meta {
                meta.insert("etag".into(), json!(tag));
            }
        }
    }
    resource
}

/// The answer's document (R6): `atomic:results` in order and `meta`. A result whose write
/// stored a record with true `WARNING` rules reports them in `meta.validationWarnings`, as a
/// single write's document does (kn-dev spec p8/32 R13a).
fn results(
    operations: usize,
    resources: &[Option<Value>],
    warnings: &[Vec<RuleWarning>],
    meta: Map<String, Value>,
) -> Value {
    let results: Vec<Value> = resources
        .iter()
        .enumerate()
        .map(|(index, resource)| {
            let mut result = match resource {
                Some(resource) => json!({ "data": served(resource) }),
                None => json!({}),
            };
            if let Some(warnings) = warnings.get(index).filter(|warnings| !warnings.is_empty()) {
                result["meta"] = json!({ "validationWarnings": warnings });
            }
            result
        })
        .collect();
    let mut meta = meta;
    meta.insert("operations".into(), json!(operations));
    json!({ "atomic:results": results, "meta": meta })
}

/// The compact form of a stored answer (R19): each result's type and id only, no warnings.
fn compact(document: &Value) -> Value {
    let results: Vec<Value> = document
        .get("atomic:results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|result| match result.get("data") {
            Some(data) => json!({"data": {"type": data.get("type"), "id": data.get("id")}}),
            None => json!({}),
        })
        .collect();
    let mut compact = document.clone();
    compact["atomic:results"] = Value::Array(results);
    compact
}

/// The ledger stamps of the `add`s that carry a `postingKey` (kn-dev spec p10/04 R10): per
/// collection and key, one group id, the posting's content hash, and each entry's line, in order.
pub fn posting_stamps(
    operations: &[Operation],
    session: &core_metadata::extensions::WriteSession,
) -> BTreeMap<usize, core_metadata::EntryStamp> {
    let mut groups: BTreeMap<(&str, &str), Vec<&Operation>> = BTreeMap::new();
    for operation in operations {
        if let Some(key) = &operation.posting_key {
            groups
                .entry((operation.collection.as_str(), key.as_str()))
                .or_default()
                .push(operation);
        }
    }
    let posted_at = session.now().to_string();
    let mut stamps = BTreeMap::new();
    for ((_, key), members) in groups {
        let group = uuid::Uuid::now_v7();
        let entries: Vec<Value> = members
            .iter()
            .map(|o| json!({"a": o.attributes, "r": o.relationships, "v": o.reverses.map(|id| id.to_string())}))
            .collect();
        let hash = core_metadata::ledger_group::content_hash(&entries);
        for (line, operation) in members.iter().enumerate() {
            let reverses = operation.reverses;
            stamps.insert(
                operation.index,
                core_metadata::EntryStamp {
                    group,
                    line: i64::try_from(line + 1).unwrap_or(i64::MAX),
                    posting_key: key.to_owned(),
                    hash: hash.clone(),
                    posted_at: posted_at.clone(),
                    reverses,
                    last: line + 1 == members.len(),
                },
            );
        }
    }
    stamps
}

/// Runs a step against the record entry (R7).
struct RouteRunner<'r, 't, 'db, G: Gate> {
    state: &'r RecordsState<G>,
    identity: &'r G::Identity,
    ready: &'r ToolReady,
    tx: &'t mut kn_db::TenantTx<'db>,
    slug: &'r str,
    request_id: &'r RequestId,
    user_agent: Option<&'r HeaderValue>,
    session: &'r core_metadata::extensions::WriteSession,
    pending: Vec<kn_outbox::PendingReceipt>,
    /// The ledger stamp of each posting operation, by index (kn-dev spec p10/04 R10).
    stamps: &'r BTreeMap<usize, core_metadata::EntryStamp>,
}

impl<G: Gate> Runner for RouteRunner<'_, '_, '_, G> {
    fn run<'a>(&'a mut self, step: Step<'a>) -> BoxFuture<'a, Result<Stepped, ApiError>> {
        Box::pin(async move {
            let call = AtomicCall {
                slug: self.slug,
                collection: step.collection,
                operation: step.operation.clone(),
                if_match: step.if_match,
                request_id: self.request_id.clone(),
                user_agent: self.user_agent,
                session: self.session,
            };
            self.session.stamp_ledger_entry(self.stamps.get(&step.index).cloned());
            let answer = records::atomic_call(self.state, self.identity, self.ready, self.tx, &call).await;
            self.session.stamp_ledger_entry(None);
            let answer = answer?;
            let written = u64::try_from(answer.pending.len()).unwrap_or(u64::MAX);
            self.pending.extend(answer.pending);
            let resource = answer
                .document
                .and_then(|mut document| document.get_mut("data").map(Value::take));
            let id = match (&step.operation, &resource) {
                (ToolOperation::Update(id, _) | ToolOperation::Delete(id), _) => Some(id.clone()),
                (_, Some(resource)) => resource.get("id").and_then(Value::as_str).map(str::to_owned),
                _ => None,
            };
            Ok(Stepped {
                id,
                resource: resource.filter(|_| step.kind != Kind::Remove),
                written,
                warnings: answer.warnings,
            })
        })
    }
}

/// `POST /{slug}/api/operations` (R1–R24).
pub async fn operations<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let platform = state.settings.platform();
    let shutdown = platform
        .u64_or(SHUTDOWN_DEADLINE_MS, 30_000)
        .saturating_sub(2000)
        .max(1000);
    let deadline = platform.u64_or(DEADLINE_MS, 20_000).min(shutdown).max(1000);
    let served = serve(&state, &ctx, &head, &slug, bytes);
    let mut response = match tokio::time::timeout(Duration::from_millis(deadline), served).await {
        Ok(Ok(response)) => response,
        Ok(Err(reply)) => ctx.error_with_meta(reply.error, reply.meta),
        // Dropping the future drops the transaction: nothing is stored (R20).
        Err(_) => ctx.error(ApiError::of(
            ErrorObject::new(
                StatusCode::GATEWAY_TIMEOUT,
                ATOMIC_TIMEOUT,
                "The request took longer than the atomic deadline",
            )
            .with_meta("limit", json!(deadline)),
        )),
    };
    if let Ok(id) = HeaderValue::from_str(ctx.request_id.as_str()) {
        response.headers_mut().insert(kn_service::REQUEST_ID_HEADER, id);
    }
    // R1: every answer of the route carries the extension it was negotiated with.
    if let Ok(media) = HeaderValue::from_str(&format!("application/vnd.api+json; ext=\"{EXT}\"")) {
        response.headers_mut().insert(header::CONTENT_TYPE, media);
    }
    response
}

#[allow(clippy::too_many_lines)] // the request's steps in order (R1–R24)
async fn serve<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    slug: &str,
    bytes: Bytes,
) -> Result<Response, Reply> {
    let identity = state.gate.identify(head).await?;
    if state.gate.is_guest(&identity) || state.gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential().into());
    }
    // R1: the extension is required on this route.
    if !carries_ext(&head.headers) {
        return Err(ApiError::of(
            ErrorObject::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_MEDIA_TYPE",
                format!("Content-Type must carry ext=\"{EXT}\""),
            )
            .with_source(Source::Header("Content-Type".into())),
        )
        .into());
    }
    let scope = state.gate.scope(&identity);
    let view = state
        .settings
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let limits = Limits::of(&view);
    // R2: the body cap.
    let max_body = view.u64_or(MAX_BODY_BYTES, 1_048_576);
    if bytes.len() as u64 > max_body {
        return Err(ApiError::payload_too_large(max_body)
            .with_meta(Map::from_iter([("limit".to_owned(), json!(max_body))]))
            .into());
    }
    let dry = dry_run(head)?;
    let key = idempotency_key(&head.headers)?;
    if dry && key.is_some() {
        return Err(ApiError::of(
            ErrorObject::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                "A dry run takes no idempotency key",
            )
            .with_title(VALIDATION_TITLE)
            .with_source(Source::Header(IDEMPOTENCY_HEADER.to_owned())),
        )
        .into());
    }
    let operations = parse(&bytes, limits.operations)?;
    if let Some(mixed) = ddl_mixed(&operations) {
        return Err(mixed.into());
    }
    let principal = match &key {
        Some(_) => Some(state.gate.principal(&identity).ok_or_else(ApiError::no_credential)?),
        None => None,
    };
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let ready = records::tool_ready(state, &identity).await?;
    let session = core_metadata::extensions::WriteSession::new().with_dry_run(dry);
    // Kn-dev spec p4/11 → Before the transaction: each written collection's bound code is compiled
    // and pinned before a connection is taken.
    let mut prepared = BTreeSet::new();
    for operation in &operations {
        if prepared.insert((operation.collection.clone(), operation.kind == Kind::Remove)) {
            let bindings = state
                .engine
                .bindings(scope.id(), &operation.collection, operation.kind == Kind::Remove);
            if let (false, Some(runtime)) = (bindings.is_empty(), state.engine.pipeline().hooks().extensions()) {
                runtime.prepare(scope.id(), &session, &bindings).await;
            }
        }
    }
    let stamps = posting_stamps(&operations, &session);
    let mut tx = state
        .db
        .begin_tenant(&scope, state.gate.binding(&identity))
        .await
        .map_err(db_error)?;
    // R17: the key row first; a replay answers from it, and nothing runs.
    let claim = match (&key, &principal) {
        (Some(key), Some(principal)) => Some(
            keys::claim(
                &mut tx,
                keys::Key {
                    tenant: scope.id().as_uuid(),
                    principal,
                    key,
                    digest: &digest(&body),
                    request_id: ctx.request_id.as_str(),
                    ttl_hours: view.u64_or(TTL_HOURS, 24),
                },
            )
            .await
            .map_err(|e| ApiError::internal(&e))?,
        ),
        _ => None,
    };
    let key_row = match claim {
        None => None,
        Some(keys::Claim::Fresh(id)) => Some(id),
        Some(keys::Claim::Replay(stored)) => {
            tx.rollback().await.map_err(db_error)?;
            return Ok(stored.respond(ctx));
        }
        Some(keys::Claim::Reused) => {
            tx.rollback().await.map_err(db_error)?;
            return Err(ApiError::of(
                ErrorObject::new(
                    StatusCode::CONFLICT,
                    IDEMPOTENCY_KEY_REUSED,
                    "The idempotency key was used for another request",
                )
                .with_source(Source::Header(IDEMPOTENCY_HEADER.to_owned())),
            )
            .into());
        }
    };
    let user_agent = head.headers.get(header::USER_AGENT);
    let mut runner = RouteRunner {
        state,
        identity: &identity,
        ready: &ready,
        tx: &mut tx,
        slug,
        request_id: &ctx.request_id,
        user_agent,
        session: &session,
        pending: Vec::new(),
        stamps: &stamps,
    };
    let finished = match run(&operations, limits, &mut runner).await {
        Ok(finished) => finished,
        Err(Aborted::Fault { index, error }) => {
            let operation = operations.iter().find(|o| o.index == index);
            drop(runner);
            tx.rollback().await.ok();
            return Err(match operation {
                Some(operation) => locate(operation, error, Style::Document),
                None => error,
            }
            .into());
        }
        Err(Aborted::TooLarge { limit }) => {
            drop(runner);
            tx.rollback().await.ok();
            return Err(too_large(limit).into());
        }
    };
    let pending = std::mem::take(&mut runner.pending);
    drop(runner);
    let Finished {
        resources,
        warnings,
        failed,
        skipped,
        truncated,
        touched,
        ..
    } = finished;
    // R12, R13, R14: every failure at once, and nothing written.
    if let Some(error) = failure(&operations, failed, Style::Document) {
        tx.rollback().await.map_err(db_error)?;
        let mut meta = Map::new();
        if !skipped.is_empty() {
            meta.insert("skipped".into(), json!(skipped));
        }
        if truncated {
            meta.insert("errorsTruncated".into(), json!(true));
        }
        return Err(Reply { error, meta });
    }
    // R22: the group checks, once, over the whole group.
    if let Err(refused) = records::run_group_checks(state, &mut tx, &touched).await {
        tx.rollback().await.ok();
        return Err(refusal(refused, &operations, Style::Document).into());
    }
    let mut meta = Map::new();
    meta.insert("requestId".into(), json!(ctx.request_id.as_str()));
    if dry {
        // R15: the writes ran as a real request's would; none of them stays.
        tx.rollback().await.map_err(db_error)?;
        meta.insert("dryRun".into(), json!(true));
        let document = results(operations.len(), &resources, &warnings, meta);
        return Ok(ctx.document(StatusCode::OK, &document));
    }
    let document = results(operations.len(), &resources, &warnings, meta);
    // R17, R19: the answer is stored in the transaction, before the commit.
    if let Some(id) = key_row {
        let limit = view.u64_or(MAX_STORED_BYTES, 262_144);
        let full = document.to_string();
        let (stored, small) = if full.len() as u64 > limit {
            (compact(&document), true)
        } else {
            (document.clone(), false)
        };
        keys::complete(&mut tx, scope.id().as_uuid(), id, 200, &stored, small)
            .await
            .map_err(|e| ApiError::internal(&e))?;
    }
    // R23: the events commit with the writes.
    let receipts = state
        .engine
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    for receipt in &receipts {
        if let Err(error) = state.dispatcher.echo(receipt).await {
            // The NATS delivery of the same event applies it shortly.
            tracing::warn!(%error, "local echo of an atomic write failed");
        }
    }
    Ok(ctx.document(StatusCode::OK, &document))
}

#[cfg(test)]
mod tests;
