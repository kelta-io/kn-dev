//! The review (kn-dev spec p6/17 R15–R18): every problem together, the frozen content, the
//! unsigned PDF, and one challenge.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_documents::engine::RENDERER_VERSION as RENDERER;
use core_documents::forms::content::{Content, Frozen, Signed, frozen_items};
use core_documents::forms::values::{Source, holds, judge, reasons};
use core_documents::forms::{self, Form};
use core_settings::api::RequestHead;
use core_wasm::render::{FormOutput, RenderFailure, RenderKind};
use kn_jsonapi::ErrorObject;
use kn_service::RequestId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::resolve::{self, People, Resolved, in_window, people};
use super::seal::{self, Sealer};
use super::store::{self, FormRow, NewReview, ReviewRow, Status};
use super::{
    FORM_DOCUMENTS, FORM_REVIEWS, Forms, Request, Who, codes, db, events, incomplete, not_found, read, render,
};
use crate::documents::generate;
use crate::documents::store::{FieldUsed, Via};

/// What a review seals: the content, and what the signed document's read decision needs.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Held {
    /// What the review was drawn by and from (kn-dev spec p8/45 R20a); a review stored before it
    /// was kept has none, and cannot be signed.
    #[serde(default)]
    pub(crate) drawn: Option<Drawn>,
    pub(crate) frozen: Frozen,
    pub(crate) fields: Vec<FieldUsed>,
    pub(crate) records: Vec<(String, Uuid)>,
}

/// The renderer and the definition a review was drawn with. The digest the signer approves covers
/// neither, and signing draws again: a change of either would put other text under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Drawn {
    renderer: String,
    definition_sha256: String,
}

impl Drawn {
    /// Drawing `definition` with this process's renderer.
    pub(crate) fn now(definition: &Map<String, Value>) -> Result<Self, ApiError> {
        let definition = serde_json::to_value(definition).map_err(|e| ApiError::internal(&e))?;
        Ok(Self {
            renderer: RENDERER.to_owned(),
            definition_sha256: core_model::canonical::content_hash(&definition),
        })
    }
}

/// 32 random bytes.
pub(crate) fn random() -> Result<[u8; 32], ApiError> {
    let mut bytes = [0u8; 32];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_| ApiError::internal(&"no random bytes"))?;
    Ok(bytes)
}

/// The stored hash of a challenge.
pub(crate) fn hash(challenge: &[u8]) -> Vec<u8> {
    use sha2::Digest as _;
    sha2::Sha256::digest(challenge).to_vec()
}

/// `409 FORM_REVIEW_ENDED`: one answer for every cause (R19).
pub(crate) fn ended() -> ApiError {
    super::conflict(codes::REVIEW_ENDED, "this review is over; review the form again")
}

/// R7, R9: the template is there and active, and the record still names `row`'s signer. The
/// record's people as they are now.
pub(crate) async fn still_open(
    request: &Request<'_>,
    row: &FormRow,
    definition: &Map<String, Value>,
) -> Result<People, ApiError> {
    let found = people(
        request.state,
        &request.scope,
        request.deadline,
        definition,
        &row.collection,
        row.record,
    )
    .await?
    .ok_or_else(not_found)?;
    match found.signer {
        Some(signer) if signer.user == row.signer => Ok(found),
        Some(_) => Err(super::signer_changed()),
        None => Err(super::signer_unavailable()),
    }
}

/// Every problem of the content (R15).
fn problems(form: &Form, resolved: &Resolved) -> Vec<ErrorObject> {
    let mut found = Vec::new();
    for field in &form.fields {
        let value = resolved.values.get(&field.name);
        let answered = value.is_some_and(|v| v.source == Source::Answer);
        if resolved.unavailable.contains(&field.name) && !answered {
            found.push(incomplete(&field.name, reasons::UNREADABLE, None));
            continue;
        }
        let blank = Value::Null;
        for reason in judge(field, value.map_or(&blank, |v| &v.value)) {
            found.push(incomplete(&field.name, reason, None));
        }
    }
    for rule in &form.rules {
        if holds(form, &rule.when, &resolved.values) {
            found.push(incomplete(
                &rule.field,
                reasons::RULE,
                Some((&rule.name, &rule.message)),
            ));
        }
    }
    found
}

fn frozen(state: &Forms, row: &FormRow, source: &str, resolved: &Resolved) -> Result<Frozen, ApiError> {
    let values = &resolved.values;
    Ok(Frozen {
        content: Content {
            form_document: super::wire(FORM_DOCUMENTS, row.id),
            template: row.template.clone(),
            template_version: row.template_version,
            source: source.to_owned(),
            fields: values.iter().map(|(name, f)| (name.clone(), f.value.clone())).collect(),
            statement: resolved.form.signature.statement.clone(),
            signer: state.documents.records.wire_id("users", row.signer),
            locale: resolved.place.locale.clone(),
            time_zone: resolved.place.zone_name.clone(),
            salt: URL_SAFE_NO_PAD.encode(random()?),
        },
        draw: values
            .iter()
            .filter(|(_, f)| !f.draw.is_null())
            .map(|(name, f)| (name.clone(), f.draw.clone()))
            .collect(),
        sources: values.iter().map(|(name, f)| (name.clone(), f.source)).collect(),
        paths: resolved.paths.clone(),
        file_name: resolved.file_name.clone(),
    })
}

/// One counted render of a form (R35): the hourly rates, a generation slot, the documents
/// deadline. `Ok(Err(_))` is the renderer's failure, whose cause the caller knows.
pub(crate) async fn counted(
    request: &Request<'_>,
    who: &Who,
    draw: render::Draw<'_>,
) -> Result<Result<FormOutput, (RenderFailure, core_wasm::render::RenderLimits)>, ApiError> {
    let documents = &request.state.documents;
    let binding = documents.records.gate().binding(&request.identity);
    let attempt = generate::spend(
        documents,
        &request.scope,
        binding,
        who.user,
        Via::Api,
        &request.limits,
        request.deadline,
    )
    .await?;
    let output = render::draw(request.state, draw).await;
    if let Err((RenderFailure::Busy | RenderFailure::Memory, _)) = &output {
        generate::refund(documents, &request.scope, binding, attempt).await;
    }
    Ok(output)
}

fn resource(slug: &str, review: &ReviewRow, statement: &str, challenge: Option<&str>) -> Value {
    let id = super::wire(FORM_REVIEWS, review.id);
    let mut attributes = json!({
        "contentDigest": review.content_digest,
        "statement": statement,
        "expiresAt": super::instant(review.expires_micros),
        "pageCount": review.page_count,
    });
    if let Some(challenge) = challenge {
        attributes["challenge"] = json!(challenge);
    }
    let form = super::wire(FORM_DOCUMENTS, review.form);
    let link = format!("/{slug}/api/form-reviews/{id}");
    json!({
        "links": {"self": link},
        "data": {
            "type": FORM_REVIEWS,
            "id": id,
            "attributes": attributes,
            "relationships": {"formDocument": {"data": {"type": FORM_DOCUMENTS, "id": form}}},
            "links": {"self": link},
        },
    })
}

/// The form a review's body names.
fn named(bytes: &[u8]) -> Result<Uuid, ApiError> {
    let data = super::data(bytes, FORM_REVIEWS)?;
    let link = data.get("relationships").and_then(|r| r.pointer("/formDocument/data"));
    link.filter(|link| link.get("type").and_then(Value::as_str) == Some(FORM_DOCUMENTS))
        .and_then(|link| link.get("id")?.as_str())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "a review names its form in relationships.formDocument",
            )
        })
        .and_then(|id| super::stored(FORM_DOCUMENTS, id).ok_or_else(not_found))
}

/// `POST /{slug}/api/form-reviews`.
pub(crate) async fn review(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let work = run(&request, &slug, &bytes);
        tokio::time::timeout_at(request.deadline, work)
            .await
            .map_err(|_| generate::timeout())?
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(body) => {
            let location = body["data"]["links"]["self"].as_str().unwrap_or_default().to_owned();
            super::located(ctx.document(StatusCode::CREATED, &body), &location)
        }
        Err(error) => ctx.error(error),
    })
}

async fn run(request: &Request<'_>, slug: &str, bytes: &[u8]) -> Result<Value, ApiError> {
    let state = request.state;
    let id = named(bytes)?;
    let mut tx = request.tx(false).await?;
    let who = request.who(&mut tx).await?;
    let (row, standing) = super::visible(request, &who, &mut tx, id, false).await?;
    super::in_person(request)?;
    if !standing.signer {
        return Err(super::not_allowed());
    }
    if row.status == Status::Signed {
        return Err(super::signed());
    }
    let now = store::template_now(&mut tx, row.template_id).await.map_err(db)?;
    let Some((true, from, until)) = now else {
        return Err(super::template_unavailable());
    };
    let revision = store::revision(&mut tx, row.revision_id)
        .await
        .map_err(db)?
        .ok_or_else(not_found)?;
    let source = store::revision_source(&mut tx, row.revision_id)
        .await
        .map_err(db)?
        .ok_or_else(not_found)?;
    let sealed = store::answers(&mut tx, id).await.map_err(db)?.ok_or_else(not_found)?;
    drop(tx);

    still_open(request, &row, &revision.definition).await?;
    let answers = read::open_answers(request, &row, &sealed).await?;
    let resolving = resolve::Source::of(request, &revision.definition, &row.collection, row.record, &answers);
    let resolved = resolve::resolve(resolving).await?.ok_or_else(not_found)?;
    if !in_window(from.as_deref(), until.as_deref(), &resolved.place.zone) {
        return Err(super::template_unavailable());
    }
    let found = problems(&resolved.form, &resolved);
    if !found.is_empty() {
        return Err(ApiError::from_objects(StatusCode::UNPROCESSABLE_ENTITY, found));
    }
    // A record path of the writes the signer cannot read: no field of the form to name.
    if let Some(write) = resolved.unreadable_write {
        super::sign::refused(request, &who, &row, write, "FIELD_HIDDEN").await?;
        return Err(super::sign::write_refused());
    }

    let held = Held {
        drawn: Some(Drawn::now(&revision.definition)?),
        frozen: frozen(state, &row, &revision.source_sha256, &resolved)?,
        fields: resolved.fields.clone(),
        records: resolved.records.clone(),
    };
    let drawn = counted(
        request,
        &who,
        render::Draw {
            tenant: request.scope.id(),
            view: &request.view,
            limits: &request.limits,
            deadline: request.deadline,
            kind: RenderKind::Generate,
            source,
            items: frozen_items(&resolved.form, &held.frozen, Signed::No),
            signature: None,
            item: &revision.definition,
            locale: resolved.place.locale.clone(),
            now: generate::now_in(&resolved.place.zone),
            title: held.frozen.file_name.clone(),
            output: render::pdf_only(),
        },
    )
    .await?
    .map_err(|(failure, limits)| generate::render_error(&failure, &limits))?;
    if !drawn.overflow.is_empty() {
        let over = drawn
            .overflow
            .iter()
            .map(|field| incomplete(field, reasons::OVERFLOW, None))
            .collect();
        return Err(ApiError::from_objects(StatusCode::UNPROCESSABLE_ENTITY, over));
    }
    let (pdf, pages) = render::within(drawn, &request.limits)?;
    let pdf = Zeroizing::new(pdf);

    let review = Uuid::now_v7();
    let digest = held.frozen.content.digest();
    let challenge = random()?;
    let sealer = Sealer::new(&state.documents, request.scope.id())?;
    sealer.ready().await?;
    let content = Zeroizing::new(serde_json::to_vec(&held).map_err(|e| ApiError::internal(&e))?);
    let content = sealer.seal(seal::REVIEW_CONTENT, review, &content)?;
    let pdf = sealer.seal(seal::REVIEW_PDF, review, &pdf)?;

    let mut tx = request.tx(true).await?;
    let who = request.who(&mut tx).await?;
    let (locked, _) = super::visible(request, &who, &mut tx, id, true).await?;
    if locked.status == Status::Signed {
        return Err(super::signed());
    }
    // Answered or reviewed again since it was read: this content is not the form's any more.
    if locked.revision != row.revision {
        return Err(ended());
    }
    let ttl = super::seconds(&request.view, forms::REVIEW_TTL_SECONDS, 900, 60, 3600);
    let page_count = i32::try_from(pages).unwrap_or(i32::MAX);
    let challenge_hash = hash(&challenge);
    let expires_micros = store::insert_review(
        &mut tx,
        &NewReview {
            id: review,
            form: id,
            challenge_hash: &challenge_hash,
            content_digest: &digest,
            content: &content,
            pdf: &pdf,
            page_count,
            ttl,
            by: who.user,
        },
    )
    .await
    .map_err(db)?;
    let details = super::details(
        &row.template,
        &row.collection,
        row.record,
        json!({"templateVersion": row.template_version, "contentDigest": digest}),
    );
    let pending = request.audit(&mut tx, &who, events::REVIEWED, id, &details).await?;
    request.commit(tx, vec![pending]).await?;
    let stored = ReviewRow {
        id: review,
        form: id,
        challenge_hash,
        content_digest: digest,
        page_count,
        expires_micros,
    };
    let challenge = URL_SAFE_NO_PAD.encode(challenge);
    Ok(resource(
        slug,
        &stored,
        &held.frozen.content.statement,
        Some(&challenge),
    ))
}

/// The live review `id` of a form whose signer asks; `404` otherwise.
async fn mine(
    request: &Request<'_>,
    tx: &mut kn_db::TenantTx<'_>,
    id: &str,
) -> Result<(Who, ReviewRow, FormRow), ApiError> {
    let who = request.who(tx).await?;
    let id = super::stored(FORM_REVIEWS, id).ok_or_else(not_found)?;
    let review = store::review(tx, id).await.map_err(db)?.ok_or_else(not_found)?;
    let row = store::form(tx, review.form, false)
        .await
        .map_err(db)?
        .filter(|row| row.signer == who.user)
        .ok_or_else(not_found)?;
    Ok((who, review, row))
}

/// `GET /{slug}/api/form-reviews/{id}`: never the challenge.
pub(crate) async fn get(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let mut tx = request.tx(false).await?;
        let (_, review, row) = mine(&request, &mut tx, &id).await?;
        let revision = store::revision(&mut tx, row.revision_id)
            .await
            .map_err(db)?
            .ok_or_else(not_found)?;
        let form = Form::of(&revision.definition).map_err(|e| ApiError::internal(&e))?;
        Ok(resource(&slug, &review, &form.signature.statement, None))
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `GET /{slug}/api/form-reviews/{id}/file` (R16): the unsigned PDF, protected values in full, to
/// the signer in person.
pub(crate) async fn file(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        read::takes_pdf(&head)?;
        let request = Request::open(&state, &head, &request_id).await?;
        let mut tx = request.tx(false).await?;
        let (who, review, row) = mine(&request, &mut tx, &id).await?;
        super::in_person(&request)?;
        if !super::record_readable(&request.reader(&who), &mut tx, &row.collection, row.record).await? {
            return Err(not_found());
        }
        let sealed = store::review_pdf(&mut tx, review.id)
            .await
            .map_err(db)?
            .ok_or_else(not_found)?;
        drop(tx);
        let sealer = Sealer::new(&state.documents, request.scope.id())?;
        let pdf = sealer.open(seal::REVIEW_PDF, review.id, &sealed).await?;
        Ok((format!("{}.pdf", row.label), pdf.expose().to_vec()))
    }
    .await;
    match answer {
        Ok((name, pdf)) => crate::documents::read::pdf_answer(&name, pdf),
        Err(error) => crate::documents::no_store(ctx.error(error)),
    }
}
