//! What a caller sees of a form (kn-dev spec p6/17 R11, R13, R25, R28, R34): one form with its
//! values, the lists, the blank PDF, and the delete of an unsigned form.

use std::collections::BTreeMap;

use axum::extract::{Path, RawQuery, State};
use axum::http::{Method, StatusCode, header};
use axum::response::Response;
use core_api::error::ApiError;
use core_documents::forms::content::Frozen;
use core_documents::forms::values::{Filled, Source, filled, served};
use core_documents::forms::{Form, FormField};
use core_settings::api::RequestHead;
use kn_service::RequestId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::seal::{self, Sealer};
use super::store::{self, FormRow, Revision, Status};
use super::{FORM_DEFINITIONS, FORM_DOCUMENTS, Forms, Request, Who, db, events, instant, not_found, resolve};
use crate::documents::access;

/// What a signature seals (R24, R31): the signed content, and who signed it how. Never served
/// whole.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Evidence {
    pub(crate) frozen: Frozen,
    /// The typed name.
    pub(crate) name: String,
    /// The drawn signature's PNG, in base64.
    pub(crate) image: Option<String>,
    /// The signed PDF's SHA-256 (R31).
    pub(crate) pdf_sha256: String,
    pub(crate) review: Uuid,
    pub(crate) signed_at: String,
    /// The credential's kind, its app, and the client's address and agent.
    pub(crate) credential: String,
    pub(crate) app: Option<String>,
    pub(crate) client_ip: Option<String>,
    pub(crate) user_agent: Option<String>,
}

/// A form as one caller sees it.
pub(crate) struct Shown {
    pub(crate) resource: Value,
    definition: Option<Value>,
    unavailable: Vec<String>,
}

impl Shown {
    /// The JSON:API document.
    pub(crate) fn document(self, _slug: &str) -> Value {
        let mut document = json!({"links": {"self": self.resource["links"]["self"].clone()}, "data": self.resource});
        if let Some(definition) = self.definition {
            document["included"] = json!([definition]);
        }
        if !self.unavailable.is_empty() {
            document["meta"] = json!({"unavailableFields": self.unavailable});
        }
        document
    }
}

/// The id every route serves for `row`'s record (kn-dev spec p10/09 R2). A collection that is gone
/// has no prefix, so its record keeps the stored id.
async fn record_id(state: &Forms, tx: &mut kn_db::TenantTx<'_>, row: &FormRow) -> Result<String, ApiError> {
    let engine = state.documents.records.engine();
    let stored = row.record.to_string();
    match engine.resolve(tx, &row.collection, core_query::Fresh::Registry).await {
        Ok(resolved) => Ok(resolved.collection.prefixes.wire(&row.collection, &stored)),
        Err(core_query::EngineError::CollectionNotFound(_)) => Ok(stored),
        Err(error) => Err(error.into()),
    }
}

/// `row` as a `form-documents` resource, without `values`; `record` is its [`record_id`].
fn resource(state: &Forms, slug: &str, row: &FormRow, record: &str) -> Value {
    let id = super::wire(FORM_DOCUMENTS, row.id);
    json!({
        "type": FORM_DOCUMENTS,
        "id": id,
        "attributes": {
            "status": row.status.as_str(),
            "template": row.template,
            "templateVersion": row.template_version,
            "label": row.label,
            "collection": row.collection,
            "record": record,
            "createdAt": instant(row.created_micros),
            "updatedAt": instant(row.updated_micros),
            "signedAt": row.signed_micros.map(instant),
        },
        "relationships": {
            "signer": {"data": {"type": "users", "id": state.documents.records.wire_id("users", row.signer)}},
            "form": {"data": {"type": FORM_DEFINITIONS, "id": id}},
            "document": {"data": row.document.map(|d| json!({"type": "documents", "id": d.to_string()}))},
        },
        "links": {"self": format!("/{slug}/api/form-documents/{id}")},
    })
}

/// The members of a field an app needs; never `prefill`, `pdfField` or `protected`.
const FIELD_MEMBERS: [&str; 19] = [
    "name",
    "label",
    "help",
    "type",
    "place",
    "options",
    "mode",
    "required",
    "sensitive",
    "hintLength",
    "maxLength",
    "pattern",
    "min",
    "max",
    "decimals",
    "format",
    "align",
    "lines",
    "currency",
];

/// What an app needs to draw the form (`form-definitions`): no record path, `runAs`, `writes` or
/// permission.
fn definition(row: &FormRow, revision: &Revision, place: Option<(&str, &str)>) -> Value {
    let item = &revision.definition;
    let fields: Vec<Value> = item
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .map(|field| {
            field
                .iter()
                .filter(|(name, value)| FIELD_MEMBERS.contains(&name.as_str()) && !value.is_null())
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Map<_, _>>()
                .into()
        })
        .collect();
    let pages: Vec<Value> = revision
        .pages
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, size)| json!({"number": index + 1, "width": size[0], "height": size[1]}))
        .collect();
    let mut attributes = json!({
        "label": item.get("label"),
        "description": item.get("description"),
        "fields": fields,
        "rules": item.get("rules").filter(|r| r.is_array()).cloned().unwrap_or_else(|| json!([])),
        "signature": item.get("signature"),
        "pages": pages,
    });
    if let Some((locale, zone)) = place {
        attributes["locale"] = json!(locale);
        attributes["timeZone"] = json!(zone);
    }
    json!({"type": FORM_DEFINITIONS, "id": super::wire(FORM_DOCUMENTS, row.id), "attributes": attributes})
}

fn shown_values(form: &Form, values: &BTreeMap<String, Filled>, unavailable: &[String]) -> Value {
    let none = Filled::none();
    let one = |field: &FormField| {
        let value = values.get(&field.name).unwrap_or(&none);
        // R11: a value the signer cannot read is left out, unless they answered it.
        (!unavailable.contains(&field.name) || value.source == Source::Answer)
            .then(|| (field.name.clone(), served(field, value)))
    };
    Value::Object(form.fields.iter().filter_map(one).collect())
}

/// The sealed answers of `row`, opened with no transaction open.
pub(crate) async fn open_answers(
    request: &Request<'_>,
    row: &FormRow,
    sealed: &[u8],
) -> Result<Map<String, Value>, ApiError> {
    let sealer = Sealer::new(&request.state.documents, request.scope.id())?;
    let plain = sealer.open(seal::ANSWERS, row.id, sealed).await?;
    serde_json::from_slice(plain.expose()).map_err(|e| ApiError::internal(&e))
}

/// The form `row` as `who` sees it: `values` and `signature` only for whom R28 (c) names.
pub(crate) async fn show(
    request: &Request<'_>,
    who: &Who,
    row: &FormRow,
    with_definition: bool,
) -> Result<Shown, ApiError> {
    let state = request.state;
    let mut tx = request.tx(false).await?;
    let record = record_id(state, &mut tx, row).await?;
    let mut shown = Shown {
        resource: resource(state, &request.slug, row, &record),
        definition: None,
        unavailable: Vec::new(),
    };
    let revision = store::revision(&mut tx, row.revision_id)
        .await
        .map_err(db)?
        .ok_or_else(not_found)?;
    let form = Form::of(&revision.definition).map_err(|e| ApiError::internal(&e))?;
    let mut place = None;
    if row.status == Status::Signed {
        let document = match row.document {
            Some(id) => crate::documents::store::by_id(&mut tx, id).await.map_err(db)?,
            None => None,
        };
        let reads = match document {
            Some(document) => access::decide(&request.reader(who), &mut tx, &[document])
                .await?
                .first()
                .is_some_and(|decision| decision.reads()),
            None => false,
        };
        let evidence = if reads {
            store::evidence_of_form(&mut tx, row.id).await.map_err(db)?
        } else {
            None
        };
        drop(tx);
        if let Some((evidence, sealed)) = evidence {
            let sealer = Sealer::new(&state.documents, request.scope.id())?;
            let plain = sealer.open(seal::EVIDENCE, evidence.id, &sealed).await?;
            let opened: Evidence = serde_json::from_slice(plain.expose()).map_err(|e| ApiError::internal(&e))?;
            let content = &opened.frozen.content;
            let values = form
                .fields
                .iter()
                .map(|field| {
                    let filled = Filled {
                        source: opened.frozen.sources.get(&field.name).copied().unwrap_or(Source::None),
                        value: content.fields.get(&field.name).cloned().unwrap_or(Value::Null),
                        draw: Value::Null,
                    };
                    (field.name.clone(), filled)
                })
                .collect();
            let attributes = &mut shown.resource["attributes"];
            attributes["values"] = shown_values(&form, &values, &[]);
            attributes["signature"] = json!({
                "method": evidence.method,
                "name": opened.name,
                "statement": content.statement,
                "contentDigest": evidence.content_digest,
            });
            place = Some((content.locale.clone(), content.time_zone.clone()));
        }
    } else if who.user == row.signer {
        let sealed = store::answers(&mut tx, row.id)
            .await
            .map_err(db)?
            .ok_or_else(not_found)?;
        drop(tx);
        let answers = open_answers(request, row, &sealed).await?;
        let source = resolve::Source::of(request, &revision.definition, &row.collection, row.record, &answers);
        let values = if let Some(resolved) = resolve::resolve(source).await? {
            shown.unavailable = resolved.unavailable.into_iter().collect();
            place = Some((resolved.place.locale, resolved.place.zone_name));
            resolved.values
        } else {
            // The signer lost the record: their own answers stay theirs.
            let prefilled = form.fields.iter().filter(|f| f.prefill.is_some());
            shown.unavailable = prefilled.map(|f| f.name.clone()).collect();
            filled(&form, BTreeMap::new(), &answers)
        };
        shown.resource["attributes"]["values"] = shown_values(&form, &values, &shown.unavailable);
    }
    if with_definition {
        let place = place.as_ref().map(|(locale, zone)| (locale.as_str(), zone.as_str()));
        shown.definition = Some(definition(row, &revision, place));
    }
    Ok(shown)
}

/// Whether the query asks for `include=form`; any other path is `400`.
fn includes_form(raw: Option<&str>) -> Result<bool, ApiError> {
    let mut form = false;
    for (key, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        if key != "include" {
            continue;
        }
        for path in value.split(',').filter(|p| !p.is_empty()) {
            if path != "form" {
                return Err(ApiError::required_parameter("include", "include takes form"));
            }
            form = true;
        }
    }
    Ok(form)
}

/// `GET /{slug}/api/form-documents/{id}`.
pub(crate) async fn get(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let include = includes_form(raw.as_deref())?;
        let id = super::stored(FORM_DOCUMENTS, &id).ok_or_else(not_found)?;
        let mut tx = request.tx(false).await?;
        let who = request.who(&mut tx).await?;
        let (row, standing) = super::visible(&request, &who, &mut tx, id, false).await?;
        drop(tx);
        let shown = show(&request, &who, &row, include).await?;
        // R30: the signer's own open, once per window; a delegate's is theirs too.
        if standing.signer && head.method != Method::HEAD {
            let mut tx = request.tx(true).await?;
            if store::opened(&mut tx, id, request.limits.view_window)
                .await
                .map_err(db)?
            {
                let who = request.who(&mut tx).await?;
                let details = super::details(&row.template, &row.collection, row.record, json!({}));
                let pending = request.audit(&mut tx, &who, events::OPENED, id, &details).await?;
                request.commit(tx, vec![pending]).await?;
            }
        }
        Ok((row.revision, shown.document(&slug)))
    }
    .await;
    crate::documents::no_store(match answer {
        Ok((revision, body)) => super::tagged(ctx.document(StatusCode::OK, &body), revision),
        Err(error) => ctx.error(error),
    })
}

/// The list's parameters.
#[derive(Debug, Default)]
struct ListQuery {
    mine: bool,
    collection: Option<String>,
    record: Option<String>,
    status: Option<Status>,
    template: Option<String>,
    size: usize,
    after: Option<String>,
}

fn list_query(raw: Option<&str>) -> Result<ListQuery, ApiError> {
    let mut query = ListQuery {
        size: 20,
        ..ListQuery::default()
    };
    for (key, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        let value = value.into_owned();
        match key.as_ref() {
            "filter[signer]" if value == "me" => query.mine = true,
            "filter[signer]" => return Err(ApiError::required_parameter("filter[signer]", "filter[signer] is me")),
            "filter[collection]" => query.collection = Some(value),
            "filter[record]" => query.record = Some(value),
            "filter[status]" => {
                query.status = Some(Status::of(&value).ok_or_else(|| {
                    ApiError::required_parameter("filter[status]", "filter[status] is draft, in-review or signed")
                })?);
            }
            "filter[template]" => query.template = Some(value),
            "page[size]" => {
                query.size = value
                    .parse()
                    .ok()
                    .filter(|size| (1..=100).contains(size))
                    .ok_or_else(|| ApiError::required_parameter("page[size]", "page[size] is 1 to 100"))?;
            }
            "page[after]" => query.after = Some(value),
            _ => {}
        }
    }
    if !query.mine && (query.collection.is_none() || query.record.is_none()) {
        return Err(ApiError::required_parameter(
            "filter[signer]",
            "give filter[signer]=me, or both filter[collection] and filter[record]",
        ));
    }
    if query.collection.is_some() != query.record.is_some() {
        return Err(ApiError::required_parameter(
            "filter[record]",
            "filter[collection] and filter[record] go together",
        ));
    }
    Ok(query)
}

/// `GET /{slug}/api/form-documents`: newest first; every form is decided before it is counted,
/// so a page is never short.
pub(crate) async fn list(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let mut tx = request.tx(false).await?;
        let who = request.who(&mut tx).await?;
        let query = list_query(raw.as_deref())?;
        let record = match (&query.collection, &query.record) {
            (Some(collection), Some(record)) => {
                let record = crate::documents::generate::record_text(record).map_err(|_| not_found())?;
                let id = crate::documents::generate::resolve_record(&state.documents, &mut tx, collection, &record)
                    .await
                    .map_err(|_| not_found())?;
                Some((collection.as_str(), id))
            }
            _ => None,
        };
        let filter = store::Filter {
            signer: query.mine.then_some(who.user),
            record,
            status: query.status,
            template: query.template.as_deref(),
        };
        let mut cursor = match &query.after {
            Some(after) => {
                let id = super::stored(FORM_DOCUMENTS, after).ok_or_else(not_found)?;
                let (row, _) = super::visible(&request, &who, &mut tx, id, false).await?;
                Some((row.created_micros, row.id))
            }
            None => None,
        };
        let mut page: Vec<FormRow> = Vec::new();
        let mut more = false;
        let limit = i64::try_from(query.size + 1).unwrap_or(101);
        loop {
            let batch = store::forms(&mut tx, &filter, cursor, limit).await.map_err(db)?;
            let fetched = batch.len();
            let Some(last) = batch.last() else { break };
            cursor = Some((last.created_micros, last.id));
            for row in batch {
                if who.user != row.signer && super::standing(&request, &who, &mut tx, &row).await?.is_none() {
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
        let base = format!("/{slug}/api/form-documents");
        let itself = raw.as_deref().map_or_else(|| base.clone(), |q| format!("{base}?{q}"));
        let mut links = json!({"self": itself});
        if more && let Some(last) = page.last() {
            let mut next = url::form_urlencoded::Serializer::new(String::new());
            let pairs = url::form_urlencoded::parse(raw.as_deref().unwrap_or_default().as_bytes());
            next.extend_pairs(pairs.filter(|(key, _)| key != "page[after]"));
            next.append_pair("page[after]", &super::wire(FORM_DOCUMENTS, last.id));
            links["next"] = json!(format!("{base}?{}", next.finish()));
        }
        let mut data = Vec::with_capacity(page.len());
        for row in &page {
            let record = record_id(&state, &mut tx, row).await?;
            data.push(resource(&state, &slug, row, &record));
        }
        Ok(json!({"links": links, "data": data}))
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `406` when the request does not take a PDF.
pub(crate) fn takes_pdf(head: &RequestHead) -> Result<(), ApiError> {
    let accept = head.headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    if crate::documents::read::accepts_pdf(accept) {
        Ok(())
    } else {
        Err(crate::documents::read::not_acceptable())
    }
}

/// `GET /{slug}/api/form-documents/{id}/blank` (R25).
pub(crate) async fn blank(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        takes_pdf(&head)?;
        let request = Request::open(&state, &head, &request_id).await?;
        let id = super::stored(FORM_DOCUMENTS, &id).ok_or_else(not_found)?;
        let mut tx = request.tx(false).await?;
        let who = request.who(&mut tx).await?;
        let (row, _) = super::visible(&request, &who, &mut tx, id, false).await?;
        let pdf = store::revision_blank(&mut tx, row.revision_id)
            .await
            .map_err(db)?
            .ok_or_else(not_found)?;
        Ok((format!("{}.pdf", row.label), pdf))
    }
    .await;
    match answer {
        Ok((name, pdf)) => crate::documents::read::pdf_answer(&name, pdf),
        Err(error) => crate::documents::no_store(ctx.error(error)),
    }
}

/// `DELETE /{slug}/api/form-documents/{id}` (R34).
pub(crate) async fn delete(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let id = super::stored(FORM_DOCUMENTS, &id).ok_or_else(not_found)?;
        let mut tx = request.tx(true).await?;
        let who = request.who(&mut tx).await?;
        let (row, standing) = super::visible(&request, &who, &mut tx, id, true).await?;
        if !standing.staff {
            return Err(ApiError::forbidden("delete", FORM_DOCUMENTS));
        }
        if row.status == Status::Signed {
            return Err(super::signed());
        }
        if !store::delete(&mut tx, id).await.map_err(db)? {
            return Err(not_found());
        }
        let details = super::details(&row.template, &row.collection, row.record, json!({"reason": "caller"}));
        let pending = request.audit(&mut tx, &who, events::DELETED, id, &details).await?;
        request.commit(tx, vec![pending]).await
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(()) => ctx.no_content(),
        Err(error) => ctx.error(error),
    })
}
