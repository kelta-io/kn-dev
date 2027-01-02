//! `POST /{slug}/api/documents` (kn-dev spec p6/12 → Generate): steps 1–9, the first failure
//! answering and nothing written. Steps 1–8 run under the generation deadline (C38): past it the
//! render is dropped, which aborts it (C21), and the answer is `504`. Step 9's `COMMIT` is never
//! cancelled once sent.

use std::collections::{BTreeMap, BTreeSet};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use core_api::error::ApiError;
use core_api::{Gate, Operation};
use core_authz::records::{Identity, RecordCaller};
use core_documents::prepare::{self, Source};
use core_documents::shape::{self, ShapeError};
use core_documents::templates::{self, Model, plan::ReadPlan};
use core_metadata::store::Tx;
use core_query::{EngineError, Fresh, ReadScope};
use core_settings::api::RequestHead;
use core_wasm::render::{
    Asset, Font, OutputKind, PdfOptions, RenderCall, RenderFailure, RenderKind, RenderLimits, RenderShare, Request,
};
use kn_service::RequestId;
use kn_settings::View;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use uuid::Uuid;

use super::access::{self, Reader};
use super::store::{self, FieldUsed, Rates, Row, Via};
use super::{DocumentSettings, Documents, GENERATE_DOCUMENTS, codes, events, meta, not_found, unprocessable};

/// The body of a generation (step 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Body {
    pub(crate) template: String,
    pub(crate) collection: String,
    pub(crate) record: String,
    pub(crate) idempotency_key: Option<String>,
    /// The snapshot relationship (kn-dev spec p10/07 R25).
    pub(crate) snapshot: Option<Uuid>,
}

pub(crate) fn invalid(member: &str, code: &str, detail: &str) -> ApiError {
    ApiError::from(core_metadata::WriteError::Validation(vec![
        core_metadata::FieldError::new(member, code, detail),
    ]))
}

/// Whether `key` is an idempotency key (`^[A-Za-z0-9_.:-]{1,200}$`).
fn key_ok(key: &str) -> bool {
    (1..=200).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

/// `400 INVALID_ID` at `pointer` (kn-dev spec p10/09 R22, R29).
fn invalid_id(pointer: &str, reason: &str, expected: Option<kn_wire_id::Prefix>) -> ApiError {
    let mut m = meta(&[("reason", json!(reason))]);
    if let Some(expected) = expected {
        m.insert("expectedPrefix".to_owned(), json!(expected.to_string()));
    }
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_ID", "Invalid id")
        .with_source(kn_jsonapi::Source::Pointer(pointer.to_owned()))
        .with_meta(m)
}

/// `400 INVALID_QUERY` at `filter[record]` (kn-dev spec p10/09 R23, R26).
pub(crate) fn invalid_record_filter(problem: &core_model::IdProblem) -> ApiError {
    core_query::QueryError::new("filter[record]", "filter[record] is a record id")
        .bad_id(problem.reason(), problem.expected().map(|p| p.to_string()))
        .into()
}

/// Step 1: `record` has the form of a wire id (kn-dev spec p10/09 R26 refuses a bare UUID);
/// [`resolve_record`] checks its prefix once the collection is known.
pub(crate) fn record_text(text: &str) -> Result<String, ApiError> {
    match kn_wire_id::decode(text) {
        Ok(_) => Ok(text.to_owned()),
        Err(error) => Err(invalid_id("/data/attributes/record", error.reason(), None)),
    }
}

/// The stored id of the wire id `text`, a record of `collection`.
pub(crate) async fn resolve_record(
    state: &Documents,
    tx: &mut kn_db::TenantTx<'_>,
    collection: &str,
    text: &str,
) -> Result<Uuid, ApiError> {
    let resolved = state
        .records
        .engine()
        .resolve(tx, collection, core_query::Fresh::Registry)
        .await
        .map_err(ApiError::from)?;
    resolved
        .collection
        .prefixes
        .stored(collection, text)
        .map_err(|problem| invalid_id("/data/attributes/record", problem.reason(), problem.expected()))
}

/// Step 1: the body's members, a missing or ill-typed one `400` at its pointer.
pub(crate) fn body(bytes: &[u8], stored_snapshot: impl FnOnce(&str) -> Option<Uuid>) -> Result<Body, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "the body is not a JSON document",
        )
    })?;
    if document.pointer("/data/type").and_then(Value::as_str) != Some(super::DOCUMENTS) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "the resource's type is documents",
        ));
    }
    let attributes = document
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("template", "required", "template is required"))?;
    let text = |name: &str| -> Result<String, ApiError> {
        match attributes.get(name) {
            None | Some(Value::Null) => Err(invalid(name, "required", &format!("{name} is required"))),
            Some(Value::String(value)) if !value.is_empty() => Ok(value.clone()),
            Some(_) => Err(invalid(name, "type", &format!("{name} is a string"))),
        }
    };
    let template = text("template")?;
    let collection = text("collection")?;
    let record = record_text(&text("record")?)?;
    let idempotency_key = match attributes.get("idempotencyKey") {
        None | Some(Value::Null) => None,
        Some(Value::String(key)) if key_ok(key) => Some(key.clone()),
        Some(_) => {
            return Err(invalid(
                "idempotencyKey",
                "pattern",
                "idempotencyKey is 1 to 200 of A-Z a-z 0-9 _ . : -",
            ));
        }
    };
    let snapshot = match document.pointer("/data/relationships/snapshot/data") {
        None | Some(Value::Null) => None,
        Some(data) => {
            let id = data.get("id").and_then(Value::as_str).and_then(stored_snapshot);
            match (data.get("type").and_then(Value::as_str), id) {
                (Some("data-snapshots"), Some(id)) => Some(id),
                _ => {
                    return Err(invalid("snapshot", "type", "snapshot is a data-snapshots linkage"));
                }
            }
        }
    };
    Ok(Body {
        template,
        collection,
        record,
        idempotency_key,
        snapshot,
    })
}

/// What steps 1–8 made.
enum Prepared {
    /// Step 5: the generator's document of this key.
    Replay(Box<Row>),
    /// Step 8: a rendered document, to store.
    Rendered(Box<Rendered>),
}

/// A rendered document before step 9.
pub(crate) struct Rendered {
    pub(crate) row: Row,
    pdf: Vec<u8>,
    pages: Vec<(i32, i32, i32, Vec<u8>)>,
    fields: Vec<FieldUsed>,
    records: Vec<(String, Uuid)>,
    key: Option<String>,
}

/// The template step 3 read.
pub(crate) struct Template {
    pub(crate) item: Map<String, Value>,
    pub(crate) version: i32,
}

/// Step 3's `422`: one answer for unknown, inactive, another collection's and a permission not
/// held.
pub(crate) fn unavailable() -> ApiError {
    unprocessable(
        codes::TEMPLATE_UNAVAILABLE,
        "no template of that key can be used for this collection",
        Some("/data/attributes/template"),
        Map::new(),
    )
}

/// The template node of a save error: its member without the last segment, relative to the item.
fn node_of(error: &core_metadata::FieldError) -> String {
    let field = error.field.as_deref().unwrap_or_default();
    let trimmed = field.rsplit_once('/').map_or(field, |(node, _)| node);
    format!("/{trimmed}")
}

/// Step 3: the template, active, of `collection`, with its permission held; then its paths
/// against the full metadata (`DOCUMENT_TEMPLATE_STALE`).
pub(crate) async fn template(
    state: &Documents,
    caller: &RecordCaller,
    tx: &mut kn_db::TenantTx<'_>,
    view: &View,
    key: &str,
    collection: Option<&str>,
    active_only: bool,
) -> Result<(Template, Model), ApiError> {
    let registry = state.records.engine().pipeline().registry();
    let gate = state.records.gate();
    let templates_collection = registry
        .get(templates::TEMPLATES)
        .ok_or_else(|| ApiError::internal(&"the document-templates collection is missing"))?
        .clone();
    let found = core_metadata::store::find_by(&mut Tx::Tenant(tx), &templates_collection, "key", &json!(key))
        .await
        .map_err(ApiError::from)?;
    let Some(item) = found.into_iter().next() else {
        return Err(unavailable());
    };
    let text = |name: &str| item.get(name).and_then(Value::as_str).map(str::to_owned);
    if active_only && item.get("active").and_then(Value::as_bool) != Some(true) {
        return Err(unavailable());
    }
    if let Some(collection) = collection
        && text("collection").as_deref() != Some(collection)
    {
        return Err(unavailable());
    }
    if let Some(permission) = text("permission")
        && !gate.permission_result(caller, &permission)?
    {
        return Err(unavailable());
    }
    let id = text("id")
        .and_then(|id| id.parse::<Uuid>().ok())
        .ok_or_else(|| ApiError::internal(&"a template without its id"))?;
    let model = Model::load(registry, &mut Tx::Tenant(tx))
        .await
        .map_err(ApiError::from)?;
    let sizes = core_documents::assets::sizes(registry, &mut Tx::Tenant(tx), &templates::asset_keys(&item))
        .await
        .map_err(ApiError::from)?;
    let problems = templates::check(&model, &item, &templates::Limits::of(view), &sizes);
    if let Some(problem) = problems.first() {
        return Err(unprocessable(
            codes::TEMPLATE_STALE,
            "the template names a field that changed; edit and save it again",
            None,
            meta(&[("pointer", json!(node_of(problem)))]),
        ));
    }
    let collection_id = core_metadata::history::collection_row_id(&mut Tx::Tenant(tx), templates::TEMPLATES)
        .await
        .map_err(ApiError::from)?;
    let version = match collection_id {
        Some(collection_id) => store::template_version(tx, collection_id, id)
            .await
            .map_err(|e| ApiError::internal(&e))?,
        None => 1,
    };
    Ok((Template { item, version }, model))
}

/// A cache of the reader's read scopes, by collection; `None` for one they may not read.
pub(crate) struct ReadScopes<'a> {
    reader: &'a Reader<'a>,
    scopes: BTreeMap<String, Option<(core_model::Collection, ReadScope)>>,
}

impl<'a> ReadScopes<'a> {
    pub(crate) fn new(reader: &'a Reader<'a>) -> Self {
        Self {
            reader,
            scopes: BTreeMap::new(),
        }
    }

    pub(crate) async fn get(
        &mut self,
        tx: &mut kn_db::TenantTx<'_>,
        name: &str,
    ) -> Result<Option<&(core_model::Collection, ReadScope)>, ApiError> {
        if !self.scopes.contains_key(name) {
            let scoped = match self.reader.engine.resolve(tx, name, Fresh::Registry).await {
                Err(EngineError::CollectionNotFound(_)) => None,
                Err(e) => return Err(e.into()),
                Ok(resolved) => {
                    match self
                        .reader
                        .gate
                        .access(self.reader.caller, tx, &resolved.collection, Operation::Read)
                        .await
                    {
                        Ok(scope) => Some((resolved.collection, scope)),
                        Err(e) if e.is_denial() => None,
                        Err(e) => return Err(e),
                    }
                }
            };
            self.scopes.insert(name.to_owned(), scoped);
        }
        Ok(self.scopes[name].as_ref())
    }
}

/// Step 4: the record (`404`), then every field the plan uses (`DOCUMENT_FIELD_HIDDEN` at the
/// first such node).
pub(crate) async fn check_reads(
    reader: &Reader<'_>,
    tx: &mut kn_db::TenantTx<'_>,
    plan: &ReadPlan,
    record: Uuid,
) -> Result<(), ApiError> {
    let mut scopes = ReadScopes::new(reader);
    let Some((root, scope)) = scopes.get(tx, &plan.root).await?.cloned() else {
        return Err(not_found());
    };
    if !reader
        .engine
        .readable(tx, &root, &scope, record)
        .await
        .map_err(ApiError::from)?
    {
        return Err(not_found());
    }
    for (node, fields) in &plan.uses {
        for (collection, field) in fields {
            let hidden = match scopes.get(tx, collection).await? {
                None => true,
                Some((collection, scope)) => scope.hides(collection, field),
            };
            if hidden {
                return Err(unprocessable(
                    codes::FIELD_HIDDEN,
                    "the template shows a field you cannot read",
                    None,
                    meta(&[("pointer", json!(node))]),
                ));
            }
        }
    }
    Ok(())
}

/// The `include` and `fields[…]` parameters of the plan's one read (C13).
pub(crate) fn read_params(plan: &ReadPlan) -> Vec<(String, String)> {
    let mut params = Vec::new();
    if !plan.include.is_empty() {
        params.push((
            "include".to_owned(),
            plan.include.iter().cloned().collect::<Vec<_>>().join(","),
        ));
    }
    for (collection, fields) in &plan.fieldsets {
        let mut fields: BTreeSet<&str> = fields.iter().map(String::as_str).collect();
        if fields.is_empty() {
            fields.insert("id");
        }
        params.push((
            format!("fields[{collection}]"),
            fields.into_iter().collect::<Vec<_>>().join(","),
        ));
    }
    params
}

/// Step 7's answers for a shaping refusal.
pub(crate) fn shape_error(error: &ShapeError) -> ApiError {
    match error {
        ShapeError::RecordHidden { node } => unprocessable(
            codes::RECORD_HIDDEN,
            "the template shows a related record you cannot read",
            None,
            meta(&[("pointer", json!(node))]),
        ),
        ShapeError::TooLarge { reason, limit } => unprocessable(
            codes::DATA_TOO_LARGE,
            "the record's data is too large for a document",
            None,
            meta(&[("reason", json!(reason)), ("limit", json!(limit))]),
        ),
    }
}

/// The locale and time zone a render uses (C14), and whether one fell back.
pub(crate) struct Place {
    pub(crate) locale: String,
    pub(crate) zone_name: String,
    pub(crate) zone: jiff::tz::TimeZone,
    pub(crate) fell_back: bool,
}

/// C14's choice for `item`, from `view` (the tenant's defaults), the generator's own values and
/// the root record's attributes in `document`.
pub(crate) fn place(
    item: &Map<String, Value>,
    view: &View,
    generator: (Option<String>, Option<String>),
    document: &Value,
) -> Place {
    let tenant_locale: String = view.get_or("users.locale.default", "en_US".to_owned());
    let tenant_zone_name: String = view.get_or("users.timezone.default", "UTC".to_owned());
    let tenant_zone_name = if shape::time_zone(&tenant_zone_name).is_some() {
        tenant_zone_name
    } else {
        "UTC".to_owned()
    };
    let attribute = |source: &Source| match source {
        Source::Field(path) => document
            .pointer(&format!("/data/attributes/{path}"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    };
    let locale_source = prepare::source(item, "locale");
    let zone_source = prepare::source(item, "timeZone");
    let locale = prepare::choose(
        &locale_source,
        &tenant_locale,
        generator.0.as_deref(),
        attribute(&locale_source).as_deref(),
        prepare::is_locale,
    );
    let zone = prepare::choose(
        &zone_source,
        &tenant_zone_name,
        generator.1.as_deref(),
        attribute(&zone_source).as_deref(),
        |name| shape::time_zone(name).is_some(),
    );
    let tz = shape::time_zone(&zone.value).unwrap_or(jiff::tz::TimeZone::UTC);
    Place {
        locale: locale.value,
        zone_name: zone.value,
        zone: tz,
        fell_back: locale.fell_back || zone.fell_back,
    }
}

/// The theme's light map (C9): the template's `theme`, else the tenant's `ui.theme.active`, else
/// `@kn/ui`'s built-in map.
pub(crate) async fn light(
    registry: &core_model::SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    item: &Map<String, Value>,
    view: &View,
) -> Result<Map<String, Value>, core_metadata::WriteError> {
    let name = item
        .get("theme")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| view.get::<String>("ui.theme.active").ok())
        .filter(|name| !name.is_empty());
    let Some(name) = name else {
        return Ok(prepare::built_in_light());
    };
    let Some(themes) = registry.get(core_metadata::theme::UI_THEMES) else {
        return Ok(prepare::built_in_light());
    };
    let found = core_metadata::store::find_by(tx, themes, "name", &json!(name)).await?;
    Ok(found
        .first()
        .and_then(|row| row.get("tokens"))
        .and_then(prepare::light_of)
        .unwrap_or_else(prepare::built_in_light))
}

/// The fonts of `item`'s `style.font` (C20): only the family it uses.
pub(crate) fn fonts(item: &Map<String, Value>) -> Vec<Font> {
    let family = item
        .get("style")
        .and_then(|s| s.get("font"))
        .and_then(Value::as_str)
        .unwrap_or("noto-sans");
    core_documents::fonts::family(family)
        .map(|font| Font {
            family: font.family.to_owned(),
            data: font.data.to_vec(),
        })
        .collect()
}

/// The assets `item` shows, decoded, in `tx`.
pub(crate) async fn assets(
    registry: &core_model::SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    item: &Map<String, Value>,
) -> Result<Vec<Asset>, core_metadata::WriteError> {
    let Some(collection) = registry.get(core_documents::assets::ASSETS) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for key in templates::asset_keys(item) {
        let found = core_metadata::store::find_by(tx, collection, "key", &json!(key)).await?;
        let Some(row) = found.first() else { continue };
        let media_type = row
            .get("mediaType")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let data = row
            .get("content")
            .and_then(Value::as_str)
            .and_then(|content| base64::engine::general_purpose::STANDARD.decode(content).ok())
            .unwrap_or_default();
        out.push(Asset { key, media_type, data });
    }
    Ok(out)
}

/// Step 8's answer for a render failure.
pub(crate) fn render_error(failure: &RenderFailure, limits: &RenderLimits) -> ApiError {
    let limit_error = |reason: &str| {
        unprocessable(
            codes::RENDER_LIMIT,
            "the document took too much to render",
            None,
            meta(&[("reason", json!(reason))]),
        )
    };
    match failure {
        RenderFailure::Busy => busy(),
        RenderFailure::InputTooLarge => unprocessable(
            codes::TOO_LARGE,
            "the document's data is too large to render",
            None,
            meta(&[("reason", json!("input")), ("limit", json!(limits.input_bytes))]),
        ),
        RenderFailure::OutputTooLarge => unprocessable(
            codes::TOO_LARGE,
            "the rendered document is too large",
            None,
            meta(&[("reason", json!("output")), ("limit", json!(limits.output_bytes))]),
        ),
        RenderFailure::Fuel => limit_error("fuel"),
        RenderFailure::Memory => busy(),
        RenderFailure::Deadline => limit_error("deadline"),
        RenderFailure::Stack => limit_error("stack"),
        RenderFailure::Trap => unprocessable(
            codes::RENDER_FAILED,
            "the document could not be rendered",
            None,
            meta(&[("reason", json!("trap"))]),
        ),
        RenderFailure::Guest(error) => {
            let reason = match error.kind {
                core_wasm::render::ErrorKind::Layout => "layout",
                core_wasm::render::ErrorKind::Font => "font",
                core_wasm::render::ErrorKind::Image => "image",
                core_wasm::render::ErrorKind::Trap => "trap",
                core_wasm::render::ErrorKind::Source => "source",
                core_wasm::render::ErrorKind::Active => "active",
            };
            let mut m = meta(&[("reason", json!(reason))]);
            if let Some(pointer) = &error.pointer {
                m.insert("pointer".to_owned(), json!(pointer));
            }
            unprocessable(codes::RENDER_FAILED, "the document could not be rendered", None, m)
        }
    }
}

/// `503 DOCUMENT_RENDER_BUSY` with `Retry-After: 1` (C21).
pub(crate) fn busy() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        codes::RENDER_BUSY,
        "every renderer is busy; try again",
    )
    .with_retry_after(1)
}

/// `now` in `zone`, as the renderer takes it.
pub(crate) fn now_in(zone: &jiff::tz::TimeZone) -> String {
    shape::local_datetime(&jiff::Timestamp::now().to_string(), zone).unwrap_or_default()
}

/// `POST /{slug}/api/documents`.
pub(crate) async fn generate(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let arrived = Instant::now();
    let records = &state.records;
    let ctx = core_api::records::context(request_id.clone(), &head, records.settings());
    let gate = records.gate();
    let identity = match gate.identify(&head).await {
        Ok(identity) => identity,
        Err(error) => return super::no_store(ctx.error(error)),
    };
    let scope = gate.scope(&identity);
    let (limits, view) = DocumentSettings::of(records.settings(), scope.id()).await;
    let deadline = arrived + limits.deadline;
    let prepared = tokio::time::timeout_at(
        deadline,
        prepare(&state, &head, &identity, &request_id, &bytes, &limits, &view, deadline),
    )
    .await;
    let answer = match prepared {
        Err(_) => Err(timeout()),
        Ok(Err(error)) => Err(error),
        Ok(Ok((Prepared::Replay(row), _, record))) => Ok((StatusCode::OK, *row, true, record)),
        Ok(Ok((Prepared::Rendered(rendered), actor, record))) => {
            if Instant::now() >= deadline {
                Err(timeout())
            } else {
                store_rendered(
                    &state,
                    &identity,
                    &request_id,
                    &head,
                    *rendered,
                    &actor,
                    &limits,
                    deadline,
                )
                .await
                .map(|(row, replayed)| {
                    if replayed {
                        (StatusCode::OK, row, true, record)
                    } else {
                        (StatusCode::CREATED, row, false, record)
                    }
                })
            }
        }
    };
    match answer {
        Err(error) => super::no_store(ctx.error(error)),
        Ok((status, row, replayed, record)) => {
            let mut document = super::read::document(state.prefixes(), &slug, &row, &record);
            if replayed {
                document["meta"] = json!({"replayed": true});
            }
            let mut response = ctx.document(status, &document);
            if status == StatusCode::CREATED
                && let Ok(location) = HeaderValue::from_str(&format!("/{slug}/api/documents/{}", super::wire(row.id)))
            {
                response.headers_mut().insert(header::LOCATION, location);
            }
            super::no_store(response)
        }
    }
}

/// `504 DOCUMENT_GENERATION_TIMEOUT` (C38).
pub(crate) fn timeout() -> ApiError {
    ApiError::new(
        StatusCode::GATEWAY_TIMEOUT,
        codes::GENERATION_TIMEOUT,
        "the document took too long to generate; nothing was stored",
    )
}

/// Steps 1–8: what they made, the generator, and the record's wire id as the body named it (a
/// record has one, kn-dev spec p10/09 R3).
#[allow(clippy::too_many_arguments)]
async fn prepare(
    state: &Documents,
    head: &RequestHead,
    identity: &Identity,
    request_id: &RequestId,
    bytes: &[u8],
    limits: &DocumentSettings,
    view: &View,
    deadline: Instant,
) -> Result<(Prepared, core_metadata::Actor, String), ApiError> {
    let records = &state.records;
    let gate = records.gate();
    // A caller with no subject is refused before the body is parsed, like every record route.
    if gate.subject(identity).is_none() {
        return Err(ApiError::no_credential());
    }
    // Step 1.
    let body = body(bytes, |id| records.stored_id(crate::data_snapshots::DATA_SNAPSHOTS, id))?;
    let scope = gate.scope(identity);
    let mut tx = records
        .db()
        .begin_tenant_read(&scope, gate.binding(identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    // Step 2.
    let caller = gate.caller(identity, &mut tx).await?;
    let (user, via) = access::user_of(&caller)?;
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    if !gate.permission_result(&caller, GENERATE_DOCUMENTS)? {
        return Err(ApiError::forbidden("generate", super::DOCUMENTS));
    }
    // Step 3.
    let (template, model) = template(
        state,
        &caller,
        &mut tx,
        view,
        &body.template,
        Some(&body.collection),
        true,
    )
    .await?;
    let plan = templates::plan::read_plan(&model, &template.item).ok_or_else(unavailable)?;
    // Step 4.
    let reader = Reader {
        gate,
        caller: &caller,
        engine: access::engine_of(records, identity, &caller),
    };
    let record = resolve_record(state, &mut tx, &body.collection, &body.record).await?;
    check_reads(&reader, &mut tx, &plan, record).await?;
    // R25: the snapshot the document names, readable by the generator (R16, R17).
    let pinned = match body.snapshot {
        Some(id) => Some(
            crate::data_snapshots::read::pin(
                &crate::data_snapshots::Snapshots::new(state.records.clone(), state.emitter.clone()),
                identity,
                &scope,
                id,
            )
            .await?,
        ),
        None => None,
    };
    // Step 5.
    if let Some(key) = &body.idempotency_key
        && let Some(row) = store::by_key(&mut tx, user, key)
            .await
            .map_err(|e| ApiError::internal(&e))?
    {
        if row.template != body.template
            || row.collection != body.collection
            || row.record != record
            || row.snapshot.as_ref().map(|(id, _)| *id) != body.snapshot
        {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                codes::IDEMPOTENCY_KEY_REUSED,
                "this idempotency key was used for another document",
            )
            .with_source(kn_jsonapi::Source::Pointer(
                "/data/attributes/idempotencyKey".to_owned(),
            )));
        }
        let decision = access::decide(&reader, &mut tx, std::slice::from_ref(&row)).await?;
        return if decision.first().is_some_and(|d| d.reads()) {
            Ok((Prepared::Replay(Box::new(row)), actor, body.record))
        } else {
            Err(not_found())
        };
    }
    let registry = state.records.engine().pipeline().registry();
    let light = light(registry, &mut Tx::Tenant(&mut tx), &template.item, view)
        .await
        .map_err(ApiError::from)?;
    let generator_place = store::user_locale(&mut tx, user)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    drop(tx);
    let built = build(
        state,
        Snapshot {
            slug: &slug_of(head),
            identity,
            request: request_of(request_id),
            limits,
            view,
            deadline,
            item: &template.item,
            model: &model,
            plan: &plan,
            collection: &body.collection,
            record,
            generator_place,
            light: &light,
        },
        OutputKind::Pdf(PdfOptions {
            viewer_pages: u32::try_from(limits.viewer_max_pages).unwrap_or(20),
            dpi: u32::try_from(limits.viewer_dpi).unwrap_or(96),
        }),
    )
    .await?;
    let rendered = render(
        state,
        Generation {
            scope: records.gate().scope(identity),
            binding: records.gate().binding(identity),
            user,
            actor_via: via,
            via: Via::Api,
            flow_run: None,
            limits,
            deadline,
            template: &template,
            template_key: &body.template,
            plan: &plan,
            model: &model,
            collection: &body.collection,
            record,
            key: body.idempotency_key,
            snapshot: pinned,
        },
        built,
    )
    .await?;
    Ok((Prepared::Rendered(Box::new(rendered)), actor, body.record))
}

/// The tenant's slug: the request path's first segment.
pub(crate) fn slug_of(head: &RequestHead) -> String {
    head.uri
        .path()
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// The request's id as the snapshot read's correlation id.
pub(crate) fn request_of(request_id: &RequestId) -> Uuid {
    request_id.as_str().parse().unwrap_or_else(|_| Uuid::now_v7())
}

/// Who generates what, for [`render`]: the request's generator or a flow run's identity.
pub(crate) struct Generation<'a> {
    pub(crate) scope: kn_db::TenantScope,
    /// The generator's binding (kn-dev spec p9/06 R32): the caller's node, or a run's.
    pub(crate) binding: kn_db::NodeBinding,
    pub(crate) user: Uuid,
    pub(crate) actor_via: Option<Uuid>,
    pub(crate) via: Via,
    pub(crate) flow_run: Option<Uuid>,
    pub(crate) limits: &'a DocumentSettings,
    pub(crate) deadline: Instant,
    pub(crate) template: &'a Template,
    pub(crate) template_key: &'a str,
    pub(crate) plan: &'a ReadPlan,
    pub(crate) model: &'a Model,
    pub(crate) collection: &'a str,
    pub(crate) record: Uuid,
    pub(crate) key: Option<String>,
    /// The pinned snapshot and its digest (kn-dev spec p10/07 R25).
    pub(crate) snapshot: Option<(Uuid, String)>,
}

/// The rates (C35), spent in their own short transaction once admission is in sight; a busy render
/// takes its spend back ([`refund`]).
pub(crate) async fn spend(
    state: &Documents,
    scope: &kn_db::TenantScope,
    binding: kn_db::NodeBinding,
    user: Uuid,
    via: Via,
    limits: &DocumentSettings,
    deadline: Instant,
) -> Result<Uuid, ApiError> {
    let mut tx = state
        .records
        .db()
        .begin_tenant(scope, binding)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.bound_statements(Some(deadline))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let spent = store::spend(
        &mut tx,
        user,
        via,
        Rates {
            per_user: i64::try_from(limits.per_user_per_hour).unwrap_or(i64::MAX),
            per_tenant: i64::try_from(limits.per_tenant_per_hour).unwrap_or(i64::MAX),
            flow_per_tenant: i64::try_from(limits.flow_per_tenant_per_hour).unwrap_or(i64::MAX),
        },
    )
    .await
    .map_err(|e| ApiError::internal(&e))?;
    tx.commit().await.map_err(|e| ApiError::internal(&e))?;
    spent.map_err(|retry_after| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            codes::RATE_LIMITED,
            "too many documents were generated in the last hour",
        )
        .with_retry_after(u32::try_from(retry_after).unwrap_or(u32::MAX))
    })
}

/// The budget (C23) and the row's node, under the tenant's document lock: what [`store::insert`]
/// needs, for a generated document and a signed form's (kn-dev spec p6/17 R26).
pub(crate) async fn admit(
    tx: &mut kn_db::TenantTx<'_>,
    row: &Row,
    limits: &DocumentSettings,
) -> Result<Uuid, ApiError> {
    let internal = |e: sqlx::Error| ApiError::internal(&e);
    store::lock_tenant(tx).await.map_err(internal)?;
    let used = store::usage(tx).await.map_err(internal)?;
    let max = i64::try_from(limits.max_tenant_bytes).unwrap_or(i64::MAX);
    if used.saturating_add(row.stored_bytes) > max {
        return Err(unprocessable(
            codes::STORAGE_FULL,
            "the tenant's document storage is full",
            None,
            meta(&[("limit", json!(limits.max_tenant_bytes))]),
        ));
    }
    // Kn-dev spec p9/06 R32: the document sits at its source record's node, read in reach.
    store::record_node(tx, &row.collection, row.record)
        .await
        .map_err(internal)?
        .ok_or_else(not_found)
}

/// Step 8 past the build: the rates (C35), the render, its page and byte checks, and the row
/// step 9 stores.
pub(crate) async fn render(state: &Documents, generation: Generation<'_>, built: Built) -> Result<Rendered, ApiError> {
    let Generation {
        scope,
        binding,
        user,
        actor_via: via,
        via: generated_via,
        flow_run,
        limits,
        deadline,
        template,
        template_key,
        plan,
        model,
        collection,
        record,
        key,
        snapshot,
    } = generation;
    let Built {
        request,
        shaped,
        place,
        mut render_limits,
        renderer,
    } = built;
    let attempt = spend(state, &scope, binding, user, generated_via, limits, deadline).await?;
    let left = deadline.saturating_duration_since(Instant::now());
    render_limits.deadline = render_limits.deadline.min(left);
    let report = state
        .renderers
        .sandbox()
        .render(
            &renderer,
            RenderCall {
                kind: RenderKind::Generate,
                request,
                limits: render_limits,
                share: RenderShare {
                    tenant: scope.id().as_uuid(),
                    max_concurrent: limits.render_max_concurrent,
                    slot_wait_ms: limits
                        .slot_wait_ms
                        .min(u64::try_from(left.as_millis()).unwrap_or(u64::MAX)),
                },
            },
        )
        .await;
    let output = match report.outcome {
        Ok(output) => output,
        Err(failure) => {
            if matches!(failure, RenderFailure::Busy | RenderFailure::Memory) {
                refund(state, &scope, binding, attempt).await;
            }
            return Err(render_error(&failure, &render_limits));
        }
    };
    let Some(pdf) = output.pdf else {
        return Err(render_error(&RenderFailure::Trap, &render_limits));
    };
    if u64::from(output.page_count) > limits.max_pages {
        return Err(unprocessable(
            codes::TOO_LARGE,
            "the document has too many pages",
            None,
            meta(&[("reason", json!("pages")), ("limit", json!(limits.max_pages))]),
        ));
    }
    if pdf.len() as u64 > limits.max_pdf_bytes {
        return Err(unprocessable(
            codes::TOO_LARGE,
            "the document is too large",
            None,
            meta(&[("reason", json!("bytes")), ("limit", json!(limits.max_pdf_bytes))]),
        ));
    }
    let texts: Vec<String> = output.values.iter().map(|v| v.text.clone()).collect();
    let label = template.item.get("label").and_then(Value::as_str).unwrap_or("Document");
    let name = prepare::document_name(&texts, label);
    let pages: Vec<(i32, i32, i32, Vec<u8>)> = output
        .pages
        .into_iter()
        .map(|p| {
            (
                i32::try_from(p.number).unwrap_or(i32::MAX),
                i32::try_from(p.width).unwrap_or(i32::MAX),
                i32::try_from(p.height).unwrap_or(i32::MAX),
                p.png,
            )
        })
        .collect();
    let mut warnings: Vec<Value> = output
        .warnings
        .iter()
        .map(|w| {
            let code = match w.code {
                core_wasm::render::WarningCode::MissingGlyphs => "missingGlyphs",
                core_wasm::render::WarningCode::CellOverflow => "cellOverflow",
            };
            json!({"code": code, "count": w.count})
        })
        .collect();
    if place.fell_back {
        warnings.push(json!({"code": "localeFallback", "count": 1}));
    }
    let fields: Vec<FieldUsed> = plan
        .used
        .iter()
        .map(|(collection, field)| FieldUsed {
            collection: collection.clone(),
            field: field.clone(),
            field_id: model.get(collection).and_then(|c| c.field(field)).and_then(|f| f.id),
        })
        .collect();
    let records_used: Vec<(String, Uuid)> = shaped
        .records
        .iter()
        .filter_map(|(collection, id)| {
            let stored = Uuid::try_parse(id)
                .ok()
                .or_else(|| kn_wire_id::decode(id).ok().map(|(_, stored)| stored))?;
            Some((collection.clone(), stored))
        })
        .collect();
    let page_bytes: i64 = pages.iter().map(|p| p.3.len() as i64).sum();
    let stored_bytes = pdf.len() as i64 + page_bytes + store::BYTES_PER_RECORD * records_used.len() as i64;
    let row = Row {
        id: Uuid::now_v7(),
        name,
        template: template_key.to_owned(),
        template_version: template.version,
        collection: collection.to_owned(),
        record,
        locale: place.locale,
        time_zone: place.zone_name,
        page_count: i32::try_from(output.page_count).unwrap_or(i32::MAX),
        byte_size: pdf.len() as i64,
        sha256: Some(core_documents::sha256_hex(&pdf)),
        form: None,
        keep_until_micros: None,
        viewer_pages: i32::try_from(pages.len()).unwrap_or(i32::MAX),
        warnings: Value::Array(warnings),
        generated_by: user,
        actor_via: via,
        generated_via: generated_via.as_str().to_owned(),
        flow_run,
        stored_bytes,
        snapshot,
        created_micros: jiff::Timestamp::now().as_microsecond(),
    };
    Ok(Rendered {
        row,
        pdf,
        pages,
        fields,
        records: records_used,
        key,
    })
}

/// What a render reads: the request's parts and the template, plan and model step 3 made.
pub(crate) struct Snapshot<'a> {
    /// The tenant's slug, for the snapshot read's links.
    pub(crate) slug: &'a str,
    pub(crate) identity: &'a Identity,
    /// The read's correlation id: the request's, or the run's root.
    pub(crate) request: Uuid,
    pub(crate) limits: &'a DocumentSettings,
    pub(crate) view: &'a View,
    pub(crate) deadline: Instant,
    pub(crate) item: &'a Map<String, Value>,
    pub(crate) model: &'a Model,
    pub(crate) plan: &'a ReadPlan,
    pub(crate) collection: &'a str,
    pub(crate) record: Uuid,
    pub(crate) generator_place: (Option<String>, Option<String>),
    pub(crate) light: &'a Map<String, Value>,
}

/// A render request ready for the sandbox.
pub(crate) struct Built {
    pub(crate) request: Request,
    pub(crate) shaped: shape::Shaped,
    pub(crate) place: Place,
    pub(crate) render_limits: RenderLimits,
    pub(crate) renderer: std::sync::Arc<core_wasm::Renderer>,
}

/// Step 7 (the snapshot, in its own read-only transaction bounded by the time left) and step 8
/// up to the render: the size check before any asset loads, the assets, a compiled renderer.
pub(crate) async fn build(state: &Documents, snap: Snapshot<'_>, output: OutputKind) -> Result<Built, ApiError> {
    let records = &state.records;
    let identity = snap.identity;
    let limits = snap.limits;
    let deadline = snap.deadline;
    let scope = records.gate().scope(identity);
    // Kn-dev spec p9/06 R32: every read at the generator's binding (a run's, at its node).
    let binding = records.gate().binding(identity);
    // Step 7: the snapshot, in its own read-only transaction bounded by the time left.
    let ready = core_api::records::tool_ready(records, identity).await?;
    let mut tx = records
        .db()
        .begin_tenant_read(&scope, binding)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let bound = deadline.min(Instant::now() + limits.request_timeout);
    tx.bound_statements(Some(bound))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let resolved = records
        .engine()
        .resolve(&mut tx, snap.collection, core_query::Fresh::Registry)
        .await
        .map_err(ApiError::from)?;
    let id = resolved
        .collection
        .prefixes
        .wire(snap.collection, &snap.record.to_string());
    let read = core_api::records::DocumentsRead {
        slug: snap.slug,
        collection: snap.collection,
        id: &id,
        params: read_params(snap.plan),
        request: snap.request,
    };
    let snapshot = core_api::records::documents_read(records, identity, &ready, &mut tx, &read)
        .await
        .map_err(|error| match error.code() {
            "INCLUDE_TOO_LARGE" => unprocessable(
                codes::DATA_TOO_LARGE,
                "the record's data is too large for a document",
                None,
                meta(&[
                    ("reason", json!("resources")),
                    (
                        "limit",
                        error.errors()[0].pointer("/meta/limit").cloned().unwrap_or(Value::Null),
                    ),
                ]),
            ),
            _ if error.status() == StatusCode::NOT_FOUND || error.is_denial() => not_found(),
            _ => error,
        })?;
    drop(tx);
    let place = place(snap.item, snap.view, snap.generator_place, &snapshot);
    let shaped = shape::values(snap.model, snap.plan, &snapshot, &place.zone, limits.shape_limits())
        .map_err(|e| shape_error(&e))?;
    // Step 8: the request's size before any asset's bytes are loaded.
    let render_settings = core_documents::settings::render(snap.view);
    let render_limits = RenderLimits::effective(&render_settings);
    let display = snap
        .model
        .get(&snap.plan.root)
        .and_then(|root| root.spec.display_field.clone())
        .filter(|_| snap.item.get("fileName").is_none_or(Value::is_null));
    let rendered_template = prepare::render_template(snap.item, snap.light, display.as_deref());
    let template_text = rendered_template.to_string();
    let values_text = shaped.values.to_string();
    let fonts = fonts(snap.item);
    let mut size = template_text.len() + values_text.len() + fonts.iter().map(|f| f.data.len()).sum::<usize>();
    {
        let registry = records.engine().pipeline().registry();
        let mut tx = records
            .db()
            .begin_tenant_read(&scope, binding)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let sizes =
            core_documents::assets::sizes(registry, &mut Tx::Tenant(&mut tx), &templates::asset_keys(snap.item))
                .await
                .map_err(ApiError::from)?;
        size += sizes
            .values()
            .flatten()
            .map(|s| usize::try_from(*s).unwrap_or(usize::MAX))
            .sum::<usize>();
    }
    if size > render_limits.input_bytes {
        return Err(render_error(&RenderFailure::InputTooLarge, &render_limits));
    }
    let assets = {
        let mut tx = records
            .db()
            .begin_tenant_read(&scope, binding)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let registry = records.engine().pipeline().registry();
        assets(registry, &mut Tx::Tenant(&mut tx), snap.item)
            .await
            .map_err(ApiError::from)?
    };
    let Some(renderer) = state.renderers.ready() else {
        return Err(busy());
    };
    let request = Request {
        template: template_text,
        values: values_text,
        fonts,
        assets,
        locale: place.locale.clone(),
        time_zone: place.zone_name.clone(),
        now: now_in(&place.zone),
        output,
    };
    Ok(Built {
        request,
        shaped,
        place,
        render_limits,
        renderer,
    })
}

/// Gives back the rate a busy render spent.
pub(crate) async fn refund(state: &Documents, scope: &kn_db::TenantScope, binding: kn_db::NodeBinding, attempt: Uuid) {
    if let Ok(mut tx) = state.records.db().begin_tenant(scope, binding).await {
        let refunded = store::refund(&mut tx, attempt).await;
        if refunded.is_ok() {
            let _ = tx.commit().await;
        }
    }
}

/// The audit details of `document.generated` (C36): ids and counts only.
pub(crate) fn generated_details(row: &Row) -> Value {
    json!({
        "template": row.template,
        "templateVersion": row.template_version,
        "collection": row.collection,
        "record": row.record.to_string(),
        "pageCount": row.page_count,
        "byteSize": row.byte_size,
        "via": row.generated_via,
    })
}

/// Step 9, in one `TenantTx` bounded by the time left, under the tenant's document lock: the
/// budget, the rows, the usage and `document.generated`. A concurrent repeat of the key that won
/// answers the winner's document (C16).
#[allow(clippy::too_many_arguments)]
async fn store_rendered(
    state: &Documents,
    identity: &Identity,
    request_id: &RequestId,
    head: &RequestHead,
    rendered: Rendered,
    actor: &core_metadata::Actor,
    limits: &DocumentSettings,
    deadline: Instant,
) -> Result<(Row, bool), ApiError> {
    let records = &state.records;
    let gate = records.gate();
    let scope = gate.scope(identity);
    let internal = |e: sqlx::Error| ApiError::internal(&e);
    let mut tx = records
        .db()
        .begin_tenant(&scope, gate.binding(identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.bound_statements(Some(deadline))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let stored = store_in(&mut tx, &rendered, limits).await?;
    if !stored {
        let key = rendered.key.as_deref().unwrap_or_default();
        let winner = store::by_key(&mut tx, rendered.row.generated_by, key)
            .await
            .map_err(internal)?
            .ok_or_else(not_found)?;
        drop(tx);
        return Ok((winner, true));
    }
    let pending = super::read::audit(
        state,
        &mut tx,
        identity,
        actor,
        request_id,
        head,
        events::GENERATED,
        &rendered.row,
        &generated_details(&rendered.row),
    )
    .await?;
    state
        .emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok((rendered.row, false))
}

/// Step 9's rows in `tx`, under the tenant's document lock: the budget check, the rows and the
/// usage. `false`: a concurrent repeat of the key won (C16), and nothing was written.
pub(crate) async fn store_in(
    tx: &mut kn_db::TenantTx<'_>,
    rendered: &Rendered,
    limits: &DocumentSettings,
) -> Result<bool, ApiError> {
    let internal = |e: sqlx::Error| ApiError::internal(&e);
    let org_node = admit(tx, &rendered.row, limits).await?;
    let inserted = store::insert(
        tx,
        &store::NewDocument {
            row: &rendered.row,
            org_node,
            idempotency_key: rendered.key.as_deref(),
            pdf: store::Bytes::Plain(&rendered.pdf),
            pages: &rendered.pages,
            fields: &rendered.fields,
            records: &rendered.records,
        },
    )
    .await
    .map_err(internal)?;
    if inserted {
        store::add_usage(tx, rendered.row.stored_bytes)
            .await
            .map_err(internal)?;
    }
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(bytes: &[u8]) -> Result<Body, ApiError> {
        super::body(bytes, |_| None)
    }

    fn bytes(attributes: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": "documents", "attributes": attributes}})).unwrap()
    }

    #[test]
    fn the_body_is_checked_at_its_pointers() {
        let bare = Uuid::now_v7();
        let id = kn_wire_id::encode(kn_wire_id::Prefix::parse("inv").unwrap(), bare);
        let ok = body(&bytes(
            json!({"template": "invoice", "collection": "invoices", "record": id.to_string(), "idempotencyKey": "a:1"}),
        ))
        .unwrap();
        assert_eq!(ok.record, id.to_string());
        assert_eq!(ok.idempotency_key.as_deref(), Some("a:1"));
        let code = |attributes: Value| body(&bytes(attributes)).err().map(|e| e.errors()[0]["code"].clone());
        assert_eq!(
            code(json!({"collection": "c", "record": id.to_string()})),
            Some(json!("required"))
        );
        assert_eq!(
            code(json!({"template": "t", "collection": "c", "record": "x"})),
            Some(json!("INVALID_ID"))
        );
        // Kn-dev spec p10/09 R26: a bare UUID is no record id.
        let refused = body(&bytes(
            json!({"template": "t", "collection": "c", "record": bare.to_string()}),
        ))
        .unwrap_err();
        assert_eq!(refused.errors()[0]["code"], "INVALID_ID");
        assert_eq!(refused.errors()[0]["meta"]["reason"], "bareUuid");
        assert_eq!(refused.errors()[0]["source"]["pointer"], "/data/attributes/record");
        assert_eq!(
            code(json!({"template": "t", "collection": "c", "record": id.to_string(), "idempotencyKey": "a b"})),
            Some(json!("pattern"))
        );
    }

    #[test]
    fn read_params_name_every_fieldset() {
        let mut plan = ReadPlan {
            root: "invoices".into(),
            ..ReadPlan::default()
        };
        plan.include.insert("lines".into());
        plan.fieldsets
            .entry("invoices".into())
            .or_default()
            .insert("number".into());
        plan.fieldsets.entry("invoice-lines".into()).or_default();
        assert_eq!(
            read_params(&plan),
            vec![
                ("include".to_owned(), "lines".to_owned()),
                ("fields[invoice-lines]".to_owned(), "id".to_owned()),
                ("fields[invoices]".to_owned(), "number".to_owned()),
            ]
        );
    }
}
