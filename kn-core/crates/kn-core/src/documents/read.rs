//! The documents' reads and their delete (kn-dev spec p6/12 C24–C28): the record's list, one
//! document, its PDF, one viewer page, `DELETE` and the refused `PATCH`. Every route runs C24's
//! decision ([`super::access`]) as the reader before it uses anything about the document; a
//! document that fails it is `404`.

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use base64::Engine as _;
use core_api::error::ApiError;
use core_api::{Gate, Operation};
use core_authz::records::{Identity, RecordCaller};
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_service::RequestId;
use serde_json::{Value, json};

use super::access::{self, Reader};
use super::store::{self, Row};
use super::{DELETE_DOCUMENTS, DOCUMENT_PAGES, DOCUMENTS, DocumentSettings, Documents, codes, events, not_found};
use crate::form_documents::seal::{self, Sealer};

/// The most documents of one list page (→ Routes).
const MAX_PAGE: usize = 100;

/// The day `row` may go, in its own time zone (kn-dev spec p6/17 R33).
pub(crate) fn keep_until(row: &Row) -> Option<String> {
    day(row.keep_until_micros?, &row.time_zone)
}

/// The date of `micros` in `zone`.
pub(crate) fn day(micros: i64, zone: &str) -> Option<String> {
    let at = jiff::Timestamp::from_microsecond(micros).ok()?;
    let zone = core_documents::shape::time_zone(zone).unwrap_or(jiff::tz::TimeZone::UTC);
    Some(at.to_zoned(zone).date().to_string())
}

/// `row` as a `documents` resource, every id a wire id (kn-dev spec p10/09 R14, R15): `prefixes`
/// is the registry's table, `record` the record's ([`super::record_wire`]).
pub(crate) fn resource(prefixes: &core_model::Prefixes, slug: &str, row: &Row, record: &str) -> Value {
    let id = super::wire(row.id);
    let created = jiff::Timestamp::from_microsecond(row.created_micros)
        .map(|t| t.to_string())
        .unwrap_or_default();
    let mut attributes = json!({
        "name": row.name,
        "template": row.template,
        "templateVersion": row.template_version,
        "collection": row.collection,
        "record": record,
        "locale": row.locale,
        "timeZone": row.time_zone,
        "pageCount": row.page_count,
        "byteSize": row.byte_size,
        "kind": if row.form.is_some() { "form" } else { "generated" },
        "keepUntil": keep_until(row),
        "viewerPages": row.viewer_pages,
        "warnings": row.warnings,
        "generatedBy": super::generated_by(prefixes, row.generated_by, row.actor_via),
        "generatedVia": row.generated_via,
        "createdAt": created,
    });
    if let Some(sha256) = &row.sha256 {
        attributes["sha256"] = json!(sha256);
    }
    if let Some(run) = row.flow_run {
        attributes["flowRun"] = json!(prefixes.wire("flow-runs", &run.to_string()));
    }
    let mut relationships = serde_json::Map::new();
    if let Some((snapshot, digest)) = &row.snapshot {
        attributes["snapshotDigest"] = json!(digest);
        relationships.insert(
            "snapshot".to_owned(),
            json!({"data": {
                "type": crate::data_snapshots::DATA_SNAPSHOTS,
                "id": prefixes.wire(crate::data_snapshots::DATA_SNAPSHOTS, &snapshot.to_string()),
            }}),
        );
    }
    if let Some(form) = row.form {
        let id = core_model::prefixes::register_wire(crate::form_documents::FORM_DOCUMENTS, form);
        relationships.insert(
            "formDocument".to_owned(),
            json!({"data": {"type": crate::form_documents::FORM_DOCUMENTS, "id": id}}),
        );
    }
    json!({
        "type": DOCUMENTS,
        "id": id,
        "attributes": attributes,
        "relationships": relationships,
        "links": {"self": format!("/{slug}/api/documents/{id}")},
    })
}

/// A single-document JSON:API document.
pub(crate) fn document(prefixes: &core_model::Prefixes, slug: &str, row: &Row, record: &str) -> Value {
    let data = resource(prefixes, slug, row, record);
    json!({"links": {"self": data["links"]["self"].clone()}, "data": data})
}

/// Enqueues audit event `name` on document `row` (C36): ids and counts only.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn audit(
    state: &Documents,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    actor: &core_metadata::Actor,
    request_id: &RequestId,
    head: &RequestHead,
    name: &str,
    row: &Row,
    details: &Value,
) -> Result<kn_outbox::PendingReceipt, ApiError> {
    let queue = state
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"documents need the audit queue"))?;
    let agent = head.headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok());
    let ip = state.records.gate().client_ip(identity);
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    let event = core_metadata::audit::builder(name, actor, Some(request_id.as_str()), client.as_ref())
        .target(Some(kn_audit::Target::new("document", row.id.to_string(), None)))
        .details(details)
        .build()
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

/// `{template, collection, record}`: the details of `downloaded` and `viewed`.
fn read_details(row: &Row) -> Value {
    json!({"template": row.template, "collection": row.collection, "record": row.record.to_string()})
}

/// One request's reader: identity, transaction, caller.
pub(crate) struct Opened<'db> {
    pub(crate) identity: Identity,
    pub(crate) caller: RecordCaller,
    pub(crate) tx: TenantTx<'db>,
}

pub(crate) async fn open<'db>(state: &'db Documents, head: &RequestHead, write: bool) -> Result<Opened<'db>, ApiError> {
    let gate = state.records.gate();
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let db = state.records.db();
    // Kn-dev spec p9/06 R61: the caller's binding, so a read's audit names its node and
    // assignment (R56), and reads and writes stay in the caller's reach (R32).
    let binding = gate.binding(&identity);
    let mut tx = if write {
        db.begin_tenant(&scope, binding).await
    } else {
        db.begin_tenant_read(&scope, binding).await
    }
    .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    access::user_of(&caller)?;
    Ok(Opened { identity, caller, tx })
}

/// The document `id` as the reader reads it: `404` for one that does not exist or fails C24.
async fn readable(state: &Documents, opened: &mut Opened<'_>, id: &str) -> Result<(Row, access::Decision), ApiError> {
    // Kn-dev spec p10/09 R21, R26: anything but a document's wire id is an unknown document.
    let id = state.records.stored_id(DOCUMENTS, id).ok_or_else(not_found)?;
    let row = store::by_id(&mut opened.tx, id)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(not_found)?;
    let reader = Reader {
        gate: state.records.gate(),
        caller: &opened.caller,
        engine: access::engine_of(&state.records, &opened.identity, &opened.caller),
    };
    let decision = access::decide(&reader, &mut opened.tx, std::slice::from_ref(&row))
        .await?
        .into_iter()
        .next()
        .unwrap_or_default();
    Ok((row, decision))
}

/// `GET /{slug}/api/documents/{id}`.
pub(crate) async fn get(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let (row, decision) = readable(&state, &mut opened, &id).await?;
        if !decision.reads() {
            return Err(not_found());
        }
        let record = super::record_wire(&state.records, &mut opened.tx, &row.collection, row.record).await?;
        Ok(document(state.prefixes(), &slug, &row, &record))
    }
    .await;
    super::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// The list's parameters.
struct ListQuery {
    collection: String,
    record: String,
    size: usize,
    after: Option<String>,
}

fn list_query(raw: Option<&str>) -> Result<ListQuery, ApiError> {
    let mut collection = None;
    let mut record = None;
    let mut size = 20;
    let mut after = None;
    for (key, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        match key.as_ref() {
            "filter[collection]" => collection = Some(value.into_owned()),
            "filter[record]" => record = Some(value.into_owned()),
            "page[size]" => {
                size = value
                    .parse::<usize>()
                    .ok()
                    .filter(|s| (1..=MAX_PAGE).contains(s))
                    .ok_or_else(|| ApiError::required_parameter("page[size]", "page[size] is 1 to 100"))?;
            }
            "page[after]" => after = Some(value.into_owned()),
            _ => {}
        }
    }
    let collection = collection
        .ok_or_else(|| ApiError::required_parameter("filter[collection]", "filter[collection] is required"))?;
    let record = record.ok_or_else(|| ApiError::required_parameter("filter[record]", "filter[record] is required"))?;
    Ok(ListQuery {
        collection,
        record,
        size,
        after,
    })
}

/// `GET /{slug}/api/documents?filter[collection]=…&filter[record]=…`: the record's readable
/// documents, newest first. Each candidate page passes C24 before it is counted, so a page is
/// never short of readable documents.
pub(crate) async fn list(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        // The caller first (spec p2/25 R20): a request without one never reaches its query.
        let mut opened = open(&state, &head, false).await?;
        let query = list_query(raw.as_deref())?;
        let reader = Reader {
            gate: state.records.gate(),
            caller: &opened.caller,
            engine: access::engine_of(&state.records, &opened.identity, &opened.caller),
        };
        // C24 (1) once for the record: unknown or unreadable is `404`.
        let mut scopes = super::generate::ReadScopes::new(&reader);
        let Some((collection, scope)) = scopes.get(&mut opened.tx, &query.collection).await?.cloned() else {
            return Err(not_found());
        };
        let record = collection
            .prefixes
            .stored(&query.collection, &query.record)
            .map_err(|problem| super::generate::invalid_record_filter(&problem))?;
        if !reader
            .engine
            .readable(&mut opened.tx, &collection, &scope, record)
            .await
            .map_err(ApiError::from)?
        {
            return Err(not_found());
        }
        let internal = |e: sqlx::Error| ApiError::internal(&e);
        let mut cursor = match &query.after {
            Some(after) => {
                let id = state.records.stored_id(DOCUMENTS, after).ok_or_else(not_found)?;
                Some(
                    store::by_id(&mut opened.tx, id)
                        .await
                        .map_err(internal)?
                        .map(|row| (row.created_micros, row.id))
                        .ok_or_else(not_found)?,
                )
            }
            None => None,
        };
        let mut page: Vec<Row> = Vec::new();
        let mut more = false;
        loop {
            let batch = store::of_record(
                &mut opened.tx,
                &query.collection,
                record,
                cursor,
                i64::try_from(query.size + 1).unwrap_or(101),
            )
            .await
            .map_err(internal)?;
            let fetched = batch.len();
            let Some(last) = batch.last() else { break };
            cursor = Some((last.created_micros, last.id));
            let decisions = access::decide(&reader, &mut opened.tx, &batch).await?;
            for (row, decision) in batch.into_iter().zip(decisions) {
                if !decision.reads() {
                    continue;
                }
                if page.len() == query.size {
                    more = true;
                    break;
                }
                page.push(row);
            }
            if more || fetched <= query.size {
                break;
            }
        }
        let base = format!(
            "/{slug}/api/documents?filter%5Bcollection%5D={}&filter%5Brecord%5D={}&page%5Bsize%5D={}",
            url::form_urlencoded::byte_serialize(query.collection.as_bytes()).collect::<String>(),
            query.record,
            query.size
        );
        let mut links =
            json!({"self": raw.as_deref().map_or_else(|| base.clone(), |q| format!("/{slug}/api/documents?{q}"))});
        if more && let Some(last) = page.last() {
            links["next"] = json!(format!("{base}&page%5Bafter%5D={}", super::wire(last.id)));
        }
        // The filter's record is the page's, and a record has one wire id (p10/09 R3).
        let data: Vec<Value> = page
            .iter()
            .map(|row| resource(state.prefixes(), &slug, row, &query.record))
            .collect();
        Ok(json!({"links": links, "data": data}))
    }
    .await;
    super::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// Whether `accept` admits `application/pdf` (C26); no header admits it.
pub(crate) fn accepts_pdf(accept: Option<&str>) -> bool {
    let Some(accept) = accept else { return true };
    accept.split(',').any(|range| {
        let media = range.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        let q_zero = range
            .split(';')
            .skip(1)
            .any(|p| p.trim().replace(' ', "").eq_ignore_ascii_case("q=0"));
        !q_zero && matches!(media.as_str(), "application/pdf" | "application/*" | "*/*")
    })
}

/// The `Content-Disposition` of `name` (spec p6/04 → Download): an ASCII fallback and the
/// RFC 5987 form.
pub(crate) fn disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

/// `406` to an `Accept` without `application/pdf` (C26).
pub(crate) fn not_acceptable() -> ApiError {
    ApiError::new(
        StatusCode::NOT_ACCEPTABLE,
        "NOT_ACCEPTABLE",
        "the file is application/pdf",
    )
}

/// `pdf` as the attachment `name`, never stored or sniffed (C26).
pub(crate) fn pdf_answer(name: &str, pdf: Vec<u8>) -> Response {
    let length = pdf.len();
    let mut response = (StatusCode::OK, pdf).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if let Ok(value) = HeaderValue::from_str(&disposition(name)) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    super::no_store(response)
}

/// `GET /{slug}/api/documents/{id}/file` (C26): the PDF, `document.downloaded` first.
pub(crate) async fn file(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let accept = head.headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    if !accepts_pdf(accept) {
        return super::no_store(ctx.error(not_acceptable()));
    }
    let answer = async {
        let head_only = head.method == Method::HEAD;
        let mut opened = open(&state, &head, !head_only).await?;
        let (row, decision) = readable(&state, &mut opened, &id).await?;
        if !decision.reads() {
            return Err(not_found());
        }
        let pdf = if row.form.is_some() {
            // Kn-dev spec p6/17 R31: the key is fetched with no transaction open, so the download
            // is decided again in the one that audits it.
            let (content, sealed) = store::sealed(&mut opened.tx, row.id)
                .await
                .map_err(|e| ApiError::internal(&e))?
                .ok_or_else(not_found)?;
            let sealer = Sealer::new(&state, opened.tx.tenant())?;
            drop(opened);
            let plain = sealer.open(seal::DOCUMENT, content, &sealed).await?;
            opened = open(&state, &head, !head_only).await?;
            let (_, decision) = readable(&state, &mut opened, &id).await?;
            if !decision.reads() {
                return Err(not_found());
            }
            plain.expose().to_vec()
        } else {
            store::content(&mut opened.tx, row.id)
                .await
                .map_err(|e| ApiError::internal(&e))?
                .ok_or_else(not_found)?
        };
        if !head_only {
            let actor = state
                .records
                .gate()
                .actor(&opened.caller)
                .ok_or_else(ApiError::unauthorized)?;
            let pending = audit(
                &state,
                &mut opened.tx,
                &opened.identity,
                &actor,
                &request_id,
                &head,
                events::DOWNLOADED,
                &row,
                &read_details(&row),
            )
            .await?;
            state
                .emitter
                .outbox()
                .commit(opened.tx, vec![pending])
                .await
                .map_err(|e| ApiError::internal(&e))?;
        }
        Ok((row, pdf))
    }
    .await;
    match answer {
        Err(error) => super::no_store(ctx.error(error)),
        Ok((row, pdf)) => pdf_answer(&row.name, pdf),
    }
}

/// `GET /{slug}/api/documents/{id}/pages/{n}` (C27): one viewer page, `document.viewed` once per
/// reader and window.
pub(crate) async fn page(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id, n)): Path<(String, String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let head_only = head.method == Method::HEAD;
        let mut opened = open(&state, &head, !head_only).await?;
        let (row, decision) = readable(&state, &mut opened, &id).await?;
        if !decision.reads() {
            return Err(not_found());
        }
        let number: i32 = n
            .parse()
            .ok()
            .filter(|n| (1..=row.viewer_pages).contains(n))
            .ok_or_else(not_found)?;
        let (width, height, png) = store::page(&mut opened.tx, row.id, number)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(not_found)?;
        if !head_only {
            let (user, _) = access::user_of(&opened.caller)?;
            let (limits, _) = DocumentSettings::of(state.records.settings(), opened.tx.tenant()).await;
            let due = store::viewed(&mut opened.tx, row.id, user, limits.view_window)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let mut pending = Vec::new();
            if due {
                let actor = state
                    .records
                    .gate()
                    .actor(&opened.caller)
                    .ok_or_else(ApiError::unauthorized)?;
                pending.push(
                    audit(
                        &state,
                        &mut opened.tx,
                        &opened.identity,
                        &actor,
                        &request_id,
                        &head,
                        events::VIEWED,
                        &row,
                        &read_details(&row),
                    )
                    .await?,
                );
            }
            state
                .emitter
                .outbox()
                .commit(opened.tx, pending)
                .await
                .map_err(|e| ApiError::internal(&e))?;
        }
        let image = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        );
        let id = super::wire(row.id);
        let self_link = format!("/{slug}/api/documents/{id}/pages/{number}");
        Ok(json!({
            "links": {"self": self_link},
            "data": {
                "type": DOCUMENT_PAGES,
                "id": format!("{id}:{number}"),
                "attributes": {"number": number, "width": width, "height": height, "image": image},
                "links": {"self": self_link},
            },
        }))
    }
    .await;
    super::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `DELETE /{slug}/api/documents/{id}` (C28): `DELETE_DOCUMENTS`, update of the record, and
/// C24's read; a document that fails C24 only because something it used no longer exists may
/// be deleted too.
pub(crate) async fn delete(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, true).await?;
        let (row, decision) = readable(&state, &mut opened, &id).await?;
        if !decision.record || decision.denied {
            return Err(not_found());
        }
        let gate = state.records.gate();
        if !gate.permission_result(&opened.caller, DELETE_DOCUMENTS)? {
            return Err(ApiError::forbidden("delete", DOCUMENTS));
        }
        let engine = access::engine_of(&state.records, &opened.identity, &opened.caller);
        let collection = engine
            .resolve(&mut opened.tx, &row.collection, core_query::Fresh::Registry)
            .await
            .map_err(ApiError::from)?
            .collection;
        gate.access(&opened.caller, &mut opened.tx, &collection, Operation::Update)
            .await
            .map_err(|e| {
                if e.is_denial() {
                    ApiError::forbidden("delete", DOCUMENTS)
                } else {
                    e
                }
            })?;
        // Kn-dev spec p6/17 R33, R34: a kept or held signed form stays; its form goes with it.
        if row
            .keep_until_micros
            .is_some_and(|until| until > jiff::Timestamp::now().as_microsecond())
        {
            return Err(super::cascade::document_kept(keep_until(&row)).into());
        }
        let mut forms = Vec::new();
        if row.form.is_some() {
            let mut inner = core_metadata::store::Tx::Tenant(&mut opened.tx);
            let settings = state.records.settings();
            if let Some(record) = core_metadata::store::find(&mut inner, &collection, row.record, false).await?
                && let Some(hold) = core_metadata::erasure::matching(&mut inner, &collection, &record, settings).await?
            {
                return Err(core_metadata::WriteError::record_on_hold(&hold.name).into());
            }
            forms = crate::form_documents::store::of_documents(&mut opened.tx, &[row.id])
                .await
                .map_err(|e| ApiError::internal(&e))?;
        }
        let freed = store::delete(&mut opened.tx, row.id)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(not_found)?;
        store::add_usage(&mut opened.tx, -freed)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let actor = gate.actor(&opened.caller).ok_or_else(ApiError::unauthorized)?;
        let mut details = read_details(&row);
        details["reason"] = json!("caller");
        let pending = audit(
            &state,
            &mut opened.tx,
            &opened.identity,
            &actor,
            &request_id,
            &head,
            events::DELETED,
            &row,
            &details,
        )
        .await?;
        let mut pending = vec![pending];
        if let Some(queue) = state.emitter.audit().filter(|_| !forms.is_empty()) {
            let correlation = crate::documents::generate::request_of(&request_id).to_string();
            pending.extend(
                crate::form_documents::cascade::audit(
                    queue,
                    &mut opened.tx,
                    "document-deleted",
                    Some(&correlation),
                    forms,
                )
                .await
                .map_err(|e| ApiError::internal(&e))?,
            );
        }
        state
            .emitter
            .outbox()
            .commit(opened.tx, pending)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        Ok(())
    }
    .await;
    super::no_store(match answer {
        Ok(()) => ctx.no_content(),
        Err(error) => ctx.error(error),
    })
}

/// `PATCH /{slug}/api/documents/{id}`: a document never changes (`403 DOCUMENT_IMMUTABLE`, after
/// the access check).
pub(crate) async fn patch(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let (_, decision) = readable(&state, &mut opened, &id).await?;
        if !decision.reads() {
            return Err(not_found());
        }
        Err::<(), _>(ApiError::new(
            StatusCode::FORBIDDEN,
            codes::IMMUTABLE,
            "a document cannot change; generate a new one",
        ))
    }
    .await;
    super::no_store(match answer {
        Ok(()) => ctx.no_content(),
        Err(error) => ctx.error(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_needs_an_accept_that_admits_a_pdf() {
        assert!(accepts_pdf(None));
        assert!(accepts_pdf(Some("application/pdf")));
        assert!(accepts_pdf(Some("text/html, */*;q=0.8")));
        assert!(!accepts_pdf(Some("application/vnd.api+json")));
        assert!(!accepts_pdf(Some("application/pdf;q=0")));
    }

    #[test]
    fn the_disposition_is_an_attachment_with_both_names() {
        assert_eq!(
            disposition("Factuur é.pdf"),
            "attachment; filename=\"Factuur _.pdf\"; filename*=UTF-8''Factuur%20%C3%A9.pdf"
        );
    }

    #[test]
    fn the_list_needs_both_filters() {
        let record = uuid::Uuid::now_v7();
        assert!(list_query(Some(&format!("filter[record]={record}"))).is_err());
        assert!(list_query(Some("filter[collection]=invoices")).is_err());
        let ok = list_query(Some(&format!(
            "filter[collection]=invoices&filter[record]={record}&page[size]=5"
        )))
        .unwrap();
        assert_eq!(
            (ok.collection.as_str(), ok.record.as_str(), ok.size),
            ("invoices", record.to_string().as_str(), 5)
        );
        assert!(
            list_query(Some(&format!(
                "filter[collection]=i&filter[record]={record}&page[size]=101"
            )))
            .is_err()
        );
    }
}
