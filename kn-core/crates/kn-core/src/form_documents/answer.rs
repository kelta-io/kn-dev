//! The signer's answers (kn-dev spec p6/17 R12, R14).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use core_api::error::ApiError;
use core_documents::forms::values::answer as checked;
use core_documents::forms::{ANSWER_INVALID, ANSWER_NOT_ALLOWED, Form, Mode};
use core_metadata::{FieldError, WriteError};
use core_settings::api::RequestHead;
use kn_service::RequestId;
use kn_service::assertion::Amr;
use serde_json::{Map, Value, json};

use super::seal::{self, Sealer};
use super::store::{self, FormRow, Status};
use super::{FORM_DOCUMENTS, Forms, Request, codes, db, events, not_found, read};

/// The most answers of one request.
const MAX_ANSWERS: usize = 1000;

/// The changes `answers` makes: `None` removes one. Every refusal together; none repeats a value.
fn changes(form: &Form, answers: &Map<String, Value>) -> Result<Vec<(String, Option<Value>)>, ApiError> {
    let mut found = Vec::new();
    let mut refused = Vec::new();
    for (name, value) in answers {
        let at = format!("answers/{}", name.replace('~', "~0").replace('/', "~1"));
        let Some(field) = form.field(name).filter(|f| f.mode == Mode::Editable) else {
            refused.push(FieldError::new(
                &at,
                ANSWER_NOT_ALLOWED,
                "The form takes no answer here",
            ));
            continue;
        };
        if value.is_null() {
            found.push((name.clone(), None));
            continue;
        }
        match checked(field, value) {
            Ok(value) => found.push((name.clone(), Some(value))),
            Err(reason) => {
                let mut meta = Map::new();
                meta.insert("reason".into(), json!(reason));
                refused.push(FieldError::new(&at, ANSWER_INVALID, "The answer does not fit the field").with_meta(meta));
            }
        }
    }
    if refused.is_empty() {
        Ok(found)
    } else {
        Err(ApiError::from(WriteError::Validation(refused)))
    }
}

/// `428` without `If-Match`, `412` when it names another state of the form.
fn precondition(tag: Option<&str>, row: &FormRow) -> Result<(), ApiError> {
    let Some(tag) = tag else {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            codes::PRECONDITION_REQUIRED,
            "send the form's ETag in If-Match",
        ));
    };
    let current = format!("\"{}\"", row.revision);
    if tag.split(',').map(str::trim).any(|tag| tag == "*" || tag == current) {
        Ok(())
    } else {
        Err(stale())
    }
}

fn stale() -> ApiError {
    ApiError::new(
        StatusCode::PRECONDITION_FAILED,
        codes::PRECONDITION_FAILED,
        "the form changed since it was read; read it again",
    )
}

/// `PATCH /{slug}/api/form-documents/{id}`.
pub(crate) async fn answer(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let mut data = super::data(&bytes, FORM_DOCUMENTS)?;
        let id = super::stored(FORM_DOCUMENTS, &id).ok_or_else(not_found)?;
        if let Some(named) = data.get("id")
            && named.as_str().and_then(|named| super::stored(FORM_DOCUMENTS, named)) != Some(id)
        {
            return Err(super::conflict("ID_CONFLICT", "the body names another form"));
        }
        let attributes = super::attributes(&mut data, &["answers"])?;
        let Some(answers) = attributes
            .get("answers")
            .and_then(Value::as_object)
            .filter(|answers| answers.len() <= MAX_ANSWERS)
        else {
            return Err(crate::documents::generate::invalid(
                "answers",
                "type",
                "answers is an object of the form's answers",
            ));
        };

        let mut tx = request.tx(false).await?;
        let who = request.who(&mut tx).await?;
        let (row, standing) = super::visible(&request, &who, &mut tx, id, false).await?;
        if !standing.signer || request.identity.assertion_amr() == Some(Amr::Impersonation) {
            return Err(ApiError::forbidden("answer", FORM_DOCUMENTS));
        }
        if row.status == Status::Signed {
            return Err(super::signed());
        }
        precondition(core_api::etag::if_match(&head.headers).as_deref(), &row)?;
        let revision = store::revision(&mut tx, row.revision_id)
            .await
            .map_err(db)?
            .ok_or_else(not_found)?;
        let sealed = store::answers(&mut tx, id).await.map_err(db)?.ok_or_else(not_found)?;
        drop(tx);
        let form = Form::of(&revision.definition).map_err(|e| ApiError::internal(&e))?;
        let changes = changes(&form, answers)?;

        let mut stored = read::open_answers(&request, &row, &sealed).await?;
        let mut fields: Vec<String> = Vec::with_capacity(changes.len());
        for (name, value) in changes {
            match value {
                Some(value) => stored.insert(name.clone(), value),
                None => stored.remove(&name),
            };
            fields.push(name);
        }
        let sealer = Sealer::new(&state.documents, request.scope.id())?;
        sealer.ready().await?;
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(&stored).map_err(|e| ApiError::internal(&e))?);
        let sealed = sealer.seal(seal::ANSWERS, id, &plain)?;

        let mut tx = request.tx(true).await?;
        let who = request.who(&mut tx).await?;
        let (now, _) = super::visible(&request, &who, &mut tx, id, true).await?;
        if now.status == Status::Signed {
            return Err(super::signed());
        }
        if now.revision != row.revision {
            return Err(stale());
        }
        store::set_answers(&mut tx, id, &sealed, who.user).await.map_err(db)?;
        let details = super::details(&row.template, &row.collection, row.record, json!({"fields": fields}));
        let pending = request.audit(&mut tx, &who, events::ANSWERED, id, &details).await?;
        let row = store::form(&mut tx, id, false)
            .await
            .map_err(db)?
            .ok_or_else(not_found)?;
        request.commit(tx, vec![pending]).await?;
        let shown = read::show(&request, &who, &row, false).await?;
        Ok((row.revision, shown.document(&slug)))
    }
    .await;
    crate::documents::no_store(match answer {
        Ok((revision, body)) => super::tagged(ctx.document(StatusCode::OK, &body), revision),
        Err(error) => ctx.error(error),
    })
}
