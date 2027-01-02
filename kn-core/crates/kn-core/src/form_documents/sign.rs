//! The signature (kn-dev spec p6/17 R18–R24): the render first, with no transaction open, then
//! one transaction that checks everything again, stores the document and its evidence, and writes
//! the template's records.

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_api::records::ComposedCall;
use core_documents::forms::content::{Signed, frozen_items, write_body};
use core_documents::forms::{self, Form};
use core_settings::api::RequestHead;
use core_wasm::render::{ErrorKind, RenderFailure, RenderKind};
use kn_db::TenantTx;
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::read::{self, Evidence};
use super::resolve::{Acting, Reached, identity_of, walk};
use super::review::{Drawn, Held, counted, ended, hash, still_open};
use super::seal::{self, Sealer};
use super::store::{self, EvidenceRow, FormRow, NewEvidence, ReviewRow, Status};
use super::{FORM_DOCUMENTS, FORM_REVIEWS, FORM_SIGNATURES, Forms, Request, Who, codes, db, events, not_found, render};
use crate::documents::generate::{self, invalid};
use crate::documents::store::{BYTES_PER_RECORD, Bytes as FileBytes, NewDocument, Row};

/// The most characters of a typed name.
const MAX_NAME: usize = 200;

/// A signature's body (R19).
struct Body {
    challenge: Vec<u8>,
    digest: String,
    name: String,
    drawn: Option<Vec<u8>>,
}

impl Body {
    fn method(&self) -> &'static str {
        if self.drawn.is_some() { "drawn" } else { "typed" }
    }
}

fn body(bytes: &[u8], max_image: u64) -> Result<Body, ApiError> {
    let mut data = super::data(bytes, FORM_SIGNATURES)?;
    let attributes = super::attributes(
        &mut data,
        &[
            "challenge",
            "contentDigest",
            "statementAccepted",
            "name",
            "method",
            "image",
        ],
    )?;
    let challenge = super::text(&attributes, "challenge")?;
    let challenge = URL_SAFE_NO_PAD
        .decode(&challenge)
        .ok()
        .filter(|bytes| bytes.len() == 32)
        .ok_or_else(|| invalid("challenge", "pattern", "challenge is the review's"))?;
    let digest = super::text(&attributes, "contentDigest")?;
    if attributes.get("statementAccepted") != Some(&json!(true)) {
        return Err(invalid(
            "statementAccepted",
            "const",
            "the signer accepts the statement to sign",
        ));
    }
    let name = super::text(&attributes, "name")?.trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(invalid("name", "maxLength", "name is 1 to 200 printed characters"));
    }
    let image = attributes.get("image").filter(|image| !image.is_null());
    let drawn = match (super::text(&attributes, "method")?.as_str(), image) {
        ("typed", None) => None,
        ("typed", Some(_)) => return Err(invalid("image", "unexpected", "a typed signature has no image")),
        ("drawn", Some(Value::String(image))) => {
            let too_large = || invalid("image", "maxLength", &format!("image is at most {max_image} bytes"));
            if image.len() as u64 / 4 * 3 > max_image + 3 {
                return Err(too_large());
            }
            let png = STANDARD
                .decode(image)
                .map_err(|_| invalid("image", "contentEncoding", "image is a PNG in base64"))?;
            if png.len() as u64 > max_image {
                return Err(too_large());
            }
            Some(png)
        }
        ("drawn", _) => return Err(invalid("image", "required", "a drawn signature has its image")),
        _ => return Err(invalid("method", "enum", "method is typed or drawn")),
    };
    Ok(Body {
        challenge,
        digest,
        name,
        drawn,
    })
}

/// `422 FORM_WRITE_REFUSED`: the signer learns no more (R22).
pub(crate) fn write_refused() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        codes::WRITE_REFUSED,
        "the form could not be saved to its records; nothing was signed",
    )
}

/// `form-document.write-refused`, in a transaction of its own: the signature's rolled back.
pub(crate) async fn refused(
    request: &Request<'_>,
    who: &Who,
    row: &FormRow,
    write: usize,
    code: &str,
) -> Result<(), ApiError> {
    let mut tx = request.tx(true).await?;
    let more = json!({"write": write, "code": code});
    let details = super::details(&row.template, &row.collection, row.record, more);
    let pending = request
        .audit(&mut tx, who, events::WRITE_REFUSED, row.id, &details)
        .await?;
    request.commit(tx, vec![pending]).await
}

/// How a signature's transaction ends without one.
enum Failed {
    /// The answer.
    Answer(ApiError),
    /// A record of the writes was refused: its index and code.
    Write(usize, String),
}

impl From<ApiError> for Failed {
    fn from(error: ApiError) -> Self {
        Self::Answer(error)
    }
}

/// `POST /{slug}/api/form-reviews/{id}/signature`.
pub(crate) async fn sign(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let review = super::stored(FORM_REVIEWS, &id).ok_or_else(not_found)?;
        run(&request, review, &bytes).await
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(Done {
            document,
            stored,
            replayed,
        }) => {
            let status = if replayed { StatusCode::OK } else { StatusCode::CREATED };
            let response = ctx.document(status, &document);
            if replayed {
                response
            } else {
                super::located(
                    response,
                    &format!("/{slug}/api/documents/{}", crate::documents::wire(stored)),
                )
            }
        }
        Err(error) => ctx.error(error),
    })
}

struct Done {
    document: Value,
    stored: Uuid,
    replayed: bool,
}

/// Everything a signature reads before it renders.
struct Loaded {
    who: Who,
    review: ReviewRow,
    row: FormRow,
    definition: Map<String, Value>,
    source: Vec<u8>,
    sealed: Vec<u8>,
}

async fn run(request: &Request<'_>, review: Uuid, bytes: &[u8]) -> Result<Done, ApiError> {
    let state = request.state;
    let max_image = request
        .view
        .u64_or(forms::MAX_SIGNATURE_BYTES, 262_144)
        .clamp(16_384, 1_048_576);
    let body = body(bytes, max_image)?;
    let app = super::in_person(request)?;
    let loaded = match load(request, review, &body).await? {
        Found::Signed(who, evidence) => return answered(request, &who, &evidence, true).await,
        Found::Review(loaded) => loaded,
    };
    let Loaded {
        who,
        review,
        row,
        definition,
        source,
        sealed,
    } = *loaded;
    let form = Form::of(&definition).map_err(|e| ApiError::internal(&e))?;
    let sealer = Sealer::new(&state.documents, request.scope.id())?;
    let plain = sealer.open(seal::REVIEW_CONTENT, review.id, &sealed).await?;
    let held: Held = serde_json::from_slice(plain.expose()).map_err(|e| ApiError::internal(&e))?;
    // R20a (kn-dev spec p8/45): drawn again below, so by the same renderer from the same definition.
    if held.drawn != Some(Drawn::now(&definition)?) {
        return Err(ended());
    }
    let people = still_open(request, &row, &definition).await?;

    // R20: drawn from the frozen content, with the signature and its date and nothing else.
    let content = &held.frozen.content;
    let zone = core_documents::shape::time_zone(&content.time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let signed_at = jiff::Timestamp::now();
    let signed_at = jiff::Timestamp::from_microsecond(signed_at.as_microsecond()).unwrap_or(signed_at);
    let date = signed_at.to_zoned(zone.clone()).date();
    let date_text = date.to_string();
    let signed = if body.drawn.is_some() {
        Signed::Drawn(&date_text)
    } else {
        Signed::Typed(&body.name, &date_text)
    };
    let draw = render::Draw {
        tenant: request.scope.id(),
        view: &request.view,
        limits: &request.limits,
        deadline: request.deadline,
        kind: RenderKind::Generate,
        source,
        items: frozen_items(&form, &held.frozen, signed),
        signature: body.drawn.clone(),
        item: &definition,
        locale: content.locale.clone(),
        now: generate::now_in(&zone),
        title: held.frozen.file_name.clone(),
        output: render::pdf_only(),
    };
    let output = tokio::time::timeout_at(request.deadline, counted(request, &who, draw))
        .await
        .map_err(|_| generate::timeout())??
        .map_err(|(failure, limits)| match &failure {
            // The review drew everything but the signature and its date.
            RenderFailure::Guest(error) if error.kind == ErrorKind::Layout && body.drawn.is_none() => {
                invalid("name", "maxLength", "the name does not fit the signature's box")
            }
            RenderFailure::Guest(error) if error.kind == ErrorKind::Image => {
                invalid("image", "contentMediaType", "image is a PNG this service can read")
            }
            _ => generate::render_error(&failure, &limits),
        })?;
    if !output.overflow.is_empty() {
        return Err(ended());
    }
    let (pdf, pages) = render::within(output, &request.limits)?;
    let pdf = Zeroizing::new(pdf);

    let document = Uuid::now_v7();
    let content_row = Uuid::now_v7();
    let evidence_id = Uuid::now_v7();
    let gate = state.documents.records.gate();
    let evidence = Evidence {
        frozen: held.frozen.clone(),
        name: body.name.clone(),
        image: body.drawn.as_ref().map(|png| STANDARD.encode(png)),
        pdf_sha256: core_documents::sha256_hex(&pdf),
        review: review.id,
        signed_at: signed_at.to_string(),
        credential: if app.is_some() { "app" } else { "oidc" }.to_owned(),
        app: app.clone(),
        client_ip: gate.client_ip(&request.identity).map(|ip| ip.to_string()),
        user_agent: request
            .head
            .headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|agent| agent.chars().take(512).collect()),
    };
    sealer.ready().await?;
    let evidence = Zeroizing::new(serde_json::to_vec(&evidence).map_err(|e| ApiError::internal(&e))?);
    let sealed = Sealed {
        evidence: sealer.seal(seal::EVIDENCE, evidence_id, &evidence)?,
        pdf: sealer.seal(seal::DOCUMENT, content_row, &pdf)?,
    };
    let keep_days = definition
        .get("keepDays")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, 36_500);
    let stored = Row {
        id: document,
        name: held.frozen.file_name.clone(),
        template: row.template.clone(),
        template_version: row.template_version,
        collection: row.collection.clone(),
        record: row.record,
        locale: content.locale.clone(),
        time_zone: content.time_zone.clone(),
        page_count: i32::try_from(pages).unwrap_or(i32::MAX),
        byte_size: i64::try_from(pdf.len()).unwrap_or(i64::MAX),
        sha256: None,
        form: Some(row.id),
        keep_until_micros: (keep_days > 0).then(|| kept(date, keep_days, &zone)).flatten(),
        viewer_pages: 0,
        warnings: json!([]),
        generated_by: who.user,
        actor_via: None,
        generated_via: "form".to_owned(),
        flow_run: None,
        stored_bytes: (sealed.pdf.len() as i64) + BYTES_PER_RECORD * held.records.len() as i64,
        snapshot: None,
        created_micros: signed_at.as_microsecond(),
    };
    let new = New {
        document: &stored,
        content_row,
        evidence: evidence_id,
        sealed: &sealed,
        signed_micros: signed_at.as_microsecond(),
        signed_at: signed_at.to_string(),
        app: app.as_deref(),
    };
    let run_as = (!form.writes.is_empty()).then_some(people.run_as);
    match commit(
        request,
        &who,
        &body,
        &row,
        &review,
        &form,
        &held,
        &new,
        people.node,
        people.signer,
        run_as,
    )
    .await
    {
        Ok(()) => {}
        Err(Failed::Answer(error)) => {
            // A repeat of a request that signed meanwhile gets its result (R24).
            if let Found::Signed(who, evidence) = load(request, review.id, &body).await? {
                return answered(request, &who, &evidence, true).await;
            }
            return Err(error);
        }
        Err(Failed::Write(write, code)) => {
            refused(request, &who, &row, write, &code).await?;
            return Err(write_refused());
        }
    }
    let evidence = EvidenceRow {
        id: evidence_id,
        form: row.id,
        signer: who.user,
        method: body.method().to_owned(),
        challenge_hash: review.challenge_hash,
        content_digest: review.content_digest,
        signed_micros: signed_at.as_microsecond(),
    };
    answered(request, &who, &evidence, false).await
}

/// When a document signed on `date` may go: the start of the day after its last kept one.
fn kept(date: jiff::civil::Date, days: i64, zone: &jiff::tz::TimeZone) -> Option<i64> {
    date.checked_add(jiff::Span::new().days(days))
        .ok()?
        .tomorrow()
        .ok()?
        .to_zoned(zone.clone())
        .ok()
        .map(|at| at.timestamp().as_microsecond())
}

enum Found {
    /// The request that signed, again (R24).
    Signed(Who, EvidenceRow),
    Review(Box<Loaded>),
}

/// The review, when `body` is its own; everything else is one answer (R19).
async fn load(request: &Request<'_>, id: Uuid, body: &Body) -> Result<Found, ApiError> {
    let mut tx = request.tx(false).await?;
    let who = request.who(&mut tx).await?;
    let challenge = hash(&body.challenge);
    if let Some(evidence) = store::evidence_of_review(&mut tx, id).await.map_err(db)? {
        return if evidence.signer == who.user && evidence.challenge_hash == challenge {
            Ok(Found::Signed(who, evidence))
        } else {
            Err(ended())
        };
    }
    let review = store::review(&mut tx, id).await.map_err(db)?.ok_or_else(ended)?;
    let row = store::form(&mut tx, review.form, false)
        .await
        .map_err(db)?
        .filter(|row| row.signer == who.user)
        .ok_or_else(ended)?;
    if review.challenge_hash != challenge || review.content_digest != body.digest {
        return Err(ended());
    }
    if !matches!(
        store::template_now(&mut tx, row.template_id).await.map_err(db)?,
        Some((true, _, _))
    ) {
        return Err(super::template_unavailable());
    }
    if !super::record_readable(&request.reader(&who), &mut tx, &row.collection, row.record).await? {
        return Err(not_found());
    }
    let revision = store::revision(&mut tx, row.revision_id)
        .await
        .map_err(db)?
        .ok_or_else(not_found)?;
    let source = store::revision_source(&mut tx, row.revision_id)
        .await
        .map_err(db)?
        .ok_or_else(not_found)?;
    let sealed = store::review_content(&mut tx, id)
        .await
        .map_err(db)?
        .ok_or_else(ended)?;
    Ok(Found::Review(Box::new(Loaded {
        who,
        review,
        row,
        definition: revision.definition,
        source,
        sealed,
    })))
}

struct Sealed {
    evidence: Vec<u8>,
    pdf: Vec<u8>,
}

/// The rows of a signature.
struct New<'a> {
    document: &'a Row,
    content_row: Uuid,
    evidence: Uuid,
    sealed: &'a Sealed,
    signed_micros: i64,
    signed_at: String,
    app: Option<&'a str>,
}

/// R21: one transaction. With writes it is bound at the record's node as `runAs`; the signer's
/// own read of the record was then checked just before it, since one transaction has one binding.
#[allow(clippy::too_many_arguments)]
async fn commit(
    request: &Request<'_>,
    who: &Who,
    body: &Body,
    row: &FormRow,
    review: &ReviewRow,
    form: &Form,
    held: &Held,
    new: &New<'_>,
    node: Uuid,
    signer: Option<Acting>,
    run_as: Option<Option<Acting>>,
) -> Result<(), Failed> {
    let state = request.state;
    let records = &state.documents.records;
    let internal = |e: &dyn std::fmt::Display| ApiError::internal(&e.to_string());
    let writer = match run_as {
        None => None,
        Some(None) => return Err(Failed::Write(0, "RUN_AS_UNAVAILABLE".to_owned())),
        Some(Some(user)) => {
            let identity = identity_of(state, &request.scope, user, node)
                .ok_or_else(|| Failed::Write(0, "RUN_AS_UNAVAILABLE".to_owned()))?;
            let ready = core_api::records::tool_ready(records, &identity).await?;
            Some((identity, ready))
        }
    };
    let binding = records
        .gate()
        .binding(writer.as_ref().map_or(&request.identity, |(identity, _)| identity));
    let mut tx = records
        .db()
        .begin_tenant(&request.scope, binding)
        .await
        .map_err(|e| internal(&e))?;
    tx.bound_statements(Some(request.deadline))
        .await
        .map_err(|e| internal(&e))?;
    recheck(request, who, &mut tx, body, row, review, form, writer.is_none()).await?;

    let mut pending = Vec::new();
    if let Some((identity, ready)) = &writer {
        for (index, write) in form.writes.iter().enumerate() {
            let (attributes, relationships) = write_body(write, &held.frozen, &new.signed_at);
            let document = json!({"data": {
                "type": write.collection, "attributes": attributes, "relationships": relationships,
            }});
            let call = ComposedCall {
                slug: &request.slug,
                collection: &write.collection,
                id: None,
                body: Bytes::from(document.to_string()),
                request: request.request(),
            };
            match core_api::records::composed_call(records, identity, ready, &mut tx, &call).await {
                Ok(answer) => pending.extend(answer.pending),
                Err(error) if error.status().is_server_error() => return Err(Failed::Answer(error)),
                Err(error) => return Err(Failed::Write(index, error.code().to_owned())),
            }
        }
    }

    let org_node = generate::admit(&mut tx, new.document, &request.limits).await?;
    let inserted = crate::documents::store::insert(
        &mut tx,
        &NewDocument {
            row: new.document,
            org_node,
            idempotency_key: None,
            pdf: FileBytes::Sealed(new.content_row, &new.sealed.pdf),
            pages: &[],
            fields: &held.fields,
            records: &held.records,
        },
    )
    .await
    .map_err(db)?;
    if !inserted {
        return Err(ApiError::internal(&"the signed document was not stored").into());
    }
    crate::documents::store::add_usage(&mut tx, new.document.stored_bytes)
        .await
        .map_err(db)?;
    store::sign(
        &mut tx,
        &NewEvidence {
            id: new.evidence,
            form: row.id,
            review: review.id,
            challenge_hash: &review.challenge_hash,
            signer: who.user,
            method: body.method(),
            app: new.app,
            content_digest: &review.content_digest,
            signed_micros: new.signed_micros,
            evidence: &new.sealed.evidence,
            document: new.document.id,
        },
    )
    .await
    .map_err(db)?;
    // `app` is always there, null for a person's own session: the event's schema requires it, and
    // the audit writer stores no event that breaks its schema.
    let more = json!({
        "templateVersion": row.template_version,
        "method": body.method(),
        "app": new.app,
        "contentDigest": review.content_digest,
        "document": new.document.id.to_string(),
    });
    let details = super::details(&row.template, &row.collection, row.record, more);
    let at = signer.map(|signer| (signer.at, signer.assignment));
    pending.push(
        request
            .audit_at(&mut tx, who, events::SIGNED, row.id, &details, at)
            .await?,
    );
    request.commit(tx, pending).await?;
    Ok(())
}

/// R21's checks under the form's lock: its status, that this review is the live one, the
/// template, the signer, and, bound as the signer, their read of the record.
#[allow(clippy::too_many_arguments)]
async fn recheck(
    request: &Request<'_>,
    who: &Who,
    tx: &mut TenantTx<'_>,
    body: &Body,
    row: &FormRow,
    review: &ReviewRow,
    form: &Form,
    as_signer: bool,
) -> Result<(), ApiError> {
    let locked = store::form(tx, row.id, true).await.map_err(db)?.ok_or_else(ended)?;
    if locked.status != Status::InReview {
        return Err(ended());
    }
    let live = store::review(tx, review.id).await.map_err(db)?.ok_or_else(ended)?;
    if live.challenge_hash != hash(&body.challenge) || live.content_digest != body.digest {
        return Err(ended());
    }
    if !matches!(
        store::template_now(tx, row.template_id).await.map_err(db)?,
        Some((true, _, _))
    ) {
        return Err(super::template_unavailable());
    }
    let registry = request.state.documents.records.engine().pipeline().registry();
    let model = core_documents::templates::Model::load(registry, &mut core_metadata::store::Tx::Tenant(tx))
        .await
        .map_err(ApiError::from)?;
    match walk(request.state, tx, &model, &row.collection, row.record, &form.signer).await? {
        Reached::User(user) if user != row.signer => return Err(super::signer_changed()),
        Reached::Nobody => return Err(super::signer_unavailable()),
        // Out of this binding's reach: the system read just before it reached the signer.
        Reached::User(_) | Reached::Blocked => {}
    }
    if as_signer {
        let who = request.who(tx).await?;
        if !super::record_readable(&request.reader(&who), tx, &row.collection, row.record).await? {
            return Err(not_found());
        }
    }
    debug_assert_eq!(who.user, row.signer);
    Ok(())
}

/// The stored signature as its answer, with the form and its document.
async fn answered(request: &Request<'_>, who: &Who, evidence: &EvidenceRow, replayed: bool) -> Result<Done, ApiError> {
    let mut tx = request.tx(false).await?;
    let row = store::form(&mut tx, evidence.form, false)
        .await
        .map_err(db)?
        .ok_or_else(not_found)?;
    let stored = row.document.ok_or_else(not_found)?;
    let document = crate::documents::store::by_id(&mut tx, stored).await.map_err(db)?;
    let state = &request.state.documents;
    let record = crate::documents::record_wire(&state.records, &mut tx, &row.collection, row.record).await?;
    drop(tx);
    let shown = read::show(request, who, &row, false).await?;
    let id = super::wire(FORM_SIGNATURES, evidence.id);
    let mut answer = json!({
        "data": {
            "type": FORM_SIGNATURES,
            "id": id,
            "attributes": {
                "signedAt": super::instant(evidence.signed_micros),
                "method": evidence.method,
                "contentDigest": evidence.content_digest,
            },
            "relationships": {
                "formDocument": {"data": {"type": FORM_DOCUMENTS, "id": super::wire(FORM_DOCUMENTS, row.id)}},
                "document": {"data": {"type": "documents", "id": crate::documents::wire(stored)}},
            },
        },
        "included": [shown.resource],
    });
    if let (Some(document), Some(included)) = (document, answer["included"].as_array_mut()) {
        included.push(crate::documents::read::resource(
            state.prefixes(),
            &request.slug,
            &document,
            &record,
        ));
    }
    if replayed {
        answer["meta"] = json!({"replayed": true});
    }
    Ok(Done {
        document: answer,
        stored,
        replayed,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn request(change: impl FnOnce(&mut Value)) -> Result<Body, ApiError> {
        let mut document = json!({"data": {"type": FORM_SIGNATURES, "attributes": {
            "challenge": URL_SAFE_NO_PAD.encode([7u8; 32]), "contentDigest": "ab", "statementAccepted": true,
            "name": " Sample A. Person ", "method": "typed"}}});
        change(&mut document["data"]["attributes"]);
        body(&serde_json::to_vec(&document).unwrap(), 16_384)
    }

    #[test]
    fn a_body_accepts_the_statement_and_names_the_signer() {
        let good = request(|_| {}).unwrap();
        assert_eq!((good.name.as_str(), good.method()), ("Sample A. Person", "typed"));
        for change in [
            |a: &mut Value| a["statementAccepted"] = json!(false),
            |a: &mut Value| a["statementAccepted"] = json!("true"),
            |a: &mut Value| a["name"] = json!("  "),
            |a: &mut Value| a["challenge"] = json!("short"),
            |a: &mut Value| a["method"] = json!("drawn"),
            |a: &mut Value| a["image"] = json!("aGk="),
            |a: &mut Value| a["extra"] = json!(1),
        ] {
            assert_eq!(request(change).err().unwrap().status(), StatusCode::BAD_REQUEST);
        }
        let drawn = request(|a| {
            a["method"] = json!("drawn");
            a["image"] = json!(STANDARD.encode([1u8; 16]));
        });
        assert_eq!(drawn.unwrap().method(), "drawn");
        let large = request(|a| {
            a["method"] = json!("drawn");
            a["image"] = json!(STANDARD.encode(vec![1u8; 16_385]));
        });
        assert!(large.is_err());
    }

    #[test]
    fn a_kept_document_is_kept_for_whole_days() {
        let zone = jiff::tz::TimeZone::UTC;
        let at = kept(jiff::civil::date(2027, 1, 30), 2, &zone).unwrap();
        assert_eq!(super::super::instant(at), "2027-02-02T00:00:00Z");
    }
}
